//! The chat panel: a borderless DWM-rounded popup (the bubble), a layered
//! click-through tail window glued to whichever edge faces the walrus, and a
//! native multi-line EDIT on a drawn pill.
//!
//! The panel's state lives in its own thread-local `RefCell`, separate from the
//! app's, so the app can move the panel while it holds its own borrow. Window
//! procedures borrow with `try_borrow_mut`. Anything that can re-enter
//! (MessageBox, TrackPopupMenu, SetFocus, calls into the app) runs after the
//! borrow is released, and messages that may arrive mid-borrow (WM_NCCALCSIZE,
//! WM_NCHITTEST, WM_CTLCOLOREDIT, tail moves) are handled from small
//! thread-local cells instead.
//!
//! Idle cost is zero: no timers (but a single tick after XP is earned). The window is created on first open, and the
//! render target is released whenever the panel is hidden.

use super::bubble::{self, ChatLabels, Hit, Msg, Res, View};
use super::gfx::{self, Gfx, Theme};
use super::history::History;
use super::{colorref, lparam_pt, set_clipboard, suggest, tail};
use crate::geometry::{BubblePlacement, TailEdge};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{
    EM_GETLINECOUNT, EM_GETRECT, EM_GETSEL, EM_LINEFROMCHAR, EM_SCROLLCARET, EM_SETLIMITTEXT,
    EM_SETMARGINS, EM_SETSEL, WM_MOUSELEAVE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    DefSubclassProc, DragAcceptFiles, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteW, HDROP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const PANEL_CLASS: PCWSTR = w!("LittleGuyChat");
const TAIL_CLASS: PCWSTR = w!("LittleGuyChatTail");
/// The "+5 XP" in the header goes away.
const TIMER_GAINED: usize = 1;
const GAINED_MS: u32 = 4000;
/// Messages kept in the panel (all are saved; `/search` finds older ones),
/// and how many more there can be before the oldest go.
const KEEP_MSGS: usize = 150;
const SPARE_MSGS: usize = 50;
const WM_APP_SEND: u32 = WM_APP + 1;
const WM_APP_PAGE: u32 = WM_APP + 2;
const WM_APP_COPY: u32 = WM_APP + 3;
const WM_APP_ESCAPE: u32 = WM_APP + 4;
/// Up (0) or Down (1) at the edge of the input's text.
const WM_APP_RECALL: u32 = WM_APP + 5;
/// Up (0), Down (1) or Tab (2) while commands are on offer.
const WM_APP_SUGGEST: u32 = WM_APP + 6;
/// Ctrl+Shift+C: copy the last answer.
const WM_APP_COPY_LAST: u32 = WM_APP + 7;
/// Ctrl+N: a new chat.
const WM_APP_NEW: u32 = WM_APP + 8;
/// Ctrl with +, - or 0: bigger (1), smaller (2) or normal (0) text.
const WM_APP_ZOOM: u32 = WM_APP + 9;
const ID_EDIT: i32 = 100;
const MAX_INPUT_LINES: i32 = 6;
const MAX_INPUT_CHARS: usize = 8000;
/// The panel is never shorter than this (DIP), even on a small screen.
pub const MIN_H: f32 = 300.0;
/// Nor made narrower.
const MIN_W: f32 = 340.0;
/// How near an edge the mouse drags it (DIP), and how near a corner both.
const EDGE: f32 = 7.0;
const CORNER: f32 = 18.0;
/// Space between the tail's tip and the sprite (DIP).
pub const GAP: f32 = 2.0;

/// Where the panel goes, in physical pixels, for the walrus's monitor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub bubble: BubblePlacement,
    pub w: i32,
    pub dpi: u32,
    /// A wider panel reaches further left (else right): that side can be
    /// dragged, and the other stays with the walrus.
    pub grow_left: bool,
}

/// Panel size in px for a DPI, as (width, height, minimum height): `size`
/// DIP, or the usual one, but no more than `room`.
pub fn panel_size(dpi: u32, size: Option<(f32, f32)>, room: (i32, i32)) -> (i32, i32, i32) {
    let s = dpi.max(96) as f32 / 96.0;
    let (w, h) = size.unwrap_or((bubble::PANEL_W, bubble::PANEL_H));
    (
        ((w.max(MIN_W) * s).round() as i32).min(room.0),
        ((h.max(MIN_H) * s).round() as i32).min(room.1),
        (MIN_H * s).round() as i32,
    )
}

/// An edge or corner being dragged.
#[derive(Clone, Copy)]
struct Resize {
    /// Which ways.
    x: bool,
    y: bool,
    /// Where the mouse and the window were, and the space there is.
    from: POINT,
    rc: RECT,
    work: RECT,
}

impl Resize {
    /// The window's rectangle with the mouse at `p`: the free edges follow
    /// it, the others stay.
    fn to(&self, p: POINT, left: bool, top: bool, min: (i32, i32)) -> RECT {
        let mut r = self.rc;
        let (dx, dy) = (p.x - self.from.x, p.y - self.from.y);
        if self.x && left {
            r.left = (r.left + dx).max(self.work.left).min(r.right - min.0);
        } else if self.x {
            r.right = (r.right + dx).min(self.work.right).max(r.left + min.0);
        }
        if self.y && top {
            r.top = (r.top + dy).max(self.work.top).min(r.bottom - min.1);
        } else if self.y {
            r.bottom = (r.bottom + dy).min(self.work.bottom).max(r.top + min.1);
        }
        r
    }
}

/// Work that must run with the panel's borrow released.
enum Action {
    None,
    Hide,
    OpenLink(String),
    Menu {
        pt: POINT,
        message: String,
        code: Option<String>,
        link: Option<String>,
        selection: Option<String>,
    },
    Focus(HWND),
    Submit(String),
    /// The same for a click on one of the header's circles: just a look, so
    /// no XP for it.
    Look(String),
    Stop,
    OpenSettings,
    /// Text one size up, one down, or back to normal.
    Zoom(i32),
    /// An edge moves, to here.
    Resize(RECT),
    /// And is let go: the new width and height in DIP.
    Resized(Option<f32>, Option<f32>),
}

/// The tail bitmap's identity: re-rendered only when one of these changes.
#[derive(Clone, Copy, PartialEq)]
struct TailKey {
    dpi: u32,
    edge: TailEdge,
    leans_right: bool,
    theme: (u32, u32, u32),
}

struct Chat {
    hwnd: HWND,
    tail: HWND,
    edit: HWND,
    dpi: u32,
    gfx: Rc<Gfx>,
    labels: ChatLabels,
    theme: Theme,
    /// A DC render target bound to the paint DC for each WM_PAINT. Measured:
    /// a retained HWND target left about 6 MB of private memory behind even
    /// after it was released; this one keeps no window-sized buffer.
    rt: Option<(ID2D1DCRenderTarget, Res)>,
    res_gen: u32,
    msgs: Vec<Msg>,
    content_h: f32,
    scroll: f32,
    stick: bool,
    pill_h: f32,
    input_lines: i32,
    input_empty: bool,
    input_focus: bool,
    /// What was sent, for the Up and Down arrows.
    history: History,
    /// The commands on offer while one is typed, and the one picked out.
    suggest: Vec<suggest::Command>,
    suggest_sel: Option<usize>,
    hover: Hit,
    pressed: Hit,
    tracking: bool,
    copied: Option<(usize, usize)>,
    sel: Option<bubble::Sel>,
    selecting: bool,
    thumb_drag: Option<(f32, f32)>,
    resize: Option<Resize>,
    /// The width the messages are laid out for.
    wrap_w: f32,
    /// How far the wheel has turned with Ctrl held.
    zoom_wheel: f32,
    /// A reply is streaming in (phase 3); the send button shows Stop.
    streaming: Option<usize>,
    wheel_lines: u32,
    edit_font: HFONT,
    edit_line_px: i32,
    placement: Option<Placement>,
    tail_key: Option<TailKey>,
}

#[derive(Clone, Copy)]
struct EditStyle {
    bg: COLORREF,
    text: COLORREF,
    hint: COLORREF,
    brush: HBRUSH,
}

/// Where the tail window goes relative to the panel; readable mid-borrow.
#[derive(Clone, Copy, Default)]
struct TailPos {
    hwnd: isize,
    bottom: bool,
    tip_offset: i32,
    tip_x: i32,
    height: i32,
}

thread_local! {
    static CHAT: RefCell<Option<Chat>> = const { RefCell::new(None) };
    /// The next tab character belongs to a Tab that took a command.
    static EAT_TAB: Cell<bool> = const { Cell::new(false) };
    /// What the header says about XP, kept while the panel is closed.
    static LEVEL: Cell<Option<bubble::Level>> = const { Cell::new(None) };
    static CONTEXT: Cell<Option<bubble::Context>> = const { Cell::new(None) };
    static EDIT_STYLE: Cell<Option<EditStyle>> = const { Cell::new(None) };
    static TAIL: Cell<TailPos> = const { Cell::new(TailPos { hwnd: 0, bottom: true, tip_offset: 0, tip_x: 0, height: 0 }) };
}

fn with_chat<R>(f: impl FnOnce(&mut Chat) -> R) -> Option<R> {
    CHAT.with(|c| match c.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => None,
    })
}

pub fn register(instance: HINSTANCE) -> Result<()> {
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        for (name, proc_) in [
            (
                PANEL_CLASS,
                Some(panel_proc as unsafe extern "system" fn(_, _, _, _) -> _),
            ),
            (
                TAIL_CLASS,
                Some(tail_proc as unsafe extern "system" fn(_, _, _, _) -> _),
            ),
        ] {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: proc_,
                hInstance: instance,
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err(windows::core::Error::from_thread());
            }
        }
    }
    Ok(())
}

/// The panel's window, if it was ever created.
pub fn hwnd() -> Option<HWND> {
    CHAT.with(|c| c.try_borrow().ok().and_then(|c| c.as_ref().map(|c| c.hwnd)))
}

