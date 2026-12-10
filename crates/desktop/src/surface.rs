//! The sprite's pixels: a 32-bit DIB section pushed to the layered window with
//! `UpdateLayeredWindow`. Per-pixel alpha means fully transparent pixels are
//! not part of the window for hit-testing, so clicks pass through them.

use crate::render;
use windows::Win32::Foundation::{HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Surface {
    pub fn new() -> Self {
        Self {
            dc: HDC::default(),
            bitmap: HBITMAP::default(),
            old: HGDIOBJ::default(),
            bits: std::ptr::null_mut(),
            width: 0,
            height: 0,
        }
    }

    fn ensure(&mut self, w: i32, h: i32) -> windows::core::Result<()> {
        if w == self.width && h == self.height && !self.bits.is_null() {
            return Ok(());
        }
        self.release();
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            self.old = SelectObject(dc, bitmap.into());
            self.dc = dc;
            self.bitmap = bitmap;
            self.bits = bits.cast();
            self.width = w;
            self.height = h;
        }
        Ok(())
    }

    /// Draw `rgba` (frame `fw` x `fh`, straight RGBA8) at `scale` and show it at
    /// screen position (`x`, `y`).
    #[allow(clippy::too_many_arguments)]
    pub fn present(
        &mut self,
        hwnd: HWND,
        rgba: &[u8],
        fw: u32,
        fh: u32,
        scale: u32,
        mirror: bool,
        x: i32,
        y: i32,
    ) -> windows::core::Result<()> {
        let (w, h) = ((fw * scale) as i32, (fh * scale) as i32);
        self.ensure(w, h)?;
        // SAFETY: `bits` points at w*h u32 pixels owned by the DIB section, alive until release().
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, (w * h) as usize) };
        render::blit_scaled(rgba, fw, fh, scale, mirror, dst);
        let pos = POINT { x, y };
        let size = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&pos),
                Some(&size),
                Some(self.dc),
                Some(&src),
                Default::default(),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }

    fn release(&mut self) {
        unsafe {
            if !self.dc.is_invalid() {
                SelectObject(self.dc, self.old);
                let _ = DeleteObject(self.bitmap.into());
                let _ = DeleteDC(self.dc);
            }
        }
        self.dc = HDC::default();
        self.bitmap = HBITMAP::default();
        self.bits = std::ptr::null_mut();
        self.width = 0;
        self.height = 0;
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.release();
    }
}
