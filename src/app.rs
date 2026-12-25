use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, PostQuitMessage,
    RegisterClassW, SW_SHOWNORMAL, TranslateMessage, WM_DESTROY, WM_DISPLAYCHANGE, WM_HOTKEY,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::config::storage::{all_layouts, config_dir, load_or_create_config, save_config};
use crate::config::{Config, resolve_layout_for_monitor, set_layout_for_monitor};
use crate::layout::{
    PixelRect, combine_zone_range, combined_rect, next_zone_index, pick_single_zone,
    prev_zone_index, project_zones, zones_from_point,
};
use crate::overlay::renderer::D2DRenderer;
use crate::overlay::{OverlayFrame, OverlayVisualStyle, OverlayWindow, QuickSwitcher};
use crate::tray::{
    CMD_EXIT, CMD_LAYOUT_BASE, CMD_OPEN_CONFIG_DIR, CMD_OPEN_EDITOR, CMD_QUICK_SWITCHER,
    CMD_RELOAD_CONFIG, CMD_TOGGLE_PAUSE, CMD_TOGGLE_STARTUP, SystemTray,
};
use crate::ui::{MainWindow, UiAction};
use crate::win32::guards::{ComGuard, HwndGuard};
use crate::win32::hooks::{DragHooks, IdleHooks};
use crate::win32::hotkeys::{
    HK_NEXT_ZONE, HK_OPEN_EDITOR, HK_PREV_ZONE, HK_QUICK_SWITCHER, HK_RESTORE_SIZE, HK_ZONE_BASE,
    HotkeyManager,
};
use crate::win32::monitor::{
    MonitorSnapshot, enumerate_monitors, monitor_from_point, monitor_from_window,
};
use crate::win32::startup::{is_startup_enabled, set_startup_enabled};
use crate::win32::theme::resolve_accent_rgb;
use crate::win32::watcher::ConfigWatcher;
use crate::win32::window::{
    RestoreTracker, WindowEligibility, classify_window, get_cursor_pos, get_foreground_window,
    get_window_rect, is_ctrl_down, is_snap_modifier_down, snap_window_to_rect,
    snap_window_to_rect_in_work_area, window_pid,
};
use crate::win32::{
    MSG_WINDOW_CLASS, WM_APP_LOCATIONCHANGE, WM_APP_MAIN_CLOSE, WM_APP_MAIN_SIZE,
    WM_APP_MIDDLE_CLICK, WM_APP_MODIFIER_CHANGED, WM_APP_MOVESIZEEND, WM_APP_MOVESIZESTART,
    WM_APP_RELOAD_CONFIG, WM_APP_RIGHT_CLICK_TOGGLE, WM_APP_SHOW_MAIN,
    WM_APP_SWITCHER_DEACTIVATE, WM_APP_TRAY_ICON, WM_APP_WINDOW_DESTROYED, to_wide_null,
};

struct DragSession {
    hwnd: HWND,
    _hooks: DragHooks,
    start_cursor: (i32, i32),
    current_monitor: isize,
    zones: Vec<PixelRect>,
    anchor_zones: Vec<usize>,
    highlighted: Vec<usize>,
    secondary_toggle: bool,
    middle_span_toggle: bool,
    overlay_shown: bool,
    unsnap_restored: bool,
    last_render: Instant,
}

/// Central event-driven coordinator running on the main message-loop thread.
/// Field declaration order controls Rust's drop order (top-to-bottom):
/// hooks/watcher -> hotkeys/tray -> UI windows/D2D -> coordinator HWND -> COM.
pub struct SnapZonesApp {
    drag: Option<DragSession>,
    _watcher: Option<ConfigWatcher>,
    _idle_hooks: IdleHooks,
    hotkeys: HotkeyManager,
    tray: SystemTray,
    overlay: OverlayWindow,
    switcher: QuickSwitcher,
    main_window: MainWindow,
    renderer: D2DRenderer,
    msg_hwnd: HwndGuard,
    _com: ComGuard,
    own_pid: u32,
    cfg: Config,
    accent_rgb: (u8, u8, u8),
    paused: bool,
    monitors: Vec<MonitorSnapshot>,
    restore: RestoreTracker,
    last_switch_monitor: isize,
}

