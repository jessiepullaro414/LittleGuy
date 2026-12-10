//! Direct2D + DirectWrite: theme, per-message text layouts and the one paint
//! function used by both the real window and the `--snapshot` PNGs.
//!
//! Everything here is in DIPs. Direct2D scales DIPs to pixels with the render
//! target's DPI, so a DPI change needs no new text formats or layouts.

use crate::md::{self, Gap, Kind, Style};
use std::cell::Cell;
use std::cell::RefCell;
use windows::core::{Interface, Result, BOOL, HSTRING};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows_numerics::Vector2;

// ---- metrics (DIP) ----------------------------------------------------------
pub const PANEL_W: f32 = 420.0;
pub const PANEL_H: f32 = 548.0; // + the 12 DIP tail = 560
pub const DWM_RADIUS: f32 = 8.0; // what DWMWCP_ROUND gives on Windows 11
pub const HEADER_H: f32 = 48.0;
const LIST_PAD_X: f32 = 12.0;
const LIST_PAD_TOP: f32 = 2.0;
const LIST_PAD_BOTTOM: f32 = 10.0;
const BUBBLE_PAD_X: f32 = 13.0;
const BUBBLE_PAD_Y: f32 = 9.0;
const BUBBLE_R: f32 = 12.0;
const BUBBLE_GAP: f32 = 8.0;
const ROLE_GAP: f32 = 12.0;
const MAX_FRAC: f32 = 0.82;
const BODY: f32 = 14.0;
const MONO: f32 = 12.5;
const QUOTE_INDENT: f32 = 14.0;
const LIST_INDENT: f32 = 20.0;
const CODE_PAD_X: f32 = 11.0;
const CODE_HEAD: f32 = 28.0;
const CODE_PAD_BOTTOM: f32 = 10.0;
pub const PILL_MARGIN: f32 = 12.0;
pub const PILL_PAD_Y: f32 = 11.0;
pub const PILL_MIN_H: f32 = 44.0;
const SEND_D: f32 = 32.0;
const ICON_BTN: f32 = 32.0;
pub const LINE_STEP: f32 = 20.0;

// ---- theme --------------------------------------------------------------------
#[derive(Clone, Copy)]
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
    pub desk: u32,
    pub tail_shadow: f32,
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
        }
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

fn rrect(r: D2D_RECT_F, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: r,
        radiusX: rad,
        radiusY: rad,
    }
}

