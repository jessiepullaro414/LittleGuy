//! "Make a character": a picture of a pet in, a character out. The window
//! shows the picture made into pixel art, every animation playing, and a few
//! choices (name, size, background, outline). "Make it" writes a pack and
//! installs it like an imported one (`littleguy_character::maker`).
//!
//! The same look as the wardrobe: a borderless DWM-rounded popup with a
//! drawn header, owner-drawn native buttons (so Tab, Space and screen
//! readers work) and a native edit for the name.

use super::gfx::{self, col, draw_icon, draw_text, metrics, rect, rrect, Gfx, Theme, ICON_CLOSE};
use super::settings::{draw_button, ButtonStyle};
use super::{colorref, lparam_pt};
use crate::geometry::Rect;
use littleguy_character::maker::{self, Background, MadeAnimation, Options, Rgba, Sprite};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("LittleGuyMaker");

// ---- metrics (DIP) ------------------------------------------------------------
pub const W: f32 = 780.0;
const HEADER_H: f32 = 52.0;
const FOOTER_H: f32 = 72.0;
const PAD: f32 = 24.0;
const STAGE: f32 = 300.0;
const FORM_X: f32 = PAD + STAGE + 24.0;
const CTL_X: f32 = FORM_X + 96.0;
const RIGHT: f32 = W - PAD;
const ROW: f32 = 48.0;
const CTL_H: f32 = 34.0;
const COLS: usize = 6;
const GAP: f32 = 8.0;
const TILES_Y: f32 = HEADER_H + 5.0 * ROW + 6.0;
const TILE_W: f32 = (RIGHT - FORM_X - GAP * (COLS as f32 - 1.0)) / COLS as f32;
const TILE_H: f32 = 76.0;
/// Where the tiles, and the big preview beside them, end.
const BODY_END: f32 = TILES_Y + 2.0 * TILE_H + GAP;
pub const H: f32 = BODY_END + 16.0 + FOOTER_H;

const TIMER_FRAME: usize = 1;
const FRAME_MS: u32 = 50;
/// A one-off animation waits this long before it plays again.
const REST_MS: u32 = 700;

const TITLE: &str = "Make a character";
const PICK: &str = "Choose picture...";
const MAKE: &str = "Make it";
const CANCEL: &str = "Cancel";
const SIZES: [(&str, u32); 2] = [("Small", 32), ("Big", 48)];
const BACKGROUNDS: [(&str, Background); 3] = [
    ("Keep", Background::Keep),
    ("Remove", Background::Remove),
    ("Remove more", Background::RemoveMore),
];
const LINES: [(&str, bool); 2] = [("Outline", true), ("None", false)];
const HINT: &str = "Choose a picture of your pet. One with a plain background, the whole pet in it and facing you works best.";

// ---- what it shows ----------------------------------------------------------------

/// A premultiplied BGRA frame.
#[derive(Clone, Debug, PartialEq)]
struct Pixels {
    w: u32,
    h: u32,
    px: Vec<u32>,
}

impl Pixels {
    fn of(r: &Rgba) -> Self {
        Pixels {
            w: r.w,
            h: r.h,
            px: r
                .px
                .iter()
                .map(|&[r, g, b, a]| crate::render::premultiply(r, g, b, a))
                .collect(),
        }
    }
}

struct Made {
    sprite: Sprite,
    anims: Vec<MadeAnimation>,
    frames: Vec<Vec<Pixels>>,
}

impl Made {
    fn new(sprite: Sprite, size: u32) -> Self {
        let anims = maker::animate(&sprite, size);
        let frames = anims
            .iter()
            .map(|a| a.frames.iter().map(|f| Pixels::of(&f.img)).collect())
            .collect();
        Made {
            sprite,
            anims,
            frames,
        }
    }

    /// The frame of animation `i` to show `ms` after the window opened.
    fn frame(&self, i: usize, ms: u128) -> Option<&Pixels> {
        let a = self.anims.get(i)?;
        let times: Vec<u32> = a.frames.iter().map(|f| f.ms).collect();
        let total: u32 = times.iter().sum::<u32>() + if a.looped { 0 } else { REST_MS };
        let mut t = (ms % total.max(1) as u128) as u32;
        for (n, ms) in times.iter().enumerate() {
            if t < *ms {
                return self.frames[i].get(n);
            }
            t -= ms;
        }
        self.frames[i].last()
    }
}

/// What the window holds.
#[derive(Default)]
pub struct State {
    pub options: Options,
    pub picture: Option<(PathBuf, Rgba)>,
    made: Option<Made>,
    error: Option<String>,
    selected: usize,
}

