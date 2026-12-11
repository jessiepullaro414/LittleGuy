//! The wardrobe window, opened by `/wardrobe` and the tray's "Wardrobe..."
//! item: the character wearing its outfit on the left, the items on the
//! right, a tab for each spot they go on. Clicking an item puts it on or takes it off at once, on the desktop
//! too. One instance; opening it again brings it to the front.
//!
//! The same look as the settings window: a borderless DWM-rounded popup, a
//! drawn header, and owner-drawn native buttons for the items, so Tab, Space
//! and screen readers work (a button's text says the item and its state).
//! Arrow keys move around the grid; Enter picks; Esc closes.
//!
//! State is a thread-local `RefCell`, borrowed with `try_borrow_mut`. Picking
//! an item calls the app with it released, and the app may call [`refresh`]
//! back from there.

use super::gfx::{
    self, col, draw_icon, draw_text, inset, metrics, rect, rrect, Gfx, Theme, ICON_CHECK,
    ICON_CLOSE,
};
use super::settings::{draw_button, ButtonStyle};
use super::{colorref, lparam_pt};
use crate::geometry::Rect;
use littleguy_character::{AnimationName, CharacterPack, Item, Outfit, Slot};
use littleguy_rewards::{unlock_hint, ItemState, Unlock, WardrobeItem};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("LittleGuyWardrobe");

// ---- metrics (DIP) ------------------------------------------------------------
pub const W: f32 = 858.0;
const HEADER_H: f32 = 52.0;
const FOOTER_H: f32 = 72.0;
const PAD_X: f32 = 24.0;
const STAGE_W: f32 = 212.0;
const TABS_H: f32 = 34.0;
const GRID_Y: f32 = HEADER_H + TABS_H + 12.0;
const COLS: usize = 6;
const TILE_H: f32 = 112.0;
const GAP: f32 = 8.0;
const GRID_X: f32 = PAD_X + STAGE_W + 16.0;
const TILE_W: f32 = (W - PAD_X - GRID_X - GAP * (COLS as f32 - 1.0)) / COLS as f32;

const TIMER_FRAME: usize = 1;
const WM_APP_MOVE: u32 = WM_APP + 20;

pub const DEFAULT_TIP: &str =
    "Click something to try it on. To keep a look, type /outfit save and a name in the chat.";
const SURPRISE: &str = "Surprise me";
const CLEAR: &str = "Take it all off";
const DONE: &str = "Done";
/// The rim around items in the dark theme.
const RIM_DARK: u32 = 0x6B6159;

// ---- what it shows --------------------------------------------------------------

/// A small premultiplied BGRA picture.
#[derive(Clone, Debug, PartialEq)]
struct Pixels {
    w: u32,
    h: u32,
    px: Vec<u32>,
}

impl Pixels {
    fn from_rgba(w: u32, h: u32, rgba: &[u8]) -> Self {
        Pixels {
            w,
            h,
            px: rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&[r, g, b, a]| crate::render::premultiply(r, g, b, a))
                .collect(),
        }
    }

    /// The picture with a one-pixel rim of `rgb` around it, so that its dark
    /// outline shows on a dark tile. One pixel larger on every side.
    fn rimmed(&self, rgb: u32) -> Self {
        let (w, h) = (self.w + 2, self.h + 2);
        let at = |x: i64, y: i64| -> u32 {
            let (x, y) = (x - 1, y - 1);
            if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
                return 0;
            }
            self.px[(y * self.w as i64 + x) as usize]
        };
        let px = (0..h as i64)
            .flat_map(|y| (0..w as i64).map(move |x| (x, y)))
            .map(|(x, y)| {
                let own = at(x, y);
                let near = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .any(|(dx, dy)| at(x + dx, y + dy) >> 24 == 0xff);
                if own == 0 && near {
                    0xff00_0000 | rgb
                } else {
                    own
                }
            })
            .collect();
        Pixels { w, h, px }
    }
}

/// One item as its tile shows it.
#[derive(Clone, Debug, PartialEq)]
struct Tile {
    id: &'static str,
    name: &'static str,
    state: ItemState,
    worn: bool,
    /// Where it goes, which is also its tab.
    slot: Slot,
    /// How to get it, or its season for a seasonal one.
    hint: String,
    seasonal: bool,
    art: Option<Pixels>,
}

impl Tile {
    /// The small line under the name.
    fn caption(&self) -> &'static str {
        match self.state {
            _ if self.worn => "Wearing",
            ItemState::Owned => spot(self.slot),
            ItemState::InSeason => "In season",
            ItemState::OutOfSeason => "Out of season",
            ItemState::Locked => "Locked",
        }
    }

    fn wearable(&self) -> bool {
        matches!(self.state, ItemState::Owned | ItemState::InSeason)
    }

    /// The line at the bottom of the window while it is pointed at.
    fn tip(&self) -> String {
        let n = self.name;
        match self.state {
            _ if self.worn => format!("{n}: click to take it off."),
            ItemState::Owned => format!("{n}: click to put it on."),
            ItemState::InSeason => {
                format!("{n}: {}. Wear it once and you keep it.", self.hint)
            }
            _ if self.seasonal => format!("{n}: locked until it's {}.", self.hint),
            _ => format!("{n}: locked. To get it: {}.", self.hint),
        }
    }

    /// What a screen reader says.
    fn spoken(&self) -> String {
        if self.worn || self.wearable() {
            format!("{}, {}", self.name, self.caption())
        } else {
            format!("{}, {}, {}", self.name, self.caption(), self.hint)
        }
    }
}

/// The character and the items.
#[derive(Clone, Debug, PartialEq)]
pub struct Data {
    character: String,
    /// The idle animation, dressed. Hats reach above the character's own
    /// frame: `body` is where that frame (x, y, w, h) sits in the pictures.
    frames: Vec<Pixels>,
    frame_ms: Vec<u32>,
    body: (u32, u32, u32, u32),
    tiles: Vec<Tile>,
}

