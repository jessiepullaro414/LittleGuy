//! Little Guy chat panel prototype: eframe/egui (glow), transparent borderless window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The shared file is not ours to edit, so its one clippy nit is silenced here.
#[allow(clippy::write_with_newline)]
#[path = "../../common/bench.rs"]
mod bench;
mod md;
mod ui;
mod win;

use eframe::egui;
use md::{Block, Span};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SAMPLE: &str = include_str!("../../sample.md");
const WIN_W: f32 = 420.0;
const WIN_H: f32 = 560.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    User,
    Assistant,
}

pub struct Msg {
    pub role: Role,
    pub text: String,
    pub blocks: Vec<Block>,
}

impl Msg {
    fn new(role: Role, text: String) -> Self {
        let blocks = match role {
            Role::Assistant => md::parse(&text),
            // User text is never parsed as Markdown.
            Role::User => vec![Block::Para(vec![Span::plain(&text)])],
        };
        Msg { role, text, blocks }
    }
}

enum Ev {
    Chunk(String),
    Done,
}

struct Stream {
    rx: Receiver<Ev>,
    stop: Arc<AtomicBool>,
    msg: usize,
}

enum BenchPhase {
    WaitFrame,
    IdleBefore(Instant),
    Streaming,
    IdleAfter(Instant),
    Done,
}

struct BenchSt {
    b: bench::Bench,
    out: String,
    phase: BenchPhase,
}

struct SnapSt {
    base: String,
    step: u32,
    wait: u32,
    saved: Arc<AtomicBool>,
}

struct Args {
    bench: Option<String>,
    snapshot: Option<String>,
    dark: Option<bool>,
    demo_modal: bool,
    no_icon_font: bool,
    one_shot_menu: bool,
}

fn parse_args() -> Args {
    let mut a = Args {
        bench: None,
        snapshot: None,
        dark: None,
        demo_modal: false,
        no_icon_font: false,
        one_shot_menu: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--bench" => a.bench = it.next(),
            "--snapshot" => a.snapshot = it.next(),
            "--dark" => a.dark = Some(true),
            "--light" => a.dark = Some(false),
            "--demo-modal" => a.demo_modal = true,
            "--no-icon-font" => a.no_icon_font = true,
            "--demo-menu" => a.one_shot_menu = true,
            _ => {}
        }
    }
    a
}

