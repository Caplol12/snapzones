use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_DOWN, VK_LEFT, VK_OEM_3, VK_RIGHT, VK_SPACE, VK_UP,
};

use crate::config::{HotkeySpec, HotkeysConfig};

pub const HK_OPEN_EDITOR: i32 = 1;
pub const HK_QUICK_SWITCHER: i32 = 2;
pub const HK_NEXT_ZONE: i32 = 3;
pub const HK_PREV_ZONE: i32 = 4;
pub const HK_RESTORE_SIZE: i32 = 5;
pub const HK_ZONE_BASE: i32 = 100; // 100..=108 -> zones 1..=9

pub struct HotkeyManager {
    hwnd: HWND,
    registered_ids: Vec<i32>,
}

impl HotkeyManager {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            registered_ids: Vec::new(),
        }
    }

    pub fn register_all(&mut self, cfg: &HotkeysConfig) {
        self.unregister_all();
        if !cfg.enabled {
            return;
        }

        self.try_register_spec(HK_OPEN_EDITOR, &cfg.open_editor);
        self.try_register_spec(HK_QUICK_SWITCHER, &cfg.quick_switcher);
        self.try_register_spec(HK_NEXT_ZONE, &cfg.next_zone);
        self.try_register_spec(HK_PREV_ZONE, &cfg.prev_zone);
        self.try_register_spec(HK_RESTORE_SIZE, &cfg.restore_size);

        if cfg.enable_number_hotkeys {
            let mods = MOD_WIN | MOD_ALT | MOD_NOREPEAT;
            for i in 0..9i32 {
                let vk = u32::from(b'1' + i as u8);
                self.try_register(HK_ZONE_BASE + i, mods, vk);
            }
        }
    }

    fn try_register_spec(&mut self, id: i32, spec: &HotkeySpec) {
        let Some(vk) = parse_vk(&spec.key) else {
            tracing::warn!(key = %spec.key, "Unknown hotkey virtual key");
            return;
        };
        let mut mods = MOD_NOREPEAT;
        if spec.win {
            mods |= MOD_WIN;
        }
        if spec.ctrl {
            mods |= MOD_CONTROL;
        }
        if spec.alt {
            mods |= MOD_ALT;
        }
        if spec.shift {
            mods |= MOD_SHIFT;
        }
        self.try_register(id, mods, vk);
    }

    fn try_register(&mut self, id: i32, mods: HOT_KEY_MODIFIERS, vk: u32) {
        // SAFETY: `self.hwnd` is a valid message-only window owned by this thread.
        match unsafe { RegisterHotKey(Some(self.hwnd), id, mods, vk) } {
            Ok(()) => self.registered_ids.push(id),
            Err(err) => {
                tracing::warn!(id, vk, ?err, "Hotkey already registered by another app");
            }
        }
    }

    pub fn unregister_all(&mut self) {
        for id in self.registered_ids.drain(..) {
            // SAFETY: Matches a previously succeeded `RegisterHotKey` on `self.hwnd`.
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
        }
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

fn parse_vk(key: &str) -> Option<u32> {
    let k = key.trim().to_ascii_uppercase();
    match k.as_str() {
        "~" | "`" | "OEM3" | "GRAVE" | "TILDE" => Some(u32::from(VK_OEM_3.0)),
        "LEFT" => Some(u32::from(VK_LEFT.0)),
        "RIGHT" => Some(u32::from(VK_RIGHT.0)),
        "UP" => Some(u32::from(VK_UP.0)),
        "DOWN" => Some(u32::from(VK_DOWN.0)),
        "SPACE" => Some(u32::from(VK_SPACE.0)),
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_alphanumeric() {
                Some(u32::from(b))
            } else {
                None
            }
        }
        s if s.starts_with('F') => {
            let n: u32 = s[1..].parse().ok()?;
            (1..=12).contains(&n).then_some(0x6F + n)
        }
        _ => None,
    }
}
