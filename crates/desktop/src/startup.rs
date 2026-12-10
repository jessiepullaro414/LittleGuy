//! "Launch at Windows login": the `LittleGuy` value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. The installer's
//! "Start Little Guy when I sign in" task writes the same value, so the
//! registry (not config.toml) is the source of truth.

use crate::win::wide;
use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "LittleGuy";

/// True when Windows will start Little Guy at sign-in.
pub fn is_enabled() -> bool {
    let (key, name) = (wide(RUN_KEY), wide(VALUE));
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
        .is_ok()
    }
}

/// Turn starting at sign-in on (pointing at this exe) or off.
pub fn set(on: bool) -> Result<(), String> {
    let (key, name) = (wide(RUN_KEY), wide(VALUE));
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let data = wide(&format!("\"{}\"", exe.display()));
        let bytes = data.len() * 2;
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                bytes as u32,
            )
        }
        .ok()
        .map_err(|e| e.message())
    } else {
        let r = unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
            )
        };
        if r.is_ok() || r == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(r.to_hresult().message())
        }
    }
}
