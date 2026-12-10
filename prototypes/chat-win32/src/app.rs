//! The window: a borderless DWM-rounded popup (the bubble), a layered
//! click-through tail window glued under it, a native multi-line EDIT on a drawn
//! pill, and the streaming / bench plumbing.
//!
//! State lives in a thread-local `RefCell`; window procedures borrow it with
//! `try_borrow_mut`. Anything that can re-enter (DestroyWindow, MessageBox,
//! TrackPopupMenu, SetFocus) runs after the borrow is released, and messages
//! that may arrive mid-borrow (WM_NCCALCSIZE, WM_NCHITTEST, WM_CTLCOLOREDIT,
//! tail moves) are handled from small thread-local cells instead.

use crate::bench::Bench;
use crate::gfx::{self, Gfx, Hit, Msg, Res, Theme, View};
use crate::{snapshot, tail};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Interface, Result, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::WICBitmapIgnoreAlpha;
use windows::Win32::System::Com::{
    CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Controls::{
    EM_GETLINECOUNT, EM_GETRECT, EM_GETSEL, EM_SETLIMITTEXT, EM_SETMARGINS, EM_SETSEL, MARGINS,
    WM_MOUSELEAVE,
};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const PANEL_CLASS: PCWSTR = w!("LittleGuyChatWin32");
const TAIL_CLASS: PCWSTR = w!("LittleGuyChatWin32Tail");
const BACKDROP_CLASS: PCWSTR = w!("LittleGuyChatWin32Backdrop");
const WM_APP_CHUNK: u32 = WM_APP + 1;
const WM_APP_SEND: u32 = WM_APP + 2;
const WM_APP_START: u32 = WM_APP + 3;
const WM_APP_PAGE: u32 = WM_APP + 4;
const WM_APP_COPY: u32 = WM_APP + 5;
const WM_APP_ESCAPE: u32 = WM_APP + 6;
const TIMER_BENCH: usize = 1;
/// One-shot, only while a reply streams: holds repaints to at most ~30 per second.
const TIMER_FRAME: usize = 2;
const FRAME: Duration = Duration::from_millis(33);
const ID_EDIT: i32 = 100;
const MAX_INPUT_LINES: i32 = 6;
const CHUNK_CHARS: usize = 6;
const CHUNK_MS: u64 = 15;

pub struct Opts {
    pub bench: Option<String>,
    pub snapshot: Option<String>,
    pub capture: Option<String>,
    pub dark: Option<bool>,
    pub software: bool,
    pub scale: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BenchStep {
    WaitReady,
    IdleBefore,
    Streaming,
    AwaitStreamedPaint,
    IdleAfter,
}

enum Chunk {
    Text(String),
    Done,
}

struct Stream {
    rx: Receiver<Chunk>,
    stop: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    msg: usize,
}

/// Work that must run with the state borrow released.
enum Action {
    None,
    Close,
    OpenLink(String),
    Menu {
        pt: POINT,
        message: String,
        code: Option<String>,
        link: Option<String>,
        selection: Option<String>,
    },
    Focus(HWND),
}

struct App {
    hwnd: HWND,
    tail: HWND,
    edit: HWND,
    dpi: u32,
    gfx: Gfx,
    theme: Theme,
    rt: Option<(ID2D1HwndRenderTarget, Res)>,
    res_gen: u32,
    software: bool,
    msgs: Vec<Msg>,
    content_h: f32,
    scroll: f32,
    stick: bool,
    pill_h: f32,
    input_lines: i32,
    input_empty: bool,
    input_focus: bool,
    hover: Hit,
    pressed: Hit,
    tracking: bool,
    copied: Option<(usize, usize)>,
    sel: Option<gfx::Sel>,
    selecting: bool,
    thumb_drag: Option<(f32, f32)>,
    stream: Option<Stream>,
    to_stream: String,
    first_paint_done: bool,
    /// The render target is new (or was resized): the next paint must be full.
    full_next: bool,
    /// Streaming repaint waiting for the frame interval (None = nothing held).
    held: Option<Option<D2D_RECT_F>>,
    frame_timer: bool,
    last_paint: Instant,
    bench: Option<(Bench, String, BenchStep)>,
    capture: Option<(String, HWND)>,
    capture_step: u32,
    wheel_lines: u32,
    edit_font: HFONT,
    edit_line_px: i32,
}

#[derive(Clone, Copy)]
struct EditStyle {
    bg: COLORREF,
    text: COLORREF,
    hint: COLORREF,
    brush: HBRUSH,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static EDIT_STYLE: Cell<Option<EditStyle>> = const { Cell::new(None) };
    /// (tail hwnd, bitmap x offset in px) so the tail can follow mid-borrow.
    static TAIL: Cell<(isize, i32)> = const { Cell::new((0, 0)) };
}

fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn loword(v: usize) -> u32 {
    (v & 0xffff) as u32
}

fn hiword(v: usize) -> u32 {
    ((v >> 16) & 0xffff) as u32
}

fn lparam_pt(lp: LPARAM) -> (i32, i32) {
    (
        (lp.0 & 0xffff) as i16 as i32,
        ((lp.0 >> 16) & 0xffff) as i16 as i32,
    )
}

/// Read AppsUseLightTheme once; dark if it is 0.
fn system_dark() -> bool {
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

fn system_shadows() -> bool {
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

fn message_font(dpi: u32) -> (LOGFONTW, String) {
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

/// The sample conversation, built and stacked, plus the final message to stream.
pub fn sample(gfx: &Gfx) -> Result<(Vec<Msg>, String)> {
    let mut all = crate::md::split_sample(include_str!("../../sample.md"));
    let last = all.pop().map(|m| m.1).unwrap_or_default();
    let mut msgs = Vec::new();
    for (user, text) in all {
        let mut m = Msg::new(user, text);
        gfx.build(&mut m)?;
        msgs.push(m);
    }
    Ok((msgs, last))
}

pub fn run(bench: Bench, opts: Opts) -> i32 {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut theme = match opts.dark.unwrap_or_else(system_dark) {
        true => Theme::dark(),
        false => Theme::light(),
    };
    if !system_shadows() {
        // "Show shadows under windows" is off: DWM draws none, so the tail draws none.
        theme.tail_shadow = 0.0;
    }
    let (_, face) = message_font(96);
    let gfx = match Gfx::new(&face) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("graphics init failed: {e}");
            return 1;
        }
    };
    if let Some(out) = &opts.snapshot {
        return match run_snapshot(&gfx, &theme, out, opts.scale) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("snapshot failed: {e}");
                1
            }
        };
    }
    match create(bench, opts, gfx, theme) {
        Ok(()) => unsafe {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Release COM objects and GDI handles while their DLLs are still loaded.
            if let Some(app) = APP.with(|a| a.borrow_mut().take()) {
                drop(app);
            }
            if let Some(st) = EDIT_STYLE.take() {
                let _ = DeleteObject(st.brush.into());
            }
            0
        },
        Err(e) => {
            eprintln!("window creation failed: {e}");
            1
        }
    }
}

fn at(msgs: &[Msg], content_h: f32, scroll: f32, streaming: bool) -> snapshot::Frame<'_> {
    snapshot::Frame {
        msgs,
        content_h,
        scroll,
        streaming,
    }
}