impl Data {
    /// From the inventory and the ids of what the character wears. `still`
    /// keeps it on its first frame (reduced motion).
    pub fn new(
        pack: &CharacterPack,
        items: &[Item],
        inventory: &[WardrobeItem],
        worn: &[&str],
        still: bool,
    ) -> Data {
        let on: Vec<&Item> = worn
            .iter()
            .filter_map(|id| items.iter().find(|i| i.id == *id))
            .collect();
        let outfit = Outfit::new(pack.id(), &on);
        let pad = outfit.margins(pack);
        let (fw, fh) = pack.frame_size();
        let (w, h) = (fw + pad.left + pad.right, fh + pad.top + pad.bottom);
        let idle = pack.animation(AnimationName::Idle);
        let n = if still { 1 } else { idle.frames.len() };
        let mut buf = Vec::new();
        let frames = (0..n)
            .map(|i| {
                outfit.compose_padded_into(idle, i, pad, &mut buf);
                Pixels::from_rgba(w, h, &buf)
            })
            .collect();

        let mut tiles: Vec<(usize, Tile)> = inventory
            .iter()
            .map(|w| {
                let slot = Slot::ALL.iter().position(|s| *s == w.def.slot);
                let tile = Tile {
                    id: w.def.id,
                    name: w.def.name,
                    state: w.state,
                    worn: worn.contains(&w.def.id),
                    slot: w.def.slot,
                    hint: unlock_hint(w.def),
                    seasonal: matches!(w.def.unlock, Unlock::Season(_)),
                    art: items.iter().find(|i| i.id == w.def.id).map(|i| {
                        let (a, _) = i.fit_for(pack.id());
                        Pixels::from_rgba(a.width, a.height, &a.rgba)
                    }),
                };
                (slot.unwrap_or(usize::MAX), tile)
            })
            .collect();
        tiles.sort_by_key(|(slot, _)| *slot);
        Data {
            character: pack.name().to_string(),
            frames,
            frame_ms: idle.frame_ms.clone(),
            body: (pad.left, pad.top, fw, fh),
            tiles: tiles.into_iter().map(|(_, t)| t).collect(),
        }
    }

    fn any_worn(&self) -> bool {
        self.tiles.iter().any(|t| t.worn)
    }

    fn wearing(&self) -> String {
        let names: Vec<&str> = self
            .tiles
            .iter()
            .filter(|t| t.worn)
            .map(|t| t.name)
            .collect();
        if names.is_empty() {
            "Nothing on yet".into()
        } else {
            names.join(", ")
        }
    }

    /// How long frame `n` shows, if the character moves.
    fn frame_time(&self, n: usize) -> Option<u32> {
        (self.frames.len() > 1).then(|| self.frame_ms.get(n).copied().unwrap_or(150).max(30))
    }

    /// The items on a tab.
    fn tab(&self, tab: usize) -> impl Iterator<Item = &Tile> {
        let slot = Slot::ALL.get(tab).copied();
        self.tiles.iter().filter(move |t| Some(t.slot) == slot)
    }

    fn tile(&self, tab: usize, i: usize) -> Option<&Tile> {
        self.tab(tab).nth(i)
    }

    /// How many items the fullest tab has.
    fn most(&self) -> usize {
        let tabs = 0..Slot::ALL.len();
        tabs.map(|t| self.tab(t).count()).max().unwrap_or(0)
    }

    /// The window's height.
    pub fn height(&self) -> f32 {
        height(self.most())
    }
}

fn spot(slot: Slot) -> &'static str {
    match slot {
        Slot::Head => "Head",
        Slot::Face => "Face",
        Slot::Waist => "Neck",
        Slot::Body => "Body",
        Slot::Feet => "Feet",
        Slot::Back => "Back",
    }
}

// ---- layout -------------------------------------------------------------------

// `n` below is how many items the fullest tab has.

fn grid_h(n: usize) -> f32 {
    let rows = n.div_ceil(COLS).max(3) as f32;
    rows * TILE_H + (rows - 1.0) * GAP
}

fn height(n: usize) -> f32 {
    GRID_Y + grid_h(n) + FOOTER_H
}

fn tile_rect(i: usize) -> D2D_RECT_F {
    let x = GRID_X + (i % COLS) as f32 * (TILE_W + GAP);
    let y = GRID_Y + (i / COLS) as f32 * (TILE_H + GAP);
    rect(x, y, x + TILE_W, y + TILE_H)
}

fn stage_rect(n: usize) -> D2D_RECT_F {
    rect(PAD_X, HEADER_H, PAD_X + STAGE_W, GRID_Y + grid_h(n))
}

fn tab_rect(i: usize) -> D2D_RECT_F {
    let n = Slot::ALL.len() as f32;
    let w = (W - PAD_X - GRID_X - GAP * (n - 1.0)) / n;
    let x = GRID_X + i as f32 * (w + GAP);
    rect(x, HEADER_H, x + w, HEADER_H + TABS_H)
}

fn close_rect() -> D2D_RECT_F {
    super::settings::close_rect(W)
}

/// "Surprise me", "Take it all off" and "Done".
fn buttons(n: usize) -> [D2D_RECT_F; 3] {
    let y = height(n) - FOOTER_H + 19.0;
    let done = rect(W - PAD_X - 92.0, y, W - PAD_X, y + 34.0);
    let clear = rect(done.left - GAP - 124.0, y, done.left - GAP, y + 34.0);
    let surprise = rect(clear.left - GAP - 112.0, y, clear.left - GAP, y + 34.0);
    [surprise, clear, done]
}

// ---- painting -----------------------------------------------------------------

fn px_scale(rt: &ID2D1RenderTarget) -> f32 {
    let (mut x, mut y) = (96.0, 96.0);
    unsafe { rt.GetDpi(&mut x, &mut y) };
    x / 96.0
}

/// Text centred in a box `w` wide.
fn centred(
    g: &Gfx,
    fmt: &IDWriteTextFormat,
    size: f32,
    text: &str,
    w: f32,
) -> Option<IDWriteTextLayout> {
    let l = g.layout(text, fmt, w).ok()?;
    unsafe {
        let _ = l.SetFontSize(size, gfx::range(0, text.encode_utf16().count() as u32));
        let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    }
    Some(l)
}