pub fn contains(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn range(start: u32, len: u32) -> DWRITE_TEXT_RANGE {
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

// ---- device-independent resources ---------------------------------------------
/// (glyph, box width bits, box height bits, size bits)
type IconKey = (u16, u32, u32, u32);

pub struct Gfx {
    pub d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    body: IDWriteTextFormat,
    mono: IDWriteTextFormat,
    mono_name: HSTRING,
    /// Advance width of one monospace character (DIP).
    mono_adv: f32,
    title: IDWriteTextLayout,
    hint: IDWriteTextLayout,
    small: IDWriteTextFormat,
    icon: Option<IDWriteTextFormat>,
    /// Icon layouts by (glyph, box width, box height, size), built on first use.
    icons: RefCell<Vec<(IconKey, IDWriteTextLayout)>>,
    copied: IDWriteTextLayout,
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
            let body = fmt(ui, BODY, DWRITE_FONT_WEIGHT_NORMAL)?;
            body.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let mono = fmt(mono_name, MONO, DWRITE_FONT_WEIGHT_NORMAL)?;
            mono.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            let small = fmt(ui, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?;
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
            let title_fmt = fmt(ui, 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let title = dw.CreateTextLayout(&wide("Little Guy"), &title_fmt, 300.0, 40.0)?;
            let hint =
                dw.CreateTextLayout(&wide("Message Little Guy\u{2026}"), &body, 300.0, 40.0)?;
            let copied = dw.CreateTextLayout(&wide("Copied"), &small, 100.0, 30.0)?;
            Ok(Gfx {
                d2d,
                dw,
                body,
                mono,
                mono_name: HSTRING::from(mono_name),
                mono_adv,
                title,
                hint,
                small,
                icon,
                icons: RefCell::new(Vec::new()),
                copied,
            })
        }
    }

    fn layout(&self, text: &str, fmt: &IDWriteTextFormat, width: f32) -> Result<IDWriteTextLayout> {
        unsafe {
            self.dw
                .CreateTextLayout(&wide(text), fmt, width.max(1.0), 100_000.0)
        }
    }

    /// Lay out one block at the given available content width.
    fn layout_block(&self, spec: md::Block, inner: f32) -> Result<LBlock> {
        unsafe {
            let x = spec.quote as f32 * QUOTE_INDENT + spec.list_depth as f32 * LIST_INDENT;
            let avail = (inner - x).max(40.0);
            let mut b = LBlock {
                pieces: Vec::new(),
                marker: None,
                label: None,
                x,
                y: 0.0,
                w: 0.0,
                h: 0.0,
                text_dx: 0.0,
                text_dy: 0.0,
                code_bg: Vec::new(),
                fx_gen: Cell::new(0),
                spec,
            };
            match &b.spec.kind {
                Kind::Rule => {
                    b.w = avail;
                    b.h = 9.0;
                }
                Kind::Code { lang } => {
                    if !lang.is_empty() {
                        b.label = Some(self.layout(lang, &self.small, 200.0)?);
                    }
                    // One layout per source line, so a wrapped line continues
                    // under its own indentation instead of at the left edge.
                    let wmax = avail - 2.0 * CODE_PAD_X;
                    let (mut y, mut pos) = (0.0f32, 0u32);
                    let mut lines: Vec<&str> = b.spec.text.split('\n').collect();
                    if lines.len() > 1 && lines.last().is_some_and(|l| l.trim().is_empty()) {
                        lines.pop(); // mid-stream: an indented line still on its way
                    }
                    for line in lines {
                        let rest = line.trim_start_matches([' ', '\t']);
                        let lead = &line[..line.len() - rest.len()];
                        let cols = lead
                            .chars()
                            .map(|c| if c == '\t' { 4 } else { 1 })
                            .sum::<usize>();
                        let dx = (cols as f32 * self.mono_adv).min(wmax * 0.5);
                        let l = self.layout(rest, &self.mono, wmax - dx)?;
                        let h = metrics(&l)?.height;
                        let start = pos + lead.encode_utf16().count() as u32;
                        b.pieces.push(Piece {
                            dx,
                            dy: y,
                            start,
                            len: rest.encode_utf16().count() as u32,
                            h,
                            layout: l,
                        });
                        y += h;
                        pos += line.encode_utf16().count() as u32 + 1;
                    }
                    b.w = avail;
                    b.h = CODE_HEAD + y + CODE_PAD_BOTTOM;
                    b.text_dx = CODE_PAD_X;
                    b.text_dy = CODE_HEAD;
                }
                Kind::Table { header_len } => {
                    let l = self.layout(&b.spec.text, &self.mono, avail)?;
                    if *header_len > 0 {
                        l.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range(0, *header_len))?;
                    }
                    let m = metrics(&l)?;
                    b.w = m.width;
                    b.h = m.height;
                    b.pieces.push(Piece {
                        dx: 0.0,
                        dy: 0.0,
                        start: 0,
                        len: u32::MAX,
                        h: m.height,
                        layout: l,
                    });
                }
                Kind::Text { heading } => {
                    let l = self.layout(&b.spec.text, &self.body, avail)?;
                    let all = range(0, u32::MAX);
                    if *heading > 0 {
                        let size = match heading {
                            1 => 19.0,
                            2 => 16.5,
                            3 => 15.0,
                            _ => BODY,
                        };
                        l.SetFontSize(size, all)?;
                        l.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, all)?;
                    }
                    let l1: IDWriteTextLayout1 = l.cast()?;
                    for s in &b.spec.spans {
                        let r = range(s.start, s.end - s.start);
                        match s.style {
                            Style::Bold => l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, r)?,
                            Style::Italic => l.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, r)?,
                            Style::Strike => l.SetStrikethrough(true, r)?,
                            Style::Code => {
                                l.SetFontFamilyName(&self.mono_name, r)?;
                                l.SetFontSize(MONO, r)?;
                                // Room for the drawn background on both ends.
                                if s.end - s.start == 1 {
                                    l1.SetCharacterSpacing(3.0, 3.0, 0.0, range(s.start, 1))?;
                                } else {
                                    l1.SetCharacterSpacing(3.0, 0.0, 0.0, range(s.start, 1))?;
                                    l1.SetCharacterSpacing(0.0, 3.0, 0.0, range(s.end - 1, 1))?;
                                }
                            }
                            Style::Link(_) => l.SetUnderline(true, r)?,
                        }
                    }
                    let m = metrics(&l)?;
                    b.w = m.width;
                    b.h = m.height;
                    for s in b.spec.spans.iter().filter(|s| s.style == Style::Code) {
                        let mut n = 0u32;
                        let _ =
                            l.HitTestTextRange(s.start, s.end - s.start, 0.0, 0.0, None, &mut n);
                        let mut hm = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
                        if n > 0
                            && l.HitTestTextRange(
                                s.start,
                                s.end - s.start,
                                0.0,
                                0.0,
                                Some(&mut hm),
                                &mut n,
                            )
                            .is_ok()
                        {
                            for h in &hm[..n as usize] {
                                b.code_bg.push(rect(
                                    h.left,
                                    h.top + 1.0,
                                    h.left + h.width,
                                    h.top + h.height - 1.0,
                                ));
                            }
                        }
                    }
                    b.pieces.push(Piece {
                        dx: 0.0,
                        dy: 0.0,
                        start: 0,
                        len: u32::MAX,
                        h: b.h,
                        layout: l,
                    });
                }
            }
            if let Some(m) = &b.spec.marker {
                b.marker = Some(self.layout(m, &self.body, LIST_INDENT + 10.0)?);
            }
            Ok(b)
        }
    }

    /// (Re)build a message's blocks. Blocks whose Markdown is unchanged keep their
    /// layouts, so a streaming message only re-lays its last block or two.
    /// Returns the index of the first block that was laid out anew, if any.
    pub fn build(&self, m: &mut Msg) -> Result<Option<usize>> {
        let inner = (PANEL_W - 2.0 * LIST_PAD_X) * MAX_FRAC - 2.0 * BUBBLE_PAD_X;
        let specs = if m.user {
            vec![md::Block {
                kind: Kind::Text { heading: 0 },
                text: m.source.clone(),
                spans: Vec::new(),
                links: Vec::new(),
                list_depth: 0,
                marker: None,
                quote: 0,
                gap: Gap::None,
            }]
        } else {
            md::parse(&m.source)
        };
        let mut old: Vec<Option<LBlock>> = std::mem::take(&mut m.blocks)
            .into_iter()
            .map(Some)
            .collect();
        let mut y = 0.0f32;
        let mut w = 0.0f32;
        let mut first_new = (specs.len() < old.len()).then_some(specs.len());
        for (i, spec) in specs.into_iter().enumerate() {
            let mut b = match old.get_mut(i).and_then(|o| o.take_if(|o| o.spec == spec)) {
                Some(b) => b,
                None => {
                    first_new = Some(first_new.map_or(i, |f| f.min(i)));
                    self.layout_block(spec, inner)?
                }
            };
            y += match b.spec.gap {
                _ if i == 0 => 0.0,
                Gap::None => 0.0,
                Gap::Small => 4.0,
                Gap::Normal => 9.0,
                Gap::Large => 13.0,
            };
            b.y = y;
            y += b.h;
            w = w.max(b.x + b.w);
            m.blocks.push(b);
        }
        if m.blocks.is_empty() {
            m.w = 56.0;
            m.h = 34.0;
        } else {
            m.w = w.min(inner).ceil() + 2.0 * BUBBLE_PAD_X;
            m.h = y.ceil() + 2.0 * BUBBLE_PAD_Y;
        }
        Ok(first_new)
    }
}

