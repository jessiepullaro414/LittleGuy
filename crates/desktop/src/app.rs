//! The desktop companion: sprite window, chat panel, tray, and the glue between
//! Win32 messages and the character crate's player and behaviour engine.
//!
//! Everything here runs on the UI thread. App state lives in a thread-local
//! `RefCell`; window procedures borrow it with `try_borrow_mut`, so a message
//! sent re-entrantly while a borrow is held (e.g. by `SetWindowPos`) goes to
//! `DefWindowProcW` instead of panicking. Modal loops (the tray menu) run with
//! nothing borrowed.

use crate::geometry::{self, Corner, Rect};
use crate::monitor;
use crate::surface::Surface;
use crate::tray::{self, MenuState, Tray};
use crate::ui::{chat, settings, tail};
use crate::win::{wide, LOWORD};
use littleguy_agent::{
    build_request, AgentError, AgentEvent, AgentHandle, ChatJob, ConnectionReport, Delta, JobId,
    Role, Turn, SYSTEM_POLICY,
};
use littleguy_character::{
    AnimationName, AnimationPlayer, Behavior, BehaviorConfig, CharacterPack, Input, Output,
};
use littleguy_core::config::{model_credential_ref, ModelProfile};
use littleguy_core::instructions::{self, InstructionsCache};
use littleguy_core::{credentials, AppConfig, AppPaths, Secret, UserText, GENERAL_WORKSPACE};
use littleguy_store::Store;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, ShellExecuteW, QUNS_BUSY, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const SPRITE_CLASS: PCWSTR = w!("LittleGuySprite");
const WM_TRAY: u32 = WM_APP + 1;
const WM_FOREGROUND_CHANGED: u32 = WM_APP + 2;
const WM_SHOW_EXISTING: u32 = WM_APP + 3;
/// Re-anchor the chat bubble to the sprite (posted by the bubble on a DPI change).
const WM_PLACE_CHAT: u32 = WM_APP + 4;
/// The model client has events queued (posted from its worker thread).
const WM_AGENT: u32 = WM_APP + 5;
const TIMER_ANIM: usize = 1;
const TIMER_FULLSCREEN: usize = 2;
/// Retry draining agent events when the app was busy at WM_AGENT time.
const TIMER_AGENT: usize = 3;
/// How long a looping animation previewed from the tray menu plays.
const PREVIEW_MS: u64 = 4000;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}
static SPRITE_HWND: AtomicIsize = AtomicIsize::new(0);

type BoxError = Box<dyn std::error::Error>;

struct Drag {
    cursor_start: POINT,
    /// Where the cursor grabbed the sprite, in frame pixels, so the grab point stays
    /// under the cursor even when the scale changes on a monitor with another DPI.
    grab: (f32, f32),
    moving: bool,
}

struct App {
    cfg: AppConfig,
    paths: AppPaths,
    store: Option<Store>,
    packs: Vec<CharacterPack>,
    current: usize,
    behavior: Behavior,
    player: AnimationPlayer,
    behavior_wake: Option<u64>,
    preview: Option<(AnimationName, u64)>,
    clock: Instant,
    sprite: HWND,
    surface: Surface,
    tray: Tray,
    scale: u32,
    pos: (i32, i32),
    corner: Option<Corner>,
    drag: Option<Drag>,
    hidden_by_user: bool,
    hidden_by_fullscreen: bool,
    quiet: bool,
    reduced_motion: bool,
    /// The model client, started on first use.
    agent: Option<AgentHandle>,
    /// The reply being streamed, if any.
    chat_turn: Option<ChatTurn>,
    /// This session's conversation (kept in memory until workspaces, phase 4).
    history: Vec<Turn>,
    next_turn_id: u64,
    instructions: InstructionsCache,
    told_dropped: bool,
}

struct ChatTurn {
    job: JobId,
    user: String,
    reply: String,
    thinking: bool,
    cut_off: bool,
}

/// What the chat panel should do with a message the user sent.
pub enum Submitted {
    /// Show this reply now (no model, or the message could not be sent).
    Reply(String),
    /// A reply is streaming; show these notes first.
    Streaming { notes: Vec<String> },
}

/// Panel updates from agent events, applied after the app's borrow is released.
enum UiOp {
    Append(String),
    End,
    Reply(String),
    Tested(JobId, Result<ConnectionReport, AgentError>),
}

enum After {
    Nothing,
    TrayMenu,
}

