//! The chat bubble and the settings window: custom-drawn Win32 (Direct2D +
//! DirectWrite, software rendering) per ADR 0003, ported from
//! `prototypes/chat-win32`.
//!
//! - `gfx`: theme, shared factories and text formats, icons
//! - `md`: Markdown to styled blocks (assistant messages only)
//! - `bubble`: message layout, painting and hit-testing for the chat
//! - `tail`: the bubble's tail bitmap (both edges, both leans)
//! - `chat`: the chat panel window and its state
//! - `history`: what was sent, for the chat input's Up and Down arrows
//! - `form`: the settings form model (pure, tested)
//! - `settings`: the settings window
//! - `wardrobe`: the wardrobe window
//! - `pops`: the "+1"s that float up as XP is earned
//! - `snapshot`: `--snapshot`, offscreen PNGs of the windows

pub mod bubble;
pub mod chat;
pub mod form;
pub mod gfx;
pub mod history;
pub mod md;
pub mod pick;
pub mod pops;
pub mod settings;
pub mod snapshot;
pub mod suggest;
pub mod tail;
pub mod uia;
pub mod wardrobe;

use windows::core::{w, BOOL};
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::SystemParametersInfoForDpi;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff))
}

pub fn lparam_pt(lp: LPARAM) -> (i32, i32) {
    (
        (lp.0 & 0xffff) as i16 as i32,
        ((lp.0 >> 16) & 0xffff) as i16 as i32,
    )
}

/// Read AppsUseLightTheme; dark if it is 0.
pub fn system_dark() -> bool {
    let mut v = 1u32;
    let mut sz = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut sz),
        )
    };
    r.is_ok() && v == 0
}

pub fn system_shadows() -> bool {
    let mut on = BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETDROPSHADOW,
            0,
            Some(&mut on as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

/// The system message font for a DPI, and its face name.
pub fn message_font(dpi: u32) -> (LOGFONTW, String) {
    let mut ncm = NONCLIENTMETRICSW {
        cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            ncm.cbSize,
            Some(&mut ncm as *mut _ as *mut _),
            0,
            dpi,
        );
    }
    let lf = ncm.lfMessageFont;
    let n = lf
        .lfFaceName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(lf.lfFaceName.len());
    let face = String::from_utf16_lossy(&lf.lfFaceName[..n]);
    (
        lf,
        if face.is_empty() {
            "Segoe UI".into()
        } else {
            face
        },
    )
}

/// A GDI font for native controls, `size` DIP tall at `dpi`, and its line height in px.
pub fn control_font(dpi: u32, size: f32, hwnd_for_metrics: HWND) -> (HFONT, i32) {
    unsafe {
        let (mut lf, _) = message_font(dpi);
        lf.lfHeight = -((size * dpi as f32 / 96.0).round() as i32);
        lf.lfQuality = FONT_QUALITY(CLEARTYPE_QUALITY.0);
        let font = CreateFontIndirectW(&lf);
        let dc = GetDC(Some(hwnd_for_metrics));
        let old = SelectObject(dc, font.into());
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(dc, &mut tm);
        SelectObject(dc, old);
        ReleaseDC(Some(hwnd_for_metrics), dc);
        (font, tm.tmHeight.max(1))
    }
}

/// Borderless DWM window: rounded corners, the theme's border colour, dark
/// title colours in dark mode, and a 1 px frame extension so DWM keeps the shadow.
pub fn dwm_frame(hwnd: HWND, dark: bool, border: u32) {
    unsafe {
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            4,
        );
        let border = colorref(border);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
        let on = BOOL(dark as i32);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &on as *const _ as *const _,
            4,
        );
        let _ = DwmExtendFrameIntoClientArea(
            hwnd,
            &MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 1,
                cyBottomHeight: 0,
            },
        );
    }
}

/// A software Direct2D DC render target, bound to a paint DC (`BindDC`) for
/// each use. Software keeps the GPU asleep (ADR 0003); a DC target, unlike a
/// retained HWND target, keeps no window-sized pixel buffer between paints.
pub fn dc_target(d2d: &ID2D1Factory) -> windows::core::Result<ID2D1DCRenderTarget> {
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        ..Default::default()
    };
    unsafe { d2d.CreateDCRenderTarget(&props) }
}

pub fn is_web(url: &str) -> bool {
    let l = url.trim_start().to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://")
}

pub fn set_clipboard(hwnd: HWND, text: &str) {
    let s = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let w = crate::win::wide(&s);
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                let _ = GlobalUnlock(h);
                let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(h.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Read a window's text.
pub fn window_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

/// Read a secret from a password EDIT, then clear the control. The UTF-16
/// buffer is overwritten before it is freed (best effort: the control and the
/// allocator may have left copies).
pub fn take_secret(hwnd: HWND) -> littleguy_core::Secret {
    unsafe {
        let len = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        let mut full = String::from_utf16_lossy(&buf[..n]);
        for c in buf.iter_mut() {
            std::ptr::write_volatile(c, 0);
        }
        let trimmed = full.trim();
        let s = if trimmed.len() == full.len() {
            littleguy_core::Secret::new(full)
        } else {
            let s = littleguy_core::Secret::new(trimmed.to_string());
            for b in full.as_bytes_mut() {
                std::ptr::write_volatile(b, 0);
            }
            s
        };
        let _ = SetWindowTextW(hwnd, w!(""));
        s
    }
}
