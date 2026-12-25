pub mod guards;
pub mod hooks;
pub mod hotkeys;
pub mod monitor;
pub mod startup;
pub mod theme;
pub mod watcher;
pub mod window;

use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, MB_ICONERROR, MB_OK,
    MessageBoxW, PostMessageW, WM_APP,
};
use windows::core::PCWSTR;

pub const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\SnapZones_SingleInstance_v1";
pub const RELOAD_CONFIG_EVENT_NAME: &str = "Local\\SnapZones_ReloadConfig_v1";
pub const MSG_WINDOW_CLASS: &str = "SnapZonesMsgWindow";
pub const MAIN_WINDOW_CLASS: &str = "SnapZonesMainWindow";

// Private messages posted from lightweight hooks/watcher/tray/second-instance to the coordinator window.
pub const WM_APP_MOVESIZESTART: u32 = WM_APP + 1;
pub const WM_APP_MOVESIZEEND: u32 = WM_APP + 2;
pub const WM_APP_LOCATIONCHANGE: u32 = WM_APP + 3;
pub const WM_APP_WINDOW_DESTROYED: u32 = WM_APP + 4;
pub const WM_APP_MODIFIER_CHANGED: u32 = WM_APP + 5;
pub const WM_APP_MIDDLE_CLICK: u32 = WM_APP + 6;
pub const WM_APP_RIGHT_CLICK_TOGGLE: u32 = WM_APP + 7;
pub const WM_APP_RELOAD_CONFIG: u32 = WM_APP + 8;
pub const WM_APP_TRAY_ICON: u32 = WM_APP + 9;
pub const WM_APP_SHOW_MAIN: u32 = WM_APP + 10;
pub const WM_APP_MAIN_CLOSE: u32 = WM_APP + 11;
pub const WM_APP_MAIN_SIZE: u32 = WM_APP + 12;
pub const WM_APP_SWITCHER_DEACTIVATE: u32 = WM_APP + 13;

/// Encodes a Rust string as a null-terminated UTF-16 buffer for Win32 `*W` APIs.
pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decodes a null-terminated UTF-16 slice returned by Win32 `*W` APIs.
pub fn from_wide_null(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Initializes Per-Monitor DPI Awareness v2 before any HWND is created.
pub fn init_dpi_awareness() {
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };

    // SAFETY: Called once at process startup before creating any windows; the context constant
    // is a documented Win32 pseudo-handle. If the manifest already set DPI awareness, Windows
    // returns an error which we safely ignore.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Displays a native modal error box so failures never vanish silently under `windows_subsystem = "windows"`.
pub fn show_error_dialog(title: &str, message: &str) {
    let title_w = to_wide_null(title);
    let msg_w = to_wide_null(message);
    // SAFETY: Both UTF-16 buffers are null-terminated and live across the synchronous call.
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(msg_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Asks an already-running SnapZones instance to show and focus its main graphical window.
pub fn notify_existing_instance_show() -> bool {
    let class_w = to_wide_null(MSG_WINDOW_CLASS);
    // SAFETY: `class_w` is null-terminated; granting foreground rights lets Windows bring the
    // existing window to the front instead of only flashing its taskbar button.
    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR(class_w.as_ptr()), None)
            && !hwnd.0.is_null()
        {
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
            return PostMessageW(
                Some(hwnd),
                WM_APP_SHOW_MAIN,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            )
            .is_ok();
        }
    }
    false
}

/// Signals the running daemon instance to reload `config.toml` immediately.
pub fn signal_reload_event() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};

    let name = to_wide_null(RELOAD_CONFIG_EVENT_NAME);
    // SAFETY: `name` is null-terminated UTF-16 and lives across the call. Any returned valid
    // handle is closed immediately before returning.
    unsafe {
        if let Ok(handle) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) {
            let _ = SetEvent(handle);
            let _ = CloseHandle(handle);
        }
    }
}
