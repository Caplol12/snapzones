use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_TOPMOST, KillTimer, RegisterClassW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetTimer, SetWindowPos, ShowWindow, WM_TIMER,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::layout::PixelRect;
use crate::overlay::animation::{FadeAnimator, FadePhase};
use crate::overlay::renderer::{D2DRenderer, LayeredSurface, OverlayVisualStyle};
use crate::win32::guards::HwndGuard;
use crate::win32::monitor::MonitorSnapshot;

const OVERLAY_FADE_TIMER_ID: usize = 1;
const FRAME_INTERVAL_MS: u32 = 16; // ~60 FPS strictly during fade transitions

/// Click-through, topmost, non-activating layered overlay window hosting the Direct2D preview.
/// Drops its backing DIB bitmap automatically when hidden so idle RAM stays minimal.
pub struct OverlayWindow {
    hwnd: HwndGuard,
    surface: Option<LayeredSurface>,
    animator: FadeAnimator,
    current_origin: (i32, i32),
    current_size: (i32, i32),
    timer_active: bool,
    visible_on_screen: bool,
}

impl OverlayWindow {
    pub fn create() -> Result<Self, windows::core::Error> {
        // SAFETY: Registering an immutable window class with a static wndproc on the main thread.
        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: w!("SnapZonesOverlay"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }

        let ex_style = WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_TOPMOST
            | WS_EX_NOACTIVATE
            | WS_EX_TOOLWINDOW;
        // SAFETY: `CreateWindowExW` creates a hidden tool overlay owned by this thread's guard.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                w!("SnapZonesOverlay"),
                w!("SnapZones Overlay"),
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
            animator: FadeAnimator::default(),
            current_origin: (0, 0),
            current_size: (1, 1),
            timer_active: false,
            visible_on_screen: false,
        })
    }
}

pub struct OverlayFrame<'a> {
    pub monitor: &'a MonitorSnapshot,
    pub zones: &'a [PixelRect],
    pub highlighted: &'a [usize],
    pub style: OverlayVisualStyle,
    pub fade_enabled: bool,
    pub fade_in_ms: u32,
}

impl OverlayWindow {
    pub fn hwnd(&self) -> HWND {
        self.hwnd.0
    }

    /// Renders and shows (or updates) the overlay on `frame.monitor`.
    pub fn show_and_render(&mut self, renderer: &mut D2DRenderer, frame: OverlayFrame<'_>) {
        let monitor = frame.monitor;
        let work = monitor.work_rect;
        let w = work.width().max(1);
        let h = work.height().max(1);
        self.current_origin = (work.left, work.top);
        self.current_size = (w, h);

        let needs_alloc = self
            .surface
            .as_ref()
            .is_none_or(|s| s.width != w || s.height != h);
        if needs_alloc {
            match LayeredSurface::new(w, h) {
                Ok(surf) => self.surface = Some(surf),
                Err(err) => {
                    tracing::error!(?err, "Failed to allocate overlay DIB surface");
                    return;
                }
            }
        }

        if let Some(ref surface) = self.surface {
            let mut res = renderer.render_zones(
                surface,
                self.current_origin,
                frame.zones,
                frame.highlighted,
                monitor.dpi_scale,
                frame.style,
            );
            if let Err(ref err) = res
                && err.code() == windows::Win32::Foundation::D2DERR_RECREATE_TARGET
                && renderer.recreate_dc_rt().is_ok()
            {
                res = renderer.render_zones(
                    surface,
                    self.current_origin,
                    frame.zones,
                    frame.highlighted,
                    monitor.dpi_scale,
                    frame.style,
                );
            }
            if let Err(err) = res {
                tracing::error!(?err, "Direct2D overlay render failed");
                return;
            }

            self.animator.begin_show(frame.fade_in_ms, frame.fade_enabled);
            surface.present(
                self.hwnd.0,
                work.left,
                work.top,
                self.animator.alpha(),
            );
        }

        if !self.visible_on_screen {
            // SAFETY: Show without stealing focus and pin topmost above the dragged window.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd.0,
                    Some(HWND_TOPMOST),
                    work.left,
                    work.top,
                    w,
                    h,
                    SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd.0, SW_SHOWNOACTIVATE);
            }
            self.visible_on_screen = true;
        }

        self.sync_timer();
    }

    pub fn hide(&mut self, fade_enabled: bool, fade_out_ms: u32) {
        if !self.visible_on_screen && self.animator.phase() == FadePhase::Hidden {
            return;
        }
        self.animator.begin_hide(fade_out_ms, fade_enabled);
        if !fade_enabled || fade_out_ms == 0 {
            self.finish_hide();
        } else {
            self.sync_timer();
        }
    }

    /// Called on `WM_TIMER` from the main message loop.
    pub fn on_timer(&mut self) {
        if !self.animator.tick() {
            self.sync_timer();
            return;
        }
        if self.animator.phase() == FadePhase::Hidden {
            self.finish_hide();
            return;
        }
        if let Some(ref surface) = self.surface {
            surface.present(
                self.hwnd.0,
                self.current_origin.0,
                self.current_origin.1,
                self.animator.alpha(),
            );
        }
        self.sync_timer();
    }

    fn finish_hide(&mut self) {
        self.stop_timer();
        if self.visible_on_screen {
            unsafe {
                let _ = ShowWindow(self.hwnd.0, SW_HIDE);
            }
            self.visible_on_screen = false;
        }
        // Release the full-screen DIB backing store immediately when hidden!
        self.surface = None;
    }

    fn sync_timer(&mut self) {
        if self.animator.is_animating() && !self.timer_active {
            // SAFETY: Valid HWND owned by this thread.
            let id = unsafe { SetTimer(Some(self.hwnd.0), OVERLAY_FADE_TIMER_ID, FRAME_INTERVAL_MS, None) };
            self.timer_active = id != 0;
        } else if !self.animator.is_animating() && self.timer_active {
            self.stop_timer();
        }
    }

    fn stop_timer(&mut self) {
        if self.timer_active {
            unsafe {
                let _ = KillTimer(Some(self.hwnd.0), OVERLAY_FADE_TIMER_ID);
            }
            self.timer_active = false;
        }
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        self.stop_timer();
        self.surface = None;
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Forward timer ticks to the main coordinator window? Simpler: main loop dispatches directly
    // by inspecting `msg.hwnd == overlay.hwnd()` before `DispatchMessageW`!
    if msg == WM_TIMER {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
