//! Monitor lookups: work area, device name (our stable-ish monitor id) and DPI.

use crate::geometry::Rect;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, HMONITOR, MONITORINFO, MONITORINFOEXW,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub id: String,
    pub work: Rect,
    pub dpi: u32,
}

fn rect(r: RECT) -> Rect {
    Rect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn info(h: HMONITOR) -> Option<MonitorInfo> {
    if h.is_invalid() {
        return None;
    }
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(h, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            return None;
        }
        let len = mi
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(mi.szDevice.len());
        let id = String::from_utf16_lossy(&mi.szDevice[..len]);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        Some(MonitorInfo {
            id,
            work: rect(mi.monitorInfo.rcWork),
            dpi: dx,
        })
    }
}

/// The monitor under a point, or None if the point is on no monitor.
pub fn at_point_exact(x: i32, y: i32) -> Option<MonitorInfo> {
    info(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) })
}

/// The monitor nearest a point.
pub fn nearest(x: i32, y: i32) -> MonitorInfo {
    info(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
        .unwrap_or_else(primary)
}

pub fn primary() -> MonitorInfo {
    info(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }).unwrap_or(
        MonitorInfo {
            id: "primary".into(),
            work: Rect::new(0, 0, 1920, 1040),
            dpi: 96,
        },
    )
}
