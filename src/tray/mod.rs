use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, GetCursorPos, HICON, IDI_APPLICATION, LoadIconW, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, RegisterWindowMessageW, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
};
use windows::core::{PCWSTR, w};

use crate::layout::LayoutDefinition;
use crate::win32::guards::MenuGuard;
use crate::win32::{WM_APP_TRAY_ICON, to_wide_null};

const TRAY_UID: u32 = 1;

pub const CMD_OPEN_EDITOR: usize = 1001;
pub const CMD_QUICK_SWITCHER: usize = 1002;
pub const CMD_TOGGLE_PAUSE: usize = 1003;
pub const CMD_TOGGLE_STARTUP: usize = 1004;
pub const CMD_RELOAD_CONFIG: usize = 1005;
pub const CMD_OPEN_CONFIG_DIR: usize = 1006;
pub const CMD_EXIT: usize = 1099;
pub const CMD_LAYOUT_BASE: usize = 2000;

/// Native Win32 `Shell_NotifyIconW` system tray icon with zero extra crate dependencies.
/// Automatically handles Explorer restarts via the registered `TaskbarCreated` message.
pub struct SystemTray {
    hwnd: HWND,
    icon: HICON,
    icon_owned: bool,
    taskbar_created_msg: u32,
    added: bool,
}

impl SystemTray {
    pub fn create(hwnd: HWND) -> Self {
        let (icon, icon_owned) = load_app_icon();
        // SAFETY: `RegisterWindowMessageW` accepts a static null-terminated literal.
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let mut tray = Self {
            hwnd,
            icon,
            icon_owned,
            taskbar_created_msg,
            added: false,
        };
        tray.add_icon();
        tray
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn add_icon(&mut self) {
        let nid = self.build_nid("SnapZones — Click to Open");
        // SAFETY: `nid.cbSize` is initialized and `self.hwnd` / `self.icon` remain valid.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
        self.added = ok;
    }

    pub fn update_tooltip(&mut self, paused: bool) {
        let tip = if paused {
            "SnapZones (Paused) — Click to Open"
        } else {
            "SnapZones — Click to Open"
        };
        let nid = self.build_nid(tip);
        if self.added {
            unsafe {
                let _ = Shell_NotifyIconW(
                    windows::Win32::UI::Shell::NIM_MODIFY,
                    &nid,
                );
            }
        }
    }

    fn build_nid(&self, tooltip: &str) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY_ICON,
            hIcon: self.icon,
            ..Default::default()
        };
        let wide: Vec<u16> = tooltip.encode_utf16().collect();
        let copy_len = wide.len().min(nid.szTip.len() - 1);
        nid.szTip[..copy_len].copy_from_slice(&wide[..copy_len]);
        nid
    }

    /// Shows the context menu at the cursor and returns the selected command ID (`0` if cancelled).
    pub fn show_context_menu(
        &self,
        layouts: &[LayoutDefinition],
        active_layout_id: &str,
        paused: bool,
        startup_enabled: bool,
    ) -> usize {
        // SAFETY: `sub_raw` ownership transfers to `menu` upon `AppendMenuW(MF_POPUP)`.
        let Ok(menu_raw) = (unsafe { CreatePopupMenu() }) else {
            return 0;
        };
        let menu = MenuGuard(menu_raw);

        let Ok(sub_raw) = (unsafe { CreatePopupMenu() }) else {
            return 0;
        };
        let sub_menu = MenuGuard(sub_raw);

        unsafe {
            append_item(menu.0, CMD_OPEN_EDITOR, "Open SnapZones\tWin+Shift+~", false, false);
            append_item(menu.0, CMD_QUICK_SWITCHER, "Quick Layout Switcher…\tWin+Alt+Z", false, false);
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, None);

            for (idx, layout) in layouts.iter().enumerate() {
                let checked = layout.id == active_layout_id;
                append_item(sub_menu.0, CMD_LAYOUT_BASE + idx, &layout.name, checked, false);
            }
            let sub_label = to_wide_null("Active Layout (Primary Monitor)");
            if AppendMenuW(menu.0, MF_POPUP, sub_menu.0.0 as usize, PCWSTR(sub_label.as_ptr())).is_ok() {
                // Ownership of `sub_menu` transferred to `menu`.
                let _ = std::mem::ManuallyDrop::new(sub_menu);
            }

            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, None);
            append_item(
                menu.0,
                CMD_TOGGLE_PAUSE,
                if paused { "Resume Snapping" } else { "Pause Snapping" },
                paused,
                false,
            );
            append_item(
                menu.0,
                CMD_TOGGLE_STARTUP,
                "Start with Windows",
                startup_enabled,
                false,
            );
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, None);
            append_item(menu.0, CMD_RELOAD_CONFIG, "Reload Config", false, false);
            append_item(menu.0, CMD_OPEN_CONFIG_DIR, "Open Config Folder", false, false);
            let _ = AppendMenuW(menu.0, MF_SEPARATOR, 0, None);
            append_item(menu.0, CMD_EXIT, "Exit", false, false);

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu.0,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.x,
                pt.y,
                Some(0),
                self.hwnd,
                None,
            );
            // KB135788: force task-switch menu dismissal after TrackPopupMenu returns.
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(self.hwnd),
                windows::Win32::UI::WindowsAndMessaging::WM_NULL,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
            cmd.0 as usize
        }
    }
}

impl Drop for SystemTray {
    fn drop(&mut self) {
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_UID,
                ..Default::default()
            };
            // SAFETY: Removes tray icon before exiting so no ghost icon lingers in the notification area.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if self.icon_owned && !self.icon.is_invalid() {
            // SAFETY: Only icons loaded from our own executable resource are destroyed.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(self.icon);
            }
            self.icon = HICON::default();
            self.icon_owned = false;
        }
    }
}

unsafe fn append_item(
    menu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: usize,
    label: &str,
    checked: bool,
    disabled: bool,
) {
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    }
    if disabled {
        flags |= MF_GRAYED;
    }
    let wide = to_wide_null(label);
    unsafe {
        let _ = AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr()));
    }
}

fn load_app_icon() -> (HICON, bool) {
    // Load embedded resource icon #1 (`MAKEINTRESOURCEW(1)`) if present; fall back to shared system icon.
    unsafe {
        if let Ok(hinst) = GetModuleHandleW(None)
            && let Ok(hicon) = LoadIconW(
                Some(hinst.into()),
                PCWSTR(core::ptr::without_provenance::<u16>(1)),
            )
            && !hicon.is_invalid()
        {
            return (hicon, true);
        }
        let fallback: HICON = LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
        (fallback, false)
    }
}