impl State {
    /// Make the pixel art again, from the picture and the choices.
    fn rebuild(&mut self) {
        self.made = None;
        self.error = None;
        let Some((_, pic)) = &self.picture else {
            return;
        };
        match maker::sprite(pic, &self.options) {
            Ok(s) => self.made = Some(Made::new(s, self.options.size)),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn status(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        match &self.made {
            None => "No picture yet.".into(),
            Some(m) => {
                let eyes = match m.sprite.eyes.is_empty() {
                    true => "I couldn't find its eyes, so it nods instead of blinking.",
                    false => "I found its eyes, so it blinks.",
                };
                let size = &m.sprite.art;
                format!("{} x {} pixels. {eyes}", size.w, size.h)
            }
        }
    }
}

// ---- painting -------------------------------------------------------------------------

fn px_scale(rt: &ID2D1RenderTarget) -> f32 {
    let (mut x, mut y) = (96.0, 96.0);
    unsafe { rt.GetDpi(&mut x, &mut y) };
    x / 96.0
}

/// Pixel art, `k` screen pixels per art pixel, on whole screen pixels.
fn draw_pixels(rt: &ID2D1RenderTarget, p: &Pixels, x: f32, y: f32, k: f32) {
    if p.px.is_empty() || p.px.len() != (p.w * p.h) as usize {
        return;
    }
    let s = px_scale(rt);
    let (x, y) = ((x * s).round() / s, (y * s).round() / s);
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        let Ok(bmp) = rt.CreateBitmap(
            D2D_SIZE_U {
                width: p.w,
                height: p.h,
            },
            Some(p.px.as_ptr() as *const _),
            p.w * 4,
            &props,
        ) else {
            return;
        };
        rt.DrawBitmap(
            &bmp,
            Some(&rect(x, y, x + p.w as f32 * k / s, y + p.h as f32 * k / s)),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
        );
    }
}

/// `p` as big as whole pixels let it be in `r`, standing on its bottom.
fn draw_in(rt: &ID2D1RenderTarget, p: &Pixels, r: D2D_RECT_F, floor: f32) {
    let s = px_scale(rt);
    let k = ((r.right - r.left) * s / p.w as f32)
        .min((floor - r.top) * s / p.h as f32)
        .floor()
        .max(1.0);
    let w = p.w as f32 * k / s;
    let h = p.h as f32 * k / s;
    draw_pixels(rt, p, (r.left + r.right - w) / 2.0, floor - h, k);
}

fn stage_rect() -> D2D_RECT_F {
    rect(PAD, HEADER_H, PAD + STAGE, BODY_END)
}

fn close_rect() -> D2D_RECT_F {
    super::settings::close_rect(W)
}

fn row_y(i: usize) -> f32 {
    HEADER_H + i as f32 * ROW
}

fn pick_rect() -> D2D_RECT_F {
    rect(CTL_X, row_y(0), CTL_X + 150.0, row_y(0) + CTL_H)
}

fn name_rect() -> D2D_RECT_F {
    rect(CTL_X, row_y(1), RIGHT, row_y(1) + CTL_H)
}

/// Toggle `i` of a row, each `widths` wide.
fn toggle_rect(row: usize, widths: &[f32], i: usize) -> D2D_RECT_F {
    let x = CTL_X + widths[..i].iter().map(|w| w + GAP).sum::<f32>();
    rect(x, row_y(row), x + widths[i], row_y(row) + CTL_H)
}

const SIZE_W: [f32; 2] = [96.0, 96.0];
const BG_W: [f32; 3] = [84.0, 92.0, 116.0];
const LINE_W: [f32; 2] = [96.0, 96.0];

fn tile_rect(i: usize) -> D2D_RECT_F {
    let x = FORM_X + (i % COLS) as f32 * (TILE_W + GAP);
    let y = TILES_Y + (i / COLS) as f32 * (TILE_H + GAP);
    rect(x, y, x + TILE_W, y + TILE_H)
}

fn footer_buttons() -> [D2D_RECT_F; 2] {
    let y = H - FOOTER_H + 19.0;
    let make = rect(RIGHT - 110.0, y, RIGHT, y + 34.0);
    let cancel = rect(make.left - GAP - 96.0, y, make.left - GAP, y + 34.0);
    [cancel, make]
}

pub struct View<'a> {
    pub g: &'a Gfx,
    pub theme: &'a Theme,
    pub state: &'a State,
    pub ms: u128,
    pub hover_close: bool,
    pub name_focused: bool,
    /// Snapshots: draw the controls too, with this name typed.
    pub stand_ins: Option<&'a str>,
}

