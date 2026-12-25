use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::w;

use crate::config::{ThemeConfig, ThemePreset};
use crate::layout::PixelRect;
use crate::win32::guards::{BitmapGuard, MemoryDcGuard};

#[derive(Debug, Clone, Copy)]
pub struct OverlayVisualStyle {
    pub preset: ThemePreset,
    pub accent_rgb: (u8, u8, u8),
    pub zone_opacity: f32,
    pub highlight_opacity: f32,
    pub corner_radius: f32,
    pub show_zone_numbers: bool,
}

impl OverlayVisualStyle {
    pub fn from_config(theme: &ThemeConfig, accent_rgb: (u8, u8, u8), show_zone_numbers: bool) -> Self {
        Self {
            preset: theme.preset,
            accent_rgb,
            zone_opacity: theme.zone_opacity.clamp(0.05, 0.85),
            highlight_opacity: theme.highlight_opacity.clamp(0.10, 0.95),
            corner_radius: theme.corner_radius.clamp(0.0, 28.0),
            show_zone_numbers,
        }
    }
}

/// Premultiplied 32-bit BGRA DIB surface bound to Direct2D DC render target.
/// Allocated strictly while the overlay is visible and released on hide so idle RAM stays tiny.
pub struct LayeredSurface {
    pub width: i32,
    pub height: i32,
    // Declare `_bitmap` before `dc` so Rust drops `_bitmap` first after `Drop` re-selects `old_obj`.
    _bitmap: BitmapGuard,
    dc: MemoryDcGuard,
    old_obj: HGDIOBJ,
}

impl LayeredSurface {
    pub fn new(width: i32, height: i32) -> Result<Self, windows::core::Error> {
        let w = width.max(1);
        let h = height.max(1);

        // SAFETY: Passing None creates a memory DC compatible with the primary screen.
        let hdc = unsafe { CreateCompatibleDC(None) };
        if hdc.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        let dc = MemoryDcGuard(hdc);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
        // SAFETY: `bmi` is a valid top-down 32bpp header and `bits` receives the pixel buffer pointer.
        let hbmp = unsafe { CreateDIBSection(Some(dc.0), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)? };
        let bitmap = BitmapGuard(hbmp);
        // SAFETY: Selecting our newly created DIB into our exclusive memory DC.
        let old_obj = unsafe { SelectObject(dc.0, HGDIOBJ(bitmap.0.0)) };

        Ok(Self {
            width: w,
            height: h,
            _bitmap: bitmap,
            dc,
            old_obj,
        })
    }

    pub fn hdc(&self) -> windows::Win32::Graphics::Gdi::HDC {
        self.dc.0
    }

    pub fn present(&self, hwnd: HWND, screen_x: i32, screen_y: i32, master_alpha: f32) {
        let alpha_byte = (master_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        let pt_dst = POINT {
            x: screen_x,
            y: screen_y,
        };
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: 0, // AC_SRC_OVER
            BlendFlags: 0,
            SourceConstantAlpha: alpha_byte,
            AlphaFormat: 1, // AC_SRC_ALPHA (premultiplied alpha)
        };

        // SAFETY: All stack structs are valid and `self.dc.0` contains our selected 32bpp DIB.
        unsafe {
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&pt_dst),
                Some(&size),
                Some(self.dc.0),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        // Restore previous GDI object before `bitmap` and `dc` are dropped in declaration order.
        if !self.dc.0.is_invalid() && !self.old_obj.0.is_null() {
            unsafe {
                let _ = SelectObject(self.dc.0, self.old_obj);
            }
        }
    }
}

/// Shared Direct2D & DirectWrite factory container for crisp anti-aliased rendering.
pub struct D2DRenderer {
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    render_target: ID2D1DCRenderTarget,
}

