use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, ReleaseDC};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DestroyMenu, DestroyWindow, HHOOK, HICON, HMENU, UnhookWindowsHookEx,
};

/// RAII guard for kernel `HANDLE` values released with `CloseHandle`.
pub struct OwnedHandle(pub HANDLE);

impl OwnedHandle {
    pub fn is_valid(&self) -> bool {
        !self.0.is_invalid()
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.is_valid() {
            // SAFETY: `OwnedHandle` exclusively owns this kernel handle and closes it exactly once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = HANDLE::default();
        }
    }
}

/// RAII guard for `HWINEVENTHOOK` registered via `SetWinEventHook`.
pub struct WinEventHookGuard(pub HWINEVENTHOOK);

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Hook was installed on the current thread and is unhooked before thread exit.
            unsafe {
                let _ = UnhookWinEvent(self.0);
            }
            self.0 = HWINEVENTHOOK::default();
        }
    }
}

/// RAII guard for `HHOOK` registered via `SetWindowsHookExW`.
pub struct WindowsHookGuard(pub HHOOK);

impl Drop for WindowsHookGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Low-level hook is owned by this guard and unhooked strictly on its owning thread.
            unsafe {
                let _ = UnhookWindowsHookEx(self.0);
            }
            self.0 = HHOOK::default();
        }
    }
}

/// RAII guard for `HMENU`.
pub struct MenuGuard(pub HMENU);

impl Drop for MenuGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Menu is not attached to a live window bar and is exclusively owned here.
            unsafe {
                let _ = DestroyMenu(self.0);
            }
            self.0 = HMENU::default();
        }
    }
}

/// RAII guard for `HICON`.
pub struct IconGuard(pub HICON);

impl Drop for IconGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Icon was created specifically for this owner and is destroyed once on drop.
            unsafe {
                let _ = DestroyIcon(self.0);
            }
            self.0 = HICON::default();
        }
    }
}

/// RAII guard for an owned `HWND`.
pub struct HwndGuard(pub HWND);

impl Drop for HwndGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Window was created on this thread and owned exclusively by this guard.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
            self.0 = HWND::default();
        }
    }
}

/// RAII guard for a memory `HDC` created via `CreateCompatibleDC`.
pub struct MemoryDcGuard(pub HDC);

impl Drop for MemoryDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `MemoryDcGuard` exclusively owns this memory DC (no objects left selected when dropped).
            unsafe {
                let _ = DeleteDC(self.0);
            }
            self.0 = HDC::default();
        }
    }
}

/// RAII guard for a screen/window `HDC` obtained via `GetDC`.
pub struct ReleaseDcGuard {
    pub hwnd: HWND,
    pub hdc: HDC,
}

impl Drop for ReleaseDcGuard {
    fn drop(&mut self) {
        if !self.hdc.is_invalid() {
            // SAFETY: Matches the paired `GetDC(self.hwnd)` call.
            unsafe {
                let _ = ReleaseDC(Some(self.hwnd), self.hdc);
            }
            self.hdc = HDC::default();
        }
    }
}

/// RAII guard for an owned `HBITMAP`.
pub struct BitmapGuard(pub HBITMAP);

impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Bitmap must not be selected into any DC when dropped; `Drop` order enforces this.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
            self.0 = HBITMAP::default();
        }
    }
}

/// RAII guard for apartment-threaded COM initialization (required by ShellExecuteW / shell APIs).
pub struct ComGuard(bool);

impl ComGuard {
    pub fn init_sta() -> Self {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        // SAFETY: Called once on the main UI thread before creating windows or calling shell APIs.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            use windows::Win32::System::Com::CoUninitialize;
            // SAFETY: Matches the paired `CoInitializeEx` success on this same thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}
