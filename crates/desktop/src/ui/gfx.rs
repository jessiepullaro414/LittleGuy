//! Direct2D + DirectWrite resources shared by the chat bubble and the settings
//! window: the theme, the factories and text formats, and icon drawing.
//!
//! Everything here is in DIPs. Direct2D scales DIPs to pixels with the render
//! target's DPI, so a DPI change needs no new text formats or layouts.
//!
//! The factories are created on first use (the first time the chat or the
//! settings window opens), so a session that never opens either never loads
//! d2d1.dll or dwrite.dll's font machinery.

use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{Result, BOOL, HSTRING};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::Vector2;

// ---- theme --------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub dark: bool,
    pub panel: u32,
    pub text: u32,
    pub text2: u32,
    pub user_bg: u32,
    pub user_text: u32,
    pub asst_bg: u32,
    pub code_bg: u32,
    pub inline_code_bg: u32,
    pub link: u32,
    pub user_link: u32,
    pub pill: u32,
    pub pill_border: u32,
    pub pill_focus: u32,
    pub accent: u32,
    pub accent_text: u32,
    pub accent_off: u32,
    pub accent_off_text: u32,
    pub hover: u32,
    pub border: u32,
    pub quote_bar: u32,
    pub thumb: (u32, f32),
    pub sel: (u32, f32),
    pub rule: u32,
    /// Snapshot background (stands in for the desktop).
    pub desk: u32,
    pub tail_shadow: f32,
    /// Settings: a grouped card (one MCP server).
    pub card: u32,
    pub error_bg: u32,
    pub error_text: u32,
    pub warn_bg: u32,
    pub warn_text: u32,
    /// Border of a field named by a validation error.
    pub danger: u32,
}

impl Theme {
    pub fn light() -> Self {
        Theme {
            dark: false,
            panel: 0xFCFBF9,
            text: 0x1F1A17,
            text2: 0x7A716A,
            user_bg: 0x8A5A3B,
            user_text: 0xFFFFFF,
            asst_bg: 0xF1EDE8,
            code_bg: 0xE6E0D9,
            inline_code_bg: 0xE3DCD4,
            link: 0x1F5FAD,
            user_link: 0xFFFFFF,
            pill: 0xF1EDE8,
            pill_border: 0xE6E0DA,
            pill_focus: 0xC4A68E,
            accent: 0x8A5A3B,
            accent_text: 0xFFFFFF,
            accent_off: 0xE2DBD3,
            accent_off_text: 0xA59C94,
            hover: 0xEDE8E2,
            border: 0xD9D2CA,
            quote_bar: 0xC9B6A4,
            thumb: (0x000000, 0.22),
            sel: (0xC99A72, 0.45),
            rule: 0xDCD4CB,
            desk: 0x9FB3C8,
            tail_shadow: 0.10,
            card: 0xF6F3EF,
            error_bg: 0xFBE6E2,
            error_text: 0x8A2618,
            warn_bg: 0xFAF0D9,
            warn_text: 0x6E4B0E,
            danger: 0xC4412F,
        }
    }

    pub fn dark() -> Self {
        Theme {
            dark: true,
            panel: 0x1F1C1A,
            text: 0xEDE7E1,
            text2: 0xA0968E,
            user_bg: 0x8A5A3B,
            user_text: 0xFFFFFF,
            asst_bg: 0x2E2A27,
            code_bg: 0x1A1715,
            inline_code_bg: 0x3D3733,
            link: 0x8DB8F5,
            user_link: 0xFFFFFF,
            pill: 0x2B2724,
            pill_border: 0x37322E,
            pill_focus: 0x9A7255,
            accent: 0x9C6744,
            accent_text: 0xFFFFFF,
            accent_off: 0x3A3430,
            accent_off_text: 0x7B726B,
            hover: 0x332E2B,
            border: 0x3E3833,
            quote_bar: 0x6E5A4A,
            thumb: (0xFFFFFF, 0.25),
            sel: (0xB07A52, 0.55),
            rule: 0x3D3732,
            desk: 0x2B3440,
            tail_shadow: 0.22,
            card: 0x262320,
            error_bg: 0x3B2420,
            error_text: 0xF3B9AE,
            warn_bg: 0x3A3020,
            warn_text: 0xEFD39A,
            danger: 0xE0705F,
        }
    }

    /// The Windows app theme (AppsUseLightTheme), with no window shadow if the
    /// user turned shadows off (DWM then draws none, so neither does the tail).
    pub fn system() -> Self {
        let mut t = if super::system_dark() {
            Theme::dark()
        } else {
            Theme::light()
        };
        if !super::system_shadows() {
            t.tail_shadow = 0.0;
        }
        t
    }
}

pub fn col(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a,
    }
}

pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

pub fn rrect(r: D2D_RECT_F, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: r,
        radiusX: rad,
        radiusY: rad,
    }
}