pub struct App {
    pub th: ui::Theme,
    pub msgs: Vec<Msg>,
    pub input: String,
    pub pill_h: f32,
    stream: Option<Stream>,
    final_text: String,
    started: bool,
    frames: u32,
    pub copied: Option<(u64, Instant)>,
    pub link: Option<String>,
    pub menu: Option<(usize, egui::Pos2)>,
    pub to_bottom: bool,
    pub force_off: Option<f32>,
    bench: Option<BenchSt>,
    snap: Option<SnapSt>,
    placed: bool,
    focus_input: bool,
    demo_menu: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, args: &Args, bench: Option<bench::Bench>) -> Self {
        let dark = args.dark.unwrap_or_else(win::apps_use_dark);
        let (icons, semibold) = ui::setup(&cc.egui_ctx, dark, !args.no_icon_font);
        let mut th = ui::Theme::new(dark);
        th.icons = icons;
        th.semibold = semibold;

        let sample = SAMPLE.replace("\r\n", "\n");
        let mut msgs = Vec::new();
        for part in sample.split("\n--- ").map(|p| p.trim_start_matches("--- ")) {
            let Some((head, body)) = part.split_once('\n') else {
                continue;
            };
            let role = match head.trim() {
                "user" => Role::User,
                "assistant" => Role::Assistant,
                _ => continue,
            };
            msgs.push(Msg::new(role, body.trim_end().to_string()));
        }
        // The last assistant message is streamed in after the window is shown.
        let final_text = match msgs.last() {
            Some(m) if m.role == Role::Assistant => msgs.pop().map(|m| m.text).unwrap_or_default(),
            _ => String::new(),
        };

        App {
            th,
            msgs,
            input: String::new(),
            pill_h: 44.0,
            stream: None,
            final_text,
            started: false,
            frames: 0,
            copied: None,
            link: args
                .demo_modal
                .then(|| "https://example.invalid/docs/retry".to_string()),
            menu: None,
            to_bottom: false,
            force_off: None,
            bench: bench.zip(args.bench.clone()).map(|(b, out)| BenchSt {
                b,
                out,
                phase: BenchPhase::WaitFrame,
            }),
            snap: args.snapshot.clone().map(|base| SnapSt {
                base,
                step: 0,
                wait: 0,
                saved: Arc::new(AtomicBool::new(false)),
            }),
            placed: false,
            focus_input: true,
            demo_menu: args.one_shot_menu,
        }
    }

    pub fn take_focus(&mut self) -> bool {
        std::mem::take(&mut self.focus_input)
    }

    pub fn streaming(&self) -> bool {
        self.stream.is_some()
    }

    /// Chunks of at most 6 chars on char boundaries, one every 15 ms from a worker thread.
    fn start_stream(&mut self, ctx: &egui::Context) {
        self.msgs.push(Msg::new(Role::Assistant, String::new()));
        self.to_bottom = true;
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, ctx2, text) = (stop.clone(), ctx.clone(), self.final_text.clone());
        std::thread::spawn(move || {
            let mut chunk = String::new();
            let mut n = 0;
            let send = |c: String| -> bool {
                std::thread::sleep(Duration::from_millis(15));
                if stop2.load(Ordering::Relaxed) || tx.send(Ev::Chunk(c)).is_err() {
                    return false;
                }
                ctx2.request_repaint();
                true
            };
            for ch in text.chars() {
                chunk.push(ch);
                n += 1;
                if n == 6 {
                    n = 0;
                    if !send(std::mem::take(&mut chunk)) {
                        return;
                    }
                }
            }
            if !chunk.is_empty() && !send(chunk) {
                return;
            }
            let _ = tx.send(Ev::Done);
            ctx2.request_repaint();
        });
        self.stream = Some(Stream {
            rx,
            stop,
            msg: self.msgs.len() - 1,
        });
    }

    pub fn stop_stream(&mut self) {
        if let Some(s) = self.stream.take() {
            s.stop.store(true, Ordering::Relaxed);
            // `rx` is dropped here: anything still in flight is ignored.
        }
    }

    /// Returns true when the stream finished during this call.
    fn poll_stream(&mut self) -> bool {
        let Some(s) = &self.stream else { return false };
        let mut changed = false;
        let mut done = false;
        let idx = s.msg;
        while let Ok(ev) = s.rx.try_recv() {
            match ev {
                Ev::Chunk(c) => {
                    self.msgs[idx].text.push_str(&c);
                    changed = true;
                }
                Ev::Done => done = true,
            }
        }
        if changed {
            let m = &mut self.msgs[idx];
            m.blocks = md::parse(&m.text);
        }
        if done {
            self.stream = None;
        }
        done
    }

    pub fn send_input(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.input.clear();
        self.msgs.push(Msg::new(Role::User, text));
        self.msgs
            .push(Msg::new(Role::Assistant, "(prototype: no model)".into()));
        self.to_bottom = true;
    }

    pub fn gear(&mut self) {
        self.msgs.push(Msg::new(
            Role::Assistant,
            "(settings window comes next)".into(),
        ));
        self.to_bottom = true;
    }

    fn place_window(&mut self, ctx: &egui::Context) {
        self.placed = true;
        if let Some((wa, _)) = win::work_area() {
            let ppp = ctx.pixels_per_point();
            let x = wa[2] as f32 / ppp - WIN_W - 4.0;
            let y = wa[3] as f32 / ppp - WIN_H - 4.0;
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x, y)));
        }
    }

    /// Bench + snapshot state machines. Wake-ups are one-shot timers, never a loop.
    fn drive(&mut self, ctx: &egui::Context, stream_done: bool) {
        let mut start = false;
        if let Some(bs) = &mut self.bench {
            match bs.phase {
                BenchPhase::WaitFrame => {
                    if self.frames >= 2 {
                        bs.b.mark("ready");
                        bs.phase = BenchPhase::IdleBefore(Instant::now());
                        ctx.request_repaint_after(Duration::from_millis(1000));
                    } else {
                        ctx.request_repaint();
                    }
                }
                BenchPhase::IdleBefore(t) => {
                    let left = Duration::from_millis(1000).saturating_sub(t.elapsed());
                    if left.is_zero() {
                        bs.b.mark("idle_before");
                        bs.phase = BenchPhase::Streaming;
                        start = true;
                    } else {
                        ctx.request_repaint_after(left);
                    }
                }
                BenchPhase::Streaming => {
                    if stream_done {
                        bs.b.mark("streamed");
                        bs.phase = BenchPhase::IdleAfter(Instant::now());
                        ctx.request_repaint_after(Duration::from_millis(10_000));
                    }
                }
                BenchPhase::Done => {}
                BenchPhase::IdleAfter(t) => {
                    let left = Duration::from_millis(10_000).saturating_sub(t.elapsed());
                    if left.is_zero() {
                        bs.b.mark("idle_after");
                        let _ = bs.b.write(&bs.out);
                        bs.phase = BenchPhase::Done;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        ctx.request_repaint_after(left);
                    }
                }
            }
        } else if self.frames >= 2 && !self.started {
            start = true;
        }
        if start && !self.started {
            self.started = true;
            self.start_stream(ctx);
        }
        self.drive_snapshot(ctx, stream_done);
    }

    fn drive_snapshot(&mut self, ctx: &egui::Context, stream_done: bool) {
        let Some(sn) = &mut self.snap else { return };
        // step 0: wait for the stream; then per shot: odd = settle, even = wait for the PNG.
        const SHOTS: [(&str, Option<f32>); 3] =
            [("top", Some(0.0)), ("mid", Some(560.0)), ("bottom", None)];
        if sn.step == 0 {
            if stream_done {
                sn.step = 1;
                sn.wait = 4;
            }
        } else if sn.step % 2 == 1 {
            let (name, off) = SHOTS[(sn.step as usize - 1) / 2];
            self.force_off = off;
            self.to_bottom = off.is_none();
            if sn.wait == 0 {
                let path = format!("{}-{}.png", sn.base.trim_end_matches(".png"), name);
                let saved = sn.saved.clone();
                saved.store(false, Ordering::SeqCst);
                let ctx2 = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |img| {
                        save_png(&path, &img);
                        saved.store(true, Ordering::SeqCst);
                        ctx2.request_repaint();
                    }),
                ));
                sn.step += 1;
            } else {
                sn.wait -= 1;
            }
        } else if sn.saved.load(Ordering::SeqCst) {
            if sn.step as usize / 2 >= SHOTS.len() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                sn.step += 1;
                sn.wait = 4;
            }
        }
        if self.snap.as_ref().is_some_and(|s| s.step > 0) || self.started {
            ctx.request_repaint();
        }
    }
}

