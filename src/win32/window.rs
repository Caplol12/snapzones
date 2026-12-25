use std::collections::HashMap;
use std::path::Path;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SW_RESTORE, SW_SHOWMAXIMIZED,
    SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WS_CAPTION,
    WS_EX_TOOLWINDOW, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SIZEBOX, WS_THICKFRAME,
    WS_VISIBLE,
};
use windows::core::PWSTR;

use crate::config::{ExclusionsConfig, SnapModifier};
use crate::layout::PixelRect;
use crate::win32::from_wide_null;
use crate::win32::guards::OwnedHandle;
use crate::win32::monitor::MonitorSnapshot;

/// Explicit eligibility classification modeled on PowerToys `FancyZonesWindowProcessing::DefineWindowType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowEligibility {
    Processable,
    InvalidOrOwnProcess,
    Minimized,
    NotVisible,
    ToolWindow,
    NonRootWindow,
    NonProcessablePopup,
    ChildWithVisibleOwner,
    ExcludedByClass,
    ExcludedByProcess,
    NonResizable,
    Fullscreen,
}

/// Checks whether `hwnd` may be snapped by SnapZones.
pub fn classify_window(
    hwnd: HWND,
    own_pid: u32,
    exclusions: &ExclusionsConfig,
    monitors: &[MonitorSnapshot],
) -> WindowEligibility {
    // SAFETY: `IsWindow` safely validates any arbitrary HWND value.
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return WindowEligibility::InvalidOrOwnProcess;
    }

    let pid = window_pid(hwnd);
    if pid == 0 || pid == own_pid {
        return WindowEligibility::InvalidOrOwnProcess;
    }

    // SAFETY: Standard read-only Win32 window state queries on a validated HWND.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return WindowEligibility::Minimized;
        }
        if !IsWindowVisible(hwnd).as_bool() {
            return WindowEligibility::NotVisible;
        }

        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;

        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return WindowEligibility::ToolWindow;
        }

        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return WindowEligibility::NonRootWindow;
        }

        let is_popup = (style & WS_POPUP.0) != 0;
        let has_thick = (style & WS_THICKFRAME.0) != 0;
        let has_caption = (style & WS_CAPTION.0) != 0;
        let has_minmax = (style & (WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0)) != 0;
        if is_popup && !(has_thick && (has_caption || has_minmax)) {
            return WindowEligibility::NonProcessablePopup;
        }

        if !exclusions.allow_snap_child_windows && has_visible_owner(hwnd) {
            return WindowEligibility::ChildWithVisibleOwner;
        }

        if exclusions.ignore_non_resizable && (style & WS_SIZEBOX.0) == 0 {
            return WindowEligibility::NonResizable;
        }
    }

    let class_name = get_window_class(hwnd);
    if class_name.eq_ignore_ascii_case("SnapZonesOverlay")
        || class_name.eq_ignore_ascii_case("SnapZonesSwitcher")
        || exclusions.matches_class(&class_name)
    {
        return WindowEligibility::ExcludedByClass;
    }

    if let Some(exe) = get_window_exe_name(pid)
        && exclusions.matches_process(&exe)
    {
        return WindowEligibility::ExcludedByProcess;
    }

    if exclusions.ignore_fullscreen && is_fullscreen_window(hwnd, monitors) {
        return WindowEligibility::Fullscreen;
    }

    WindowEligibility::Processable
}

fn has_visible_owner(hwnd: HWND) -> bool {
    // SAFETY: Read-only owner inspection on a valid HWND.
    unsafe {
        let Ok(owner) = GetWindow(hwnd, GW_OWNER) else {
            return false;
        };
        if owner.0.is_null() || !IsWindowVisible(owner).as_bool() {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(owner, &mut rect).is_err() {
            return true;
        }
        rect.top != rect.bottom && rect.left != rect.right
    }
}

pub fn is_fullscreen_window(hwnd: HWND, monitors: &[MonitorSnapshot]) -> bool {
    let Some(rect) = get_window_rect(hwnd) else {
        return false;
    };
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 };
    // Ignore standard maximized desktop windows with caption — those are valid snap targets.
    if (style & WS_CAPTION.0) != 0 && (style & WS_VISIBLE.0) != 0 {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_ok()
            && placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
        {
            return false;
        }
    }
    monitors.iter().any(|m| {
        rect.left <= m.full_rect.left
            && rect.top <= m.full_rect.top
            && rect.right >= m.full_rect.right
            && rect.bottom >= m.full_rect.bottom
    })
}

pub fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid mutable stack local.
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

pub fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: `buf` is a writable UTF-16 buffer of length `buf.len()`.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        from_wide_null(&buf[..len as usize])
    }
}

