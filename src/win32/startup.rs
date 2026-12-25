use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteValueW,
    RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::core::PCWSTR;

use crate::win32::to_wide_null;

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "SnapZones";

pub fn is_startup_enabled() -> bool {
    let subkey = to_wide_null(RUN_SUBKEY);
    let name = to_wide_null(VALUE_NAME);
    let mut size = 0u32;
    // SAFETY: Querying size only with null data pointer is documented by `RegGetValueW`.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    status.0 == 0 && size > 0
}

pub fn set_startup_enabled(enable: bool) -> Result<(), String> {
    let subkey = to_wide_null(RUN_SUBKEY);
    let name = to_wide_null(VALUE_NAME);
    let mut hkey = HKEY::default();

    // SAFETY: Opening HKCU Run key with `KEY_SET_VALUE`; key is closed unconditionally before return.
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open_status.0 != 0 {
        return Err(format!("RegOpenKeyExW failed with code {}", open_status.0));
    }

    let result = if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = format!("\"{}\" --background", exe.display());
        let wide = to_wide_null(&cmd);
        let bytes = unsafe {
            std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * size_of::<u16>())
        };
        // SAFETY: `wide` is null-terminated UTF-16 and `bytes` matches its exact byte length.
        let status =
            unsafe { RegSetValueExW(hkey, PCWSTR(name.as_ptr()), Some(0), REG_SZ, Some(bytes)) };
        if status.0 == 0 {
            Ok(())
        } else {
            Err(format!("RegSetValueExW failed with code {}", status.0))
        }
    } else {
        // SAFETY: Deleting an existing Run value; ERROR_FILE_NOT_FOUND (2) is harmless.
        let status = unsafe { RegDeleteValueW(hkey, PCWSTR(name.as_ptr())) };
        if status.0 == 0 || status.0 == 2 {
            Ok(())
        } else {
            Err(format!("RegDeleteValueW failed with code {}", status.0))
        }
    };

    // SAFETY: Paired with successful `RegOpenKeyExW`.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}