/// Everything but the buttons.
pub fn paint(rt: &ID2D1RenderTarget, b: &ID2D1SolidColorBrush, v: &View) {
    let (g, t, st) = (v.g, v.theme, v.state);
    unsafe {
        let set = |c: u32| b.SetColor(&col(c, 1.0));
        set(t.panel);
        rt.FillRectangle(&rect(0.0, 0.0, W, H), b);
        set(t.text);
        if let Ok(title) = g.layout(TITLE, &g.title_fmt, 300.0) {
            let m = metrics(&title).unwrap_or_default();
            draw_text(rt, &title, b, 22.0, (HEADER_H - m.height) / 2.0);
        }
        let cr = close_rect();
        if v.hover_close {
            set(t.hover);
            rt.FillRoundedRectangle(&rrect(cr, 6.0), b);
        }
        set(if v.hover_close { t.text } else { t.text2 });
        draw_icon(rt, g, b, ICON_CLOSE, cr, 14.0);

        // The big preview.
        let sr = stage_rect();
        set(t.card);
        rt.FillRoundedRectangle(&rrect(sr, 10.0), b);
        let floor = sr.bottom - 36.0;
        match st.made.as_ref().and_then(|m| m.frame(st.selected, v.ms)) {
            Some(p) => {
                b.SetColor(&col(t.text, if t.dark { 0.22 } else { 0.10 }));
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: windows_numerics::Vector2 {
                            x: (sr.left + sr.right) / 2.0,
                            y: floor,
                        },
                        radiusX: 70.0,
                        radiusY: 4.0,
                    },
                    b,
                );
                draw_in(rt, p, gfx::inset(sr, 24.0), floor);
                let name = st
                    .made
                    .as_ref()
                    .and_then(|m| m.anims.get(st.selected))
                    .map_or("", |a| a.name.as_str());
                if let Ok(l) = g.layout(name, &g.small, STAGE) {
                    let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    set(t.text2);
                    draw_text(rt, &l, b, sr.left, floor + 10.0);
                }
            }
            None => {
                let say = st.error.as_deref().unwrap_or(HINT);
                if let Ok(l) = g.layout(say, &g.label, STAGE - 48.0) {
                    let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let m = metrics(&l).unwrap_or_default();
                    set(if st.error.is_some() {
                        t.error_text
                    } else {
                        t.text2
                    });
                    let y = (sr.top + sr.bottom - m.height) / 2.0;
                    draw_text(rt, &l, b, sr.left + 24.0, y);
                }
            }
        }

        // Labels.
        set(t.text);
        for (i, label) in ["Picture", "Name", "Size", "Background", "Look"]
            .iter()
            .enumerate()
        {
            if let Ok(l) = g.layout(label, &g.label, CTL_X - FORM_X - 8.0) {
                let m = metrics(&l).unwrap_or_default();
                draw_text(rt, &l, b, FORM_X, row_y(i) + (CTL_H - m.height) / 2.0);
            }
        }
        // The picture's file name.
        if let Some((path, _)) = &st.picture {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            let pr = pick_rect();
            if let Ok(l) = g.layout(&name.unwrap_or_default(), &g.small, RIGHT - pr.right - 12.0) {
                let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let m = metrics(&l).unwrap_or_default();
                set(t.text2);
                draw_text(
                    rt,
                    &l,
                    b,
                    pr.right + 12.0,
                    pr.top + (CTL_H - m.height) / 2.0,
                );
            }
        }
        // The name's field, around its edit control.
        let nr = name_rect();
        set(t.pill);
        rt.FillRoundedRectangle(&rrect(nr, 8.0), b);
        set(if v.name_focused {
            t.pill_focus
        } else {
            t.pill_border
        });
        rt.DrawRoundedRectangle(&rrect(gfx::inset(nr, 0.5), 8.0), b, 1.0, None);

        if let Some(name) = v.stand_ins {
            stand_ins(rt, g, b, t, st, v.ms, name);
        }

        // What it says.
        let fb = footer_buttons();
        if let Ok(l) = g.layout(&st.status(), &g.small, fb[0].left - 16.0 - PAD) {
            let m = metrics(&l).unwrap_or_default();
            set(if st.error.is_some() {
                t.error_text
            } else {
                t.text2
            });
            draw_text(rt, &l, b, PAD, (fb[0].top + fb[0].bottom - m.height) / 2.0);
        }
    }
}

/// The controls as the window draws them, for snapshots.
fn stand_ins(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    t: &Theme,
    st: &State,
    ms: u128,
    name: &str,
) {
    let o = &st.options;
    let two = ButtonStyle::Secondary;
    let style = |on: bool| if on { ButtonStyle::Primary } else { two };
    draw_button(rt, g, b, t, pick_rect(), PICK, two, true, false, false);
    for (i, (l, v)) in SIZES.iter().enumerate() {
        let r = toggle_rect(2, &SIZE_W, i);
        draw_button(rt, g, b, t, r, l, style(*v == o.size), true, false, false);
    }
    for (i, (l, v)) in BACKGROUNDS.iter().enumerate() {
        let r = toggle_rect(3, &BG_W, i);
        draw_button(
            rt,
            g,
            b,
            t,
            r,
            l,
            style(*v == o.background),
            true,
            false,
            false,
        );
    }
    for (i, (l, v)) in LINES.iter().enumerate() {
        let r = toggle_rect(4, &LINE_W, i);
        draw_button(
            rt,
            g,
            b,
            t,
            r,
            l,
            style(*v == o.outline),
            true,
            false,
            false,
        );
    }
    for i in 0..littleguy_character::AnimationName::ALL.len() {
        draw_tile(rt, g, b, t, tile_rect(i), st, i, ms, false);
    }
    let fb = footer_buttons();
    let made = st.made.is_some();
    draw_button(rt, g, b, t, fb[0], CANCEL, two, true, false, false);
    let one = ButtonStyle::Primary;
    draw_button(rt, g, b, t, fb[1], MAKE, one, made, false, false);
    if let Ok(l) = g.layout(name, &g.label, 300.0) {
        let nr = name_rect();
        let m = metrics(&l).unwrap_or_default();
        unsafe { b.SetColor(&col(t.text, 1.0)) };
        draw_text(
            rt,
            &l,
            b,
            nr.left + 12.0,
            (nr.top + nr.bottom - m.height) / 2.0,
        );
    }
}