fn run_snapshot(g: &Gfx, theme: &Theme, out: &str, scale: f32) -> Result<()> {
    let base = out.strip_suffix(".png").unwrap_or(out);
    let (mut msgs, last) = sample(g)?;
    // Mid-stream: cut inside the code fence, as a chunked stream would.
    let cut: String = last
        .chars()
        .take(last.find("let secs").unwrap_or(last.len() / 3))
        .collect();
    let mut partial = Msg::new(false, cut);
    g.build(&mut partial)?;
    msgs.push(partial);
    let h = gfx::stack(&mut msgs);
    let view_h = gfx::geo(gfx::PANEL_W, gfx::PANEL_H, gfx::PILL_MIN_H).list;
    let view_h = view_h.bottom - view_h.top;
    snapshot::render(
        g,
        theme,
        &at(&msgs, h, (h - view_h).max(0.0), true),
        scale,
        &format!("{base}-partial.png"),
    )?;
    let m = msgs.last_mut().expect("partial message");
    m.source = last;
    g.build(m)?;
    let h = gfx::stack(&mut msgs);
    snapshot::render(
        g,
        theme,
        &at(&msgs, h, 0.0, false),
        scale,
        &format!("{base}-top.png"),
    )?;
    let code_y = msgs.last().and_then(|m| {
        let b = m
            .blocks
            .iter()
            .find(|b| matches!(b.spec.kind, crate::md::Kind::Code { .. }))?;
        Some(m.y + b.y - 40.0)
    });
    if let Some(y) = code_y {
        snapshot::render(
            g,
            theme,
            &at(&msgs, h, y.clamp(0.0, (h - view_h).max(0.0)), false),
            scale,
            &format!("{base}-code.png"),
        )?;
    }
    snapshot::render(
        g,
        theme,
        &at(&msgs, h, (h - view_h).max(0.0), false),
        scale,
        &format!("{base}-bottom.png"),
    )?;
    Ok(())
}