fn metrics(l: &IDWriteTextLayout) -> Result<DWRITE_TEXT_METRICS> {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe { l.GetMetrics(&mut m)? };
    Ok(m)
}

// ---- messages -----------------------------------------------------------------
pub struct LBlock {
    pub spec: md::Block,
    /// Text layouts: one for prose and tables, one per source line for code.
    pub pieces: Vec<Piece>,
    pub marker: Option<IDWriteTextLayout>,
    /// Code block language label.
    pub label: Option<IDWriteTextLayout>,
    /// Box relative to the bubble's content origin.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Text origin inside the box (code blocks).
    pub text_dx: f32,
    pub text_dy: f32,
    /// Inline code backgrounds, relative to the text origin.
    pub code_bg: Vec<D2D_RECT_F>,
    /// Which `Res` generation the link drawing effects belong to.
    fx_gen: Cell<u32>,
}

pub struct Piece {
    /// Offset from the block's text origin.
    pub dx: f32,
    pub dy: f32,
    /// UTF-16 offset of this piece in the block's text.
    pub start: u32,
    pub len: u32,
    pub h: f32,
    pub layout: IDWriteTextLayout,
}

impl LBlock {
    /// The piece under a y offset from the text origin (clamped to the first/last).
    fn piece_at(&self, ly: f32) -> Option<&Piece> {
        self.pieces
            .iter()
            .find(|p| ly < p.dy + p.h)
            .or(self.pieces.last())
    }
}