/// A made-up pet picture, for snapshots and tests.
pub fn sample() -> State {
    let (w, h) = (300u32, 260u32);
    let mut pic = Rgba::new(w, h);
    let (cx, cy, r) = (w as f32 / 2.0, h as f32 * 0.56, h as f32 * 0.36);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let ear = (dy < -r * 0.6) && (dx.abs() - r * 0.55).abs() < (dy + r * 1.25) * 0.6;
            let inside = dx * dx + dy * dy <= r * r || ear;
            let eye = [-0.38f32, 0.38].iter().any(|ex| {
                (x as f32 - cx - ex * r).powi(2) + (y as f32 - cy + 0.25 * r).powi(2)
                    <= (r * 0.11).powi(2)
            });
            let belly = (dx / (r * 0.55)).powi(2) + ((dy - r * 0.45) / (r * 0.5)).powi(2) <= 1.0;
            let c = match (inside, eye, belly) {
                (true, true, _) => [25, 18, 12, 255],
                (true, false, true) => [246, 238, 226, 255],
                (true, false, false) => [120, 124, 136, 255],
                _ => [236, 238, 242, 255],
            };
            pic.px[(y * w + x) as usize] = c;
        }
    }
    let mut st = State {
        picture: Some((PathBuf::from("Pepper.png"), pic)),
        ..State::default()
    };
    st.rebuild();
    st
}

/// One animation's tile.
#[allow(clippy::too_many_arguments)]
fn draw_tile(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    t: &Theme,
    r: D2D_RECT_F,
    st: &State,
    i: usize,
    ms: u128,
    focused: bool,
) {
    unsafe {
        let chosen = st.selected == i;
        b.SetColor(&col(t.card, 1.0));
        rt.FillRoundedRectangle(&rrect(r, 8.0), b);
        if chosen || focused {
            b.SetColor(&col(if chosen { t.accent } else { t.pill_focus }, 1.0));
            rt.DrawRoundedRectangle(&rrect(gfx::inset(r, 1.0), 8.0), b, 2.0, None);
        }
        let Some(m) = &st.made else { return };
        let floor = r.bottom - 22.0;
        if let Some(p) = m.frame(i, ms) {
            draw_in(
                rt,
                p,
                gfx::inset(rect(r.left, r.top, r.right, floor), 4.0),
                floor,
            );
        }
        if let Some(a) = m.anims.get(i) {
            if let Ok(l) = g.layout(a.name.as_str(), &g.small, r.right - r.left) {
                let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                b.SetColor(&col(t.text2, 1.0));
                draw_text(rt, &l, b, r.left, floor + 3.0);
            }
        }
    }
}

// ---- the picture ------------------------------------------------------------------

/// Read a picture (any format Windows can), shrunk to at most 800 px across.
pub fn load_picture(path: &Path) -> std::result::Result<Rgba, String> {
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    let bad = |e: windows::core::Error| format!("I can't read that picture ({}).", e.message());
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(bad)?;
        let dec = wic
            .CreateDecoderFromFilename(
                &HSTRING::from(path.as_os_str()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(bad)?;
        let frame = dec.GetFrame(0).map_err(bad)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h).map_err(bad)?;
        if w == 0 || h == 0 {
            return Err("That picture is empty.".into());
        }
        let k = (800.0 / w.max(h) as f64).min(1.0);
        let (tw, th) = (
            ((w as f64 * k).round() as u32).max(1),
            ((h as f64 * k).round() as u32).max(1),
        );
        let scaler = wic.CreateBitmapScaler().map_err(bad)?;
        scaler
            .Initialize(&frame, tw, th, WICBitmapInterpolationModeFant)
            .map_err(bad)?;
        let conv = wic.CreateFormatConverter().map_err(bad)?;
        conv.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .map_err(bad)?;
        let mut buf = vec![0u8; (tw * th * 4) as usize];
        conv.CopyPixels(std::ptr::null(), tw * 4, &mut buf)
            .map_err(bad)?;
        Rgba::from_bytes(tw, th, &buf).ok_or_else(|| "That picture is empty.".to_string())
    }
}

// ---- the window ---------------------------------------------------------------------

/// Where to open it.
pub struct Place {
    pub work: Rect,
    pub dpi: u32,
    pub topmost: bool,
}

/// What "Make it" hands the app.
pub struct Wanted {
    pub name: String,
    pub size: u32,
    pub anims: Vec<MadeAnimation>,
}

struct Win {
    hwnd: HWND,
    dpi: u32,
    gfx: Rc<Gfx>,
    theme: Theme,
    shrink: f32,
    state: State,
    started: Instant,
    pick: HWND,
    name: HWND,
    sizes: Vec<HWND>,
    bgs: Vec<HWND>,
    lines: Vec<HWND>,
    tiles: Vec<HWND>,
    cancel: HWND,
    make: HWND,
    font: HFONT,
    field: HBRUSH,
    hover_close: bool,
    dc: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
    static HWND_CELL: Cell<isize> = const { Cell::new(0) };
    static DPI: Cell<u32> = const { Cell::new(96) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static DCRT: RefCell<Option<ID2D1DCRenderTarget>> = const { RefCell::new(None) };
}

/// The open window (for the message loop's IsDialogMessage).
pub fn hwnd() -> Option<HWND> {
    let h = HWND_CELL.get();
    (h != 0).then_some(HWND(h as *mut _))
}

fn with_win<R>(f: impl FnOnce(&mut Win) -> R) -> Option<R> {
    WIN.with(|s| match s.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => None,
    })
}

/// Open the window, or bring the open one to the front.
pub fn open(at: Place) {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    match create(at) {
        Ok(h) => unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
            if let Some(p) = with_win(|w| w.pick) {
                let _ = SetFocus(Some(p));
            }
        },
        Err(e) => {
            tracing::error!(error = %e, "the maker window could not be created");
            close();
        }
    }
}