fn create(bench: Bench, opts: Opts, gfx: Gfx, theme: Theme) -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        for (name, proc_) in [
            (
                PANEL_CLASS,
                Some(panel_proc as unsafe extern "system" fn(_, _, _, _) -> _),
            ),
            (
                TAIL_CLASS,
                Some(def_proc as unsafe extern "system" fn(_, _, _, _) -> _),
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

        // Size for the primary monitor's DPI; bottom-right of its work area.
        let mon = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let dpi = dx.max(96);
        let s = dpi as f32 / 96.0;
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let (pw, ph) = (
            (gfx::PANEL_W * s).round() as i32,
            (gfx::PANEL_H * s).round() as i32,
        );
        let x = work.right - (16.0 * s) as i32 - pw;
        let y = work.bottom - ((8.0 + tail::HEIGHT) * s) as i32 - ph;

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PANEL_CLASS,
            w!("Little Guy (prototype: chat-win32)"),
            // WS_CAPTION keeps DWM's shadow; WM_NCCALCSIZE removes the frame itself.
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
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            4,
        );
        let border = colorref(theme.border);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
        if theme.dark {
            let on = BOOL(1);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &on as *const _ as *const _,
                4,
            );
        }
        let _ = DwmExtendFrameIntoClientArea(
            hwnd,
            &MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 1,
                cyBottomHeight: 0,
            },
        );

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
        SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(8000)), None);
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

        let brush = CreateSolidBrush(colorref(theme.pill));
        EDIT_STYLE.set(Some(EditStyle {
            bg: colorref(theme.pill),
            text: colorref(theme.text),
            hint: colorref(theme.text2),
            brush,
        }));

        let mut wheel_lines = 3u32;
        let _ = SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some(&mut wheel_lines as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let (msgs, to_stream) = sample(&gfx)?;
        let capture = match &opts.capture {
            Some(p) => {
                // A plain backdrop behind the panel so the capture holds only our pixels.
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(def_proc),
                    hInstance: instance,
                    hbrBackground: CreateSolidBrush(colorref(theme.desk)),
                    lpszClassName: BACKDROP_CLASS,
                    ..Default::default()
                };
                RegisterClassExW(&wc);
                let m = (40.0 * s) as i32;
                let bd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    BACKDROP_CLASS,
                    w!(""),
                    WS_POPUP | WS_VISIBLE,
                    x - m,
                    y - m,
                    pw + 2 * m,
                    ph + (tail::HEIGHT * s) as i32 + 2 * m,
                    None,
                    None,
                    Some(instance),
                    None,
                )?;
                Some((p.clone(), bd))
            }
            None => None,
        };
        let mut app = App {
            hwnd,
            tail: tail_hwnd,
            edit,
            dpi,
            gfx,
            theme,
            rt: None,
            res_gen: 0,
            software: opts.software,
            msgs,
            content_h: 0.0,
            scroll: 0.0,
            stick: true,
            pill_h: gfx::PILL_MIN_H,
            input_lines: 1,
            input_empty: true,
            input_focus: false,
            hover: Hit::None,
            pressed: Hit::None,
            tracking: false,
            copied: None,
            sel: None,
            selecting: false,
            thumb_drag: None,
            stream: None,
            to_stream,
            first_paint_done: false,
            full_next: true,
            held: None,
            frame_timer: false,
            last_paint: Instant::now(),
            bench: opts.bench.map(|p| (bench, p, BenchStep::WaitReady)),
            capture,
            capture_step: 0,
            wheel_lines,
            edit_font: HFONT::default(),
            edit_line_px: 19,
        };
        app.apply_dpi(dpi);
        app.relayout();
        let backdrop = app.capture.as_ref().map(|c| c.1);
        APP.with(|a| *a.borrow_mut() = Some(app));
        if let Some(bd) = backdrop {
            let _ = SetWindowPos(
                bd,
                Some(hwnd),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
        Ok(())
    }
}