pub struct Msg {
    pub user: bool,
    pub source: String,
    pub blocks: Vec<LBlock>,
    /// Bubble size and its top within the scrolled content.
    pub w: f32,
    pub h: f32,
    pub y: f32,
}

impl Msg {
    pub fn new(user: bool, source: String) -> Self {
        Msg {
            user,
            source,
            blocks: Vec::new(),
            w: 0.0,
            h: 0.0,
            y: 0.0,
        }
    }
}

/// Stack the bubbles; returns the content height.
pub fn stack(msgs: &mut [Msg]) -> f32 {
    let mut y = LIST_PAD_TOP;
    let mut prev: Option<bool> = None;
    for m in msgs.iter_mut() {
        if let Some(p) = prev {
            y += if p == m.user { BUBBLE_GAP } else { ROLE_GAP };
        }
        m.y = y;
        y += m.h;
        prev = Some(m.user);
    }
    y + LIST_PAD_BOTTOM
}

// ---- geometry -----------------------------------------------------------------
pub struct Geo {
    pub gear: D2D_RECT_F,
    pub close: D2D_RECT_F,
    pub list: D2D_RECT_F,
    pub pill: D2D_RECT_F,
    pub send: D2D_RECT_F,
    /// Where the EDIT child goes (its height is set by the caller from line count).
    pub edit: D2D_RECT_F,
}

pub fn geo(w: f32, h: f32, pill_h: f32) -> Geo {
    let cy = HEADER_H / 2.0;
    let close = rect(
        w - 10.0 - ICON_BTN,
        cy - ICON_BTN / 2.0,
        w - 10.0,
        cy + ICON_BTN / 2.0,
    );
    let gear = rect(
        close.left - 2.0 - ICON_BTN,
        close.top,
        close.left - 2.0,
        close.bottom,
    );
    let pill = rect(
        PILL_MARGIN,
        h - PILL_MARGIN - pill_h,
        w - PILL_MARGIN,
        h - PILL_MARGIN,
    );
    let sb = pill.bottom - (PILL_MIN_H - SEND_D) / 2.0;
    let send = rect(pill.right - 6.0 - SEND_D, sb - SEND_D, pill.right - 6.0, sb);
    let edit = rect(
        pill.left + 16.0,
        pill.top + PILL_PAD_Y,
        send.left - 8.0,
        pill.bottom - PILL_PAD_Y,
    );
    let list = rect(0.0, HEADER_H, w, pill.top - 6.0);
    Geo {
        gear,
        close,
        list,
        pill,
        send,
        edit,
    }
}

/// Bubble rectangle in panel coordinates.
pub fn bubble_rect(g: &Geo, m: &Msg, scroll: f32) -> D2D_RECT_F {
    let top = g.list.top + m.y - scroll;
    let left = if m.user {
        g.list.right - LIST_PAD_X - m.w
    } else {
        g.list.left + LIST_PAD_X
    };
    rect(left, top, left + m.w, top + m.h)
}

pub fn content_origin(b: &D2D_RECT_F) -> (f32, f32) {
    (b.left + BUBBLE_PAD_X, b.top + BUBBLE_PAD_Y)
}

pub fn code_copy_rect(ox: f32, oy: f32, b: &LBlock) -> D2D_RECT_F {
    let x = ox + b.x + b.w;
    let y = oy + b.y;
    rect(x - 30.0, y + 3.0, x - 4.0, y + CODE_HEAD - 3.0)
}

pub fn thumb_rect(g: &Geo, content_h: f32, scroll: f32, wide: bool) -> Option<D2D_RECT_F> {
    let view = g.list.bottom - g.list.top;
    if content_h <= view + 0.5 {
        return None;
    }
    let th = (view * view / content_h).max(28.0);
    let max = content_h - view;
    let t = g.list.top + 3.0 + (view - 6.0 - th) * (scroll / max).clamp(0.0, 1.0);
    let ww = if wide { 6.0 } else { 4.0 };
    Some(rect(g.list.right - 4.0 - ww, t, g.list.right - 4.0, t + th))
}

// ---- interaction targets ------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hit {
    #[default]
    None,
    Gear,
    Close,
    Send,
    Thumb,
    Link {
        msg: usize,
        block: usize,
        link: usize,
    },
    CodeCopy {
        msg: usize,
        block: usize,
    },
    Bubble {
        msg: usize,
        block: Option<usize>,
    },
}

// ---- render-target resources --------------------------------------------------
pub struct Res {
    pub brush: ID2D1SolidColorBrush,
    pub link: ID2D1SolidColorBrush,
    pub user_link: ID2D1SolidColorBrush,
    pub gen: u32,
}