pub fn run() -> Result<(), BoxError> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let Some(_instance) = SingleInstance::acquire() else {
        // Already running: ask that copy to show itself.
        unsafe {
            if let Ok(h) = FindWindowW(SPRITE_CLASS, None) {
                let _ = PostMessageW(Some(h), WM_SHOW_EXISTING, WPARAM(0), LPARAM(0));
            }
        }
        return Ok(());
    };

    let paths = AppPaths::from_env().ok_or("LOCALAPPDATA is not set")?;
    paths.ensure()?;
    let _log_guard = littleguy_core::logging::init(&paths.logs_dir())?;
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "Little Guy starting");

    let cfg = match AppConfig::load(&paths.config_file()) {
        Ok(c) => c,
        Err(e) => {
            // Condensed: a TOML parse error quotes the bad line, which could hold a secret.
            let e = crate::ui::form::condense_config_error(&e.to_string());
            tracing::warn!(error = %e, "config invalid, using defaults");
            message_box(&format!(
                "Your config.toml has a problem, so defaults are used for now:\n\n{e}\n\nOpen Settings to fix it."
            ));
            AppConfig::default()
        }
    };

    let store = match Store::open(&paths.database()) {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::error!(error = %e, "database unavailable");
            None
        }
    };

    let packs = load_packs(&paths);
    if packs.is_empty() {
        message_box("No character packs were found. Put a pack folder (such as walrus) in the packs folder next to little-guy.exe.");
        return Err("no character packs".into());
    }

    let setting = |k: &str| store.as_ref().and_then(|s| s.get_setting(k).ok().flatten());
    let quiet = setting("quiet_mode")
        .map(|v| v == "true")
        .unwrap_or(cfg.app.quiet_mode);
    let reduced_motion = setting("reduced_motion")
        .map(|v| v == "true")
        .unwrap_or(cfg.app.reduced_motion);
    let wanted = setting("character").unwrap_or_else(|| cfg.app.character.clone());
    let current = packs
        .iter()
        .position(|p| p.id() == wanted)
        .or_else(|| packs.iter().position(|p| p.id() == "walrus"))
        .unwrap_or(0);

    let instance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
    register_classes(instance)?;
    let sprite = unsafe {
        let mut ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if cfg.app.always_on_top {
            ex |= WS_EX_TOPMOST;
        }
        CreateWindowExW(
            ex,
            SPRITE_CLASS,
            w!("Little Guy"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    SPRITE_HWND.store(sprite.0 as isize, Ordering::Relaxed);
    TASKBAR_CREATED.with(|t| t.set(unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }));

    let clock = Instant::now();
    let behavior_cfg = BehaviorConfig {
        quiet,
        reduced_motion,
        ..BehaviorConfig::default()
    };
    let mut app = App {
        behavior: Behavior::new(behavior_cfg, seed(), 0),
        player: AnimationPlayer::new(AnimationName::Idle, 0),
        behavior_wake: None,
        preview: None,
        clock,
        sprite,
        surface: Surface::new(),
        tray: Tray::new(sprite, WM_TRAY),
        scale: geometry::pixel_scale(unsafe { GetDpiForSystem() }, cfg.app.scale),
        pos: (0, 0),
        corner: None,
        drag: None,
        hidden_by_user: false,
        hidden_by_fullscreen: false,
        quiet,
        reduced_motion,
        cfg,
        paths,
        store,
        packs,
        current,
        agent: None,
        chat_turn: None,
        history: Vec::new(),
        next_turn_id: 1,
        instructions: InstructionsCache::new(),
        told_dropped: false,
    };
    app.set_pack(current, false);
    app.place_initial();
    app.draw();
    app.tray.add();
    app.check_fullscreen();
    unsafe {
        let _ = ShowWindow(sprite, SW_SHOWNOACTIVATE);
    }
    let out = app.behavior.handle(0, Input::Tick);
    app.apply(out, 0);
    app.schedule();
    APP.with(|a| *a.borrow_mut() = Some(app));

    // Re-check for full-screen apps only when the foreground window changes: no polling.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // Tab, Enter and Esc in the settings window.
            if let Some(h) = settings::hwnd() {
                if IsDialogMessageW(h, &msg).as_bool() {
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
    }
    settings::close();
    chat::destroy();
    APP.with(|a| a.borrow_mut().take());
    crate::ui::gfx::release_shared();
    tracing::info!("Little Guy stopped");
    Ok(())
}

fn seed() -> u64 {
    littleguy_core::EventId::random().short()
}

fn register_classes(instance: HINSTANCE) -> Result<(), BoxError> {
    unsafe {
        let cursor = LoadCursorW(None, IDC_HAND).unwrap_or_default();
        let sprite = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(sprite_proc),
            hInstance: instance,
            hCursor: cursor,
            lpszClassName: SPRITE_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&sprite) == 0 {
            return Err("RegisterClassExW failed".into());
        }
    }
    chat::register(instance)?;
    settings::register(instance)?;
    Ok(())
}

/// Bundled packs (next to the exe, or the workspace `packs/` folder in a dev
/// build) first, then user packs. The first pack with a given id wins.
fn load_packs(paths: &AppPaths) -> Vec<CharacterPack> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("LITTLEGUY_PACKS") {
        dirs.push(PathBuf::from(d));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(d) = dir else { break };
            let candidate = d.join("packs");
            if candidate.join("walrus").join("character.toml").is_file() {
                dirs.push(candidate);
                break;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }
    dirs.push(paths.packs_dir());
    let mut packs: Vec<CharacterPack> = Vec::new();
    for dir in dirs {
        for (path, result) in littleguy_character::discover(&dir) {
            match result {
                Ok(p) if packs.iter().any(|q| q.id() == p.id()) => {
                    tracing::warn!(path = %path.display(), id = p.id(), "duplicate pack id ignored");
                }
                Ok(p) => {
                    tracing::info!(path = %path.display(), id = p.id(), "pack loaded");
                    packs.push(p);
                }
                Err(e) => tracing::warn!(path = %path.display(), error = %e, "pack rejected"),
            }
        }
    }
    packs
}

impl App {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn pack(&self) -> &CharacterPack {
        &self.packs[self.current]
    }

    fn size(&self) -> (i32, i32) {
        let (w, h) = self.pack().frame_size();
        ((w * self.scale) as i32, (h * self.scale) as i32)
    }

    fn sprite_rect(&self) -> Rect {
        let (w, h) = self.size();
        Rect::new(self.pos.0, self.pos.1, w, h)
    }

    fn visible(&self) -> bool {
        !self.hidden_by_user && !self.hidden_by_fullscreen
    }

    fn draw(&mut self) {
        let pack = &self.packs[self.current];
        let anim = pack.animation(self.player.name());
        let frame = &anim.frames[self.player.frame().min(anim.frames.len() - 1)];
        if let Err(e) = self.surface.present(
            self.sprite,
            &frame.rgba,
            frame.width,
            frame.height,
            self.scale,
            false,
            self.pos.0,
            self.pos.1,
        ) {
            tracing::warn!(error = %e, "UpdateLayeredWindow failed");
        }
    }

    fn set_pack(&mut self, index: usize, persist: bool) {
        let old_ground = self.pack().ground();
        let old_scale = self.scale;
        self.current = index;
        let available: BTreeSet<AnimationName> = self.pack().defined();
        self.behavior.set_available(&available);
        let now = self.now();
        self.player.start(self.behavior.current(), now);
        // Keep the feet where they were.
        let new_ground = self.pack().ground();
        let feet = (
            self.pos.0 + (old_ground.0 * old_scale) as i32,
            self.pos.1 + (old_ground.1 * old_scale) as i32,
        );
        self.pos = (
            feet.0 - (new_ground.0 * self.scale) as i32,
            feet.1 - (new_ground.1 * self.scale) as i32,
        );
        let idle = &self.pack().animation(AnimationName::Idle).frames[0];
        let icon_size = unsafe {
            windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem())
        }
        .max(16) as u32;
        let (rgba, w, h) = (idle.rgba.clone(), idle.width, idle.height);
        self.tray.set_icon_from_frame(&rgba, w, h, icon_size);
        if persist {
            self.keep_inside();
            self.save_setting("character", self.pack().id());
            tracing::info!(id = self.pack().id(), "character changed");
        }
    }

    fn place_initial(&mut self) {
        let (w, h) = self.size();
        let saved = self.store.as_ref().and_then(|s| {
            let monitor = s.get_setting("last_monitor").ok().flatten()?;
            s.load_window_state(&monitor).ok().flatten()
        });
        let placed = saved.and_then(|ws| {
            // Is the saved spot still on a monitor? (Monitors come and go.)
            let mon = monitor::at_point_exact(ws.x, ws.y)?;
            let scale = geometry::pixel_scale(mon.dpi, self.cfg.app.scale);
            let (fw, fh) = self.pack().frame_size();
            let (w, h) = ((fw * scale) as i32, (fh * scale) as i32);
            let corner = ws.corner.as_deref().and_then(Corner::parse);
            let (x, y) = match corner {
                Some(c) => geometry::corner_position(c, w, h, mon.work),
                None => geometry::clamp_into(ws.x, ws.y, w, h, mon.work),
            };
            Some((x, y, corner, scale))
        });
        match placed {
            Some((x, y, corner, scale)) => {
                self.scale = scale;
                self.pos = (x, y);
                self.corner = corner;
            }
            None => {
                let mon = monitor::primary();
                self.scale = geometry::pixel_scale(mon.dpi, self.cfg.app.scale);
                let (w, h) = self.size();
                self.pos = geometry::corner_position(Corner::BottomRight, w, h, mon.work);
                self.corner = Some(Corner::BottomRight);
            }
        }
        let _ = (w, h);
    }

    fn monitor(&self) -> monitor::MonitorInfo {
        let r = self.sprite_rect();
        monitor::nearest((r.left + r.right) / 2, (r.top + r.bottom) / 2)
    }

    /// Re-fit after a resolution, work-area or DPI change.
    fn keep_inside(&mut self) {
        let mon = self.monitor();
        let scale = geometry::pixel_scale(mon.dpi, self.cfg.app.scale);
        if scale != self.scale {
            self.pos = geometry::keep_ground(
                self.pos.0,
                self.pos.1,
                self.pack().ground(),
                self.scale,
                scale,
            );
            self.scale = scale;
        }
        let (w, h) = self.size();
        self.pos = match self.corner {
            Some(c) => geometry::corner_position(c, w, h, mon.work),
            None => geometry::clamp_into(self.pos.0, self.pos.1, w, h, mon.work),
        };
        self.draw();
        self.place_chat();
    }

    fn save_position(&self) {
        let Some(store) = &self.store else { return };
        let mon = self.monitor();
        let corner = self.corner.map(Corner::as_str);
        if let Err(e) = store.save_window_state(&mon.id, self.pos.0, self.pos.1, corner) {
            tracing::warn!(error = %e, "could not save position");
        }
        let _ = store.set_setting("last_monitor", &mon.id);
    }

    fn save_setting(&self, key: &str, value: &str) {
        if let Some(store) = &self.store {
            if let Err(e) = store.set_setting(key, value) {
                tracing::warn!(error = %e, key, "could not save setting");
            }
        }
    }

    // ---- animation & behaviour ------------------------------------------------

    fn apply(&mut self, out: Output, now: u64) {
        self.behavior_wake = out.wake_at_ms;
        if self.preview.is_some() {
            return; // the preview finishes first, then shows whatever the behaviour wants
        }
        if out.restart || out.animation != self.player.name() {
            self.player.start(out.animation, now);
        }
        if out.nudge_px != 0 && self.drag.is_none() {
            let mon = self.monitor();
            let (w, h) = self.size();
            let x = self.pos.0 + out.nudge_px * self.scale as i32;
            self.pos = geometry::clamp_into(x, self.pos.1, w, h, mon.work);
            self.corner = None;
        }
    }

    fn feed(&mut self, input: Input) {
        let now = self.now();
        let out = self.behavior.handle(now, input);
        self.apply(out, now);
        self.step();
    }

    /// Advance the player and the behaviour to "now", redraw, and reschedule.
    fn step(&mut self) {
        let now = self.now();
        for _ in 0..4 {
            let before = (self.player.name(), self.player.frame());
            let anim = self.packs[self.current].animation(self.player.name());
            let step = self.player.advance(anim, now);
            let preview_over = matches!(self.preview, Some((_, until)) if now >= until);
            if self.preview.is_some() && (step.finished_now || preview_over) {
                self.preview = None;
                self.player.start(self.behavior.current(), now);
                continue;
            }
            if step.finished_now {
                let out = self.behavior.handle(now, Input::AnimationFinished);
                self.apply(out, now);
            }
            if self.behavior_wake.is_some_and(|t| t <= now) {
                let out = self.behavior.handle(now, Input::Tick);
                self.apply(out, now);
            }
            if (self.player.name(), self.player.frame()) == before && !step.finished_now {
                break;
            }
        }
        if self.visible() {
            self.draw();
        }
        self.schedule();
    }

    /// Sleep until the next frame change or behaviour deadline, whichever is
    /// first. Nothing is scheduled while hidden or when the picture can't change.
    fn schedule(&mut self) {
        let now = self.now();
        let anim = self.packs[self.current].animation(self.player.name());
        let mut probe = self.player.clone();
        let next_frame = probe.advance(anim, now).next_change_ms;
        let preview_end = self.preview.map(|(_, until)| until);
        let next = [next_frame, self.behavior_wake, preview_end]
            .into_iter()
            .flatten()
            .min();
        unsafe {
            match next {
                Some(t) if self.visible() => {
                    let delay = t
                        .saturating_sub(now)
                        .clamp(USER_TIMER_MINIMUM as u64, 0x7fff_ffff)
                        as u32;
                    SetTimer(Some(self.sprite), TIMER_ANIM, delay, None);
                }
                _ => {
                    let _ = KillTimer(Some(self.sprite), TIMER_ANIM);
                }
            }
        }
    }

    fn preview(&mut self, name: AnimationName) {
        let now = self.now();
        self.preview = Some((name, now + PREVIEW_MS));
        self.player.start(name, now);
        self.step();
    }

    // ---- visibility ---------------------------------------------------------

    fn update_visibility(&mut self) {
        unsafe {
            if self.visible() {
                self.draw();
                let _ = ShowWindow(self.sprite, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(self.sprite, SW_HIDE);
                chat::hide();
            }
        }
        self.schedule();
    }

    fn check_fullscreen(&mut self) {
        let busy = self.cfg.app.hide_in_fullscreen
            && matches!(
                unsafe { SHQueryUserNotificationState() },
                Ok(s) if s == QUNS_BUSY || s == QUNS_RUNNING_D3D_FULL_SCREEN || s == QUNS_PRESENTATION_MODE
            );
        if busy != self.hidden_by_fullscreen {
            self.hidden_by_fullscreen = busy;
            tracing::debug!(busy, "full-screen state changed");
            self.update_visibility();
        }
    }

    // ---- mouse --------------------------------------------------------------

    fn mouse_down(&mut self) {
        let mut cursor = POINT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor);
            SetCapture(self.sprite);
        }
        let s = self.scale as f32;
        self.drag = Some(Drag {
            cursor_start: cursor,
            grab: (
                (cursor.x - self.pos.0) as f32 / s,
                (cursor.y - self.pos.1) as f32 / s,
            ),
            moving: false,
        });
    }

    fn mouse_move(&mut self) {
        let Some(drag) = &self.drag else { return };
        let mut c = POINT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut c);
        }
        if !drag.moving {
            let (tx, ty) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
            if (c.x - drag.cursor_start.x).abs() < tx && (c.y - drag.cursor_start.y).abs() < ty {
                return;
            }
            if let Some(d) = &mut self.drag {
                d.moving = true;
            }
            self.feed(Input::DragStarted);
        }
        let grab = self.drag.as_ref().map(|d| d.grab).unwrap_or_default();
        let mon = monitor::nearest(c.x, c.y);
        self.scale = geometry::pixel_scale(mon.dpi, self.cfg.app.scale);
        let s = self.scale as f32;
        self.pos = (c.x - (grab.0 * s) as i32, c.y - (grab.1 * s) as i32);
        self.corner = None;
        self.draw();
    }

    fn mouse_up(&mut self) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        unsafe {
            let _ = ReleaseCapture();
        }
        if drag.moving {
            let mon = self.monitor();
            let (w, h) = self.size();
            let threshold = 24 * mon.dpi as i32 / 96;
            let (x, y, corner) = geometry::snap(self.pos.0, self.pos.1, w, h, mon.work, threshold);
            self.pos = (x, y);
            self.corner = corner;
            self.save_position();
            self.feed(Input::DragEnded);
            self.place_chat();
            false
        } else {
            true // a click
        }
    }

    fn cancel_drag(&mut self) {
        if let Some(d) = self.drag.take() {
            if d.moving {
                self.save_position();
                self.feed(Input::DragEnded);
            }
        }
    }

    // ---- chat ---------------------------------------------------------------

    /// Where the chat bubble goes for the sprite's current spot and monitor.
    fn chat_placement(&self) -> chat::Placement {
        let mon = self.monitor();
        let (w, h, min_h) = chat::panel_size(mon.dpi);
        let s = mon.dpi.max(96) as f32 / 96.0;
        let gap = (chat::GAP * s).round() as i32;
        let bubble = geometry::anchor_bubble(
            self.sprite_rect(),
            w,
            h,
            min_h,
            mon.work,
            gap,
            tail::size_px(s),
        );
        chat::Placement {
            bubble,
            w,
            dpi: mon.dpi,
        }
    }

    /// Re-anchor the bubble if it is open (after a drag, a DPI or work-area change).
    fn place_chat(&mut self) {
        if chat::is_open() {
            chat::place(&self.chat_placement());
        }
    }

    fn submit_chat(&mut self, text: &str) -> Submitted {
        let text = text.trim();
        let Some(profile) = self.cfg.models.first().cloned() else {
            return Submitted::Reply(self.capture_to_inbox(text));
        };
        if self.chat_turn.is_some() {
            return Submitted::Reply(
                "I'm still answering your last message. Press Stop first.".into(),
            );
        }
        let mut notes = Vec::new();
        let instr = match self.instructions.get(&self.paths.root) {
            None => None,
            Some(Ok(i)) => Some(i.text.clone()),
            Some(Err(e)) => {
                tracing::warn!(error = %e, "instructions file not used");
                notes.push(format!("I'm answering without your AGENTS.md: {e}"));
                None
            }
        };
        let request = match build_request(
            &profile,
            SYSTEM_POLICY,
            instr.as_deref(),
            &self.history,
            &UserText::new(text),
        ) {
            Ok(r) => r,
            Err(e) => {
                self.feed(Input::Error);
                return Submitted::Reply(format!("I can't send that: {e}"));
            }
        };
        if !request.dropped_turn_ids.is_empty() && !self.told_dropped {
            self.told_dropped = true;
            notes.push("This chat is now longer than the model's context, so I can no longer see its oldest messages.".into());
        }
        let key = match load_key(&profile) {
            Ok(k) => k,
            Err(msg) => {
                self.feed(Input::Error);
                return Submitted::Reply(msg);
            }
        };
        tracing::info!(
            profile = %profile.id,
            prompt_tokens = request.estimated_prompt_tokens,
            instructions = instr.is_some(),
            "sending chat"
        );
        let job = self.agent().send_chat(ChatJob {
            profile,
            key,
            request,
        });
        self.chat_turn = Some(ChatTurn {
            job,
            user: text.to_string(),
            reply: String::new(),
            thinking: true,
            cut_off: false,
        });
        self.feed(Input::ThinkingStarted);
        Submitted::Streaming { notes }
    }

    /// No model configured: keep the phase-1 behaviour and save the text.
    fn capture_to_inbox(&mut self, text: &str) -> String {
        let reply = match &self.store {
            Some(store) => match store.capture_inbox(GENERAL_WORKSPACE, text, "chat") {
                Ok(_) => {
                    tracing::info!(bytes = text.len(), "captured to inbox");
                    return "Saved to your inbox. No model is set up yet: add one in Settings (the gear above).".into();
                }
                Err(e) => {
                    tracing::error!(error = %e, "inbox capture failed");
                    "I couldn't save that - the local database returned an error. Copy your text somewhere safe."
                }
            },
            None => "I couldn't save that - the local database isn't available. Copy your text somewhere safe.",
        };
        self.feed(Input::Error);
        reply.into()
    }

    fn agent(&mut self) -> &AgentHandle {
        self.agent.get_or_insert_with(|| {
            AgentHandle::spawn(|| {
                let h = SPRITE_HWND.load(Ordering::Relaxed);
                if h != 0 {
                    unsafe {
                        let _ =
                            PostMessageW(Some(HWND(h as *mut _)), WM_AGENT, WPARAM(0), LPARAM(0));
                    }
                }
            })
        })
    }

    fn stop_chat(&mut self) {
        if let (Some(agent), Some(t)) = (&self.agent, &self.chat_turn) {
            agent.cancel(t.job);
        }
    }

    fn push_turn(&mut self, role: Role, text: String) {
        self.history.push(Turn {
            id: self.next_turn_id,
            role,
            text,
        });
        self.next_turn_id += 1;
    }

    /// Take every queued agent event and turn it into panel updates.
    fn drain_agent(&mut self) -> Vec<UiOp> {
        let mut events = Vec::new();
        if let Some(agent) = &self.agent {
            while let Some(ev) = agent.try_recv() {
                events.push(ev);
            }
        }
        let mut ops = Vec::new();
        let chat_job = self.chat_turn.as_ref().map(|t| t.job);
        for ev in events {
            match ev {
                AgentEvent::Delta { job, delta } if Some(job) == chat_job => match delta {
                    Delta::Text(t) => {
                        if self.chat_turn.as_ref().is_some_and(|c| c.thinking) {
                            if let Some(c) = &mut self.chat_turn {
                                c.thinking = false;
                            }
                            self.feed(Input::ThinkingEnded);
                        }
                        if let Some(c) = &mut self.chat_turn {
                            c.reply.push_str(&t);
                        }
                        ops.push(UiOp::Append(t));
                    }
                    Delta::Reasoning(_) => {}
                    Delta::ToolCall { name, .. } => {
                        tracing::info!(tool = %name, "model asked for a tool; tools are not connected yet");
                    }
                    Delta::Done {
                        finish_reason,
                        usage,
                    } => {
                        tracing::info!(?finish_reason, ?usage, "chat reply done");
                        if finish_reason.as_deref() == Some("length") {
                            if let Some(c) = &mut self.chat_turn {
                                c.cut_off = true;
                            }
                        }
                    }
                },
                AgentEvent::Finished { job } if Some(job) == chat_job => {
                    let Some(t) = self.chat_turn.take() else {
                        continue;
                    };
                    if t.thinking {
                        self.feed(Input::ThinkingEnded);
                    }
                    ops.push(UiOp::End);
                    if t.reply.trim().is_empty() {
                        ops.push(UiOp::Reply(if t.cut_off {
                            "I ran out of output tokens while still thinking. Raise Max output tokens in Settings.".into()
                        } else {
                            "The model sent an empty reply.".into()
                        }));
                    } else if t.cut_off {
                        ops.push(UiOp::Reply(
                            "(Cut off at the Max output tokens limit.)".into(),
                        ));
                    }
                    self.push_turn(Role::User, t.user);
                    if !t.reply.trim().is_empty() {
                        self.push_turn(Role::Assistant, t.reply);
                    }
                }
                AgentEvent::Failed { job, error } if Some(job) == chat_job => {
                    let Some(t) = self.chat_turn.take() else {
                        continue;
                    };
                    if t.thinking {
                        self.feed(Input::ThinkingEnded);
                    }
                    ops.push(UiOp::End);
                    if matches!(error, AgentError::Cancelled) {
                        tracing::info!("chat stopped by the user");
                        if t.reply.trim().is_empty() {
                            ops.push(UiOp::Reply("Stopped.".into()));
                        }
                        // Keep what arrived so the conversation still makes sense.
                        self.push_turn(Role::User, t.user);
                        if !t.reply.trim().is_empty() {
                            self.push_turn(Role::Assistant, t.reply);
                        }
                    } else {
                        tracing::warn!(error = %error, "chat failed");
                        ops.push(UiOp::Reply(format!("Sorry, that didn't work: {error}")));
                        self.feed(Input::Error);
                    }
                }
                AgentEvent::ConnectionTested { job, result } => {
                    ops.push(UiOp::Tested(job, result));
                }
                _ => {}
            }
        }
        ops
    }

    fn set_quiet(&mut self, on: bool) {
        if on == self.quiet {
            return;
        }
        self.quiet = on;
        self.save_setting("quiet_mode", if on { "true" } else { "false" });
        self.feed(Input::SetQuiet(on));
    }

    fn set_reduced_motion(&mut self, on: bool) {
        if on == self.reduced_motion {
            return;
        }
        self.reduced_motion = on;
        self.save_setting("reduced_motion", if on { "true" } else { "false" });
        self.feed(Input::SetReducedMotion(on));
    }

    fn set_character(&mut self, id: &str) {
        if let Some(i) = self.packs.iter().position(|p| p.id() == id) {
            if i != self.current {
                self.set_pack(i, true);
                self.step();
                self.place_chat();
            }
        }
    }

    /// What the settings window opens with: config.toml as it is on disk now
    /// (or, if it does not load, what the app runs with and why).
    fn settings_data(&self) -> settings::OpenData {
        let path = self.paths.config_file();
        let (base, load_error) = match AppConfig::load(&path) {
            Ok(c) => (c, None),
            Err(e) => (self.cfg.clone(), Some(e.to_string())),
        };
        let mon = self.monitor();
        settings::OpenData {
            companion: crate::ui::form::CompanionForm {
                characters: self.menu_items(),
                character: self.current,
                quiet: self.quiet,
                reduced_motion: self.reduced_motion,
                always_on_top: base.app.always_on_top,
                hide_in_fullscreen: base.app.hide_in_fullscreen,
            },
            base,
            load_error,
            config_path: path,
            work: mon.work,
            dpi: mon.dpi,
            topmost: self.cfg.app.always_on_top,
        }
    }

    /// After Save: the same paths the tray uses for character, quiet and
    /// reduced motion (the database stays their source of truth); window
    /// order and the full-screen check follow the new config at once.
    fn apply_settings(&mut self, cfg: &AppConfig, applied: &settings::Applied) {
        let on_top = cfg.app.always_on_top;
        let on_top_changed = on_top != self.cfg.app.always_on_top;
        self.cfg = cfg.clone();
        if let Some(id) = &applied.character {
            self.set_character(id);
        }
        self.set_quiet(applied.quiet);
        self.set_reduced_motion(applied.reduced_motion);
        if on_top_changed {
            let after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
            unsafe {
                let _ = SetWindowPos(
                    self.sprite,
                    Some(after),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            chat::set_topmost(on_top);
        }
        self.check_fullscreen();
    }

    // ---- tray ---------------------------------------------------------------

    fn menu_items(&self) -> Vec<(String, String)> {
        self.packs
            .iter()
            .map(|p| (p.id().to_string(), p.name().to_string()))
            .collect()
    }

    fn command(&mut self, id: u32) -> Option<ChatAction> {
        match id {
            tray::cmd::TOGGLE_VISIBLE => {
                self.hidden_by_user = !self.hidden_by_user;
                self.update_visibility();
            }
            tray::cmd::TOGGLE_CHAT => {
                if self.hidden_by_user {
                    self.hidden_by_user = false;
                    self.update_visibility();
                }
                return Some(ChatAction::Show);
            }
            tray::cmd::SETTINGS => return Some(ChatAction::Settings),
            tray::cmd::QUIET => self.set_quiet(!self.quiet),
            tray::cmd::REDUCED_MOTION => self.set_reduced_motion(!self.reduced_motion),
            tray::cmd::OPEN_DATA => unsafe {
                let p = wide(&self.paths.root.display().to_string());
                ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(p.as_ptr()),
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
            },
            tray::cmd::EXIT => return Some(ChatAction::Exit),
            id if (tray::cmd::CHARACTER_BASE..tray::cmd::CHARACTER_BASE + 100).contains(&id) => {
                let i = (id - tray::cmd::CHARACTER_BASE) as usize;
                if let Some(p) = self.packs.get(i) {
                    let id = p.id().to_string();
                    self.set_character(&id);
                }
            }
            id if (PREVIEW_BASE..PREVIEW_BASE + 32).contains(&id) => {
                if let Some(a) = AnimationName::ALL.get((id - PREVIEW_BASE) as usize) {
                    self.preview(*a);
                }
            }
            _ => {}
        }
        None
    }
}

const PREVIEW_BASE: u32 = 2000;

enum ChatAction {
    Show,
    Settings,
    Exit,
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| match a.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => None,
    })
}