pub fn inset(r: D2D_RECT_F, d: f32) -> D2D_RECT_F {
    rect(r.left + d, r.top + d, r.right - d, r.bottom - d)
}

pub fn contains(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

pub fn range(start: u32, len: u32) -> DWRITE_TEXT_RANGE {
    DWRITE_TEXT_RANGE {
        startPosition: start,
        length: len,
    }
}

// ---- icons (Segoe Fluent Icons / Segoe MDL2 Assets code points) -------------
pub const ICON_GEAR: u16 = 0xE713;
pub const ICON_CLOSE: u16 = 0xE8BB;
pub const ICON_UP: u16 = 0xE74A;
pub const ICON_COPY: u16 = 0xE8C8;
pub const ICON_CHECK: u16 = 0xE73E;
pub const ICON_CHEVRON_DOWN: u16 = 0xE70D;
pub const ICON_WARNING: u16 = 0xE7BA;
pub const ICON_INFO: u16 = 0xE946;

// ---- device-independent resources ---------------------------------------------
/// (glyph, box width bits, box height bits, size bits)
type IconKey = (u16, u32, u32, u32);

pub struct Gfx {
    pub d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    /// Body text (14 DIP), wraps with emergency breaks.
    pub body: IDWriteTextFormat,
    pub mono: IDWriteTextFormat,
    pub mono_name: HSTRING,
    /// Advance width of one monospace character (DIP).
    pub mono_adv: f32,
    /// 12 DIP: code labels, notes.
    pub small: IDWriteTextFormat,
    /// 13.5 DIP: settings labels and button text.
    pub label: IDWriteTextFormat,
    /// 13.5 DIP semibold: buttons.
    pub button: IDWriteTextFormat,
    /// 14.5 DIP semibold: settings section headings.
    pub heading: IDWriteTextFormat,
    /// 15 DIP semibold: window titles.
    pub title_fmt: IDWriteTextFormat,
    icon: Option<IDWriteTextFormat>,
    /// Icon layouts by (glyph, box width, box height, size), built on first use.
    icons: RefCell<Vec<(IconKey, IDWriteTextLayout)>>,
}

fn font_exists(dw: &IDWriteFactory, name: &str) -> bool {
    unsafe {
        let mut coll = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_err() {
            return false;
        }
        let Some(coll) = coll else { return false };
        let (mut idx, mut exists) = (0u32, BOOL(0));
        coll.FindFamilyName(&HSTRING::from(name), &mut idx, &mut exists)
            .is_ok()
            && exists.as_bool()
    }
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Gfx>>> = const { RefCell::new(None) };
}

/// The UI thread's graphics resources, created on first use.
pub fn shared() -> Result<Rc<Gfx>> {
    SHARED.with(|s| {
        if let Some(g) = s.borrow().as_ref() {
            return Ok(g.clone());
        }
        let (_, face) = super::message_font(96);
        let g = Rc::new(Gfx::new(&face)?);
        *s.borrow_mut() = Some(g.clone());
        Ok(g)
    })
}

/// Drop the shared resources (at exit, while the DLLs are still loaded).
pub fn release_shared() {
    SHARED.with(|s| s.borrow_mut().take());
}

impl Gfx {
    pub fn new(ui_font: &str) -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fmt =
                |name: &str, size: f32, weight: DWRITE_FONT_WEIGHT| -> Result<IDWriteTextFormat> {
                    dw.CreateTextFormat(
                        &HSTRING::from(name),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        windows::core::w!("en-us"),
                    )
                };
            let ui = if font_exists(&dw, ui_font) {
                ui_font
            } else {
                "Segoe UI"
            };
            let mono_name = if font_exists(&dw, "Cascadia Mono") {
                "Cascadia Mono"
            } else {
                "Consolas"
            };
            let body = fmt(ui, 14.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            body.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let mono = fmt(mono_name, 12.5, DWRITE_FONT_WEIGHT_NORMAL)?;
            mono.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let small = fmt(ui, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            small.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let label = fmt(ui, 13.5, DWRITE_FONT_WEIGHT_NORMAL)?;
            label.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let button = fmt(ui, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            button.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            button.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            button.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let heading = fmt(ui, 14.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let title_fmt = fmt(ui, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let icon_name = ["Segoe Fluent Icons", "Segoe MDL2 Assets"]
                .into_iter()
                .find(|n| font_exists(&dw, n));
            let icon = match icon_name {
                Some(n) => {
                    let f = fmt(n, 14.0, DWRITE_FONT_WEIGHT_NORMAL)?;
                    f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                    Some(f)
                }
                None => None,
            };
            let probe = dw.CreateTextLayout(&wide("0000000000"), &mono, 1000.0, 100.0)?;
            let mut pm = DWRITE_TEXT_METRICS::default();
            probe.GetMetrics(&mut pm)?;
            let mono_adv = pm.widthIncludingTrailingWhitespace / 10.0;
            Ok(Gfx {
                d2d,
                dw,
                body,
                mono,
                mono_name: HSTRING::from(mono_name),
                mono_adv,
                small,
                label,
                button,
                heading,
                title_fmt,
                icon,
                icons: RefCell::new(Vec::new()),
            })
        }
    }

    /// Lay out `text` in `fmt`, wrapping at `width` DIP.
    pub fn layout(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        width: f32,
    ) -> Result<IDWriteTextLayout> {
        unsafe {
            self.dw
                .CreateTextLayout(&wide(text), fmt, width.max(1.0), 100_000.0)
        }
    }
}

pub fn metrics(l: &IDWriteTextLayout) -> Result<DWRITE_TEXT_METRICS> {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe { l.GetMetrics(&mut m)? };
    Ok(m)
}

/// Draw a text layout with its top-left at (x, y).
pub fn draw_text(rt: &ID2D1RenderTarget, l: &IDWriteTextLayout, b: &ID2D1Brush, x: f32, y: f32) {
    unsafe {
        rt.DrawTextLayout(
            Vector2 { x, y },
            l,
            b,
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        );
    }
}

/// Draw an icon glyph centred in `rc`, or a simple vector stand-in if neither
/// icon font is installed.
pub fn draw_icon(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    glyph: u16,
    rc: D2D_RECT_F,
    size: f32,
) {
    unsafe {
        let (cx, cy) = ((rc.left + rc.right) / 2.0, (rc.top + rc.bottom) / 2.0);
        if let Some(f) = &g.icon {
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            let key = (glyph, w.to_bits(), h.to_bits(), size.to_bits());
            let mut cache = g.icons.borrow_mut();
            let found = cache.iter().find(|e| e.0 == key).map(|e| e.1.clone());
            let l = match found {
                Some(l) => Some(l),
                None => g.dw.CreateTextLayout(&[glyph], f, w, h).ok().inspect(|l| {
                    let _ = l.SetFontSize(size, range(0, 1));
                    cache.push((key, l.clone()));
                }),
            };
            if let Some(l) = l {
                rt.DrawTextLayout(
                    Vector2 {
                        x: rc.left,
                        y: rc.top,
                    },
                    &l,
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                return;
            }
        }
        let s = size / 2.0;
        let line = |x0: f32, y0: f32, x1: f32, y1: f32| {
            rt.DrawLine(
                Vector2 { x: x0, y: y0 },
                Vector2 { x: x1, y: y1 },
                b,
                1.4,
                None,
            );
        };
        match glyph {
            ICON_CLOSE => {
                line(cx - s * 0.7, cy - s * 0.7, cx + s * 0.7, cy + s * 0.7);
                line(cx - s * 0.7, cy + s * 0.7, cx + s * 0.7, cy - s * 0.7);
            }
            ICON_UP => {
                line(cx, cy + s * 0.8, cx, cy - s * 0.8);
                line(cx - s * 0.6, cy - s * 0.2, cx, cy - s * 0.8);
                line(cx + s * 0.6, cy - s * 0.2, cx, cy - s * 0.8);
            }
            ICON_CHECK => {
                line(cx - s * 0.7, cy, cx - s * 0.2, cy + s * 0.5);
                line(cx - s * 0.2, cy + s * 0.5, cx + s * 0.7, cy - s * 0.5);
            }
            ICON_CHEVRON_DOWN => {
                line(cx - s * 0.6, cy - s * 0.25, cx, cy + s * 0.35);
                line(cx, cy + s * 0.35, cx + s * 0.6, cy - s * 0.25);
            }
            ICON_WARNING => {
                line(cx, cy - s * 0.8, cx - s * 0.8, cy + s * 0.7);
                line(cx - s * 0.8, cy + s * 0.7, cx + s * 0.8, cy + s * 0.7);
                line(cx + s * 0.8, cy + s * 0.7, cx, cy - s * 0.8);
                line(cx, cy - s * 0.25, cx, cy + s * 0.25);
            }
            ICON_COPY => {
                let r1 = rect(cx - s * 0.7, cy - s * 0.4, cx + s * 0.3, cy + s * 0.8);
                let r2 = rect(cx - s * 0.3, cy - s * 0.8, cx + s * 0.7, cy + s * 0.4);
                rt.DrawRectangle(&r1, b, 1.2, None);
                rt.DrawRectangle(&r2, b, 1.2, None);
            }
            _ => {
                // Gear: ring plus eight teeth.
                rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { x: cx, y: cy },
                        radiusX: s * 0.5,
                        radiusY: s * 0.5,
                    },
                    b,
                    1.4,
                    None,
                );
                for i in 0..8 {
                    let a = i as f32 * std::f32::consts::FRAC_PI_4;
                    let (sn, cs) = a.sin_cos();
                    line(
                        cx + cs * s * 0.55,
                        cy + sn * s * 0.55,
                        cx + cs * s * 0.9,
                        cy + sn * s * 0.9,
                    );
                }
            }
        }
    }
}
