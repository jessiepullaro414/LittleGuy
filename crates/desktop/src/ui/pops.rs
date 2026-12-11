//! "+1"s that float up as XP is earned, like in an old game: one for each
//! point (or one for a few, when there are many), from the chat's XP circle,
//! or from the character's head while the chat is closed. The circle counts
//! up with them. With reduced motion one "+5" shows, and stays put.
//!
//! They are drawn in a small click-through window of their own, so they can
//! rise past the chat's edge. It exists only while something floats; the
//! timer stops with it.

use super::{bubble, chat};
use crate::surface::Surface;
use std::cell::{Cell, RefCell};
use std::time::Instant;
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("LittleGuyPops");
const TIMER: usize = 1;
const TICK_MS: u32 = 33;

/// The picture, in art pixels, and how big one is in DIP. They are born at
/// the middle of its bottom edge.
const W: i32 = 76;
const H: i32 = 52;
const PIXEL_DIP: f32 = 2.0;

/// The most that float for one award; more XP than that comes in bigger steps.
const MOST: u64 = 30;
/// They all set off within about this long.
const SPREAD_MS: u64 = 1300;
const LIFE_MS: u64 = 850;
const LEVEL_LIFE_MS: u64 = 1900;
/// How long one that doesn't move stays.
const STILL_MS: u64 = 1600;
/// How far one rises.
const RISE: f32 = 38.0;
/// Where each sets off, left or right of the middle, in turn.
const SIDE: [i32; 8] = [0, -11, 9, -5, 13, -14, 4, -8];

const GOLD: [u8; 3] = [0xff, 0xd4, 0x47];
/// With a cheat code.
const RAINBOW: [[u8; 3]; 6] = [
    [0xff, 0x5c, 0x5c],
    [0xff, 0xa0, 0x3c],
    [0xff, 0xe0, 0x4a],
    [0x6e, 0xe0, 0x6a],
    [0x5c, 0xb8, 0xff],
    [0xc9, 0x8a, 0xff],
];
const WHITE: [u8; 3] = [0xff, 0xfa, 0xf0];
const EDGE: [u8; 3] = [0x1e, 0x1b, 0x24];

struct Pop {
    text: String,
    born: u64,
    side: i32,
    level_up: bool,
    color: [u8; 3],
}

impl Pop {
    fn life(&self) -> u64 {
        if self.level_up {
            LEVEL_LIFE_MS
        } else {
            LIFE_MS
        }
    }
}

/// What floats when: no window, no clock of its own.
#[derive(Default)]
struct Show {
    /// The XP counted up to so far, and to count up to.
    shown: u64,
    target: u64,
    /// XP each, and the time between them.
    step: u64,
    gap: u64,
    /// When the next one sets off (ms since the start).
    next: u64,
    sent: usize,
    pops: Vec<Pop>,
    /// For reduced motion: all of it at once, in one that stays in place.
    still: bool,
}

impl Show {
    fn new(from: u64, to: u64, still: bool) -> Self {
        let mut s = Show {
            shown: from,
            still,
            ..Default::default()
        };
        s.aim(to);
        s
    }

    /// Count up to `to`, at a pace that gets there soon.
    fn aim(&mut self, to: u64) {
        if to <= self.target {
            return;
        }
        self.target = to;
        let left = to.saturating_sub(self.shown).max(1);
        self.step = if self.still {
            left
        } else {
            left.div_ceil(MOST)
        };
        // A few take their time; many come in a stream.
        self.gap = (SPREAD_MS / left.div_ceil(self.step)).clamp(30, 150);
    }

    /// Send off what is due at `now`; whether the count changed.
    fn tick(&mut self, now: u64) -> bool {
        let still = self.still;
        let life = |p: &Pop| if still { STILL_MS } else { p.life() };
        self.pops.retain(|p| now < p.born + life(p));
        if self.shown >= self.target || now < self.next {
            return false;
        }
        let step = self.step.clamp(1, self.target - self.shown);
        let was = littleguy_rewards::level_for(self.shown);
        self.shown += step;
        let side = if still {
            // They would all be in the same place.
            self.pops.clear();
            0
        } else {
            SIDE[self.sent % SIDE.len()]
        };
        let color = match RAINBOW_ON.get() {
            true => RAINBOW[self.sent % RAINBOW.len()],
            false => GOLD,
        };
        self.sent += 1;
        self.pops.push(Pop {
            text: format!("+{step}"),
            born: now,
            side,
            level_up: false,
            color,
        });
        if littleguy_rewards::level_for(self.shown) > was {
            self.pops.push(Pop {
                text: "LEVEL UP!".into(),
                born: now,
                side: 0,
                level_up: true,
                color: GOLD,
            });
        }
        self.next = now + self.gap;
        true
    }