fn hwnd_edit() -> Option<HWND> {
    with_chat(|c| c.edit)
}

/// The level in the header. What was just earned adds up until it goes away.
pub fn set_level(mut l: bubble::Level) {
    if let Some(was) = LEVEL.get() {
        l.gained += was.gained;
    }
    let open = is_open();
    if !open {
        l.gained = 0;
    }
    if LEVEL.replace(Some(l)) == Some(l) {
        return;
    }
    if open {
        with_chat(|c| {
            if l.gained > 0 {
                unsafe { SetTimer(Some(c.hwnd), TIMER_GAINED, GAINED_MS, None) };
            }
            c.invalidate_header();
        });
    }
}

/// How full the model's context is; `None` without a model.
pub fn set_context(c: Option<bubble::Context>) {
    if CONTEXT.replace(c) != c && is_open() {
        with_chat(|c| c.invalidate_header());
    }
}

/// The middle of the XP circle on the screen, and the panel's DPI.
pub fn xp_circle() -> Option<(HWND, POINT, u32)> {
    if !is_open() {
        return None;
    }
    with_chat(|c| {
        let [r, _] = bubble::rings(&c.view());
        let s = c.scale();
        let mut p = POINT {
            x: ((r.left + r.right) / 2.0 * s) as i32,
            y: ((r.top + r.bottom) / 2.0 * s) as i32,
        };
        unsafe {
            let _ = ClientToScreen(c.hwnd, &mut p);
        }
        (c.hwnd, p, c.dpi)
    })
}

pub fn is_open() -> bool {
    hwnd().is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
}

/// Open the panel at `p` (creating it on first use), following the current
/// Windows app theme, and focus the input.
pub fn show(p: &Placement, topmost: bool) {
    if hwnd().is_none() {
        if let Err(e) = create(p.dpi, topmost) {
            tracing::error!(error = %e, "chat panel could not be created");
            return;
        }
    }
    let theme = Theme::system();
    with_chat(|c| {
        if c.theme != theme {
            c.apply_theme(theme);
        }
    });
    place(p);
    let Some((hwnd, edit)) = with_chat(|c| (c.hwnd, c.edit)) else {
        return;
    };
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
    }
}