impl Res {
    pub fn new(rt: &ID2D1RenderTarget, t: &Theme, gen: u32) -> Result<Self> {
        unsafe {
            Ok(Res {
                brush: rt.CreateSolidColorBrush(&col(t.text, 1.0), None)?,
                link: rt.CreateSolidColorBrush(&col(t.link, 1.0), None)?,
                user_link: rt.CreateSolidColorBrush(&col(t.user_link, 1.0), None)?,
                gen,
            })
        }
    }
}

/// Everything `paint` needs to know.
pub struct View<'a> {
    pub w: f32,
    pub h: f32,
    pub pill_h: f32,
    pub msgs: &'a [Msg],
    pub content_h: f32,
    pub scroll: f32,
    pub hover: Hit,
    pub streaming: bool,
    pub input_empty: bool,
    pub input_focus: bool,
    pub copied: Option<(usize, usize)>,
    pub thumb_drag: bool,
    /// Only the snapshot draws the hint; the real EDIT draws its own.
    pub draw_hint: bool,
    pub theme: &'a Theme,
    /// Only this part changed (DIP); everything outside is left as it was.
    pub clip: Option<D2D_RECT_F>,
    pub sel: Option<Sel>,
}

// ---- text selection (within one message) --------------------------------------
/// A selection inside one message: (block, UTF-16 position) anchor and focus.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sel {
    pub msg: usize,
    pub a: (usize, u32),
    pub b: (usize, u32),
}