impl SnapZonesApp {
    pub fn run(start_hidden: bool) -> Result<()> {
        let com = ComGuard::init_sta();

        let cfg = match load_or_create_config() {
            Ok(c) => c,
            Err(err) => {
                tracing::error!(?err, "Falling back to default config");
                Config::default()
            }
        };

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let msg_class_w = to_wide_null(MSG_WINDOW_CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(message_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(msg_class_w.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        // Hidden TOP-LEVEL WS_POPUP window (NOT HWND_MESSAGE!) so broadcast messages like
        // `TaskbarCreated`, `WM_DISPLAYCHANGE`, and `WM_SETTINGCHANGE` are delivered reliably.
        let msg_hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(msg_class_w.as_ptr()),
                w!("SnapZones Coordinator"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };
        let msg_guard = HwndGuard(msg_hwnd);

        let monitors = enumerate_monitors();
        let last_switch_monitor = monitors.first().map_or(0, |m| m.hmonitor);
        let accent_rgb = resolve_accent_rgb(&cfg.theme);

        let renderer = D2DRenderer::new()
            .map_err(|e| anyhow::anyhow!("Failed to initialize Direct2D renderer: {e}"))?;
        let mut main_window = MainWindow::create(msg_guard.0, monitors.first())
            .map_err(|e| anyhow::anyhow!("Failed to create SnapZones main window: {e}"))?;
        let overlay = OverlayWindow::create()
            .map_err(|e| anyhow::anyhow!("Failed to create SnapZones overlay window: {e}"))?;
        let switcher = QuickSwitcher::create(msg_guard.0)
            .map_err(|e| anyhow::anyhow!("Failed to create Quick Switcher window: {e}"))?;

        let mut tray = SystemTray::create(msg_guard.0);
        let paused = cfg.behavior.start_paused;
        tray.update_tooltip(paused);

        let mut hotkeys = HotkeyManager::new(msg_guard.0);
        hotkeys.register_all(&cfg.hotkeys);

        let idle_hooks = IdleHooks::install(msg_guard.0)
            .map_err(|e| anyhow::anyhow!("Failed to install WinEvent hooks: {e}"))?;
        let watcher = config_dir()
            .ok()
            .and_then(|dir| ConfigWatcher::start(msg_guard.0, &dir));

        if !start_hidden {
            main_window.show();
        }

        tracing::info!(
            monitor_count = monitors.len(),
            paused,
            start_hidden,
            "SnapZones started"
        );

        let mut app = Self {
            _com: com,
            msg_hwnd: msg_guard,
            own_pid: std::process::id(),
            cfg,
            accent_rgb,
            paused,
            monitors,
            renderer,
            main_window,
            overlay,
            switcher,
            tray,
            hotkeys,
            _idle_hooks: idle_hooks,
            _watcher: watcher,
            restore: RestoreTracker::default(),
            drag: None,
            last_switch_monitor,
        };

        app.message_loop();
        Ok(())
    }

    fn message_loop(&mut self) {
        let mut msg = MSG::default();
        let taskbar_created = self.tray.taskbar_created_msg();

        loop {
            // Blocking wait: 0% CPU while idle.
            let res = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if res.0 <= 0 {
                break;
            }

            // Route overlay fade timer ticks directly.
            if msg.hwnd == self.overlay.hwnd() && msg.message == WM_TIMER {
                self.overlay.on_timer();
                continue;
            }

            // Route queued paint & mouse events for the native Direct2D main window.
            if msg.hwnd == self.main_window.hwnd()
                && matches!(
                    msg.message,
                    WM_PAINT | WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP
                )
            {
                let action = self.main_window.handle_message(
                    &self.renderer,
                    &mut self.cfg,
                    &self.monitors,
                    self.accent_rgb,
                    self.paused,
                    msg.message,
                    msg.wParam,
                    msg.lParam,
                );
                self.handle_ui_action(action);
                continue;
            }

            // Route Quick Switcher messages cleanly while still forwarding non-consumed ones.
            if msg.hwnd == self.switcher.hwnd() {
                if let Some(layout_id) =
                    self.switcher
                        .handle_message(&self.renderer, msg.message, msg.wParam, msg.lParam)
                {
                    self.apply_layout_to_monitor(self.last_switch_monitor, &layout_id);
                    self.main_window.invalidate();
                    continue;
                }
                if matches!(
                    msg.message,
                    windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN
                        | WM_MOUSEMOVE
                        | WM_LBUTTONDOWN
                ) {
                    continue;
                }
            }

            if msg.message == taskbar_created && taskbar_created != 0 {
                self.tray.add_icon();
                self.tray.update_tooltip(self.paused);
                continue;
            }

            if msg.hwnd == self.msg_hwnd.0 {
                self.handle_app_message(msg.message, msg.wParam, msg.lParam);
            }

            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn handle_ui_action(&mut self, action: UiAction) {
        match action {
            UiAction::None => {}
            UiAction::ConfigChanged => {
                if let Err(err) = save_config(&self.cfg) {
                    tracing::error!(?err, "Failed saving config.toml");
                    self.main_window.set_toast(format!("Save error: {err}"));
                } else {
                    self.accent_rgb = resolve_accent_rgb(&self.cfg.theme);
                    self.main_window.invalidate();
                }
            }
            UiAction::TogglePause => self.toggle_pause(),
            UiAction::ToggleStartup => {
                let enable = !is_startup_enabled();
                if let Err(err) = set_startup_enabled(enable) {
                    tracing::error!(?err, "Failed toggling Start with Windows");
                    self.main_window.set_toast("Startup toggle failed");
                } else {
                    self.main_window.set_toast(if enable {
                        "Enabled Start with Windows"
                    } else {
                        "Disabled Start with Windows"
                    });
                }
            }
            UiAction::ReloadConfig => {
                self.reload_config();
                self.main_window.set_toast("Config reloaded");
            }
            UiAction::OpenConfigFolder => {
                if let Ok(dir) = config_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    self.open_folder(&dir);
                }
            }
            UiAction::ExitApp => unsafe { PostQuitMessage(0) },
        }
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        self.tray.update_tooltip(self.paused);
        if self.paused {
            self.drag = None;
            self.overlay.hide(false, 0);
        }
        self.main_window.set_toast(if self.paused {
            "Snapping paused"
        } else {
            "Snapping active"
        });
    }

    fn handle_app_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) {
        match msg {
            WM_APP_MOVESIZESTART => self.on_move_size_start(HWND(wparam.0 as *mut _)),
            WM_APP_LOCATIONCHANGE => self.on_location_change(HWND(wparam.0 as *mut _)),
            WM_APP_MOVESIZEEND => self.on_move_size_end(HWND(wparam.0 as *mut _)),
            WM_APP_WINDOW_DESTROYED => self.restore.evict(HWND(wparam.0 as *mut _)),
            WM_APP_MODIFIER_CHANGED => self.on_drag_state_changed(),
            WM_APP_MIDDLE_CLICK => {
                if self.cfg.behavior.span_with_middle_click
                    && let Some(ref mut drag) = self.drag
                {
                    drag.middle_span_toggle = !drag.middle_span_toggle;
                    if !drag.middle_span_toggle {
                        drag.anchor_zones.clear();
                    }
                    self.update_drag_overlay();
                }
            }
            WM_APP_RIGHT_CLICK_TOGGLE => {
                if let Some(ref mut drag) = self.drag {
                    drag.secondary_toggle = !drag.secondary_toggle;
                    self.update_drag_overlay();
                }
            }
            WM_APP_RELOAD_CONFIG => self.reload_config(),
            WM_APP_SHOW_MAIN => self.main_window.show(),
            WM_APP_MAIN_CLOSE => self.main_window.hide_to_tray(),
            WM_APP_MAIN_SIZE => {
                let _ = self.main_window.handle_message(
                    &self.renderer,
                    &mut self.cfg,
                    &self.monitors,
                    self.accent_rgb,
                    self.paused,
                    WM_SIZE,
                    wparam,
                    lparam,
                );
            }
            WM_APP_SWITCHER_DEACTIVATE => self.switcher.hide(),
            WM_DISPLAYCHANGE => {
                self.monitors = enumerate_monitors();
                self.restore.prune_dead();
                self.main_window.invalidate();
                tracing::info!(count = self.monitors.len(), "Monitor layout changed");
            }
            WM_SETTINGCHANGE => {
                self.accent_rgb = resolve_accent_rgb(&self.cfg.theme);
                self.main_window.invalidate();
            }
            WM_HOTKEY => self.on_hotkey(wparam.0 as i32),
            WM_APP_TRAY_ICON => match lparam.0 as u32 {
                WM_RBUTTONUP => self.open_tray_menu(),
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => self.main_window.show(),
                _ => {}
            },
            _ => {}
        }
    }

    fn on_move_size_start(&mut self, hwnd: HWND) {
        if self.paused || self.drag.is_some() {
            return;
        }
        let eligibility =
            classify_window(hwnd, self.own_pid, &self.cfg.exclusions, &self.monitors);
        if eligibility != WindowEligibility::Processable {
            if eligibility != WindowEligibility::InvalidOrOwnProcess {
                tracing::info!(?eligibility, "Skipping non-snap-eligible window");
            }
            return;
        }

        let Some(cursor) = get_cursor_pos() else {
            return;
        };
        let pid = window_pid(hwnd);
        let mon_id = monitor_from_point(cursor.0, cursor.1);
        let zones = self.zones_for_monitor(mon_id);

        let hooks = DragHooks::install_for_process(pid);
        self.drag = Some(DragSession {
            hwnd,
            _hooks: hooks,
            start_cursor: cursor,
            current_monitor: mon_id,
            zones,
            anchor_zones: Vec::new(),
            highlighted: Vec::new(),
            secondary_toggle: false,
            middle_span_toggle: false,
            overlay_shown: false,
            unsnap_restored: false,
            last_render: Instant::now(),
        });

        self.update_drag_overlay();
    }

    fn on_location_change(&mut self, hwnd: HWND) {
        let Some(ref drag) = self.drag else {
            return;
        };
        if drag.hwnd != hwnd {
            return;
        }
        self.on_drag_state_changed();
    }

    fn on_drag_state_changed(&mut self) {
        let should_restore = if let Some(ref mut drag) = self.drag
            && self.cfg.behavior.restore_size_on_unsnap
            && !drag.unsnap_restored
            && self.restore.is_snapped(drag.hwnd)
            && let Some((cx, cy)) = get_cursor_pos()
        {
            let dx = (cx - drag.start_cursor.0).abs();
            let dy = (cy - drag.start_cursor.1).abs();
            if dx > 14 || dy > 14 {
                drag.unsnap_restored = true;
                Some((drag.hwnd, drag.current_monitor))
            } else {
                None
            }
        } else {
            None
        };

        if let Some((hwnd, mon_id)) = should_restore {
            let dpi_scale = self.dpi_scale_for(mon_id);
            let _ = self.restore.restore_size_keeping_anchor(hwnd, dpi_scale);
        }

        self.update_drag_overlay();
    }

    fn update_drag_overlay(&mut self) {
        let Some(cursor) = get_cursor_pos() else {
            return;
        };

        let modifier_down = is_snap_modifier_down(self.cfg.behavior.snap_modifier);
        let active_by_mod = if self.cfg.behavior.invert_modifier {
            !modifier_down
        } else {
            modifier_down
        };

        let mon_id = monitor_from_point(cursor.0, cursor.1);
        let switched_monitor = self
            .drag
            .as_ref()
            .is_some_and(|d| d.current_monitor != mon_id);
        let refreshed_zones = switched_monitor.then(|| self.zones_for_monitor(mon_id));

        let Some(ref mut drag) = self.drag else {
            return;
        };
        let want_overlay = active_by_mod ^ drag.secondary_toggle;

        if !want_overlay {
            if drag.overlay_shown {
                drag.overlay_shown = false;
                drag.anchor_zones.clear();
                drag.highlighted.clear();
                self.overlay
                    .hide(self.cfg.behavior.fade_animation, self.cfg.behavior.fade_out_ms);
            }
            return;
        }

        if let Some(new_zones) = refreshed_zones {
            drag.current_monitor = mon_id;
            drag.anchor_zones.clear();
            drag.highlighted.clear();
            drag.zones = new_zones;
        }

        if drag.zones.is_empty() {
            if drag.overlay_shown {
                drag.overlay_shown = false;
                self.overlay
                    .hide(self.cfg.behavior.fade_animation, self.cfg.behavior.fade_out_ms);
            }
            return;
        }

        let Some(monitor) = self.monitors.iter().find(|m| m.hmonitor == mon_id).cloned() else {
            return;
        };
        let radius =
            (self.cfg.behavior.sensitivity_radius_px as f32 * monitor.dpi_scale).round() as i32;
        let current = zones_from_point(
            &drag.zones,
            cursor.0,
            cursor.1,
            radius,
            self.cfg.behavior.overlapping_algorithm,
        );

        let spanning_active = (self.cfg.behavior.span_with_ctrl && is_ctrl_down())
            || drag.middle_span_toggle
            || self.cfg.behavior.span_by_drag_crossing;

        let new_highlight = if spanning_active {
            if drag.anchor_zones.is_empty() && !current.is_empty() {
                drag.anchor_zones = current.clone();
            }
            if !drag.anchor_zones.is_empty() && !current.is_empty() {
                combine_zone_range(&drag.zones, &drag.anchor_zones, &current)
            } else {
                drag.highlighted.clone()
            }
        } else {
            drag.anchor_zones.clear();
            if current.len() > 1 {
                pick_single_zone(&drag.zones, &current, cursor.0, cursor.1)
            } else {
                current
            }
        };

        if drag.overlay_shown && new_highlight == drag.highlighted {
            return;
        }
        if drag.overlay_shown && drag.last_render.elapsed().as_millis() < 6 {
            return;
        }

        drag.highlighted = new_highlight;
        drag.overlay_shown = true;
        drag.last_render = Instant::now();

        let style = OverlayVisualStyle::from_config(
            &self.cfg.theme,
            self.accent_rgb,
            self.cfg.behavior.show_zone_numbers,
        );
        self.overlay.show_and_render(
            &mut self.renderer,
            OverlayFrame {
                monitor: &monitor,
                zones: &drag.zones,
                highlighted: &drag.highlighted,
                style,
                fade_enabled: self.cfg.behavior.fade_animation,
                fade_in_ms: self.cfg.behavior.fade_in_ms,
            },
        );
    }

    fn on_move_size_end(&mut self, hwnd: HWND) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.hwnd != hwnd {
            return;
        }

        if drag.overlay_shown
            && let Some(target_rect) = combined_rect(&drag.zones, &drag.highlighted)
        {
            let dpi_scale = self.dpi_scale_for(drag.current_monitor);
            let work_area = self
                .monitors
                .iter()
                .find(|m| m.hmonitor == drag.current_monitor)
                .map(|m| m.work_rect);
            let primary_zone = drag.highlighted.first().copied();
            self.restore
                .record_before_snap(hwnd, drag.current_monitor, dpi_scale, primary_zone);
            let snapped = snap_window_to_rect_in_work_area(hwnd, target_rect, work_area);
            tracing::info!(snapped, zones = ?drag.highlighted, "Finished drag-to-snap");
        }

        self.overlay
            .hide(self.cfg.behavior.fade_animation, self.cfg.behavior.fade_out_ms);
    }

    fn on_hotkey(&mut self, id: i32) {
        match id {
            HK_OPEN_EDITOR => self.main_window.show(),
            HK_QUICK_SWITCHER => self.open_quick_switcher(),
            HK_NEXT_ZONE if !self.paused => self.step_active_window_zone(true),
            HK_PREV_ZONE if !self.paused => self.step_active_window_zone(false),
            HK_RESTORE_SIZE => {
                if let Some(hwnd) = get_foreground_window() {
                    let mon_id = monitor_from_window(hwnd);
                    let dpi = self.dpi_scale_for(mon_id);
                    let _ = self.restore.restore_full(hwnd, dpi);
                }
            }
            HK_ZONE_BASE..=108 if !self.paused => {
                let target_idx = (id - HK_ZONE_BASE) as usize;
                self.snap_active_window_to_zone(target_idx);
            }
            _ => {}
        }
    }

    fn step_active_window_zone(&mut self, forward: bool) {
        let Some(hwnd) = get_foreground_window() else {
            return;
        };
        if classify_window(hwnd, self.own_pid, &self.cfg.exclusions, &self.monitors)
            != WindowEligibility::Processable
        {
            return;
        }
        let mon_id = monitor_from_window(hwnd);
        let zones = self.zones_for_monitor(mon_id);
        if zones.is_empty() {
            return;
        }

        let current_idx = self
            .restore
            .last_zone_for(hwnd)
            .filter(|(m, _)| *m == mon_id)
            .and_then(|(_, z)| z)
            .or_else(|| {
                let r = get_window_rect(hwnd)?;
                let (cx, cy) = r.center();
                zones
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, z)| {
                        let (zx, zy) = z.center();
                        let dx = i64::from(zx - cx);
                        let dy = i64::from(zy - cy);
                        dx * dx + dy * dy
                    })
                    .map(|(i, _)| i)
            });

        let maybe_next = if forward {
            if self.cfg.behavior.cycle_across_monitors
                && current_idx == Some(zones.len() - 1)
                && self.monitors.len() > 1
            {
                let next_mon = self.adjacent_monitor(mon_id, true);
                let next_zones = self.zones_for_monitor(next_mon);
                if let Some(&rect) = next_zones.first() {
                    let dpi = self.dpi_scale_for(next_mon);
                    self.restore.record_before_snap(hwnd, next_mon, dpi, Some(0));
                    snap_window_to_rect(hwnd, rect);
                    return;
                }
                None
            } else {
                next_zone_index(current_idx, zones.len())
            }
        } else if self.cfg.behavior.cycle_across_monitors
            && current_idx == Some(0)
            && self.monitors.len() > 1
        {
            let prev_mon = self.adjacent_monitor(mon_id, false);
            let prev_zones = self.zones_for_monitor(prev_mon);
            if let Some(&rect) = prev_zones.last() {
                let last_idx = prev_zones.len() - 1;
                let dpi = self.dpi_scale_for(prev_mon);
                self.restore
                    .record_before_snap(hwnd, prev_mon, dpi, Some(last_idx));
                snap_window_to_rect(hwnd, rect);
                return;
            }
            None
        } else {
            prev_zone_index(current_idx, zones.len())
        };

        if let Some(idx) = maybe_next
            && let Some(&rect) = zones.get(idx)
        {
            let dpi = self.dpi_scale_for(mon_id);
            self.restore
                .record_before_snap(hwnd, mon_id, dpi, Some(idx));
            snap_window_to_rect(hwnd, rect);
        }
    }

