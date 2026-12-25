use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, IDC_ARROW, IDI_APPLICATION, IsIconic,
    LoadCursorW, LoadIconW, MINMAXINFO, RegisterClassW, SW_HIDE, SW_RESTORE, SW_SHOW,
    SetForegroundWindow, ShowWindow, WM_CLOSE, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};

use crate::config::storage::{
    all_layouts, generate_custom_layout_id, resolve_layout_for_monitor, set_layout_for_monitor,
};
use crate::config::{Config, SnapModifier, ThemePreset};
use crate::layout::{
    CanvasLayout, GridLayout, LayoutDefinition, LayoutKind, NormalizedRect, OverlappingAlgorithm,
    PixelRect, project_zones,
};
use crate::overlay::renderer::D2DRenderer;
use crate::win32::MAIN_WINDOW_CLASS;
use crate::win32::guards::HwndGuard;
use crate::win32::monitor::MonitorSnapshot;
use crate::win32::startup::is_startup_enabled;

/// Actions returned from the native graphical window back to `SnapZonesApp`.
#[derive(Debug, Clone)]
pub enum UiAction {
    None,
    ConfigChanged,
    TogglePause,
    ToggleStartup,
    ReloadConfig,
    OpenConfigFolder,
    ExitApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainTab {
    Layouts,
    Settings,
}

#[derive(Debug, Clone, Copy)]
struct RectF {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl RectF {
    const fn new(l: f32, t: f32, r: f32, b: f32) -> Self {
        Self { l, t, r, b }
    }
    const fn w(self) -> f32 {
        self.r - self.l
    }
    const fn h(self) -> f32 {
        self.b - self.t
    }
    const fn cx(self) -> f32 {
        (self.l + self.r) * 0.5
    }
    const fn cy(self) -> f32 {
        (self.t + self.b) * 0.5
    }
    fn contains(self, x: f32, y: f32) -> bool {
        x >= self.l && x <= self.r && y >= self.t && y <= self.b
    }
    fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.l,
            top: self.t,
            right: self.r,
            bottom: self.b,
        }
    }
    fn rr(self, radius: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT {
            rect: self.to_d2d(),
            radiusX: radius,
            radiusY: radius,
        }
    }
}

#[derive(Debug, Clone)]
enum HitAction {
    TabLayouts,
    TabSettings,
    TogglePause,
    HideToTray,
    ExitApp,
    SelectMonitor(usize),
    AssignLayout(String),
    EditLayout(String),
    DuplicateLayout(String),
    DeleteCustomLayout(String),
    CreateNewGrid,
    CreateNewCanvas,
    DesignerSave,
    DesignerCancel,
    DesignerToggleSpacing,
    DesignerSpacingDelta(i32),
    DesignerSplitVert,
    DesignerSplitHoriz,
    DesignerDeleteZone,
    DesignerAddCanvasZone,
    DesignerZoneClick(usize),
    CycleModifier,
    ToggleInvertModifier,
    ToggleSpanCtrl,
    ToggleSpanMiddleClick,
    ToggleSpanCrossing,
    ToggleRestoreUnsnap,
    ToggleZoneNumbers,
    ToggleFade,
    SpacingDelta(i32),
    RadiusDelta(i32),
    CycleOverlapAlgo,
    CycleTheme,
    ToggleMatchAccent,
    ToggleIgnoreFullscreen,
    ToggleIgnoreNonResizable,
    ToggleStartup,
    ReloadConfig,
    OpenConfigFolder,
}

#[derive(Debug, Clone)]
struct HitItem {
    rect: RectF,
    action: HitAction,
}

struct DesignerState {
    layout: LayoutDefinition,
    selected_zone: usize,
    canvas_rect: RectF,
    dragging_divider: Option<(bool, usize)>, // (is_vert, index)
    dragging_canvas: Option<(usize, bool, (f32, f32), NormalizedRect)>,
}

/// Native Win32 + Direct2D graphical main window for SnapZones.
/// Opens immediately on normal launch, uses zero OpenGL / third-party GPU drivers,
/// and drops its render target whenever hidden to the system tray.
pub struct MainWindow {
    hwnd: HwndGuard,
    rt: Option<ID2D1HwndRenderTarget>,
    visible: bool,
    width: u32,
    height: u32,
    dpi_scale: f32,
    tab: MainTab,
    selected_monitor: usize,
    hover_pos: (f32, f32),
    hovered_hit: Option<usize>,
    hits: Vec<HitItem>,
    designer: Option<DesignerState>,
    status_toast: Option<String>,
}

static MAIN_OWNER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

impl MainWindow {
    pub fn create(
        owner_hwnd: HWND,
        primary_monitor: Option<&MonitorSnapshot>,
    ) -> Result<Self, windows::core::Error> {
        MAIN_OWNER.store(owner_hwnd.0 as isize, std::sync::atomic::Ordering::Release);
        let hinstance = unsafe { GetModuleHandleW(None)? };
        let hicon = unsafe {
            LoadIconW(
                Some(hinstance.into()),
                PCWSTR(core::ptr::without_provenance::<u16>(1)),
            )
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
        };
        let hcursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };

        let class_w = crate::win32::to_wide_null(MAIN_WINDOW_CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinstance.into(),
            hIcon: hicon,
            hCursor: hcursor,
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let (mon_rect, dpi_scale) = primary_monitor
            .map(|m| (m.work_rect, m.dpi_scale.max(1.0)))
            .unwrap_or((PixelRect::new(0, 0, 1920, 1040), 1.0));

        let win_w = ((1060.0 * dpi_scale).round() as i32).min((mon_rect.width() - 40).max(640));
        let win_h = ((680.0 * dpi_scale).round() as i32).min((mon_rect.height() - 40).max(480));
        let pos_x = mon_rect.left + (mon_rect.width() - win_w) / 2;
        let pos_y = mon_rect.top + (mon_rect.height() - win_h) / 2;

        // SAFETY: `CreateWindowExW` creates a standard overlapped Win32 window owned by this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(class_w.as_ptr()),
                w!("SnapZones"),
                WS_OVERLAPPEDWINDOW,
                pos_x,
                pos_y,
                win_w,
                win_h,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        // Enable Windows 10/11 dark title bar (safely ignored on older builds).
        let dark: i32 = 1;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const i32).cast(),
                size_of::<i32>() as u32,
            );
        }

        let mut cr = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut cr);
        }

        Ok(Self {
            hwnd: HwndGuard(hwnd),
            rt: None,
            visible: false,
            width: (cr.right - cr.left).max(1) as u32,
            height: (cr.bottom - cr.top).max(1) as u32,
            dpi_scale,
            tab: MainTab::Layouts,
            selected_monitor: 0,
            hover_pos: (-1.0, -1.0),
            hovered_hit: None,
            hits: Vec::new(),
            designer: None,
            status_toast: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd.0
    }

    pub fn show(&mut self) {
        unsafe {
            let iconic = IsIconic(self.hwnd.0).as_bool();
            let _ = ShowWindow(self.hwnd.0, if iconic { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(self.hwnd.0);
            let _ = InvalidateRect(Some(self.hwnd.0), None, false);
        }
        self.visible = true;
    }

    pub fn hide_to_tray(&mut self) {
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd.0, SW_HIDE);
            }
            self.visible = false;
        }
        // Release GPU/D2D render target memory while minimized to tray.
        self.rt = None;
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some(msg.into());
        self.invalidate();
    }

    pub fn invalidate(&self) {
        if self.visible {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd.0), None, false);
            }
        }
    }

    /// Handles queued messages destined for the main graphical window.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_message(
        &mut self,
        renderer: &D2DRenderer,
        cfg: &mut Config,
        monitors: &[MonitorSnapshot],
        accent_rgb: (u8, u8, u8),
        paused: bool,
        msg: u32,
        _wparam: WPARAM,
        lparam: LPARAM,
    ) -> UiAction {
        match msg {
            WM_CLOSE => {
                self.hide_to_tray();
                UiAction::None
            }
            WM_SIZE => {
                let w = (lparam.0 & 0xFFFF) as u32;
                let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                if w > 0 && h > 0 {
                    self.width = w;
                    self.height = h;
                    if let Some(ref rt) = self.rt {
                        let size = D2D_SIZE_U {
                            width: w,
                            height: h,
                        };
                        unsafe {
                            let _ = rt.Resize(&size);
                        }
                    }
                    self.invalidate();
                }
                UiAction::None
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                self.hover_pos = (x, y);
                if self.on_designer_drag(x, y) {
                    self.invalidate();
                } else {
                    let hit_idx = self.hits.iter().rposition(|item| item.rect.contains(x, y));
                    if hit_idx != self.hovered_hit {
                        self.hovered_hit = hit_idx;
                        self.invalidate();
                    }
                }
                UiAction::None
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                if self.try_start_designer_drag(x, y) {
                    unsafe {
                        let _ = SetCapture(self.hwnd.0);
                    }
                    self.invalidate();
                    return UiAction::None;
                }
                let hit = self
                    .hits
                    .iter()
                    .rev()
                    .find(|item| item.rect.contains(x, y))
                    .map(|item| item.action.clone());
                if let Some(action) = hit {
                    let result = self.apply_hit_action(action, cfg, monitors);
                    self.invalidate();
                    result
                } else {
                    UiAction::None
                }
            }
            WM_LBUTTONUP => {
                if let Some(ref mut d) = self.designer
                    && (d.dragging_divider.is_some() || d.dragging_canvas.is_some())
                {
                    d.dragging_divider = None;
                    d.dragging_canvas = None;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.invalidate();
                }
                UiAction::None
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    let _ = BeginPaint(self.hwnd.0, &mut ps);
                }
                self.paint(renderer, cfg, monitors, accent_rgb, paused);
                unsafe {
                    let _ = EndPaint(self.hwnd.0, &ps);
                }
                UiAction::None
            }
            _ => UiAction::None,
        }
    }

    fn ensure_rt(&mut self, renderer: &D2DRenderer) -> Option<ID2D1HwndRenderTarget> {
        if let Some(ref rt) = self.rt {
            return Some(rt.clone());
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd.0,
            pixelSize: D2D_SIZE_U {
                width: self.width.max(1),
                height: self.height.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe {
            renderer
                .factory()
                .CreateHwndRenderTarget(&props, &hwnd_props)
                .ok()?
        };
        self.rt = Some(rt.clone());
        Some(rt)
    }

    fn try_start_designer_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(ref mut d) = self.designer else {
            return false;
        };
        let cr = d.canvas_rect;
        if !cr.contains(x, y) {
            return false;
        }
        match &d.layout.kind {
            LayoutKind::Grid(grid) => {
                let mut acc = 0u32;
                for (c, &pct) in grid
                    .col_percents
                    .iter()
                    .take(grid.cols.saturating_sub(1))
                    .enumerate()
                {
                    acc += pct;
                    let dx = cr.l + (acc as f32 / 10_000.0) * cr.w();
                    if (x - dx).abs() <= 9.0 * self.dpi_scale {
                        d.dragging_divider = Some((true, c));
                        return true;
                    }
                }
                let mut acc_y = 0u32;
                for (r, &pct) in grid
                    .row_percents
                    .iter()
                    .take(grid.rows.saturating_sub(1))
                    .enumerate()
                {
                    acc_y += pct;
                    let dy = cr.t + (acc_y as f32 / 10_000.0) * cr.h();
                    if (y - dy).abs() <= 9.0 * self.dpi_scale {
                        d.dragging_divider = Some((false, r));
                        return true;
                    }
                }
                false
            }
            LayoutKind::Canvas(canvas) => {
                let pr = PixelRect::new(
                    cr.l.round() as i32,
                    cr.t.round() as i32,
                    cr.r.round() as i32,
                    cr.b.round() as i32,
                );
                let zones = project_zones(&d.layout, pr, self.dpi_scale * 0.5);
                for (idx, z) in zones.iter().enumerate().rev() {
                    let zr = RectF::new(z.left as f32, z.top as f32, z.right as f32, z.bottom as f32);
                    if zr.contains(x, y)
                        && let Some(start_rect) = canvas.zones.get(idx).copied()
                    {
                        let is_resize = x >= zr.r - 18.0 * self.dpi_scale
                            && y >= zr.b - 18.0 * self.dpi_scale;
                        d.selected_zone = idx;
                        d.dragging_canvas = Some((idx, is_resize, (x, y), start_rect));
                        return true;
                    }
                }
                false
            }
            LayoutKind::None => false,
        }
    }

    fn on_designer_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(ref mut d) = self.designer else {
            return false;
        };
        let cr = d.canvas_rect;
        if cr.w() <= 1.0 || cr.h() <= 1.0 {
            return false;
        }
        if let Some((is_vert, idx)) = d.dragging_divider
            && let LayoutKind::Grid(ref mut grid) = d.layout.kind
        {
            if is_vert {
                grid.set_col_divider(idx, (x - cr.l) / cr.w());
            } else {
                grid.set_row_divider(idx, (y - cr.t) / cr.h());
            }
            return true;
        }
        if let Some((idx, is_resize, (sx, sy), start_rect)) = d.dragging_canvas
            && let LayoutKind::Canvas(ref mut canvas) = d.layout.kind
            && let Some(zone) = canvas.zones.get_mut(idx)
        {
            let dx = (x - sx) / cr.w();
            let dy = (y - sy) / cr.h();
            *zone = if is_resize {
                NormalizedRect::new(start_rect.x, start_rect.y, start_rect.w + dx, start_rect.h + dy)
                    .clamped()
            } else {
                NormalizedRect::new(start_rect.x + dx, start_rect.y + dy, start_rect.w, start_rect.h)
                    .clamped()
            };
            return true;
        }
        false
    }

    fn apply_hit_action(
        &mut self,
        action: HitAction,
        cfg: &mut Config,
        monitors: &[MonitorSnapshot],
    ) -> UiAction {
        let mon = monitors.get(self.selected_monitor).or_else(|| monitors.first());
        match action {
            HitAction::TabLayouts => {
                self.designer = None;
                self.tab = MainTab::Layouts;
                UiAction::None
            }
            HitAction::TabSettings => {
                self.designer = None;
                self.tab = MainTab::Settings;
                UiAction::None
            }
            HitAction::TogglePause => UiAction::TogglePause,
            HitAction::HideToTray => {
                self.hide_to_tray();
                UiAction::None
            }
            HitAction::ExitApp => UiAction::ExitApp,
            HitAction::SelectMonitor(idx) => {
                self.selected_monitor = idx;
                UiAction::None
            }
            HitAction::AssignLayout(id) => {
                if let Some(m) = mon {
                    set_layout_for_monitor(cfg, &m.device_id, &id);
                    self.status_toast = Some("Layout applied".into());
                    return UiAction::ConfigChanged;
                }
                UiAction::None
            }
            HitAction::EditLayout(id) => {
                if let Some(layout) = all_layouts(cfg).into_iter().find(|l| l.id == id)
                    && !matches!(layout.kind, LayoutKind::None)
                {
                    self.designer = Some(DesignerState {
                        layout,
                        selected_zone: 0,
                        canvas_rect: RectF::new(0.0, 0.0, 1.0, 1.0),
                        dragging_divider: None,
                        dragging_canvas: None,
                    });
                }
                UiAction::None
            }
            HitAction::DuplicateLayout(id) => {
                if let Some(src) = all_layouts(cfg).into_iter().find(|l| l.id == id) {
                    let name = format!("{} (Copy)", src.name);
                    let new_id = generate_custom_layout_id(cfg, &name);
                    cfg.custom_layouts.push(LayoutDefinition {
                        id: new_id,
                        name,
                        is_builtin: false,
                        kind: src.kind,
                    });
                    self.status_toast = Some("Layout duplicated".into());
                    return UiAction::ConfigChanged;
                }
                UiAction::None
            }
            HitAction::DeleteCustomLayout(id) => {
                cfg.custom_layouts.retain(|l| l.id != id);
                cfg.monitor_layouts.retain(|_, v| v != &id);
                self.status_toast = Some("Layout deleted".into());
                UiAction::ConfigChanged
            }
            HitAction::CreateNewGrid => {
                let name = format!("Custom Grid {}", cfg.custom_layouts.len() + 1);
                let id = generate_custom_layout_id(cfg, &name);
                self.designer = Some(DesignerState {
                    layout: LayoutDefinition {
                        id,
                        name,
                        is_builtin: false,
                        kind: LayoutKind::Grid(GridLayout::uniform(
                            2,
                            3,
                            cfg.behavior.default_spacing_px,
                        )),
                    },
                    selected_zone: 0,
                    canvas_rect: RectF::new(0.0, 0.0, 1.0, 1.0),
                    dragging_divider: None,
                    dragging_canvas: None,
                });
                UiAction::None
            }
            HitAction::CreateNewCanvas => {
                let name = format!("Custom Canvas {}", cfg.custom_layouts.len() + 1);
                let id = generate_custom_layout_id(cfg, &name);
                self.designer = Some(DesignerState {
                    layout: LayoutDefinition {
                        id,
                        name,
                        is_builtin: false,
                        kind: LayoutKind::Canvas(CanvasLayout {
                            zones: vec![
                                NormalizedRect::new(0.06, 0.08, 0.56, 0.80),
                                NormalizedRect::new(0.64, 0.08, 0.30, 0.80),
                            ],
                            show_spacing: false,
                            spacing_px: 0,
                        }),
                    },
                    selected_zone: 0,
                    canvas_rect: RectF::new(0.0, 0.0, 1.0, 1.0),
                    dragging_divider: None,
                    dragging_canvas: None,
                });
                UiAction::None
            }
            HitAction::DesignerCancel => {
                self.designer = None;
                UiAction::None
            }
            HitAction::DesignerSave => {
                if let Some(d) = self.designer.take() {
                    let layout = d.layout;
                    if layout.is_builtin {
                        cfg.builtin_overrides
                            .insert(layout.id.clone(), layout.clone());
                    } else if let Some(slot) =
                        cfg.custom_layouts.iter_mut().find(|l| l.id == layout.id)
                    {
                        *slot = layout.clone();
                    } else {
                        cfg.custom_layouts.push(layout.clone());
                    }
                    if let Some(m) = mon {
                        set_layout_for_monitor(cfg, &m.device_id, &layout.id);
                    }
                    self.status_toast = Some("Saved & applied".into());
                    return UiAction::ConfigChanged;
                }
                UiAction::None
            }
            HitAction::DesignerToggleSpacing => {
                if let Some(ref mut d) = self.designer {
                    match &mut d.layout.kind {
                        LayoutKind::Grid(g) => g.show_spacing = !g.show_spacing,
                        LayoutKind::Canvas(c) => c.show_spacing = !c.show_spacing,
                        LayoutKind::None => {}
                    }
                }
                UiAction::None
            }
            HitAction::DesignerSpacingDelta(delta) => {
                if let Some(ref mut d) = self.designer {
                    match &mut d.layout.kind {
                        LayoutKind::Grid(g) => {
                            g.spacing_px = (g.spacing_px + delta).clamp(0, 48);
                            g.show_spacing = g.spacing_px > 0;
                        }
                        LayoutKind::Canvas(c) => {
                            c.spacing_px = (c.spacing_px + delta).clamp(0, 48);
                            c.show_spacing = c.spacing_px > 0;
                        }
                        LayoutKind::None => {}
                    }
                }
                UiAction::None
            }
            HitAction::DesignerSplitVert => {
                if let Some(ref mut d) = self.designer
                    && let LayoutKind::Grid(ref mut g) = d.layout.kind
                {
                    g.split_zone_vertical(d.selected_zone);
                }
                UiAction::None
            }
            HitAction::DesignerSplitHoriz => {
                if let Some(ref mut d) = self.designer
                    && let LayoutKind::Grid(ref mut g) = d.layout.kind
                {
                    g.split_zone_horizontal(d.selected_zone);
                }
                UiAction::None
            }
            HitAction::DesignerDeleteZone => {
                if let Some(ref mut d) = self.designer {
                    match &mut d.layout.kind {
                        LayoutKind::Grid(g) => {
                            if g.delete_zone(d.selected_zone) {
                                d.selected_zone = 0;
                            }
                        }
                        LayoutKind::Canvas(c) => {
                            if c.remove_zone(d.selected_zone) {
                                d.selected_zone = 0;
                            }
                        }
                        LayoutKind::None => {}
                    }
                }
                UiAction::None
            }
            HitAction::DesignerAddCanvasZone => {
                if let Some(ref mut d) = self.designer
                    && let LayoutKind::Canvas(ref mut c) = d.layout.kind
                {
                    c.add_default_zone();
                    d.selected_zone = c.zones.len() - 1;
                }
                UiAction::None
            }
            HitAction::DesignerZoneClick(idx) => {
                if let Some(ref mut d) = self.designer {
                    d.selected_zone = idx;
                }
                UiAction::None
            }
            HitAction::CycleModifier => {
                cfg.behavior.snap_modifier = match cfg.behavior.snap_modifier {
                    SnapModifier::Shift => SnapModifier::Ctrl,
                    SnapModifier::Ctrl => SnapModifier::Alt,
                    SnapModifier::Alt => SnapModifier::Always,
                    SnapModifier::Always => SnapModifier::Shift,
                };
                self.status_toast = Some("Settings saved".into());
                UiAction::ConfigChanged
            }
            HitAction::ToggleInvertModifier => {
                cfg.behavior.invert_modifier = !cfg.behavior.invert_modifier;
                UiAction::ConfigChanged
            }
            HitAction::ToggleSpanCtrl => {
                cfg.behavior.span_with_ctrl = !cfg.behavior.span_with_ctrl;
                UiAction::ConfigChanged
            }
            HitAction::ToggleSpanMiddleClick => {
                cfg.behavior.span_with_middle_click = !cfg.behavior.span_with_middle_click;
                UiAction::ConfigChanged
            }
            HitAction::ToggleSpanCrossing => {
                cfg.behavior.span_by_drag_crossing = !cfg.behavior.span_by_drag_crossing;
                UiAction::ConfigChanged
            }
            HitAction::ToggleRestoreUnsnap => {
                cfg.behavior.restore_size_on_unsnap = !cfg.behavior.restore_size_on_unsnap;
                UiAction::ConfigChanged
            }
            HitAction::ToggleZoneNumbers => {
                cfg.behavior.show_zone_numbers = !cfg.behavior.show_zone_numbers;
                UiAction::ConfigChanged
            }
            HitAction::ToggleFade => {
                cfg.behavior.fade_animation = !cfg.behavior.fade_animation;
                UiAction::ConfigChanged
            }
            HitAction::SpacingDelta(delta) => {
                cfg.behavior.default_spacing_px =
                    (cfg.behavior.default_spacing_px + delta).clamp(0, 40);
                UiAction::ConfigChanged
            }
            HitAction::RadiusDelta(delta) => {
                cfg.behavior.sensitivity_radius_px =
                    (cfg.behavior.sensitivity_radius_px + delta).clamp(0, 60);
                UiAction::ConfigChanged
            }
            HitAction::CycleOverlapAlgo => {
                cfg.behavior.overlapping_algorithm = match cfg.behavior.overlapping_algorithm {
                    OverlappingAlgorithm::Smallest => OverlappingAlgorithm::Largest,
                    OverlappingAlgorithm::Largest => OverlappingAlgorithm::Positional,
                    OverlappingAlgorithm::Positional => OverlappingAlgorithm::ClosestCenter,
                    OverlappingAlgorithm::ClosestCenter => OverlappingAlgorithm::Smallest,
                };
                UiAction::ConfigChanged
            }
            HitAction::CycleTheme => {
                cfg.theme.preset = match cfg.theme.preset {
                    ThemePreset::Dark => ThemePreset::MinimalBlueprint,
                    ThemePreset::MinimalBlueprint => ThemePreset::Custom,
                    ThemePreset::Custom => ThemePreset::Dark,
                };
                UiAction::ConfigChanged
            }
            HitAction::ToggleMatchAccent => {
                cfg.theme.match_windows_accent = !cfg.theme.match_windows_accent;
                UiAction::ConfigChanged
            }
            HitAction::ToggleIgnoreFullscreen => {
                cfg.exclusions.ignore_fullscreen = !cfg.exclusions.ignore_fullscreen;
                UiAction::ConfigChanged
            }
            HitAction::ToggleIgnoreNonResizable => {
                cfg.exclusions.ignore_non_resizable = !cfg.exclusions.ignore_non_resizable;
                UiAction::ConfigChanged
            }
            HitAction::ToggleStartup => UiAction::ToggleStartup,
            HitAction::ReloadConfig => UiAction::ReloadConfig,
            HitAction::OpenConfigFolder => UiAction::OpenConfigFolder,
        }
    }

    fn paint(
        &mut self,
        renderer: &D2DRenderer,
        cfg: &Config,
        monitors: &[MonitorSnapshot],
        accent_rgb: (u8, u8, u8),
        paused: bool,
    ) {
        let Some(rt) = self.ensure_rt(renderer) else {
            return;
        };

        self.hits.clear();
        let w = self.width as f32;
        let h = self.height as f32;
        let s = self.dpi_scale;

        let (ar, ag, ab) = (
            accent_rgb.0 as f32 / 255.0,
            accent_rgb.1 as f32 / 255.0,
            accent_rgb.2 as f32 / 255.0,
        );
        let accent = D2D1_COLOR_F { r: ar, g: ag, b: ab, a: 1.0 };
        let bg = D2D1_COLOR_F { r: 0.095, g: 0.098, b: 0.112, a: 1.0 };
        let surface = D2D1_COLOR_F { r: 0.135, g: 0.140, b: 0.158, a: 1.0 };
        let surface_hover = D2D1_COLOR_F { r: 0.175, g: 0.184, b: 0.210, a: 1.0 };
        let surface_sel = D2D1_COLOR_F { r: 0.165, g: 0.180, b: 0.215, a: 1.0 };
        let border = D2D1_COLOR_F { r: 0.24, g: 0.255, b: 0.29, a: 1.0 };
        let zone_fill = D2D1_COLOR_F { r: 0.21, g: 0.22, b: 0.255, a: 1.0 };
        let canvas_zone_fill = D2D1_COLOR_F { r: 0.11, g: 0.118, b: 0.135, a: 1.0 };
        let text_primary = D2D1_COLOR_F { r: 0.94, g: 0.95, b: 0.97, a: 1.0 };
        let text_muted = D2D1_COLOR_F { r: 0.62, g: 0.65, b: 0.70, a: 1.0 };
        let green = D2D1_COLOR_F { r: 0.18, g: 0.76, b: 0.45, a: 1.0 };
        let amber = D2D1_COLOR_F { r: 0.92, g: 0.62, b: 0.18, a: 1.0 };

        let hover = self.hover_pos;

        let end_hr = unsafe {
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.Clear(Some(&bg));

            let (
                Ok(b_accent),
                Ok(b_surface),
                Ok(b_hover),
                Ok(b_sel),
                Ok(b_border),
                Ok(b_zone),
                Ok(b_czone),
                Ok(b_text),
                Ok(b_muted),
                Ok(b_green),
                Ok(b_amber),
                Ok(b_accent_soft),
            ) = (
                brush(&rt, accent),
                brush(&rt, surface),
                brush(&rt, surface_hover),
                brush(&rt, surface_sel),
                brush(&rt, border),
                brush(&rt, zone_fill),
                brush(&rt, canvas_zone_fill),
                brush(&rt, text_primary),
                brush(&rt, text_muted),
                brush(&rt, green),
                brush(&rt, amber),
                brush(&rt, D2D1_COLOR_F { r: ar, g: ag, b: ab, a: 0.24 }),
            ) else {
                let _ = rt.EndDraw(None, None);
                return;
            };

            let (Ok(fmt_title), Ok(fmt_h2), Ok(fmt_body), Ok(fmt_small), Ok(fmt_center_lg), Ok(fmt_center_md), Ok(fmt_center_sm), Ok(fmt_right_sm)) = (
                text_fmt(renderer, 19.0 * s, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING),
                text_fmt(renderer, 17.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING),
                text_fmt(renderer, 13.0 * s, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING),
                text_fmt(renderer, 11.5 * s, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING),
                text_fmt(renderer, 24.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER),
                text_fmt(renderer, 13.0 * s, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER),
                text_fmt(renderer, 11.0 * s, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER),
                text_fmt(renderer, 11.5 * s, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING),
            ) else {
                let _ = rt.EndDraw(None, None);
                return;
            };

            let pad = 24.0 * s;

            // --- Header bar ---
            let badge = RectF::new(pad, 16.0 * s, pad + 30.0 * s, 46.0 * s);
            rt.FillRoundedRectangle(&badge.rr(7.0 * s), &b_accent);
            let p1 = RectF::new(badge.l + 5.0 * s, badge.t + 6.0 * s, badge.l + 17.0 * s, badge.b - 6.0 * s);
            let p2 = RectF::new(badge.l + 19.0 * s, badge.t + 6.0 * s, badge.r - 5.0 * s, badge.cy() - 1.5 * s);
            let p3 = RectF::new(badge.l + 19.0 * s, badge.cy() + 1.5 * s, badge.r - 5.0 * s, badge.b - 6.0 * s);
            rt.FillRoundedRectangle(&p1.rr(2.0 * s), &b_text);
            rt.FillRoundedRectangle(&p2.rr(1.5 * s), &b_text);
            rt.FillRoundedRectangle(&p3.rr(1.5 * s), &b_text);

            draw_text(&rt, "SnapZones", &fmt_title, RectF::new(badge.r + 10.0 * s, 14.0 * s, badge.r + 135.0 * s, 48.0 * s), &b_text);

            // Tabs
            let tab_y = 17.0 * s;
            let tab_h = 30.0 * s;
            let tab_l = RectF::new(badge.r + 138.0 * s, tab_y, badge.r + 224.0 * s, tab_y + tab_h);
            let tab_s = RectF::new(tab_l.r + 8.0 * s, tab_y, tab_l.r + 98.0 * s, tab_y + tab_h);
            draw_button(&rt, tab_l, "Layouts", &fmt_center_md, self.tab == MainTab::Layouts && self.designer.is_none(), hover, &b_sel, &b_surface, &b_hover, &b_accent, &b_border, &b_text, 6.0 * s);
            draw_button(&rt, tab_s, "Settings", &fmt_center_md, self.tab == MainTab::Settings && self.designer.is_none(), hover, &b_sel, &b_surface, &b_hover, &b_accent, &b_border, &b_text, 6.0 * s);
            self.hits.push(HitItem { rect: tab_l, action: HitAction::TabLayouts });
            self.hits.push(HitItem { rect: tab_s, action: HitAction::TabSettings });

            // Right header controls: Exit, Hide to Tray, Active/Paused pill
            let exit_r = RectF::new(w - pad - 68.0 * s, tab_y, w - pad, tab_y + tab_h);
            let hide_r = RectF::new(exit_r.l - 108.0 * s, tab_y, exit_r.l - 8.0 * s, tab_y + tab_h);
            let pause_r = RectF::new(hide_r.l - 116.0 * s, tab_y, hide_r.l - 8.0 * s, tab_y + tab_h);
            draw_button(&rt, exit_r, "Exit", &fmt_center_md, false, hover, &b_sel, &b_surface, &b_hover, &b_border, &b_border, &b_text, 6.0 * s);
            draw_button(&rt, hide_r, "Hide to Tray", &fmt_center_md, false, hover, &b_sel, &b_surface, &b_hover, &b_border, &b_border, &b_text, 6.0 * s);
            let status_fill = if paused { &b_amber } else { &b_green };
            rt.FillRoundedRectangle(&pause_r.rr(15.0 * s), status_fill);
            let dark_txt = brush(&rt, D2D1_COLOR_F { r: 0.05, g: 0.06, b: 0.08, a: 1.0 }).unwrap_or_else(|_| b_text.clone());
            draw_text(&rt, if paused { "Paused" } else { "Active" }, &fmt_center_md, pause_r, &dark_txt);

            self.hits.push(HitItem { rect: exit_r, action: HitAction::ExitApp });
            self.hits.push(HitItem { rect: hide_r, action: HitAction::HideToTray });
            self.hits.push(HitItem { rect: pause_r, action: HitAction::TogglePause });

            // Divider line
            rt.FillRectangle(&RectF::new(pad, 60.0 * s, w - pad, 61.0 * s).to_d2d(), &b_border);

            let content_top = 74.0 * s;
            let footer_top = h - 38.0 * s;

            // Main content area
            if self.designer.is_some() {
                self.paint_designer(
                    &rt,
                    renderer,
                    monitors,
                    RectF::new(pad, content_top, w - pad, footer_top - 8.0 * s),
                    s,
                    hover,
                    &b_surface,
                    &b_hover,
                    &b_sel,
                    &b_border,
                    &b_accent,
                    &b_accent_soft,
                    &b_text,
                    &b_muted,
                    &fmt_h2,
                    &fmt_center_md,
                    &fmt_center_lg,
                    &fmt_small,
                );
            } else {
                match self.tab {
                    MainTab::Layouts => {
                        self.paint_layouts_tab(
                            &rt,
                            cfg,
                            monitors,
                            RectF::new(pad, content_top, w - pad, footer_top - 8.0 * s),
                            s,
                            hover,
                            &b_surface,
                            &b_hover,
                            &b_sel,
                            &b_border,
                            &b_accent,
                            &b_zone,
                            &b_czone,
                            &b_text,
                            &b_muted,
                            &fmt_h2,
                            &fmt_body,
                            &fmt_small,
                            &fmt_center_lg,
                            &fmt_center_md,
                            &fmt_center_sm,
                        );
                    }
                    MainTab::Settings => {
                        self.paint_settings_tab(
                            &rt,
                            cfg,
                            RectF::new(pad, content_top, w - pad, footer_top - 8.0 * s),
                            s,
                            hover,
                            &b_surface,
                            &b_hover,
                            &b_sel,
                            &b_border,
                            &b_accent,
                            &b_text,
                            &b_muted,
                            &fmt_h2,
                            &fmt_body,
                            &fmt_small,
                            &fmt_center_md,
                        );
                    }
                }
            }

            // --- Footer ---
            rt.FillRectangle(&RectF::new(pad, footer_top, w - pad, footer_top + 1.0 * s).to_d2d(), &b_border);
            let hint = if paused {
                "Snapping paused — click Paused above to resume • Closing (×) hides to system tray"
            } else {
                "Hold Shift while dragging a window to snap • Closing (×) hides to system tray"
            };
            draw_text(&rt, hint, &fmt_small, RectF::new(pad, footer_top + 6.0 * s, w * 0.72, h - 4.0 * s), &b_muted);
            if let Some(ref toast) = self.status_toast {
                draw_text(&rt, toast, &fmt_right_sm, RectF::new(w * 0.65, footer_top + 6.0 * s, w - pad, h - 4.0 * s), &b_accent);
            }

            rt.EndDraw(None, None)
        };

        if let Err(err) = end_hr
            && err.code() == D2DERR_RECREATE_TARGET
        {
            self.rt = None;
            self.invalidate();
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn paint_layouts_tab(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        cfg: &Config,
        monitors: &[MonitorSnapshot],
        area: RectF,
        s: f32,
        hover: (f32, f32),
        b_surface: &ID2D1SolidColorBrush,
        b_hover: &ID2D1SolidColorBrush,
        b_sel: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_accent: &ID2D1SolidColorBrush,
        b_zone: &ID2D1SolidColorBrush,
        b_czone: &ID2D1SolidColorBrush,
        b_text: &ID2D1SolidColorBrush,
        b_muted: &ID2D1SolidColorBrush,
        fmt_h2: &IDWriteTextFormat,
        fmt_body: &IDWriteTextFormat,
        fmt_small: &IDWriteTextFormat,
        fmt_center_lg: &IDWriteTextFormat,
        fmt_center_md: &IDWriteTextFormat,
        fmt_center_sm: &IDWriteTextFormat,
    ) {
        unsafe {
            // Centered monitor selector cards (matching FancyZones Editor screenshot)
            let mon_count = monitors.len().max(1);
            let mc_w = 136.0 * s;
            let mc_h = 74.0 * s;
            let mc_gap = 12.0 * s;
            let total_w = mon_count as f32 * mc_w + (mon_count as f32 - 1.0) * mc_gap;
            let start_x = area.cx() - total_w * 0.5;
            for (idx, m) in monitors.iter().enumerate() {
                let x = start_x + idx as f32 * (mc_w + mc_gap);
                let mr = RectF::new(x, area.t, x + mc_w, area.t + mc_h);
                let is_sel = idx == self.selected_monitor;
                let is_hov = mr.contains(hover.0, hover.1);
                rt.FillRoundedRectangle(&mr.rr(6.0 * s), if is_sel { b_sel } else if is_hov { b_hover } else { b_surface });
                rt.DrawRoundedRectangle(&mr.rr(6.0 * s), if is_sel { b_accent } else { b_border }, if is_sel { 2.0 * s } else { 1.0 * s }, None);
                draw_text(rt, &m.index_1based.to_string(), fmt_center_lg, RectF::new(mr.l, mr.t + 6.0 * s, mr.r, mr.t + 36.0 * s), b_text);
                draw_text(rt, &format!("{} × {}", m.full_rect.width(), m.full_rect.height()), fmt_center_sm, RectF::new(mr.l, mr.t + 36.0 * s, mr.r, mr.t + 54.0 * s), b_muted);
                draw_text(rt, &format!("{}%", m.dpi_percent()), fmt_center_sm, RectF::new(mr.l, mr.t + 52.0 * s, mr.r, mr.b - 4.0 * s), b_muted);
                self.hits.push(HitItem { rect: mr, action: HitAction::SelectMonitor(idx) });
            }

            let active_id = monitors
                .get(self.selected_monitor)
                .or_else(|| monitors.first())
                .map(|m| resolve_layout_for_monitor(cfg, &m.device_id, m.is_vertical()).id)
                .unwrap_or_default();

            let layouts = all_layouts(cfg);
            let (templates, custom): (Vec<_>, Vec<_>) =
                layouts.into_iter().partition(|l| l.is_builtin);

            // Templates section
            let tpl_label_y = area.t + mc_h + 24.0 * s;
            draw_text(rt, "Templates", fmt_h2, RectF::new(area.l, tpl_label_y, area.l + 200.0 * s, tpl_label_y + 26.0 * s), b_text);

            let card_y = tpl_label_y + 34.0 * s;
            let gap = 12.0 * s;
            let count = templates.len().max(1) as f32;
            let card_w = ((area.w() - gap * (count - 1.0)) / count).min(176.0 * s).max(115.0 * s);
            let card_h = 122.0 * s;

            for (i, tpl) in templates.iter().enumerate() {
                let x = area.l + i as f32 * (card_w + gap);
                let cr = RectF::new(x, card_y, x + card_w, card_y + card_h);
                self.draw_layout_card(rt, tpl, cr, tpl.id == active_id, false, s, hover, b_surface, b_hover, b_sel, b_border, b_accent, b_zone, b_czone, b_text, b_muted, fmt_body, fmt_center_sm);
            }

            // Custom section
            let cust_label_y = card_y + card_h + 28.0 * s;
            draw_text(rt, "Custom", fmt_h2, RectF::new(area.l, cust_label_y, area.l + 200.0 * s, cust_label_y + 26.0 * s), b_text);

            let cust_y = cust_label_y + 34.0 * s;
            if custom.is_empty() {
                let icon_r = RectF::new(area.cx() - 22.0 * s, cust_y + 22.0 * s, area.cx() + 22.0 * s, cust_y + 68.0 * s);
                rt.DrawRoundedRectangle(&icon_r.rr(4.0 * s), b_border, 1.5 * s, None);
                rt.FillRectangle(&RectF::new(icon_r.cx() - 0.75 * s, icon_r.t, icon_r.cx() + 0.75 * s, icon_r.b).to_d2d(), b_border);
                rt.FillRectangle(&RectF::new(icon_r.cx(), icon_r.cy() - 0.75 * s, icon_r.r, icon_r.cy() + 0.75 * s).to_d2d(), b_border);
                draw_text(rt, "Create or duplicate a layout to get started", fmt_center_sm, RectF::new(area.l, cust_y + 78.0 * s, area.r, cust_y + 102.0 * s), b_muted);
            } else {
                let cw = 160.0 * s;
                let ch = 122.0 * s;
                let per_row = ((area.w() + gap) / (cw + gap)).floor().max(1.0) as usize;
                for (i, item) in custom.iter().enumerate() {
                    let row = i / per_row;
                    let col = i % per_row;
                    let x = area.l + col as f32 * (cw + gap);
                    let y = cust_y + row as f32 * (ch + 34.0 * s);
                    if y + ch > area.b - 48.0 * s {
                        break;
                    }
                    let cr = RectF::new(x, y, x + cw, y + ch);
                    self.draw_layout_card(rt, item, cr, item.id == active_id, true, s, hover, b_surface, b_hover, b_sel, b_border, b_accent, b_zone, b_czone, b_text, b_muted, fmt_body, fmt_center_sm);

                    let dup_r = RectF::new(cr.l, cr.b + 4.0 * s, cr.l + cw * 0.54, cr.b + 26.0 * s);
                    let del_r = RectF::new(dup_r.r + 6.0 * s, cr.b + 4.0 * s, cr.r, cr.b + 26.0 * s);
                    draw_button(rt, dup_r, "Duplicate", fmt_center_sm, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_muted, 4.0 * s);
                    draw_button(rt, del_r, "Delete", fmt_center_sm, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_muted, 4.0 * s);
                    self.hits.push(HitItem { rect: dup_r, action: HitAction::DuplicateLayout(item.id.clone()) });
                    self.hits.push(HitItem { rect: del_r, action: HitAction::DeleteCustomLayout(item.id.clone()) });
                }
            }

            // Bottom-right Create buttons (Grid & Canvas)
            let btn_h = 34.0 * s;
            let btn_y = area.b - btn_h;
            let new_grid_r = RectF::new(area.r - 172.0 * s, btn_y, area.r, btn_y + btn_h);
            let new_canvas_r = RectF::new(new_grid_r.l - 134.0 * s, btn_y, new_grid_r.l - 10.0 * s, btn_y + btn_h);
            rt.FillRoundedRectangle(&new_grid_r.rr(6.0 * s), b_accent);
            draw_text(rt, "+  Create Grid", fmt_center_md, new_grid_r, b_text);
            draw_button(rt, new_canvas_r, "+ Canvas", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 6.0 * s);
            self.hits.push(HitItem { rect: new_grid_r, action: HitAction::CreateNewGrid });
            self.hits.push(HitItem { rect: new_canvas_r, action: HitAction::CreateNewCanvas });
            let _ = fmt_small;
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_layout_card(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        layout: &LayoutDefinition,
        cr: RectF,
        is_active: bool,
        _is_custom: bool,
        s: f32,
        hover: (f32, f32),
        b_surface: &ID2D1SolidColorBrush,
        b_hover: &ID2D1SolidColorBrush,
        b_sel: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_accent: &ID2D1SolidColorBrush,
        b_zone: &ID2D1SolidColorBrush,
        b_czone: &ID2D1SolidColorBrush,
        b_text: &ID2D1SolidColorBrush,
        b_muted: &ID2D1SolidColorBrush,
        fmt_body: &IDWriteTextFormat,
        fmt_center_sm: &IDWriteTextFormat,
    ) {
        unsafe {
            let hovered = cr.contains(hover.0, hover.1);
            rt.FillRoundedRectangle(
                &cr.rr(6.0 * s),
                if is_active { b_sel } else if hovered { b_hover } else { b_surface },
            );
            rt.DrawRoundedRectangle(
                &cr.rr(6.0 * s),
                if is_active { b_accent } else { b_border },
                if is_active { 2.0 * s } else { 1.0 * s },
                None,
            );
            draw_text(rt, &layout.name, fmt_body, RectF::new(cr.l + 10.0 * s, cr.t + 6.0 * s, cr.r - 30.0 * s, cr.t + 28.0 * s), b_text);
            self.hits.push(HitItem { rect: cr, action: HitAction::AssignLayout(layout.id.clone()) });

            if !matches!(layout.kind, LayoutKind::None) {
                let er = RectF::new(cr.r - 28.0 * s, cr.t + 6.0 * s, cr.r - 6.0 * s, cr.t + 28.0 * s);
                if er.contains(hover.0, hover.1) {
                    rt.FillRoundedRectangle(&er.rr(4.0 * s), b_border);
                }
                draw_text(rt, "✎", fmt_center_sm, er, b_muted);
                self.hits.push(HitItem { rect: er, action: HitAction::EditLayout(layout.id.clone()) });
            }

            let tr = RectF::new(cr.l + 10.0 * s, cr.t + 34.0 * s, cr.r - 10.0 * s, cr.b - 10.0 * s);
            let px_tr = PixelRect::new(tr.l.round() as i32, tr.t.round() as i32, tr.r.round() as i32, tr.b.round() as i32);
            let zones = project_zones(layout, px_tr, 0.25 * s);
            if zones.is_empty() {
                rt.FillRoundedRectangle(&tr.rr(3.0 * s), b_zone);
            } else {
                let fill = if matches!(layout.kind, LayoutKind::Canvas(_)) { b_czone } else { b_zone };
                for z in zones {
                    let zr = RectF::new(z.left as f32, z.top as f32, z.right as f32, z.bottom as f32);
                    rt.FillRoundedRectangle(&zr.rr(2.0 * s), fill);
                    rt.DrawRoundedRectangle(&zr.rr(2.0 * s), b_border, 1.0 * s, None);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn paint_designer(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        _renderer: &D2DRenderer,
        monitors: &[MonitorSnapshot],
        area: RectF,
        s: f32,
        hover: (f32, f32),
        b_surface: &ID2D1SolidColorBrush,
        b_hover: &ID2D1SolidColorBrush,
        b_sel: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_accent: &ID2D1SolidColorBrush,
        b_accent_soft: &ID2D1SolidColorBrush,
        b_text: &ID2D1SolidColorBrush,
        b_muted: &ID2D1SolidColorBrush,
        fmt_h2: &IDWriteTextFormat,
        fmt_center_md: &IDWriteTextFormat,
        fmt_center_lg: &IDWriteTextFormat,
        fmt_small: &IDWriteTextFormat,
    ) {
        let Some(ref mut d) = self.designer else {
            return;
        };
        unsafe {
            // Top designer bar
            draw_text(rt, &format!("Editing: {}", d.layout.name), fmt_h2, RectF::new(area.l, area.t, area.l + 380.0 * s, area.t + 32.0 * s), b_text);
            let save_r = RectF::new(area.r - 126.0 * s, area.t, area.r, area.t + 32.0 * s);
            let cancel_r = RectF::new(save_r.l - 88.0 * s, area.t, save_r.l - 8.0 * s, area.t + 32.0 * s);
            rt.FillRoundedRectangle(&save_r.rr(6.0 * s), b_accent);
            draw_text(rt, "Save & Apply", fmt_center_md, save_r, b_text);
            draw_button(rt, cancel_r, "Cancel", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 6.0 * s);
            self.hits.push(HitItem { rect: save_r, action: HitAction::DesignerSave });
            self.hits.push(HitItem { rect: cancel_r, action: HitAction::DesignerCancel });

            // Toolbar
            let tb_y = area.t + 44.0 * s;
            let tb_h = 30.0 * s;
            let (show_sp, sp_px, is_grid) = match &d.layout.kind {
                LayoutKind::Grid(g) => (g.show_spacing, g.spacing_px, true),
                LayoutKind::Canvas(c) => (c.show_spacing, c.spacing_px, false),
                LayoutKind::None => (false, 0, true),
            };
            let sp_btn = RectF::new(area.l, tb_y, area.l + 116.0 * s, tb_y + tb_h);
            draw_button(rt, sp_btn, if show_sp { "Spacing: ON" } else { "Spacing: OFF" }, fmt_center_md, show_sp, hover, b_sel, b_surface, b_hover, b_accent, b_border, b_text, 5.0 * s);
            self.hits.push(HitItem { rect: sp_btn, action: HitAction::DesignerToggleSpacing });

            let minus_r = RectF::new(sp_btn.r + 8.0 * s, tb_y, sp_btn.r + 38.0 * s, tb_y + tb_h);
            let val_r = RectF::new(minus_r.r + 2.0 * s, tb_y, minus_r.r + 52.0 * s, tb_y + tb_h);
            let plus_r = RectF::new(val_r.r + 2.0 * s, tb_y, val_r.r + 32.0 * s, tb_y + tb_h);
            draw_button(rt, minus_r, "-", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 5.0 * s);
            draw_text(rt, &format!("{sp_px} px"), fmt_center_md, val_r, b_text);
            draw_button(rt, plus_r, "+", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 5.0 * s);
            self.hits.push(HitItem { rect: minus_r, action: HitAction::DesignerSpacingDelta(-2) });
            self.hits.push(HitItem { rect: plus_r, action: HitAction::DesignerSpacingDelta(2) });

            let mut bx = plus_r.r + 18.0 * s;
            if is_grid {
                let sv = RectF::new(bx, tb_y, bx + 104.0 * s, tb_y + tb_h);
                bx = sv.r + 8.0 * s;
                let sh = RectF::new(bx, tb_y, bx + 104.0 * s, tb_y + tb_h);
                bx = sh.r + 8.0 * s;
                let dz = RectF::new(bx, tb_y, bx + 104.0 * s, tb_y + tb_h);
                draw_button(rt, sv, "Split V", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 5.0 * s);
                draw_button(rt, sh, "Split H", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 5.0 * s);
                draw_button(rt, dz, "Delete Zone", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 5.0 * s);
                self.hits.push(HitItem { rect: sv, action: HitAction::DesignerSplitVert });
                self.hits.push(HitItem { rect: sh, action: HitAction::DesignerSplitHoriz });
                self.hits.push(HitItem { rect: dz, action: HitAction::DesignerDeleteZone });
                draw_text(rt, "Tip: Click a zone to select • Drag divider lines to resize", fmt_small, RectF::new(dz.r + 14.0 * s, tb_y, area.r, tb_y + tb_h), b_muted);
            } else {
                let add = RectF::new(bx, tb_y, bx + 108.0 * s, tb_y + tb_h);
                bx = add.r + 8.0 * s;
                let dz = RectF::new(bx, tb_y, bx + 108.0 * s, tb_y + tb_h);
                draw_button(rt, add, "+ Add Zone", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 5.0 * s);
                draw_button(rt, dz, "Delete Zone", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 5.0 * s);
                self.hits.push(HitItem { rect: add, action: HitAction::DesignerAddCanvasZone });
                self.hits.push(HitItem { rect: dz, action: HitAction::DesignerDeleteZone });
                draw_text(rt, "Tip: Drag zone to move • Drag corner square to resize", fmt_small, RectF::new(dz.r + 14.0 * s, tb_y, area.r, tb_y + tb_h), b_muted);
            }

            // Aspect-ratio monitor preview canvas
            let mon = monitors.get(self.selected_monitor).or_else(|| monitors.first());
            let aspect = mon
                .map(|m| m.full_rect.width() as f32 / m.full_rect.height().max(1) as f32)
                .unwrap_or(16.0 / 9.0)
                .clamp(0.5, 3.5);
            let avail = RectF::new(area.l, tb_y + tb_h + 18.0 * s, area.r, area.b);
            let (cw, ch) = if avail.w() / avail.h().max(1.0) > aspect {
                (avail.h() * aspect, avail.h())
            } else {
                (avail.w(), avail.w() / aspect)
            };
            let cr = RectF::new(avail.cx() - cw * 0.5, avail.cy() - ch * 0.5, avail.cx() + cw * 0.5, avail.cy() + ch * 0.5);
            d.canvas_rect = cr;
            rt.FillRoundedRectangle(&cr.rr(8.0 * s), b_surface);
            rt.DrawRoundedRectangle(&cr.rr(8.0 * s), b_border, 1.5 * s, None);

            let pr = PixelRect::new(cr.l.round() as i32, cr.t.round() as i32, cr.r.round() as i32, cr.b.round() as i32);
            let zones = project_zones(&d.layout, pr, s * 0.5);
            for (idx, z) in zones.iter().enumerate() {
                let zr = RectF::new(z.left as f32, z.top as f32, z.right as f32, z.bottom as f32);
                let is_sel = idx == d.selected_zone;
                rt.FillRoundedRectangle(&zr.rr(6.0 * s), if is_sel { b_accent_soft } else { b_hover });
                rt.DrawRoundedRectangle(&zr.rr(6.0 * s), if is_sel { b_accent } else { b_border }, if is_sel { 2.2 * s } else { 1.2 * s }, None);
                draw_text(rt, &format!("{}", idx + 1), fmt_center_lg, zr, b_text);
                if !is_grid {
                    let grip = RectF::new(zr.r - 14.0 * s, zr.b - 14.0 * s, zr.r - 2.0 * s, zr.b - 2.0 * s);
                    rt.FillRoundedRectangle(&grip.rr(2.0 * s), b_accent);
                }
                self.hits.push(HitItem { rect: zr, action: HitAction::DesignerZoneClick(idx) });
            }

            if let LayoutKind::Grid(ref grid) = d.layout.kind {
                let mut acc = 0u32;
                for &pct in grid.col_percents.iter().take(grid.cols.saturating_sub(1)) {
                    acc += pct;
                    let dx = cr.l + (acc as f32 / 10_000.0) * cr.w();
                    rt.FillRectangle(&RectF::new(dx - 1.0 * s, cr.t, dx + 1.0 * s, cr.b).to_d2d(), b_accent);
                }
                let mut acc_y = 0u32;
                for &pct in grid.row_percents.iter().take(grid.rows.saturating_sub(1)) {
                    acc_y += pct;
                    let dy = cr.t + (acc_y as f32 / 10_000.0) * cr.h();
                    rt.FillRectangle(&RectF::new(cr.l, dy - 1.0 * s, cr.r, dy + 1.0 * s).to_d2d(), b_accent);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn paint_settings_tab(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        cfg: &Config,
        area: RectF,
        s: f32,
        hover: (f32, f32),
        b_surface: &ID2D1SolidColorBrush,
        b_hover: &ID2D1SolidColorBrush,
        b_sel: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_accent: &ID2D1SolidColorBrush,
        b_text: &ID2D1SolidColorBrush,
        b_muted: &ID2D1SolidColorBrush,
        fmt_h2: &IDWriteTextFormat,
        fmt_body: &IDWriteTextFormat,
        fmt_small: &IDWriteTextFormat,
        fmt_center_md: &IDWriteTextFormat,
    ) {
        unsafe {
            let col_gap = 24.0 * s;
            let col_w = (area.w() - col_gap) * 0.5;
            let left_x = area.l;
            let right_x = area.l + col_w + col_gap;
            let row_h = 34.0 * s;

            draw_text(rt, "Behavior", fmt_h2, RectF::new(left_x, area.t, left_x + col_w, area.t + 26.0 * s), b_text);
            let mut y = area.t + 34.0 * s;

            self.draw_cycle_row(rt, left_x, y, col_w, row_h, "Drag modifier", &format!("{:?}", cfg.behavior.snap_modifier), HitAction::CycleModifier, s, hover, b_surface, b_hover, b_sel, b_border, b_accent, b_text, fmt_body, fmt_center_md);
            y += row_h + 6.0 * s;
            self.draw_toggle_row(rt, left_x, y, col_w, row_h, "Invert modifier (always show on drag)", cfg.behavior.invert_modifier, HitAction::ToggleInvertModifier, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            y += row_h + 6.0 * s;
            self.draw_toggle_row(rt, left_x, y, col_w, row_h, "Hold Ctrl to span multiple zones", cfg.behavior.span_with_ctrl, HitAction::ToggleSpanCtrl, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            y += row_h + 6.0 * s;
            self.draw_toggle_row(rt, left_x, y, col_w, row_h, "Middle-click toggles multi-zone span", cfg.behavior.span_with_middle_click, HitAction::ToggleSpanMiddleClick, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            y += row_h + 6.0 * s;
            self.draw_toggle_row(rt, left_x, y, col_w, row_h, "Span when dragging across boundaries", cfg.behavior.span_by_drag_crossing, HitAction::ToggleSpanCrossing, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            y += row_h + 6.0 * s;
            self.draw_toggle_row(rt, left_x, y, col_w, row_h, "Restore original size on unsnap", cfg.behavior.restore_size_on_unsnap, HitAction::ToggleRestoreUnsnap, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            y += row_h + 6.0 * s;
            self.draw_toggle_row(rt, left_x, y, col_w, row_h, "Show zone index numbers", cfg.behavior.show_zone_numbers, HitAction::ToggleZoneNumbers, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            y += row_h + 6.0 * s;
            self.draw_toggle_row(rt, left_x, y, col_w, row_h, "Smooth fade-in / fade-out", cfg.behavior.fade_animation, HitAction::ToggleFade, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            y += row_h + 6.0 * s;
            self.draw_stepper_row(rt, left_x, y, col_w, row_h, "Default spacing (px)", &cfg.behavior.default_spacing_px.to_string(), HitAction::SpacingDelta(-2), HitAction::SpacingDelta(2), s, hover, b_surface, b_hover, b_sel, b_border, b_text, fmt_body, fmt_center_md);
            y += row_h + 6.0 * s;
            self.draw_stepper_row(rt, left_x, y, col_w, row_h, "Border sensitivity (px)", &cfg.behavior.sensitivity_radius_px.to_string(), HitAction::RadiusDelta(-4), HitAction::RadiusDelta(4), s, hover, b_surface, b_hover, b_sel, b_border, b_text, fmt_body, fmt_center_md);

            // Right column
            draw_text(rt, "Appearance, Exclusions & System", fmt_h2, RectF::new(right_x, area.t, right_x + col_w, area.t + 26.0 * s), b_text);
            let mut ry = area.t + 34.0 * s;

            self.draw_cycle_row(rt, right_x, ry, col_w, row_h, "Overlay theme", &format!("{:?}", cfg.theme.preset), HitAction::CycleTheme, s, hover, b_surface, b_hover, b_sel, b_border, b_accent, b_text, fmt_body, fmt_center_md);
            ry += row_h + 6.0 * s;
            self.draw_cycle_row(rt, right_x, ry, col_w, row_h, "Overlap priority", &format!("{:?}", cfg.behavior.overlapping_algorithm), HitAction::CycleOverlapAlgo, s, hover, b_surface, b_hover, b_sel, b_border, b_accent, b_text, fmt_body, fmt_center_md);
            ry += row_h + 6.0 * s;
            self.draw_toggle_row(rt, right_x, ry, col_w, row_h, "Match Windows accent color", cfg.theme.match_windows_accent, HitAction::ToggleMatchAccent, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            ry += row_h + 6.0 * s;
            self.draw_toggle_row(rt, right_x, ry, col_w, row_h, "Ignore fullscreen apps & games", cfg.exclusions.ignore_fullscreen, HitAction::ToggleIgnoreFullscreen, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            ry += row_h + 6.0 * s;
            self.draw_toggle_row(rt, right_x, ry, col_w, row_h, "Ignore non-resizable dialogs", cfg.exclusions.ignore_non_resizable, HitAction::ToggleIgnoreNonResizable, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            ry += row_h + 6.0 * s;
            let startup = is_startup_enabled();
            self.draw_toggle_row(rt, right_x, ry, col_w, row_h, "Start with Windows (in tray)", startup, HitAction::ToggleStartup, s, hover, b_surface, b_hover, b_border, b_accent, b_text, fmt_body);
            ry += row_h + 14.0 * s;

            // Config actions
            let b_open = RectF::new(right_x, ry, right_x + (col_w - 10.0 * s) * 0.5, ry + 34.0 * s);
            let b_rel = RectF::new(b_open.r + 10.0 * s, ry, right_x + col_w, ry + 34.0 * s);
            draw_button(rt, b_open, "Open Config Folder", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 6.0 * s);
            draw_button(rt, b_rel, "Reload config.toml", fmt_center_md, false, hover, b_sel, b_surface, b_hover, b_border, b_border, b_text, 6.0 * s);
            self.hits.push(HitItem { rect: b_open, action: HitAction::OpenConfigFolder });
            self.hits.push(HitItem { rect: b_rel, action: HitAction::ReloadConfig });
            ry += 50.0 * s;

            // Hotkeys cheat sheet card
            let hk_card = RectF::new(right_x, ry, right_x + col_w, (ry + 150.0 * s).min(area.b));
            rt.FillRoundedRectangle(&hk_card.rr(8.0 * s), b_surface);
            rt.DrawRoundedRectangle(&hk_card.rr(8.0 * s), b_border, 1.0 * s, None);
            draw_text(rt, "Hotkeys", fmt_h2, RectF::new(hk_card.l + 14.0 * s, hk_card.t + 10.0 * s, hk_card.r - 14.0 * s, hk_card.t + 34.0 * s), b_text);
            let mod_name = format!("{:?}", cfg.behavior.snap_modifier);
            let lines = [
                format!("{mod_name} + Drag  —  Show zones & snap"),
                "Ctrl + Drag modifier  —  Span multiple zones".to_string(),
                format!("{}  —  Open / focus SnapZones", cfg.hotkeys.open_editor.display()),
                format!("{}  —  Quick Layout Switcher", cfg.hotkeys.quick_switcher.display()),
                format!(
                    "{} / {}  —  Prev / Next zone",
                    cfg.hotkeys.prev_zone.display(),
                    cfg.hotkeys.next_zone.display()
                ),
                format!(
                    "{}  —  Restore  |  Num 1..9: {}",
                    cfg.hotkeys.restore_size.display(),
                    if cfg.hotkeys.enable_number_hotkeys { "ON" } else { "OFF" }
                ),
            ];
            for (i, line) in lines.iter().enumerate() {
                let ly = hk_card.t + 38.0 * s + i as f32 * 18.0 * s;
                if ly + 16.0 * s > hk_card.b {
                    break;
                }
                draw_text(rt, line, fmt_small, RectF::new(hk_card.l + 14.0 * s, ly, hk_card.r - 14.0 * s, ly + 18.0 * s), b_muted);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_toggle_row(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        on: bool,
        action: HitAction,
        s: f32,
        hover: (f32, f32),
        b_surface: &ID2D1SolidColorBrush,
        b_hover: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_accent: &ID2D1SolidColorBrush,
        b_text: &ID2D1SolidColorBrush,
        fmt_body: &IDWriteTextFormat,
    ) {
        let rr = RectF::new(x, y, x + w, y + h);
        unsafe {
            rt.FillRoundedRectangle(&rr.rr(6.0 * s), if rr.contains(hover.0, hover.1) { b_hover } else { b_surface });
            rt.DrawRoundedRectangle(&rr.rr(6.0 * s), b_border, 0.8 * s, None);
            draw_text(rt, label, fmt_body, RectF::new(x + 12.0 * s, y, x + w - 58.0 * s, y + h), b_text);
            let pill = RectF::new(x + w - 50.0 * s, y + h * 0.5 - 10.0 * s, x + w - 12.0 * s, y + h * 0.5 + 10.0 * s);
            rt.FillRoundedRectangle(&pill.rr(10.0 * s), if on { b_accent } else { b_border });
            let kx = if on { pill.r - 10.0 * s } else { pill.l + 10.0 * s };
            let knob = RectF::new(kx - 7.0 * s, pill.cy() - 7.0 * s, kx + 7.0 * s, pill.cy() + 7.0 * s);
            rt.FillRoundedRectangle(&knob.rr(7.0 * s), b_text);
        }
        self.hits.push(HitItem { rect: rr, action });
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_cycle_row(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        value: &str,
        action: HitAction,
        s: f32,
        hover: (f32, f32),
        b_surface: &ID2D1SolidColorBrush,
        b_hover: &ID2D1SolidColorBrush,
        b_sel: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_accent: &ID2D1SolidColorBrush,
        b_text: &ID2D1SolidColorBrush,
        fmt_body: &IDWriteTextFormat,
        fmt_center_md: &IDWriteTextFormat,
    ) {
        let rr = RectF::new(x, y, x + w, y + h);
        unsafe {
            rt.FillRoundedRectangle(&rr.rr(6.0 * s), b_surface);
            rt.DrawRoundedRectangle(&rr.rr(6.0 * s), b_border, 0.8 * s, None);
            draw_text(rt, label, fmt_body, RectF::new(x + 12.0 * s, y, x + w - 144.0 * s, y + h), b_text);
            let pill = RectF::new(x + w - 138.0 * s, y + 4.0 * s, x + w - 8.0 * s, y + h - 4.0 * s);
            draw_button(rt, pill, value, fmt_center_md, false, hover, b_sel, b_hover, b_sel, b_accent, b_accent, b_text, 5.0 * s);
        }
        self.hits.push(HitItem { rect: rr, action });
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_stepper_row(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        value: &str,
        dec: HitAction,
        inc: HitAction,
        s: f32,
        hover: (f32, f32),
        b_surface: &ID2D1SolidColorBrush,
        b_hover: &ID2D1SolidColorBrush,
        b_sel: &ID2D1SolidColorBrush,
        b_border: &ID2D1SolidColorBrush,
        b_text: &ID2D1SolidColorBrush,
        fmt_body: &IDWriteTextFormat,
        fmt_center_md: &IDWriteTextFormat,
    ) {
        let rr = RectF::new(x, y, x + w, y + h);
        let minus = RectF::new(x + w - 112.0 * s, y + 4.0 * s, x + w - 82.0 * s, y + h - 4.0 * s);
        let val_r = RectF::new(minus.r + 2.0 * s, y, minus.r + 44.0 * s, y + h);
        let plus = RectF::new(val_r.r + 2.0 * s, y + 4.0 * s, x + w - 8.0 * s, y + h - 4.0 * s);
        unsafe {
            rt.FillRoundedRectangle(&rr.rr(6.0 * s), b_surface);
            rt.DrawRoundedRectangle(&rr.rr(6.0 * s), b_border, 0.8 * s, None);
            draw_text(rt, label, fmt_body, RectF::new(x + 12.0 * s, y, minus.l - 6.0 * s, y + h), b_text);
            draw_button(rt, minus, "-", fmt_center_md, false, hover, b_sel, b_hover, b_sel, b_border, b_border, b_text, 4.0 * s);
            draw_text(rt, value, fmt_center_md, val_r, b_text);
            draw_button(rt, plus, "+", fmt_center_md, false, hover, b_sel, b_hover, b_sel, b_border, b_border, b_text, 4.0 * s);
        }
        self.hits.push(HitItem { rect: minus, action: dec });
        self.hits.push(HitItem { rect: plus, action: inc });
    }
}

unsafe fn brush(
    rt: &ID2D1HwndRenderTarget,
    color: D2D1_COLOR_F,
) -> Result<ID2D1SolidColorBrush, windows::core::Error> {
    unsafe { rt.CreateSolidColorBrush(&color, None) }
}

fn text_fmt(
    renderer: &D2DRenderer,
    size_px: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat, windows::core::Error> {
    unsafe {
        let fmt = renderer.dwrite().CreateTextFormat(
            w!("Segoe UI"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size_px,
            w!("en-US"),
        )?;
        let _ = fmt.SetTextAlignment(align);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        Ok(fmt)
    }
}

unsafe fn draw_text(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: RectF,
    brush: &ID2D1SolidColorBrush,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(
            &wide,
            fmt,
            &rect.to_d2d(),
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            Default::default(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_button(
    rt: &ID2D1HwndRenderTarget,
    rect: RectF,
    label: &str,
    fmt: &IDWriteTextFormat,
    active: bool,
    hover: (f32, f32),
    b_sel: &ID2D1SolidColorBrush,
    b_surface: &ID2D1SolidColorBrush,
    b_hover: &ID2D1SolidColorBrush,
    b_border_active: &ID2D1SolidColorBrush,
    b_border: &ID2D1SolidColorBrush,
    b_text: &ID2D1SolidColorBrush,
    radius: f32,
) {
    let hovered = rect.contains(hover.0, hover.1);
    unsafe {
        rt.FillRoundedRectangle(
            &rect.rr(radius),
            if active { b_sel } else if hovered { b_hover } else { b_surface },
        );
        rt.DrawRoundedRectangle(
            &rect.rr(radius),
            if active { b_border_active } else { b_border },
            if active { 1.5 } else { 1.0 },
            None,
        );
        draw_text(rt, label, fmt, rect, b_text);
    }
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => {
            let owner = MAIN_OWNER.load(std::sync::atomic::Ordering::Acquire);
            if owner != 0 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(HWND(owner as *mut _)),
                        crate::win32::WM_APP_MAIN_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            } else {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let owner = MAIN_OWNER.load(std::sync::atomic::Ordering::Acquire);
            if owner != 0 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(HWND(owner as *mut _)),
                        crate::win32::WM_APP_MAIN_SIZE,
                        wparam,
                        lparam,
                    );
                }
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            if lparam.0 != 0 {
                let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize.x = 840;
                info.ptMinTrackSize.y = 540;
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