impl Sel {
    pub fn ordered(&self) -> ((usize, u32), (usize, u32)) {
        if self.a <= self.b {
            (self.a, self.b)
        } else {
            (self.b, self.a)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.a == self.b
    }

    /// The selected range inside block `bi`, clamped to its text.
    fn range_in(&self, bi: usize, blk: &LBlock) -> Option<(u32, u32)> {
        let ((b0, p0), (b1, p1)) = self.ordered();
        if bi < b0 || bi > b1 {
            return None;
        }
        let len = blk.spec.text.encode_utf16().count() as u32;
        let s = if bi == b0 { p0.min(len) } else { 0 };
        let e = if bi == b1 { p1.min(len) } else { len };
        (e > s).then_some((s, e))
    }
}

/// The text position nearest to a point (panel DIP) inside message `mi`.
pub fn text_pos(v: &View, mi: usize, x: f32, y: f32) -> Option<(usize, u32)> {
    let geo = geo(v.w, v.h, v.pill_h);
    let m = v.msgs.get(mi)?;
    let br = bubble_rect(&geo, m, v.scroll);
    let (ox, oy) = content_origin(&br);
    let last = m.blocks.len().checked_sub(1)?;
    let bi = m
        .blocks
        .iter()
        .position(|b| y < oy + b.y + b.h)
        .unwrap_or(last);
    let blk = &m.blocks[bi];
    let by = oy + blk.y;
    if y < by - 6.0 && bi > 0 {
        // In the gap below the previous block: end of that block.
        let p = &m.blocks[bi - 1];
        return Some((bi - 1, p.spec.text.encode_utf16().count() as u32));
    }
    let (lx, ly) = (x - ox - blk.x - blk.text_dx, y - by - blk.text_dy);
    let Some(p) = blk.piece_at(ly) else {
        return Some((bi, 0));
    };
    let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
    let mut hm = DWRITE_HIT_TEST_METRICS::default();
    unsafe {
        p.layout
            .HitTestPoint(lx - p.dx, ly - p.dy, &mut trailing, &mut inside, &mut hm)
            .ok()?
    };
    let pos = hm.textPosition + if trailing.as_bool() { hm.length } else { 0 };
    Some((bi, p.start + pos))
}

/// The selected text; blocks are joined with newlines.
pub fn sel_text(msgs: &[Msg], sel: &Sel) -> String {
    let Some(m) = msgs.get(sel.msg) else {
        return String::new();
    };
    let mut out: Vec<String> = Vec::new();
    for (bi, blk) in m.blocks.iter().enumerate() {
        if let Some((s, e)) = sel.range_in(bi, blk) {
            let u: Vec<u16> = blk.spec.text.encode_utf16().collect();
            out.push(String::from_utf16_lossy(&u[s as usize..e as usize]).replace('\u{a0}', " "));
        }
    }
    out.join("\n")
}

pub fn paint(rt: &ID2D1RenderTarget, g: &Gfx, r: &Res, v: &View) {
    unsafe {
        let t = v.theme;
        let geo = geo(v.w, v.h, v.pill_h);
        let b = &r.brush;
        let set = |c: u32| b.SetColor(&col(c, 1.0));
        let clip = v.clip.unwrap_or(rect(0.0, 0.0, v.w, v.h));
        let vis = |r: &D2D_RECT_F| {
            r.right > clip.left && r.left < clip.right && r.bottom > clip.top && r.top < clip.bottom
        };
        if v.clip.is_some() {
            rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
        }
        // Fill (not Clear) so the snapshot's rounded-corner layer applies.
        set(t.panel);
        rt.FillRectangle(&clip, b);

        // Header.
        if vis(&rect(0.0, 0.0, v.w, HEADER_H)) {
            set(t.text);
            let mut tm = DWRITE_TEXT_METRICS::default();
            let _ = g.title.GetMetrics(&mut tm);
            rt.DrawTextLayout(
                Vector2 {
                    x: 18.0,
                    y: (HEADER_H - tm.height) / 2.0,
                },
                &g.title,
                b,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            for (hit, rc, glyph) in [
                (Hit::Gear, geo.gear, ICON_GEAR),
                (Hit::Close, geo.close, ICON_CLOSE),
            ] {
                if v.hover == hit {
                    set(t.hover);
                    rt.FillRoundedRectangle(&rrect(rc, 6.0), b);
                }
                set(if v.hover == hit { t.text } else { t.text2 });
                draw_icon(rt, g, b, glyph, rc, 14.0);
            }
            if v.scroll > 0.5 {
                set(t.border);
                rt.FillRectangle(&rect(0.0, HEADER_H - 1.0, v.w, HEADER_H), b);
            }
        }

        // Messages.
        rt.PushAxisAlignedClip(&geo.list, D2D1_ANTIALIAS_MODE_ALIASED);
        for (mi, m) in v.msgs.iter().enumerate() {
            let br = bubble_rect(&geo, m, v.scroll);
            if br.bottom < geo.list.top || br.top > geo.list.bottom || !vis(&br) {
                continue;
            }
            set(if m.user { t.user_bg } else { t.asst_bg });
            rt.FillRoundedRectangle(&rrect(br, BUBBLE_R), b);
            let (ox, oy) = content_origin(&br);
            if m.blocks.is_empty() {
                // Waiting for the first chunk: three calm dots.
                set(t.text2);
                for i in 0..3 {
                    let e = D2D1_ELLIPSE {
                        point: Vector2 {
                            x: br.left + 18.0 + i as f32 * 10.0,
                            y: (br.top + br.bottom) / 2.0,
                        },
                        radiusX: 2.5,
                        radiusY: 2.5,
                    };
                    rt.FillEllipse(&e, b);
                }
                continue;
            }
            let fg = if m.user { t.user_text } else { t.text };
            let mut prev_quote = 0u8;
            let mut prev_bottom = 0.0f32;
            for (bi, blk) in m.blocks.iter().enumerate() {
                let (bx, by) = (ox + blk.x, oy + blk.y);
                if !vis(&rect(ox - 2.0, by - 14.0, br.right, by + blk.h + 1.0)) {
                    prev_quote = blk.spec.quote;
                    prev_bottom = blk.y + blk.h;
                    continue;
                }
                // Quote bars, joined across the gap to a quoted block above.
                for q in 0..blk.spec.quote {
                    let x = ox + q as f32 * QUOTE_INDENT;
                    let top = if prev_quote > q { oy + prev_bottom } else { by };
                    set(t.quote_bar);
                    rt.FillRoundedRectangle(&rrect(rect(x, top, x + 3.0, by + blk.h), 1.5), b);
                }
                prev_quote = blk.spec.quote;
                prev_bottom = blk.y + blk.h;
                if let Some(mk) = &blk.marker {
                    set(
                        if blk.spec.marker.as_deref().is_some_and(|s| s.ends_with('.')) {
                            fg
                        } else {
                            t.text2
                        },
                    );
                    rt.DrawTextLayout(
                        Vector2 {
                            x: bx - LIST_INDENT + 2.0,
                            y: by,
                        },
                        mk,
                        b,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
                match &blk.spec.kind {
                    Kind::Rule => {
                        set(t.rule);
                        rt.FillRectangle(&rect(bx, by + 4.0, bx + blk.w, by + 5.0), b);
                    }
                    Kind::Code { .. } => {
                        set(t.code_bg);
                        rt.FillRoundedRectangle(
                            &rrect(rect(bx, by, bx + blk.w, by + blk.h), 8.0),
                            b,
                        );
                        if let Some(l) = &blk.label {
                            set(t.text2);
                            rt.DrawTextLayout(
                                Vector2 {
                                    x: bx + CODE_PAD_X,
                                    y: by + 6.0,
                                },
                                l,
                                b,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        }
                        let cr = code_copy_rect(ox, oy, blk);
                        let hot = v.hover == (Hit::CodeCopy { msg: mi, block: bi });
                        if hot {
                            set(if t.dark { t.asst_bg } else { t.hover });
                            rt.FillRoundedRectangle(&rrect(cr, 5.0), b);
                        }
                        set(if hot { t.text } else { t.text2 });
                        if v.copied == Some((mi, bi)) {
                            draw_icon(rt, g, b, ICON_CHECK, cr, 13.0);
                            let mut cm = DWRITE_TEXT_METRICS::default();
                            let _ = g.copied.GetMetrics(&mut cm);
                            rt.DrawTextLayout(
                                Vector2 {
                                    x: cr.left - cm.width - 2.0,
                                    y: (cr.top + cr.bottom - cm.height) / 2.0,
                                },
                                &g.copied,
                                b,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                            );
                        } else {
                            draw_icon(rt, g, b, ICON_COPY, cr, 13.0);
                        }
                    }
                    _ => {}
                }
                if blk.pieces.is_empty() {
                    continue;
                }
                let (tx, ty) = (bx + blk.text_dx, by + blk.text_dy);
                if let Some((s, e)) = v
                    .sel
                    .filter(|s| s.msg == mi)
                    .and_then(|s| s.range_in(bi, blk))
                {
                    let (c, a) = if m.user { (0xFFFFFF, 0.3) } else { t.sel };
                    b.SetColor(&col(c, a));
                    for p in &blk.pieces {
                        let len = p.len;
                        let (ps, pe) = (s.max(p.start), e.min(p.start.saturating_add(len)));
                        if pe <= ps {
                            continue;
                        }
                        let mut n = 0u32;
                        let _ = p.layout.HitTestTextRange(
                            ps - p.start,
                            pe - ps,
                            0.0,
                            0.0,
                            None,
                            &mut n,
                        );
                        let mut hm = vec![DWRITE_HIT_TEST_METRICS::default(); n as usize];
                        if n > 0
                            && p.layout
                                .HitTestTextRange(
                                    ps - p.start,
                                    pe - ps,
                                    0.0,
                                    0.0,
                                    Some(&mut hm),
                                    &mut n,
                                )
                                .is_ok()
                        {
                            for h in &hm[..n as usize] {
                                let (x0, y0) = (tx + p.dx + h.left, ty + p.dy + h.top);
                                rt.FillRectangle(
                                    &rect(x0, y0, x0 + h.width.max(3.0), y0 + h.height),
                                    b,
                                );
                            }
                        }
                    }
                }
                let l = &blk.pieces[0].layout;
                if !blk.code_bg.is_empty() {
                    set(if m.user { t.user_bg } else { t.inline_code_bg });
                    for c in &blk.code_bg {
                        let rc = rect(tx + c.left, ty + c.top, tx + c.right, ty + c.bottom);
                        rt.FillRoundedRectangle(&rrect(rc, 4.0), b);
                    }
                }
                if !blk.spec.links.is_empty() && blk.fx_gen.get() != r.gen {
                    let lb = if m.user { &r.user_link } else { &r.link };
                    if let Ok(unk) = lb.cast::<windows::core::IUnknown>() {
                        for s in &blk.spec.spans {
                            if let Style::Link(_) = s.style {
                                let _ = l.SetDrawingEffect(&unk, range(s.start, s.end - s.start));
                            }
                        }
                    }
                    blk.fx_gen.set(r.gen);
                }
                set(fg);
                for p in &blk.pieces {
                    if vis(&rect(tx, ty + p.dy, br.right, ty + p.dy + p.h)) {
                        rt.DrawTextLayout(
                            Vector2 {
                                x: tx + p.dx,
                                y: ty + p.dy,
                            },
                            &p.layout,
                            b,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                }
            }
        }
        rt.PopAxisAlignedClip();

        // Scrollbar thumb (only when the content overflows).
        let wide = v.thumb_drag || v.hover == Hit::Thumb;
        if let Some(th) = thumb_rect(&geo, v.content_h, v.scroll, wide) {
            b.SetColor(&col(
                t.thumb.0,
                if wide { t.thumb.1 * 1.6 } else { t.thumb.1 },
            ));
            let rad = (th.right - th.left) / 2.0;
            rt.FillRoundedRectangle(&rrect(th, rad), b);
        }

        // Input pill.
        let pr = geo.pill;
        if vis(&pr) {
            let prad = (PILL_MIN_H / 2.0).min((pr.bottom - pr.top) / 2.0);
            set(t.pill);
            rt.FillRoundedRectangle(&rrect(pr, prad), b);
            set(if v.input_focus {
                t.pill_focus
            } else {
                t.pill_border
            });
            let inset = rect(pr.left + 0.5, pr.top + 0.5, pr.right - 0.5, pr.bottom - 0.5);
            rt.DrawRoundedRectangle(&rrect(inset, prad - 0.5), b, 1.0, None);
            if v.draw_hint && v.input_empty {
                set(t.text2);
                let mut hm = DWRITE_TEXT_METRICS::default();
                let _ = g.hint.GetMetrics(&mut hm);
                rt.DrawTextLayout(
                    Vector2 {
                        x: geo.edit.left,
                        y: geo.edit.top + 1.0,
                    },
                    &g.hint,
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
            let sr = geo.send;
            let enabled = v.streaming || !v.input_empty;
            let hot = v.hover == Hit::Send && enabled;
            set(if enabled { t.accent } else { t.accent_off });
            let c = Vector2 {
                x: (sr.left + sr.right) / 2.0,
                y: (sr.top + sr.bottom) / 2.0,
            };
            let rad = if hot {
                SEND_D / 2.0 + 1.0
            } else {
                SEND_D / 2.0
            };
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: c,
                    radiusX: rad,
                    radiusY: rad,
                },
                b,
            );
            set(if enabled {
                t.accent_text
            } else {
                t.accent_off_text
            });
            if v.streaming {
                rt.FillRoundedRectangle(
                    &rrect(rect(c.x - 5.0, c.y - 5.0, c.x + 5.0, c.y + 5.0), 2.0),
                    b,
                );
            } else {
                draw_icon(rt, g, b, ICON_UP, sr, 15.0);
            }
        }
        if v.clip.is_some() {
            rt.PopAxisAlignedClip();
        }
    }
}

/// Draw an icon glyph centred in `rc`, or a simple vector stand-in if neither
/// icon font is installed.
fn draw_icon(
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

/// Hit-test a point (panel DIP) against everything clickable.
pub fn hit_test(v: &View, x: f32, y: f32) -> Hit {
    let geo = geo(v.w, v.h, v.pill_h);
    if contains(&geo.gear, x, y) {
        return Hit::Gear;
    }
    if contains(&geo.close, x, y) {
        return Hit::Close;
    }
    if contains(&geo.send, x, y) {
        return Hit::Send;
    }
    if let Some(th) = thumb_rect(&geo, v.content_h, v.scroll, true) {
        if x >= th.left - 4.0 && x <= th.right + 2.0 && y >= th.top && y <= th.bottom {
            return Hit::Thumb;
        }
    }
    if !contains(&geo.list, x, y) {
        return Hit::None;
    }
    for (mi, m) in v.msgs.iter().enumerate() {
        let br = bubble_rect(&geo, m, v.scroll);
        if !contains(&br, x, y) {
            continue;
        }
        let (ox, oy) = content_origin(&br);
        for (bi, blk) in m.blocks.iter().enumerate() {
            let bx = ox + blk.x;
            let by = oy + blk.y;
            if matches!(blk.spec.kind, Kind::Code { .. })
                && contains(&code_copy_rect(ox, oy, blk), x, y)
            {
                return Hit::CodeCopy { msg: mi, block: bi };
            }
            if y < by || y >= by + blk.h {
                continue;
            }
            if let (Some(l), false) = (
                blk.pieces.first().map(|p| &p.layout),
                blk.spec.links.is_empty(),
            ) {
                let (lx, ly) = (x - bx - blk.text_dx, y - by - blk.text_dy);
                let (mut trailing, mut inside) = (BOOL(0), BOOL(0));
                let mut hm = DWRITE_HIT_TEST_METRICS::default();
                if unsafe { l.HitTestPoint(lx, ly, &mut trailing, &mut inside, &mut hm) }.is_ok()
                    && inside.as_bool()
                {
                    let pos = hm.textPosition;
                    for s in &blk.spec.spans {
                        if let Style::Link(i) = s.style {
                            if pos >= s.start && pos < s.end {
                                return Hit::Link {
                                    msg: mi,
                                    block: bi,
                                    link: i,
                                };
                            }
                        }
                    }
                }
            }
            return Hit::Bubble {
                msg: mi,
                block: Some(bi),
            };
        }
        return Hit::Bubble {
            msg: mi,
            block: None,
        };
    }
    Hit::None
}