    fn snap_active_window_to_zone(&mut self, zone_idx: usize) {
        let Some(hwnd) = get_foreground_window() else {
            return;
        };
        if classify_window(hwnd, self.own_pid, &self.cfg.exclusions, &self.monitors)
            != WindowEligibility::Processable
        {
            return;
        }
        let mon_id = monitor_from_window(hwnd);
        let zones = self.zones_for_monitor(mon_id);
        let Some(&rect) = zones.get(zone_idx) else {
            return;
        };
        let dpi = self.dpi_scale_for(mon_id);
        self.restore
            .record_before_snap(hwnd, mon_id, dpi, Some(zone_idx));
        snap_window_to_rect(hwnd, rect);
    }

    fn open_quick_switcher(&mut self) {
        let mon_id = get_cursor_pos()
            .map(|(x, y)| monitor_from_point(x, y))
            .unwrap_or(self.last_switch_monitor);
        let Some(monitor) = self.monitors.iter().find(|m| m.hmonitor == mon_id).cloned() else {
            return;
        };
        self.last_switch_monitor = mon_id;
        let layouts = all_layouts(&self.cfg);
        let active =
            resolve_layout_for_monitor(&self.cfg, &monitor.device_id, monitor.is_vertical());
        self.switcher
            .show(&self.renderer, &monitor, layouts, &active.id, self.accent_rgb);
    }