/// Composite over a neutral desktop-ish backdrop so shadow and transparency are visible.
fn save_png(path: &str, img: &egui::ColorImage) {
    let bg = [0xC9u32, 0xD3, 0xDF];
    let mut buf = Vec::with_capacity(img.pixels().len() * 4);
    for p in img.pixels() {
        let [r, g, b, a] = p.to_array();
        let inv = 255 - a as u32;
        buf.push((r as u32 + bg[0] * inv / 255).min(255) as u8);
        buf.push((g as u32 + bg[1] * inv / 255).min(255) as u8);
        buf.push((b as u32 + bg[2] * inv / 255).min(255) as u8);
        buf.push(255);
    }
    let _ = image::save_buffer(
        path,
        &buf,
        img.width() as u32,
        img.height() as u32,
        image::ColorType::Rgba8,
    );
}

impl eframe::App for App {
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frames += 1;
        if !self.placed && self.frames == 1 {
            self.place_window(&ctx);
        }
        let done = self.poll_stream();
        ui::panel(self, ui);
        if self.demo_menu && self.frames == 3 {
            self.menu = Some((1, egui::pos2(200.0, 200.0)));
        }
        self.drive(&ctx, done);
    }
}

fn main() -> eframe::Result {
    let b = bench::Bench::start();
    let args = parse_args();
    win::set_dpi_aware();

    let mut vp = egui::ViewportBuilder::default()
        .with_title("Little Guy (prototype: egui)")
        .with_inner_size([WIN_W, WIN_H])
        .with_transparent(true)
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top();
    if let Some((wa, scale)) = win::work_area() {
        vp = vp.with_position([
            wa[2] as f32 / scale - WIN_W - 4.0,
            wa[3] as f32 / scale - WIN_H - 4.0,
        ]);
    }
    let opts = eframe::NativeOptions {
        viewport: vp,
        renderer: eframe::Renderer::Glow,
        multisampling: 0,
        depth_buffer: 0,
        ..Default::default()
    };
    eframe::run_native(
        "Little Guy (prototype: egui)",
        opts,
        Box::new(move |cc| Ok(Box::new(App::new(cc, &args, Some(b))))),
    )
}