/// How many whole screen pixels per art pixel fit `w` x `h` art in a box (DIP).
fn whole_scale(s: f32, box_w: f32, box_h: f32, w: u32, h: u32) -> f32 {
    (box_w * s / w.max(1) as f32)
        .min(box_h * s / h.max(1) as f32)
        .floor()
        .max(1.0)
}

/// Pixel art, `k` screen pixels per art pixel, on whole screen pixels.
fn draw_pixels(rt: &ID2D1RenderTarget, p: &Pixels, x: f32, y: f32, k: f32, opacity: f32) {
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
            opacity,
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
        );
    }
}

pub struct View<'a> {
    pub g: &'a Gfx,
    pub theme: &'a Theme,
    pub data: &'a Data,
    pub status: &'a str,
    pub tab: usize,
    pub frame: usize,
    pub hover_close: bool,
    /// Snapshots: draw the tiles and buttons too.
    pub stand_ins: bool,
}

/// Everything but the buttons.
pub fn paint(rt: &ID2D1RenderTarget, b: &ID2D1SolidColorBrush, v: &View) {
    let (g, t, d) = (v.g, v.theme, v.data);
    let n = d.most();
    unsafe {
        let set = |c: u32| b.SetColor(&col(c, 1.0));
        set(t.panel);
        rt.FillRectangle(&rect(0.0, 0.0, W, height(n)), b);
        set(t.text);
        if let Ok(title) = g.layout("Wardrobe", &g.title_fmt, 300.0) {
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

        // The character.
        let st = stage_rect(n);
        set(t.card);
        rt.FillRoundedRectangle(&rrect(st, 10.0), b);
        let floor = st.top + 272.0;
        let mid = (st.left + st.right) / 2.0;
        if let Some(p) = d.frames.get(v.frame % d.frames.len().max(1)) {
            let s = px_scale(rt);
            let (bx, by, bw, bh) = d.body;
            let k = whole_scale(s, STAGE_W - 60.0, 160.0, bw, bh);
            let dip = k / s;
            let (cw, ch) = (bw as f32 * dip, bh as f32 * dip);
            b.SetColor(&col(t.text, if t.dark { 0.22 } else { 0.10 }));
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: windows_numerics::Vector2 {
                        x: mid,
                        y: floor - dip * 0.5,
                    },
                    radiusX: cw * 0.3,
                    radiusY: dip * 1.5,
                },
                b,
            );
            rt.PushAxisAlignedClip(&st, D2D1_ANTIALIAS_MODE_ALIASED);
            draw_pixels(
                rt,
                p,
                mid - cw / 2.0 - bx as f32 * dip,
                floor - ch - by as f32 * dip,
                k,
                1.0,
            );
            rt.PopAxisAlignedClip();
        }
        let tw = STAGE_W - 24.0;
        if let Some(l) = centred(g, &g.heading, 14.5, &d.character, tw) {
            set(t.text);
            draw_text(rt, &l, b, st.left + 12.0, floor + 18.0);
        }
        if let Some(l) = centred(g, &g.small, 12.0, &d.wearing(), tw) {
            set(t.text2);
            draw_text(rt, &l, b, st.left + 12.0, floor + 42.0);
        }

        // What is pointed at.
        let bs = buttons(n);
        if let Ok(l) = g.layout(v.status, &g.small, bs[0].left - 16.0 - PAD_X) {
            let m = metrics(&l).unwrap_or_default();
            set(t.text2);
            let y = (bs[0].top + bs[0].bottom - m.height) / 2.0;
            draw_text(rt, &l, b, PAD_X, y);
        }

        if v.stand_ins {
            for (i, slot) in Slot::ALL.iter().enumerate() {
                let worn = d.tab(i).any(|t| t.worn);
                draw_tab(rt, g, b, t, tab_rect(i), *slot, i == v.tab, worn, false);
            }
            for (i, tile) in d.tab(v.tab).enumerate() {
                draw_tile(rt, g, b, t, tile_rect(i), tile, false, false, false);
            }
            let (two, one) = (ButtonStyle::Secondary, ButtonStyle::Primary);
            draw_button(rt, g, b, t, bs[0], SURPRISE, two, true, false, false);
            draw_button(rt, g, b, t, bs[1], CLEAR, two, d.any_worn(), false, false);
            draw_button(rt, g, b, t, bs[2], DONE, one, true, false, false);
        }
    }
}

