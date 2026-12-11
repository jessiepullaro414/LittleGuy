//! The chat bubble's contents: per-message text layouts, stacking, the one
//! paint function used by both the real window and `--snapshot`, and
//! hit-testing. Ported from `prototypes/chat-win32` (ADR 0003).
//!
//! Everything here is in DIPs. Direct2D scales DIPs to pixels with the render
//! target's DPI, so a DPI change needs no new text formats or layouts.

use super::gfx::{
    col, contains, draw_icon, metrics, range, rect, rrect, Gfx, Theme, ICON_CHECK, ICON_CLOSE,
    ICON_COPY, ICON_GEAR, ICON_UP,
};
use super::md::{self, Gap, Kind, Style};
use std::cell::Cell;
use windows::core::{Interface, Result, BOOL};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_RECT_F, D2D_SIZE_F,
};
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
const BTN_H: f32 = 30.0;
const BTN_PAD_X: f32 = 14.0;
const BTN_GAP: f32 = 8.0;
const BTN_TOP: f32 = 10.0;
pub const LINE_STEP: f32 = 20.0;

/// Fixed text the chat draws: the title, the input hint (snapshot only) and "Copied".
pub struct ChatLabels {
    pub title: IDWriteTextLayout,
    pub hint: IDWriteTextLayout,
    pub copied: IDWriteTextLayout,
}

impl ChatLabels {
    pub fn new(g: &Gfx) -> Result<Self> {
        Ok(ChatLabels {
            title: g.layout("Little Guy", &g.title_fmt, 300.0)?,
            hint: g.layout(HINT, &g.body, 300.0)?,
            copied: g.layout("Copied", &g.small, 100.0)?,
        })
    }
}

/// The input's hint text.
pub const HINT: &str = "Message Little Guy\u{2026}";

impl Gfx {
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
    /// For a panel `panel_w` wide; after a change of that, clear `m.blocks`.
    pub fn build(&self, m: &mut Msg, panel_w: f32) -> Result<Option<usize>> {
        let inner = (panel_w - 2.0 * LIST_PAD_X) * MAX_FRAC - 2.0 * BUBBLE_PAD_X;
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
        if !m.buttons.is_empty() {
            // A row of buttons under the text, wrapping when they don't fit.
            let (mut x, mut row_y) = (
                0.0f32,
                if m.blocks.is_empty() {
                    0.0
                } else {
                    y + BTN_TOP
                },
            );
            for b in &mut m.buttons {
                let l = self.layout(&b.label, &self.button, inner)?;
                let tw = metrics(&l)?.widthIncludingTrailingWhitespace;
                b.w = (tw + 2.0 * BTN_PAD_X).ceil().min(inner);
                if x > 0.0 && x + b.w > inner {
                    x = 0.0;
                    row_y += BTN_H + BTN_GAP;
                }
                b.x = x;
                b.y = row_y;
                b.layout = Some(l);
                x += b.w + BTN_GAP;
                w = w.max(b.x + b.w);
            }
            y = row_y + BTN_H;
        }
        if m.blocks.is_empty() && m.buttons.is_empty() {
            m.w = 56.0;
            m.h = 34.0;
        } else {
            m.w = w.min(inner).ceil() + 2.0 * BUBBLE_PAD_X;
            m.h = y.ceil() + 2.0 * BUBBLE_PAD_Y;
        }
        Ok(first_new)
    }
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

/// A button under an app message (an approval card, a saved script). Only the
/// app's own code adds these, never Markdown: clicking one sends `command`
/// as if the user had typed it.
pub struct MsgButton {
    pub label: String,
    pub command: String,
    pub layout: Option<IDWriteTextLayout>,
    /// Box relative to the bubble's content origin.
    pub x: f32,
    pub y: f32,
    pub w: f32,
}

impl MsgButton {
    pub fn new(label: &str, command: &str) -> Self {
        MsgButton {
            label: label.to_string(),
            command: command.to_string(),
            layout: None,
            x: 0.0,
            y: 0.0,
            w: 0.0,
        }
    }
}

pub struct Msg {
    pub user: bool,
    pub source: String,
    pub blocks: Vec<LBlock>,
    /// Buttons under the text (the first is the main one).
    pub buttons: Vec<MsgButton>,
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
            buttons: Vec::new(),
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

pub fn button_rect(ox: f32, oy: f32, b: &MsgButton) -> D2D_RECT_F {
    rect(ox + b.x, oy + b.y, ox + b.x + b.w, oy + b.y + BTN_H)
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
    /// The header's circles.
    Level,
    Context,
    Send,
    /// A command offered above the input.
    Suggest(usize),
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
    /// A button under a message.
    Button {
        msg: usize,
        idx: usize,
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
    pub labels: &'a ChatLabels,
    /// Only this part changed (DIP); everything outside is left as it was.
    pub clip: Option<D2D_RECT_F>,
    pub sel: Option<Sel>,
    /// The commands offered above the input, and the one picked out.
    pub suggest: &'a [super::suggest::Command],
    pub suggest_sel: Option<usize>,
    pub level: Option<Level>,
    pub context: Option<Context>,
    /// The corner to drag for another size, as (left, top).
    pub grip: Option<(bool, bool)>,
}

/// The user's level: the first circle after the title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub level: u32,
    /// XP since this level began, and what it takes to the next (0 at the
    /// last one).
    pub have: u64,
    pub span: u64,
    /// XP earned a moment ago, said in words when the "+1"s can't float.
    pub gained: u64,
}

impl Level {
    /// How far to the next level, 0 to 1.
    pub fn part(&self) -> f32 {
        match self.span {
            0 => 1.0,
            s => (self.have as f32 / s as f32).clamp(0.0, 1.0),
        }
    }