    fn open_tray_menu(&mut self) {
        let layouts = all_layouts(&self.cfg);
        let Some(primary) = self.monitors.first().cloned() else {
            return;
        };
        let active =
            resolve_layout_for_monitor(&self.cfg, &primary.device_id, primary.is_vertical());
        let startup = is_startup_enabled();
        let cmd = self
            .tray
            .show_context_menu(&layouts, &active.id, self.paused, startup);

        match cmd {
            0 => {}
            CMD_OPEN_EDITOR => self.main_window.show(),
            CMD_QUICK_SWITCHER => self.open_quick_switcher(),
            CMD_TOGGLE_PAUSE => self.toggle_pause(),
            CMD_TOGGLE_STARTUP => self.handle_ui_action(UiAction::ToggleStartup),
            CMD_RELOAD_CONFIG => self.reload_config(),
            CMD_OPEN_CONFIG_DIR => self.handle_ui_action(UiAction::OpenConfigFolder),
            CMD_EXIT => unsafe { PostQuitMessage(0) },
            id if id >= CMD_LAYOUT_BASE => {
                let idx = id - CMD_LAYOUT_BASE;
                if let Some(layout) = layouts.get(idx) {
                    self.apply_layout_to_monitor(primary.hmonitor, &layout.id);
                    self.main_window.invalidate();
                }
            }
            _ => {}
        }
    }