fn show_chat() {
    let Some((p, topmost)) = with_app(|app| {
        if app.hidden_by_user {
            app.hidden_by_user = false;
            app.update_visibility();
        }
        (app.chat_placement(), app.cfg.app.always_on_top)
    }) else {
        return;
    };
    chat::show(&p, topmost);
}

fn toggle_chat() {
    if chat::is_open() {
        chat::hide();
    } else {
        show_chat();
    }
}

/// The chat bubble's Enter: capture to the inbox and return the reply bubble's text.
pub fn submit_chat(text: &str) -> Submitted {
    with_app(|a| a.submit_chat(text))
        .unwrap_or_else(|| Submitted::Reply("I'm busy for a moment - try again.".into()))
}

/// The chat's Stop button.
pub fn stop_chat() {
    with_app(|a| a.stop_chat());
}

/// Settings' "Test connection": None if the app is busy.
pub fn test_connection(profile: ModelProfile, key: Option<Secret>) -> Option<JobId> {
    with_app(|a| a.agent().send_test_connection(profile, key))
}

/// Settings' "Edit instructions...": create AGENTS.md if needed and open it in Notepad.
pub fn edit_instructions() {
    let Some(root) = with_app(|a| a.paths.root.clone()) else {
        return;
    };
    match instructions::ensure_starter(&root) {
        Ok(path) => unsafe {
            let arg = wide(&format!("\"{}\"", path.display()));
            let r = ShellExecuteW(
                None,
                w!("open"),
                w!("notepad.exe"),
                PCWSTR(arg.as_ptr()),
                None,
                SW_SHOWNORMAL,
            );
            if (r.0 as isize) <= 32 {
                tracing::warn!(code = r.0 as isize, "could not open Notepad");
            }
        },
        Err(e) => {
            tracing::warn!(error = %e, "could not create AGENTS.md");
            let text = wide(&format!(
                "I couldn't create AGENTS.md in {}:\n{e}",
                root.display()
            ));
            unsafe {
                MessageBoxW(
                    None,
                    PCWSTR(text.as_ptr()),
                    w!("Little Guy"),
                    MB_OK | MB_ICONWARNING,
                );
            }
        }
    }
}