pub fn close() {
    let h = HWND_CELL.replace(0);
    if h != 0 {
        unsafe {
            let _ = DestroyWindow(HWND(h as *mut _));
        }
    }
    let old = WIN.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.take()));
    if let Some(w) = old {
        unsafe {
            let _ = DeleteObject(w.font.into());
            let _ = DeleteObject(w.field.into());
        }
    }
    DCRT.with(|d| d.borrow_mut().take());
}

fn create(at: Place) -> Result<HWND> {
    let gfx = gfx::shared()?;
    let theme = Theme::system();
    let own = at.dpi.max(96) as f32;
    let room = (at.work.bottom - at.work.top) as f32 * 96.0 / H;
    let room = room.min((at.work.right - at.work.left) as f32 * 96.0 / W);
    let shrink = (room / own).clamp(0.5, 1.0);
    let s = own * shrink / 96.0;
    let dpi = (own * shrink) as u32;
    DPI.set(dpi);
    let (pw, ph) = ((W * s).round() as i32, (H * s).round() as i32);
    let x = (at.work.left + at.work.right - pw) / 2;
    let y = ((at.work.top + at.work.bottom - ph) / 2).max(at.work.top);
    unsafe {
        let instance: HINSTANCE =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into();
        if !REGISTERED.get() {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            REGISTERED.set(true);
        }
        let ex = if at.topmost {
            WS_EX_TOPMOST
        } else {
            WINDOW_EX_STYLE(0)
        };
        let hwnd = CreateWindowExW(
            ex,
            CLASS,
            w!("Make a character"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            x,
            y,
            pw,
            ph,
            None,
            None,
            Some(instance),
            None,
        )?;
        HWND_CELL.set(hwnd.0 as isize);
        super::dwm_frame(hwnd, theme.dark, theme.border);
        let button = |text: &str, style: WINDOW_STYLE| -> Result<HWND> {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                w!("BUTTON"),
                &HSTRING::from(text),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_CLIPSIBLINGS
                    | style
                    | WINDOW_STYLE((BS_OWNERDRAW | BS_NOTIFY) as u32),
                0,
                0,
                10,
                10,
                Some(hwnd),
                None,
                Some(instance),
                None,
            )
        };
        let group = WS_GROUP | WS_TABSTOP;
        let pick = button(PICK, group)?;
        let name = CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            w!("EDIT"),
            None,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_GROUP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            10,
            10,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )?;
        let (font, _) = super::control_font(dpi, 13.5, hwnd);
        SendMessageW(
            name,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(0)),
        );
        SendMessageW(name, EM_SETLIMITTEXT, Some(WPARAM(48)), None);
        let cue = HSTRING::from("Your pet's name");
        SendMessageW(
            name,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_ptr() as isize)),
        );
        let row = |labels: &[&str]| -> Result<Vec<HWND>> {
            labels
                .iter()
                .enumerate()
                .map(|(i, l)| button(l, if i == 0 { group } else { WS_TABSTOP }))
                .collect()
        };
        let sizes = row(&SIZES.map(|s| s.0))?;
        let bgs = row(&BACKGROUNDS.map(|s| s.0))?;
        let lines = row(&LINES.map(|s| s.0))?;
        let mut tiles = Vec::with_capacity(littleguy_character::AnimationName::ALL.len());
        for (i, a) in littleguy_character::AnimationName::ALL.iter().enumerate() {
            tiles.push(button(a.as_str(), if i == 0 { group } else { WS_TABSTOP })?);
        }
        let cancel = button(CANCEL, group)?;
        let make = button(MAKE, group)?;
        SetWindowLongPtrW(make, GWLP_ID, IDOK.0 as isize);
        SetWindowLongPtrW(cancel, GWLP_ID, IDCANCEL.0 as isize);
        let field = CreateSolidBrush(colorref(theme.pill));
        let win = Win {
            hwnd,
            dpi,
            gfx,
            theme,
            shrink,
            state: State::default(),
            started: Instant::now(),
            pick,
            name,
            sizes,
            bgs,
            lines,
            tiles,
            cancel,
            make,
            font,
            field,
            hover_close: false,
            dc: None,
        };
        win.arrange();
        win.sync();
        WIN.with(|w| *w.borrow_mut() = Some(win));
        Ok(hwnd)
    }
}

enum Action {
    None,
    Close,
    Pick,
    Make,
}