    fn done(&self) -> bool {
        self.shown >= self.target && self.pops.is_empty()
    }

    /// Straight RGBA, `W` x `H`.
    fn draw(&self, now: u64) -> Vec<u8> {
        let mut px = vec![0u8; (W * H * 4) as usize];
        // The level-up last: on top.
        for up in [false, true] {
            for p in self.pops.iter().filter(|p| p.level_up == up) {
                let t = (now.saturating_sub(p.born) as f32 / p.life() as f32).min(1.0);
                // Fast, then slower, in whole pixels.
                let y = match self.still {
                    true if up => H - 22,
                    true => H - 11,
                    false => H - 9 - (RISE * (1.0 - (1.0 - t) * (1.0 - t))) as i32,
                };
                let x = (W - text_w(&p.text)) / 2 + p.side;
                let alpha = match t {
                    _ if self.still => 255,
                    t if t < 0.6 => 255,
                    t if t < 0.8 => 170,
                    _ => 85,
                };
                if up {
                    // The "+1"s pass behind it.
                    for py in (y - 1).max(0)..(y + 8).min(H) {
                        for px_x in (x - 1).max(0)..(x + text_w(&p.text) + 1).min(W) {
                            px[((py * W + px_x) * 4 + 3) as usize] = 0;
                        }
                    }
                }
                // A level-up twinkles.
                let twinkle = up && !self.still && (now / 120) % 2 == 1;
                let color = if twinkle { WHITE } else { p.color };
                draw_text(&mut px, &p.text, x, y, color, alpha);
            }
        }
        px
    }
}

// ---- pixel letters -------------------------------------------------------------

/// Seven rows of five, a bit a pixel.
fn glyph(c: char) -> [u8; 7] {
    match c {
        '+' => [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0, 0b00100],
        _ => [0; 7],
    }
}

fn text_w(s: &str) -> i32 {
    s.chars().count() as i32 * 6 - 1
}

/// `s` with its top left at (`x`, `y`), outlined.
fn draw_text(px: &mut [u8], s: &str, x: i32, y: i32, color: [u8; 3], alpha: u8) {
    let lit = |lx: i32, ly: i32| {
        if lx < 0 || !(0..7).contains(&ly) {
            return false;
        }
        let (i, col) = (lx / 6, lx % 6);
        let c = s.chars().nth(i as usize).unwrap_or(' ');
        col < 5 && glyph(c)[ly as usize] >> (4 - col) & 1 == 1
    };
    for ly in -1..8 {
        for lx in -1..=text_w(s) {
            let (px_x, px_y) = (x + lx, y + ly);
            if !(0..W).contains(&px_x) || !(0..H).contains(&px_y) {
                continue;
            }
            let rgb = if lit(lx, ly) {
                color
            } else if (-1..=1).any(|a| (-1..=1).any(|b| lit(lx + a, ly + b))) {
                EDGE
            } else {
                continue;
            };
            let i = ((px_y * W + px_x) * 4) as usize;
            px[i..i + 3].copy_from_slice(&rgb);
            px[i + 3] = alpha;
        }
    }
}

// ---- the window ----------------------------------------------------------------

/// Where they rise from.
#[derive(Clone, Copy)]
pub struct Anchor {
    /// The window they belong to: they follow it, and go when it does.
    pub owner: HWND,
    /// On the screen.
    pub at: POINT,
    pub dpi: u32,
    pub topmost: bool,
    /// Reduced motion: shown, but nothing moves.
    pub still: bool,
}

