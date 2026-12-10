//! `--snapshot <out.png>`: draw the whole bubble with the window's own paint
//! code into an offscreen WIC bitmap and save PNGs (top, bottom, and a
//! mid-stream frame with an unclosed code fence). No window is created.

use crate::gfx::{self, col, rect, Gfx, Hit, Msg, Res, Theme, View};
use crate::tail;
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows_numerics::Matrix3x2;

pub fn wic() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

pub fn save_png(wic: &IWICImagingFactory, src: &IWICBitmapSource, path: &str) -> Result<()> {
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        frame.Initialize(None)?;
        frame.WriteSource(src, std::ptr::null())?;
        frame.Commit()?;
        enc.Commit()
    }
}

/// What to show in one snapshot.
pub struct Frame<'a> {
    pub msgs: &'a [Msg],
    pub content_h: f32,
    pub scroll: f32,
    pub streaming: bool,
}

/// Render a frame as the full bubble (panel, border, tail) at `scale` px/DIP into a PNG.
pub fn render(g: &Gfx, theme: &Theme, f: &Frame, scale: f32, path: &str) -> Result<()> {
    unsafe {
        let wic = wic()?;
        let margin = (28.0 * scale).round();
        let pw = (gfx::PANEL_W * scale).round();
        let ph = (gfx::PANEL_H * scale).round();
        let w = (pw + 2.0 * margin) as u32;
        let h = (ph + tail::HEIGHT * scale + 2.0 * margin).round() as u32;
        let bmp = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
            ..Default::default()
        };
        let rt = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let res = Res::new(&rt, theme, 1)?;
        let m = margin / scale; // DIP
        let (pw_d, ph_d) = (pw / scale, ph / scale);

        rt.BeginDraw();
        rt.Clear(Some(&col(theme.desk, 1.0)));
        // A stand-in for the DWM shadow (the real one comes from DWM).
        let b = &res.brush;
        for i in 0..if theme.tail_shadow > 0.0 { 10 } else { 0 } {
            let grow = i as f32 * 1.6;
            b.SetColor(&col(0x000000, 0.022));
            let r = rect(
                m - grow,
                m - grow * 0.6 + 3.0,
                m + pw_d + grow,
                m + ph_d + grow + 3.0,
            );
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r,
                    radiusX: gfx::DWM_RADIUS + grow,
                    radiusY: gfx::DWM_RADIUS + grow,
                },
                b,
            );
        }
        let to = Matrix3x2::translation(m, m);
        rt.SetTransform(&to);
        // Clip to the DWM corner radius, paint, then draw the DWM border.
        let panel = D2D1_ROUNDED_RECT {
            rect: rect(0.0, 0.0, pw_d, ph_d),
            radiusX: gfx::DWM_RADIUS,
            radiusY: gfx::DWM_RADIUS,
        };
        let geom = g.d2d.CreateRoundedRectangleGeometry(&panel)?;
        let layer = rt.CreateLayer(None)?;
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
            geometricMask: ManuallyDrop::new(Some(geom.cast()?)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        rt.PushLayer(&params, &layer);
        let view = View {
            w: pw_d,
            h: ph_d,
            pill_h: gfx::PILL_MIN_H,
            msgs: f.msgs,
            content_h: f.content_h,
            scroll: f.scroll,
            hover: Hit::None,
            streaming: f.streaming,
            input_empty: true,
            input_focus: true,
            copied: None,
            thumb_drag: false,
            draw_hint: true,
            theme,
            clip: None,
            sel: None,
        };
        gfx::paint(&rt, g, &res, &view);
        rt.PopLayer();
        drop(ManuallyDrop::into_inner(params.geometricMask));
        let px = 1.0 / scale;
        b.SetColor(&col(theme.border, 1.0));
        let inner = D2D1_ROUNDED_RECT {
            rect: rect(px / 2.0, px / 2.0, pw_d - px / 2.0, ph_d - px / 2.0),
            radiusX: gfx::DWM_RADIUS - px / 2.0,
            radiusY: gfx::DWM_RADIUS - px / 2.0,
        };
        rt.DrawRoundedRectangle(&inner, b, px, None);

        // The tail: the exact pixels the layered window gets.
        let t = tail::render(scale, theme.panel, theme.border, theme.tail_shadow);
        let bprops = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0 * scale,
            dpiY: 96.0 * scale,
        };
        let tb = rt.CreateBitmap(
            D2D_SIZE_U {
                width: t.width as u32,
                height: t.height as u32,
            },
            Some(t.pixels.as_ptr() as *const _),
            (t.width * 4) as u32,
            &bprops,
        )?;
        rt.SetTransform(&Matrix3x2::identity());
        let base_left_px = margin + pw - tail_base_from_right_px(scale) as f32;
        let x = (base_left_px + t.origin_x as f32) / scale;
        let y = (margin + ph - 1.0) / scale;
        let dst = rect(
            x,
            y,
            x + t.width as f32 / scale,
            y + t.height as f32 / scale,
        );
        rt.DrawBitmap(
            &tb,
            Some(&dst),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
        );
        rt.EndDraw(None, None)?;
        save_png(&wic, &bmp.cast()?, path)
    }
}

/// Distance in px from the panel's right edge to the tail base's left end.
pub fn tail_base_from_right_px(scale: f32) -> i32 {
    ((tail::FROM_RIGHT + tail::BASE_W / 2.0) * scale).round() as i32
}