/// Read the profile's API key from Credential Manager (none for a local model).
fn load_key(profile: &ModelProfile) -> Result<Option<Secret>, String> {
    let name = profile
        .credential_ref
        .clone()
        .unwrap_or_else(|| model_credential_ref(&profile.id));
    credentials::load(&name).map_err(|e| {
        tracing::warn!(error = %e, "could not read the model's API key");
        format!("I couldn't read the API key from Windows Credential Manager: {e}")
    })
}

/// Drain agent events and apply them to the chat panel and settings window.
fn pump_agent(hwnd: HWND) {
    let Some(ops) = with_app(|a| a.drain_agent()) else {
        // The app is busy (a re-entrant message); the queue stays non-empty, so no
        // new wake will come: try again shortly.
        unsafe {
            SetTimer(Some(hwnd), TIMER_AGENT, 30, None);
        }
        return;
    };
    for op in ops {
        match op {
            UiOp::Append(t) => {
                chat::append_reply(&t);
            }
            UiOp::End => {
                chat::end_reply();
            }
            UiOp::Reply(t) => chat::push_reply(&t),
            UiOp::Tested(job, result) => settings::on_test_result(job, result),
        }
    }
}

/// The chat's gear and the tray's "Settings..." item.
pub fn open_settings() {
    if settings::hwnd().is_some() {
        settings::open_existing();
        return;
    }
    if let Some(data) = with_app(|a| a.settings_data()) {
        settings::open(data);
    }
}