    fn words(&self) -> String {
        match self.span {
            0 => format!("Level {}", self.level),
            s => format!("Level {}: {} of {s} XP", self.level, self.have),
        }
    }
}

/// How much of the model's context window the chat uses: the second circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub used: u32,
    pub limit: u32,
}

impl Context {
    pub fn part(&self) -> f32 {
        (self.used as f32 / self.limit.max(1) as f32).clamp(0.0, 1.0)
    }

    /// In whole percent; something is never 0.
    pub fn percent(&self) -> u32 {
        ((self.part() * 100.0).round() as u32).max(u32::from(self.used > 0))
    }

    fn words(&self) -> String {
        let k = |n: u32| match n {
            0..=999 => n.to_string(),
            1000..=9_949 => format!("{:.1}k", n as f32 / 1000.0),
            _ => format!("{:.0}k", n as f32 / 1000.0),
        };
        format!("Context: {} of {}", k(self.used), k(self.limit))
    }
}

/// A circle's diameter, and the width of its line.
const RING: f32 = 28.0;
const RING_LINE: f32 = 3.0;

/// Where the circles go: XP, then context.
pub fn rings(v: &View) -> [D2D_RECT_F; 2] {
    let mut m = DWRITE_TEXT_METRICS::default();
    let _ = unsafe { v.labels.title.GetMetrics(&mut m) };
    let x = 18.0 + m.width + 14.0;
    let y = (HEADER_H - RING) / 2.0;
    let at = |x: f32| rect(x, y, x + RING, y + RING);
    match v.level {
        Some(_) => [at(x), at(x + RING + 9.0)],
        None => [rect(x, y, x, y), at(x)],
    }
}

/// An arc from the top, clockwise; `part` of the way round.
fn arc(g: &Gfx, c: Vector2, r: f32, part: f32) -> Result<ID2D1PathGeometry> {
    let a = part * std::f32::consts::TAU;
    unsafe {
        let geo: ID2D1PathGeometry = g.d2d.CreatePathGeometry()?.cast()?;
        let sink = geo.Open()?;
        sink.BeginFigure(Vector2 { x: c.x, y: c.y - r }, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: Vector2 {
                x: c.x + r * a.sin(),
                y: c.y - r * a.cos(),
            },
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if part > 0.5 {
                D2D1_ARC_SIZE_LARGE
            } else {
                D2D1_ARC_SIZE_SMALL
            },
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        Ok(geo)
    }
}

/// A circle that fills up, with `label` in it.
#[allow(clippy::too_many_arguments)]
fn draw_ring(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    t: &Theme,
    rc: &D2D_RECT_F,
    part: f32,
    color: u32,
    label: &str,
    hot: bool,
) {
    let set = |c: u32| unsafe { b.SetColor(&col(c, 1.0)) };
    let c = Vector2 {
        x: (rc.left + rc.right) / 2.0,
        y: (rc.top + rc.bottom) / 2.0,
    };
    let r = (RING - RING_LINE) / 2.0;
    let whole = D2D1_ELLIPSE {
        point: c,
        radiusX: r,
        radiusY: r,
    };
    unsafe {
        if hot {
            set(t.hover);
            rt.FillEllipse(&whole, b);
        }
        set(t.border);
        rt.DrawEllipse(&whole, b, RING_LINE, None);
        set(color);
        if part > 0.995 {
            rt.DrawEllipse(&whole, b, RING_LINE, None);
        } else if part > 0.0 {
            let round = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                ..Default::default()
            };
            // At least a dot, so a little doesn't look like nothing.
            if let Ok(path) = arc(g, c, r, part.max(0.01)) {
                let style = g.d2d.CreateStrokeStyle(&round, None).ok();
                rt.DrawGeometry(&path, b, RING_LINE, style.as_ref());
            }
        }
        if let Ok(lay) = g.layout(label, &g.small, RING * 2.0) {
            let size = if label.len() > 3 { 8.0 } else { 10.0 };
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: label.len() as u32,
            };
            let _ = lay.SetFontSize(size, all);
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = lay.GetMetrics(&mut m);
            set(t.text);
            let at = Vector2 {
                x: c.x - m.width / 2.0,
                y: c.y - m.height / 2.0,
            };
            rt.DrawTextLayout(at, &lay, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }
}

/// The circles, and what the one under the pointer stands for.
fn draw_rings(rt: &ID2D1RenderTarget, g: &Gfx, b: &ID2D1SolidColorBrush, v: &View) {
    let t = v.theme;
    let [xp, ctx] = rings(v);
    let mut words = None;
    if let Some(l) = &v.level {
        let hot = v.hover == Hit::Level;
        let label = l.level.to_string();
        draw_ring(rt, g, b, t, &xp, l.part(), 0xE0A21B, &label, hot);
        if hot {
            words = Some(l.words());
        } else if l.gained > 0 && v.hover != Hit::Context {
            words = Some(format!("+{} XP", l.gained));
        }
    }
    if let Some(c) = &v.context {
        let hot = v.hover == Hit::Context;
        // Getting full, then nearly.
        let color = match c.percent() {
            90.. => t.danger,
            75.. => 0xD9822B,
            _ => t.link,
        };
        let label = format!("{}%", c.percent());
        draw_ring(rt, g, b, t, &ctx, c.part(), color, &label, hot);
        if hot {
            words = Some(c.words());
        }
    }
    let Some(words) = words else { return };
    if let Ok(lay) = g.layout(&words, &g.small, 200.0) {
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = lay.GetMetrics(&mut m);
            b.SetColor(&col(t.text2, 1.0));
            let left = if v.context.is_some() { ctx } else { xp };
            let at = Vector2 {
                x: left.right + 10.0,
                y: (HEADER_H - m.height) / 2.0,
            };
            // Not over the gear, in a narrow panel.
            let end = geo(v.w, v.h, v.pill_h).gear.left - 4.0;
            let clip = rect(at.x, 0.0, end.max(at.x), HEADER_H);
            rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            rt.DrawTextLayout(at, &lay, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
            rt.PopAxisAlignedClip();
        }
    }
}

/// Two short lines across the corner that can be dragged.
fn draw_grip(rt: &ID2D1RenderTarget, b: &ID2D1SolidColorBrush, v: &View) {
    let Some((left, top)) = v.grip else { return };
    let x = |d: f32| if left { d } else { v.w - d };
    let y = |d: f32| if top { d } else { v.h - d };
    unsafe {
        b.SetColor(&col(v.theme.text2, 0.7));
        for d in [9.0, 13.0] {
            let (p, q) = (
                Vector2 { x: x(4.0), y: y(d) },
                Vector2 { x: x(d), y: y(4.0) },
            );
            rt.DrawLine(p, q, b, 1.3, None);
        }
    }
}

/// The box of offered commands, and each one's row in it.
pub fn suggest_rects(g: &Geo, n: usize) -> (D2D_RECT_F, impl Fn(usize) -> D2D_RECT_F) {
    let (row, pad) = (30.0, 5.0);
    let bottom = g.pill.top - 6.0;
    let top = bottom - n as f32 * row - 2.0 * pad;
    let (l, r) = (g.pill.left, g.pill.right);
    (rect(l, top, r, bottom), move |i| {
        let y = top + pad + i as f32 * row;
        rect(l + pad, y, r - pad, y + row)
    })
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
            let _ = v.labels.title.GetMetrics(&mut tm);
            rt.DrawTextLayout(
                Vector2 {
                    x: 18.0,
                    y: (HEADER_H - tm.height) / 2.0,
                },
                &v.labels.title,
                b,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            draw_rings(rt, g, b, v);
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
                            let _ = v.labels.copied.GetMetrics(&mut cm);
                            rt.DrawTextLayout(
                                Vector2 {
                                    x: cr.left - cm.width - 2.0,
                                    y: (cr.top + cr.bottom - cm.height) / 2.0,
                                },
                                &v.labels.copied,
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
            for (i, btn) in m.buttons.iter().enumerate() {
                let Some(l) = &btn.layout else { continue };
                let rc = button_rect(ox, oy, btn);
                if !vis(&rc) {
                    continue;
                }
                let hot = v.hover == (Hit::Button { msg: mi, idx: i });
                let rr = rrect(rc, BTN_H / 2.0);
                if i == 0 {
                    set(t.accent);
                    rt.FillRoundedRectangle(&rr, b);
                    if hot {
                        b.SetColor(&col(0xFFFFFF, 0.16));
                        rt.FillRoundedRectangle(&rr, b);
                    }
                    set(t.accent_text);
                } else {
                    set(if hot { t.hover } else { t.panel });
                    rt.FillRoundedRectangle(&rr, b);
                    set(t.border);
                    let inset = rect(rc.left + 0.5, rc.top + 0.5, rc.right - 0.5, rc.bottom - 0.5);
                    rt.DrawRoundedRectangle(&rrect(inset, BTN_H / 2.0 - 0.5), b, 1.0, None);
                    set(t.text);
                }
                let _ = l.SetMaxWidth(rc.right - rc.left);
                let _ = l.SetMaxHeight(BTN_H);
                rt.DrawTextLayout(
                    Vector2 {
                        x: rc.left,
                        y: rc.top,
                    },
                    l,
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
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
                let _ = v.labels.hint.GetMetrics(&mut hm);
                rt.DrawTextLayout(
                    Vector2 {
                        x: geo.edit.left,
                        y: geo.edit.top + 1.0,
                    },
                    &v.labels.hint,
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
        // The commands on offer, over the messages.
        if !v.suggest.is_empty() {
            let (bx, row) = suggest_rects(&geo, v.suggest.len());
            set(t.panel);
            rt.FillRoundedRectangle(&rrect(bx, 10.0), b);
            set(t.pill_border);
            rt.DrawRoundedRectangle(&rrect(bx, 10.0), b, 1.0, None);
            for (i, (name, what)) in v.suggest.iter().enumerate() {
                let r = row(i);
                if v.suggest_sel == Some(i) || v.hover == Hit::Suggest(i) {
                    set(t.hover);
                    rt.FillRoundedRectangle(&rrect(r, 6.0), b);
                }
                let mut x = r.left + 10.0;
                for (text, c, size) in [(name, t.text, 14.0), (what, t.text2, 12.5)] {
                    let Ok(l) = g.layout(text, &g.small, (r.right - x).max(1.0)) else {
                        continue;
                    };
                    let all = super::gfx::range(0, text.encode_utf16().count() as u32);
                    let _ = l.SetFontSize(size, all);
                    let mut m = DWRITE_TEXT_METRICS::default();
                    let _ = l.GetMetrics(&mut m);
                    set(c);
                    let y = (r.top + r.bottom - m.height) / 2.0;
                    rt.DrawTextLayout(Vector2 { x, y }, &l, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                    x = (x + m.width + 12.0).max(r.left + 118.0);
                }
            }
        }
        draw_grip(rt, b, v);
        if v.clip.is_some() {
            rt.PopAxisAlignedClip();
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
    let [xp, ctx] = rings(v);
    if v.level.is_some() && contains(&xp, x, y) {
        return Hit::Level;
    }
    if v.context.is_some() && contains(&ctx, x, y) {
        return Hit::Context;
    }
    if contains(&geo.send, x, y) {
        return Hit::Send;
    }
    if !v.suggest.is_empty() {
        let (bx, row) = suggest_rects(&geo, v.suggest.len());
        if contains(&bx, x, y) {
            let at = (0..v.suggest.len()).find(|i| contains(&row(*i), x, y));
            return at.map_or(Hit::None, Hit::Suggest);
        }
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
        for (i, btn) in m.buttons.iter().enumerate() {
            if contains(&button_rect(ox, oy, btn), x, y) {
                return Hit::Button { msg: mi, idx: i };
            }
        }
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