impl Win {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    /// Every control where this DPI wants it.
    fn arrange(&self) {
        let s = self.scale();
        let nr = gfx::inset(name_rect(), 1.0);
        let line = 20.0;
        let name = rect(
            nr.left + 9.0,
            (nr.top + nr.bottom - line) / 2.0,
            nr.right - 9.0,
            (nr.top + nr.bottom + line) / 2.0,
        );
        let fb = footer_buttons();
        let all = [(self.pick, pick_rect()), (self.name, name)]
            .into_iter()
            .chain(
                self.sizes
                    .iter()
                    .enumerate()
                    .map(|(i, h)| (*h, toggle_rect(2, &SIZE_W, i))),
            )
            .chain(
                self.bgs
                    .iter()
                    .enumerate()
                    .map(|(i, h)| (*h, toggle_rect(3, &BG_W, i))),
            )
            .chain(
                self.lines
                    .iter()
                    .enumerate()
                    .map(|(i, h)| (*h, toggle_rect(4, &LINE_W, i))),
            )
            .chain(
                self.tiles
                    .iter()
                    .enumerate()
                    .map(|(i, h)| (*h, tile_rect(i))),
            )
            .chain([(self.cancel, fb[0]), (self.make, fb[1])]);
        unsafe {
            for (h, r) in all {
                let _ = SetWindowPos(
                    h,
                    None,
                    (r.left * s).round() as i32,
                    (r.top * s).round() as i32,
                    ((r.right - r.left) * s).round() as i32,
                    ((r.bottom - r.top) * s).round() as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Buttons that can't be used yet are off; the timer runs while there is
    /// something to play.
    fn sync(&self) {
        let made = self.state.made.is_some();
        unsafe {
            let _ = EnableWindow(self.make, made);
            for h in &self.tiles {
                let _ = EnableWindow(*h, made);
            }
            if made {
                SetTimer(Some(self.hwnd), TIMER_FRAME, FRAME_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_FRAME);
            }
            let _ = RedrawWindow(
                Some(self.hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ALLCHILDREN,
            );
        }
    }

    fn ms(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    fn invalidate(&self, r: D2D_RECT_F) {
        let s = self.scale();
        let px = RECT {
            left: (r.left * s).floor() as i32,
            top: (r.top * s).floor() as i32,
            right: (r.right * s).ceil() as i32,
            bottom: (r.bottom * s).ceil() as i32,
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&px), false);
        }
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(self.hwnd, &mut ps);
            let rc = ps.rcPaint;
            if self.dc.is_none() {
                if let Ok(rt) = super::dc_target(&self.gfx.d2d) {
                    if let Ok(b) = rt.CreateSolidColorBrush(&col(0, 1.0), None) {
                        self.dc = Some((rt, b));
                    }
                }
            }
            let mut lost = false;
            if let Some((rt, b)) = self.dc.as_ref().filter(|_| !IsRectEmpty(&rc).as_bool()) {
                rt.SetDpi(self.dpi as f32, self.dpi as f32);
                if rt.BindDC(ps.hdc, &rc).is_ok() {
                    let s = self.scale();
                    let v = View {
                        g: &self.gfx,
                        theme: &self.theme,
                        state: &self.state,
                        ms: self.ms(),
                        hover_close: self.hover_close,
                        name_focused: GetFocus() == self.name,
                        stand_ins: None,
                    };
                    rt.BeginDraw();
                    rt.SetTransform(&windows_numerics::Matrix3x2::translation(
                        -rc.left as f32 / s,
                        -rc.top as f32 / s,
                    ));
                    paint(rt, b, &v);
                    lost = rt
                        .EndDraw(None, None)
                        .is_err_and(|e| e.code() == D2DERR_RECREATE_TARGET);
                }
            }
            if lost {
                self.dc = None;
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn press(&mut self, h: HWND) -> Action {
        let o = &mut self.state.options;
        if h == self.pick {
            return Action::Pick;
        }
        if h == self.make {
            return Action::Make;
        }
        if h == self.cancel {
            return Action::Close;
        }
        if let Some(i) = self.tiles.iter().position(|t| *t == h) {
            self.state.selected = i;
            unsafe {
                for t in &self.tiles {
                    let _ = InvalidateRect(Some(*t), None, false);
                }
            }
            self.invalidate(stage_rect());
            return Action::None;
        }
        let changed = if let Some(i) = self.sizes.iter().position(|t| *t == h) {
            o.size = SIZES[i].1;
            true
        } else if let Some(i) = self.bgs.iter().position(|t| *t == h) {
            o.background = BACKGROUNDS[i].1;
            true
        } else if let Some(i) = self.lines.iter().position(|t| *t == h) {
            o.outline = LINES[i].1;
            true
        } else {
            false
        };
        if changed {
            self.state.rebuild();
            self.sync();
        }
        Action::None
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<(isize, Action)> {
        let s = self.scale();
        let on_close = |lp: LPARAM| {
            let (x, y) = lparam_pt(lp);
            gfx::contains(&close_rect(), x as f32 / s, y as f32 / s)
        };
        unsafe {
            match msg {
                WM_PAINT => {
                    self.paint();
                    Some((0, Action::None))
                }
                WM_COMMAND => {
                    let code = crate::win::HIWORD(wp.0);
                    let id = crate::win::LOWORD(wp.0) as i32;
                    let from = HWND(lp.0 as *mut _);
                    match code {
                        BN_CLICKED | BN_DOUBLECLICKED => {
                            if id == IDCANCEL.0 {
                                return Some((0, Action::Close));
                            }
                            // Enter: "Make it", unless a button has the focus.
                            let on = GetFocus();
                            let enter = from.is_invalid()
                                || (from == self.make && on != self.make && on != self.name);
                            let h = if enter && !on.is_invalid() { on } else { from };
                            let h = if h == self.name { self.make } else { h };
                            Some((0, self.press(h)))
                        }
                        EN_SETFOCUS | EN_KILLFOCUS if from == self.name => {
                            self.invalidate(gfx::inset(name_rect(), -2.0));
                            Some((0, Action::None))
                        }
                        BN_SETFOCUS | BN_KILLFOCUS => {
                            let _ = InvalidateRect(Some(from), None, false);
                            Some((0, Action::None))
                        }
                        _ => Some((0, Action::None)),
                    }
                }
                WM_MOUSEMOVE => {
                    let hot = on_close(lp);
                    if hot != self.hover_close {
                        self.hover_close = hot;
                        self.invalidate(close_rect());
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    Some((0, Action::None))
                }
                WM_MOUSELEAVE => {
                    if self.hover_close {
                        self.hover_close = false;
                        self.invalidate(close_rect());
                    }
                    Some((0, Action::None))
                }
                WM_LBUTTONDOWN => Some((
                    0,
                    if on_close(lp) {
                        Action::Close
                    } else {
                        Action::None
                    },
                )),
                WM_TIMER if wp.0 == TIMER_FRAME => {
                    self.invalidate(stage_rect());
                    for t in &self.tiles {
                        let _ = InvalidateRect(Some(*t), None, false);
                    }
                    Some((0, Action::None))
                }
                WM_CTLCOLOREDIT => {
                    let dc = HDC(wp.0 as *mut _);
                    SetTextColor(dc, colorref(self.theme.text));
                    SetBkColor(dc, colorref(self.theme.pill));
                    Some((self.field.0 as isize, Action::None))
                }
                WM_DPICHANGED => {
                    let own = super::zoomed(crate::win::LOWORD(wp.0));
                    self.dpi = (own as f32 * self.shrink) as u32;
                    DPI.set(self.dpi);
                    let (font, _) = super::control_font(self.dpi, 13.5, self.hwnd);
                    SendMessageW(
                        self.name,
                        WM_SETFONT,
                        Some(WPARAM(font.0 as usize)),
                        Some(LPARAM(1)),
                    );
                    let _ = DeleteObject(std::mem::replace(&mut self.font, font).into());
                    let r = *(lp.0 as *const RECT);
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    self.arrange();
                    Some((0, Action::None))
                }
                WM_CLOSE => Some((0, Action::Close)),
                _ => None,
            }
        }
    }

    /// The label and look of one of the buttons.
    fn button_look(&self, h: HWND) -> (&'static str, ButtonStyle) {
        let o = &self.state.options;
        let pick = |labels: &[(&'static str, bool)], hs: &[HWND]| {
            hs.iter().position(|x| *x == h).map(|i| {
                let (l, on) = labels[i];
                (
                    l,
                    if on {
                        ButtonStyle::Primary
                    } else {
                        ButtonStyle::Secondary
                    },
                )
            })
        };
        let sizes = SIZES.map(|(l, v)| (l, v == o.size));
        let bgs = BACKGROUNDS.map(|(l, v)| (l, v == o.background));
        let lines = LINES.map(|(l, v)| (l, v == o.outline));
        pick(&sizes, &self.sizes)
            .or_else(|| pick(&bgs, &self.bgs))
            .or_else(|| pick(&lines, &self.lines))
            .unwrap_or(if h == self.make {
                (MAKE, ButtonStyle::Primary)
            } else if h == self.cancel {
                (CANCEL, ButtonStyle::Secondary)
            } else {
                (PICK, ButtonStyle::Secondary)
            })
    }
}

/// WM_DRAWITEM: a tile or a button.
fn draw_item(di: &DRAWITEMSTRUCT) {
    let drawn = WIN.with(|w| {
        let w = w.try_borrow().ok()?;
        let w = w.as_ref()?;
        let (g, t) = (&w.gfx, &w.theme);
        DCRT.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                *slot = super::dc_target(&g.d2d).ok();
            }
            let rt = slot.clone()?;
            unsafe {
                let dpi = w.dpi as f32;
                rt.SetDpi(dpi, dpi);
                let rc = di.rcItem;
                rt.BindDC(di.hDC, &rc).ok()?;
                let b = rt.CreateSolidColorBrush(&col(t.panel, 1.0), None).ok()?;
                let s = dpi / 96.0;
                let r = rect(
                    0.0,
                    0.0,
                    (rc.right - rc.left) as f32 / s,
                    (rc.bottom - rc.top) as f32 / s,
                );
                let has = |f: u32| (di.itemState.0 & f) != 0;
                let (focused, pressed) = (has(ODS_FOCUS.0), has(ODS_SELECTED.0));
                rt.BeginDraw();
                rt.Clear(Some(&col(t.panel, 1.0)));
                match w.tiles.iter().position(|h| *h == di.hwndItem) {
                    Some(i) => draw_tile(&rt, g, &b, t, r, &w.state, i, w.ms(), focused),
                    None => {
                        let (label, style) = w.button_look(di.hwndItem);
                        let on = !has(ODS_DISABLED.0);
                        draw_button(&rt, g, &b, t, r, label, style, on, focused, pressed);
                    }
                }
                if rt.EndDraw(None, None).is_err() {
                    *slot = None;
                }
            }
            Some(())
        })
    });
    if drawn.is_none() && hwnd().is_some() {
        unsafe {
            let _ = InvalidateRect(Some(di.hwndItem), None, false);
        }
    }
}

/// "Choose picture...": the file dialog, then the art.
fn choose_picture() {
    let Some(owner) = hwnd() else { return };
    let Some(path) = super::pick::picture(owner) else {
        return;
    };
    let loaded = load_picture(&path);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = with_win(|w| {
        match loaded {
            Ok(pic) => {
                w.state.picture = Some((path, pic));
                w.state.rebuild();
            }
            Err(e) => {
                w.state.picture = None;
                w.state.rebuild();
                w.state.error = Some(e);
            }
        }
        w.sync();
        let empty = super::window_text(w.name).trim().is_empty();
        (empty && w.state.made.is_some()).then_some(w.name)
    })
    .flatten();
    // A name to start from, if it looks like one (not IMG_2041).
    if let Some(h) = name {
        let plain = stem
            .chars()
            .all(|c| c.is_alphabetic() || c == ' ' || c == '-');
        if plain && !stem.is_empty() && stem.len() <= 24 {
            unsafe {
                let _ = SetWindowTextW(h, &HSTRING::from(stem.as_str()));
            }
        }
    }
}

/// "Make it".
fn make_it() {
    let wanted = with_win(|w| {
        let name = super::window_text(w.name).trim().to_string();
        if name.is_empty() {
            w.state.error = Some("Give them a name first.".into());
            unsafe {
                let _ = SetFocus(Some(w.name));
            }
            w.invalidate(rect(0.0, H - FOOTER_H, W, H));
            return None;
        }
        let m = w.state.made.take()?;
        w.state.error = None;
        Some(Wanted {
            name,
            size: w.state.options.size,
            anims: m.anims,
        })
    })
    .flatten();
    if let Some(wanted) = wanted {
        close();
        crate::app::make_character(wanted);
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCALCSIZE => return LRESULT(0),
            WM_NCACTIVATE => return DefWindowProcW(hwnd, msg, wp, LPARAM(-1)),
            WM_ERASEBKGND => return LRESULT(1),
            WM_NCHITTEST => {
                let (x, y) = lparam_pt(lp);
                let mut p = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut p);
                let s = DPI.get() as f32 / 96.0;
                let (dx, dy) = (p.x as f32 / s, p.y as f32 / s);
                let drag = dy < HEADER_H && !gfx::contains(&close_rect(), dx, dy);
                return LRESULT(if drag { HTCAPTION } else { HTCLIENT } as isize);
            }
            WM_CTLCOLORBTN => {
                let panel = Theme::system().panel;
                SetDCBrushColor(HDC(wp.0 as *mut _), colorref(panel));
                return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
            }
            WM_DRAWITEM => {
                draw_item(&*(lp.0 as *const DRAWITEMSTRUCT));
                return LRESULT(1);
            }
            WM_PAINT if WIN.with(|w| w.try_borrow_mut().is_err()) => return LRESULT(0),
            _ => {}
        }
        match with_win(|w| w.handle(msg, wp, lp)).flatten() {
            Some((v, action)) => {
                match action {
                    Action::None => {}
                    Action::Close => close(),
                    Action::Pick => choose_picture(),
                    Action::Make => make_it(),
                }
                LRESULT(v)
            }
            None => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_fits_without_overlapping() {
        let mut all = vec![pick_rect(), name_rect(), stage_rect(), close_rect()];
        all.extend((0..2).map(|i| toggle_rect(2, &SIZE_W, i)));
        all.extend((0..3).map(|i| toggle_rect(3, &BG_W, i)));
        all.extend((0..2).map(|i| toggle_rect(4, &LINE_W, i)));
        all.extend((0..12).map(tile_rect));
        all.extend(footer_buttons());
        for (i, a) in all.iter().enumerate() {
            assert!(
                a.left >= 0.0 && a.right <= W && a.top >= 0.0 && a.bottom <= H,
                "{i}"
            );
            for b in &all[i + 1..] {
                let apart = a.right <= b.left
                    || b.right <= a.left
                    || a.bottom <= b.top
                    || b.bottom <= a.top;
                assert!(apart, "{a:?} {b:?}");
            }
        }
        // The tiles end above the footer.
        assert!(tile_rect(11).bottom <= H - FOOTER_H);
    }

    #[test]
    fn plays_each_animation_in_turn() {
        let mut pic = Rgba::new(60, 60);
        for y in 10..50 {
            for x in 15..45 {
                pic.px[y * 60 + x] = [200, 120, 40, 255];
            }
        }
        let mut st = State {
            picture: Some((PathBuf::from("pet.png"), pic)),
            ..State::default()
        };
        st.rebuild();
        let m = st.made.as_ref().unwrap();
        let idle = &m.anims[0];
        assert!(m.frame(0, 0) == m.frames[0].first());
        let first = idle.frames[0].ms as u128;
        assert!(m.frame(0, first) == m.frames[0].get(1));
        // A one-off rests on its last frame, then plays again.
        let blink = &m.anims[1];
        let all: u128 = blink.frames.iter().map(|f| f.ms as u128).sum();
        assert!(m.frame(1, all + 10) == m.frames[1].last());
        assert!(m.frame(1, all + REST_MS as u128) == m.frames[1].first());
        assert!(st.status().contains("pixels"));
    }

    /// A pack from a real picture, to look at: `LITTLEGUY_PICTURE=<file>
    /// LITTLEGUY_OUT=<folder> cargo test -p little-guy make_from_a_picture
    /// -- --ignored`.
    #[test]
    #[ignore]
    fn make_from_a_picture() {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let pic = std::env::var_os("LITTLEGUY_PICTURE").expect("LITTLEGUY_PICTURE");
        let out = std::env::var_os("LITTLEGUY_OUT").expect("LITTLEGUY_OUT");
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let pic = load_picture(Path::new(&pic)).unwrap();
        for size in [32, 48] {
            let o = Options {
                size,
                ..Options::default()
            };
            let s = maker::sprite(&pic, &o).unwrap();
            println!("{size}: {}x{} eyes {:?}", s.art.w, s.art.h, s.eyes);
            let anims = maker::animate(&s, size);
            let dir = Path::new(&out).join(format!("pet-{size}"));
            maker::write_pack(&dir, "pet", "Pet", size, &anims).unwrap();
        }
    }
}