struct Run {
    hwnd: HWND,
    owner: HWND,
    /// The window's top left from its owner's.
    off: (i32, i32),
    scale: u32,
    start: Instant,
    show: Show,
    surface: Surface,
}

thread_local! {
    static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
    /// The XP the chat's circle shows, once known.
    static SHOWN: Cell<Option<u64>> = const { Cell::new(None) };
    static RAINBOW_ON: Cell<bool> = const { Cell::new(false) };
}

/// Every colour, rather than gold.
pub fn set_rainbow(on: bool) {
    RAINBOW_ON.set(on);
}

/// The chat's circle for a total of `xp`.
fn level(xp: u64, gained: u64) -> bubble::Level {
    let l = littleguy_rewards::level_for(xp);
    let base = littleguy_rewards::xp_for_level(l);
    let span = littleguy_rewards::xp_for_level(l + 1).saturating_sub(base);
    bubble::Level {
        level: l,
        have: (xp - base).min(span),
        span,
        gained,
    }
}

/// The user now has `total` XP. With an `anchor`, count up to it with "+1"s;
/// without one (or at first) just show it.
pub fn set_xp(total: u64, anchor: Option<Anchor>) {
    let running = RUN.with(|r| {
        let Ok(mut r) = r.try_borrow_mut() else {
            return false;
        };
        let Some(run) = r.as_mut() else { return false };
        run.show.aim(total);
        true
    });
    if running {
        return;
    }
    let was = SHOWN.get();
    let gained = total.saturating_sub(was.unwrap_or(total));
    if let (Some(was), Some(a), true) = (was, anchor, gained > 0) {
        match start(was, total, a) {
            Ok(()) => return,
            Err(e) => tracing::warn!(error = %e, "could not show the XP"),
        }
    }
    SHOWN.set(Some(total));
    chat::set_level(level(total, gained));
}

fn start(from: u64, to: u64, a: Anchor) -> Result<()> {
    let hwnd = unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(pops_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Fails when it already is, which is fine.
        RegisterClassExW(&wc);
        let mut ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        if a.topmost {
            ex |= WS_EX_TOPMOST;
        }
        CreateWindowExW(
            ex,
            CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            Some(a.owner),
            None,
            Some(instance),
            None,
        )?
    };
    let scale = (PIXEL_DIP * a.dpi.max(96) as f32 / 96.0).round() as u32;
    let (w, h) = (W * scale as i32, H * scale as i32);
    // On the screen all the way up: at its top they rise to the anchor, not
    // from it.
    let top = screen_top(a.at);
    let (x, y) = (a.at.x - w / 2, (a.at.y - h).max(top));
    let mut rc = RECT::default();
    unsafe {
        let _ = GetWindowRect(a.owner, &mut rc);
    }
    let run = Run {
        hwnd,
        owner: a.owner,
        off: (x - rc.left, y - rc.top),
        scale,
        start: Instant::now(),
        show: Show::new(from, to, a.still),
        surface: Surface::new(),
    };
    RUN.with(|r| *r.borrow_mut() = Some(run));
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER, TICK_MS, None);
    }
    tick();
    Ok(())
}

fn screen_top(p: POINT) -> i32 {
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let m = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(m, &mut mi);
    }
    mi.rcMonitor.top
}