    fn apply_layout_to_monitor(&mut self, hmonitor: isize, layout_id: &str) {
        let Some(mon) = self.monitors.iter().find(|m| m.hmonitor == hmonitor) else {
            return;
        };
        set_layout_for_monitor(&mut self.cfg, &mon.device_id, layout_id);
        if let Err(err) = save_config(&self.cfg) {
            tracing::error!(?err, "Failed to persist selected layout");
        }
    }

    fn open_folder(&self, path: &Path) {
        let wide = to_wide_null(&path.to_string_lossy());
        unsafe {
            let _ = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }

    fn reload_config(&mut self) {
        match load_or_create_config() {
            Ok(new_cfg) => {
                if new_cfg == self.cfg {
                    return;
                }
                if new_cfg.hotkeys != self.cfg.hotkeys {
                    self.hotkeys.register_all(&new_cfg.hotkeys);
                }
                self.accent_rgb = resolve_accent_rgb(&new_cfg.theme);
                self.cfg = new_cfg;
                self.monitors = enumerate_monitors();
                self.main_window.invalidate();
                tracing::info!("Configuration reloaded");
            }
            Err(err) => {
                tracing::error!(?err, "Failed to reload config.toml; keeping previous config");
            }
        }
    }

    fn zones_for_monitor(&self, hmonitor: isize) -> Vec<PixelRect> {
        let Some(mon) = self.monitors.iter().find(|m| m.hmonitor == hmonitor) else {
            return Vec::new();
        };
        let layout = resolve_layout_for_monitor(&self.cfg, &mon.device_id, mon.is_vertical());
        project_zones(&layout, mon.work_rect, mon.dpi_scale)
    }

    fn dpi_scale_for(&self, hmonitor: isize) -> f32 {
        self.monitors
            .iter()
            .find(|m| m.hmonitor == hmonitor)
            .map_or(1.0, |m| m.dpi_scale)
    }

    fn adjacent_monitor(&self, hmonitor: isize, forward: bool) -> isize {
        let Some(idx) = self.monitors.iter().position(|m| m.hmonitor == hmonitor) else {
            return hmonitor;
        };
        let next = if forward {
            (idx + 1) % self.monitors.len()
        } else {
            (idx + self.monitors.len() - 1) % self.monitors.len()
        };
        self.monitors[next].hmonitor
    }
}

unsafe extern "system" fn message_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