/// A tab: a spot's name, with a dot once something is worn there.
#[allow(clippy::too_many_arguments)]
fn draw_tab(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    t: &Theme,
    r: D2D_RECT_F,
    slot: Slot,
    open: bool,
    worn: bool,
    focused: bool,
) {
    unsafe {
        let set = |c: u32| b.SetColor(&col(c, 1.0));
        let rr = rrect(inset(r, 1.0), 8.0);
        if open {
            set(t.pill);
            rt.FillRoundedRectangle(&rr, b);
            set(t.accent);
            rt.DrawRoundedRectangle(&rr, b, 2.0, None);
        }
        if focused {
            set(t.pill_focus);
            rt.DrawRoundedRectangle(&rrect(inset(r, 4.0), 6.0), b, 1.5, None);
        }
        if let Some(l) = centred(g, &g.small, 13.0, spot(slot), r.right - r.left) {
            let m = metrics(&l).unwrap_or_default();
            set(if open { t.text } else { t.text2 });
            let y = (r.top + r.bottom - m.height) / 2.0;
            draw_text(rt, &l, b, r.left, y);
            if worn {
                set(t.accent);
                let dot = D2D1_ELLIPSE {
                    point: windows_numerics::Vector2 {
                        x: (r.left + r.right + m.width) / 2.0 + 8.0,
                        y: (r.top + r.bottom) / 2.0,
                    },
                    radiusX: 3.0,
                    radiusY: 3.0,
                };
                rt.FillEllipse(&dot, b);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tile(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    t: &Theme,
    r: D2D_RECT_F,
    tile: &Tile,
    hover: bool,
    focused: bool,
    pressed: bool,
) {
    unsafe {
        let set = |c: u32| b.SetColor(&col(c, 1.0));
        // What is worn can always be taken off.
        let can = tile.wearable() || tile.worn;
        let rr = rrect(inset(r, 1.0), 10.0);
        set(if pressed || hover {
            t.hover
        } else if tile.worn || !can {
            t.card
        } else {
            t.pill
        });
        rt.FillRoundedRectangle(&rr, b);
        if tile.worn {
            set(t.accent);
            rt.DrawRoundedRectangle(&rrect(inset(r, 1.5), 9.5), b, 2.5, None);
        } else {
            set(t.pill_border);
            rt.DrawRoundedRectangle(&rr, b, 1.0, None);
        }
        if focused {
            set(t.pill_focus);
            rt.DrawRoundedRectangle(&rrect(inset(r, 5.0), 7.0), b, 1.5, None);
        }
        // The art.
        let area = rect(r.left + 14.0, r.top + 14.0, r.right - 14.0, r.top + 54.0);
        let (aw, ah) = (area.right - area.left, area.bottom - area.top);
        if let Some(p) = &tile.art {
            let s = px_scale(rt);
            let rimmed = t.dark.then(|| p.rimmed(RIM_DARK));
            let p = rimmed.as_ref().unwrap_or(p);
            let k = whole_scale(s, aw, ah, p.w, p.h);
            let (dw, dh) = (p.w as f32 * k / s, p.h as f32 * k / s);
            draw_pixels(
                rt,
                p,
                area.left + (aw - dw) / 2.0,
                area.top + (ah - dh) / 2.0,
                k,
                if can { 1.0 } else { 0.35 },
            );
        }
        if tile.worn {
            let d = 16.0;
            let br = rect(
                r.right - 5.0 - d,
                r.top + 5.0,
                r.right - 5.0,
                r.top + 5.0 + d,
            );
            set(t.accent);
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: windows_numerics::Vector2 {
                        x: (br.left + br.right) / 2.0,
                        y: (br.top + br.bottom) / 2.0,
                    },
                    radiusX: d / 2.0,
                    radiusY: d / 2.0,
                },
                b,
            );
            set(t.accent_text);
            draw_icon(rt, g, b, ICON_CHECK, br, 9.0);
        }
        // Its name (up to two lines), and where it goes or why not.
        let tw = r.right - r.left - 12.0;
        if let Some(l) = centred(g, &g.small, 12.0, tile.name, tw) {
            let m = metrics(&l).unwrap_or_default();
            set(if can { t.text } else { t.text2 });
            draw_text(rt, &l, b, r.left + 6.0, r.top + 75.0 - m.height / 2.0);
        }
        if let Some(l) = centred(g, &g.small, 11.0, tile.caption(), tw) {
            set(if tile.worn { t.text } else { t.text2 });
            draw_text(rt, &l, b, r.left + 6.0, r.top + 94.0);
        }
    }
}

// ---- the window ---------------------------------------------------------------

/// Where to open it.
pub struct Place {
    /// The character's monitor.
    pub work: Rect,
    pub dpi: u32,
    pub topmost: bool,
}

struct Win {
    hwnd: HWND,
    dpi: u32,
    gfx: Rc<Gfx>,
    theme: Theme,
    data: Data,
    /// The layout's size next to the monitor's own (1.0, less on a screen
    /// too small for it).
    shrink: f32,
    tab: usize,
    tabs: Vec<HWND>,
    /// As many as the fullest tab needs; the open one shows its own.
    tiles: Vec<HWND>,
    surprise: HWND,
    clear: HWND,
    done: HWND,
    hover: Option<usize>,
    focus: Option<usize>,
    hover_close: bool,
    tracking: bool,
    frame: usize,
    /// What the last click did; gone once another tile is pointed at.
    message: Option<String>,
    dc: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
}

thread_local! {
    static WIN: RefCell<Option<Win>> = const { RefCell::new(None) };
    static HWND_CELL: Cell<isize> = const { Cell::new(0) };
    /// The window's `Win::dpi`, for messages that come while it is in use.
    static DPI: Cell<u32> = const { Cell::new(96) };
    /// The tab that was open last.
    static LAST_TAB: Cell<usize> = const { Cell::new(0) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    /// The render target for the owner-drawn buttons.
    static DCRT: RefCell<Option<ID2D1DCRenderTarget>> = const { RefCell::new(None) };
}

/// The open wardrobe window (for the message loop's IsDialogMessage).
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

/// Open the window, or bring the open one (with fresh contents) to the front.
pub fn open(data: Data, at: Place) {
    if let Some(h) = hwnd() {
        refresh(data);
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    match create(data, at) {
        Ok(h) => unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
            let first = with_win(|w| {
                let mut t = w.data.tab(w.tab);
                let i = t
                    .position(|t| t.worn)
                    .or_else(|| w.data.tab(w.tab).position(Tile::wearable))
                    .unwrap_or(0);
                w.tiles.get(i).copied()
            });
            if let Some(Some(f)) = first {
                let _ = SetFocus(Some(f));
            }
        },
        Err(e) => {
            tracing::error!(error = %e, "wardrobe window could not be created");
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
    drop(old);
    DCRT.with(|d| d.borrow_mut().take());
}

/// New contents for the open window: another outfit, character or unlock.
pub fn refresh(data: Data) {
    with_win(|w| {
        w.data = data;
        w.frame = 0;
        w.start_timer();
    });
    sync();
}

/// Open a tab.
fn open_tab(tab: usize) {
    with_win(|w| {
        w.tab = tab;
        w.hover = None;
        w.message = None;
        LAST_TAB.set(tab);
    });
    sync();
}

/// Make the buttons say and show what the window holds.
fn sync() {
    let Some((tiles, clear, any)) = with_win(|w| {
        let mut spoken = w.data.tab(w.tab).map(Tile::spoken);
        let tiles: Vec<(HWND, Option<String>)> =
            w.tiles.iter().map(|h| (*h, spoken.next())).collect();
        (tiles, w.clear, w.data.any_worn())
    }) else {
        return;
    };
    unsafe {
        let focus = GetFocus();
        let stays = tiles.iter().any(|(h, t)| *h == focus && t.is_some());
        for (i, (h, text)) in tiles.iter().enumerate() {
            if let Some(t) = text {
                if super::window_text(*h) != *t {
                    let _ = SetWindowTextW(*h, &HSTRING::from(t.as_str()));
                }
            }
            // One tile is a tab stop: the focused one, else the first.
            let stop = if stays { *h == focus } else { i == 0 };
            let st = GetWindowLongPtrW(*h, GWL_STYLE);
            let bit = WS_TABSTOP.0 as isize;
            let to = if stop { st | bit } else { st & !bit };
            if to != st {
                SetWindowLongPtrW(*h, GWL_STYLE, to);
            }
            let show = if text.is_some() { SW_SHOWNA } else { SW_HIDE };
            let _ = ShowWindow(*h, show);
        }
        // A disabled button must not keep the focus.
        if !any && focus == clear {
            if let Some((h, _)) = tiles.first() {
                let _ = SetFocus(Some(*h));
            }
        }
        let _ = EnableWindow(clear, any);
        if let Some(h) = hwnd() {
            let _ = RedrawWindow(Some(h), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN);
        }
    }
}

fn create(data: Data, at: Place) -> Result<HWND> {
    let gfx = gfx::shared()?;
    let theme = Theme::system();
    // Whole rows: a cheat code can add an item while this is open.
    let n = data.most().div_ceil(COLS) * COLS;
    let own = at.dpi.max(96) as f32;
    let room = (at.work.bottom - at.work.top) as f32 * 96.0 / height(n);
    let room = room.min((at.work.right - at.work.left) as f32 * 96.0 / W);
    let shrink = (room / own).clamp(0.5, 1.0);
    let s = own * shrink / 96.0;
    let dpi = (own * shrink) as u32;
    DPI.set(dpi);
    let (pw, ph) = ((W * s).round() as i32, (height(n) * s).round() as i32);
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
            w!("Little Guy wardrobe"),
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
        let style = |i: usize| match i {
            0 => WS_GROUP | WS_TABSTOP,
            _ => WINDOW_STYLE(0),
        };
        let tab = LAST_TAB.get();
        let mut tabs = Vec::with_capacity(Slot::ALL.len());
        for (i, slot) in Slot::ALL.iter().enumerate() {
            let h = button(spot(*slot), style(i))?;
            let _ = SetWindowSubclass(h, Some(tab_proc), 1, i);
            tabs.push(h);
        }
        let mut tiles = Vec::with_capacity(n);
        for i in 0..n {
            let h = button("", style(i))?;
            let _ = SetWindowSubclass(h, Some(tile_proc), 1, i);
            tiles.push(h);
        }
        let surprise = button(SURPRISE, WS_GROUP | WS_TABSTOP)?;
        let clear = button(CLEAR, WS_GROUP | WS_TABSTOP)?;
        let done = button(DONE, WS_GROUP | WS_TABSTOP)?;
        // Enter arrives as a press of IDOK, Esc as IDCANCEL (IsDialogMessage).
        SetWindowLongPtrW(done, GWLP_ID, IDOK.0 as isize);
        let _ = EnableWindow(clear, data.any_worn());
        let win = Win {
            hwnd,
            dpi,
            gfx,
            theme,
            data,
            shrink,
            tab,
            tabs,
            tiles,
            surprise,
            clear,
            done,
            hover: None,
            focus: None,
            hover_close: false,
            tracking: false,
            frame: 0,
            message: None,
            dc: None,
        };
        win.arrange();
        win.start_timer();
        WIN.with(|w| *w.borrow_mut() = Some(win));
        sync();
        Ok(hwnd)
    }
}

enum Action {
    None,
    Close,
    /// Put on or take off this item.
    Pick(&'static str),
    Surprise,
    Clear,
    /// Open a tab.
    Tab(usize),
}

impl Win {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    /// Show the current frame for its time.
    fn start_timer(&self) {
        unsafe {
            match self.data.frame_time(self.frame) {
                Some(ms) => {
                    SetTimer(Some(self.hwnd), TIMER_FRAME, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), TIMER_FRAME);
                }
            }
        }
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

    fn invalidate_status(&self) {
        let h = self.data.height();
        self.invalidate(rect(0.0, h - FOOTER_H, W, h));
    }

    fn invalidate_tile(&self, i: Option<usize>) {
        if let Some(h) = i.and_then(|i| self.tiles.get(i)) {
            unsafe {
                let _ = InvalidateRect(Some(*h), None, false);
            }
        }
    }

    fn status(&self) -> String {
        if let Some(m) = &self.message {
            return m.clone();
        }
        self.hover
            .or(self.focus)
            .and_then(|i| self.data.tile(self.tab, i))
            .map_or_else(|| DEFAULT_TIP.to_string(), Tile::tip)
    }

    fn set_hover(&mut self, i: Option<usize>) {
        if self.hover != i {
            self.invalidate_tile(self.hover);
            self.hover = i;
            self.message = None;
            self.invalidate_tile(i);
            self.invalidate_status();
        }
    }

    /// Put the tiles and buttons where this DPI wants them.
    fn arrange(&self) {
        let s = self.scale();
        let bs = buttons(self.data.most());
        let all = self
            .tiles
            .iter()
            .enumerate()
            .map(|(i, h)| (*h, tile_rect(i)))
            .chain(self.tabs.iter().enumerate().map(|(i, h)| (*h, tab_rect(i))))
            .chain([
                (self.surprise, bs[0]),
                (self.clear, bs[1]),
                (self.done, bs[2]),
            ]);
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
                    let status = self.status();
                    let v = View {
                        g: &self.gfx,
                        theme: &self.theme,
                        data: &self.data,
                        status: &status,
                        tab: self.tab,
                        frame: self.frame,
                        hover_close: self.hover_close,
                        stand_ins: false,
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

    fn command(&mut self, code: u32, id: i32, from: HWND) -> Action {
        match code {
            BN_CLICKED | BN_DOUBLECLICKED => {
                if id == IDCANCEL.0 {
                    return Action::Close;
                }
                // Enter comes as a press of Done, whatever has the focus.
                let on = unsafe { GetFocus() };
                let enter = from.is_invalid() || (from == self.done && on != self.done);
                self.press(if enter { on } else { from })
            }
            BN_SETFOCUS => {
                self.focus = self.tiles.iter().position(|t| *t == from);
                self.message = None;
                if self.focus.is_some() {
                    // Only the tile last used is a tab stop.
                    for h in &self.tiles {
                        unsafe {
                            let st = GetWindowLongPtrW(*h, GWL_STYLE);
                            let stop = WS_TABSTOP.0 as isize;
                            let st = if *h == from { st | stop } else { st & !stop };
                            SetWindowLongPtrW(*h, GWL_STYLE, st);
                        }
                    }
                }
                self.invalidate_status();
                Action::None
            }
            BN_KILLFOCUS => {
                self.focus = None;
                self.invalidate_status();
                Action::None
            }
            _ => Action::None,
        }
    }

    /// What pressing this button does.
    fn press(&self, h: HWND) -> Action {
        if h == self.clear {
            Action::Clear
        } else if h == self.surprise {
            Action::Surprise
        } else if let Some(i) = self.tabs.iter().position(|t| *t == h) {
            Action::Tab(i)
        } else if let Some(i) = self.tiles.iter().position(|t| *t == h) {
            match self.data.tile(self.tab, i) {
                Some(t) => Action::Pick(t.id),
                None => Action::None,
            }
        } else {
            Action::Close
        }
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
                WM_SIZE => {
                    self.arrange();
                    Some((0, Action::None))
                }
                WM_DPICHANGED => {
                    let own = super::zoomed(crate::win::LOWORD(wp.0));
                    self.dpi = (own as f32 * self.shrink) as u32;
                    DPI.set(self.dpi);
                    // Windows' suggested rect, once the borrow is released.
                    let r = *(lp.0 as *const RECT);
                    let _ = PostMessageW(
                        Some(self.hwnd),
                        WM_APP_MOVE,
                        WPARAM(0),
                        LPARAM(Box::into_raw(Box::new(r)) as isize),
                    );
                    Some((0, Action::None))
                }
                WM_COMMAND => {
                    let code = crate::win::HIWORD(wp.0);
                    let id = crate::win::LOWORD(wp.0) as i32;
                    Some((0, self.command(code, id, HWND(lp.0 as *mut _))))
                }
                WM_MOUSEMOVE => {
                    if !self.tracking {
                        self.tracking = track_leave(self.hwnd);
                    }
                    let hot = on_close(lp);
                    if hot != self.hover_close {
                        self.hover_close = hot;
                        self.invalidate(close_rect());
                    }
                    Some((0, Action::None))
                }
                WM_MOUSELEAVE => {
                    self.tracking = false;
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
                    self.frame = (self.frame + 1) % self.data.frames.len().max(1);
                    self.start_timer();
                    self.invalidate(stage_rect(self.data.most()));
                    Some((0, Action::None))
                }
                WM_CLOSE => Some((0, Action::Close)),
                _ => None,
            }
        }
    }
}

fn track_leave(h: HWND) -> bool {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: h,
        dwHoverTime: 0,
    };
    unsafe { TrackMouseEvent(&mut tme).is_ok() }
}

/// What a click did, in the line at the bottom.
fn say(text: Option<String>) {
    with_win(|w| {
        if text.is_some() {
            w.message = text;
        }
        w.invalidate_status();
    });
}

/// WM_DRAWITEM: one tile or button.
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
                    Some(i) => {
                        if let Some(tile) = w.data.tile(w.tab, i) {
                            let hover = w.hover == Some(i);
                            draw_tile(&rt, g, &b, t, r, tile, hover, focused, pressed);
                        }
                    }
                    None if w.tabs.contains(&di.hwndItem) => {
                        let i = w.tabs.iter().position(|h| *h == di.hwndItem);
                        let i = i.unwrap_or(0);
                        let worn = w.data.tab(i).any(|t| t.worn);
                        let slot = Slot::ALL[i];
                        draw_tab(&rt, g, &b, t, r, slot, i == w.tab, worn, focused);
                    }
                    None => {
                        let (label, style) = if di.hwndItem == w.done {
                            (DONE, ButtonStyle::Primary)
                        } else if di.hwndItem == w.surprise {
                            (SURPRISE, ButtonStyle::Secondary)
                        } else {
                            (CLEAR, ButtonStyle::Secondary)
                        };
                        let on = !has(ODS_DISABLED.0);
                        draw_button(&rt, g, &b, t, r, label, style, on, focused, pressed);
                    }
                }
                if rt.EndDraw(None, None).is_err() {
                    *slot = None; // recreated on the next button paint
                }
            }
            Some(())
        })
    });
    if drawn.is_none() && hwnd().is_some() {
        // Asked for while the state was in use: again in a moment.
        unsafe {
            let _ = InvalidateRect(Some(di.hwndItem), None, false);
        }
    }
}