impl D2DRenderer {
    pub fn new() -> Result<Self, windows::core::Error> {
        // SAFETY: Single-threaded D2D factory matches our main UI message-loop thread.
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        // SAFETY: Shared DirectWrite factory is thread-safe and lightweight.
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        let render_target = unsafe { d2d_factory.CreateDCRenderTarget(&rt_props)? };

        Ok(Self {
            d2d_factory,
            dwrite_factory,
            render_target,
        })
    }

    pub fn dwrite(&self) -> &IDWriteFactory {
        &self.dwrite_factory
    }

    pub fn rt(&self) -> &ID2D1DCRenderTarget {
        &self.render_target
    }

    pub fn factory(&self) -> &ID2D1Factory {
        &self.d2d_factory
    }

    /// Creates a centered Segoe UI text format scaled for the monitor DPI.
    pub fn create_text_format(
        &self,
        font_size_px: f32,
    ) -> Result<IDWriteTextFormat, windows::core::Error> {
        unsafe {
            let fmt = self.dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size_px,
                w!("en-US"),
            )?;
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            Ok(fmt)
        }
    }

    pub fn create_brush(&self, color: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush, windows::core::Error> {
        unsafe { self.render_target.CreateSolidColorBrush(&color, None) }
    }

    /// Draws all layout zones onto `surface` relative to `origin_x/origin_y` (the monitor's top-left).
    pub fn render_zones(
        &self,
        surface: &LayeredSurface,
        monitor_origin: (i32, i32),
        zones: &[PixelRect],
        highlighted: &[usize],
        dpi_scale: f32,
        style: OverlayVisualStyle,
    ) -> Result<(), windows::core::Error> {
        let sub_rect = RECT {
            left: 0,
            top: 0,
            right: surface.width,
            bottom: surface.height,
        };
        // SAFETY: `surface.hdc()` holds a valid 32bpp DIB covering `sub_rect`.
        unsafe {
            self.render_target.BindDC(surface.hdc(), &sub_rect)?;
            self.render_target.BeginDraw();
            self.render_target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.render_target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let (ar, ag, ab) = (
                style.accent_rgb.0 as f32 / 255.0,
                style.accent_rgb.1 as f32 / 255.0,
                style.accent_rgb.2 as f32 / 255.0,
            );

            let (idle_fill, active_fill, idle_border, active_border, text_color) =
                match style.preset {
                    ThemePreset::MinimalBlueprint => (
                        D2D1_COLOR_F { r: 0.04, g: 0.14, b: 0.28, a: (style.zone_opacity * 0.9).clamp(0.0, 1.0) },
                        D2D1_COLOR_F { r: ar, g: ag, b: ab, a: style.highlight_opacity.clamp(0.0, 1.0) },
                        D2D1_COLOR_F { r: 0.55, g: 0.82, b: 1.0, a: 0.72 },
                        D2D1_COLOR_F { r: 0.88, g: 0.96, b: 1.0, a: 0.98 },
                        D2D1_COLOR_F { r: 0.90, g: 0.97, b: 1.0, a: 0.92 },
                    ),
                    ThemePreset::Dark | ThemePreset::Custom => (
                        D2D1_COLOR_F { r: 0.08, g: 0.09, b: 0.12, a: (style.zone_opacity + 0.18).clamp(0.0, 1.0) },
                        D2D1_COLOR_F { r: ar, g: ag, b: ab, a: style.highlight_opacity.clamp(0.0, 1.0) },
                        D2D1_COLOR_F { r: 0.85, g: 0.88, b: 0.95, a: 0.36 },
                        D2D1_COLOR_F { r: ar.min(1.0), g: ag.min(1.0), b: ab.min(1.0), a: 0.98 },
                        D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.88 },
                    ),
                };

            let idle_fill_b = self.create_brush(idle_fill)?;
            let active_fill_b = self.create_brush(active_fill)?;
            let idle_border_b = self.create_brush(idle_border)?;
            let active_border_b = self.create_brush(active_border)?;
            let text_b = self.create_brush(text_color)?;
            let badge_bg_b = self.create_brush(D2D1_COLOR_F {
                r: 0.05,
                g: 0.06,
                b: 0.08,
                a: 0.52,
            })?;

            let radius = style.corner_radius * dpi_scale;
            let stroke_idle = (1.5 * dpi_scale).max(1.0);
            let stroke_active = (2.8 * dpi_scale).max(2.0);
            let font_fmt = if style.show_zone_numbers {
                Some(self.create_text_format((28.0 * dpi_scale).max(16.0))?)
            } else {
                None
            };

            // Pass 1: non-highlighted zones; Pass 2: highlighted zones on top for crisp overlap.
            for pass_active in [false, true] {
                for (idx, &z) in zones.iter().enumerate() {
                    let is_active = highlighted.contains(&idx);
                    if is_active != pass_active {
                        continue;
                    }
                    let stroke = if is_active { stroke_active } else { stroke_idle };
                    let half = stroke * 0.5;
                    let rect = D2D_RECT_F {
                        left: (z.left - monitor_origin.0) as f32 + half,
                        top: (z.top - monitor_origin.1) as f32 + half,
                        right: (z.right - monitor_origin.0) as f32 - half,
                        bottom: (z.bottom - monitor_origin.1) as f32 - half,
                    };
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: radius,
                        radiusY: radius,
                    };

                    let fill_b = if is_active { &active_fill_b } else { &idle_fill_b };
                    let border_b = if is_active { &active_border_b } else { &idle_border_b };
                    self.render_target.FillRoundedRectangle(&rr, fill_b);
                    self.render_target
                        .DrawRoundedRectangle(&rr, border_b, stroke, None);

                    if let Some(ref fmt) = font_fmt {
                        let cx = (rect.left + rect.right) * 0.5;
                        let cy = (rect.top + rect.bottom) * 0.5;
                        let badge_r = (26.0 * dpi_scale).min((rect.right - rect.left) * 0.25).min((rect.bottom - rect.top) * 0.25).max(14.0);
                        let badge_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: cx - badge_r,
                                top: cy - badge_r,
                                right: cx + badge_r,
                                bottom: cy + badge_r,
                            },
                            radiusX: badge_r,
                            radiusY: badge_r,
                        };
                        self.render_target.FillRoundedRectangle(&badge_rr, &badge_bg_b);
                        let label: Vec<u16> = format!("{}", idx + 1).encode_utf16().collect();
                        self.render_target.DrawText(
                            &label,
                            fmt,
                            &badge_rr.rect,
                            &text_b,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            Default::default(),
                        );
                    }
                }
            }

            // If spanning multiple zones, draw one unified outer accent frame around the union rect.
            if highlighted.len() > 1 {
                let mut union_r: Option<PixelRect> = None;
                for &idx in highlighted {
                    if let Some(&z) = zones.get(idx) {
                        union_r = Some(match union_r {
                            None => z,
                            Some(acc) => acc.union(z),
                        });
                    }
                }
                if let Some(u) = union_r {
                    let s = (3.0 * dpi_scale).max(2.0);
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: (u.left - monitor_origin.0) as f32 + s * 0.5,
                            top: (u.top - monitor_origin.1) as f32 + s * 0.5,
                            right: (u.right - monitor_origin.0) as f32 - s * 0.5,
                            bottom: (u.bottom - monitor_origin.1) as f32 - s * 0.5,
                        },
                        radiusX: radius,
                        radiusY: radius,
                    };
                    self.render_target
                        .DrawRoundedRectangle(&rr, &active_border_b, s, None);
                }
            }

            self.render_target.EndDraw(None, None)
        }
    }

    /// Recreates the shared DC render target after `D2DERR_RECREATE_TARGET` (e.g. GPU reset / RDP).
    pub fn recreate_dc_rt(&mut self) -> Result<(), windows::core::Error> {
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        self.render_target = unsafe { self.d2d_factory.CreateDCRenderTarget(&rt_props)? };
        Ok(())
    }
}
