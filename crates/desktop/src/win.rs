//! Small Win32 helpers.

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[allow(non_snake_case)]
pub fn LOWORD(v: usize) -> u32 {
    (v & 0xffff) as u32
}

#[allow(non_snake_case)]
pub fn HIWORD(v: usize) -> u32 {
    ((v >> 16) & 0xffff) as u32
}