/// An item's button: tells the window when the pointer is on it, and moves
/// around the grid with the arrow keys.
unsafe extern "system" fn tile_proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    index: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                let entered = with_win(|w| {
                    let entered = w.hover != Some(index);
                    w.set_hover(Some(index));
                    entered
                });
                if entered == Some(true) {
                    track_leave(h);
                }
            }
            WM_MOUSELEAVE => {
                with_win(|w| {
                    if w.hover == Some(index) {
                        w.set_hover(None);
                    }
                });
            }
            WM_GETDLGCODE => {
                let code = DefSubclassProc(h, msg, wp, lp).0;
                return LRESULT(code | DLGC_WANTARROWS as isize);
            }
            WM_KEYDOWN => {
                let to = with_win(|w| {
                    let n = w.data.tab(w.tab).count();
                    neighbour(index, n, VIRTUAL_KEY(wp.0 as u16))
                        .and_then(|i| w.tiles.get(i).copied())
                });
                if let Some(Some(to)) = to {
                    let _ = SetFocus(Some(to));
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        DefSubclassProc(h, msg, wp, lp)
    }
}

/// A tab's button: the left and right arrows open the one beside it.
unsafe extern "system" fn tab_proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    index: usize,
) -> LRESULT {
    unsafe {
        match msg {
            WM_GETDLGCODE => {
                let code = DefSubclassProc(h, msg, wp, lp).0;
                return LRESULT(code | DLGC_WANTARROWS as isize);
            }
            WM_KEYDOWN => {
                let to = match VIRTUAL_KEY(wp.0 as u16) {
                    VK_LEFT => index.checked_sub(1),
                    VK_RIGHT => Some(index + 1),
                    _ => None,
                };
                let to = to.and_then(|i| {
                    let h = with_win(|w| w.tabs.get(i).copied()).flatten();
                    h.map(|h| (i, h))
                });
                if let Some((i, to)) = to {
                    open_tab(i);
                    let _ = SetFocus(Some(to));
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        DefSubclassProc(h, msg, wp, lp)
    }
}

/// The tile an arrow key goes to from tile `i` of `n`.
fn neighbour(i: usize, n: usize, key: VIRTUAL_KEY) -> Option<usize> {
    let to = match key {
        VK_LEFT => i.checked_sub(1)?,
        VK_RIGHT => i + 1,
        VK_UP => i.checked_sub(COLS)?,
        VK_DOWN => i + COLS,
        VK_HOME => 0,
        VK_END => n.checked_sub(1)?,
        _ => return None,
    };
    (to < n).then_some(to)
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Stateless messages first: these can arrive while the state is
        // borrowed, or before there is any.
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
                // What a button's corners show before it is drawn.
                let panel = Theme::system().panel;
                SetDCBrushColor(HDC(wp.0 as *mut _), colorref(panel));
                return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
            }
            WM_DRAWITEM => {
                draw_item(&*(lp.0 as *const DRAWITEMSTRUCT));
                return LRESULT(1);
            }
            WM_PAINT if WIN.with(|w| w.try_borrow_mut().is_err()) => return LRESULT(0),
            WM_APP_MOVE => {
                let r = Box::from_raw(lp.0 as *mut RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return LRESULT(0);
            }
            _ => {}
        }
        match with_win(|w| w.handle(msg, wp, lp)).flatten() {
            Some((v, action)) => {
                match action {
                    Action::None => {}
                    Action::Close => close(),
                    Action::Pick(id) => say(crate::app::wardrobe_pick(id)),
                    Action::Surprise => say(crate::app::wardrobe_surprise()),
                    Action::Clear => say(crate::app::wardrobe_clear()),
                    Action::Tab(i) => open_tab(i),
                }
                LRESULT(v)
            }
            None => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// Made-up contents, for snapshots and tests: some items owned, some in
/// season, some locked.
pub fn sample(packs: &std::path::Path, pack: &str, worn: &[&str]) -> Option<Data> {
    let pack = littleguy_character::discover(packs)
        .into_iter()
        .filter_map(|(_, p)| p.ok())
        .find(|p| p.id() == pack)?;
    let items: Vec<Item> = littleguy_character::load_items(&packs.join("items"))
        .into_iter()
        .filter_map(|(_, i)| i.ok())
        .collect();
    let inventory: Vec<WardrobeItem> = littleguy_rewards::CATALOG
        .iter()
        .map(|def| WardrobeItem {
            def,
            state: match def.id {
                "beanie" | "coffee_mug" | "flower_crown" => ItemState::Locked,
                "witch_hat" => ItemState::OutOfSeason,
                _ if def.season().is_some() => ItemState::InSeason,
                _ => ItemState::Owned,
            },
        })
        .collect();
    Some(Data::new(&pack, &items, &inventory, worn, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packs() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs")
    }

    #[test]
    fn arrows_move_around_the_grid() {
        assert_eq!(neighbour(0, 12, VK_RIGHT), Some(1));
        assert_eq!(neighbour(0, 12, VK_LEFT), None);
        assert_eq!(neighbour(1, 12, VK_UP), None);
        assert_eq!(neighbour(1, 12, VK_DOWN), Some(1 + COLS));
        assert_eq!(neighbour(11, 12, VK_DOWN), None);
        assert_eq!(neighbour(11, 12, VK_RIGHT), None);
        assert_eq!(neighbour(7, 12, VK_HOME), Some(0));
        assert_eq!(neighbour(7, 12, VK_END), Some(11));
        assert_eq!(neighbour(7, 12, VK_SPACE), None);
    }

    #[test]
    fn everything_fits_the_window_without_overlapping() {
        let n = sample(&packs(), "walrus", &[]).unwrap().most();
        assert!(height(n) <= 690.0, "taller than a small laptop's screen");
        let overlap = |a: &D2D_RECT_F, b: &D2D_RECT_F| {
            a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
        };
        let mut all: Vec<D2D_RECT_F> = (0..n).map(tile_rect).collect();
        all.push(stage_rect(n));
        all.extend((0..Slot::ALL.len()).map(tab_rect));
        all.extend(buttons(n));
        for (i, r) in all.iter().enumerate() {
            assert!(r.left >= 0.0 && r.right <= W && r.bottom <= height(n));
            assert!(all[..i].iter().all(|q| !overlap(r, q)));
        }
    }

    #[test]
    fn every_item_has_a_tile_that_says_where_it_stands() {
        let data = sample(&packs(), "walrus", &["party_hat", "cozy_scarf"]).unwrap();
        assert_eq!(data.tiles.len(), littleguy_rewards::CATALOG.len());
        assert!(data.tiles.iter().all(|t| t.art.is_some()));
        // Every item is on one tab, and every tab has some.
        let tabs = || (0..Slot::ALL.len()).map(|t| data.tab(t).count());
        assert_eq!(tabs().sum::<usize>(), data.tiles.len());
        assert!(tabs().all(|n| n > 0));
        let tile = |id: &str| data.tiles.iter().find(|t| t.id == id).unwrap();
        assert_eq!(tile("party_hat").caption(), "Wearing");
        assert!(tile("party_hat").tip().contains("take it off"));
        assert_eq!(tile("bow_tie").caption(), "Neck");
        assert_eq!(tile("beanie").caption(), "Locked");
        assert!(tile("beanie").tip().contains("reach level 3"));
        assert!(tile("beanie").spoken().contains("reach level 3"));
        assert!(tile("witch_hat").tip().contains("in season October"));
        assert!(tile("santa_hat").tip().contains("you keep it"));
        assert_eq!(data.wearing(), "Party hat, Cozy scarf");
        assert!(data.any_worn());
        // The pictures have room for a hat that reaches above the frame.
        let whole = |f: &Pixels| f.px.len() == (f.w * f.h) as usize;
        assert!(data.frames.iter().all(whole));
        assert!(data.frames[0].h >= data.body.1 + data.body.3);
    }

    #[test]
    fn a_rim_goes_around_the_art_only() {
        let dot = Pixels {
            w: 1,
            h: 1,
            px: vec![0xff11_2233],
        };
        let r = dot.rimmed(0xabcdef);
        assert_eq!((r.w, r.h), (3, 3));
        let rim = 0xffab_cdef;
        assert_eq!(r.px, [0, rim, 0, rim, 0xff11_2233, rim, 0, rim, 0]);
    }

    /// The real window, shown without taking the focus: what is on the
    /// screen after the pointer, the keyboard and a new outfit matches a
    /// clean repaint.
    /// `cargo test -p little-guy wardrobe_window -- --ignored --nocapture`
    #[test]
    #[ignore = "opens a real window"]
    fn wardrobe_window_stays_clean() {
        use crate::ui::settings::paint_test::{alone, diff, grab, pump, repaint, save_shot};
        let _turn = alone();
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() };
        let still = |worn: &[&str]| {
            let mut d = sample(&packs(), "walrus", worn).unwrap();
            d.frames.truncate(1);
            d
        };
        let at = Place {
            work: Rect::new(0, 0, 1600, 1000),
            dpi,
            topmost: false,
        };
        // Opened without the secret items; they come when it's first refreshed.
        let mut without = still(&[]);
        without.tiles.retain(|t| !t.id.starts_with("pixel_"));
        let h = create(without, at).unwrap();
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        pump();
        repaint(h);
        let check = |what: &str| {
            pump();
            let now = grab(h);
            repaint(h);
            let clean = grab(h);
            save_shot(&format!("wardrobe-{what}.png"), &now);
            assert_eq!(diff(&now, &clean), 0, "wrong after {what}");
        };
        check("opening");
        let tiles = with_win(|w| w.tiles.clone()).unwrap();
        unsafe {
            let press = |msg: u32, i: usize, key: usize| {
                SendMessageW(tiles[i], msg, Some(WPARAM(key)), Some(LPARAM(0)))
            };
            let third = with_win(|w| w.data.tile(0, 2).unwrap().name).unwrap();
            assert_eq!(third, "Winter hat");
            press(WM_MOUSEMOVE, 2, 0);
            assert!(with_win(|w| w.status()).unwrap().starts_with("Winter hat"));
            check("hover");
            press(WM_MOUSELEAVE, 2, 0);
            check("leave");
            let _ = SetFocus(Some(tiles[0]));
            press(WM_KEYDOWN, 0, VK_DOWN.0 as usize);
            check("arrow");
            assert_eq!(with_win(|w| w.focus).unwrap(), Some(COLS));
        }
        refresh(still(&["santa_hat", "ugly_sweater", "round_glasses"]));
        check("dressing");
        let shown = tiles
            .iter()
            .filter(|h| unsafe { IsWindowVisible(**h) }.as_bool());
        assert_eq!(shown.count(), with_win(|w| w.data.tab(0).count()).unwrap());
        let label = super::super::window_text(tiles[2]);
        assert_eq!(label, "Winter hat, Wearing");
        let (clear, done) = with_win(|w| (w.clear, w.done)).unwrap();
        let tabs = with_win(|w| w.tabs.clone()).unwrap();
        unsafe {
            // The other tabs.
            let shown = || {
                tiles
                    .iter()
                    .filter(|h| IsWindowVisible(**h).as_bool())
                    .count()
            };
            let all = shown();
            SendMessageW(
                tabs[0],
                WM_KEYDOWN,
                Some(WPARAM(VK_RIGHT.0 as usize)),
                Some(LPARAM(0)),
            );
            check("tab");
            assert_eq!(with_win(|w| w.tab).unwrap(), 1);
            assert!(shown() < all && shown() > 0);
            SendMessageW(tabs[0], BM_CLICK, None, None);
            check("tab-back");
            assert_eq!(shown(), all);
            let _ = SetFocus(Some(tiles[0]));
            assert!(IsWindowEnabled(clear).as_bool());
            // Enter with the pointer's tile focused picks it; Done closes.
            let act = |from: HWND| with_win(|w| w.command(BN_CLICKED, 0, from)).unwrap();
            assert!(matches!(act(done), Action::Pick(_)));
            assert!(matches!(act(clear), Action::Clear));
            assert!(matches!(act(tiles[0]), Action::Pick("party_hat")));
            SendMessageW(
                h,
                WM_COMMAND,
                Some(WPARAM(IDCANCEL.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        assert!(hwnd().is_none(), "Esc closes it");
    }

    #[test]
    fn nothing_on_and_every_pack() {
        for (_, p) in littleguy_character::discover(&packs()) {
            let Ok(p) = p else { continue };
            let data = sample(&packs(), p.id(), &[]).unwrap();
            assert_eq!(data.wearing(), "Nothing on yet");
            assert!(!data.any_worn() && !data.frames.is_empty());
        }
    }
}
