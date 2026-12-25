use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_TOPMOST, RegisterClassW, SW_HIDE, SW_SHOW,
    SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow, WM_ACTIVATE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::w;

use crate::layout::{LayoutDefinition, PixelRect, project_zones};
use crate::overlay::renderer::{D2DRenderer, LayeredSurface};
use crate::win32::guards::HwndGuard;
use crate::win32::monitor::MonitorSnapshot;

const WA_INACTIVE: usize = 0;

/// Fast Direct2D Quick Layout Switcher popup (`Win + Alt + Z`).
/// Shows miniature previews of every template + custom layout; supports click, arrows+Enter,
/// number keys `1..9`, and Escape / focus-loss dismiss.
pub struct QuickSwitcher {
    hwnd: HwndGuard,
    surface: Option<LayeredSurface>,
    layouts: Vec<LayoutDefinition>,
    selected_idx: usize,
    monitor_rect: PixelRect,
    dpi_scale: f32,
    visible: bool,
    popup_rect: PixelRect,
    card_rects: Vec<PixelRect>,
    accent_rgb: (u8, u8, u8),
}

static SWITCHER_OWNER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

impl QuickSwitcher {
    pub fn create(owner_hwnd: HWND) -> Result<Self, windows::core::Error> {
        SWITCHER_OWNER.store(owner_hwnd.0 as isize, std::sync::atomic::Ordering::Release);
        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(switcher_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: w!("SnapZonesSwitcher"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("SnapZonesSwitcher"),
                w!("SnapZones Quick Switcher"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        Ok(Self {
            hwnd: HwndGuard(hwnd),
            surface: None,
            layouts: Vec::new(),
            selected_idx: 0,
            monitor_rect: PixelRect::default(),
            dpi_scale: 1.0,
            visible: false,
            popup_rect: PixelRect::default(),
            card_rects: Vec::new(),
            accent_rgb: (0x3B, 0x9E, 0xFF),
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd.0
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn selected_layout_id(&self) -> Option<&str> {
        self.layouts.get(self.selected_idx).map(|l| l.id.as_str())
    }

    pub fn show(
        &mut self,
        renderer: &D2DRenderer,
        monitor: &MonitorSnapshot,
        layouts: Vec<LayoutDefinition>,
        active_layout_id: &str,
        accent_rgb: (u8, u8, u8),
    ) {
        if layouts.is_empty() {
            return;
        }
        self.layouts = layouts;
        self.selected_idx = self
            .layouts
            .iter()
            .position(|l| l.id == active_layout_id)
            .unwrap_or(0);
        self.monitor_rect = monitor.work_rect;
        self.dpi_scale = monitor.dpi_scale;
        self.accent_rgb = accent_rgb;

        self.compute_geometry();
        self.render(renderer);

        unsafe {
            let _ = SetWindowPos(
                self.hwnd.0,
                Some(HWND_TOPMOST),
                self.popup_rect.left,
                self.popup_rect.top,
                self.popup_rect.width(),
                self.popup_rect.height(),
                SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(self.hwnd.0, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd.0);
            let _ = SetFocus(Some(self.hwnd.0));
        }
        self.visible = true;
    }

    pub fn hide(&mut self) {
        if self.visible {
            unsafe {
                let _ = ShowWindow(self.hwnd.0, SW_HIDE);
            }
            self.visible = false;
        }
        self.surface = None;
    }

    /// Returns `Some(layout_id)` if a selection should be applied immediately.
    pub fn handle_message(
        &mut self,
        renderer: &D2DRenderer,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<String> {
        if !self.visible {
            return None;
        }
        match msg {
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == WA_INACTIVE {
                    self.hide();
                }
                None
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    self.hide();
                    None
                } else if vk == VK_RIGHT.0 {
                    self.selected_idx = (self.selected_idx + 1) % self.layouts.len();
                    self.render(renderer);
                    None
                } else if vk == VK_LEFT.0 {
                    self.selected_idx =
                        (self.selected_idx + self.layouts.len() - 1) % self.layouts.len();
                    self.render(renderer);
                    None
                } else if vk == VK_RETURN.0 {
                    let chosen = self.selected_layout_id().map(str::to_string);
                    self.hide();
                    chosen
                } else if (b'1' as u16..=b'9' as u16).contains(&vk) {
                    let idx = (vk - b'1' as u16) as usize;
                    if let Some(layout) = self.layouts.get(idx) {
                        let chosen = Some(layout.id.clone());
                        self.hide();
                        chosen
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if let Some(pos) = self.card_rects.iter().position(|r| r.contains(x, y))
                    && pos != self.selected_idx
                {
                    self.selected_idx = pos;
                    self.render(renderer);
                }
                None
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let chosen = self
                    .card_rects
                    .iter()
                    .position(|r| r.contains(x, y))
                    .and_then(|pos| self.layouts.get(pos).map(|l| l.id.clone()));
                self.hide();
                chosen
            }
            _ => None,
        }
    }

    fn compute_geometry(&mut self) {
        let s = self.dpi_scale;
        let card_w = (128.0 * s).round() as i32;
        let card_h = (92.0 * s).round() as i32;
        let gap = (12.0 * s).round() as i32;
        let pad = (18.0 * s).round() as i32;
        let title_h = (32.0 * s).round() as i32;

        let max_cols = ((self.monitor_rect.width() - pad * 4) / (card_w + gap)).clamp(2, 6) as usize;
        let cols = self.layouts.len().clamp(1, max_cols);
        let rows = self.layouts.len().div_ceil(cols);

        let popup_w = pad * 2 + cols as i32 * card_w + (cols as i32 - 1) * gap;
        let popup_h = pad * 2 + title_h + rows as i32 * card_h + (rows as i32 - 1) * gap;
        let cx = self.monitor_rect.left + (self.monitor_rect.width() - popup_w) / 2;
        let cy = self.monitor_rect.top + (self.monitor_rect.height() - popup_h) / 2;
        self.popup_rect = PixelRect::new(cx, cy, cx + popup_w, cy + popup_h);

        self.card_rects.clear();
        for idx in 0..self.layouts.len() {
            let r = (idx / cols) as i32;
            let c = (idx % cols) as i32;
            let x = pad + c * (card_w + gap);
            let y = pad + title_h + r * (card_h + gap);
            self.card_rects.push(PixelRect::new(x, y, x + card_w, y + card_h));
        }
    }

    fn render(&mut self, renderer: &D2DRenderer) {
        let w = self.popup_rect.width().max(1);
        let h = self.popup_rect.height().max(1);
        if self.surface.as_ref().is_none_or(|s| s.width != w || s.height != h) {
            self.surface = LayeredSurface::new(w, h).ok();
        }
        let Some(ref surface) = self.surface else {
            return;
        };

        let s = self.dpi_scale;
        let (ar, ag, ab) = (
            self.accent_rgb.0 as f32 / 255.0,
            self.accent_rgb.1 as f32 / 255.0,
            self.accent_rgb.2 as f32 / 255.0,
        );

        let sub = windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        unsafe {
            let rt = renderer.rt();
            if rt.BindDC(surface.hdc(), &sub).is_err() {
                return;
            }
            rt.BeginDraw();
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let (Ok(bg_b), Ok(border_b), Ok(card_b), Ok(card_sel_b), Ok(zone_b), Ok(text_b), Ok(muted_b), Ok(title_fmt), Ok(label_fmt)) = (
                renderer.create_brush(D2D1_COLOR_F { r: 0.11, g: 0.12, b: 0.14, a: 0.96 }),
                renderer.create_brush(D2D1_COLOR_F { r: 0.28, g: 0.31, b: 0.36, a: 0.90 }),
                renderer.create_brush(D2D1_COLOR_F { r: 0.16, g: 0.17, b: 0.20, a: 1.0 }),
                renderer.create_brush(D2D1_COLOR_F { r: ar, g: ag, b: ab, a: 1.0 }),
                renderer.create_brush(D2D1_COLOR_F { r: 0.26, g: 0.29, b: 0.35, a: 0.95 }),
                renderer.create_brush(D2D1_COLOR_F { r: 0.95, g: 0.96, b: 0.98, a: 1.0 }),
                renderer.create_brush(D2D1_COLOR_F { r: 0.65, g: 0.68, b: 0.74, a: 1.0 }),
                renderer.create_text_format(14.0 * s),
                renderer.create_text_format(11.0 * s),
            ) else {
                let _ = rt.EndDraw(None, None);
                return;
            };

            let panel = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 1.0,
                    top: 1.0,
                    right: w as f32 - 1.0,
                    bottom: h as f32 - 1.0,
                },
                radiusX: 12.0 * s,
                radiusY: 12.0 * s,
            };
            rt.FillRoundedRectangle(&panel, &bg_b);
            rt.DrawRoundedRectangle(&panel, &border_b, 1.5 * s, None);

            let title: Vec<u16> = "Switch Layout  (1-9 • Arrows • Enter • Esc)"
                .encode_utf16()
                .collect();
            let title_rect = D2D_RECT_F {
                left: 16.0 * s,
                top: 12.0 * s,
                right: w as f32 - 16.0 * s,
                bottom: 42.0 * s,
            };
            rt.DrawText(&title, &title_fmt, &title_rect, &muted_b, D2D1_DRAW_TEXT_OPTIONS_NONE, Default::default());

            for (idx, (layout, card)) in self.layouts.iter().zip(self.card_rects.iter()).enumerate() {
                let sel = idx == self.selected_idx;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: card.left as f32,
                        top: card.top as f32,
                        right: card.right as f32,
                        bottom: card.bottom as f32,
                    },
                    radiusX: 8.0 * s,
                    radiusY: 8.0 * s,
                };
                rt.FillRoundedRectangle(&rr, &card_b);
                rt.DrawRoundedRectangle(
                    &rr,
                    if sel { &card_sel_b } else { &border_b },
                    if sel { 2.2 * s } else { 1.0 * s },
                    None,
                );

                // Miniature thumbnail area.
                let thumb = PixelRect::new(
                    card.left + (10.0 * s) as i32,
                    card.top + (24.0 * s) as i32,
                    card.right - (10.0 * s) as i32,
                    card.bottom - (10.0 * s) as i32,
                );
                let zones = project_zones(layout, thumb, 0.35);
                if zones.is_empty() {
                    let nr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: thumb.left as f32,
                            top: thumb.top as f32,
                            right: thumb.right as f32,
                            bottom: thumb.bottom as f32,
                        },
                        radiusX: 3.0 * s,
                        radiusY: 3.0 * s,
                    };
                    rt.DrawRoundedRectangle(&nr, &border_b, 1.0 * s, None);
                } else {
                    for z in zones {
                        let zr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: z.left as f32,
                                top: z.top as f32,
                                right: z.right as f32,
                                bottom: z.bottom as f32,
                            },
                            radiusX: 2.5 * s,
                            radiusY: 2.5 * s,
                        };
                        rt.FillRoundedRectangle(&zr, &zone_b);
                        rt.DrawRoundedRectangle(&zr, if sel { &card_sel_b } else { &border_b }, 0.9 * s, None);
                    }
                }

                let name_str = if idx < 9 {
                    format!("{}. {}", idx + 1, layout.name)
                } else {
                    layout.name.clone()
                };
                let label: Vec<u16> = name_str.encode_utf16().collect();
                let label_rect = D2D_RECT_F {
                    left: card.left as f32 + 4.0 * s,
                    top: card.top as f32 + 3.0 * s,
                    right: card.right as f32 - 4.0 * s,
                    bottom: card.top as f32 + 22.0 * s,
                };
                rt.DrawText(&label, &label_fmt, &label_rect, &text_b, D2D1_DRAW_TEXT_OPTIONS_NONE, Default::default());
            }

            let _ = rt.EndDraw(None, None);
        }

        surface.present(self.hwnd.0, self.popup_rect.left, self.popup_rect.top, 1.0);
    }
}

unsafe extern "system" fn switcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_ACTIVATE && (wparam.0 & 0xFFFF) == WA_INACTIVE {
        let owner = SWITCHER_OWNER.load(std::sync::atomic::Ordering::Acquire);
        if owner != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(HWND(owner as *mut _)),
                    crate::win32::WM_APP_SWITCHER_DEACTIVATE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
