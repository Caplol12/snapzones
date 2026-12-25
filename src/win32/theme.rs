use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::PCWSTR;

use crate::config::ThemeConfig;
use crate::win32::to_wide_null;

const DEFAULT_ACCENT: (u8, u8, u8) = (0x3B, 0x9E, 0xFF);

/// Resolves the active accent RGB color from config or Windows DWM registry settings.
pub fn resolve_accent_rgb(theme: &ThemeConfig) -> (u8, u8, u8) {
    if theme.match_windows_accent
        && let Some(rgb) = read_windows_accent_color()
    {
        return rgb;
    }
    ThemeConfig::parse_hex_rgb(&theme.custom_accent).unwrap_or(DEFAULT_ACCENT)
}

/// Reads the user's Windows 10/11 accent color from `HKCU\Software\Microsoft\Windows\DWM`.
pub fn read_windows_accent_color() -> Option<(u8, u8, u8)> {
    // Prefer `AccentColor` (DWORD in 0xAABBGGRR order) when available.
    if let Some(abgr) = read_dwm_dword("AccentColor") {
        let r = (abgr & 0xFF) as u8;
        let g = ((abgr >> 8) & 0xFF) as u8;
        let b = ((abgr >> 16) & 0xFF) as u8;
        return Some((r, g, b));
    }

    // Fallback to `ColorizationColor` (DWORD in 0xAARRGGBB order).
    let argb = read_dwm_dword("ColorizationColor")?;
    let r = ((argb >> 16) & 0xFF) as u8;
    let g = ((argb >> 8) & 0xFF) as u8;
    let b = (argb & 0xFF) as u8;
    Some((r, g, b))
}

fn read_dwm_dword(value_name: &str) -> Option<u32> {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\DWM");
    let value = to_wide_null(value_name);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;

    // SAFETY: Null-terminated UTF-16 key/value names and valid output buffer matching `size`.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (status.0 == 0).then_some(data)
}