pub fn get_window_exe_name(pid: u32) -> Option<String> {
    // SAFETY: Opening with limited query rights is safe and non-intrusive; handle is RAII-closed.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let guard = OwnedHandle(handle);

    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `guard.0` is valid and `buf` holds `len` UTF-16 code units.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            guard.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    if ok.is_err() {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
}

pub fn get_window_rect(hwnd: HWND) -> Option<PixelRect> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid stack out-parameter.
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(PixelRect::new(rect.left, rect.top, rect.right, rect.bottom))
}

pub fn get_foreground_window() -> Option<HWND> {
    // SAFETY: Pure Win32 query.
    let hwnd = unsafe { GetForegroundWindow() };
    (!hwnd.0.is_null()).then_some(hwnd)
}

pub fn get_cursor_pos() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid stack out-parameter.
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some((pt.x, pt.y))
}

pub fn is_shift_down() -> bool {
    // SAFETY: `GetAsyncKeyState` takes a documented VK constant with no pointers.
    unsafe { (GetAsyncKeyState(i32::from(VK_SHIFT.0)) as u16 & 0x8000) != 0 }
}

pub fn is_ctrl_down() -> bool {
    // SAFETY: `GetAsyncKeyState` takes a documented VK constant.
    unsafe { (GetAsyncKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0 }
}

pub fn is_alt_down() -> bool {
    // SAFETY: `GetAsyncKeyState` takes a documented VK constant.
    unsafe { (GetAsyncKeyState(i32::from(VK_MENU.0)) as u16 & 0x8000) != 0 }
}

pub fn is_snap_modifier_down(modifier: SnapModifier) -> bool {
    match modifier {
        SnapModifier::Shift => is_shift_down(),
        SnapModifier::Ctrl => is_ctrl_down(),
        SnapModifier::Alt => is_alt_down(),
        SnapModifier::Always => true,
    }
}

/// Computes the exact `SetWindowPos` rectangle compensating for invisible Windows 10/11
/// DWM drop-shadow borders (`DWMWA_EXTENDED_FRAME_BOUNDS`).
pub fn adjust_rect_for_dwm_borders(hwnd: HWND, target: PixelRect) -> PixelRect {
    let Some(window_rect) = get_window_rect(hwnd) else {
        return target;
    };

    let mut adjusted = target;
    let mut frame_rect = RECT::default();
    // SAFETY: `frame_rect` is valid and `size_of::<RECT>()` matches the documented buffer size
    // for `DWMWA_EXTENDED_FRAME_BOUNDS`.
    let dwm_res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut frame_rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };

    if dwm_res.is_ok() {
        // Guard against transient bogus margins on apps still animating out of maximize/restore.
        let left_margin = (frame_rect.left - window_rect.left).clamp(-32, 32);
        let top_margin = (frame_rect.top - window_rect.top).clamp(-32, 32);
        let right_margin = (frame_rect.right - window_rect.right).clamp(-32, 32);
        let bottom_margin = (frame_rect.bottom - window_rect.bottom).clamp(-32, 32);

        adjusted.left -= left_margin;
        adjusted.top -= top_margin;
        adjusted.right -= right_margin;
        adjusted.bottom -= bottom_margin;
    }

    // Preserve dimensions for non-resizable windows if snapping was explicitly requested.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 };
    if (style & WS_SIZEBOX.0) == 0 {
        adjusted.right = adjusted.left + window_rect.width();
        adjusted.bottom = adjusted.top + window_rect.height();
    }

    adjusted
}

/// Queries the window's visible DWM extended frame bounds, falling back to `GetWindowRect`.
pub fn get_visible_frame_rect(hwnd: HWND) -> Option<PixelRect> {
    let mut frame = RECT::default();
    let res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut frame as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if res.is_ok() {
        Some(PixelRect::new(frame.left, frame.top, frame.right, frame.bottom))
    } else {
        get_window_rect(hwnd)
    }
}

/// Moves and sizes `hwnd` so its visible DWM frame aligns pixel-perfectly to `target`.
/// If the app enforces a minimum size larger than `target`, shifts the window back inside
/// `work_area` so it never overflows behind the taskbar or off-screen.
pub fn snap_window_to_rect(hwnd: HWND, target: PixelRect) -> bool {
    snap_window_to_rect_in_work_area(hwnd, target, None)
}