fn tick() {
    // What to do once the borrow is released: the circle, and the window to
    // close.
    let (xp, close) = RUN.with(|r| {
        let Ok(mut r) = r.try_borrow_mut() else {
            return (None, None);
        };
        let Some(run) = r.as_mut() else {
            return (None, None);
        };
        let now = run.start.elapsed().as_millis() as u64;
        let mut changed = run.show.tick(now);
        let gone = !unsafe { IsWindowVisible(run.owner) }.as_bool();
        if gone || run.show.done() {
            changed |= run.show.shown != run.show.target;
            let xp = run.show.target;
            SHOWN.set(Some(xp));
            let hwnd = run.hwnd;
            *r = None;
            return (changed.then_some(xp), Some(hwnd));
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(run.owner, &mut rc);
        }
        let px = run.show.draw(now);
        let (x, y) = (rc.left + run.off.0, rc.top + run.off.1);
        let (w, h) = (W as u32, H as u32);
        if let Err(e) = run
            .surface
            .present(run.hwnd, &px, w, h, run.scale, false, x, y)
        {
            tracing::debug!(error = %e, "the XP was not drawn");
        }
        (changed.then_some(run.show.shown), None)
    });
    if let Some(xp) = xp {
        chat::set_level(level(xp, 0));
    }
    if let Some(hwnd) = close {
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER);
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn pops_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            tick();
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // Its owner went first.
            RUN.with(|r| {
                if let Ok(mut r) = r.try_borrow_mut() {
                    if r.as_ref().is_some_and(|run| run.hwnd == hwnd) {
                        *r = None;
                    }
                }
            });
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a show to its end; how many floated, the texts, and how long it took.
    fn play(from: u64, to: u64) -> (Vec<String>, u64) {
        let mut s = Show::new(from, to, false);
        let (mut seen, mut now, mut sent) = (Vec::new(), 0, 0);
        while !s.done() {
            s.tick(now);
            let new = s.pops.iter().filter(|p| p.born == now);
            seen.extend(new.map(|p| p.text.clone()));
            assert!(s.sent >= sent);
            sent = s.sent;
            now += u64::from(TICK_MS);
            assert!(now < 10_000, "it ends");
        }
        assert_eq!(s.shown, to);
        (seen, now)
    }

    #[test]
    fn one_for_each_point() {
        let (seen, ms) = play(0, 1);
        assert_eq!(seen, ["+1"]);
        assert!(ms < 1000);
        let (seen, _) = play(0, 20);
        assert_eq!(seen, vec!["+1"; 20]);
        // A hundred come in bigger steps, adding up to all of it.
        let (seen, ms) = play(400, 500);
        let points = seen.iter().filter_map(|s| s.strip_prefix("+"));
        let sum: u64 = points.map(|s| s.parse::<u64>().unwrap()).sum();
        assert_eq!(sum, 100);
        assert!(seen.len() <= 31 && ms < 4500, "{} in {ms} ms", seen.len());
        assert!(play(0, 0).0.is_empty());
    }

    #[test]
    fn a_new_level_says_so_once() {
        let (seen, _) = play(45, 55);
        assert_eq!(seen.iter().filter(|s| *s == "LEVEL UP!").count(), 1);
        let l = level(49, 0);
        assert_eq!((l.level, l.have, l.span), (1, 49, 50));
        let l = level(50, 0);
        assert_eq!((l.level, l.have, l.span), (2, 0, 75));
        // The last level has nowhere further to go.
        let l = level(u64::MAX, 0);
        assert_eq!((l.level, l.span), (99, 0));
        assert_eq!(l.part(), 1.0);
    }

    #[test]
    fn reduced_motion_shows_one_that_stays_put() {
        let mut s = Show::new(45, 55, true);
        assert!(s.tick(0));
        assert_eq!(s.shown, 55);
        let texts: Vec<_> = s.pops.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["+10", "LEVEL UP!"]);
        let first = s.draw(0);
        assert!(first.chunks(4).any(|p| p[3] > 0));
        for now in (0..STILL_MS).step_by(40) {
            s.tick(now);
            assert!(s.draw(now) == first, "moved at {now}");
        }
        // More takes its place.
        s.aim(57);
        s.tick(STILL_MS - 1);
        assert_eq!((s.pops.len(), s.pops[0].text.as_str()), (1, "+2"));
        s.tick(2 * STILL_MS);
        assert!(s.done());
    }

    #[test]
    fn more_xp_while_it_runs_is_counted_too() {
        let mut s = Show::new(0, 2, false);
        s.tick(0);
        s.aim(5);
        let mut now = 0;
        while !s.done() {
            now += 33;
            s.tick(now);
        }
        assert_eq!((s.shown, s.sent), (5, 5));
    }

    #[test]
    fn everything_drawn_fits() {
        // Even the widest texts, and every side: nothing is cut off.
        let mut s = Show::new(0, 0, false);
        for side in SIDE {
            s.pops = vec![Pop {
                text: "+88".into(),
                born: 0,
                side,
                level_up: false,
                color: GOLD,
            }];
            let lit = |px: &[u8]| px.chunks(4).filter(|p| p[..3] == GOLD && p[3] > 0).count();
            let whole = lit(&s.draw(0));
            for now in (0..LIFE_MS).step_by(40) {
                assert_eq!(lit(&s.draw(now)), whole, "side {side} at {now}");
            }
        }
        assert!(text_w("LEVEL UP!") + 2 <= W);
        for c in "+0123456789LEVUP!".chars() {
            assert_ne!(glyph(c), [0; 7], "{c}");
        }
    }

    /// A strip of moments, to look at: `LG_PAINT_DIR=dir cargo test -p
    /// little-guy moments -- --ignored`
    #[test]
    #[ignore = "writes a picture"]
    fn moments() {
        let Ok(dir) = std::env::var("LG_PAINT_DIR") else {
            return;
        };
        let (n, k) = (8u64, 3u32);
        let (w, h) = (W as u32 * k, H as u32 * k);
        let mut img = image::RgbImage::from_pixel(w * 4, h * 2, image::Rgb([0x9f, 0xb3, 0xc8]));
        let mut s = Show::new(40, 60, false);
        let mut now = 0;
        for i in 0..n {
            while now < 100 + i * 260 {
                s.tick(now);
                now += u64::from(TICK_MS);
            }
            let px = s.draw(now);
            let (cx, cy) = ((i as u32 % 4) * w, (i as u32 / 4) * h);
            for y in 0..h {
                for x in 0..w {
                    let p = ((y / k * W as u32 + x / k) * 4) as usize;
                    let a = u32::from(px[p + 3]);
                    let out = img.get_pixel_mut(cx + x, cy + y);
                    for c in 0..3 {
                        let over = u32::from(px[p + c]) * a + u32::from(out.0[c]) * (255 - a);
                        out.0[c] = (over / 255) as u8;
                    }
                }
            }
        }
        img.save(std::path::Path::new(&dir).join("xp.png")).unwrap();
    }

    /// The real thing, over a real window:
    /// `cargo test -p little-guy xp_floats -- --ignored`
    #[test]
    #[ignore = "opens a real window"]
    fn xp_floats_and_goes_away() {
        use crate::ui::settings::paint_test::{alone, pump};
        let _turn = alone();
        let owner = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                300,
                300,
                200,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let anchor = || Anchor {
            owner,
            at: POINT { x: 400, y: 320 },
            dpi: 96,
            topmost: false,
            still: false,
        };
        unsafe {
            let _ = ShowWindow(owner, SW_SHOWNOACTIVATE);
        }
        let running = || RUN.with(|r| r.borrow().as_ref().map(|r| r.hwnd));
        let wait = |ms: u64| {
            let end = Instant::now() + std::time::Duration::from_millis(ms);
            while Instant::now() < end {
                pump();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        // The first total is only shown.
        set_xp(40, Some(anchor()));
        assert!(running().is_none() && SHOWN.get() == Some(40));
        set_xp(45, Some(anchor()));
        let h = running().expect("floating");
        let mut rc = RECT::default();
        unsafe {
            assert!(IsWindowVisible(h).as_bool());
            let _ = GetWindowRect(h, &mut rc);
        }
        assert_eq!((rc.left, rc.bottom), (400 - W, 320));
        assert_eq!((rc.right - rc.left, rc.bottom - rc.top), (2 * W, 2 * H));
        // More while it runs; it follows its owner.
        set_xp(60, Some(anchor()));
        unsafe {
            let _ = SetWindowPos(
                owner,
                None,
                350,
                300,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        wait(400);
        unsafe {
            let _ = GetWindowRect(h, &mut rc);
        }
        assert_eq!(rc.left, 450 - W);
        wait(6000);
        assert!(running().is_none() && SHOWN.get() == Some(60));
        assert!(!unsafe { IsWindow(Some(h)) }.as_bool(), "gone");
        // With its owner hidden, the count just finishes.
        set_xp(70, Some(anchor()));
        unsafe {
            let _ = ShowWindow(owner, SW_HIDE);
        }
        wait(200);
        assert!(running().is_none() && SHOWN.get() == Some(70));
        unsafe {
            let _ = DestroyWindow(owner);
        }
    }
}
