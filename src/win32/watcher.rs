use std::path::Path;
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::PCWSTR;

use crate::win32::guards::OwnedHandle;
use crate::win32::{RELOAD_CONFIG_EVENT_NAME, WM_APP_RELOAD_CONFIG, to_wide_null};

/// Zero-dependency event-driven watcher listening for both:
/// 1. Direct IPC reload event (`Local\SnapZones_ReloadConfig_v1`).
/// 2. Any filesystem modification inside `%APPDATA%\SnapZones` (`FindFirstChangeNotificationW`).
///
/// Wakes instantly on shutdown without polling.
pub struct ConfigWatcher {
    stop_event: OwnedHandle,
    join: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    pub fn start(target_hwnd: HWND, dir: &Path) -> Option<Self> {
        let stop_raw = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_event = OwnedHandle(stop_raw);
        let reload_name = to_wide_null(RELOAD_CONFIG_EVENT_NAME);
        let reload_raw =
            unsafe { CreateEventW(None, false, false, PCWSTR(reload_name.as_ptr())) }.ok()?;
        let reload_event = OwnedHandle(reload_raw);

        let dir_wide = to_wide_null(&dir.to_string_lossy());
        let dir_change = unsafe {
            FindFirstChangeNotificationW(
                PCWSTR(dir_wide.as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_LAST_WRITE
                    | FILE_NOTIFY_CHANGE_SIZE,
            )
        }
        .ok();

        let config_file = dir.join("config.toml");
        let mut last_stamp = file_stamp(&config_file);
        let hwnd_raw = target_hwnd.0 as isize;
        let stop_dup = stop_event.0.0 as isize;
        let reload_dup = reload_event.0.0 as isize;
        let change_dup = dir_change.map(|h| h.0 as isize);

        let join = match thread::Builder::new()
            .name("snapzones-config-watcher".into())
            .spawn(move || {
                // Keep ownership of reload_event and dir_change inside the thread.
                let _reload_guard = OwnedHandle(HANDLE(reload_dup as *mut _));
                let change_handle = change_dup.map(|v| HANDLE(v as *mut _));

                let mut wait_handles = vec![
                    HANDLE(stop_dup as *mut _),
                    HANDLE(reload_dup as *mut _),
                ];
                if let Some(ch) = change_handle {
                    wait_handles.push(ch);
                }

                loop {
                    // SAFETY: All handles remain valid for the duration of the loop; `stop_event`
                    // outlives this thread because `Drop` signals and joins before dropping it.
                    let waited = unsafe { WaitForMultipleObjects(&wait_handles, false, INFINITE) };
                    if waited == WAIT_OBJECT_0 {
                        break;
                    }
                    if waited.0 == WAIT_OBJECT_0.0 + 1 {
                        // Named IPC reload event.
                        last_stamp = file_stamp(&config_file);
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(hwnd_raw as *mut _)),
                                WM_APP_RELOAD_CONFIG,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    } else if waited.0 == WAIT_OBJECT_0.0 + 2 {
                        // Debounce atomic temp-file + rename writes, and ignore unrelated files
                        // such as `snapzones.log` residing in the same directory.
                        thread::sleep(std::time::Duration::from_millis(80));
                        let next_stamp = file_stamp(&config_file);
                        if next_stamp.is_some() && next_stamp != last_stamp {
                            last_stamp = next_stamp;
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(hwnd_raw as *mut _)),
                                    WM_APP_RELOAD_CONFIG,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                        if let Some(ch) = change_handle {
                            unsafe {
                                let _ = FindNextChangeNotification(ch);
                            }
                        }
                    } else {
                        break;
                    }
                }

                if let Some(ch) = change_handle {
                    // SAFETY: Matches `FindFirstChangeNotificationW`.
                    unsafe {
                        let _ = FindCloseChangeNotification(ch);
                    }
                }
            }) {
            Ok(j) => {
                // Thread now owns `reload_event`; prevent double-close.
                let _ = std::mem::ManuallyDrop::new(reload_event);
                j
            }
            Err(_) => {
                if let Some(ch) = change_dup {
                    unsafe {
                        let _ = FindCloseChangeNotification(HANDLE(ch as *mut _));
                    }
                }
                return None;
            }
        };

        Some(Self {
            stop_event,
            join: Some(join),
        })
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        if self.stop_event.is_valid() {
            // SAFETY: Signals the watcher thread to break immediately out of `WaitForMultipleObjects`.
            unsafe {
                let _ = SetEvent(self.stop_event.0);
            }
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn file_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some((modified, meta.len()))
}