pub fn snap_window_to_rect_in_work_area(
    hwnd: HWND,
    target: PixelRect,
    work_area: Option<PixelRect>,
) -> bool {
    if hwnd.0.is_null() || target.is_empty() {
        return false;
    }

    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: `placement.length` is set and `hwnd` is checked.
    if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_ok()
        && placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
    {
        // Restore maximized windows before resizing so Windows updates their frame bounds cleanly.
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }

    let final_rect = adjust_rect_for_dwm_borders(hwnd, target);
    let left_margin = target.left - final_rect.left;
    let top_margin = target.top - final_rect.top;
    // SAFETY: `SetWindowPos` operates on a live HWND with no pointer parameters.
    let ok = unsafe {
        SetWindowPos(
            hwnd,
            None,
            final_rect.left,
            final_rect.top,
            final_rect.width(),
            final_rect.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .is_ok()
    };

    let actual = get_visible_frame_rect(hwnd);
    let mut clamped_by_min_size = false;
    if ok
        && let Some(vis) = actual
    {
        clamped_by_min_size = (vis.width() - target.width()).abs() > 4
            || (vis.height() - target.height()).abs() > 4;

        if let Some(work) = work_area
            && clamped_by_min_size
        {
            let mut shift_x = 0;
            let mut shift_y = 0;
            if vis.right > work.right {
                shift_x = work.right - vis.right;
            }
            if vis.left + shift_x < work.left {
                shift_x = work.left - vis.left;
            }
            if vis.bottom > work.bottom {
                shift_y = work.bottom - vis.bottom;
            }
            if vis.top + shift_y < work.top {
                shift_y = work.top - vis.top;
            }
            if shift_x != 0 || shift_y != 0 {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        final_rect.left + shift_x,
                        final_rect.top + shift_y,
                        0,
                        0,
                        SWP_NOZORDER | SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
                    );
                }
            }
        }
    }

    let class = get_window_class(hwnd);
    let exe = get_window_exe_name(window_pid(hwnd)).unwrap_or_default();
    tracing::info!(
        ok,
        %exe,
        %class,
        ?target,
        ?actual,
        left_margin,
        top_margin,
        clamped_by_min_size,
        "Snapped window"
    );
    ok
}

/// DPI-normalized pre-snap size/state stored purely in-memory instead of mutating
/// foreign windows with `SetPropW`.
#[derive(Debug, Clone, Copy)]
pub struct SavedPlacement {
    pub logical_width: f32,
    pub logical_height: f32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub zone_index: Option<usize>,
    pub monitor_id: isize,
}

#[derive(Default)]
pub struct RestoreTracker {
    saved: HashMap<isize, SavedPlacement>,
}

impl RestoreTracker {
    pub fn record_before_snap(
        &mut self,
        hwnd: HWND,
        monitor_id: isize,
        dpi_scale: f32,
        zone_index: Option<usize>,
    ) {
        let key = hwnd.0 as isize;
        // Preserve the original pre-snap size if the window is already snapped and moving between zones.
        if let Some(existing) = self.saved.get_mut(&key) {
            existing.zone_index = zone_index;
            existing.monitor_id = monitor_id;
            return;
        }
        let Some(rect) = get_window_rect(hwnd) else {
            return;
        };
        let scale = dpi_scale.max(0.5);
        self.saved.insert(
            key,
            SavedPlacement {
                logical_width: rect.width() as f32 / scale,
                logical_height: rect.height() as f32 / scale,
                origin_x: rect.left,
                origin_y: rect.top,
                zone_index,
                monitor_id,
            },
        );
    }

    pub fn last_zone_for(&self, hwnd: HWND) -> Option<(isize, Option<usize>)> {
        let entry = self.saved.get(&(hwnd.0 as isize))?;
        Some((entry.monitor_id, entry.zone_index))
    }

    pub fn is_snapped(&self, hwnd: HWND) -> bool {
        self.saved.contains_key(&(hwnd.0 as isize))
    }

    /// Restores the window's original width/height scaled to the current monitor's DPI while
    /// keeping its current top-left anchor (for natural drag-to-unsnap feel).
    pub fn restore_size_keeping_anchor(&mut self, hwnd: HWND, current_dpi_scale: f32) -> bool {
        let Some(saved) = self.saved.remove(&(hwnd.0 as isize)) else {
            return false;
        };
        let Some(cur) = get_window_rect(hwnd) else {
            return false;
        };
        let scale = current_dpi_scale.max(0.5);
        let w = (saved.logical_width * scale).round() as i32;
        let h = (saved.logical_height * scale).round() as i32;
        let target = PixelRect::new(cur.left, cur.top, cur.left + w.max(200), cur.top + h.max(120));
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                target.left,
                target.top,
                target.width(),
                target.height(),
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .is_ok()
        }
    }

    /// Restores full pre-snap position and size (used by keyboard restore hotkey).
    pub fn restore_full(&mut self, hwnd: HWND, current_dpi_scale: f32) -> bool {
        let Some(saved) = self.saved.remove(&(hwnd.0 as isize)) else {
            return false;
        };
        let scale = current_dpi_scale.max(0.5);
        let w = (saved.logical_width * scale).round() as i32;
        let h = (saved.logical_height * scale).round() as i32;
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                saved.origin_x,
                saved.origin_y,
                w.max(200),
                h.max(120),
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .is_ok()
        }
    }

    pub fn evict(&mut self, hwnd: HWND) {
        self.saved.remove(&(hwnd.0 as isize));
    }

    pub fn prune_dead(&mut self) {
        self.saved.retain(|&raw, _| {
            let hwnd = HWND(raw as *mut _);
            // SAFETY: `IsWindow` safely probes arbitrary HWND values.
            unsafe { IsWindow(Some(hwnd)) }.as_bool()
        });
    }
}