impl App {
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
            streaming: self.stream.is_some(),
            input_empty: self.input_empty,
            input_focus: self.input_focus,
            copied: self.copied,
            thumb_drag: self.thumb_drag.is_some(),
            draw_hint: false,
            theme: &self.theme,
            clip: None,
            sel: self.sel,
        }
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
        let g = gfx::geo(w, h, self.pill_h);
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
        self.content_h = gfx::stack(&mut self.msgs);
        let max = self.max_scroll();
        let old = self.scroll;
        self.scroll = if self.stick {
            max
        } else {
            self.scroll.clamp(0.0, max)
        };
        self.scroll != old
    }

    fn set_scroll(&mut self, v: f32) {
        let max = self.max_scroll();
        let v = v.clamp(0.0, max);
        if v != self.scroll {
            self.scroll = v;
            self.invalidate();
        }
        self.stick = v >= max - 0.5;
    }

    /// New DPI: edit font, edit placement, render target DPI, tail bitmap.
    fn apply_dpi(&mut self, dpi: u32) {
        self.dpi = dpi;
        unsafe {
            let (mut lf, _) = message_font(dpi);
            lf.lfHeight = -((14.0 * dpi as f32 / 96.0).round() as i32);
            lf.lfQuality = FONT_QUALITY(CLEARTYPE_QUALITY.0);
            let font = CreateFontIndirectW(&lf);
            SendMessageW(
                self.edit,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            if !self.edit_font.is_invalid() {
                let _ = DeleteObject(self.edit_font.into());
            }
            self.edit_font = font;
            let dc = GetDC(Some(self.edit));
            let old = SelectObject(dc, font.into());
            let mut tm = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut tm);
            SelectObject(dc, old);
            ReleaseDC(Some(self.edit), dc);
            self.edit_line_px = tm.tmHeight.max(1);
            if let Some((rt, _)) = &self.rt {
                rt.SetDpi(dpi as f32, dpi as f32);
            }
        }
        self.update_pill();
        self.render_tail();
    }

    fn update_pill(&mut self) {
        let s = self.scale();
        let line = self.edit_line_px as f32 / s;
        let lines = self.input_lines.clamp(1, MAX_INPUT_LINES) as f32;
        let pill_h = (lines * line + 2.0 * gfx::PILL_PAD_Y).max(gfx::PILL_MIN_H);
        if pill_h != self.pill_h {
            self.pill_h = pill_h;
            self.relayout();
        }
        let (w, h) = self.size_dip();
        let g = gfx::geo(w, h, self.pill_h);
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

    fn render_tail(&self) {
        let t = tail::render(
            self.scale(),
            self.theme.panel,
            self.theme.border,
            self.theme.tail_shadow,
        );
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
                TAIL.set((self.tail.0 as isize, t.origin_x));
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
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: if self.software {
                    D2D1_RENDER_TARGET_TYPE_SOFTWARE
                } else {
                    D2D1_RENDER_TARGET_TYPE_DEFAULT
                },
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: self.dpi as f32,
                dpiY: self.dpi as f32,
                ..Default::default()
            };
            let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U {
                    width: rc.right.max(1) as u32,
                    height: rc.bottom.max(1) as u32,
                },
                // Retain contents: a chunk that only changes the last block redraws just that.
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY
                    | D2D1_PRESENT_OPTIONS_RETAIN_CONTENTS,
            };
            if let Ok(rt) = self.gfx.d2d.CreateHwndRenderTarget(&props, &hprops) {
                self.res_gen += 1;
                if let Ok(res) = Res::new(&rt, &self.theme, self.res_gen) {
                    self.rt = Some((rt, res));
                    self.full_next = true;
                }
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
                let partial = p.left > 0 || p.top > 0 || p.right < rc.right || p.bottom < rc.bottom;
                let mut view = self.view();
                if partial && !self.full_next {
                    view.clip = Some(gfx::rect(
                        p.left as f32 / s,
                        p.top as f32 / s,
                        p.right as f32 / s,
                        p.bottom as f32 / s,
                    ));
                }
                rt.BeginDraw();
                gfx::paint(rt, &self.gfx, res, &view);
                if let Err(e) = rt.EndDraw(None, None) {
                    if e.code() == D2DERR_RECREATE_TARGET {
                        self.rt = None;
                        self.invalidate();
                    }
                }
                self.full_next = false;
                self.last_paint = Instant::now();
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
        self.after_paint();
    }

    fn after_paint(&mut self) {
        if !self.first_paint_done {
            self.first_paint_done = true;
            match self.bench.as_mut() {
                Some((b, _, step)) => {
                    b.mark("ready");
                    *step = BenchStep::IdleBefore;
                    unsafe { SetTimer(Some(self.hwnd), TIMER_BENCH, 1000, None) };
                }
                None => unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_APP_START, WPARAM(0), LPARAM(0));
                },
            }
        }
        if let Some((b, _, step)) = self.bench.as_mut() {
            if *step == BenchStep::AwaitStreamedPaint {
                b.mark("streamed");
                *step = BenchStep::IdleAfter;
                unsafe { SetTimer(Some(self.hwnd), TIMER_BENCH, 10_000, None) };
            }
        }
    }

    fn start_stream(&mut self) {
        let mut m = Msg::new(false, String::new());
        let _ = self.gfx.build(&mut m);
        self.msgs.push(m);
        let msg = self.msgs.len() - 1;
        self.stick = true;
        self.relayout();
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(AtomicBool::new(false));
        let text = self.to_stream.clone();
        let hwnd = self.hwnd.0 as isize;
        let (stop2, pending2) = (stop.clone(), pending.clone());
        std::thread::spawn(move || {
            let wake = || {
                if !pending2.swap(true, Ordering::AcqRel) {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd as *mut _)),
                            WM_APP_CHUNK,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            };
            let chars: Vec<char> = text.chars().collect();
            let start = Instant::now();
            for (i, c) in chars.chunks(CHUNK_CHARS).enumerate() {
                let due = start + Duration::from_millis(CHUNK_MS * (i as u64 + 1));
                if let Some(d) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(d);
                }
                if stop2.load(Ordering::Acquire)
                    || tx.send(Chunk::Text(c.iter().collect())).is_err()
                {
                    return;
                }
                wake();
            }
            let _ = tx.send(Chunk::Done);
            wake();
        });
        self.stream = Some(Stream {
            rx,
            stop,
            pending,
            msg,
        });
    }

    fn on_chunks(&mut self) {
        let Some(st) = self.stream.as_ref() else {
            return;
        };
        st.pending.store(false, Ordering::Release);
        let mut text = String::new();
        let mut done = false;
        loop {
            match st.rx.try_recv() {
                Ok(Chunk::Text(t)) => text.push_str(&t),
                Ok(Chunk::Done) | Err(TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        let idx = st.msg;
        if !text.is_empty() {
            if let Some(m) = self.msgs.get_mut(idx) {
                let (w0, h0) = (m.w, m.h);
                m.source.push_str(&text);
                let first = self.gfx.build(m).ok().flatten();
                let same_box = m.w == w0 && m.h == h0;
                let moved = self.restack();
                match (first, same_box && !moved) {
                    // Only the tail end of this bubble changed: redraw from that block down.
                    (Some(f), true) => {
                        let (w, h) = self.size_dip();
                        let geo = gfx::geo(w, h, self.pill_h);
                        let m = &self.msgs[idx];
                        let br = gfx::bubble_rect(&geo, m, self.scroll);
                        let (_, oy) = gfx::content_origin(&br);
                        let top = m
                            .blocks
                            .get(f)
                            .map_or(br.top, |b| oy + b.y - 14.0)
                            .max(br.top);
                        let (l, r) = (geo.list.top, geo.list.bottom);
                        if top.max(l) < br.bottom.min(r) {
                            self.hold(Some(gfx::rect(
                                br.left,
                                top.max(l),
                                br.right,
                                br.bottom.min(r),
                            )));
                        }
                    }
                    (None, true) => {}
                    _ => self.hold(None),
                }
            }
        }
        if done {
            self.stream = None;
            self.flush_held();
            self.invalidate();
            if let Some((_, _, step)) = self.bench.as_mut() {
                if *step == BenchStep::Streaming {
                    *step = BenchStep::AwaitStreamedPaint;
                }
            }
            if self.capture.is_some() {
                unsafe { SetTimer(Some(self.hwnd), TIMER_BENCH, 600, None) };
            }
        }
    }

    fn stop_stream(&mut self) {
        if let Some(st) = self.stream.take() {
            st.stop.store(true, Ordering::Release);
            // Dropping the receiver: any chunk still in flight is never applied.
            self.flush_held();
            self.invalidate();
        }
    }

    /// Queue a streaming repaint (`None` = whole window); paint now if the last
    /// frame is old enough, else once the frame interval has passed.
    fn hold(&mut self, r: Option<D2D_RECT_F>) {
        self.held = Some(match (self.held, r) {
            (Some(Some(a)), Some(b)) => Some(gfx::rect(
                a.left.min(b.left),
                a.top.min(b.top),
                a.right.max(b.right),
                a.bottom.max(b.bottom),
            )),
            (Some(None), _) | (_, None) => None,
            (None, r) => r,
        });
        let since = self.last_paint.elapsed();
        if since >= FRAME {
            self.flush_held();
        } else if !self.frame_timer {
            self.frame_timer = true;
            let ms = (FRAME - since).as_millis().max(1) as u32;
            unsafe { SetTimer(Some(self.hwnd), TIMER_FRAME, ms, None) };
        }
    }

    fn flush_held(&mut self) {
        if self.frame_timer {
            self.frame_timer = false;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FRAME);
            }
        }
        match self.held.take() {
            Some(Some(r)) => self.invalidate_dip(&r),
            Some(None) => self.invalidate(),
            None => {}
        }
    }

    fn push(&mut self, user: bool, text: &str) {
        let mut m = Msg::new(user, text.to_string());
        let _ = self.gfx.build(&mut m);
        self.msgs.push(m);
        self.stick = true;
        self.relayout();
    }

    fn send(&mut self) {
        if self.stream.is_some() {
            return;
        }
        let text = unsafe {
            let len = GetWindowTextLengthW(self.edit).max(0) as usize;
            let mut buf = vec![0u16; len + 1];
            let n = GetWindowTextW(self.edit, &mut buf).max(0) as usize;
            String::from_utf16_lossy(&buf[..n])
        };
        let text = text.trim().replace("\r\n", "\n");
        if text.is_empty() {
            return;
        }
        unsafe {
            let _ = SetWindowTextW(self.edit, w!(""));
        }
        self.on_edit_change();
        self.push(true, &text);
        self.push(false, "(prototype: no model)");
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
    }

    fn update_hover(&mut self, x: f32, y: f32) {
        let hit = gfx::hit_test(&self.view(), x, y);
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

    fn on_click(&mut self, hit: Hit) -> Action {
        match hit {
            Hit::Close => return Action::Close,
            Hit::Gear => self.push(false, "(settings window comes next)"),
            Hit::Send => {
                if self.stream.is_some() {
                    self.stop_stream();
                } else {
                    self.send();
                }
                return Action::Focus(self.edit);
            }
            Hit::Link { msg, block, link } => {
                if let Some(url) = self
                    .msgs
                    .get(msg)
                    .and_then(|m| m.blocks.get(block))
                    .and_then(|b| b.spec.links.get(link))
                {
                    if is_web(url) {
                        return Action::OpenLink(url.clone());
                    }
                }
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

    /// `--capture` only: drive the same code paths a user would (send, gear,
    /// a two-line draft, a selection, a copied code block) between screen grabs.
    /// Returns false when there is nothing left to show.
    fn capture_script(&mut self) -> bool {
        unsafe {
            match self.capture_step {
                1 => {
                    let _ = SetWindowTextW(self.edit, w!("Thanks, that helps"));
                    self.send();
                    self.on_click(Hit::Gear);
                    let _ = SetWindowTextW(self.edit, w!("A two-line draft\r\nwith Shift+Enter"));
                    self.on_edit_change();
                    let mi = self.msgs.len() - 1;
                    let len = self.msgs[mi].source.encode_utf16().count() as u32;
                    self.sel = Some(gfx::Sel {
                        msg: mi,
                        a: (0, 1),
                        b: (0, len - 1),
                    });
                    self.invalidate();
                    true
                }
                2 => {
                    self.sel = None;
                    let found = self.msgs.iter().enumerate().find_map(|(mi, m)| {
                        let bi = m
                            .blocks
                            .iter()
                            .position(|b| matches!(b.spec.kind, crate::md::Kind::Code { .. }))?;
                        Some((mi, bi, m.y + m.blocks[bi].y))
                    });
                    if let Some((mi, bi, y)) = found {
                        self.set_scroll(y - 40.0);
                        // Show the "Copied" state without touching the real clipboard.
                        self.copied = Some((mi, bi));
                        self.hover = Hit::CodeCopy { msg: mi, block: bi };
                    }
                    self.invalidate();
                    true
                }
                _ => false,
            }
        }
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
                    if let Some((rt, _)) = &self.rt {
                        let _ = rt.Resize(&D2D_SIZE_U {
                            width: loword(lp.0 as usize),
                            height: hiword(lp.0 as usize),
                        });
                        self.full_next = true;
                    }
                    self.update_pill();
                    self.relayout();
                    None
                }
                WM_DPICHANGED => {
                    let r = &*(lp.0 as *const RECT);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    if let Some((rt, _)) = &self.rt {
                        let _ = rt.Resize(&D2D_SIZE_U {
                            width: (r.right - r.left) as u32,
                            height: (r.bottom - r.top) as u32,
                        });
                        self.full_next = true;
                    }
                    self.apply_dpi(loword(wp.0));
                    self.relayout();
                    Some((0, Action::None))
                }
                WM_APP_START => {
                    if self.stream.is_none() && !self.to_stream.is_empty() {
                        self.start_stream();
                        self.to_stream.clear();
                    }
                    Some((0, Action::None))
                }
                WM_APP_CHUNK => {
                    self.on_chunks();
                    Some((0, Action::None))
                }
                WM_APP_SEND => {
                    self.send();
                    Some((0, Action::None))
                }
                WM_APP_PAGE => {
                    let page = self.view_h() * 0.85;
                    let d = if wp.0 == 0 { -page } else { page };
                    self.set_scroll(self.scroll + d);
                    Some((0, Action::None))
                }
                WM_TIMER if wp.0 == TIMER_FRAME => {
                    self.flush_held();
                    Some((0, Action::None))
                }
                WM_TIMER if wp.0 == TIMER_BENCH => {
                    let _ = KillTimer(Some(hwnd), TIMER_BENCH);
                    if let Some((path, bd)) = self.capture.clone() {
                        let base = path.strip_suffix(".png").unwrap_or(&path).to_string();
                        self.capture_step += 1;
                        let _ = capture(
                            hwnd,
                            bd,
                            self.dpi,
                            &format!("{base}-{}.png", self.capture_step),
                        );
                        if !self.capture_script() {
                            return Some((0, Action::Close));
                        }
                        SetTimer(Some(hwnd), TIMER_BENCH, 500, None);
                    }
                    let Some((b, path, step)) = self.bench.as_mut() else {
                        return Some((0, Action::None));
                    };
                    match *step {
                        BenchStep::IdleBefore => {
                            b.mark("idle_before");
                            *step = BenchStep::Streaming;
                            self.start_stream();
                            self.to_stream.clear();
                            Some((0, Action::None))
                        }
                        BenchStep::IdleAfter => {
                            b.mark("idle_after");
                            let _ = b.write(path);
                            Some((0, Action::Close))
                        }
                        _ => Some((0, Action::None)),
                    }
                }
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
                        let list = gfx::geo(w, h, self.pill_h).list;
                        if y < list.top {
                            self.set_scroll(self.scroll - (list.top - y).min(40.0));
                        } else if y > list.bottom {
                            self.set_scroll(self.scroll + (y - list.bottom).min(40.0));
                        }
                        if let Some(p) = gfx::text_pos(&self.view(), sel.msg, x, y) {
                            if p != sel.b {
                                self.sel = Some(gfx::Sel { b: p, ..sel });
                                self.invalidate();
                            }
                        }
                    } else {
                        self.update_hover(x, y);
                    }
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
                WM_LBUTTONDOWN => {
                    let (x, y) = self.dip(lp);
                    let hit = gfx::hit_test(&self.view(), x, y);
                    self.pressed = hit;
                    if hit == Hit::Thumb {
                        self.thumb_drag = Some((y, self.scroll));
                        self.invalidate();
                    }
                    match hit {
                        Hit::Bubble { msg, .. } => {
                            let p = gfx::text_pos(&self.view(), msg, x, y);
                            self.sel = p.map(|p| gfx::Sel { msg, a: p, b: p });
                            self.selecting = self.sel.is_some();
                            self.invalidate();
                        }
                        Hit::Link { .. } | Hit::CodeCopy { .. } | Hit::Thumb => {}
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
                    let (x, y) = self.dip(lp);
                    let hit = gfx::hit_test(&self.view(), x, y);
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
                    let delta = hiword(wp.0) as u16 as i16 as f32 / 120.0;
                    let lines = if self.wheel_lines == u32::MAX {
                        10.0
                    } else {
                        self.wheel_lines.max(1) as f32
                    };
                    self.set_scroll(self.scroll - delta * lines * gfx::LINE_STEP);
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
                    let hit = gfx::hit_test(&self.view(), p.x as f32 / s, p.y as f32 / s);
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
                        .filter(|b| matches!(b.spec.kind, crate::md::Kind::Code { .. }))
                        .map(|b| b.spec.text.clone());
                    let link = link
                        .and_then(|l| blk.and_then(|b| b.spec.links.get(l)))
                        .cloned();
                    let selection = self
                        .sel
                        .filter(|s| s.msg == mi && !s.is_empty())
                        .map(|s| gfx::sel_text(&self.msgs, &s));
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
                    if HWND(wp.0 as *mut _) != hwnd || loword(lp.0 as usize) != HTCLIENT {
                        return None;
                    }
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = ScreenToClient(hwnd, &mut p);
                    let s = self.scale();
                    let hit = gfx::hit_test(&self.view(), p.x as f32 / s, p.y as f32 / s);
                    let cursor = match hit {
                        Hit::Link { .. }
                        | Hit::CodeCopy { .. }
                        | Hit::Gear
                        | Hit::Close
                        | Hit::Send => IDC_HAND,
                        Hit::Bubble { block: Some(_), .. } => IDC_IBEAM,
                        _ => IDC_ARROW,
                    };
                    if let Ok(c) = LoadCursorW(None, cursor) {
                        SetCursor(Some(c));
                    }
                    Some((1, Action::None))
                }
                WM_COMMAND if loword(wp.0) == ID_EDIT as u32 => {
                    match hiword(wp.0) {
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
                        set_clipboard(hwnd, &gfx::sel_text(&self.msgs, &s));
                    }
                    Some((0, Action::None))
                }
                WM_APP_ESCAPE => {
                    // Esc clears a selection first, then closes (hides, in the real app).
                    if self.sel.take().is_some() {
                        self.invalidate();
                        return Some((0, Action::None));
                    }
                    Some((0, Action::Close))
                }
                WM_CLOSE => Some((0, Action::Close)),
                WM_DESTROY => {
                    self.stop_stream();
                    PostQuitMessage(0);
                    Some((0, Action::None))
                }
                _ => None,
            }
        }
    }
}

fn is_web(url: &str) -> bool {
    let l = url.trim_start().to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://")
}

fn set_clipboard(hwnd: HWND, text: &str) {
    let s = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let w = wide(&s);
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

/// Screen position of the tail window for the panel's current rect.
fn tail_pos(panel: HWND) -> POINT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(panel, &mut r);
        let s = GetDpiForWindow(panel).max(96) as f32 / 96.0;
        let (_, origin_x) = TAIL.get();
        POINT {
            x: r.right - snapshot::tail_base_from_right_px(s) + origin_x,
            y: r.bottom - 1,
        }
    }
}

