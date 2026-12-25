use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EVENT_OBJECT_DESTROY, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, KBDLLHOOKSTRUCT, OBJID_WINDOW,
    PostMessageW, SetWindowsHookExW, WH_KEYBOARD_LL, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_KEYDOWN, WM_KEYUP, WM_MBUTTONDOWN, WM_RBUTTONDOWN,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::win32::guards::{WinEventHookGuard, WindowsHookGuard};
use crate::win32::{
    WM_APP_LOCATIONCHANGE, WM_APP_MIDDLE_CLICK, WM_APP_MODIFIER_CHANGED, WM_APP_MOVESIZEEND,
    WM_APP_MOVESIZESTART, WM_APP_RIGHT_CLICK_TOGGLE, WM_APP_WINDOW_DESTROYED,
};

/// Target hidden message window receiving async hook notifications.
static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);

fn post_msg(msg: u32, wparam: usize, lparam: isize) {
    let raw = TARGET_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut _);
    // SAFETY: `PostMessageW` is asynchronous and safe from out-of-context WinEvent/LL hook callbacks.
    unsafe {
        let _ = PostMessageW(Some(hwnd), msg, WPARAM(wparam), LPARAM(lparam));
    }
}

/// Long-lived idle hooks: ONLY `MOVESIZESTART`..`MOVESIZEEND` and `OBJECT_DESTROY`.
/// Zero per-pixel polling and zero global `LOCATIONCHANGE` churn while idle.
pub struct IdleHooks {
    _movesize: WinEventHookGuard,
    _destroy: WinEventHookGuard,
}

impl IdleHooks {
    pub fn install(target_hwnd: HWND) -> Result<Self, windows::core::Error> {
        TARGET_HWND.store(target_hwnd.0 as isize, Ordering::Release);

        // SAFETY: Out-of-context WinEvent hooks run on this thread's message loop and do not
        // inject DLLs into other processes. Both hooks are RAII-unhooked on Drop.
        let movesize = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_MOVESIZESTART,
                EVENT_SYSTEM_MOVESIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if movesize.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }

        let destroy = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_DESTROY,
                None,
                Some(win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if destroy.is_invalid() {
            drop(WinEventHookGuard(movesize));
            return Err(windows::core::Error::from_thread());
        }

        Ok(Self {
            _movesize: WinEventHookGuard(movesize),
            _destroy: WinEventHookGuard(destroy),
        })
    }
}

impl Drop for IdleHooks {
    fn drop(&mut self) {
        TARGET_HWND.store(0, Ordering::Release);
    }
}

/// Short-lived hooks installed strictly between `EVENT_SYSTEM_MOVESIZESTART` and `MOVESIZEEND`.
/// Scopes `LOCATIONCHANGE` strictly to the dragged window's PID so unrelated background apps
/// never wake SnapZones.
pub struct DragHooks {
    _location: WinEventHookGuard,
    _keyboard: WindowsHookGuard,
    _mouse: WindowsHookGuard,
}

impl DragHooks {
    pub fn install_for_process(dragged_pid: u32) -> Self {
        // SAFETY: All three hooks are out-of-context / low-level on the main message-loop thread
        // and strictly released on Drop when the drag completes.
        let location = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(win_event_proc),
                dragged_pid,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };

        let keyboard = unsafe {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
                .unwrap_or_default()
        };

        let mouse = unsafe {
            SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), None, 0).unwrap_or_default()
        };

        Self {
            _location: WinEventHookGuard(location),
            _keyboard: WindowsHookGuard(keyboard),
            _mouse: WindowsHookGuard(mouse),
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.0.is_null() {
        return;
    }

    let raw_hwnd = hwnd.0 as usize;
    match event {
        EVENT_SYSTEM_MOVESIZESTART => post_msg(WM_APP_MOVESIZESTART, raw_hwnd, 0),
        EVENT_SYSTEM_MOVESIZEEND => post_msg(WM_APP_MOVESIZEEND, raw_hwnd, 0),
        EVENT_OBJECT_LOCATIONCHANGE => post_msg(WM_APP_LOCATIONCHANGE, raw_hwnd, 0),
        EVENT_OBJECT_DESTROY => post_msg(WM_APP_WINDOW_DESTROYED, raw_hwnd, 0),
        _ => {}
    }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        if msg == WM_KEYDOWN || msg == WM_KEYUP || msg == WM_SYSKEYDOWN || msg == WM_SYSKEYUP {
            // SAFETY: When `code >= 0`, Win32 guarantees `lparam` points to a valid `KBDLLHOOKSTRUCT`.
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let vk = kb.vkCode as u16;
            let is_mod = vk == VK_SHIFT.0
                || vk == VK_LSHIFT.0
                || vk == VK_RSHIFT.0
                || vk == VK_CONTROL.0
                || vk == VK_LCONTROL.0
                || vk == VK_RCONTROL.0
                || vk == VK_MENU.0
                || vk == VK_LMENU.0
                || vk == VK_RMENU.0;
            if is_mod {
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                post_msg(WM_APP_MODIFIER_CHANGED, usize::from(vk), isize::from(down));
            }
        }
    }
    // SAFETY: Forward unconditionally to the next hook in the chain.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        if msg == WM_MBUTTONDOWN {
            post_msg(WM_APP_MIDDLE_CLICK, 0, 0);
        } else if msg == WM_RBUTTONDOWN {
            post_msg(WM_APP_RIGHT_CLICK_TOGGLE, 0, 0);
        }
    }
    // SAFETY: Forward unconditionally so normal drag/menu behavior is never blocked.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