/// Called by the settings window after a successful Save.
pub fn apply_settings(cfg: &AppConfig, applied: &settings::Applied) {
    with_app(|a| a.apply_settings(cfg, applied));
}

/// Ask for the chat bubble to be re-anchored once the current message is done.
pub fn request_chat_placement() {
    let h = SPRITE_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), WM_PLACE_CHAT, WPARAM(0), LPARAM(0));
        }
    }
}

fn exit_app() {
    let sprite = with_app(|app| {
        app.save_position();
        app.tray.remove();
        app.sprite
    });
    if let Some(h) = sprite {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn tray_menu(hwnd: HWND) {
    let Some((visible, quiet, reduced, chars, current)) = with_app(|a| {
        (
            !a.hidden_by_user,
            a.quiet,
            a.reduced_motion,
            a.menu_items(),
            a.current,
        )
    }) else {
        return;
    };
    let state = MenuState {
        visible,
        quiet,
        reduced_motion: reduced,
        characters: &chars,
        current,
    };
    let chosen = Tray::show_menu(hwnd, &state, PREVIEW_BASE);
    if chosen == 0 {
        return;
    }
    match with_app(|a| a.command(chosen)).flatten() {
        Some(ChatAction::Show) => show_chat(),
        Some(ChatAction::Settings) => open_settings(),
        Some(ChatAction::Exit) => exit_app(),
        None => {}
    }
}

unsafe extern "system" fn sprite_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if msg == TASKBAR_CREATED.with(|t| t.get()) && msg != 0 {
            with_app(|a| a.tray.add());
            return LRESULT(0);
        }
        let after = match msg {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONDOWN => {
                with_app(|a| a.mouse_down());
                After::Nothing
            }
            WM_MOUSEMOVE => {
                if GetCapture() == hwnd {
                    with_app(|a| a.mouse_move());
                }
                After::Nothing
            }
            WM_LBUTTONUP => {
                if with_app(|a| {
                    let click = a.mouse_up();
                    if click {
                        a.feed(Input::Clicked);
                    }
                    click
                }) == Some(true)
                {
                    toggle_chat();
                }
                After::Nothing
            }
            WM_CAPTURECHANGED => {
                with_app(|a| a.cancel_drag());
                After::Nothing
            }
            WM_RBUTTONUP => After::TrayMenu,
            WM_TIMER if wparam.0 == TIMER_ANIM => {
                with_app(|a| a.step());
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_FULLSCREEN => {
                let _ = KillTimer(Some(hwnd), TIMER_FULLSCREEN);
                with_app(|a| a.check_fullscreen());
                After::Nothing
            }
            WM_FOREGROUND_CHANGED => {
                with_app(|a| a.check_fullscreen());
                // Apps often go full-screen a moment after taking the foreground.
                SetTimer(Some(hwnd), TIMER_FULLSCREEN, 1500, None);
                After::Nothing
            }
            WM_PLACE_CHAT => {
                with_app(|a| a.place_chat());
                After::Nothing
            }
            WM_AGENT => {
                pump_agent(hwnd);
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_AGENT => {
                let _ = KillTimer(Some(hwnd), TIMER_AGENT);
                pump_agent(hwnd);
                After::Nothing
            }
            WM_SHOW_EXISTING => {
                with_app(|a| {
                    a.hidden_by_user = false;
                    a.update_visibility();
                });
                After::Nothing
            }
            WM_TRAY => {
                // NOTIFYICON_VERSION_4: the event is in the low word of lParam.
                match LOWORD(lparam.0 as usize) {
                    x if x == windows::Win32::UI::Shell::NIN_SELECT
                        || x == windows::Win32::UI::Shell::NIN_SELECT + 1 /* NIN_KEYSELECT */ =>
                    {
                        toggle_chat();
                        After::Nothing
                    }
                    // Version 4 sends the raw button messages too; react to one event only.
                    x if x == WM_CONTEXTMENU => After::TrayMenu,
                    _ => After::Nothing,
                }
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                with_app(|a| a.keep_inside());
                return LRESULT(0);
            }
            WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
                with_app(|a| a.keep_inside());
                After::Nothing
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        };
        if let After::TrayMenu = after {
            tray_menu(hwnd);
        }
        LRESULT(0)
    }
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    unsafe {
        let h = SPRITE_HWND.load(Ordering::Relaxed);
        if h != 0 {
            let _ = PostMessageW(
                Some(HWND(h as *mut _)),
                WM_FOREGROUND_CHANGED,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn message_box(text: &str) {
    let t = wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(t.as_ptr()),
            w!("Little Guy"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

struct SingleInstance(HANDLE);

impl SingleInstance {
    fn acquire() -> Option<Self> {
        unsafe {
            let h = CreateMutexW(None, true, w!("Local\\LittleGuy.SingleInstance")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Self(h))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
