//! Tiny Win32 FFI: theme, work area, DPI, ShellExecute. No extra crates.

use std::ffi::c_void;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[link(name = "user32")]
extern "system" {
    fn SetProcessDpiAwarenessContext(ctx: isize) -> i32;
    fn GetDpiForSystem() -> u32;
    fn SystemParametersInfoW(action: u32, param: u32, pv: *mut c_void, winini: u32) -> i32;
}
#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        hkey: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        ty: *mut u32,
        data: *mut c_void,
        len: *mut u32,
    ) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: isize,
        op: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Must run before winit creates anything, so the DPI numbers below are real pixels.
pub fn set_dpi_aware() {
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4
    unsafe { SetProcessDpiAwarenessContext(-4) };
}

/// Apps dark mode (`AppsUseLightTheme == 0`), read once.
pub fn apps_use_dark() -> bool {
    let sub = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let val = wide("AppsUseLightTheme");
    let mut data: u32 = 1;
    let mut len: u32 = 4;
    // HKEY_CURRENT_USER = 0x80000001, RRF_RT_REG_DWORD = 0x10
    let rc = unsafe {
        RegGetValueW(
            0x8000_0001u32 as i32 as isize,
            sub.as_ptr(),
            val.as_ptr(),
            0x10,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut len,
        )
    };
    rc == 0 && data == 0
}

/// Primary monitor work area in device pixels (left, top, right, bottom) and the scale (1.0 = 96 dpi).
pub fn work_area() -> Option<([i32; 4], f32)> {
    let mut r = Rect::default();
    // SPI_GETWORKAREA = 0x0030
    let ok = unsafe { SystemParametersInfoW(0x30, 0, (&mut r as *mut Rect).cast(), 0) };
    if ok == 0 {
        return None;
    }
    let dpi = unsafe { GetDpiForSystem() }.max(96);
    Some(([r.left, r.top, r.right, r.bottom], dpi as f32 / 96.0))
}

/// Only http(s) URLs without whitespace or control characters pass.
pub fn is_openable(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    (l.starts_with("https://") || l.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub fn open_url(url: &str) {
    if !is_openable(url) {
        return;
    }
    let (op, u) = (wide("open"), wide(url));
    unsafe {
        ShellExecuteW(
            0,
            op.as_ptr(),
            u.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        );
    }
}