fn move_tail(panel: HWND, show: Option<bool>) {
    let (t, _) = TAIL.get();
    if t == 0 {
        return;
    }
    let tail = HWND(t as *mut _);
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

fn run_action(hwnd: HWND, a: Action) {
    unsafe {
        match a {
            Action::None => {}
            Action::Close => {
                let _ = DestroyWindow(hwnd);
            }
            Action::Focus(h) => {
                let _ = SetFocus(Some(h));
            }
            Action::OpenLink(url) => {
                let text = HSTRING::from(format!("Open this link in your browser?\n\n{url}"));
                let r = MessageBoxW(
                    Some(hwnd),
                    &text,
                    w!("Little Guy"),
                    MB_OKCANCEL | MB_ICONQUESTION,
                );
                if r == IDOK && is_web(&url) {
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

unsafe extern "system" fn def_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Stateless messages first: these can arrive while the state is borrowed.
        match msg {
            WM_NCCALCSIZE => return LRESULT(0), // the whole window is client area
            WM_NCACTIVATE => return DefWindowProcW(hwnd, msg, wp, LPARAM(-1)),
            WM_ERASEBKGND => return LRESULT(1),
            WM_NCHITTEST => {
                let (x, y) = lparam_pt(lp);
                let mut p = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut p);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let s = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let (dx, dy) = (p.x as f32 / s, p.y as f32 / s);
                let g = gfx::geo(rc.right as f32 / s, rc.bottom as f32 / s, gfx::PILL_MIN_H);
                if dy < gfx::HEADER_H
                    && !gfx::contains(&g.gear, dx, dy)
                    && !gfx::contains(&g.close, dx, dy)
                {
                    return LRESULT(HTCAPTION as isize);
                }
                return LRESULT(HTCLIENT as isize);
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
            WM_ACTIVATE if loword(wp.0) != WA_INACTIVE => {
                if let Ok(e) = GetDlgItem(Some(hwnd), ID_EDIT) {
                    let _ = SetFocus(Some(e));
                }
                return LRESULT(0);
            }
            _ => {}
        }
        let r = APP.with(|a| match a.try_borrow_mut() {
            Ok(mut g) => g.as_mut().and_then(|app| app.handle(msg, wp, lp)),
            Err(_) => None,
        });
        match r {
            Some((v, action)) => {
                run_action(hwnd, action);
                LRESULT(v)
            }
            None => {
                if msg == WM_DESTROY {
                    PostQuitMessage(0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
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
                if !(x >= r.left && x < r.right && y >= r.top && y < r.bottom) {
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
                        let mut hint = wide("Message Little Guy\u{2026}");
                        hint.pop();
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

/// `--capture`: copy the real composited panel (DWM corners, shadow, tail) from
/// the screen into a PNG. A plain backdrop window sits behind it.
fn capture(panel: HWND, _backdrop: HWND, dpi: u32, path: &str) -> Result<()> {
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(panel, &mut r)?;
        let m = (28 * dpi / 96) as i32;
        let (x, y) = (r.left - m, r.top - m);
        let (w, h) = (
            r.right - r.left + 2 * m,
            r.bottom - r.top + (tail::HEIGHT * dpi as f32 / 96.0) as i32 + 2 * m,
        );
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let _ = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        SelectObject(mem, old);
        let wic = snapshot::wic()?;
        let wb = wic.CreateBitmapFromHBITMAP(bmp, HPALETTE::default(), WICBitmapIgnoreAlpha)?;
        let res = snapshot::save_png(&wic, &wb.cast()?, path);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        res
    }
}