/// Move the panel and its tail to `p` (no-op if it doesn't exist).
pub fn place(p: &Placement) {
    let mut zoomed = false;
    let Some(hwnd) = with_chat(|c| {
        if c.dpi != p.dpi {
            c.apply_dpi(p.dpi);
            zoomed = true;
        }
        c.resize = None;
        c.placement = Some(*p);
        c.render_tail();
        c.hwnd
    }) else {
        return;
    };
    unsafe {
        // Outside the borrow: WM_SIZE and WM_WINDOWPOSCHANGED are handled normally.
        let _ = SetWindowPos(
            hwnd,
            None,
            p.bubble.x,
            p.bubble.y,
            p.w,
            p.bubble.h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    if zoomed {
        // The same pixels may now be another size.
        with_chat(|c| c.resized());
    }
    move_tail(hwnd, None);
}

/// Hide the panel (Esc, the close button, a click on the walrus).
pub fn hide() {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

pub fn set_topmost(on: bool) {
    let Some(h) = hwnd() else { return };
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    unsafe {
        let _ = SetWindowPos(
            h,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let t = TAIL.get().hwnd;
        if t != 0 {
            let _ = SetWindowPos(
                HWND(t as *mut _),
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

/// Release everything (at exit, while the DLLs are still loaded).
pub fn destroy() {
    if let Some(c) = CHAT.with(|c| c.borrow_mut().take()) {
        super::uia::release(c.hwnd);
        unsafe {
            let _ = DestroyWindow(c.hwnd);
            if !c.edit_font.is_invalid() {
                let _ = DeleteObject(c.edit_font.into());
            }
        }
    }
    if let Some(st) = EDIT_STYLE.take() {
        unsafe {
            let _ = DeleteObject(st.brush.into());
        }
    }
}

fn create(dpi: u32, topmost: bool) -> Result<()> {
    let gfx = gfx::shared()?;
    let labels = ChatLabels::new(&gfx)?;
    let theme = Theme::system();
    unsafe {
        let instance: HINSTANCE =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into();
        let (pw, ph, _) = panel_size(dpi, None, (i32::MAX, i32::MAX));
        let mut ex = WS_EX_TOOLWINDOW;
        if topmost {
            ex |= WS_EX_TOPMOST;
        }
        let hwnd = CreateWindowExW(
            ex,
            PANEL_CLASS,
            w!("Little Guy"),
            // WS_CAPTION keeps DWM's shadow; WM_NCCALCSIZE removes the frame itself.
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
            0,
            0,
            pw,
            ph,
            None,
            None,
            Some(instance),
            None,
        )?;
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32),
            0,
            0,
            10,
            10,
            Some(hwnd),
            Some(HMENU(ID_EDIT as isize as *mut _)),
            Some(instance),
            None,
        )?;
        let _ = SetWindowSubclass(edit, Some(edit_proc), 1, 0);
        // Files dropped on the chat are asked about, as on the pet.
        DragAcceptFiles(hwnd, true);
        SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(MAX_INPUT_CHARS)), None);
        SendMessageW(edit, EM_SETMARGINS, Some(WPARAM(3)), Some(LPARAM(0)));
        let tail_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            TAIL_CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            Some(hwnd), // owned: stays above the panel, hides with it
            None,
            Some(instance),
            None,
        )?;
        TAIL.set(TailPos {
            hwnd: tail_hwnd.0 as isize,
            ..TAIL.get()
        });
        let mut wheel_lines = 3u32;
        let _ = SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some(&mut wheel_lines as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let mut chat = Chat {
            hwnd,
            tail: tail_hwnd,
            edit,
            dpi,
            gfx,
            labels,
            theme,
            rt: None,
            res_gen: 0,
            msgs: Vec::new(),
            content_h: 0.0,
            scroll: 0.0,
            stick: true,
            pill_h: bubble::PILL_MIN_H,
            input_lines: 1,
            input_empty: true,
            input_focus: false,
            history: History::default(),
            suggest: Vec::new(),
            suggest_sel: None,
            hover: Hit::None,
            pressed: Hit::None,
            tracking: false,
            copied: None,
            sel: None,
            selecting: false,
            thumb_drag: None,
            resize: None,
            wrap_w: bubble::PANEL_W,
            zoom_wheel: 0.0,
            streaming: None,
            wheel_lines,
            edit_font: HFONT::default(),
            edit_line_px: 19,
            placement: None,
            tail_key: None,
        };
        chat.apply_theme(theme);
        chat.apply_dpi(dpi);
        chat.relayout();
        CHAT.with(|c| *c.borrow_mut() = Some(chat));
    }
    Ok(())
}

/// Add an assistant message (plain text or Markdown) to the transcript.
pub fn push_reply(text: &str) {
    with_chat(|c| c.push(false, text));
}

/// Replace the whole transcript (a saved conversation, a new chat or another
/// workspace). Each item is (sent by the user, text).
pub fn set_transcript(items: &[(bool, String)]) {
    with_chat(|c| c.set_transcript(items));
}

/// Show a note (a tool's one-line summary) just above the reply being
/// streamed, or at the end when nothing is streaming.
/// `/approve`, `/approve always` or `/deny` (each optionally naming its
/// card): the one input that is sent while a reply streams (the reply is
/// waiting on it).
fn is_approval_answer(text: &str) -> bool {
    crate::app::parse_approval(text).is_some()
}

/// Add an app message with buttons under it. `buttons` are (label, command)
/// pairs written by the app's own code; clicking one sends its command.
pub fn push_note_with(text: &str, buttons: &[(String, String)]) {
    let b = buttons
        .iter()
        .map(|(l, c)| bubble::MsgButton::new(l, c))
        .collect();
    with_chat(|c| c.push_with(false, text, b));
}

/// Remove the buttons whose command `drop` picks (an approval card that was
/// answered or lapsed), so a stale button can't be clicked.
pub fn drop_buttons(drop: impl Fn(&str) -> bool) {
    with_chat(|c| c.drop_buttons(&drop));
}

pub fn push_note(text: &str) {
    with_chat(|c| c.push_note(text));
}

/// Start a streamed reply: an empty assistant bubble (three calm dots) and the
/// send button turns into Stop. Returns false if the panel is busy or closed.
pub fn begin_reply() -> bool {
    with_chat(|c| {
        c.begin_reply();
    })
    .is_some()
}

/// Append streamed text to the reply started by `begin_reply`.
pub fn append_reply(text: &str) -> bool {
    with_chat(|c| c.append_reply(text)).is_some()
}

/// The reply is complete, failed or was stopped. An empty reply bubble is
/// removed so no dots are left behind.
pub fn end_reply() -> bool {
    with_chat(|c| c.end_reply()).is_some()
}

impl Chat {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn size_dip(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let s = self.scale();
        (rc.right as f32 / s, rc.bottom as f32 / s)
    }

    fn view(&self) -> View<'_> {
        let (w, h) = self.size_dip();
        View {
            w,
            h,
            pill_h: self.pill_h,
            msgs: &self.msgs,
            content_h: self.content_h,
            scroll: self.scroll,
            hover: self.hover,
            streaming: self.streaming.is_some(),
            input_empty: self.input_empty,
            input_focus: self.input_focus,
            copied: self.copied,
            thumb_drag: self.thumb_drag.is_some(),
            draw_hint: false,
            theme: &self.theme,
            labels: &self.labels,
            clip: None,
            sel: self.sel,
            suggest: &self.suggest,
            suggest_sel: self.suggest_sel,
            level: LEVEL.get(),
            context: CONTEXT.get(),
            grip: self.placement.map(|_| self.free_corner()),
        }
    }

    /// The corner that isn't the walrus's, as (left, top).
    fn free_corner(&self) -> (bool, bool) {
        self.placement.map_or((true, true), |p| {
            (p.grow_left, p.bubble.tail_edge == TailEdge::Bottom)
        })
    }

    /// Whether the mouse at (`x`, `y`) DIP would drag the width and height.
    fn edge_at(&self, x: f32, y: f32) -> (bool, bool) {
        if self.placement.is_none() || bubble::hit_test(&self.view(), x, y) == Hit::Thumb {
            return (false, false);
        }
        let (w, h) = self.size_dip();
        let (left, top) = self.free_corner();
        let (fx, fy) = (if left { x } else { w - x }, if top { y } else { h - y });
        let (ex, ey) = (fx < EDGE, fy < EDGE);
        (ex || ey && fx < CORNER, ey || ex && fy < CORNER)
    }

    /// The mouse at `lp` takes hold of an edge, if it is on one.
    fn start_resize(&mut self, lp: LPARAM) -> bool {
        let (x, y) = self.dip(lp);
        let (x, y) = self.edge_at(x, y);
        if !x && !y {
            return false;
        }
        let mut rc = RECT::default();
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut rc);
            let m = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(m, &mut mi).as_bool() {
                return false;
            }
            SetCapture(self.hwnd);
        }
        self.resize = Some(Resize {
            x,
            y,
            from: self.on_screen(lp),
            rc,
            work: mi.rcWork,
        });
        true
    }

    fn on_screen(&self, lp: LPARAM) -> POINT {
        let (x, y) = lparam_pt(lp);
        let mut p = POINT { x, y };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
        }
        p
    }

    fn drag_edge(&mut self, r: Resize, lp: LPARAM) -> Action {
        let (left, top) = self.free_corner();
        let s = self.scale();
        let min = ((MIN_W * s).round() as i32, (MIN_H * s).round() as i32);
        let to = r.to(self.on_screen(lp), left, top, min);
        if let Some(p) = &mut self.placement {
            // The tail stays with the walrus.
            let w = to.right - to.left;
            if left {
                p.bubble.tail_offset_from_left += w - p.w;
            }
            p.w = w;
            p.bubble.h = to.bottom - to.top;
            (p.bubble.x, p.bubble.y) = (to.left, to.top);
        }
        self.render_tail();
        Action::Resize(to)
    }

    /// The edge is let go.
    fn end_resize(&mut self) -> Option<Action> {
        let r = self.resize.take()?;
        let (w, h) = self.size_dip();
        let s = self.scale();
        let (w0, h0) = (
            (r.rc.right - r.rc.left) as f32 / s,
            (r.rc.bottom - r.rc.top) as f32 / s,
        );
        if (w, h) == (w0, h0) {
            return Some(Action::None);
        }
        Some(Action::Resized(r.x.then_some(w), r.y.then_some(h)))
    }

    /// Lay the messages out again for a new width.
    fn rewrap(&mut self) {
        let (w, _) = self.size_dip();
        if (w - self.wrap_w).abs() < 0.5 || w < 1.0 {
            return;
        }
        self.wrap_w = w;
        // Reading stays about where it was.
        let part = self.scroll / self.max_scroll().max(1.0);
        for m in &mut self.msgs {
            m.blocks.clear();
            if let Err(e) = self.gfx.build(m, w) {
                tracing::warn!(error = %e, "message layout failed");
            }
        }
        self.content_h = bubble::stack(&mut self.msgs);
        self.scroll = part * self.max_scroll();
    }

    fn invalidate_header(&self) {
        let (w, _) = self.size_dip();
        self.invalidate_dip(&gfx::rect(0.0, 0.0, w, bubble::HEADER_H));
    }

    /// Invalidate a DIP rectangle (rounded outwards to pixels).
    fn invalidate_dip(&self, r: &D2D_RECT_F) {
        let s = self.scale();
        let rc = RECT {
            left: (r.left * s).floor() as i32 - 1,
            top: (r.top * s).floor() as i32 - 1,
            right: (r.right * s).ceil() as i32 + 1,
            bottom: (r.bottom * s).ceil() as i32 + 1,
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&rc), false);
        }
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn view_h(&self) -> f32 {
        let (w, h) = self.size_dip();
        let g = bubble::geo(w, h, self.pill_h);
        g.list.bottom - g.list.top
    }

    fn max_scroll(&self) -> f32 {
        (self.content_h - self.view_h()).max(0.0)
    }

    fn relayout(&mut self) {
        self.restack();
        self.invalidate();
    }

    /// Re-stack the bubbles and fix the scroll position; returns whether the scroll moved.
    fn restack(&mut self) -> bool {
        self.content_h = bubble::stack(&mut self.msgs);
        let max = self.max_scroll();
        let old = self.scroll;
        self.scroll = if self.stick {
            max
        } else {
            self.scroll.clamp(0.0, max)
        };
        self.sync_uia(false);
        self.scroll != old
    }

    /// Give screen readers the messages and where they are (only while one listens).
    fn sync_uia(&self, replaced: bool) {
        let (w, h) = self.size_dip();
        super::uia::sync(self.hwnd, self.scale(), replaced, || self.uia_items(w, h));
    }

    /// For the first request from a client, which may come before it counts as listening.
    fn sync_uia_now(&self) {
        let (w, h) = self.size_dip();
        super::uia::sync_now(self.hwnd, self.scale(), false, || self.uia_items(w, h));
    }

    fn uia_items(&self, w: f32, h: f32) -> Vec<(String, [f32; 4])> {
        let geo = bubble::geo(w, h, self.pill_h);
        self.msgs
            .iter()
            .map(|m| {
                let r = bubble::bubble_rect(&geo, m, self.scroll);
                let who = if m.user { "You" } else { "Little Guy" };
                (
                    format!("{who}: {}", super::uia::plain_text(&m.source)),
                    [r.left, r.top, r.right, r.bottom],
                )
            })
            .collect()
    }

    fn set_scroll(&mut self, v: f32) {
        let max = self.max_scroll();
        let v = v.clamp(0.0, max);
        if v != self.scroll {
            self.scroll = v;
            self.invalidate();
            self.sync_uia(false);
        }
        self.stick = v >= max - 0.5;
    }

    /// Colours: DWM frame, the input's brush, render-target brushes, the tail.
    fn apply_theme(&mut self, theme: Theme) {
        self.theme = theme;
        super::dwm_frame(self.hwnd, theme.dark, theme.border);
        let brush = unsafe { CreateSolidBrush(colorref(theme.pill)) };
        if let Some(old) = EDIT_STYLE.replace(Some(EditStyle {
            bg: colorref(theme.pill),
            text: colorref(theme.text),
            hint: colorref(theme.text2),
            brush,
        })) {
            unsafe {
                let _ = DeleteObject(old.brush.into());
            }
        }
        self.rt = None;
        self.render_tail();
        unsafe {
            let _ = InvalidateRect(Some(self.edit), None, true);
        }
        self.invalidate();
    }

    /// New DPI: edit font, edit placement, render target DPI, tail bitmap.
    fn apply_dpi(&mut self, dpi: u32) {
        self.dpi = dpi;
        let (font, line) = super::control_font(dpi, 14.0, self.edit);
        unsafe {
            SendMessageW(
                self.edit,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            if !self.edit_font.is_invalid() {
                let _ = DeleteObject(self.edit_font.into());
            }
            if let Some((rt, _)) = &self.rt {
                rt.SetDpi(dpi as f32, dpi as f32);
            }
        }
        self.edit_font = font;
        self.edit_line_px = line;
        self.update_pill();
        self.render_tail();
    }

    fn update_pill(&mut self) {
        let s = self.scale();
        let line = self.edit_line_px as f32 / s;
        let lines = self.input_lines.clamp(1, MAX_INPUT_LINES) as f32;
        let pill_h = (lines * line + 2.0 * bubble::PILL_PAD_Y).max(bubble::PILL_MIN_H);
        if pill_h != self.pill_h {
            self.pill_h = pill_h;
            self.relayout();
        }
        let (w, h) = self.size_dip();
        let g = bubble::geo(w, h, self.pill_h);
        let eh = lines * line;
        let top = g.pill.top + (self.pill_h - eh) / 2.0;
        unsafe {
            let _ = MoveWindow(
                self.edit,
                (g.edit.left * s).round() as i32,
                (top * s).round() as i32,
                ((g.edit.right - g.edit.left) * s).round() as i32,
                (eh * s).round() as i32,
                true,
            );
        }
    }

    /// Re-render the tail bitmap if its edge, lean, DPI or colours changed, and
    /// record where it goes so `move_tail` can follow the panel mid-borrow.
    fn render_tail(&mut self) {
        let Some(p) = self.placement else { return };
        let key = TailKey {
            dpi: self.dpi,
            edge: p.bubble.tail_edge,
            leans_right: p.bubble.tail_leans_right,
            theme: (
                self.theme.panel,
                self.theme.border,
                self.theme.tail_shadow.to_bits(),
            ),
        };
        let t = tail::render(
            self.scale(),
            self.theme.panel,
            self.theme.border,
            self.theme.tail_shadow,
            key.edge,
            key.leans_right,
        );
        TAIL.set(TailPos {
            hwnd: self.tail.0 as isize,
            bottom: key.edge == TailEdge::Bottom,
            tip_offset: p.bubble.tail_offset_from_left,
            tip_x: t.tip_x,
            height: t.height,
        });
        if self.tail_key == Some(key) {
            return;
        }
        self.tail_key = Some(key);
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: t.width,
                    biHeight: -t.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            if let Ok(dib) = CreateDIBSection(Some(mem), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
                std::ptr::copy_nonoverlapping(t.pixels.as_ptr(), bits as *mut u32, t.pixels.len());
                let old = SelectObject(mem, dib.into());
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let size = SIZE {
                    cx: t.width,
                    cy: t.height,
                };
                let src = POINT::default();
                let pos = tail_pos(self.hwnd);
                let _ = UpdateLayeredWindow(
                    self.tail,
                    Some(screen),
                    Some(&pos),
                    Some(&size),
                    Some(mem),
                    Some(&src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                SelectObject(mem, old);
                let _ = DeleteObject(dib.into());
            }
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
    }

    fn ensure_rt(&mut self) {
        if self.rt.is_some() {
            return;
        }
        if let Ok(rt) = super::dc_target(&self.gfx.d2d) {
            self.res_gen += 1;
            if let Ok(res) = Res::new(&rt, &self.theme, self.res_gen) {
                self.rt = Some((rt, res));
            }
        }
    }

    fn on_paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(self.hwnd, &mut ps);
            self.ensure_rt();
            if let Some((rt, res)) = &self.rt {
                let mut rc = RECT::default();
                let _ = GetClientRect(self.hwnd, &mut rc);
                let p = ps.rcPaint;
                let s = self.scale();
                // Bound to the update rect only: what is outside it stays on screen.
                if p.right > p.left && p.bottom > p.top && rt.BindDC(ps.hdc, &p).is_ok() {
                    rt.SetDpi(self.dpi as f32, self.dpi as f32);
                    let partial =
                        p.left > 0 || p.top > 0 || p.right < rc.right || p.bottom < rc.bottom;
                    let mut view = self.view();
                    if partial {
                        view.clip = Some(gfx::rect(
                            p.left as f32 / s,
                            p.top as f32 / s,
                            p.right as f32 / s,
                            p.bottom as f32 / s,
                        ));
                    }
                    rt.BeginDraw();
                    rt.SetTransform(&windows_numerics::Matrix3x2::translation(
                        -(p.left as f32) / s,
                        -(p.top as f32) / s,
                    ));
                    bubble::paint(rt, &self.gfx, res, &view);
                    if let Err(e) = rt.EndDraw(None, None) {
                        if e.code() == D2DERR_RECREATE_TARGET {
                            self.rt = None;
                            self.invalidate();
                        }
                    }
                }
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    /// Add a message at the end, or (while a reply streams) just above the
    /// reply, so the reply stays last.
    fn push(&mut self, user: bool, text: &str) {
        self.push_with(user, text, Vec::new());
    }

    fn push_with(&mut self, user: bool, text: &str, buttons: Vec<bubble::MsgButton>) {
        let mut m = Msg::new(user, text.to_string());
        m.buttons = buttons;
        if let Err(e) = self.gfx.build(&mut m, self.wrap_w) {
            tracing::warn!(error = %e, "message layout failed");
        }
        match self.streaming {
            Some(i) => {
                self.msgs.insert(i, m);
                self.streaming = Some(i + 1);
                self.sel = None;
                self.copied = None;
            }
            None => self.msgs.push(m),
        }
        self.drop_oldest();
        self.stick = true;
        self.relayout();
        if !user && !text.is_empty() {
            super::uia::announce(text);
        }
    }

    /// A long day's messages would each be laid out again whenever the panel
    /// is resized.
    fn drop_oldest(&mut self) {
        if self.msgs.len() <= KEEP_MSGS + SPARE_MSGS {
            return;
        }
        let n = self.msgs.len() - KEEP_MSGS;
        self.streaming = match self.streaming {
            Some(i) if i < n => return,
            s => s.map(|i| i - n),
        };
        self.msgs.drain(..n);
        // These say which message they are about.
        self.sel = None;
        self.selecting = false;
        self.copied = None;
        self.hover = Hit::None;
        self.pressed = Hit::None;
    }

    fn set_transcript(&mut self, items: &[(bool, String)]) {
        self.streaming = None;
        self.sel = None;
        self.selecting = false;
        self.copied = None;
        self.hover = Hit::None;
        self.pressed = Hit::None;
        self.msgs.clear();
        for (user, text) in items {
            let mut m = Msg::new(*user, text.clone());
            if let Err(e) = self.gfx.build(&mut m, self.wrap_w) {
                tracing::warn!(error = %e, "message layout failed");
            }
            self.msgs.push(m);
        }
        // What was typed in a conversation opened for the first time.
        if self.history.is_empty() {
            for (_, text) in items.iter().filter(|(user, _)| *user) {
                self.history.push(text);
            }
        }
        self.scroll = 0.0;
        self.stick = true;
        self.relayout();
        self.sync_uia(true);
    }

    fn push_note(&mut self, text: &str) {
        self.push(false, text);
    }

    /// Remove the buttons whose command `drop` picks, from every message.
    fn drop_buttons(&mut self, drop: &dyn Fn(&str) -> bool) {
        let mut changed = false;
        for m in &mut self.msgs {
            let before = m.buttons.len();
            m.buttons.retain(|b| !drop(&b.command));
            if m.buttons.len() != before {
                if let Err(e) = self.gfx.build(m, self.wrap_w) {
                    tracing::warn!(error = %e, "message layout failed");
                }
                changed = true;
            }
        }
        if changed {
            self.hover = Hit::None;
            self.relayout();
        }
    }

    // ---- streaming (phase 3) -------------------------------------------------
    // The model client streams replies into the panel through these (from the
    // app's agent events); `bubble`'s incremental-layout test keeps them honest.

    /// Start an empty assistant bubble (three calm dots) and return its index.
    fn begin_reply(&mut self) -> usize {
        self.push(false, "");
        let i = self.msgs.len() - 1;
        self.streaming = Some(i);
        i
    }

    /// Append streamed text to the reply; only the part of the bubble that
    /// changed is repainted when its box keeps its size.
    fn append_reply(&mut self, text: &str) {
        let Some(idx) = self.streaming else { return };
        let Some(m) = self.msgs.get_mut(idx) else {
            return;
        };
        let (w0, h0) = (m.w, m.h);
        m.source.push_str(text);
        let first = self.gfx.build(m, self.wrap_w).ok().flatten();
        let same_box = m.w == w0 && m.h == h0;
        let moved = self.restack();
        match (first, same_box && !moved) {
            (Some(f), true) => {
                let (w, h) = self.size_dip();
                let geo = bubble::geo(w, h, self.pill_h);
                let m = &self.msgs[idx];
                let br = bubble::bubble_rect(&geo, m, self.scroll);
                let (_, oy) = bubble::content_origin(&br);
                let top = m
                    .blocks
                    .get(f)
                    .map_or(br.top, |b| oy + b.y - 14.0)
                    .max(br.top);
                let (l, r) = (geo.list.top, geo.list.bottom);
                if top.max(l) < br.bottom.min(r) {
                    self.invalidate_dip(&gfx::rect(
                        br.left,
                        top.max(l),
                        br.right,
                        br.bottom.min(r),
                    ));
                }
            }
            (None, true) => {}
            _ => self.invalidate(),
        }
    }

    /// The reply is complete (or the user pressed Stop).
    fn end_reply(&mut self) {
        if let Some(i) = self.streaming.take() {
            if let Some(m) = self.msgs.get(i).filter(|m| !m.source.trim().is_empty()) {
                super::uia::announce(&m.source);
            }
            if self.msgs.get(i).is_some_and(|m| m.source.trim().is_empty()) {
                self.msgs.remove(i);
                self.restack();
            }
            self.invalidate();
        }
    }

    // ---- input ----------------------------------------------------------------

    /// Take the input's text for sending; None if empty, or if a reply is
    /// streaming (then only an answer to an approval card goes through).
    fn take_input(&mut self) -> Option<String> {
        let text = super::window_text(self.edit);
        let text = text.trim().replace("\r\n", "\n");
        if text.is_empty() || (self.streaming.is_some() && !is_approval_answer(&text)) {
            return None;
        }
        unsafe {
            let _ = SetWindowTextW(self.edit, w!(""));
        }
        self.on_edit_change();
        self.history.push(&text);
        Some(text)
    }

    /// Up or Down: put an earlier (or later) message in the input, ready to
    /// edit and send, with the cursor at its end.
    fn recall(&mut self, older: bool) {
        let now = super::window_text(self.edit).replace("\r\n", "\n");
        let text = if older {
            self.history.older(&now)
        } else {
            self.history.newer(&now)
        };
        if let Some(text) = text {
            self.fill_input(&text);
            // Recalled, not typed: Up and Down go on through the history.
            self.offer(Vec::new());
        }
    }

    /// Replace the input's text, with the cursor at its end.
    fn fill_input(&mut self, text: &str) {
        unsafe {
            let t = HSTRING::from(text.replace('\n', "\r\n"));
            let _ = SetWindowTextW(self.edit, &t);
            // The input may grow first, so that the cursor's line shows.
            self.on_edit_change();
            let end = t.len();
            SendMessageW(
                self.edit,
                EM_SETSEL,
                Some(WPARAM(end)),
                Some(LPARAM(end as isize)),
            );
            SendMessageW(self.edit, EM_SCROLLCARET, None, None);
        }
    }

    fn on_edit_change(&mut self) {
        unsafe {
            let empty = GetWindowTextLengthW(self.edit) == 0;
            if empty != self.input_empty {
                self.input_empty = empty;
                let _ = InvalidateRect(Some(self.edit), None, true);
                self.invalidate();
            }
            let lines = (SendMessageW(self.edit, EM_GETLINECOUNT, None, None).0 as i32).max(1);
            if lines.min(MAX_INPUT_LINES) != self.input_lines.min(MAX_INPUT_LINES) {
                self.input_lines = lines;
                self.update_pill();
                self.invalidate();
            }
            self.input_lines = lines;
        }
        // Commands are short; a long message isn't one.
        let long = unsafe { GetWindowTextLengthW(self.edit) } > 32;
        self.offer(match long {
            true => Vec::new(),
            false => suggest::matches(&super::window_text(self.edit)),
        });
    }

    /// Offer these commands (none closes the list).
    fn offer(&mut self, commands: Vec<suggest::Command>) {
        if self.suggest != commands {
            self.suggest = commands;
            self.suggest_sel = None;
            self.hover = Hit::None;
            self.invalidate();
        }
    }

    /// Put the `i`th command on offer in the input.
    fn take_offer(&mut self, i: usize) {
        if let Some((name, _)) = self.suggest.get(i) {
            self.fill_input(&format!("{name} "));
        }
        self.offer(Vec::new());
    }

    /// Up, Down or Tab while commands are on offer.
    fn suggest_key(&mut self, key: usize) {
        let n = self.suggest.len();
        if n == 0 {
            return;
        }
        let sel = match (key, self.suggest_sel) {
            (2, s) => return self.take_offer(s.unwrap_or(0)),
            (0, s) => s.map_or(n - 1, |i| (i + n - 1) % n),
            (_, s) => s.map_or(0, |i| (i + 1) % n),
        };
        self.suggest_sel = Some(sel);
        let (name, what) = self.suggest[sel];
        super::uia::announce(&format!("{name}, {what}"));
        self.invalidate();
    }

    fn update_hover(&mut self, x: f32, y: f32) {
        let hit = bubble::hit_test(&self.view(), x, y);
        if hit != self.hover {
            if let Some((m, b)) = self.copied {
                if hit != (Hit::CodeCopy { msg: m, block: b }) {
                    self.copied = None;
                }
            }
            self.hover = hit;
            self.invalidate();
        }
    }

    fn dip(&self, lp: LPARAM) -> (f32, f32) {
        let (x, y) = lparam_pt(lp);
        let s = self.scale();
        (x as f32 / s, y as f32 / s)
    }

    fn send(&mut self) -> Action {
        match self.take_input() {
            Some(text) => {
                self.push(true, &text);
                Action::Submit(text)
            }
            None => Action::None,
        }
    }

    fn on_click(&mut self, hit: Hit) -> Action {
        match hit {
            Hit::Close => return Action::Hide,
            Hit::Gear => return Action::OpenSettings,
            Hit::Level | Hit::Context => {
                if self.streaming.is_some() {
                    return Action::None;
                }
                let ask = match hit {
                    Hit::Level => "/xp",
                    _ => "/context",
                };
                self.push(true, ask);
                return Action::Look(ask.into());
            }
            Hit::Suggest(i) => {
                self.take_offer(i);
                return Action::Focus(self.edit);
            }
            Hit::Send => {
                if self.streaming.is_some() && !is_approval_answer(&super::window_text(self.edit)) {
                    self.end_reply();
                    return Action::Stop;
                }
                return match self.send() {
                    Action::None => Action::Focus(self.edit),
                    a => a,
                };
            }
            Hit::Link { msg, block, link } => {
                if let Some(url) = self
                    .msgs
                    .get(msg)
                    .and_then(|m| m.blocks.get(block))
                    .and_then(|b| b.spec.links.get(link))
                {
                    if super::is_web(url) {
                        return Action::OpenLink(url.clone());
                    }
                }
            }
            Hit::Button { msg, idx } => {
                // One click: the message's buttons go away, and the command is
                // sent exactly as if it had been typed (and shows as typed).
                let Some(m) = self.msgs.get_mut(msg) else {
                    return Action::None;
                };
                let Some(command) = m.buttons.get(idx).map(|b| b.command.clone()) else {
                    return Action::None;
                };
                if self.streaming.is_some() && !is_approval_answer(&command) {
                    return Action::None;
                }
                m.buttons.clear();
                if let Err(e) = self.gfx.build(m, self.wrap_w) {
                    tracing::warn!(error = %e, "message layout failed");
                }
                self.hover = Hit::None;
                self.relayout();
                self.push(true, &command);
                return Action::Submit(command);
            }
            Hit::CodeCopy { msg, block } => {
                if let Some(b) = self.msgs.get(msg).and_then(|m| m.blocks.get(block)) {
                    set_clipboard(self.hwnd, &b.spec.text);
                    self.copied = Some((msg, block));
                    self.invalidate();
                }
            }
            _ => {}
        }
        Action::None
    }

    fn resized(&mut self) {
        self.rewrap();
        self.update_pill();
        // What is being typed may take more lines now, or fewer.
        let lines = unsafe { SendMessageW(self.edit, EM_GETLINECOUNT, None, None) }.0 as i32;
        if lines.max(1) != self.input_lines {
            self.input_lines = lines.max(1);
            self.update_pill();
        }
        self.relayout();
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<(isize, Action)> {
        let hwnd = self.hwnd;
        unsafe {
            match msg {
                WM_PAINT => {
                    self.on_paint();
                    Some((0, Action::None))
                }
                WM_SIZE => {
                    self.resized();
                    None
                }
                WM_SHOWWINDOW => {
                    if wp.0 == 0 {
                        // Hidden: let go of the render target's pixel buffer.
                        self.rt = None;
                        self.hover = Hit::None;
                    }
                    None
                }
                WM_DPICHANGED => {
                    // The app decides where the bubble goes (anchored to the
                    // walrus), so the suggested rect is not used: adopt the new
                    // DPI and ask the app to re-anchor.
                    self.apply_dpi(super::zoomed(crate::win::LOWORD(wp.0)));
                    self.resized();
                    crate::app::request_chat_placement();
                    Some((0, Action::None))
                }
                WM_APP_SEND => match self.suggest_sel {
                    // Enter on a command picked out of the list takes it.
                    Some(i) => {
                        self.take_offer(i);
                        Some((0, Action::None))
                    }
                    None => Some((0, self.send())),
                },
                WM_APP_SUGGEST => {
                    self.suggest_key(wp.0);
                    Some((0, Action::None))
                }
                WM_APP_NEW => {
                    if self.streaming.is_some() {
                        return Some((0, Action::None));
                    }
                    Some((0, Action::Submit("/new".into())))
                }
                WM_APP_ZOOM => Some((
                    0,
                    Action::Zoom(match wp.0 {
                        1 => 1,
                        2 => -1,
                        _ => 0,
                    }),
                )),
                WM_APP_COPY_LAST => {
                    let last = self.msgs.iter().rfind(|m| !m.user);
                    if let Some(m) = last.filter(|m| !m.source.trim().is_empty()) {
                        set_clipboard(hwnd, &m.source);
                        super::uia::announce("Copied the last answer");
                    }
                    Some((0, Action::None))
                }
                WM_APP_RECALL => {
                    self.recall(wp.0 == 0);
                    Some((0, Action::None))
                }
                WM_APP_PAGE => {
                    let page = self.view_h() * 0.85;
                    let d = if wp.0 == 0 { -page } else { page };
                    self.set_scroll(self.scroll + d);
                    Some((0, Action::None))
                }
                WM_MOUSEMOVE if self.resize.is_some() => {
                    let r = self.resize?;
                    Some((0, self.drag_edge(r, lp)))
                }
                WM_CAPTURECHANGED => Some((0, self.end_resize()?)),
                WM_MOUSEMOVE => {
                    let (x, y) = self.dip(lp);
                    if !self.tracking {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        self.tracking = true;
                    }
                    if let Some((y0, s0)) = self.thumb_drag {
                        let view = self.view_h();
                        let th = (view * view / self.content_h).max(28.0);
                        let ratio = self.max_scroll() / (view - 6.0 - th).max(1.0);
                        self.set_scroll(s0 + (y - y0) * ratio);
                    } else if let (true, Some(sel)) = (self.selecting, self.sel) {
                        // Drag-select; past the list's edge, scroll a little per move.
                        let (w, h) = self.size_dip();
                        let list = bubble::geo(w, h, self.pill_h).list;
                        if y < list.top {
                            self.set_scroll(self.scroll - (list.top - y).min(40.0));
                        } else if y > list.bottom {
                            self.set_scroll(self.scroll + (y - list.bottom).min(40.0));
                        }
                        if let Some(p) = bubble::text_pos(&self.view(), sel.msg, x, y) {
                            if p != sel.b {
                                self.sel = Some(bubble::Sel { b: p, ..sel });
                                self.invalidate();
                            }
                        }
                    } else {
                        self.update_hover(x, y);
                    }
                    Some((0, Action::None))
                }
                WM_TIMER if wp.0 == TIMER_GAINED => {
                    let _ = KillTimer(Some(hwnd), TIMER_GAINED);
                    LEVEL.set(LEVEL.get().map(|l| bubble::Level { gained: 0, ..l }));
                    self.invalidate_header();
                    Some((0, Action::None))
                }
                WM_MOUSELEAVE => {
                    self.tracking = false;
                    if self.thumb_drag.is_none() && self.hover != Hit::None {
                        self.hover = Hit::None;
                        self.copied = None;
                        self.invalidate();
                    }
                    Some((0, Action::None))
                }
                WM_LBUTTONDOWN if self.start_resize(lp) => {
                    self.pressed = Hit::None;
                    Some((0, Action::None))
                }
                WM_LBUTTONDOWN => {
                    let (x, y) = self.dip(lp);
                    let hit = bubble::hit_test(&self.view(), x, y);
                    self.pressed = hit;
                    if hit == Hit::Thumb {
                        self.thumb_drag = Some((y, self.scroll));
                        self.invalidate();
                    }
                    match hit {
                        Hit::Bubble { msg, .. } => {
                            let p = bubble::text_pos(&self.view(), msg, x, y);
                            self.sel = p.map(|p| bubble::Sel { msg, a: p, b: p });
                            self.selecting = self.sel.is_some();
                            self.invalidate();
                        }
                        Hit::Link { .. }
                        | Hit::CodeCopy { .. }
                        | Hit::Button { .. }
                        | Hit::Thumb => {}
                        _ => {
                            if self.sel.take().is_some() {
                                self.invalidate();
                            }
                        }
                    }
                    SetCapture(hwnd);
                    Some((0, Action::None))
                }
                WM_LBUTTONUP => {
                    let _ = ReleaseCapture();
                    if let Some(done) = self.end_resize() {
                        return Some((0, done));
                    }
                    let (x, y) = self.dip(lp);
                    let hit = bubble::hit_test(&self.view(), x, y);
                    let pressed = std::mem::take(&mut self.pressed);
                    if self.thumb_drag.take().is_some() {
                        self.update_hover(x, y);
                        self.invalidate();
                        return Some((0, Action::None));
                    }
                    if std::mem::take(&mut self.selecting) {
                        if self.sel.is_some_and(|s| s.is_empty()) {
                            self.sel = None; // a plain click, not a drag
                        }
                        return Some((0, Action::None));
                    }
                    if hit == pressed {
                        return Some((0, self.on_click(hit)));
                    }
                    Some((0, Action::None))
                }
                WM_MOUSEWHEEL => {
                    let delta = crate::win::HIWORD(wp.0) as u16 as i16 as f32 / 120.0;
                    if wp.0 & 8 != 0 {
                        // With Ctrl (MK_CONTROL). A notch is a size; a touchpad's many steps add up.
                        self.zoom_wheel += delta;
                        let step = self.zoom_wheel.trunc();
                        self.zoom_wheel -= step;
                        return Some((
                            0,
                            match step {
                                0.0 => Action::None,
                                d => Action::Zoom(d.signum() as i32),
                            },
                        ));
                    }
                    let lines = if self.wheel_lines == u32::MAX {
                        10.0
                    } else {
                        self.wheel_lines.max(1) as f32
                    };
                    self.set_scroll(self.scroll - delta * lines * bubble::LINE_STEP);
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = ScreenToClient(hwnd, &mut p);
                    let s = self.scale();
                    self.update_hover(p.x as f32 / s, p.y as f32 / s);
                    Some((0, Action::None))
                }
                WM_CONTEXTMENU => {
                    let (sx, sy) = lparam_pt(lp);
                    let mut p = POINT { x: sx, y: sy };
                    if sx == -1 && sy == -1 {
                        return Some((0, Action::None));
                    }
                    let _ = ScreenToClient(hwnd, &mut p);
                    let s = self.scale();
                    let hit = bubble::hit_test(&self.view(), p.x as f32 / s, p.y as f32 / s);
                    let (mi, bi, link) = match hit {
                        Hit::Bubble { msg, block } => (msg, block, None),
                        Hit::CodeCopy { msg, block } => (msg, Some(block), None),
                        Hit::Link { msg, block, link } => (msg, Some(block), Some(link)),
                        _ => return Some((0, Action::None)),
                    };
                    let Some(m) = self.msgs.get(mi) else {
                        return Some((0, Action::None));
                    };
                    let blk = bi.and_then(|b| m.blocks.get(b));
                    let code = blk
                        .filter(|b| matches!(b.spec.kind, super::md::Kind::Code { .. }))
                        .map(|b| b.spec.text.clone());
                    let link = link
                        .and_then(|l| blk.and_then(|b| b.spec.links.get(l)))
                        .cloned();
                    let selection = self
                        .sel
                        .filter(|s| s.msg == mi && !s.is_empty())
                        .map(|s| bubble::sel_text(&self.msgs, &s));
                    Some((
                        0,
                        Action::Menu {
                            pt: POINT { x: sx, y: sy },
                            message: m.source.clone(),
                            code,
                            link,
                            selection,
                        },
                    ))
                }
                WM_SETCURSOR => {
                    if HWND(wp.0 as *mut _) != hwnd || crate::win::LOWORD(lp.0 as usize) != HTCLIENT
                    {
                        return None;
                    }
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = ScreenToClient(hwnd, &mut p);
                    let s = self.scale();
                    let (x, y) = (p.x as f32 / s, p.y as f32 / s);
                    let hit = bubble::hit_test(&self.view(), x, y);
                    let (left, top) = self.free_corner();
                    let cursor = match self.edge_at(x, y) {
                        (true, true) if left == top => IDC_SIZENWSE,
                        (true, true) => IDC_SIZENESW,
                        (true, false) => IDC_SIZEWE,
                        (false, true) => IDC_SIZENS,
                        (false, false) => cursor_for(hit),
                    };
                    if let Ok(c) = LoadCursorW(None, cursor) {
                        SetCursor(Some(c));
                    }
                    Some((1, Action::None))
                }
                WM_COMMAND if crate::win::LOWORD(wp.0) == ID_EDIT as u32 => {
                    match crate::win::HIWORD(wp.0) {
                        x if x == EN_CHANGE => self.on_edit_change(),
                        x if x == EN_SETFOCUS => {
                            self.input_focus = true;
                            self.invalidate();
                        }
                        x if x == EN_KILLFOCUS => {
                            self.input_focus = false;
                            self.invalidate();
                        }
                        _ => {}
                    }
                    Some((0, Action::None))
                }
                WM_APP_COPY => {
                    if let Some(s) = self.sel.filter(|s| !s.is_empty()) {
                        set_clipboard(hwnd, &bubble::sel_text(&self.msgs, &s));
                    }
                    Some((0, Action::None))
                }
                WM_APP_ESCAPE => {
                    // Esc closes the list of commands or clears a selection
                    // first, then hides the panel.
                    if !self.suggest.is_empty() {
                        self.offer(Vec::new());
                        return Some((0, Action::None));
                    }
                    if self.sel.take().is_some() {
                        self.invalidate();
                        return Some((0, Action::None));
                    }
                    Some((0, Action::Hide))
                }
                WM_CLOSE => Some((0, Action::Hide)),
                _ => None,
            }
        }
    }
}

fn cursor_for(hit: Hit) -> PCWSTR {
    match hit {
        Hit::Link { .. }
        | Hit::CodeCopy { .. }
        | Hit::Button { .. }
        | Hit::Gear
        | Hit::Level
        | Hit::Context
        | Hit::Close
        | Hit::Send => IDC_HAND,
        Hit::Bubble { block: Some(_), .. } => IDC_IBEAM,
        _ => IDC_ARROW,
    }
}

/// Screen position of the tail window for the panel's current rect.
fn tail_pos(panel: HWND) -> POINT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(panel, &mut r);
    }
    let t = TAIL.get();
    let x = r.left + t.tip_offset - t.tip_x;
    let y = if t.bottom {
        r.bottom - 1
    } else {
        r.top - (t.height - 1)
    };
    POINT { x, y }
}

fn move_tail(panel: HWND, show: Option<bool>) {
    let t = TAIL.get();
    if t.hwnd == 0 {
        return;
    }
    let tail = HWND(t.hwnd as *mut _);
    let p = tail_pos(panel);
    let mut flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER;
    match show {
        Some(true) => flags |= SWP_SHOWWINDOW,
        Some(false) => flags |= SWP_HIDEWINDOW,
        None => {}
    }
    unsafe {
        let _ = SetWindowPos(tail, None, p.x, p.y, 0, 0, flags);
    }
}

/// What the app said to something sent.
fn show_answer(answer: crate::app::Submitted) {
    match answer {
        crate::app::Submitted::Reply(reply) => push_reply(&reply),
        crate::app::Submitted::WithButtons(reply, buttons) => push_note_with(&reply, &buttons),
        crate::app::Submitted::Reset {
            transcript,
            reply,
            switched,
        } => {
            if switched {
                // Each workspace keeps to itself.
                with_chat(|c| c.history.clear());
            }
            set_transcript(&transcript);
            push_reply(&reply);
        }
        crate::app::Submitted::Streaming { notes } => {
            for n in notes {
                push_reply(&n);
            }
            begin_reply();
        }
    }
}

fn run_action(hwnd: HWND, a: Action) {
    unsafe {
        match a {
            Action::None => {}
            Action::Hide => {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            Action::Focus(h) => {
                let _ = SetFocus(Some(h));
            }
            Action::Submit(text) => show_answer(crate::app::submit_chat(&text)),
            Action::Look(text) => show_answer(crate::app::look_up(&text)),
            Action::Stop => {
                crate::app::stop_chat();
                if let Some(e) = hwnd_edit() {
                    let _ = SetFocus(Some(e));
                }
            }
            Action::OpenSettings => crate::app::open_settings(),
            Action::Zoom(step) => crate::app::zoom_text(step),
            Action::Resize(r) => {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    // What was on screen is at another place now.
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
                let _ = UpdateWindow(hwnd);
            }
            Action::Resized(w, h) => crate::app::chat_resized(w, h),
            Action::OpenLink(url) => {
                let text = HSTRING::from(format!("Open this link in your browser?\n\n{url}"));
                let r = MessageBoxW(
                    Some(hwnd),
                    &text,
                    w!("Little Guy"),
                    MB_OKCANCEL | MB_ICONQUESTION,
                );
                if r == IDOK && super::is_web(&url) {
                    ShellExecuteW(
                        Some(hwnd),
                        w!("open"),
                        &HSTRING::from(url.as_str()),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    );
                }
            }
            Action::Menu {
                pt,
                message,
                code,
                link,
                selection,
            } => {
                let Ok(menu) = CreatePopupMenu() else { return };
                if selection.is_some() {
                    let _ = AppendMenuW(menu, MF_STRING, 4, w!("Copy selection"));
                }
                let _ = AppendMenuW(menu, MF_STRING, 1, w!("Copy message"));
                if code.is_some() {
                    let _ = AppendMenuW(menu, MF_STRING, 2, w!("Copy code"));
                }
                if link.is_some() {
                    let _ = AppendMenuW(menu, MF_STRING, 3, w!("Copy link address"));
                }
                let cmd = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                    pt.x,
                    pt.y,
                    None,
                    hwnd,
                    None,
                );
                let _ = DestroyMenu(menu);
                let text = match cmd.0 {
                    1 => Some(message),
                    2 => code,
                    3 => link,
                    4 => selection,
                    _ => None,
                };
                if let Some(t) = text {
                    set_clipboard(hwnd, &t);
                }
            }
        }
    }
}

unsafe extern "system" fn tail_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCHITTEST {
            return LRESULT(HTTRANSPARENT as isize);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Stateless messages first: these can arrive while the state is borrowed.
        match msg {
            WM_NCCALCSIZE => return LRESULT(0), // the whole window is client area
            WM_NCACTIVATE => return DefWindowProcW(hwnd, msg, wp, LPARAM(-1)),
            WM_ERASEBKGND => return LRESULT(1),
            WM_GETOBJECT => {
                if let Some(r) = super::uia::on_getobject(hwnd, wp, lp) {
                    // Fill the snapshot for the first request (skipped if busy).
                    with_chat(|c| c.sync_uia_now());
                    return r;
                }
            }
            // Anchored to the walrus: the panel is not dragged around.
            WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
            WM_DROPFILES => {
                crate::app::files_dropped(crate::attach::dropped(HDROP(wp.0 as *mut _)));
                return LRESULT(0);
            }
            WM_CTLCOLOREDIT => {
                if let Some(st) = EDIT_STYLE.get() {
                    let dc = HDC(wp.0 as *mut _);
                    SetTextColor(dc, st.text);
                    SetBkColor(dc, st.bg);
                    return LRESULT(st.brush.0 as isize);
                }
            }
            WM_WINDOWPOSCHANGED => {
                let wpos = &*(lp.0 as *const WINDOWPOS);
                let show = if wpos.flags.contains(SWP_SHOWWINDOW) {
                    Some(true)
                } else if wpos.flags.contains(SWP_HIDEWINDOW) {
                    Some(false)
                } else {
                    None
                };
                if show.is_some()
                    || !wpos.flags.contains(SWP_NOMOVE)
                    || !wpos.flags.contains(SWP_NOSIZE)
                {
                    move_tail(hwnd, show);
                }
            }
            WM_ACTIVATE if crate::win::LOWORD(wp.0) != WA_INACTIVE => {
                if let Ok(e) = GetDlgItem(Some(hwnd), ID_EDIT) {
                    let _ = SetFocus(Some(e));
                }
                return LRESULT(0);
            }
            _ => {}
        }
        let r = with_chat(|c| c.handle(msg, wp, lp)).flatten();
        match r {
            Some((v, action)) => {
                run_action(hwnd, action);
                LRESULT(v)
            }
            None => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

/// What a key does with Ctrl held, if it changes the text's size.
fn zoom_key(wp: WPARAM) -> Option<usize> {
    match VIRTUAL_KEY(wp.0 as u16) {
        VK_OEM_PLUS | VK_ADD => Some(1),
        VK_OEM_MINUS | VK_SUBTRACT => Some(2),
        VK_0 | VK_NUMPAD0 => Some(0),
        _ => None,
    }
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        let parent = GetParent(hwnd).unwrap_or_default();
        match msg {
            WM_GETOBJECT => {
                if let Some(r) = super::uia::on_edit_getobject(hwnd, wp, lp) {
                    return r;
                }
            }
            WM_KEYDOWN if wp.0 == VK_RETURN.0 as usize && !shift => {
                let _ = PostMessageW(Some(parent), WM_APP_SEND, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_CHAR if (wp.0 == 0x0D && !shift) || wp.0 == 0x1B || wp.0 == 0x01 => {
                return LRESULT(0)
            }
            WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => {
                let _ = PostMessageW(Some(parent), WM_APP_ESCAPE, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            // Commands on offer: Up, Down and Tab pick one.
            WM_KEYDOWN
                if [VK_UP, VK_DOWN, VK_TAB]
                    .iter()
                    .any(|k| k.0 as usize == wp.0)
                    && !shift
                    && !ctrl
                    && with_chat(|c| !c.suggest.is_empty()) == Some(true) =>
            {
                let key = match VIRTUAL_KEY(wp.0 as u16) {
                    VK_UP => 0,
                    VK_DOWN => 1,
                    _ => 2,
                };
                // Tab's own character, if it follows, is not typed.
                EAT_TAB.set(key == 2);
                let _ = PostMessageW(Some(parent), WM_APP_SUGGEST, WPARAM(key), LPARAM(0));
                return LRESULT(0);
            }
            WM_CHAR if wp.0 == 0x09 && EAT_TAB.replace(false) => return LRESULT(0),
            WM_KEYDOWN if wp.0 == 'C' as usize && ctrl && shift => {
                let _ = PostMessageW(Some(parent), WM_APP_COPY_LAST, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_KEYDOWN if wp.0 == 'N' as usize && ctrl && !shift => {
                let _ = PostMessageW(Some(parent), WM_APP_NEW, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_KEYDOWN if ctrl && zoom_key(wp).is_some() => {
                let way = WPARAM(zoom_key(wp).unwrap_or(0));
                let _ = PostMessageW(Some(parent), WM_APP_ZOOM, way, LPARAM(0));
                return LRESULT(0);
            }
            // The control characters those keys also type.
            WM_CHAR if ctrl && (wp.0 == 0x03 && shift || wp.0 == 0x0E || wp.0 == 0x1F) => {
                return LRESULT(0)
            }
            WM_KEYDOWN if wp.0 == 'C' as usize && ctrl => {
                // Nothing selected in the input: copy the chat selection instead.
                let (mut s, mut e) = (0u32, 0u32);
                SendMessageW(
                    hwnd,
                    EM_GETSEL,
                    Some(WPARAM(&mut s as *mut u32 as usize)),
                    Some(LPARAM(&mut e as *mut u32 as isize)),
                );
                if s == e {
                    let _ = PostMessageW(Some(parent), WM_APP_COPY, WPARAM(0), LPARAM(0));
                    return LRESULT(0);
                }
            }
            WM_KEYDOWN if wp.0 == 'A' as usize && ctrl => {
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                return LRESULT(0);
            }
            // On the first line Up recalls what was sent before, and Down on
            // the last line comes back. In between they move the cursor.
            WM_KEYDOWN
                if (wp.0 == VK_UP.0 as usize || wp.0 == VK_DOWN.0 as usize) && !shift && !ctrl =>
            {
                let up = wp.0 == VK_UP.0 as usize;
                let (mut s, mut e) = (0u32, 0u32);
                SendMessageW(
                    hwnd,
                    EM_GETSEL,
                    Some(WPARAM(&mut s as *mut u32 as usize)),
                    Some(LPARAM(&mut e as *mut u32 as isize)),
                );
                // usize::MAX: the line the cursor is on.
                let line = SendMessageW(hwnd, EM_LINEFROMCHAR, Some(WPARAM(usize::MAX)), None).0;
                let last = SendMessageW(hwnd, EM_GETLINECOUNT, None, None).0 - 1;
                if s == e && line == if up { 0 } else { last } {
                    let dir = WPARAM(usize::from(!up));
                    let _ = PostMessageW(Some(parent), WM_APP_RECALL, dir, LPARAM(0));
                    return LRESULT(0);
                }
            }
            WM_KEYDOWN if wp.0 == VK_PRIOR.0 as usize || wp.0 == VK_NEXT.0 as usize => {
                let down = usize::from(wp.0 == VK_NEXT.0 as usize);
                let _ = PostMessageW(Some(parent), WM_APP_PAGE, WPARAM(down), LPARAM(0));
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                // Wheel over the history while the input has focus scrolls the history.
                let (x, y) = lparam_pt(lp);
                let mut r = RECT::default();
                let _ = GetWindowRect(hwnd, &mut r);
                if ctrl || !(x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
                    return SendMessageW(parent, msg, Some(wp), Some(lp));
                }
            }
            WM_PAINT => {
                let r = DefSubclassProc(hwnd, msg, wp, lp);
                if GetWindowTextLengthW(hwnd) == 0 {
                    if let Some(st) = EDIT_STYLE.get() {
                        let mut rc = RECT::default();
                        SendMessageW(
                            hwnd,
                            EM_GETRECT,
                            None,
                            Some(LPARAM(&mut rc as *mut _ as isize)),
                        );
                        let dc = GetDC(Some(hwnd));
                        let font = HFONT(SendMessageW(hwnd, WM_GETFONT, None, None).0 as *mut _);
                        let old = SelectObject(dc, font.into());
                        SetTextColor(dc, st.hint);
                        SetBkMode(dc, TRANSPARENT);
                        let _ = HideCaret(Some(hwnd));
                        let mut hint: Vec<u16> = bubble::HINT.encode_utf16().collect();
                        let _ = DrawTextW(
                            dc,
                            &mut hint,
                            &mut rc,
                            DT_LEFT | DT_TOP | DT_NOPREFIX | DT_SINGLELINE,
                        );
                        let _ = ShowCaret(Some(hwnd));
                        SelectObject(dc, old);
                        ReleaseDC(Some(hwnd), dc);
                    }
                }
                return r;
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(edit_proc), 1);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::settings::paint_test::{alone, pump};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    /// The real panel (never shown), typed into through its input.
    /// `cargo test -p little-guy chat_input -- --ignored`
    #[test]
    #[ignore = "makes a real window; reads the real Shift and Ctrl keys"]
    fn chat_input_recalls_what_was_sent() {
        let _turn = alone();
        unsafe {
            register(GetModuleHandleW(None).unwrap().into()).unwrap();
        }
        create(96, false).unwrap();
        set_transcript(&[(true, "from before".into()), (false, "a reply".into())]);
        let (panel, edit) = with_chat(|c| (c.hwnd, c.edit)).unwrap();
        let key = |k: VIRTUAL_KEY| {
            unsafe {
                SendMessageW(
                    edit,
                    WM_KEYDOWN,
                    Some(WPARAM(k.0 as usize)),
                    Some(LPARAM(0)),
                );
            }
            pump();
            crate::ui::window_text(edit)
        };
        let send = |text: &str| {
            unsafe {
                let _ = SetWindowTextW(edit, &HSTRING::from(text));
                SendMessageW(panel, WM_APP_SEND, None, None);
            }
            pump();
            assert_eq!(crate::ui::window_text(edit), "");
        };
        // The level in the header: a click asks for `/xp`, and what was just
        // earned goes away.
        assert!(with_chat(|c| c.view().level).unwrap().is_none());
        LEVEL.set(Some(bubble::Level {
            level: 3,
            have: 40,
            span: 100,
            gained: 5,
        }));
        // With no model there is only the one.
        for (context, i, hit, ask) in [
            (None, 0, Hit::Level, "/xp"),
            (None, 1, Hit::None, ""),
            (Some(9), 0, Hit::Level, "/xp"),
            (Some(9), 1, Hit::Context, "/context"),
        ] {
            CONTEXT.set(context.map(|used| bubble::Context { used, limit: 100 }));
            let asked = with_chat(|c| {
                let r = bubble::rings(&c.view())[i];
                let (x, y) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                let got = bubble::hit_test(&c.view(), x, y);
                assert!(got == hit && r.right < 220.0, "{got:?} {}", r.right);
                c.on_click(got)
            });
            match asked {
                // A look, not a message: no XP for it.
                Some(Action::Look(t)) => assert_eq!(t, ask),
                _ => assert_eq!(ask, ""),
            }
        }
        unsafe { SendMessageW(panel, WM_TIMER, Some(WPARAM(TIMER_GAINED)), None) };
        assert_eq!(LEVEL.get().map(|l| (l.level, l.gained)), Some((3, 0)));
        set_transcript(&[(true, "from before".into()), (false, "a reply".into())]);

        assert_eq!(key(VK_UP), "from before");
        assert_eq!(key(VK_DOWN), "");
        send("first");
        send("two\r\nlines");
        // Recalled with the cursor at the end of its last line: Up walks to
        // the first line before it goes further back.
        assert_eq!(key(VK_UP), "two\r\nlines");
        let caret =
            || unsafe { (SendMessageW(edit, EM_GETSEL, None, None).0 as u32 & 0xffff) as usize };
        assert_eq!(caret(), "two\r\nlines".len());
        assert_eq!(with_chat(|c| c.input_lines).unwrap(), 2, "the input grew");
        assert_eq!(key(VK_UP), "two\r\nlines");
        assert_eq!(key(VK_UP), "first");
        assert_eq!(key(VK_UP), "from before");
        assert_eq!(key(VK_UP), "from before");
        assert_eq!(key(VK_DOWN), "first");
        // A recalled message is sent again, edited or not.
        unsafe {
            SendMessageW(edit, WM_CHAR, Some(WPARAM('!' as usize)), Some(LPARAM(0)));
            SendMessageW(panel, WM_APP_SEND, None, None);
        }
        pump();
        let sent = with_chat(|c| c.msgs.iter().rfind(|m| m.user).map(|m| m.source.clone()));
        assert_eq!(sent.flatten().as_deref(), Some("first!"));
        // A draft is kept while looking back.
        unsafe {
            let _ = SetWindowTextW(edit, w!("a draft"));
        }
        assert_eq!(key(VK_UP), "first!");
        assert_eq!(key(VK_DOWN), "a draft");

        // Commands on offer as one is typed.
        let typed = |text: &str| {
            unsafe {
                let _ = SetWindowTextW(edit, w!(""));
                for c in text.encode_utf16() {
                    SendMessageW(edit, WM_CHAR, Some(WPARAM(c as usize)), Some(LPARAM(0)));
                }
            }
            pump();
        };
        let offered = || with_chat(|c| (c.suggest.len(), c.suggest_sel)).unwrap();
        typed("/war");
        assert_eq!(offered(), (1, None));
        assert_eq!(key(VK_TAB), "/wardrobe ");
        unsafe {
            SendMessageW(edit, WM_CHAR, Some(WPARAM(9)), Some(LPARAM(0)));
        }
        assert_eq!(crate::ui::window_text(edit), "/wardrobe ", "no tab typed");
        assert_eq!(offered(), (0, None));
        typed("/");
        assert_eq!(offered().0, suggest::MAX);
        key(VK_DOWN);
        assert_eq!(key(VK_DOWN), "/", "the input stays as it was");
        assert_eq!(offered().1, Some(1));
        assert_eq!(key(VK_RETURN), "/tasks ", "Enter takes it");
        typed("/t");
        assert!(offered().0 > 0);
        key(VK_ESCAPE);
        assert_eq!(offered().0, 0, "Esc closes the list, not the chat");
        assert_eq!(crate::ui::window_text(edit), "/t");
        // One recalled from the history offers nothing, so Up goes on.
        send("/wardrobe list");
        send("/ta");
        assert_eq!(key(VK_UP), "/ta");
        assert_eq!(offered().0, 0);
        assert_eq!(key(VK_UP), "/wardrobe list");
        destroy();
    }

    #[test]
    fn a_dragged_edge_moves_alone() {
        let rect = |l, t, r, b| RECT {
            left: l,
            top: t,
            right: r,
            bottom: b,
        };
        let mut z = Resize {
            x: true,
            y: true,
            from: POINT { x: 500, y: 200 },
            rc: rect(500, 200, 920, 748),
            work: rect(0, 0, 1000, 800),
        };
        let to = |z: &Resize, x, y, left, top| z.to(POINT { x, y }, left, top, (340, 300));
        assert_eq!(to(&z, 450, 180, true, true), rect(450, 180, 920, 748));
        // Not off the screen, nor too small.
        assert_eq!(to(&z, -900, -900, true, true), rect(0, 0, 920, 748));
        assert_eq!(to(&z, 900, 700, true, true), rect(580, 448, 920, 748));
        assert_eq!(to(&z, 900, 700, false, false), rect(500, 200, 1000, 800));
        assert_eq!(to(&z, 0, 0, false, false), rect(500, 200, 840, 548));
        z.y = false;
        assert_eq!(to(&z, 520, 900, false, false), rect(500, 200, 940, 748));
    }

    #[test]
    fn panel_sizes() {
        let room = (1920, 1040);
        assert_eq!(panel_size(96, None, room), (420, 548, 300));
        assert_eq!(panel_size(192, None, room), (840, 1040, 600));
        assert_eq!(panel_size(96, Some((700.0, 100.0)), room), (700, 300, 300));
    }

    /// The real panel, dragged by its corner and made bigger.
    /// `cargo test -p little-guy chat_resizes -- --ignored`
    #[test]
    #[ignore = "opens a real window"]
    fn chat_resizes() {
        let _turn = alone();
        unsafe {
            // Once for both tests.
            let _ = register(GetModuleHandleW(None).unwrap().into());
        }
        let long = "A message long enough to wrap on to several lines in any panel. ".repeat(8);
        let place_at = |dpi| Placement {
            bubble: BubblePlacement {
                x: 400,
                y: 100,
                h: 500,
                tail_edge: TailEdge::Bottom,
                tail_offset_from_left: 380,
                tail_leans_right: true,
            },
            w: 420,
            dpi,
            grow_left: true,
        };
        create(96, false).unwrap();
        place(&place_at(96));
        set_transcript(&[(true, "hi".into()), (false, long)]);
        let panel = hwnd().unwrap();
        unsafe {
            let _ = ShowWindow(panel, SW_SHOWNOACTIVATE);
        }
        pump();
        let rect = || {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(panel, &mut r);
            }
            (r.left, r.top, r.right, r.bottom)
        };
        let mouse = |msg, x: i32, y: i32| unsafe {
            let lp = LPARAM(((y as i16 as u16 as isize) << 16) | (x as i16 as u16 as isize));
            SendMessageW(panel, msg, Some(WPARAM(1)), Some(lp));
        };
        let h = || with_chat(|c| c.msgs[1].h).unwrap();
        let before = h();
        assert_eq!(rect(), (400, 100, 820, 600));
        // The walrus's side stays; a press inside drags nothing.
        assert_eq!(with_chat(|c| c.edge_at(2.0, 2.0)), Some((true, true)));
        assert_eq!(with_chat(|c| c.edge_at(2.0, 200.0)), Some((true, false)));
        assert_eq!(with_chat(|c| c.edge_at(200.0, 2.0)), Some((false, true)));
        assert_eq!(with_chat(|c| c.edge_at(418.0, 498.0)), Some((false, false)));
        assert_eq!(with_chat(|c| c.edge_at(60.0, 60.0)), Some((false, false)));
        mouse(WM_LBUTTONDOWN, 3, 3);
        mouse(WM_MOUSEMOVE, -97, -47);
        assert_eq!(rect(), (300, 50, 820, 600));
        mouse(WM_MOUSEMOVE, -97, 3);
        assert_eq!(rect(), (200, 50, 820, 600), "where the mouse is now");
        mouse(WM_LBUTTONUP, 3, 3);
        pump();
        assert!(with_chat(|c| c.resize.is_none()).unwrap());
        assert_eq!(with_chat(|c| c.wrap_w), Some(620.0));
        assert!(h() < before, "wider, so shorter: {} {before}", h());
        // Bigger text in the same window.
        place(&place_at(96));
        let one = h();
        place(&place_at(192));
        pump();
        assert_eq!(rect(), (400, 100, 820, 600));
        assert_eq!(with_chat(|c| c.wrap_w), Some(210.0));
        assert!(h() > one, "narrower, so taller");
        destroy();
    }

    /// Only so many messages stay in the panel.
    #[test]
    #[ignore = "opens a real window"]
    fn chat_drops_the_oldest() {
        let _turn = alone();
        unsafe {
            let _ = register(GetModuleHandleW(None).unwrap().into());
        }
        create(96, false).unwrap();
        with_chat(|c| {
            for i in 0..KEEP_MSGS + SPARE_MSGS {
                c.push(i % 2 == 0, &format!("message {i}"));
            }
            assert_eq!(c.msgs.len(), KEEP_MSGS + SPARE_MSGS);
            // The reply goes on where it was.
            let i = c.begin_reply();
            assert_eq!((i, c.streaming), (KEEP_MSGS - 1, Some(KEEP_MSGS - 1)));
            c.append_reply("the reply");
            c.push_note("a note");
            assert_eq!(c.streaming, Some(KEEP_MSGS));
            c.append_reply(" goes on");
            assert_eq!(c.msgs[KEEP_MSGS].source, "the reply goes on");
            assert_eq!(c.msgs[KEEP_MSGS - 2].source, "message 199");
            assert_eq!(c.msgs[0].source, "message 51");
            c.end_reply();
        })
        .unwrap();
        destroy();
    }
}
