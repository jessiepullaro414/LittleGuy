//! The desktop companion: sprite window, chat panel, tray, and the glue between
//! Win32 messages and the character crate's player and behaviour engine.
//!
//! Everything here runs on the UI thread. App state lives in a thread-local
//! `RefCell`; window procedures borrow it with `try_borrow_mut`, so a message
//! sent re-entrantly while a borrow is held (e.g. by `SetWindowPos`) goes to
//! `DefWindowProcW` instead of panicking. Modal loops (the tray menu) run with
//! nothing borrowed.

use crate::effects::{Effects, Picture};
use crate::geometry::{self, Corner, Rect};
use crate::local_tools::LocalTools;
use crate::monitor;
use crate::reach_tools::{self, ReachTools};
use crate::surface::Surface;
use crate::tray::{self, MenuState, Tray};
use crate::ui::{chat, maker, pops, settings, tail, wardrobe};
use crate::win::{wide, LOWORD};
use littleguy_agent::{
    build_request, build_summary_request_keeping, estimate_tokens, estimate_tools_tokens,
    AgentError, AgentEvent, AgentHandle, ChatJob, ConnectionReport, Delta, JobId, Role,
    ToolExecutor, Turn, SYSTEM_POLICY,
};
use littleguy_character::{
    AnimationName, AnimationPlayer, Behavior, BehaviorConfig, CharacterPack, ImportOutcome, Input,
    Item, Margins, Outfit, Output,
};
use littleguy_core::config::{model_credential_ref, ModelProfile};
use littleguy_core::instructions::{self, InstructionsCache};
use littleguy_core::{credentials, AppConfig, AppPaths, Secret, UserText, GENERAL_WORKSPACE};
use littleguy_store::{MessageRole, Store};
use littleguy_work::jiff::{tz::TimeZone, Timestamp};
use littleguy_work::{Action as WorkAction, Ctx};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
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
    DragAcceptFiles, SHQueryUserNotificationState, ShellExecuteW, HDROP, QUNS_BUSY,
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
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
/// Next scheduled job (or the next look at the schedule).
const TIMER_JOBS: usize = 4;
/// The end of a `/focus` session.
const TIMER_FOCUS: usize = 5;
/// The next reminder is due (or it is time to look again).
const TIMER_REMIND: usize = 6;
/// Look again at what came in while the app was busy.
const TIMER_LATER: usize = 7;
const LATER_MS: u32 = 250;
/// The notes folder's pages are out of date.
const TIMER_NOTES: usize = 8;
const NOTES_MS: u32 = 5_000;
/// The chat has been quiet for a while: write it up.
const TIMER_RECAP: usize = 9;
const RECAP_MS: u32 = 300_000;
/// A script finished on its worker thread.
const WM_SCRIPT_DONE: u32 = WM_APP + 6;
/// An MCP tool call is waiting for approval (or stopped waiting).
const WM_APPROVAL: u32 = WM_APP + 7;
/// Sign-in news or a status change from the MCP hub.
const WM_MCP: u32 = WM_APP + 8;
/// A `/watch` ended (posted from its thread).
const WM_WATCH: u32 = WM_APP + 9;
/// `/wardrobe`: open the window once the command is done.
const WM_WARDROBE: u32 = WM_APP + 10;
/// The notes' thread is done, or (wparam 1) their folder is to be opened.
const WM_NOTES: u32 = WM_APP + 11;
/// The update thread is done.
const WM_UPDATE: u32 = WM_APP + 12;
/// The calendar has been read (posted from its thread).
const WM_CALENDAR: u32 = WM_APP + 13;
/// A dropped file or a window's picture is ready (posted from its thread).
const WM_ATTACH: u32 = WM_APP + 14;
/// Read the calendar again.
const TIMER_CALENDAR: usize = 10;
/// A meeting is coming up.
const TIMER_MEETING: usize = 11;
/// `meta` of a saved slash command: shown in the transcript, never sent to the model.
const COMMAND_META: &str = r#"{"kind":"command"}"#;
/// How many saved messages the panel shows when a conversation is opened.
const TRANSCRIPT_MESSAGES: u32 = 60;
/// How long a looping animation previewed from the tray menu plays.
const PREVIEW_MS: u64 = 4000;
/// How often to look whether it is another day.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}
static SPRITE_HWND: AtomicIsize = AtomicIsize::new(0);
/// The last window in front that isn't one of ours: what `/screen` takes a
/// picture of, since typing it puts the chat in front.
static LAST_OTHER: AtomicIsize = AtomicIsize::new(0);

type BoxError = Box<dyn std::error::Error>;

struct Drag {
    cursor_start: POINT,
    /// Where the cursor grabbed the sprite, in frame pixels, so the grab point stays
    /// under the cursor even when the scale changes on a monitor with another DPI.
    grab: (f32, f32),
    moving: bool,
}

/// A chat being written up in the notes.
struct NotesJob {
    /// None once the model has answered, while that is filed.
    job: Option<JobId>,
    workspace: String,
    /// The heads-ups, as the model was shown them.
    shown: Vec<String>,
    /// Up to when it covers.
    upto: i64,
    /// The user asked for it, so it says when it's done.
    asked: bool,
}

/// What the notes' thread did.
enum NotesDone {
    /// The pages were brought up to date, with what had happened.
    Refreshed(Vec<(String, littleguy_notes::Event)>, Result<(), String>),
    Filed(Result<(), String>),
}

/// When the once-a-day things were last looked at.
struct Looked {
    at: Instant,
    day: littleguy_work::jiff::civil::Date,
}

impl Looked {
    fn now() -> Self {
        Looked {
            at: Instant::now(),
            day: crate::backup::local_now().date(),
        }
    }
}

struct App {
    cfg: AppConfig,
    looked: Looked,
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
    /// The text's size in percent (0: Windows' own), and the chat's in DIP
    /// if it was dragged to another.
    text_size: u32,
    chat_size: Option<(f32, f32)>,
    /// The model client, started on first use.
    agent: Option<AgentHandle>,
    /// The reply being streamed, if any.
    chat_turn: Option<ChatTurn>,
    /// The model's view of the open conversation: turns not yet folded into
    /// `summary`, oldest first.
    history: Vec<Turn>,
    /// Saved message id of each turn in `history` ("" when not saved).
    history_ids: Vec<String>,
    next_turn_id: u64,
    instructions: InstructionsCache,
    told_dropped: bool,
    /// Current workspace (id, name).
    workspace: (String, String),
    /// Its open conversation; created with the first saved message.
    conversation: Option<String>,
    /// Summary of the turns folded out of `history`.
    summary: Option<String>,
    /// The last request dropped old turns: fold them once the reply is done.
    fold_wanted: bool,
    /// A summary being written: (job, conversation, turns it folds).
    summary_job: Option<(JobId, String, usize)>,
    /// That summary was asked for with `/compact`: say when it's done.
    compact_asked: bool,
    /// What happened that isn't in the notes yet, by workspace.
    notes_events: Vec<(String, littleguy_notes::Event)>,
    notes_job: Option<NotesJob>,
    notes_done: Arc<Mutex<Vec<NotesDone>>>,
    /// What last went wrong with the notes, so that it is said once.
    notes_trouble: String,
    /// A newer release than this one, once looked for.
    update_found: Option<littleguy_reach::update::Release>,
    /// The update thread is at work.
    update_busy: bool,
    update_done: Arc<Mutex<Vec<crate::update::Done>>>,
    /// The calendar as last read, while it's on.
    calendar: Option<Arc<littleguy_calendar::Calendar>>,
    calendar_busy: bool,
    calendar_done: Arc<Mutex<Option<Result<littleguy_calendar::Calendar, String>>>>,
    /// A dropped file or a window's picture, for the next message.
    attached: Option<crate::attach::Attached>,
    /// A file is being read, or a picture taken, on a thread.
    attach_busy: bool,
    attach_done: Arc<Mutex<Vec<Result<crate::attach::Attached, String>>>>,
    /// What last went wrong reading it, so that it is said once.
    calendar_trouble: Option<String>,
    /// Meetings already nudged about (`Meeting::key`).
    calendar_told: std::collections::HashSet<String>,
    /// Today's meetings as the notes last had them.
    calendar_noted: Vec<String>,
    /// Follow-ups from the model's tool calls (filled on the agent's thread).
    tool_actions: Arc<Mutex<Vec<WorkAction>>>,
    tz: TimeZone,
    /// The chat panel still shows another conversation (or nothing yet).
    transcript_stale: bool,
    /// Wardrobe art (bundled `packs/items`), the current character's worn
    /// items, and the buffer frames are composed into.
    items: Vec<Item>,
    outfit: Outfit,
    /// Room around the frame for what is worn (a tall hat, wings).
    pad: Margins,
    reminders: crate::remind::Reminders,
    compose_buf: Vec<u8>,
    /// What cheat codes do to the picture, a buffer for it, and the codes
    /// found so far.
    effects: Effects,
    effects_buf: Vec<u8>,
    cheats_found: Vec<&'static str>,
    /// Reward lines (XP, level, achievements) not yet shown.
    reward_notes: Vec<String>,
    /// Tool calls from here on haven't been looked at for XP.
    calls_since: i64,
    /// Tokens of the model's context in use, and how many it has.
    context: Option<(u32, u32)>,
    /// Scheduled runs in progress (prompts with the model, scripts on threads).
    active_runs: Vec<ActiveRun>,
    /// Scripts that finished on a worker thread, for the UI thread to record.
    script_done: Arc<Mutex<Vec<ScriptDone>>>,
    /// `/watch`: programs and log files being watched.
    watcher: crate::watch::Watcher,
    /// Watches the model's tools asked for.
    watch_asks: Arc<Mutex<Vec<crate::watch::Request>>>,
    /// What the tools of a reply may reach without asking.
    reach: Arc<Mutex<littleguy_core::config::ReachSection>>,
    /// `/focus`: the session in progress.
    focus: Option<crate::focus::Session>,
    /// Tray "Pause jobs": nothing scheduled starts while set.
    jobs_paused: bool,
    /// Job and script results for the chat panel, not yet shown.
    job_notes: Vec<String>,
    /// MCP servers, started with the model client when a workspace uses one.
    mcp: Option<littleguy_mcp::McpHub>,
    /// The tool call waiting for `/approve` or `/deny`, and the one on screen.
    approval: crate::mcp_glue::Slot,
    approval_shown: Option<String>,
    /// Sign-in events from the hub, and sign-ins in progress (to cancel).
    mcp_events: crate::mcp_glue::McpQueue,
    sign_ins: std::collections::HashMap<String, littleguy_mcp::CancellationToken>,
}

/// A scheduled run in progress.
struct ActiveRun {
    run: littleguy_jobs::ClaimedRun,
    kind: RunKind,
}

enum RunKind {
    /// A prompt job: its model request, the answer so far, and the tool it
    /// was refused (if any).
    Prompt {
        job: JobId,
        text: String,
        blocked: Arc<Mutex<Option<String>>>,
    },
    Script,
}

/// A script that ended on its worker thread.
struct ScriptDone {
    /// The scheduled run it belongs to; `None` for `/script run`.
    run: Option<littleguy_jobs::ClaimedRun>,
    workspace: String,
    name: String,
    script_run_id: String,
    result: Result<littleguy_jobs::ScriptOutput, littleguy_jobs::RunError>,
}

struct ChatTurn {
    job: JobId,
    user: String,
    /// Saved message id of the user's text.
    user_id: String,
    /// One-line notes from tool calls, saved before the reply.
    notes: Vec<String>,
    reply: String,
    thinking: bool,
    cut_off: bool,
    /// Tokens its request was thought to take, and what the server said
    /// they came to, reply included.
    estimate: u32,
    used: Option<u32>,
}

/// What the chat panel should do with a message the user sent.
/// An answer to an approval card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalAnswer {
    pub approve: bool,
    /// `/approve always`: also stop asking for this tool (reads only).
    pub always: bool,
    /// The card it answers (buttons name it); `None` = the one waiting.
    pub card: Option<String>,
}

/// `/approve`, `/approve always`, `/deny`, each optionally followed by the
/// card's tag (8 hex characters, as the card's buttons send it).
pub fn parse_approval(text: &str) -> Option<ApprovalAnswer> {
    let mut w = text.split_whitespace();
    let approve = match w.next()?.to_ascii_lowercase().as_str() {
        "/approve" => true,
        "/deny" => false,
        _ => return None,
    };
    let mut rest: Vec<String> = w.map(str::to_ascii_lowercase).collect();
    let always = approve && rest.first().is_some_and(|x| x == "always");
    if always {
        rest.remove(0);
    }
    let card = match rest.as_slice() {
        [] => None,
        [tag] if tag.len() == 8 && tag.chars().all(|c| c.is_ascii_hexdigit()) => Some(tag.clone()),
        _ => return None,
    };
    Some(ApprovalAnswer {
        approve,
        always,
        card,
    })
}

/// 12,345
fn grouped(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A button command that answers an approval card.
pub fn is_approval_command(command: &str) -> bool {
    parse_approval(command).is_some()
}

pub enum Submitted {
    /// Show this reply now (no model, or the message could not be sent).
    Reply(String),
    /// Show this reply with buttons under it: (label, command) pairs from a
    /// command's own code (never from model or tool text).
    WithButtons(String, Vec<(String, String)>),
    /// A reply is streaming; show these notes first.
    Streaming { notes: Vec<String> },
    /// Show this transcript instead of the current one, then the reply (a new
    /// chat or another workspace).
    Reset {
        transcript: Vec<(bool, String)>,
        reply: String,
        /// It is another workspace.
        switched: bool,
    },
}

/// Panel updates from agent events, applied after the app's borrow is released.
enum UiOp {
    Append(String),
    End,
    Reply(String),
    /// A tool's one-line note, shown above the streaming reply.
    Note(String),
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
    let Some(single) = SingleInstance::acquire() else {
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

    // Read while the rest gets ready.
    let items = std::thread::spawn(load_items);
    let store = match Store::open(&paths.database()) {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::error!(error = %e, "database unavailable");
            None
        }
    };

    if store.is_some() {
        crate::backup::spawn_if_due(&paths);
    }
    let packs = load_packs(&paths);
    if packs.is_empty() {
        message_box("No character packs were found. Put a pack folder (such as walrus) in the packs folder next to little-guy.exe.");
        return Err("no character packs".into());
    }

    let setting = |k: &str| store.as_ref().and_then(|s| s.get_setting(k).ok().flatten());
    let quiet = setting("quiet_mode")
        .map(|v| v == "true")
        .unwrap_or(cfg.app.quiet_mode);
    // Until the tray toggle is used, follow Windows' "Animation effects" too.
    let reduced_motion = setting("reduced_motion")
        .map(|v| v == "true")
        .unwrap_or(cfg.app.reduced_motion || !windows_animations_on());
    let text_size = setting("text_size")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let effects = Effects::from_codes(&setting("cheat_effects").unwrap_or_default());
    pops::set_rainbow(effects.has(littleguy_rewards::Effect::RainbowOnes));
    let cheats_found = setting("cheats_found")
        .iter()
        .flat_map(|s| s.split(','))
        .filter_map(|s| littleguy_rewards::CHEATS.iter().find(|c| c.code == s))
        .map(|c| c.code)
        .collect();
    let chat_size = setting("chat_size").and_then(|v| parse_size(&v));
    let wanted = setting("character").unwrap_or_else(|| cfg.app.character.clone());
    let workspace = setting("workspace")
        .filter(|id| {
            store
                .as_ref()
                .is_some_and(|s| s.get_workspace(id).ok().flatten().is_some())
        })
        .unwrap_or_else(|| GENERAL_WORKSPACE.to_string());
    let tz = TimeZone::try_system().unwrap_or_else(|e| {
        tracing::warn!(error = %e, "system time zone unknown, using UTC");
        TimeZone::UTC
    });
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
    // Files dropped on the pet are asked about.
    unsafe { DragAcceptFiles(sprite, true) };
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
        scale: effects.scale(geometry::pixel_scale(
            unsafe { GetDpiForSystem() },
            cfg.app.scale,
        )),
        pos: (0, 0),
        corner: None,
        drag: None,
        hidden_by_user: false,
        hidden_by_fullscreen: false,
        quiet,
        reduced_motion,
        text_size,
        chat_size,
        cfg,
        paths,
        store,
        packs,
        current,
        agent: None,
        chat_turn: None,
        history: Vec::new(),
        history_ids: Vec::new(),
        next_turn_id: 1,
        instructions: InstructionsCache::new(),
        told_dropped: false,
        workspace: (String::new(), String::new()),
        conversation: None,
        summary: None,
        fold_wanted: false,
        summary_job: None,
        compact_asked: false,
        notes_events: Vec::new(),
        notes_job: None,
        notes_done: Default::default(),
        notes_trouble: String::new(),
        update_found: None,
        update_busy: false,
        update_done: Default::default(),
        calendar: None,
        calendar_busy: false,
        calendar_done: Default::default(),
        attached: None,
        attach_busy: false,
        attach_done: Default::default(),
        calendar_trouble: None,
        calendar_told: Default::default(),
        calendar_noted: Vec::new(),
        tool_actions: Arc::new(Mutex::new(Vec::new())),
        tz,
        transcript_stale: true,
        items: items.join().unwrap_or_default(),
        outfit: Outfit::empty(),
        pad: Margins::ZERO,
        reminders: Default::default(),
        compose_buf: Vec::new(),
        effects,
        effects_buf: Vec::new(),
        cheats_found,
        looked: Looked::now(),
        reward_notes: Vec::new(),
        calls_since: now_ms(),
        context: None,
        active_runs: Vec::new(),
        script_done: Arc::new(Mutex::new(Vec::new())),
        watcher: crate::watch::Watcher::new(sprite, WM_WATCH),
        watch_asks: Default::default(),
        reach: Default::default(),
        focus: None,
        jobs_paused: false,
        job_notes: Vec::new(),
        mcp: None,
        approval: Arc::new(Mutex::new(None)),
        approval_shown: None,
        mcp_events: Arc::new(Mutex::new(Vec::new())),
        sign_ins: Default::default(),
    };
    app.load_workspace(&workspace);
    app.set_pack(current, false);
    app.place_initial();
    app.draw();
    app.tray.add();
    app.refresh_season();
    app.follow_text_size();
    app.show_level();
    app.show_context(None);
    app.load_reminders();
    app.jobs_paused = app
        .store
        .as_ref()
        .and_then(|s| s.get_setting("jobs_paused").ok().flatten())
        .is_some_and(|v| v == "true");
    app.start_jobs();
    if let Some(store) = &app.store {
        // Approvals left open by a crash can no longer be answered.
        if let Err(e) = store.expire_pending_approvals(now_ms()) {
            tracing::warn!(error = %e, "could not expire old approvals");
        }
    }
    app.warm_mcp();
    app.sync_notes();
    app.look_for_update(false, false);
    app.sync_calendar();
    app.check_fullscreen();
    unsafe {
        let _ = ShowWindow(sprite, SW_SHOWNOACTIVATE);
    }
    let out = app.behavior.handle(0, Input::Tick);
    app.apply(out, 0);
    app.schedule();
    app.register_hotkey(false);
    app.register_screen_hotkey(false);
    let first_run = app.first_run();
    APP.with(|a| *a.borrow_mut() = Some(app));
    if first_run {
        // The first start: say hello in the chat and offer the walkthrough.
        show_chat();
        if let Some(Ok((text, buttons))) = with_app(|a| a.setup_step(crate::setup::Step::Start)) {
            chat::push_note_with(&text, &buttons);
        }
    }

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
            // Tab, Enter and Esc in the settings and wardrobe windows.
            let dialogs = [settings::hwnd(), wardrobe::hwnd(), maker::hwnd()];
            if dialogs
                .into_iter()
                .flatten()
                .any(|h| IsDialogMessageW(h, &msg).as_bool())
            {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
    }
    settings::close();
    wardrobe::close();
    maker::close();
    chat::destroy();
    // MCP servers first: their processes and readers live on the model
    // client's runtime, which waits for them when it shuts down.
    with_app(|a| {
        if let Some(hub) = a.mcp.take() {
            hub.shutdown();
        }
        if let Some(p) = a.approval.lock().ok().and_then(|mut s| s.take()) {
            p.answer(false);
        }
    });
    APP.with(|a| a.borrow_mut().take());
    crate::ui::gfx::release_shared();
    tracing::info!("Little Guy stopped");
    if let Some(installer) = crate::update::take_pending() {
        // The installer waits for nothing: this copy must be gone first.
        drop(single);
        crate::update::launch(&installer);
    }
    Ok(())
}

fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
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
    let mut dirs = bundled_dirs();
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

/// Ids of the packs that ship with the app (a user import may not shadow them).
fn bundled_ids() -> Vec<String> {
    bundled_dirs()
        .iter()
        .flat_map(|d| littleguy_character::discover(d))
        .filter_map(|(_, r)| r.ok().map(|p| p.id().to_string()))
        .collect()
}

/// The wardrobe items in the bundled `packs/items` folder.
fn load_items() -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for dir in bundled_dirs() {
        for (path, r) in littleguy_character::load_items(&dir.join("items")) {
            match r {
                Ok(i) if out.iter().any(|o| o.id == i.id) => {}
                Ok(i) => out.push(i),
                Err(e) => tracing::warn!(path = %path.display(), error = %e, "item rejected"),
            }
        }
    }
    tracing::info!(count = out.len(), "wardrobe items loaded");
    out
}

/// Bundled pack folders: `LITTLEGUY_PACKS`, then `packs/` next to the exe
/// (or up to four folders above it, for a dev build).
fn bundled_dirs() -> Vec<PathBuf> {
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
    // LITTLEGUY_PACKS may name the same folder the walk finds.
    let mut seen: Vec<PathBuf> = Vec::new();
    dirs.retain(|d| {
        let key = d.canonicalize().unwrap_or_else(|_| d.clone());
        let new = !seen.contains(&key);
        seen.push(key);
        new
    });
    dirs
}

impl App {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn pack(&self) -> &CharacterPack {
        &self.packs[self.current]
    }

    /// How many screen pixels one of the character's is.
    fn scale_for(&self, dpi: u32) -> u32 {
        self.effects
            .scale(geometry::pixel_scale(dpi, self.cfg.app.scale))
    }

    /// Where on a monitor the character's frame may be.
    fn area(&self, mon: &monitor::MonitorInfo) -> Rect {
        self.area_at(mon, self.scale)
    }

    fn area_at(&self, mon: &monitor::MonitorInfo, scale: u32) -> Rect {
        let side = (self.effects.overhang(self.pack().frame_size().0) * scale) as i32;
        Rect {
            left: mon.work.left + side,
            right: mon.work.right - side,
            ..mon.work
        }
    }

    /// How far the character reaches above its frame, in screen pixels.
    fn headroom(&self) -> i32 {
        let hat = self.outfit.hat_height(self.pack());
        let neck = neck(self.pack().animation(AnimationName::Idle), 0);
        (self.effects.headroom(hat, neck.map(|(_, y)| y as u32)) * self.scale) as i32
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
        let tick = match self.reduced_motion {
            true => 0,
            false => self.now() / crate::effects::TICK_MS,
        };
        let pack = &self.packs[self.current];
        let anim = pack.animation(self.player.name());
        let index = self.player.frame().min(anim.frames.len() - 1);
        let frame = &anim.frames[index];
        let pad = self.pad;
        // The window is the frame and the room around it; `pos` is where
        // the frame is.
        let mut w = (frame.width + pad.left + pad.right) as usize;
        let mut h = (frame.height + pad.top + pad.bottom) as usize;
        let mut room = (pad.left as usize, pad.top as usize);
        let repaint = self.effects.repaints();
        let rgba: &[u8] = if self.outfit.is_empty() && !repaint {
            &frame.rgba
        } else {
            self.outfit
                .compose_padded_into(anim, index, pad, &mut self.compose_buf);
            if repaint {
                let neck = neck(anim, index).map(|(x, y)| (x + room.0, y + room.1));
                let px = &mut self.compose_buf;
                let mut pic = Picture { px, w, h };
                let (left, top) = self
                    .effects
                    .paint(&mut pic, neck, tick, &mut self.effects_buf);
                (w, h) = (pic.w, pic.h);
                room = (room.0 + left, room.1 + top);
            }
            &self.compose_buf
        };
        let s = self.scale as i32;
        if let Err(e) = self.surface.present(
            self.sprite,
            rgba,
            w as u32,
            h as u32,
            self.scale,
            false,
            self.pos.0 - room.0 as i32 * s,
            self.pos.1 - room.1 as i32 * s,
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
        self.rebuild_outfit();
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
            let scale = self.scale_for(mon.dpi);
            let (fw, fh) = self.pack().frame_size();
            let (w, h) = ((fw * scale) as i32, (fh * scale) as i32);
            let corner = ws.corner.as_deref().and_then(Corner::parse);
            let (x, y) = match corner {
                Some(c) => geometry::corner_position(c, w, h, self.area_at(&mon, scale)),
                None => geometry::clamp_into(ws.x, ws.y, w, h, self.area_at(&mon, scale)),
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
                self.scale = self.scale_for(mon.dpi);
                let (w, h) = self.size();
                self.pos = geometry::corner_position(Corner::BottomRight, w, h, self.area(&mon));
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
        let scale = self.scale_for(mon.dpi);
        if scale != self.scale {
            // Standing on the taskbar, or the screen's edge.
            let floor = self.pos.1 + self.size().1 == mon.work.bottom;
            self.pos = geometry::keep_ground(
                self.pos.0,
                self.pos.1,
                self.pack().ground(),
                self.scale,
                scale,
            );
            self.scale = scale;
            if floor {
                self.pos.1 = mon.work.bottom - self.size().1;
            }
        }
        let (w, h) = self.size();
        self.pos = match self.corner {
            Some(c) => geometry::corner_position(c, w, h, self.area(&mon)),
            None => geometry::clamp_into(self.pos.0, self.pos.1, w, h, self.area(&mon)),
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
            self.pos = geometry::clamp_into(x, self.pos.1, w, h, self.area(&mon));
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
        let lights = (self.effects.moving() && !self.reduced_motion)
            .then(|| (now / crate::effects::TICK_MS + 1) * crate::effects::TICK_MS);
        let next = [next_frame, self.behavior_wake, preview_end, lights]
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
        self.scale = self.scale_for(mon.dpi);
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
            let (x, y, corner) =
                geometry::snap(self.pos.0, self.pos.1, w, h, self.area(&mon), threshold);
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
        let dpi = crate::ui::zoomed(mon.dpi);
        let room = (
            mon.work.right - mon.work.left,
            mon.work.bottom - mon.work.top,
        );
        let (w, h, min_h) = chat::panel_size(dpi, self.chat_size, room);
        let s = dpi as f32 / 96.0;
        let gap = (chat::GAP * s).round() as i32;
        // The bubble goes above the hat.
        let mut sprite = self.sprite_rect();
        sprite.top -= self.headroom();
        let bubble = geometry::anchor_bubble(sprite, w, h, min_h, mon.work, gap, tail::size_px(s));
        chat::Placement {
            bubble,
            w,
            dpi,
            grow_left: geometry::grows_left(sprite, mon.work),
        }
    }

    /// The text's size in percent; 0 for Windows' own.
    fn set_text_size(&mut self, percent: u32) {
        if percent != self.text_size {
            self.text_size = percent;
            self.save_setting("text_size", &percent.to_string());
        }
        self.follow_text_size();
    }

    /// Show everything at the chosen text size, or Windows'.
    fn follow_text_size(&mut self) {
        let percent = match self.text_size {
            0 => crate::ui::windows_text_size(),
            p => p,
        };
        if crate::ui::set_text_size(percent) {
            tracing::info!(percent = crate::ui::text_size(), "text size");
            self.place_chat();
        }
    }

    fn set_chat_size(&mut self, size: Option<(f32, f32)>) {
        self.chat_size = size;
        let saved = size.map_or(String::new(), |(w, h)| format!("{w:.0}x{h:.0}"));
        self.save_setting("chat_size", &saved);
        self.place_chat();
    }

    /// `/text`, `/text bigger`, `/text 150`, `/text reset`
    fn text_command(&mut self, rest: &str) -> Result<String, String> {
        let now = crate::ui::text_size();
        match rest.trim_end_matches('%').to_ascii_lowercase().as_str() {
            "" => {}
            "bigger" | "big" | "+" | "up" => {
                self.set_text_size(crate::ui::next_text_size(now, true));
            }
            "smaller" | "small" | "-" | "down" => {
                self.set_text_size(crate::ui::next_text_size(now, false));
            }
            "reset" | "normal" => {
                self.set_text_size(0);
                self.set_chat_size(None);
            }
            n => {
                let n: u32 = n
                    .parse()
                    .map_err(|_| "Try `/text bigger`, `/text 150` or `/text reset`.".to_string())?;
                let near = crate::ui::TEXT_SIZES
                    .into_iter()
                    .min_by_key(|s| s.abs_diff(n));
                self.set_text_size(near.unwrap_or(100));
            }
        }
        Ok(format!(
            "**Text size:** {}%.\n\n`/text bigger`, `/text smaller` or `/text 150` changes it (or Ctrl and + or -). Drag the chat's edges, away from me, to make it bigger. `/text reset` puts both back.",
            crate::ui::text_size()
        ))
    }

    /// Re-anchor the bubble if it is open (after a drag, a DPI or work-area change).
    fn place_chat(&mut self) {
        if chat::is_open() {
            chat::place(&self.chat_placement());
        }
    }

    /// Everything typed or clicked in the chat: earn its XP (if it `earns`
    /// any), and answer it.
    fn submit_chat(&mut self, text: &str, earns: bool) -> Submitted {
        let text = text.trim();
        // Earned first, so `/xp` counts it; celebrated after, so thinking
        // about the answer doesn't cut that short.
        let party = if earns {
            self.award_message(text)
        } else {
            None
        };
        let mut done = self.answer_chat(text);
        if let Some(notes) = self.take_reward_notes() {
            match &mut done {
                Submitted::Streaming { notes: n } => n.push(notes),
                Submitted::Reply(s)
                | Submitted::WithButtons(s, _)
                | Submitted::Reset { reply: s, .. } => {
                    s.push_str("\n\n");
                    s.push_str(&notes);
                }
            }
        }
        if let Some(input) = party {
            self.feed(input);
        }
        // A command can earn some itself (`/wear`, `/treat`).
        self.show_level();
        self.touch_notes();
        if matches!(done, Submitted::Reset { .. }) {
            self.show_context(None);
        }
        done
    }

    fn award_message(&mut self, text: &str) -> Option<Input> {
        let key = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_string();
        self.earn(|store, ws, now, tz| {
            let e = littleguy_rewards::RewardEvent::Message { key: &key, text };
            littleguy_rewards::award(store, ws, &e, now, tz)
        })
    }

    fn answer_chat(&mut self, text: &str) -> Submitted {
        if text.eq_ignore_ascii_case("/new") {
            return self.new_chat();
        }
        // Answers to an approval card work while a reply is streaming.
        if let Some(answer) = parse_approval(text) {
            return Submitted::Reply(self.answer_approval(answer));
        }
        if let Some(done) = self.helper_command(text) {
            return done;
        }
        if let Some(done) = self.run_command(text) {
            return done;
        }
        if let Some(a) = self.attached.take() {
            return self.send_attached(text, a);
        }
        self.send_to_model(text, None)
    }

    /// Ask the model `question` about a dropped file or a window's picture.
    /// If it can't be sent now, it is kept for the next message.
    fn send_attached(&mut self, question: &str, a: crate::attach::Attached) -> Submitted {
        let md = littleguy_work::fmt::md;
        let Some(profile) = self.cfg.chat_profile() else {
            let reply = format!(
                "Asking about **{}** needs a model. Add one in Settings, or `/detach` to drop it.",
                md(&a.name)
            );
            self.attached = Some(a);
            return Submitted::Reply(reply);
        };
        if self.chat_turn.is_some() {
            self.attached = Some(a);
            return Submitted::Reply(
                "I'm still answering your last message. Press Stop first.".into(),
            );
        }
        let (msg, image) = a.ask(question);
        if image.is_some() && !profile.supports_images {
            return Submitted::Reply(format!(
                "This model doesn't take pictures, so I've dropped **{}**. Send it again and I'll read its text instead.",
                md(&a.name)
            ));
        }
        tracing::info!(attached = ?a, "asking about an attachment");
        self.send_to_model(&msg, image)
    }

    /// Read dropped files (the first; one at a time) on a thread.
    fn attach_files(
        &mut self,
        paths: Vec<std::path::PathBuf>,
    ) -> Option<(String, Vec<(String, String)>)> {
        let md = littleguy_work::fmt::md;
        let first = paths.first()?.clone();
        let name = first.file_name().map_or_else(
            || first.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if let Some(refused) = self.attach_refused() {
            return Some((refused, Vec::new()));
        }
        let images = self.cfg.chat_profile().is_some_and(|p| p.supports_images);
        let own = self.paths.root.clone();
        let mut note = format!("Reading **{}**...", md(&name));
        if paths.len() > 1 {
            note = format!(
                "I take one file at a time, so I'm reading **{}** first.",
                md(&name)
            );
        }
        self.attach_thread(move || crate::attach::from_file(&first, images, &own));
        Some((note, Vec::new()))
    }

    /// Take a picture of `target` on a thread. Says why not, if it can't.
    fn attach_window(&mut self, target: Option<HWND>) -> Result<String, String> {
        let md = littleguy_work::fmt::md;
        if let Some(refused) = self.attach_refused() {
            return Err(refused);
        }
        let Some(target) = target.filter(|h| unsafe { IsWindow(Some(*h)) }.as_bool()) else {
            let key = match littleguy_core::hotkey::Hotkey::parse(&self.cfg.app.screen_hotkey) {
                Ok(Some(h)) => format!("press **{h}** there"),
                _ => "come back and type `/screen`".into(),
            };
            return Err(format!(
                "Click the window you want me to look at, then {key}."
            ));
        };
        let title = crate::attach::window_title(target);
        let images = self.cfg.chat_profile().is_some_and(|p| p.supports_images);
        let hwnd = target.0 as isize;
        self.attach_thread(move || crate::attach::from_window(HWND(hwnd as *mut _), images));
        Ok(if title.is_empty() {
            "Taking a picture of that window...".into()
        } else {
            format!("Taking a picture of **{}**...", md(&title))
        })
    }

    /// Why a file or a picture can't be taken now, if it can't.
    fn attach_refused(&self) -> Option<String> {
        if self.cfg.chat_profile().is_none() {
            return Some(
                "To ask about files and windows I need a model. Add one in Settings.".into(),
            );
        }
        self.attach_busy
            .then(|| "I'm still busy with the last one. Give me a moment.".into())
    }

    fn attach_thread(
        &mut self,
        work: impl FnOnce() -> Result<crate::attach::Attached, String> + Send + 'static,
    ) {
        self.attach_busy = true;
        let out = self.attach_done.clone();
        let run = move || {
            let got = work();
            out.lock().unwrap_or_else(|e| e.into_inner()).push(got);
            post_to_sprite(WM_ATTACH);
        };
        if let Err(e) = std::thread::Builder::new()
            .name("littleguy-attach".into())
            .spawn(run)
        {
            tracing::warn!(error = %e, "could not start the attach thread");
            self.attach_busy = false;
        }
    }

    /// WM_ATTACH: what to say about it, with buttons.
    fn on_attach_done(&mut self) -> Vec<(String, Vec<(String, String)>)> {
        let md = littleguy_work::fmt::md;
        let done = std::mem::take(&mut *self.attach_done.lock().unwrap_or_else(|e| e.into_inner()));
        let mut out = Vec::new();
        for got in done {
            self.attach_busy = false;
            match got {
                Ok(a) => {
                    tracing::info!(attached = ?a, "attachment ready");
                    let detach = ("Don't send it".to_string(), "/detach".to_string());
                    let (text, buttons) = if a.screen {
                        (
                            format!(
                                "I've got a picture of **{}** ({}). Ask me about it in your next message.",
                                md(&a.name),
                                a.size()
                            ),
                            vec![
                                ("What's this?".to_string(), "What am I looking at here?".to_string()),
                                ("Any problems?".to_string(), "Do you see any errors or problems here?".to_string()),
                                detach,
                            ],
                        )
                    } else {
                        (
                            format!(
                                "I've got **{}** ({}). Ask me about it in your next message.",
                                md(&a.name),
                                a.size()
                            ),
                            vec![
                                ("Sum it up".to_string(), "Sum this up for me.".to_string()),
                                ("Explain it".to_string(), "Explain this to me.".to_string()),
                                detach,
                            ],
                        )
                    };
                    self.attached = Some(a);
                    out.push((text, buttons));
                }
                Err(e) => {
                    self.feed(Input::Error);
                    out.push((md(&e), Vec::new()));
                }
            }
        }
        out
    }

    /// `/detach`: drop what was going to go with the next message.
    fn detach_command(&mut self) -> Result<String, String> {
        match self.attached.take() {
            Some(a) => Ok(format!(
                "Dropped **{}**; it won't be sent.",
                littleguy_work::fmt::md(&a.name)
            )),
            None => Ok("Nothing is waiting to be sent.".into()),
        }
    }

    /// Send `text` (and a picture, as a `data:` URL) to the chat's model.
    fn send_to_model(&mut self, text: &str, image: Option<String>) -> Submitted {
        let Some(profile) = self.cfg.chat_profile().cloned() else {
            if image.is_some() {
                return Submitted::Reply(
                    "Asking about a picture needs a model. Add one in Settings.".into(),
                );
            }
            return Submitted::Reply(self.capture_to_inbox(text));
        };
        if self.chat_turn.is_some() {
            return Submitted::Reply(
                "I'm still answering your last message. Press Stop first.".into(),
            );
        }
        self.put_off_notes();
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
        // The conversation must exist before a tool call can be audited against it.
        let conversation = self.ensure_conversation(text);
        let tools: Option<Arc<dyn ToolExecutor>> = if profile.supports_tools {
            let local: Option<Arc<dyn ToolExecutor>> = match LocalTools::open(
                &self.paths.database(),
                &self.workspace.0,
                conversation.as_deref(),
                self.tz.clone(),
                self.tool_actions.clone(),
            ) {
                Ok(t) => Some(Arc::new(t)),
                Err(e) => {
                    tracing::warn!(error = %e, "local tools unavailable");
                    None
                }
            };
            let local = match self.notes_for(&self.workspace.0) {
                Some(notes) => Some(Arc::new(crate::notes::NotesTools {
                    base: local,
                    notes,
                    tz: self.tz.clone(),
                }) as Arc<dyn ToolExecutor>),
                None => local,
            };
            let local = match &self.calendar {
                Some(cal) => Some(Arc::new(crate::calendar::CalendarTools {
                    base: local,
                    calendar: cal.clone(),
                    tz: self.tz.clone(),
                }) as Arc<dyn ToolExecutor>),
                None => local,
            };
            self.chat_tools(local, conversation.as_deref())
        } else {
            None
        };
        // Leave room for the tool definitions and the workspace summary.
        let mut budget = profile.clone();
        let tools_tokens = tools
            .as_ref()
            .map_or(0, |t| estimate_tools_tokens(&t.specs()));
        budget.context_tokens = budget.context_tokens.saturating_sub(tools_tokens);
        if image.is_some() {
            budget.context_tokens = budget
                .context_tokens
                .saturating_sub(littleguy_agent::IMAGE_TOKENS);
        }
        let system = self.system_prompt(&profile);
        let mut request = match build_request(
            &budget,
            &system,
            instr.as_deref(),
            self.summary.as_deref(),
            &self.history,
            &UserText::new(text),
        ) {
            Ok(r) => r,
            Err(e) => {
                self.feed(Input::Error);
                return Submitted::Reply(format!("I can't send that: {e}"));
            }
        };
        if let Some(url) = image {
            request.attach_image(url);
        }
        if !request.dropped_turn_ids.is_empty() {
            self.fold_wanted = true;
            if !self.told_dropped {
                self.told_dropped = true;
                notes.push("This chat is getting long, so I'll fold its oldest messages into a short summary.".into());
            }
        }
        let key = match load_key(&profile) {
            Ok(k) => k,
            Err(msg) => {
                self.feed(Input::Error);
                return Submitted::Reply(msg);
            }
        };
        let user_id = self.save_message(MessageRole::User, text, None);
        tracing::info!(
            profile = %profile.id,
            prompt_tokens = request.estimated_prompt_tokens,
            instructions = instr.is_some(),
            tools = tools.is_some(),
            "sending chat"
        );
        let estimate = request
            .estimated_prompt_tokens
            .saturating_add(if tools.is_some() { tools_tokens } else { 0 });
        let limits = &self.cfg.limits;
        let mut job = ChatJob::new(profile, key, request)
            .with_max_tool_steps(limits.tool_steps)
            // The MCP cap applies first; this one also covers Little Guy's own tools.
            .with_max_tool_result_bytes(
                littleguy_agent::DEFAULT_MAX_TOOL_RESULT_BYTES
                    .max(limits.result_kb as usize * 1024 + 1024),
            );
        if let Some(t) = tools {
            job = job.with_tools(t);
        }
        let job = self.agent().send_chat(job);
        self.chat_turn = Some(ChatTurn {
            job,
            user: text.to_string(),
            user_id,
            notes: Vec::new(),
            reply: String::new(),
            thinking: true,
            cut_off: false,
            estimate,
            used: None,
        });
        self.feed(Input::ThinkingStarted);
        Submitted::Streaming { notes }
    }

    /// The policy plus a compact, data-labelled summary of this workspace.
    fn system_prompt(&self, profile: &ModelProfile) -> String {
        self.system_prompt_for(profile, &self.workspace.0, profile.supports_tools)
    }

    /// `tools`: the model has the notes' tools.
    fn system_prompt_for(&self, profile: &ModelProfile, workspace: &str, tools: bool) -> String {
        let max_chars = (profile.context_tokens as usize * 3 / 8).min(6000);
        let block = self.store.as_ref().map_or(String::new(), |s| {
            littleguy_work::context_block(s, workspace, Timestamp::now(), &self.tz, max_chars)
                .unwrap_or_else(|e| {
                    tracing::warn!(error = ?e, "workspace context unavailable");
                    String::new()
                })
        });
        // The notes change less often than the workspace's block, which has
        // the time in it: first, so that a server can keep what it has read.
        let room = (profile.context_tokens as usize / 2).min(2400);
        let notes = self
            .notes_for(workspace)
            .map_or(String::new(), |n| n.prompt(room, tools));
        let mut out = SYSTEM_POLICY.to_string();
        for part in [notes, block] {
            if !part.is_empty() {
                out.push_str("\n\n");
                out.push_str(&part);
            }
        }
        out
    }

    /// A slash command, run locally (no model needed). `None` when `text` is
    /// not a command.
    fn run_command(&mut self, text: &str) -> Option<Submitted> {
        // Not a command: it goes to the model (or the inbox).
        littleguy_work::parse_command(text)?.ok();
        let Some(store) = &self.store else {
            self.feed(Input::Error);
            return Some(Submitted::Reply(
                "Commands need the local database, and it isn't available.".into(),
            ));
        };
        let export_dir = self.paths.root.join("exports");
        let ctx = Ctx {
            workspace_id: &self.workspace.0,
            now: Timestamp::now(),
            tz: &self.tz,
            export_dir: Some(&export_dir),
        };
        let character = self.packs[self.current].id();
        let reply = littleguy_rewards::run_command_for(store, &ctx, character, text)
            .or_else(|| littleguy_jobs::run_command(store, &ctx, text))
            .or_else(|| littleguy_work::run_command(store, &ctx, text))?;
        tracing::info!(error = reply.is_error, "command ran");
        self.save_message(MessageRole::User, text, Some(COMMAND_META));
        self.save_message(MessageRole::Note, &reply.markdown, None);
        if reply.is_error {
            self.feed(Input::Error);
        }
        let mut switched = false;
        let mut thanks = None;
        for a in reply.actions {
            if let WorkAction::Treat { character_id, .. } = &a {
                if character_id == self.pack().id() {
                    thanks = self.pack().manifest().personality.get("treat").cloned();
                }
            }
            if let WorkAction::SwitchWorkspace { id, .. } = &a {
                self.save_setting("workspace", id);
                self.load_workspace(id);
                self.warm_mcp();
                switched = true;
            } else {
                self.apply_action(a);
            }
        }
        let mut markdown = reply.markdown;
        if text.trim().eq_ignore_ascii_case("/agenda") && !reply.is_error {
            let meetings = self.meetings_section(0, "Meetings today");
            if !meetings.is_empty() {
                markdown = format!("{meetings}\n{markdown}");
            }
        }
        if let Some(line) = thanks {
            // The pack's own words come first, as the character speaking.
            markdown = format!(
                "{}

{markdown}",
                littleguy_work::fmt::md(&line)
            );
        }
        if let Some(notes) = self.take_reward_notes() {
            markdown = format!("{markdown}\n\n{notes}");
        }
        let buttons: Vec<(String, String)> = reply
            .buttons
            .into_iter()
            .map(|b| (b.label, b.command))
            .collect();
        Some(if switched {
            Submitted::Reset {
                transcript: self.take_transcript(),
                reply: markdown,
                switched,
            }
        } else if !buttons.is_empty() {
            Submitted::WithButtons(markdown, buttons)
        } else {
            Submitted::Reply(markdown)
        })
    }

    /// The desktop's own helpers: `/watch`, `/focus`, `/digest`, `/clip`,
    /// `/remind`, the `/wardrobe` window, and the fun ones.
    /// `None` for anything else.
    fn helper_command(&mut self, text: &str) -> Option<Submitted> {
        let body = text.strip_prefix('/')?;
        let (name, rest) = match body.find(char::is_whitespace) {
            Some(i) => (&body[..i], body[i..].trim()),
            None => (body, ""),
        };
        let name = name.to_ascii_lowercase();
        // `/wardrobe list` is the list in words, below.
        if name == "wardrobe" && rest.is_empty() && self.store.is_some() {
            unsafe {
                let _ = PostMessageW(Some(self.sprite), WM_WARDROBE, WPARAM(0), LPARAM(0));
            }
            let reply = "The wardrobe is open: pick something to try on.";
            return Some(self.helper_reply(text, Ok(reply.into())));
        }
        if name == "make" && rest.is_empty() {
            unsafe {
                let _ = PostMessageW(Some(self.sprite), WM_WARDROBE, WPARAM(1), LPARAM(0));
            }
            let reply = "Choose a picture of your pet, and I'll make a character of it.";
            return Some(self.helper_reply(text, Ok(reply.into())));
        }
        if name == "clip" {
            return Some(self.clip_command(text, crate::clip::parse(rest)));
        }
        if name == "setup" {
            return Some(self.setup_command(text, rest));
        }
        let result: Result<String, String> = match name.as_str() {
            "watch" | "watches" => {
                crate::watch::parse(rest, &|p| p.is_file()).and_then(|r| self.start_watch(r))
            }
            "get" => crate::reach::parse_get(rest)
                .and_then(|d| self.start_watch(crate::watch::Request::Get(d))),
            "reach" => self.reach_command(rest),
            "notes" => crate::notes::parse(rest).and_then(|a| self.notes_command(a)),
            "update" | "updates" => crate::update::parse(rest).and_then(|a| self.update_command(a)),
            "meetings" | "meeting" | "calendar" => {
                return Some(match crate::calendar::parse(rest) {
                    Ok(a) => self.meetings_command(text, a),
                    Err(e) => self.helper_reply(text, Err(e)),
                })
            }
            "focus" => crate::focus::parse(rest).and_then(|r| self.focus_command(r)),
            "digest" => crate::digest::parse(rest).and_then(|r| self.digest_command(r)),
            "remind" | "reminder" | "reminders" => self.remind_command(rest),
            "screen" => {
                let target = HWND(LAST_OTHER.load(Ordering::Relaxed) as *mut _);
                self.attach_window((!target.is_invalid()).then_some(target))
            }
            "detach" => self.detach_command(),
            "roll" => crate::fun::roll(rest, &mut dice()),
            "flip" => Ok(crate::fun::flip(&mut dice())),
            "context" => Ok(self.context_reply()),
            "compact" => self.compact_command(rest),
            "text" => self.text_command(rest),
            "pick" => crate::fun::pick(rest, &mut dice()),
            "8ball" => Ok(crate::fun::eight_ball(&mut dice())),
            "dance" => {
                let event_id = Timestamp::now().as_nanosecond() as u64;
                self.feed(Input::Dance { event_id });
                let name = littleguy_work::fmt::md(self.pack().name());
                Ok(format!("*{name} dances!*"))
            }
            _ => return None,
        };
        tracing::info!(command = %name, error = result.is_err(), "helper command ran");
        Some(self.helper_reply(text, result))
    }

    /// `/clip ...`: what's on the clipboard, asked about or kept.
    fn clip_command(&mut self, typed: &str, req: crate::clip::Request) -> Submitted {
        use crate::clip::{Clip, Request};
        let clip = match crate::clip::read(self.sprite) {
            Ok(c) => c,
            Err(e) => return self.helper_reply(typed, Err(e)),
        };
        let images = self.cfg.chat_profile().is_some_and(|p| p.supports_images);
        if clip == Clip::Empty {
            return self.helper_reply(
                typed,
                Err("The clipboard is empty. Copy some text, or snip the screen with Win+Shift+S, then `/clip`.".into()),
            );
        }
        if let Request::Ask(q) = &req {
            if self.chat_turn.is_some() {
                return Submitted::Reply(
                    "I'm still answering your last message. Press Stop first.".into(),
                );
            }
            return match clip {
                Clip::Text(t) => {
                    tracing::info!(chars = t.chars().count(), "clipboard text to the model");
                    self.send_to_model(&crate::clip::ask_text(q, &t), None)
                }
                Clip::Image { data_url, w, h } if images => {
                    tracing::info!(w, h, bytes = data_url.len(), "clipboard picture to the model");
                    let msg = format!("{q}\n\n(A {w}x{h} picture from my clipboard is attached.)");
                    self.send_to_model(&msg, Some(data_url))
                }
                Clip::Image { .. } => self.helper_reply(
                    typed,
                    Err("The clipboard holds a picture, and this model isn't set up for pictures. If it takes them, tick \"Supports images\" for it in Settings.".into()),
                ),
                Clip::Empty => unreachable!(),
            };
        }
        let text = match (&clip, &req) {
            (Clip::Text(t), _) => t.clone(),
            (Clip::Image { w, h, .. }, Request::Peek) => {
                self.save_message(MessageRole::User, typed, Some(COMMAND_META));
                let mut reply = format!("The clipboard holds a {w}x{h} picture.");
                if !images {
                    reply.push_str(" To ask about pictures, use a model that takes them and tick \"Supports images\" for it in Settings.");
                    self.save_message(MessageRole::Note, &reply, None);
                    return Submitted::Reply(reply);
                }
                self.save_message(MessageRole::Note, &reply, None);
                return Submitted::WithButtons(
                    reply,
                    vec![("Explain it".into(), "/clip What's in this picture?".into())],
                );
            }
            (Clip::Image { .. }, _) => {
                return self.helper_reply(
                    typed,
                    Err("That needs text, and the clipboard holds a picture.".into()),
                )
            }
            (Clip::Empty, _) => unreachable!(),
        };
        let ws = self.workspace.0.clone();
        let now = now_ms();
        let md = littleguy_work::fmt::md;
        let err = |e: littleguy_store::StoreError| littleguy_work::WorkError::from(e).message();
        let result: Result<String, String> = match req {
            Request::Peek => {
                let n = text.chars().count();
                let preview = littleguy_work::fmt::clip(&text, 160);
                self.save_message(MessageRole::User, typed, Some(COMMAND_META));
                let reply = format!("The clipboard holds {n} characters: {}", md(&preview));
                self.save_message(MessageRole::Note, &reply, None);
                return Submitted::WithButtons(
                    reply,
                    vec![
                        ("Explain it".into(), "/clip Explain this.".into()),
                        ("Make a task".into(), "/clip task".into()),
                        ("Remember it".into(), "/clip remember".into()),
                        ("Journal".into(), "/clip journal".into()),
                    ],
                );
            }
            Request::Task => {
                let (title, rest) = crate::clip::split_title(&text);
                let mut new = littleguy_store::NewTask::titled(title, "clipboard");
                new.description = rest.chars().take(4000).collect();
                match &self.store {
                    Some(st) => st
                        .create_task(&ws, &new, now)
                        .map(|t| format!("Task **#{}** {}", t.seq, md(&t.title)))
                        .map_err(err),
                    None => Err("Tasks need the local database, and it isn't available.".into()),
                }
            }
            Request::Remember => match &self.store {
                Some(st) => st
                    .add_memory(&ws, text.trim(), littleguy_store::MemorySource::User, now)
                    .and_then(|m| st.set_memory_pinned(&ws, &m.id, true, now).map(|()| m))
                    .map(|m| {
                        format!(
                            "Got it, I'll keep that in mind in every chat here (**M{}**).",
                            m.seq
                        )
                    })
                    .map_err(err),
                None => Err("Memories need the local database, and it isn't available.".into()),
            },
            Request::Journal(kind) => {
                let kind = if kind.is_empty() {
                    Some(littleguy_store::JournalKind::Note)
                } else {
                    littleguy_store::JournalKind::parse(&kind.to_lowercase())
                };
                match (kind, &self.store) {
                    (None, _) => Err("Which kind? Try `/clip journal finding` (or decision, done, blocker, reference, note).".into()),
                    (_, None) => Err("The journal needs the local database, and it isn't available.".into()),
                    (Some(k), Some(st)) => match st.add_journal(
                        &ws,
                        k,
                        text.trim(),
                        littleguy_store::Evidence::User,
                        None,
                        now,
                    ) {
                        Ok(e) => {
                            let r = format!("Journal **J{}** ({})", e.seq, e.kind);
                            self.apply_action(WorkAction::JournalAdded { entry_id: e.id });
                            Ok(match self.take_reward_notes() {
                                Some(n) => format!("{r}\n\n{n}"),
                                None => r,
                            })
                        }
                        Err(e) => Err(err(e)),
                    },
                }
            }
            Request::Ask(_) => unreachable!(),
        };
        self.helper_reply(typed, result)
    }

    /// Save a helper command and its reply (an error also shows the error
    /// face).
    fn helper_reply(&mut self, typed: &str, result: Result<String, String>) -> Submitted {
        self.save_message(MessageRole::User, typed, Some(COMMAND_META));
        let reply = match result {
            Ok(r) => r,
            Err(e) => {
                self.feed(Input::Error);
                e
            }
        };
        self.save_message(MessageRole::Note, &reply, None);
        Submitted::Reply(reply)
    }

    /// Start a watch or a download (or list them, or stop one).
    fn start_watch(&mut self, mut r: crate::watch::Request) -> Result<String, String> {
        use crate::watch::Request;
        if matches!(r, Request::Run(_) | Request::Get(_)) && !self.cfg.reach.web {
            return Err("Web access is off. `/reach web on` turns it on.".into());
        }
        if let Request::Run(w) = &mut r {
            // The last one, when none is named.
            match &w.repo {
                Some(repo) => {
                    let name = repo.as_str().to_string();
                    self.save_setting("gh_repo", &name);
                }
                None => {
                    w.repo = self
                        .store
                        .as_ref()
                        .and_then(|s| s.get_setting("gh_repo").ok().flatten())
                        .and_then(|s| littleguy_reach::github::Repo::parse(&s));
                }
            }
        }
        self.watcher.handle(r)
    }

    /// `/reach`
    fn reach_command(&mut self, rest: &str) -> Result<String, String> {
        use crate::reach::Request;
        let said = match crate::reach::parse(rest, &self.paths.root)? {
            Request::Show => return Ok(crate::reach::show(&self.cfg.reach)),
            Request::Web(on) => {
                self.edit_config(|c| c.reach.web = on)?;
                format!("Web access is {}.", if on { "on" } else { "off" })
            }
            Request::Files(on) => {
                self.edit_config(|c| c.reach.files = on)?;
                format!("File access is {}.", if on { "on" } else { "off" })
            }
            Request::Allow(p) => {
                self.edit_config(|c| crate::reach::allow(&mut c.reach, &p))?;
                "Allowed.".into()
            }
            Request::Forget(text) => {
                if !crate::reach::forget(&mut self.cfg.reach.clone(), &text) {
                    return Err("That isn't allowed now. `/reach` lists what is.".into());
                }
                self.edit_config(|c| {
                    crate::reach::forget(&mut c.reach, &text);
                })?;
                "Forgotten: I'll ask again.".into()
            }
        };
        self.sync_reach();
        Ok(format!("{said}\n\n{}", crate::reach::show(&self.cfg.reach)))
    }

    /// The tools see what is allowed now.
    fn sync_reach(&self) {
        *self.reach.lock().unwrap_or_else(|e| e.into_inner()) = self.cfg.reach.clone();
    }

    /// Watches that ended (or that a tool asked for): say so in the chat and the tray, and the
    /// character looks up (or shows the error face).
    fn on_watch_done(&mut self) {
        let ws = self.workspace.0.clone();
        let asked = std::mem::take(&mut *self.watch_asks.lock().unwrap_or_else(|e| e.into_inner()));
        for r in asked {
            if let Err(e) = self.start_watch(r) {
                self.job_note(&ws, &e);
            }
        }
        for d in self.watcher.take_done() {
            tracing::info!(watch = d.n, ok = d.ok, "watch ended");
            let mut text = format!("**Watch {}** {}", d.n, d.summary);
            if !d.tail.is_empty() {
                text.push_str("\n\n```text\n");
                for l in &d.tail {
                    text.push_str(&l.replace('`', "'"));
                    text.push('\n');
                }
                text.push_str("```");
            }
            self.job_note(&ws, &text);
            self.note_event(&ws, &format!("Watch: {}", d.summary), !d.ok);
            if !self.hushed() || !d.ok {
                let plain = d.summary.replace('`', "");
                self.tray
                    .notify(if d.ok { "Done" } else { "Something went wrong" }, &plain);
            }
            self.feed(if d.ok { Input::Notify } else { Input::Error });
        }
    }

    fn load_reminders(&mut self) {
        let saved = self
            .store
            .as_ref()
            .and_then(|s| s.get_setting(crate::remind::SETTING).ok().flatten());
        self.reminders = crate::remind::Reminders::load(&saved.unwrap_or_default());
        self.arm_reminders();
    }

    fn remind_command(&mut self, rest: &str) -> Result<String, String> {
        if self.store.is_none() {
            return Err("Reminders need the local database, and it isn't available.".into());
        }
        let now = Timestamp::now();
        let req = crate::remind::parse(rest, now, &self.tz)?;
        let reply = self.reminders.handle(req, now, &self.tz)?;
        self.save_setting(crate::remind::SETTING, &self.reminders.save());
        self.arm_reminders();
        Ok(reply)
    }

    /// Set the timer for the next reminder. Timers stop while the computer
    /// sleeps, so a far one is looked at again every ten minutes.
    fn arm_reminders(&self) {
        unsafe {
            match self.reminders.next_ms() {
                Some(at) => {
                    let ms = (at - now_ms()).clamp(50, 600_000) as u32;
                    SetTimer(Some(self.sprite), TIMER_REMIND, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.sprite), TIMER_REMIND);
                }
            }
        }
    }

    /// Say the reminders that are due. They were asked for, so they show in
    /// quiet mode and a focus session too.
    fn pump_reminders(&mut self) {
        let due = self.reminders.take_due(now_ms());
        if !due.is_empty() {
            self.save_setting(crate::remind::SETTING, &self.reminders.save());
            let ws = self.workspace.0.clone();
            for r in &due {
                let what = crate::remind::what(r);
                self.job_note(&ws, &format!("**Reminder:** {what}"));
                self.note_event(&ws, &format!("Reminder: {what}"), false);
            }
            let plain: Vec<&str> = due
                .iter()
                .map(|r| match r.text.as_str() {
                    "" => "Time's up.",
                    t => t,
                })
                .collect();
            tracing::info!(count = due.len(), "reminder");
            self.tray.notify("Reminder", &plain.join("\n"));
            self.feed(Input::Notify);
        }
        self.arm_reminders();
    }

    /// Quiet mode, or a focus session: no tray pop-ups for good news.
    fn hushed(&self) -> bool {
        self.quiet || self.focus.is_some()
    }

    fn focus_command(&mut self, req: crate::focus::Request) -> Result<String, String> {
        use crate::focus::{human, Request, Session};
        match req {
            Request::Status => Ok(match &self.focus {
                Some(f) => format!(
                    "Focusing on {}: {} left of {} min. `/focus stop` ends it early.",
                    littleguy_work::fmt::md(&f.what()),
                    human(f.left()),
                    f.minutes
                ),
                None => "No focus session running. `/focus 25 write the report` starts one: I work alongside you, hold notifications, and log it when the time is up.".into(),
            }),
            Request::Stop => {
                if self.focus.is_none() {
                    return Err("There's no focus session to stop.".into());
                }
                Ok(self.end_focus(false))
            }
            Request::Start { minutes, label } => {
                if let Some(f) = &self.focus {
                    return Err(format!(
                        "Already focusing on {} ({} left). `/focus stop` first.",
                        littleguy_work::fmt::md(&f.what()),
                        human(f.left())
                    ));
                }
                let s = Session {
                    label,
                    minutes,
                    started: std::time::Instant::now(),
                };
                unsafe {
                    SetTimer(
                        Some(self.sprite),
                        TIMER_FOCUS,
                        (s.length().as_millis() as u32).max(1000),
                        None,
                    );
                }
                let reply = format!(
                    "Focus: {minutes} min on {}. I'll hold notifications and tell you when the time is up.",
                    littleguy_work::fmt::md(&s.what())
                );
                tracing::info!(minutes, "focus started");
                self.focus = Some(s);
                self.feed(Input::WorkStarted);
                self.feed(Input::SetQuiet(true));
                Ok(reply)
            }
        }
    }

    /// End the focus session (time up, or stopped): log it in the journal,
    /// celebrate a finished one. The reply text.
    fn end_focus(&mut self, finished: bool) -> String {
        unsafe {
            let _ = KillTimer(Some(self.sprite), TIMER_FOCUS);
        }
        let Some(f) = self.focus.take() else {
            return String::new();
        };
        self.feed(Input::WorkEnded);
        self.feed(Input::SetQuiet(self.quiet));
        let spent = f.started.elapsed().min(f.length());
        tracing::info!(finished, secs = spent.as_secs(), "focus ended");
        let mut text = if finished {
            format!(
                "**Focus done.** {} min on {}. Nice work; take a short break.",
                f.minutes,
                littleguy_work::fmt::md(&f.what())
            )
        } else {
            format!("Focus stopped after {}.", crate::focus::human(spent))
        };
        if spent.as_secs() < 60 {
            return text;
        }
        if finished {
            let (key, minutes) = (now_ms().to_string(), f.minutes);
            // The party is the focus session's own, below.
            let _ = self.earn(|store, ws, now, tz| {
                let e = littleguy_rewards::RewardEvent::Focus { key: &key, minutes };
                littleguy_rewards::award(store, ws, &e, now, tz)
            });
        }
        let entry = self.store.as_ref().map(|st| {
            st.add_journal(
                &self.workspace.0,
                littleguy_store::JournalKind::Done,
                &f.journal_text(spent, finished),
                littleguy_store::Evidence::User,
                None,
                now_ms(),
            )
        });
        match entry {
            Some(Ok(e)) => {
                text.push_str(&format!(" Logged as **J{}**.", e.seq));
                let id = e.id.clone();
                self.apply_action(WorkAction::JournalAdded { entry_id: id });
            }
            Some(Err(e)) => tracing::warn!(error = %e, "could not log the focus session"),
            None => {}
        }
        if let Some(notes) = self.take_reward_notes() {
            text = format!("{text}\n\n{notes}");
        }
        if finished {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            ("focus", now_ms()).hash(&mut h);
            self.feed(Input::Celebrate {
                event_id: h.finish(),
            });
        }
        text
    }

    /// Today's digest: shown, or saved in the journal (`save`).
    fn digest(&mut self, save: bool) -> littleguy_work::Reply {
        let Some(store) = &self.store else {
            return littleguy_work::Reply {
                markdown: "The digest needs the local database, and it isn't available.".into(),
                actions: Vec::new(),
                is_error: true,
                buttons: Vec::new(),
            };
        };
        let ctx = Ctx {
            workspace_id: &self.workspace.0,
            now: Timestamp::now(),
            tz: &self.tz,
            export_dir: None,
        };
        let folders = &self.cfg.digest.folders;
        let repos = crate::digest::today(folders, &littleguy_work::digest::since_iso(&ctx));
        let set = !folders.is_empty();
        let reply = if save {
            littleguy_work::digest::save(store, &ctx, &repos, set)
        } else {
            littleguy_work::digest::show(store, &ctx, &repos, set)
        };
        let ids: Vec<String> = repos.into_iter().flat_map(|r| r.ids).collect();
        self.award_commits(&ids);
        reply
    }

    fn digest_command(&mut self, req: crate::digest::Request) -> Result<String, String> {
        use crate::digest::Request;
        let show = |folders: &[std::path::PathBuf]| {
            if folders.is_empty() {
                "No digest folders yet. `/digest add C:\\path\\to\\code` adds one (a repository, or a folder of them).".to_string()
            } else {
                let mut s = String::from("**Digest folders**\n");
                for f in folders {
                    s.push_str(&format!(
                        "\n- {}",
                        littleguy_work::fmt::md(&f.display().to_string())
                    ));
                }
                s
            }
        };
        match req {
            Request::Show | Request::Save => {
                let reply = self.digest(req == Request::Save);
                if reply.is_error {
                    return Err(reply.markdown);
                }
                let mut text = reply.markdown;
                for a in reply.actions {
                    self.apply_action(a);
                }
                if let Some(notes) = self.take_reward_notes() {
                    text = format!("{text}\n\n{notes}");
                }
                Ok(text)
            }
            Request::Folders => Ok(show(&self.cfg.digest.folders)),
            Request::Add(p) => {
                if !p.is_dir() {
                    return Err(format!(
                        "I can't find the folder {}.",
                        littleguy_work::fmt::md(&p.display().to_string())
                    ));
                }
                let (repos, _) = crate::digest::find_repos(std::slice::from_ref(&p));
                self.edit_config(|c| {
                    if !c.digest.folders.contains(&p) {
                        c.digest.folders.push(p.clone());
                    }
                })?;
                let found = match repos.len() {
                    0 => " There are no git repositories in it yet.".to_string(),
                    1 => " 1 repository.".to_string(),
                    n => format!(" {n} repositories."),
                };
                Ok(format!(
                    "Added.{found}\n\n{}",
                    show(&self.cfg.digest.folders)
                ))
            }
            Request::Remove(p) => {
                if !self.cfg.digest.folders.contains(&p) {
                    return Err(
                        "That folder isn't in the digest. `/digest folders` lists them.".into(),
                    );
                }
                self.edit_config(|c| c.digest.folders.retain(|f| f != &p))?;
                Ok(format!("Removed.\n\n{}", show(&self.cfg.digest.folders)))
            }
        }
    }

    /// Change config.toml (read fresh from disk, so hand edits are kept)
    /// and the running app's copy the same way.
    fn edit_config(&mut self, f: impl Fn(&mut AppConfig)) -> Result<(), String> {
        let path = self.paths.config_file();
        let mut disk = if path.exists() {
            AppConfig::load(&path).map_err(|e| e.to_string())?
        } else {
            self.cfg.clone()
        };
        f(&mut disk);
        disk.validate().map_err(|e| e.to_string())?;
        disk.save(&path)
            .map_err(|e| format!("I couldn't save config.toml: {e}"))?;
        f(&mut self.cfg);
        settings::refresh_base(&disk);
        Ok(())
    }

    /// The first start: no model and never set up. Someone who already has a
    /// model is marked as set up, so this never shows for them.
    fn first_run(&mut self) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        if store
            .get_setting(crate::setup::SETTING)
            .ok()
            .flatten()
            .is_some()
        {
            return false;
        }
        if !self.cfg.models.is_empty() {
            self.save_setting(crate::setup::SETTING, "done");
            return false;
        }
        true
    }

    /// `/setup ...`: one step of the walkthrough, with its buttons.
    fn setup_command(&mut self, typed: &str, rest: &str) -> Submitted {
        let step = match crate::setup::parse(rest) {
            Ok(s) => s,
            Err(e) => return self.helper_reply(typed, Err(e)),
        };
        match self.setup_step(step) {
            Ok((text, buttons)) => {
                self.save_message(MessageRole::User, typed, Some(COMMAND_META));
                self.save_message(MessageRole::Note, &text, None);
                match buttons.is_empty() {
                    true => Submitted::Reply(text),
                    false => Submitted::WithButtons(text, buttons),
                }
            }
            Err(e) => self.helper_reply(typed, Err(e)),
        }
    }

    fn setup_step(
        &mut self,
        step: crate::setup::Step,
    ) -> Result<(String, Vec<(String, String)>), String> {
        use crate::setup::Step;
        let b = |label: &str, command: &str| (label.to_string(), command.to_string());
        let name = littleguy_work::fmt::md(self.pack().name());
        Ok(match step {
            Step::Start => (
                format!(
                    "Hi, I'm **{name}**! Let's get you set up. It takes a minute: who keeps you company, a model to chat with, and the notes folder. You can change all of it later in Settings."
                ),
                vec![b("Let's go", "/setup character"), b("Not now", "/setup later")],
            ),
            Step::Character(None) => {
                let mut buttons: Vec<(String, String)> = self
                    .packs
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != self.current)
                    .take(8)
                    .map(|(_, p)| b(p.name(), &format!("/setup character {}", p.id())))
                    .collect();
                buttons.insert(0, b(&format!("Keep {}", self.pack().name()), "/setup model"));
                ("Who should keep you company? Click one to see them.".into(), buttons)
            }
            Step::Character(Some(id)) => {
                if !self.packs.iter().any(|p| p.id() == id) {
                    return Err(format!("I don't know a character called {id}."));
                }
                self.set_character(&id);
                let name = littleguy_work::fmt::md(self.pack().name());
                let mut buttons = vec![b(&format!("Keep {}", self.pack().name()), "/setup model")];
                buttons.extend(
                    self.packs
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| *i != self.current)
                        .take(8)
                        .map(|(_, p)| b(p.name(), &format!("/setup character {}", p.id()))),
                );
                (format!("Here I am: **{name}**! Keep me, or try another."), buttons)
            }
            Step::Model(None) => self.setup_models(),
            Step::Model(Some((port, model))) => {
                let tools = crate::setup::check(port, &model)?;
                let taken: Vec<String> = self.cfg.models.iter().map(|m| m.id.clone()).collect();
                let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
                let profile = crate::setup::profile(port, &model, tools, &taken);
                let id = profile.id.clone();
                self.edit_config(|c| {
                    c.models.push(profile.clone());
                    c.app.chat_model = Some(id.clone());
                })?;
                self.show_context(None);
                tracing::info!(port, tools, "setup chose a local model");
                let server = crate::setup::server_name(port).unwrap_or("your model server");
                let model = littleguy_work::fmt::md(&model);
                let tools_said = if tools {
                    "It can use tools, so I can add tasks and notes for you when you ask."
                } else {
                    "I've left tools off, since I can't tell whether it handles them. If it does, tick **Supports tools** for it in Settings (Models), so I can add tasks and notes for you."
                };
                let (next, buttons) = self.setup_extras()?;
                (
                    format!("Done: I'll chat using **{model}** through {server}. {tools_said}\n\n{next}"),
                    buttons,
                )
            }
            Step::Settings => {
                unsafe {
                    let _ = PostMessageW(Some(self.sprite), WM_WARDROBE, WPARAM(2), LPARAM(0));
                }
                (
                    "Settings is open. Add your model under **Models** (its address, model name and key), save, then come back here.".into(),
                    vec![b("Next", "/setup extras")],
                )
            }
            Step::Extras => self.setup_extras()?,
            Step::Notes => {
                let said = self.notes_command(crate::notes::Ask::On)?;
                let (done, _) = self.setup_step(Step::Done)?;
                (format!("{said}\n\n{done}"), Vec::new())
            }
            Step::Done => {
                self.save_setting(crate::setup::SETTING, "done");
                let model = match self.cfg.chat_profile() {
                    Some(_) => "- Just type to chat with me.\n",
                    None => "- Without a model, what you type goes to your inbox. Add one any time in Settings, or with `/setup model`.\n",
                };
                (
                    format!(
                        "You're all set! A few things to try:\n\n{model}- Type `/` to see everything I can do.\n- `/task Call Sam tomorrow` adds a task, and `/agenda` shows what's due.\n- Outlook, your calendar, Teams and more are in Settings (the gear above).\n\n`/setup` runs this again any time."
                    ),
                    Vec::new(),
                )
            }
            Step::Later => {
                self.save_setting(crate::setup::SETTING, "later");
                (
                    "No problem. Type `/setup` whenever you want to, or open Settings (the gear above).".into(),
                    Vec::new(),
                )
            }
        })
    }

    /// The model step: what's running on this computer, as buttons.
    fn setup_models(&mut self) -> (String, Vec<(String, String)>) {
        let b = |label: &str, command: &str| (label.to_string(), command.to_string());
        let found = crate::setup::probe();
        tracing::info!(servers = found.len(), "looked for local models");
        let mut buttons = Vec::new();
        let have = self
            .cfg
            .chat_profile()
            .map(|p| littleguy_work::fmt::md(&p.id));
        if have.is_some() {
            buttons.push(b("Keep it", "/setup extras"));
        }
        let mut text = match &have {
            Some(id) => format!("Now a model to chat with. You already have **{id}** set up."),
            None => "Now a model to chat with.".to_string(),
        };
        if found.is_empty() {
            text.push_str(" I didn't find one running on this computer. You can:\n\n- install [Ollama](https://ollama.com) or [LM Studio](https://lmstudio.ai), download a model in it, and press **Look again**;\n- or add an online model with its key in Settings.");
            buttons.extend([
                b("Look again", "/setup model"),
                b("Open Settings", "/setup settings"),
            ]);
        } else {
            text.push_str(" I found these running on this computer. Pick one:");
            for f in &found {
                for m in &f.models {
                    if buttons.len() >= 8 {
                        break;
                    }
                    buttons.push(b(
                        &crate::setup::label(m, f.server),
                        &format!("/setup model {} {m}", f.port),
                    ));
                }
            }
            buttons.push(b("Online model...", "/setup settings"));
        }
        if have.is_none() {
            buttons.push(b("Skip for now", "/setup extras"));
        }
        (text, buttons)
    }

    /// The notes step, or straight to the end when notes are already on.
    fn setup_extras(&mut self) -> Result<(String, Vec<(String, String)>), String> {
        if self.cfg.notes.on {
            return self.setup_step(crate::setup::Step::Done);
        }
        Ok((
            "Last one: shall I keep notes in a folder? Plain Markdown files of what's been happening and what needs you, which you and other AI tools can read too.".into(),
            vec![
                ("Yes, keep notes".into(), "/setup notes".into()),
                ("No thanks".into(), "/setup done".into()),
            ],
        ))
    }

    /// TIMER_FOCUS: the time is up.
    fn on_focus_timer(&mut self) {
        if self
            .focus
            .as_ref()
            .is_some_and(|f| f.left() > std::time::Duration::from_secs(2))
        {
            // Woken early (timers are approximate): wait for the rest.
            let ms = self
                .focus
                .as_ref()
                .map_or(1000, |f| f.left().as_millis() as u32);
            unsafe {
                SetTimer(Some(self.sprite), TIMER_FOCUS, ms.max(1000), None);
            }
            return;
        }
        let text = self.end_focus(true);
        if text.is_empty() {
            return;
        }
        let ws = self.workspace.0.clone();
        self.job_note(&ws, &text);
        self.note_event(&ws, text.lines().next().unwrap_or_default(), false);
        if !self.quiet {
            self.tray.notify(
                "Focus done",
                text.replace("**", "").lines().next().unwrap_or_default(),
            );
        }
    }

    // ---- updates (docs/updates.md) -------------------------------------------

    /// Look for a newer release: when `asked`, or once a day if that is on.
    /// `install`: and install it.
    fn look_for_update(&mut self, asked: bool, install: bool) {
        if self.update_busy {
            return;
        }
        if !asked {
            let last = self.store.as_ref().and_then(|s| {
                let v = s.get_setting(crate::update::CHECKED).ok().flatten()?;
                v.parse::<i64>().ok()
            });
            let every = crate::update::EVERY.as_millis() as i64;
            let due = last.is_none_or(|t| now_ms() - t >= every || t > now_ms());
            if !self.cfg.update.check || !due {
                return;
            }
        }
        self.update_busy = true;
        let paths = self.paths.clone();
        self.update_thread(move || {
            crate::update::tidy(&paths);
            crate::update::Done::Checked {
                found: crate::update::check(),
                asked,
                install,
            }
        });
    }

    fn update_thread(&self, work: impl FnOnce() -> crate::update::Done + Send + 'static) {
        let out = self.update_done.clone();
        let run = move || {
            let done = work();
            out.lock().unwrap_or_else(|e| e.into_inner()).push(done);
            post_to_sprite(WM_UPDATE);
        };
        let spawned = std::thread::Builder::new()
            .name("littleguy-update".into())
            .spawn(run);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not start the update thread");
        }
    }

    /// Save the release's installer and check it, on a thread.
    fn fetch_update(&mut self, r: littleguy_reach::update::Release) {
        self.update_busy = true;
        let paths = self.paths.clone();
        self.update_thread(move || {
            let got = crate::update::fetch(&r, &paths);
            crate::update::Done::Downloaded(got.map(|p| (r, p)))
        });
    }

    /// WM_UPDATE. True when the app is to close for the installer.
    fn on_update_done(&mut self) -> bool {
        use crate::update::Done;
        let done = std::mem::take(&mut *self.update_done.lock().unwrap_or_else(|e| e.into_inner()));
        let ws = self.workspace.0.clone();
        let mut exit = false;
        for d in done {
            self.update_busy = false;
            match d {
                Done::Checked {
                    found,
                    asked,
                    install,
                } => {
                    let found = match found {
                        Ok(r) => r,
                        Err(e) => {
                            tracing::info!(why = %e, "no update found");
                            if asked {
                                let e = littleguy_work::fmt::md(&e);
                                self.job_note(&ws, &format!("I couldn't look for updates. {e}"));
                            }
                            continue;
                        }
                    };
                    self.save_setting(crate::update::CHECKED, &now_ms().to_string());
                    if found.version <= crate::update::current() {
                        self.update_found = None;
                        if asked {
                            let v = crate::update::current();
                            self.job_note(&ws, &format!("You have the newest Little Guy ({v})."));
                        }
                        continue;
                    }
                    let v = found.version.to_string();
                    tracing::info!(version = %v, "update found");
                    self.update_found = Some(found.clone());
                    if install {
                        self.job_note(&ws, &format!("Getting Little Guy {v}..."));
                        self.fetch_update(found);
                        continue;
                    }
                    let setting = |k| {
                        self.store
                            .as_ref()
                            .and_then(|s| s.get_setting(k).ok().flatten())
                    };
                    let skipped = setting(crate::update::SKIP).as_deref() == Some(v.as_str());
                    let told = setting(crate::update::TOLD).as_deref() == Some(v.as_str());
                    if asked || (!skipped && !told) {
                        self.job_note(&ws, &crate::update::out(&found));
                        self.save_setting(crate::update::TOLD, &v);
                        if !asked && !self.quiet {
                            self.tray.notify(
                                "Little Guy update",
                                &format!("Version {v} is out. Right-click me to install it."),
                            );
                        }
                    }
                }
                Done::Downloaded(Err(e)) => {
                    tracing::warn!(error = %e, "update not downloaded");
                    let e = littleguy_work::fmt::md(&e);
                    self.job_note(&ws, &format!("I couldn't get the update. {e}"));
                    self.feed(Input::Error);
                }
                Done::Downloaded(Ok((r, installer))) => {
                    if self.chat_turn.is_some() || !self.active_runs.is_empty() {
                        let note = format!(
                            "Little Guy {} is ready to install. I'll do it when you say `/update install` (something is still running).",
                            r.version
                        );
                        self.job_note(&ws, &note);
                        continue;
                    }
                    tracing::info!(version = %r.version, "installing update");
                    self.job_note(
                        &ws,
                        &format!("Installing Little Guy {}. Back in a moment!", r.version),
                    );
                    crate::update::install_after_exit(&installer);
                    exit = true;
                }
            }
        }
        exit
    }

    // ---- the calendar ------------------------------------------------------

    /// Read the calendar now (and every 15 minutes) while it's on; forget it
    /// when it's turned off.
    fn sync_calendar(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.sprite), TIMER_CALENDAR);
            let _ = KillTimer(Some(self.sprite), TIMER_MEETING);
        }
        if !self.cfg.calendar.on {
            if self.calendar.take().is_some() {
                tracing::info!("calendar off");
                self.touch_notes();
            }
            self.calendar_trouble = None;
            return;
        }
        self.read_calendar();
    }

    /// TIMER_CALENDAR: read it on a thread.
    fn read_calendar(&mut self) {
        if !self.cfg.calendar.on {
            return;
        }
        unsafe {
            SetTimer(
                Some(self.sprite),
                TIMER_CALENDAR,
                crate::calendar::EVERY_MS,
                None,
            );
        }
        if self.calendar_busy {
            return;
        }
        self.calendar_busy = true;
        let (cfg, out) = (self.cfg.calendar.clone(), self.calendar_done.clone());
        let run = move || {
            let got = match crate::calendar::source(&cfg) {
                Ok(Some(src)) => crate::calendar::load(src, &|| false),
                Ok(None) => Err("There's no calendar to read: give its link or an .ics file in Settings, under Calendar.".into()),
                Err(e) => Err(e),
            };
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(got);
            post_to_sprite(WM_CALENDAR);
        };
        let spawned = std::thread::Builder::new()
            .name("littleguy-calendar".into())
            .spawn(run);
        if let Err(e) = spawned {
            self.calendar_busy = false;
            tracing::warn!(error = %e, "could not start the calendar thread");
        }
    }

    /// WM_CALENDAR: keep what was read, or say once what went wrong.
    fn on_calendar_done(&mut self) {
        let got = self
            .calendar_done
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let Some(got) = got else { return };
        self.calendar_busy = false;
        if !self.cfg.calendar.on {
            return;
        }
        match got {
            Ok(cal) => {
                tracing::info!(events = cal.len(), "calendar read");
                self.calendar_trouble = None;
                self.calendar = Some(Arc::new(cal));
                if self.meeting_lines() != self.calendar_noted {
                    self.touch_notes();
                }
            }
            // The reasons never hold the link.
            Err(e) => {
                tracing::warn!(error = %e, "calendar not read");
                if self.calendar_trouble.as_deref() != Some(e.as_str()) {
                    let ws = self.workspace.0.clone();
                    self.job_note(&ws, &format!("**Calendar:** {e}"));
                    self.calendar_trouble = Some(e);
                }
            }
        }
        self.arm_meetings();
    }

    /// Today's and tomorrow's meetings (one just after midnight counts).
    fn coming_meetings(&self) -> Vec<littleguy_calendar::Meeting> {
        let Some(cal) = &self.calendar else {
            return Vec::new();
        };
        let now = Timestamp::now();
        let mut list = crate::calendar::day(cal, now, &self.tz, 0);
        list.extend(crate::calendar::day(cal, now, &self.tz, 1));
        list
    }

    /// Today's meetings for the notes.
    fn meeting_lines(&self) -> Vec<String> {
        let Some(cal) = &self.calendar else {
            return Vec::new();
        };
        crate::calendar::day(cal, Timestamp::now(), &self.tz, 0)
            .iter()
            .map(|m| crate::calendar::plain(m, &self.tz))
            .collect()
    }

    /// The day's meetings under `title`; empty if there are none (or no
    /// calendar).
    fn meetings_section(&self, days: i64, title: &str) -> String {
        let Some(cal) = &self.calendar else {
            return String::new();
        };
        let now = Timestamp::now();
        let list = crate::calendar::day(cal, now, &self.tz, days);
        crate::calendar::section(title, &list, now, &self.tz)
    }

    /// One timer, for the next nudge.
    fn arm_meetings(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.sprite), TIMER_MEETING);
        }
        let list = self.coming_meetings();
        let (now, minutes) = (Timestamp::now(), self.cfg.calendar.nudge_minutes);
        let ms = if !crate::calendar::due(&list, now, minutes, &self.calendar_told).is_empty() {
            100
        } else {
            match crate::calendar::next_nudge(&list, now, minutes) {
                Some(at) => (at.as_millisecond() - now.as_millisecond())
                    .clamp(1000, i64::from(crate::calendar::EVERY_MS))
                    as u32,
                None => return,
            }
        };
        unsafe {
            SetTimer(Some(self.sprite), TIMER_MEETING, ms, None);
        }
    }

    /// TIMER_MEETING: say which meetings are about to start. They were
    /// asked for, so they show in quiet mode and a focus session too.
    fn pump_meetings(&mut self) {
        let list = self.coming_meetings();
        let now = Timestamp::now();
        let minutes = self.cfg.calendar.nudge_minutes;
        let due: Vec<littleguy_calendar::Meeting> =
            crate::calendar::due(&list, now, minutes, &self.calendar_told)
                .into_iter()
                .cloned()
                .collect();
        if !due.is_empty() {
            // Only this day's and the next's are kept.
            let keep: BTreeSet<String> = list.iter().map(|m| m.key()).collect();
            self.calendar_told.retain(|k| keep.contains(k));
            let ws = self.workspace.0.clone();
            for m in &due {
                self.calendar_told.insert(m.key());
                self.job_note(&ws, &crate::calendar::nudge(m, now, &self.tz));
            }
            tracing::info!(count = due.len(), "meeting nudge");
            let titles: Vec<&str> = due.iter().map(|m| m.title.as_str()).collect();
            self.tray.notify("Meeting soon", &titles.join("\n"));
            self.feed(Input::Notify);
        }
        self.arm_meetings();
    }

    /// `/meetings ...`.
    fn meetings_command(&mut self, typed: &str, ask: crate::calendar::Ask) -> Submitted {
        use crate::calendar::Ask;
        let off = "The calendar is off. Turn it on in Settings, under Calendar, with your calendar's link or an .ics file.";
        let said: Result<String, String> = match ask {
            Ask::On | Ask::Off => {
                let on = ask == Ask::On;
                let set = !on || self.cfg.calendar.file.is_some() || crate::calendar::has_link();
                if !set {
                    Err("Give your calendar's link or an .ics file in Settings, under Calendar, first.".into())
                } else {
                    self.edit_config(|c| c.calendar.on = on).map(|()| {
                        self.sync_calendar();
                        match on {
                            true => "The calendar is on: I'll read it now and every 15 minutes, and tell you before a meeting.".into(),
                            false => "The calendar is off. I won't read it.".into(),
                        }
                    })
                }
            }
            _ if !self.cfg.calendar.on => Err(off.into()),
            Ask::Update => {
                self.read_calendar();
                Ok("Reading the calendar again.".into())
            }
            _ if self.calendar.is_none() => Err(match &self.calendar_trouble {
                Some(e) => e.clone(),
                None => "I haven't read the calendar yet. Give me a moment.".into(),
            }),
            Ask::Join => {
                let today = self
                    .calendar
                    .as_ref()
                    .map(|c| crate::calendar::day(c, Timestamp::now(), &self.tz, 0))
                    .unwrap_or_default();
                match crate::calendar::to_join(&today, Timestamp::now()) {
                    Some(m) => {
                        let link = m.join.clone().unwrap_or_default();
                        open_meeting(&link);
                        Ok(format!(
                            "Opening the {} link for **{}**.",
                            littleguy_calendar::join::service(&link),
                            littleguy_work::fmt::md(&m.title)
                        ))
                    }
                    None => Err("There's no meeting with a link on now or later today.".into()),
                }
            }
            Ask::Today | Ask::Tomorrow => {
                let (days, title) = match ask {
                    Ask::Tomorrow => (1, "Tomorrow"),
                    _ => (0, "Today"),
                };
                let s = self.meetings_section(days, title);
                Ok(match s.is_empty() {
                    true => format!("No meetings {}.", title.to_lowercase()),
                    false if days == 0 => {
                        format!("{s}\n`/meetings join` opens the next one's link.")
                    }
                    false => s,
                })
            }
        };
        tracing::info!(error = said.is_err(), "meetings command ran");
        self.helper_reply(typed, said)
    }

    /// `/update`
    fn update_command(&mut self, ask: crate::update::Ask) -> Result<String, String> {
        use crate::update::Ask;
        match ask {
            Ask::On | Ask::Off => {
                let on = ask == Ask::On;
                self.edit_config(|c| c.update.check = on)?;
                Ok(match on {
                    true => "I'll look for updates once a day.".into(),
                    false => "I won't look for updates by myself. `/update` still looks.".into(),
                })
            }
            _ if self.update_busy => Err("I'm already on it.".into()),
            Ask::Check => {
                self.look_for_update(true, false);
                Ok("Looking for updates...".into())
            }
            Ask::Install => match self.update_found.clone() {
                Some(r) => {
                    self.fetch_update(r.clone());
                    Ok(format!("Getting Little Guy {}...", r.version))
                }
                None => {
                    self.look_for_update(true, true);
                    Ok("Looking for updates...".into())
                }
            },
            Ask::Skip => {
                let Some(r) = &self.update_found else {
                    return Err("There's no update to skip. `/update` looks for one.".into());
                };
                let v = r.version.to_string();
                self.save_setting(crate::update::SKIP, &v);
                self.save_setting(crate::update::TOLD, &v);
                Ok(format!("I'll skip {v}, and tell you about the next one."))
            }
        }
    }

    /// The tray's "Install update" item, if there is one.
    fn update_label(&self) -> Option<String> {
        let r = self.update_found.as_ref()?;
        let v = r.version.to_string();
        let skipped = self
            .store
            .as_ref()
            .and_then(|s| s.get_setting(crate::update::SKIP).ok().flatten());
        (skipped.as_deref() != Some(v.as_str())).then(|| format!("Install update {v}"))
    }

    // ---- notes (docs/notes.md) ---------------------------------------------

    /// A workspace's notes, if they are kept.
    fn notes_for(&self, workspace: &str) -> Option<littleguy_notes::Notes> {
        crate::notes::open(self.store.as_ref()?, &self.cfg.notes, workspace)
    }

    /// Notes may have been turned on or off, or moved.
    fn sync_notes(&mut self) {
        const SETTING: &str = "notes_on";
        let on = self.cfg.notes.on;
        let Some(store) = &self.store else { return };
        let was = store.get_setting(SETTING).ok().flatten();
        let was = was.as_deref() == Some("true");
        if on && !was {
            // What was said before they were kept stays out of them.
            for w in store.list_workspaces().unwrap_or_default() {
                if let Err(e) = crate::notes::set_upto(store, &w.id, now_ms()) {
                    tracing::warn!(error = %e, "could not start the notes");
                }
            }
        }
        if on != was {
            tracing::info!(on, "notes");
            self.save_setting(SETTING, if on { "true" } else { "false" });
        }
        if !on || !self.cfg.notes.recap {
            self.put_off_notes();
            unsafe {
                let _ = KillTimer(Some(self.sprite), TIMER_RECAP);
            }
        }
        if !on {
            self.notes_events.clear();
            unsafe {
                let _ = KillTimer(Some(self.sprite), TIMER_NOTES);
            }
            return;
        }
        self.notes_trouble.clear();
        self.touch_notes();
        self.arm_recap(RECAP_MS);
    }

    /// Something in the notes may have changed: bring them up to date soon.
    fn touch_notes(&self) {
        if self.cfg.notes.on {
            unsafe {
                SetTimer(Some(self.sprite), TIMER_NOTES, NOTES_MS, None);
            }
        }
    }

    /// Something happened.
    fn note_event(&mut self, workspace: &str, text: &str, heads_up: bool) {
        if !self.cfg.notes.on {
            return;
        }
        let at = crate::notes::stamp(Timestamp::now(), &self.tz);
        let e = crate::notes::event(at, text, heads_up);
        self.notes_events.push((workspace.to_string(), e));
        self.touch_notes();
    }

    /// TIMER_NOTES: bring the pages up to date, on a thread.
    fn pump_notes(&mut self) {
        if !self.cfg.notes.on || self.store.is_none() {
            return;
        }
        let events = std::mem::take(&mut self.notes_events);
        let mut all = vec![self.workspace.0.clone()];
        for (ws, _) in &events {
            if !all.contains(ws) {
                all.push(ws.clone());
            }
        }
        let (cfg, tz) = (self.cfg.notes.clone(), self.tz.clone());
        let here = self.workspace.0.clone();
        let meetings = self.meeting_lines();
        self.calendar_noted = meetings.clone();
        self.notes_thread(move |store| {
            let store = match store {
                Ok(s) => s,
                Err(e) => return NotesDone::Refreshed(events, Err(e)),
            };
            let done = all.iter().try_for_each(|ws| {
                let these: Vec<_> = events
                    .iter()
                    .filter(|(w, _)| w == ws)
                    .map(|(_, e)| e.clone())
                    .collect();
                let m: &[String] = if *ws == here { &meetings } else { &[] };
                crate::notes::refresh(store, &cfg, ws, &these, m, Timestamp::now(), &tz)
            });
            NotesDone::Refreshed(events, done)
        });
    }

    /// Run `work` on a thread, with a database connection of its own.
    fn notes_thread(
        &self,
        work: impl FnOnce(Result<&Store, String>) -> NotesDone + Send + 'static,
    ) {
        let (db, out) = (self.paths.database(), self.notes_done.clone());
        let run = move || {
            let store = Store::open(&db).map_err(|e| e.to_string());
            let done = work(store.as_ref().map_err(Clone::clone));
            out.lock().unwrap_or_else(|e| e.into_inner()).push(done);
            post_to_sprite(WM_NOTES);
        };
        let spawned = std::thread::Builder::new()
            .name("littleguy-notes".into())
            .spawn(run);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not start the notes' thread");
        }
    }

    /// WM_NOTES: the thread is done.
    fn on_notes_done(&mut self) {
        let done = std::mem::take(&mut *self.notes_done.lock().unwrap_or_else(|e| e.into_inner()));
        for d in done {
            match d {
                NotesDone::Refreshed(_, Ok(())) => self.notes_trouble.clear(),
                NotesDone::Refreshed(mut events, Err(e)) => {
                    // For next time, but not for ever.
                    events.append(&mut self.notes_events);
                    events.truncate(200);
                    self.notes_events = events;
                    self.say_notes_trouble(e);
                }
                NotesDone::Filed(r) => {
                    let Some(n) = self.notes_job.take() else {
                        continue;
                    };
                    match r {
                        Ok(()) => {
                            tracing::info!("chat written up");
                            if n.asked {
                                let said =
                                    "The notes are up to date: `/notes` shows what needs you.";
                                self.job_note(&n.workspace, said);
                            }
                            // There may be more.
                            self.arm_recap(10_000);
                        }
                        Err(e) => self.say_notes_trouble(e),
                    }
                }
            }
        }
    }

    fn say_notes_trouble(&mut self, e: String) {
        tracing::warn!(error = %e, "notes");
        if self.notes_trouble != e {
            let ws = self.workspace.0.clone();
            let said = format!(
                "I couldn't update the notes. {}",
                littleguy_work::fmt::md(&e)
            );
            self.job_note(&ws, &said);
            self.notes_trouble = e;
        }
    }

    /// Write up what has been said, once it is quiet for `ms`.
    fn arm_recap(&self, ms: u32) {
        if self.cfg.notes.on && self.cfg.notes.recap {
            unsafe {
                SetTimer(Some(self.sprite), TIMER_RECAP, ms, None);
            }
        }
    }

    /// The model is needed for something else. The write-up waits its turn.
    fn put_off_notes(&mut self) {
        if let Some(job) = self.notes_job.as_ref().and_then(|n| n.job) {
            self.notes_job = None;
            if let Some(a) = &self.agent {
                a.cancel(job);
            }
            self.arm_recap(RECAP_MS);
        }
    }

    /// TIMER_RECAP
    fn on_recap_timer(&mut self) {
        if !self.cfg.notes.recap {
            return;
        }
        if let Err(e) = self.write_up(false) {
            tracing::info!(why = %e, "chat not written up");
        }
    }

    /// Have the model write up the talk that isn't yet: `asked` by the user,
    /// or when it is quiet.
    fn write_up(&mut self, asked: bool) -> Result<String, String> {
        if !self.cfg.notes.on {
            return Err("Notes are off.".into());
        }
        if let Some(n) = &mut self.notes_job {
            n.asked |= asked;
            return Ok("I'm writing it up now.".into());
        }
        let busy = self.chat_turn.is_some()
            || self.summary_job.is_some()
            || self
                .active_runs
                .iter()
                .any(|r| matches!(r.kind, RunKind::Prompt { .. }));
        if busy {
            self.arm_recap(60_000);
            return Err("I'm busy with something else just now. Try again in a minute.".into());
        }
        let Some(profile) = self.cfg.chat_profile().cloned() else {
            return Err("Writing up a chat needs a model. Add one in Settings.".into());
        };
        let Some(store) = &self.store else {
            return Err("Notes need the local database, and it isn't available.".into());
        };
        let mut all = vec![self.workspace.0.clone()];
        if !asked {
            let others = store.list_workspaces().unwrap_or_default().into_iter();
            let others = others.filter(|w| !w.archived && w.id != self.workspace.0);
            all.extend(others.map(|w| w.id));
        }
        let room = crate::notes::room(&profile);
        let mut found = None;
        for ws in all {
            let since = crate::notes::upto(store, &ws);
            let talk = crate::notes::talk(store, &ws, since, room, asked, &self.tz)?;
            if let Some(t) = talk {
                found = Some((ws, t));
                break;
            }
        }
        let Some((ws, talk)) = found else {
            return Ok("There's nothing new to write up.".into());
        };
        let Some(notes) = self.notes_for(&ws) else {
            return Err("I can't find the notes folder.".into());
        };
        let key = load_key(&profile)?;
        let shown = notes.heads_up();
        let request = crate::notes::recap_request(&profile, &talk, &shown, &notes.topics());
        tracing::info!(
            prompt_tokens = request.estimated_prompt_tokens,
            "writing up a chat"
        );
        let job = self.agent().send_summary(profile, key, request);
        self.notes_job = Some(NotesJob {
            job: Some(job),
            workspace: ws,
            shown,
            upto: talk.upto,
            asked,
        });
        Ok("I'm writing it up now.".into())
    }

    /// The model's write-up of a chat: file it.
    fn on_recap(&mut self, answer: Result<String, String>) {
        let answer = answer.and_then(|a| match a.trim().is_empty() {
            true => Err("the model's answer was empty".into()),
            false => Ok(a),
        });
        let Some(n) = &mut self.notes_job else { return };
        n.job = None;
        let answer = match answer {
            Ok(a) => a,
            Err(e) => {
                // Tried again after the next chat.
                tracing::warn!(error = %e, "chat not written up");
                let Some(n) = self.notes_job.take() else {
                    return;
                };
                if n.asked {
                    let e = littleguy_work::fmt::md(&e);
                    self.job_note(&n.workspace, &format!("I couldn't write that up: {e}"));
                }
                return;
            }
        };
        let (ws, shown, upto) = (n.workspace.clone(), n.shown.clone(), n.upto);
        let at = crate::notes::stamp_ms(upto, &self.tz);
        let notes = self.notes_for(&ws);
        self.notes_thread(move |store| {
            let file = || {
                if let Some(notes) = notes {
                    notes.file(&crate::notes::recap(&answer), &shown, &at)?;
                }
                crate::notes::set_upto(store?, &ws, upto)
            };
            NotesDone::Filed(file())
        });
    }

    /// `/notes`
    fn notes_command(&mut self, ask: crate::notes::Ask) -> Result<String, String> {
        use crate::notes::Ask;
        let turn = match ask {
            Ask::On => Some(true),
            Ask::Off => Some(false),
            _ => None,
        };
        if let Some(on) = turn {
            if on {
                let dir = crate::notes::root(&self.cfg.notes);
                let dir =
                    dir.ok_or("I can't find your user folder. Choose a folder in Settings.")?;
                let dir = dir.display().to_string();
                crate::notes::check_folder(&dir, &self.paths.root)
                    .map_err(|e| format!("I can't keep notes in {dir}: {e}."))?;
            }
            self.edit_config(|c| c.notes.on = on)?;
            self.sync_notes();
        }
        let Some(notes) = self.notes_for(&self.workspace.0) else {
            return match turn {
                Some(false) => Ok("I've stopped keeping notes. What's there stays.".into()),
                _ => Err("Notes are off. `/notes on` (or Settings) turns them on: a folder of what's been happening and what needs you.".into()),
            };
        };
        let now = crate::notes::stamp(Timestamp::now(), &self.tz);
        match ask {
            Ask::On => Ok(format!(
                "I'll keep notes in {} from now on. `/notes` shows what needs you, `/notes open` opens the folder, and `/notes off` stops.",
                crate::mcp_glue::code(&notes.dir().display().to_string())
            )),
            Ask::Off => Err("I couldn't turn notes off.".into()),
            Ask::Show => Ok(crate::notes::show(&notes)),
            Ask::Today => Ok(crate::notes::today(&notes, &now)),
            Ask::Open => {
                std::fs::create_dir_all(notes.dir())
                    .map_err(|e| format!("I can't open the notes folder: {e}"))?;
                unsafe {
                    let _ = PostMessageW(Some(self.sprite), WM_NOTES, WPARAM(1), LPARAM(0));
                }
                Ok("Here are the notes.".into())
            }
            Ask::Update => self.write_up(true),
            Ask::Add(t) => notes.write("now", &t, false, &now).map(|s| format!("{s}.")),
            Ask::Done(which) => {
                let heads = notes.heads_up();
                let gone: Option<Vec<String>> = which
                    .iter()
                    .map(|n| heads.get(n.checked_sub(1)?).cloned())
                    .collect();
                let gone = gone.ok_or("There's no heads-up with that number. `/notes` lists them.")?;
                notes.settle(&gone, &now)?;
                Ok(crate::notes::show(&notes))
            }
        }
    }

    /// `/new`: start an empty conversation; the old one stays saved.
    fn new_chat(&mut self) -> Submitted {
        if self.chat_turn.is_some() {
            return Submitted::Reply("I'm still answering. Press Stop first.".into());
        }
        self.reset_conversation();
        self.transcript_stale = false;
        self.attached = None;
        Submitted::Reset {
            transcript: Vec::new(),
            reply: format!(
                "New chat in **{}**. The last one is still saved, and `/search` finds it.",
                littleguy_work::fmt::md(&self.workspace.1)
            ),
            switched: false,
        }
    }

    fn reset_conversation(&mut self) {
        self.conversation = None;
        self.history.clear();
        self.history_ids.clear();
        self.summary = None;
        self.fold_wanted = false;
        self.summary_job = None;
        self.compact_asked = false;
        self.told_dropped = false;
    }

    /// Make `id` the current workspace and load its latest conversation.
    fn load_workspace(&mut self, id: &str) {
        self.reset_conversation();
        self.transcript_stale = true;
        let Some(store) = &self.store else {
            self.workspace = (id.to_string(), "General".to_string());
            return;
        };
        let name = store
            .get_workspace(id)
            .ok()
            .flatten()
            .map_or_else(|| "General".to_string(), |w| w.name);
        self.workspace = (id.to_string(), name);
        let latest = match store.list_conversations(id, 1) {
            Ok(mut v) => v.pop(),
            Err(e) => {
                tracing::warn!(error = %e, "could not list conversations");
                None
            }
        };
        let Some(conv) = latest else { return };
        let msgs = store
            .messages_after(id, &conv.id, conv.summary_upto_message_id.as_deref())
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "could not load messages");
                Vec::new()
            });
        self.conversation = Some(conv.id);
        self.summary = conv.summary;
        for m in msgs {
            let role = match m.role {
                MessageRole::User if m.meta.as_deref() != Some(COMMAND_META) => Role::User,
                MessageRole::Assistant => Role::Assistant,
                _ => continue,
            };
            self.push_turn(role, m.text, m.id);
        }
        tracing::info!(
            turns = self.history.len(),
            summary = self.summary.is_some(),
            "conversation loaded"
        );
    }

    /// The open conversation as the panel shows it (recent messages only).
    fn take_transcript(&mut self) -> Vec<(bool, String)> {
        self.transcript_stale = false;
        let (Some(store), Some(conv)) = (&self.store, &self.conversation) else {
            return Vec::new();
        };
        store
            .recent_messages(&self.workspace.0, conv, TRANSCRIPT_MESSAGES)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| match m.role {
                MessageRole::User => Some((true, m.text)),
                MessageRole::Assistant | MessageRole::Note => Some((false, m.text)),
                MessageRole::Tool => None,
            })
            .collect()
    }

    /// The open conversation's id, creating it (titled from `first`) if needed.
    fn ensure_conversation(&mut self, first: &str) -> Option<String> {
        if self.conversation.is_none() {
            let store = self.store.as_ref()?;
            let title = littleguy_work::fmt::clip(first.lines().next().unwrap_or(""), 60);
            match store.create_conversation(&self.workspace.0, &title, now_ms()) {
                Ok(c) => self.conversation = Some(c.id),
                Err(e) => {
                    tracing::warn!(error = %e, "could not start a conversation");
                    return None;
                }
            }
        }
        self.conversation.clone()
    }

    /// Save a message in the open conversation; returns its id ("" if not saved).
    fn save_message(&mut self, role: MessageRole, text: &str, meta: Option<&str>) -> String {
        let Some(conv) = self.ensure_conversation(text) else {
            return String::new();
        };
        let Some(store) = &self.store else {
            return String::new();
        };
        match store.add_message(&self.workspace.0, &conv, role, text, meta, now_ms()) {
            Ok(m) => m.id,
            Err(e) => {
                tracing::warn!(error = %e, "could not save a message");
                String::new()
            }
        }
    }

    /// A follow-up from a command or a tool call.
    fn apply_action(&mut self, a: WorkAction) {
        let party = self.award(&a);
        match a {
            WorkAction::TaskCompleted { task_id } => {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                task_id.hash(&mut h);
                self.feed(party.unwrap_or(Input::Celebrate {
                    event_id: h.finish(),
                }));
                return;
            }
            WorkAction::Treat {
                character_id,
                count,
            } => {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                ("treat", &character_id, count).hash(&mut h);
                self.feed(party.unwrap_or(Input::Celebrate {
                    event_id: h.finish(),
                }));
                return;
            }
            WorkAction::WardrobeChanged { character_id } => {
                if character_id == self.pack().id() {
                    self.rebuild_outfit();
                    self.draw();
                    self.place_chat();
                    self.show_level();
                }
            }
            WorkAction::JournalAdded { .. } | WorkAction::ReportDrafted => {}
            // The run is already queued; JobsChanged: a schedule changed.
            WorkAction::RunJob { .. } | WorkAction::JobsChanged => self.pump_jobs(),
            WorkAction::RunScript { script_id } => {
                let ws = self.workspace.0.clone();
                self.start_script(None, &ws, &script_id);
            }
            WorkAction::SwitchWorkspace { .. } => {
                // Only `/ws` switches; a tool never does.
            }
            WorkAction::FileWritten { path } => {
                tracing::info!(path = %path.display(), "file written");
            }
        }
        if let Some(input) = party {
            self.feed(input);
        }
    }

    // ---- MCP -----------------------------------------------------------------

    /// True when a server is set up for the open workspace.
    fn mcp_here(&self) -> bool {
        self.cfg
            .mcp_servers
            .iter()
            .any(|s| s.allowed_in(&self.workspace.0))
    }

    /// The hub, started (with the model client's runtime) on first use.
    fn mcp_hub(&mut self) -> littleguy_mcp::McpHub {
        if let Some(h) = &self.mcp {
            return h.clone();
        }
        let rt = self.agent().runtime();
        let hub = littleguy_mcp::McpHub::new(
            rt,
            self.cfg.mcp_servers.clone(),
            littleguy_mcp::HubOptions {
                call_timeout: call_timeout(&self.cfg.limits),
                ..Default::default()
            },
        );
        hub.set_on_change(|| post_to_sprite(WM_MCP));
        tracing::info!(servers = self.cfg.mcp_servers.len(), "MCP hub started");
        self.mcp = Some(hub.clone());
        hub
    }

    /// Connect the open workspace's servers in the background, so their
    /// tools are ready for the first message.
    fn warm_mcp(&mut self) {
        if self.mcp_here() {
            let ws = self.workspace.0.clone();
            self.mcp_hub().warm(&ws);
        }
    }

    /// Settings were saved: new server list, and removed servers' sign-ins
    /// deleted.
    fn update_mcp(&mut self, removed: &[String]) {
        // A hub not started yet gets the limits when it starts.
        if self.mcp.is_none() && removed.is_empty() {
            self.warm_mcp();
            return;
        }
        let hub = self.mcp_hub();
        hub.update_servers(self.cfg.mcp_servers.clone());
        hub.set_call_timeout(call_timeout(&self.cfg.limits));
        for id in removed {
            match hub.forget_server(id) {
                Ok(true) => tracing::info!(server = %id, "removed server's sign-in deleted"),
                Ok(false) => {}
                Err(e) => tracing::warn!(server = %id, error = %e, "could not delete a sign-in"),
            }
        }
        self.warm_mcp();
    }

    /// The chat's tools: Little Guy's own, the web and files, and the MCP
    /// servers this workspace uses. What they change is asked about first,
    /// through the chat card.
    fn chat_tools(
        &mut self,
        local: Option<Arc<dyn ToolExecutor>>,
        conversation: Option<&str>,
    ) -> Option<Arc<dyn ToolExecutor>> {
        let reach = self.cfg.reach.web || self.cfg.reach.files;
        if !reach && !self.mcp_here() {
            return local;
        }
        let audit = match littleguy_mcp::StoreAudit::open(&self.paths.database()) {
            Ok(a) => Arc::new(a),
            Err(e) => {
                tracing::warn!(error = %e, "audit unavailable; outside tools left out");
                return local;
            }
        };
        let gate = Arc::new(crate::mcp_glue::ChatGate::new(
            self.sprite,
            WM_APPROVAL,
            self.approval.clone(),
        ));
        let mut tools = local;
        if reach {
            self.sync_reach();
            let asks = self.watch_asks.clone();
            tools = Some(Arc::new(ReachTools {
                base: tools,
                allowed: self.reach.clone(),
                gate: gate.clone(),
                audit: audit.clone(),
                workspace: self.workspace.0.clone(),
                conversation: conversation.map(str::to_string),
                own: self.paths.root.clone(),
                start: Arc::new(move |r| {
                    asks.lock().unwrap_or_else(|e| e.into_inner()).push(r);
                    post_to_sprite(WM_WATCH);
                }),
                answer_ms: answer_ms(&self.cfg.limits),
            }));
        }
        if self.mcp_here() {
            let hub = self.mcp_hub();
            let limits = &self.cfg.limits;
            tools = Some(Arc::new(
                littleguy_mcp::McpExecutor::new(
                    hub,
                    tools,
                    gate,
                    audit,
                    &self.workspace.0,
                    conversation,
                )
                .with_approval_ttl_ms(answer_ms(limits))
                .with_max_result_bytes(limits.result_kb as usize * 1024),
            ));
        }
        tools
    }

    /// The gate posted: show the new card (with its buttons), or say the old
    /// one lapsed.
    fn approval_changed(&mut self) -> Option<(String, Vec<(String, String)>)> {
        let current = self
            .approval
            .lock()
            .ok()
            .and_then(|s| s.as_ref().map(|p| p.req.clone()));
        match current {
            Some(req) if self.approval_shown.as_deref() != Some(&req.id) => {
                self.approval_shown = Some(req.id.clone());
                let at = Timestamp::from_millisecond(req.expires_ms)
                    .map(|t| self.tz.to_datetime(t).strftime("%H:%M").to_string())
                    .unwrap_or_else(|_| "in five minutes".into());
                let card = crate::mcp_glue::card(&req, &at);
                self.save_message(MessageRole::Note, &card, None);
                if !chat::is_open() {
                    self.tray
                        .notify("Little Guy", "A tool call is waiting for your approval.");
                }
                Some((card, crate::mcp_glue::card_buttons(&req)))
            }
            None if self.approval_shown.take().is_some() => {
                let note = "*That tool call wasn't approved in time (or the reply was stopped), so it didn't run.*";
                self.save_message(MessageRole::Note, note, None);
                Some((note.to_string(), Vec::new()))
            }
            _ => None,
        }
    }

    /// `/approve`, `/approve always` or `/deny`.
    fn answer_approval(&mut self, answer: ApprovalAnswer) -> String {
        let mut slot = match self.approval.lock() {
            Ok(s) => s,
            Err(_) => return "Nothing is waiting for your approval.".into(),
        };
        let Some(req) = slot.as_ref().map(|p| p.req.clone()) else {
            drop(slot);
            chat::drop_buttons(is_approval_command);
            return "Nothing is waiting for your approval.".into();
        };
        // A button names its card: it never answers a newer one.
        if let Some(tag) = &answer.card {
            if *tag != crate::mcp_glue::card_tag(&req) {
                return "That card isn't waiting any more, so nothing ran. Answer the newest card."
                    .into();
            }
        }
        let tool = crate::mcp_glue::code(&req.tool);
        if answer.always && !crate::mcp_glue::offers_always(&req) {
            // Leave the card waiting: the user can still approve it once.
            return format!("{tool} may delete things, so it can't be always allowed. Type `/approve` to run it once, or `/deny`.");
        }
        let Some(p) = slot.take() else {
            return "Nothing is waiting for your approval.".into();
        };
        drop(slot);
        // Answered: the card's buttons go (typed answers included).
        chat::drop_buttons(is_approval_command);
        self.approval_shown = None;
        tracing::info!(server = %req.server_id, tool = %req.tool, approve = answer.approve, always = answer.always, "approval answered");
        p.answer(answer.approve);
        if !answer.approve {
            let party = self.earn(|store, _, now, tz| {
                littleguy_rewards::unlock(store, "trust_issues", now, tz)
            });
            if let Some(input) = party {
                self.feed(input);
            }
            return format!("Denied: {tool} won't run.");
        }
        if !answer.always {
            return format!("Approved: running {tool} once, with exactly those arguments.");
        }
        if let Some(place) = reach_tools::place_of(&req.server_id) {
            let Some(place) = place else {
                return format!("Approved: running {tool} once.");
            };
            let name = crate::mcp_glue::code(&match &place {
                crate::reach::Place::Site(s) => s.clone(),
                crate::reach::Place::Folder(f) => f.display().to_string(),
            });
            return match self.edit_config(|c| crate::reach::allow(&mut c.reach, &place)) {
                Ok(()) => {
                    self.sync_reach();
                    tracing::info!("place always allowed");
                    format!("Approved, and I won't ask about {name} again. `/reach` shows what's allowed and can undo it.")
                }
                Err(e) => format!(
                    "Approved, this once. I couldn't save \"always allow\": {}",
                    littleguy_work::fmt::md(&e)
                ),
            };
        }
        let server = crate::mcp_glue::code(&req.server_id);
        match self.always_allow(&req.server_id, &req.tool) {
            Ok(()) => format!("Approved: running {tool}, and from now on it runs on {server} without asking. To undo it, press **Ask again** under {server} in Settings."),
            Err(e) => format!("Approved: running {tool} once. I couldn't save \"always allow\", so it will ask again next time: {}", littleguy_work::fmt::md(&e)),
        }
    }

    /// Add `tool` to server `server_id`'s `always_allow` in config.toml (read
    /// fresh from disk, so hand edits are kept) and in the running app.
    fn always_allow(&mut self, server_id: &str, tool: &str) -> Result<(), String> {
        let path = self.paths.config_file();
        let mut disk = AppConfig::load(&path).map_err(|e| e.to_string())?;
        let Some(s) = disk.mcp_servers.iter_mut().find(|s| s.id == server_id) else {
            return Err(format!(
                "the server {server_id} isn't in config.toml any more"
            ));
        };
        if !s.always_allow.iter().any(|t| t == tool) {
            s.always_allow.push(tool.to_string());
        }
        disk.validate().map_err(|e| e.to_string())?;
        disk.save(&path).map_err(|e| e.to_string())?;
        if let Some(s) = self.cfg.mcp_servers.iter_mut().find(|s| s.id == server_id) {
            if !s.always_allow.iter().any(|t| t == tool) {
                s.always_allow.push(tool.to_string());
            }
        }
        if let Some(hub) = &self.mcp {
            hub.update_servers(self.cfg.mcp_servers.clone());
        }
        settings::refresh_base(&disk);
        tracing::info!(server = %server_id, tool = %tool, "tool always allowed");
        Ok(())
    }

    fn sign_in(&mut self, id: &str) -> Result<(), String> {
        if !self.cfg.mcp_servers.iter().any(|s| s.id == id) {
            return Err("Save the server first, then sign in.".into());
        }
        if let Some(old) = self.sign_ins.remove(id) {
            old.cancel();
        }
        let hub = self.mcp_hub();
        let queue = self.mcp_events.clone();
        let sid = id.to_string();
        let token = hub.start_sign_in(id, move |ev| {
            if let Ok(mut q) = queue.lock() {
                q.push((sid.clone(), crate::mcp_glue::McpUi::SignIn(ev)));
            }
            post_to_sprite(WM_MCP);
        });
        self.sign_ins.insert(id.to_string(), token);
        tracing::info!(server = %id, "sign-in started");
        Ok(())
    }

    fn sign_out(&mut self, id: &str) -> Result<(), String> {
        let hub = self.mcp_hub();
        let queue = self.mcp_events.clone();
        let sid = id.to_string();
        hub.start_sign_out(id, move |r| {
            if let Ok(mut q) = queue.lock() {
                q.push((sid, crate::mcp_glue::McpUi::SignedOut(r)));
            }
            post_to_sprite(WM_MCP);
        });
        Ok(())
    }

    /// Sign-in news for Settings: (server, message, signed in now?).
    fn drain_mcp(&mut self) -> Vec<(String, String, Option<bool>, bool)> {
        use crate::mcp_glue::McpUi;
        use littleguy_mcp::SignInEvent;
        let events =
            std::mem::take(&mut *self.mcp_events.lock().unwrap_or_else(|e| e.into_inner()));
        let mut out = Vec::new();
        for (id, ev) in events {
            match ev {
                McpUi::SignIn(SignInEvent::OpenBrowser { url }) => {
                    if crate::mcp_glue::is_web_url(&url) {
                        let u = wide(&url);
                        unsafe {
                            ShellExecuteW(
                                None,
                                w!("open"),
                                PCWSTR(u.as_ptr()),
                                None,
                                None,
                                SW_SHOWNORMAL,
                            );
                        }
                        out.push((
                            id.clone(),
                            format!("Finish signing in to {id} in your browser."),
                            None,
                            false,
                        ));
                    } else {
                        tracing::warn!(server = %id, "sign-in link was not a web address; not opened");
                        out.push((
                            id.clone(),
                            "The server's sign-in link isn't a web address, so I didn't open it."
                                .into(),
                            None,
                            true,
                        ));
                    }
                }
                McpUi::SignIn(SignInEvent::Finished(r)) => {
                    self.sign_ins.remove(&id);
                    match r {
                        Ok(()) => {
                            tracing::info!(server = %id, "signed in");
                            out.push((
                                id.clone(),
                                format!("Signed in to {id}."),
                                Some(true),
                                false,
                            ));
                        }
                        Err(e) => {
                            tracing::warn!(server = %id, error = %e, "sign-in failed");
                            out.push((
                                id.clone(),
                                format!("Signing in to {id} didn't finish: {e}"),
                                None,
                                true,
                            ));
                        }
                    }
                }
                McpUi::SignedOut(r) => match r {
                    Ok(_) => out.push((
                        id.clone(),
                        format!("Signed out of {id}."),
                        Some(false),
                        false,
                    )),
                    Err(e) => out.push((
                        id.clone(),
                        format!("Signing out of {id} failed: {e}"),
                        None,
                        true,
                    )),
                },
            }
        }
        out
    }

    /// Whether each server has a sign-in stored (for Settings' buttons).
    fn mcp_auth_states(&mut self) -> Vec<(String, bool)> {
        if self.cfg.mcp_servers.is_empty() {
            return Vec::new();
        }
        let hub = self.mcp_hub();
        self.cfg
            .mcp_servers
            .iter()
            .map(|s| {
                let signed = matches!(
                    hub.auth_status(&s.id),
                    Ok(littleguy_mcp::AuthStatus::SignedIn { .. })
                );
                (s.id.clone(), signed)
            })
            .collect()
    }

    /// At start: runs left "running" by a crash are closed, then the due
    /// ones start.
    fn start_jobs(&mut self) {
        if let Some(store) = &self.store {
            match littleguy_jobs::recover_interrupted(store, Timestamp::now()) {
                Ok(0) => {}
                Ok(n) => tracing::info!(count = n, "interrupted job runs closed"),
                Err(e) => tracing::warn!(error = %e.message(), "job recovery failed"),
            }
        }
        self.pump_jobs();
    }

    /// What happens at the start happens each day, for those who leave it
    /// running: the backup, and what is in season.
    fn look_at_day(&mut self) {
        if self.looked.at.elapsed() < LOOK_EVERY {
            return;
        }
        let day = std::mem::replace(&mut self.looked, Looked::now()).day;
        if self.store.is_some() {
            crate::backup::spawn_if_due(&self.paths);
        }
        self.look_for_update(false, false);
        if day != self.looked.day {
            self.touch_notes();
            self.refresh_season();
            self.refresh_wardrobe();
        }
    }

    /// Start every due run (up to the scheduler's limit) and arm the timer.
    fn pump_jobs(&mut self) {
        self.look_at_day();
        if !self.jobs_paused {
            let due = match &self.store {
                Some(store) => littleguy_jobs::due(store, Timestamp::now()).unwrap_or_else(|e| {
                    tracing::warn!(error = %e.message(), "could not read due jobs");
                    Vec::new()
                }),
                None => Vec::new(),
            };
            for run in due {
                self.start_run(run);
            }
        }
        self.arm_job_timer();
    }

    /// One timer for the next scheduled run; none when paused or nothing is
    /// scheduled. Capped at an hour so a missed wake-up is found anyway.
    fn arm_job_timer(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.sprite), TIMER_JOBS);
        }
        let Some(store) = &self.store else { return };
        if self.jobs_paused {
            return;
        }
        let now = Timestamp::now();
        let wake = match littleguy_jobs::next_wake(store, now) {
            Ok(Some(t)) => t,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(error = %e.message(), "could not read the schedule");
                return;
            }
        };
        let ms = wake.as_millisecond() - now.as_millisecond();
        // Runs waiting for a free slot start when a running one finishes.
        if ms <= 0 && !self.active_runs.is_empty() {
            return;
        }
        let ms = ms.clamp(1000, 3_600_000) as u32;
        unsafe {
            SetTimer(Some(self.sprite), TIMER_JOBS, ms, None);
        }
    }

    fn start_run(&mut self, run: littleguy_jobs::ClaimedRun) {
        use littleguy_jobs::JobAction;
        tracing::info!(job = %run.job_name, manual = run.manual, missed = run.missed, "job run starting");
        match run.action.clone() {
            JobAction::Builtin(b) => {
                let Some(store) = &self.store else { return };
                let mut commits = Vec::new();
                let outcome = if b == littleguy_jobs::Builtin::Digest {
                    let ctx = Ctx {
                        workspace_id: &run.workspace_id,
                        now: Timestamp::now(),
                        tz: &self.tz,
                        export_dir: None,
                    };
                    let folders = &self.cfg.digest.folders;
                    let since = littleguy_work::digest::since_iso(&ctx);
                    let repos = crate::digest::today(folders, &since);
                    let outcome = littleguy_jobs::run_builtin_with(
                        store,
                        &run,
                        Timestamp::now(),
                        &repos,
                        !folders.is_empty(),
                    );
                    commits.extend(repos.into_iter().flat_map(|r| r.ids));
                    outcome
                } else {
                    littleguy_jobs::run_builtin(store, &run, Timestamp::now())
                };
                self.finish_run(run, outcome);
                self.award_commits(&commits);
            }
            JobAction::Prompt(_) => self.start_prompt_run(run),
            JobAction::Script(id) => {
                let ws = run.workspace_id.clone();
                self.start_script(Some(run), &ws, &id);
            }
        }
    }

    /// A prompt job: ask the model in its own request (no chat history),
    /// with only the tools the job allows.
    fn start_prompt_run(&mut self, run: littleguy_jobs::ClaimedRun) {
        use littleguy_jobs::{RunOutcome, ToolScope};
        let Some(text) = littleguy_jobs::prompt_for_model(&run) else {
            return self.finish_run(
                run,
                RunOutcome::Failed {
                    error: "The job has no prompt.".into(),
                },
            );
        };
        let Some(profile) = self.cfg.chat_profile().cloned() else {
            return self.finish_run(
                run,
                RunOutcome::Blocked {
                    reason: "No model is set up (Settings, Models).".into(),
                },
            );
        };
        let key = match load_key(&profile) {
            Ok(k) => k,
            Err(error) => return self.finish_run(run, RunOutcome::Failed { error }),
        };
        let blocked = Arc::new(Mutex::new(None));
        let tools: Option<Arc<dyn ToolExecutor>> =
            if profile.supports_tools && !matches!(run.tool_scope, ToolScope::None) {
                match LocalTools::open(
                    &self.paths.database(),
                    &run.workspace_id,
                    None,
                    self.tz.clone(),
                    Arc::new(Mutex::new(Vec::new())),
                ) {
                    Ok(t) => Some(Arc::new(t.scoped(run.tool_scope.clone(), blocked.clone()))),
                    Err(e) => {
                        tracing::warn!(error = %e, "local tools unavailable for a job");
                        None
                    }
                }
            } else {
                None
            };
        let instr = match self.instructions.get(&self.paths.root) {
            Some(Ok(i)) => Some(i.text.clone()),
            _ => None,
        };
        let mut budget = profile.clone();
        budget.context_tokens = budget.context_tokens.saturating_sub(
            tools
                .as_ref()
                .map_or(0, |t| estimate_tools_tokens(&t.specs())),
        );
        let system = self.system_prompt_for(&profile, &run.workspace_id, false);
        let request = match build_request(
            &budget,
            &system,
            instr.as_deref(),
            None,
            &[],
            &UserText::new(&text),
        ) {
            Ok(r) => r,
            Err(e) => {
                return self.finish_run(
                    run,
                    RunOutcome::Failed {
                        error: format!("{e}"),
                    },
                );
            }
        };
        let mut job = ChatJob::new(profile, key, request);
        if let Some(t) = tools {
            job = job.with_tools(t);
        }
        let job = self.agent().send_chat(job);
        self.active_runs.push(ActiveRun {
            run,
            kind: RunKind::Prompt {
                job,
                text: String::new(),
                blocked,
            },
        });
    }

    /// Agent events for prompt jobs are handled here; the rest are returned.
    fn take_job_events(&mut self, events: Vec<AgentEvent>) -> Vec<AgentEvent> {
        use littleguy_jobs::RunOutcome;
        let mut rest = Vec::with_capacity(events.len());
        for ev in events {
            let id = event_job(&ev);
            let Some(i) = self
                .active_runs
                .iter()
                .position(|a| matches!(&a.kind, RunKind::Prompt { job, .. } if Some(*job) == id))
            else {
                rest.push(ev);
                continue;
            };
            let outcome = match ev {
                AgentEvent::Delta {
                    delta: Delta::Text(t),
                    ..
                } => {
                    if let RunKind::Prompt { text, .. } = &mut self.active_runs[i].kind {
                        text.push_str(&t);
                    }
                    None
                }
                AgentEvent::Finished { .. } => {
                    let RunKind::Prompt { text, blocked, .. } = &self.active_runs[i].kind else {
                        continue;
                    };
                    let refused = blocked.lock().ok().and_then(|b| b.clone());
                    Some(match refused {
                        Some(reason) => RunOutcome::Blocked { reason },
                        None if text.trim().is_empty() => RunOutcome::Failed {
                            error: "The model gave no answer.".into(),
                        },
                        None => RunOutcome::Succeeded {
                            summary: text.trim().to_string(),
                        },
                    })
                }
                AgentEvent::Failed { error, .. } => Some(RunOutcome::Failed {
                    error: error.to_string(),
                }),
                _ => None,
            };
            if let Some(outcome) = outcome {
                let active = self.active_runs.remove(i);
                self.finish_run(active.run, outcome);
            }
        }
        rest
    }

    /// Run an approved script on a worker thread. `run` is the scheduled run
    /// it belongs to, or `None` for `/script run`.
    fn start_script(&mut self, run: Option<littleguy_jobs::ClaimedRun>, ws: &str, script_id: &str) {
        use littleguy_jobs::{ApprovedScript, RunConfig, RunOutcome};
        let Some(store) = &self.store else { return };
        let now_ms = Timestamp::now().as_millisecond();
        let run_id = run.as_ref().map(|r| r.run_id.clone());
        let script = match ApprovedScript::load(store, ws, script_id) {
            Ok(s) => s,
            Err(e) => {
                if let Err(e) =
                    littleguy_jobs::record_refusal(store, ws, script_id, run_id.as_deref(), now_ms)
                {
                    tracing::warn!(error = %e, "could not record a refused script");
                }
                let reason = e.message();
                match run {
                    Some(r) => self.finish_run(r, RunOutcome::Blocked { reason }),
                    None => self.job_note(
                        ws,
                        &format!("**Script not run.** {}", littleguy_work::fmt::md(&reason)),
                    ),
                }
                return;
            }
        };
        let script_run_id =
            match littleguy_jobs::begin_script_run(store, &script, run_id.as_deref(), now_ms) {
                Ok(id) => id,
                Err(e) => {
                    let error = format!("Could not record the script run: {e}");
                    match run {
                        Some(r) => self.finish_run(r, RunOutcome::Failed { error }),
                        None => self.job_note(ws, &error),
                    }
                    return;
                }
            };
        // No approved folders in settings: scripts start in Little Guy's
        // own scripts folder. The folder is only where a script starts (it
        // runs as you either way), so a default costs nothing.
        let mut dirs = self.cfg.scripts.approved_dirs.clone();
        if dirs.is_empty() {
            let d = self.paths.scripts_dir();
            if let Err(e) = std::fs::create_dir_all(&d) {
                tracing::warn!(error = %e, "could not create the scripts folder");
            }
            dirs.push(d);
        }
        let mut cfg = RunConfig::new(dirs.first().cloned().unwrap_or_default(), dirs);
        cfg.python = self.cfg.scripts.python.clone();
        let cancel = littleguy_jobs::CancelToken::new();
        if let Some(r) = &run {
            self.active_runs.push(ActiveRun {
                run: r.clone(),
                kind: RunKind::Script,
            });
        }
        tracing::info!(script = script.name(), "script starting");
        let done = self.script_done.clone();
        let hwnd = self.sprite.0 as isize;
        let workspace = ws.to_string();
        let name = script.name().to_string();
        std::thread::spawn(move || {
            let result = littleguy_jobs::run_script(&script, &cfg, &cancel);
            if let Ok(mut d) = done.lock() {
                d.push(ScriptDone {
                    run,
                    workspace,
                    name,
                    script_run_id,
                    result,
                });
            }
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_SCRIPT_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    }

    /// Record scripts that finished on their threads.
    fn on_script_done(&mut self) {
        use littleguy_jobs::RunOutcome;
        let done = std::mem::take(&mut *self.script_done.lock().unwrap_or_else(|e| e.into_inner()));
        for d in done {
            let Some(store) = &self.store else { return };
            let outcome = littleguy_jobs::record_script_result(
                store,
                &d.workspace,
                &d.script_run_id,
                &d.result,
                Timestamp::now().as_millisecond(),
            )
            .unwrap_or_else(|e| RunOutcome::Failed {
                error: format!("Could not record the result: {e}"),
            });
            tracing::info!(script = %d.name, ?outcome, "script finished");
            match d.run {
                Some(run) => {
                    self.active_runs.retain(|a| a.run.run_id != run.run_id);
                    self.finish_run(run, outcome);
                }
                None => {
                    let text = format!(
                        "**Script {}**\n\n{}",
                        littleguy_work::fmt::md(&d.name),
                        outcome.text()
                    );
                    self.job_note(&d.workspace, &text);
                    let said = outcome.text();
                    let said = said.lines().next().unwrap_or_default();
                    let line = format!("Script {}: {said}", d.name);
                    let trouble = matches!(outcome, RunOutcome::Failed { .. });
                    self.note_event(&d.workspace, &line, trouble);
                }
            }
        }
    }

    /// Record a finished run, tell the user as the job asks, and start
    /// whatever was waiting for a free slot.
    fn finish_run(&mut self, run: littleguy_jobs::ClaimedRun, outcome: littleguy_jobs::RunOutcome) {
        use littleguy_jobs::RunOutcome;
        let Some(store) = &self.store else { return };
        match littleguy_jobs::finish(store, &run, &outcome, Timestamp::now()) {
            Ok(f) => {
                tracing::info!(job = %run.job_name, failures = f.failure_count, "job run finished")
            }
            Err(e) => tracing::warn!(error = %e.message(), "could not record a job run"),
        }
        if let Some(n) = littleguy_jobs::notification(&run, &outcome, self.hushed()) {
            self.tray.notify(&n.title, &n.body);
        }
        // The chat gets what the job's notify rule wants heard (quiet or not).
        if littleguy_jobs::notification(&run, &outcome, false).is_some() {
            let status = match &outcome {
                RunOutcome::Succeeded { .. } => "",
                RunOutcome::Failed { .. } => " (failed)",
                RunOutcome::Blocked { .. } => " (waiting for you)",
                RunOutcome::Cancelled => " (cancelled)",
            };
            let text = format!(
                "**Job {}{status}**\n\n{}",
                littleguy_work::fmt::md(&run.job_name),
                outcome.text()
            );
            self.job_note(&run.workspace_id, &text);
            // Trouble is said the same way each time, to be listed once.
            let trouble = matches!(
                outcome,
                RunOutcome::Failed { .. } | RunOutcome::Blocked { .. }
            );
            let said = match trouble {
                true => String::new(),
                false => format!(": {}", outcome.text().lines().next().unwrap_or_default()),
            };
            let line = format!("Job {}{status}{said}", run.job_name);
            self.note_event(&run.workspace_id, &line, trouble);
        }
        self.pump_jobs();
    }

    /// Save a job or script result in the open workspace's chat.
    fn job_note(&mut self, workspace: &str, text: &str) {
        if workspace != self.workspace.0 {
            return;
        }
        self.save_message(MessageRole::Note, text, None);
        self.job_notes.push(text.to_string());
    }

    /// Notes for the panel; when it's closed they are already saved, and it
    /// reloads the conversation when it opens.
    fn take_job_notes(&mut self) -> Vec<String> {
        let notes = std::mem::take(&mut self.job_notes);
        if !notes.is_empty() && !chat::is_open() {
            self.transcript_stale = true;
            return Vec::new();
        }
        notes
    }

    /// XP, levels and achievements for `a`; see [`Self::earn`].
    fn award(&mut self, a: &WorkAction) -> Option<Input> {
        self.earn(|store, ws, now, tz| littleguy_rewards::award_action(store, ws, a, now, tz))
    }

    /// XP for the tool calls (Jira, GitHub, ...) of a chat reply that ended.
    fn award_calls(&mut self) {
        let since = std::mem::replace(&mut self.calls_since, now_ms());
        let party = self
            .earn(|store, ws, now, tz| littleguy_rewards::award_calls(store, ws, since, now, tz));
        if let Some(input) = party {
            self.feed(input);
        }
    }

    /// XP for the commits a digest found.
    fn award_commits(&mut self, ids: &[String]) {
        let party = self.earn(|store, ws, now, tz| {
            let e = littleguy_rewards::RewardEvent::Commits { ids };
            littleguy_rewards::award(store, ws, &e, now, tz)
        });
        if let Some(input) = party {
            self.feed(input);
        }
    }

    /// Earns rewards: the lines go to `reward_notes`, the XP to the chat's
    /// header, and the celebration (dance on a level-up) is returned.
    fn earn(
        &mut self,
        f: impl FnOnce(
            &Store,
            &str,
            Timestamp,
            &TimeZone,
        )
            -> Result<Vec<littleguy_rewards::Reward>, littleguy_rewards::RewardsError>,
    ) -> Option<Input> {
        let store = self.store.as_ref()?;
        let before = store.total_xp().unwrap_or(0);
        match f(store, &self.workspace.0, Timestamp::now(), &self.tz) {
            Ok(rewards) if !rewards.is_empty() => {
                let gained = store.total_xp().unwrap_or(0).saturating_sub(before);
                tracing::info!(count = rewards.len(), xp = gained, "rewards");
                self.reward_notes.extend(
                    rewards
                        .iter()
                        .filter(|r| !r.is_quiet())
                        .map(littleguy_rewards::Reward::message),
                );
                let party = littleguy_rewards::celebration(&rewards);
                self.show_level();
                // Something may have been unlocked.
                self.refresh_wardrobe();
                party
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "rewards failed");
                None
            }
        }
    }

    /// The XP in the chat's header, with any new points floating up: from
    /// there if it is open, else from the character's head.
    fn show_level(&self) {
        let Some(total) = self.store.as_ref().and_then(|s| s.total_xp().ok()) else {
            return;
        };
        let topmost = self.cfg.app.always_on_top;
        let still = self.reduced_motion;
        let from = if !self.visible() {
            None
        } else if chat::is_open() {
            chat::xp_circle().map(|(owner, at, dpi)| pops::Anchor {
                owner,
                at,
                dpi,
                topmost,
                still,
            })
        } else if self.hushed() {
            None
        } else {
            let r = self.sprite_rect();
            let hat = self.headroom();
            Some(pops::Anchor {
                owner: self.sprite,
                at: POINT {
                    x: (r.left + r.right) / 2,
                    y: r.top - hat,
                },
                dpi: crate::ui::zoomed(self.monitor().dpi),
                topmost,
                still,
            })
        };
        pops::set_xp(total, from);
    }

    /// How full the model's context is: `used` tokens, or about what the
    /// next message would send.
    fn show_context(&mut self, used: Option<u32>) {
        let Some(profile) = self.cfg.chat_profile().cloned() else {
            return chat::set_context(None);
        };
        let room = profile
            .context_tokens
            .saturating_sub(profile.max_output_tokens);
        let used = used.unwrap_or_else(|| {
            let system = self.system_prompt(&profile);
            let mine = match self.instructions.get(&self.paths.root) {
                Some(Ok(i)) => estimate_tokens(&i.text),
                _ => 0,
            };
            let rest = self.history.iter().map(|t| t.text.as_str());
            let rest = rest.chain(self.summary.as_deref());
            // The oldest are left out when it doesn't all fit.
            rest.fold(estimate_tokens(&system).saturating_add(mine), |n, t| {
                n.saturating_add(estimate_tokens(t))
            })
            .min(room)
        });
        self.context = Some((used, profile.context_tokens));
        chat::set_context(Some(crate::ui::bubble::Context {
            used,
            limit: profile.context_tokens,
        }));
    }

    /// `/context`
    fn context_reply(&mut self) -> String {
        if self.context.is_none() {
            self.show_context(None);
        }
        let Some((used, limit)) = self.context.filter(|_| self.cfg.chat_profile().is_some()) else {
            return "There's no model set up yet. Add one in Settings (the gear above).".into();
        };
        let c = crate::ui::bubble::Context { used, limit };
        format!(
            "**Context:** about {} of {} tokens ({}%).\n\nThat's how much of the model's working memory this chat fills: my instructions, a summary of your workspace, the tools and our messages. When it's about three quarters full, I fold the oldest messages into a short summary. `/compact` does that now, `/new` starts fresh.",
            grouped(used),
            grouped(limit),
            c.percent(),
        )
    }

    /// The pending reward lines as one italic markdown block (also saved).
    fn take_reward_notes(&mut self) -> Option<String> {
        if self.reward_notes.is_empty() {
            return None;
        }
        let md = std::mem::take(&mut self.reward_notes)
            .iter()
            .map(|n| format!("*{}*", littleguy_work::fmt::md(n)))
            .collect::<Vec<_>>()
            .join("  \n");
        // Nothing to save it in right after `/new`.
        if self.conversation.is_some() {
            self.save_message(MessageRole::Note, &md, None);
        }
        Some(md)
    }

    /// Re-read what the current character wears.
    fn rebuild_outfit(&mut self) {
        let id = self.packs[self.current].id();
        self.outfit = match &self.store {
            Some(store) if !self.items.is_empty() => {
                littleguy_rewards::outfit(store, id, &self.items).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "outfit failed");
                    Outfit::empty()
                })
            }
            _ => Outfit::empty(),
        };
        self.pad = match self.outfit.is_empty() {
            true => Margins::ZERO,
            // Nothing hangs below the feet, where the taskbar often is.
            false => Margins {
                bottom: 0,
                ..self.outfit.margins(&self.packs[self.current])
            },
        };
        self.refresh_wardrobe();
    }

    /// What the wardrobe window shows. `None` without the database.
    fn wardrobe_data(&self) -> Option<wardrobe::Data> {
        let store = self.store.as_ref()?;
        let pack = self.pack();
        let inventory = littleguy_rewards::inventory(store, Timestamp::now(), &self.tz);
        let worn = littleguy_rewards::equipped(store, pack.id());
        match (inventory, worn) {
            (Ok(inventory), Ok(worn)) => {
                let worn: Vec<&str> = worn.iter().map(|e| e.def.id).collect();
                Some(wardrobe::Data::new(
                    pack,
                    &self.items,
                    &inventory,
                    &worn,
                    self.reduced_motion,
                ))
            }
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!(error = %e, "wardrobe unavailable");
                None
            }
        }
    }

    /// The open wardrobe window, after something it shows has changed.
    fn refresh_wardrobe(&self) {
        if wardrobe::hwnd().is_some() {
            if let Some(data) = self.wardrobe_data() {
                wardrobe::refresh(data);
            }
        }
    }

    /// A click in the wardrobe window: wear `id`, or take it off. Returns
    /// what to say there.
    fn wardrobe_pick(&mut self, id: &str) -> Option<String> {
        let store = self.store.as_ref()?;
        let (character_id, name) = (self.pack().id(), self.pack().name());
        let def = littleguy_rewards::item(id)?;
        let worn = littleguy_rewards::equipped(store, character_id)
            .is_ok_and(|w| w.iter().any(|e| e.def.id == id));
        let done = if worn {
            littleguy_rewards::unequip(store, character_id, def.slot)
                .map(|_| format!("Took off the {}.", def.name))
        } else {
            littleguy_rewards::equip(store, character_id, id, Timestamp::now(), &self.tz).map(
                |rewards| {
                    let mut s = format!("{name} is wearing the {}.", def.name);
                    for r in &rewards {
                        s.push(' ');
                        s.push_str(&r.message());
                    }
                    s
                },
            )
        };
        tracing::info!(
            item = id,
            on = !worn,
            error = done.is_err(),
            "wardrobe pick"
        );
        match done {
            Ok(s) => {
                let character_id = character_id.to_string();
                self.apply_action(WorkAction::WardrobeChanged { character_id });
                Some(s)
            }
            // Locked: how to get it.
            Err(e) => Some(e.message()),
        }
    }

    /// The wardrobe window's "Surprise me".
    fn wardrobe_surprise(&mut self) -> Option<String> {
        let store = self.store.as_ref()?;
        let character_id = self.pack().id().to_string();
        let now = Timestamp::now();
        let seed = now.as_nanosecond() as u64;
        let done = littleguy_rewards::surprise(store, &character_id, seed, now, &self.tz);
        let said = match done {
            Ok(d) => {
                let mut s = String::from("Ta-da!");
                for r in &d.rewards {
                    s.push(' ');
                    s.push_str(&r.message());
                }
                s
            }
            Err(e) => return Some(e.message()),
        };
        self.apply_action(WorkAction::WardrobeChanged { character_id });
        Some(said)
    }

    /// The wardrobe window's "Take it all off".
    fn wardrobe_clear(&mut self) -> Option<String> {
        let store = self.store.as_ref()?;
        let character_id = self.pack().id().to_string();
        if let Err(e) = littleguy_rewards::undress(store, &character_id) {
            return Some(e.message());
        }
        self.apply_action(WorkAction::WardrobeChanged { character_id });
        Some("All off.".into())
    }

    /// Settings' "Cheat codes": someone typed `typed`. Returns what to say.
    fn cheat(&mut self, typed: &str) -> String {
        let Some(cheat) = littleguy_rewards::find_cheat(typed) else {
            return "That's not one of them. Keep looking!".into();
        };
        if self.store.is_none() {
            return "Codes need the database, which isn't open.".into();
        }
        let found = !self.cheats_found.contains(&cheat.code);
        if found {
            self.cheats_found.push(cheat.code);
            let all = self.cheats_found.join(",");
            self.save_setting("cheats_found", &all);
            tracing::info!(code = cheat.code, "cheat code found");
        }
        if let Some(effect) = cheat.effect() {
            let on = !self.effects.has(effect);
            return self.set_effect(effect, on);
        }
        // Said in Settings rather than in the chat.
        let notes = self.reward_notes.len();
        let mut items = 0;
        let mut party = self.earn(|store, _, now, tz| {
            let c = littleguy_rewards::use_cheat(store, cheat, now, tz)?;
            items = c.items;
            Ok(c.rewards)
        });
        let mut said = self
            .reward_notes
            .split_off(notes.min(self.reward_notes.len()));
        if items > 0 {
            self.refresh_wardrobe();
            party = party.or(Some(Input::Celebrate {
                event_id: now_ms() as u64,
            }));
        }
        if let Some(input) = party {
            self.feed(input);
        }
        use littleguy_rewards::CheatKind;
        match cheat.kind {
            CheatKind::EveryItem if items > 0 => {
                "Every item in the wardrobe is yours. Try them on with /wardrobe.".into()
            }
            CheatKind::EveryItem => "The whole wardrobe is yours already.".into(),
            CheatKind::Item(_) if items > 0 => {
                format!(
                    "New in the wardrobe: {}. Try it on with /wardrobe.",
                    cheat.name
                )
            }
            CheatKind::Item(_) => format!("The {} is yours already.", cheat.name.to_lowercase()),
            _ if said.is_empty() => "You're at the top already.".into(),
            _ => {
                // The biggest news right after the XP.
                if let Some(i) = said.iter().position(|s| s.starts_with("Level up")) {
                    let level = said.remove(i);
                    said.insert(1.min(said.len()), level);
                }
                if said.len() > 3 {
                    let more = said.len() - 2;
                    said.truncate(2);
                    said.push(format!("And {more} more things!"));
                }
                said.iter_mut()
                    .filter(|s| !s.ends_with(['.', '!']))
                    .for_each(|s| s.push('.'));
                said.join(" ")
            }
        }
    }

    /// Turn something a cheat code does on or off. Returns what to say.
    fn set_effect(&mut self, effect: littleguy_rewards::Effect, on: bool) -> String {
        use littleguy_rewards::Effect;
        self.effects.set(effect, on);
        self.save_setting("cheat_effects", &self.effects.codes());
        pops::set_rainbow(self.effects.has(Effect::RainbowOnes));
        // Another size, or another picture.
        self.keep_inside();
        if effect == Effect::Disco && on && !self.reduced_motion {
            self.preview(AnimationName::Dance);
        } else {
            if effect == Effect::Disco {
                // The dance stops with the lights.
                self.preview = None;
                self.player.start(self.behavior.current(), self.now());
            }
            self.step();
        }
        let cheat = littleguy_rewards::CHEATS
            .iter()
            .find(|c| c.effect() == Some(effect));
        let name = cheat.map_or("", |c| c.name);
        format!("{name}: {}.", if on { "on" } else { "off" })
    }

    /// The cheat codes found, for Settings.
    fn cheats_form(&self, said: String) -> crate::ui::form::CheatsForm {
        crate::ui::form::CheatsForm {
            found: littleguy_rewards::CHEATS
                .iter()
                .filter(|c| self.cheats_found.contains(&c.code))
                .map(|c| (c, c.effect().is_some_and(|e| self.effects.has(e))))
                .collect(),
            said,
        }
    }

    /// Seasonal items coming into (or out of) season: say so once at start.
    fn refresh_season(&mut self) {
        let Some(store) = &self.store else { return };
        let now = Timestamp::now();
        let news = littleguy_rewards::catch_up(store, now, &self.tz).and_then(|mut new| {
            new.extend(littleguy_rewards::refresh_season(store, now, &self.tz)?);
            Ok(new)
        });
        match news {
            Ok(rewards) if !rewards.is_empty() => {
                tracing::info!(count = rewards.len(), quiet = self.quiet, "wardrobe news");
                use littleguy_rewards::Reward;
                let count = |f: fn(&Reward) -> bool| rewards.iter().filter(|r| f(r)).count();
                let text = match rewards.len() {
                    1..=3 => rewards
                        .iter()
                        .map(littleguy_rewards::Reward::message)
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => {
                        let mut parts = Vec::new();
                        match count(|r| matches!(r, Reward::Achievement { .. })) {
                            0 => {}
                            1 => parts.push("1 new achievement (/achievements)".to_string()),
                            n => parts.push(format!("{n} new achievements (/achievements)")),
                        }
                        match count(|r| matches!(r, Reward::ItemUnlocked { .. })) {
                            0 => {}
                            1 => parts.push("1 new thing in the wardrobe (/wardrobe)".into()),
                            n => parts.push(format!("{n} new things in the wardrobe (/wardrobe)")),
                        }
                        format!("{}.", parts.join(" and "))
                    }
                };
                if !self.hushed() {
                    self.tray.notify("Little Guy", &text);
                }
                self.rebuild_outfit();
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "season refresh failed"),
        }
    }

    /// Install a character pack from a folder or .zip, asking before it
    /// replaces one of the user's own packs; then switch to it.
    /// A character made from a picture: written as a pack, then imported.
    fn make_character(&mut self, w: maker::Wanted) {
        let bundled = bundled_ids();
        let ids: Vec<&str> = bundled.iter().map(String::as_str).collect();
        let id = littleguy_character::maker::pack_id(&w.name, &ids);
        let stage = self.paths.root.join("made");
        let _ = std::fs::remove_dir_all(&stage);
        let dir = stage.join(&id);
        match littleguy_character::maker::write_pack(&dir, &id, &w.name, w.size, &w.anims) {
            Ok(()) => {
                tracing::info!(id = %id, "character made");
                self.import_pack(&dir);
            }
            Err(e) => message_box(&e),
        }
        let _ = std::fs::remove_dir_all(&stage);
    }

    fn import_pack(&mut self, source: &Path) {
        let bundled = bundled_ids();
        let ids: Vec<&str> = bundled.iter().map(String::as_str).collect();
        let dir = self.paths.packs_dir();
        let mut result = littleguy_character::import_pack(source, &dir, &ids, false);
        if let Ok(ImportOutcome::ConfirmReplace { name, .. }) = &result {
            if !confirm(&format!(
                "You already have a character called {name}. Replace it with this one?"
            )) {
                return;
            }
            result = littleguy_character::import_pack(source, &dir, &ids, true);
        }
        match result {
            Ok(ImportOutcome::Installed { id, name, .. }) => {
                tracing::info!(id = %id, "pack imported");
                let current = self.pack().id().to_string();
                self.packs = load_packs(&self.paths);
                self.current = self
                    .packs
                    .iter()
                    .position(|p| p.id() == current)
                    .unwrap_or(0);
                match self.packs.iter().position(|p| p.id() == id) {
                    Some(i) => {
                        self.set_pack(i, true);
                        self.step();
                        self.place_chat();
                        message_box(&format!("{name} is installed and on screen now."));
                    }
                    None => message_box(&format!(
                        "{name} was installed but did not load. The log in the data folder says why."
                    )),
                }
            }
            Ok(ImportOutcome::ConfirmReplace { .. }) => {}
            Err(e) => message_box(&format!("That character couldn't be imported: {e}.")),
        }
    }

    /// Fold the oldest turns into the summary once a reply has finished.
    /// After a reply: fold old turns once the chat fills three quarters of
    /// the model's context, before anything has to be left out, or when the
    /// last message already had to leave some out.
    fn maybe_fold(&mut self) {
        if self.summary_job.is_some() || self.chat_turn.is_some() {
            return;
        }
        let full = self
            .context
            .is_some_and(|(used, limit)| nearly_full(used, limit));
        if !self.fold_wanted && !full {
            return;
        }
        self.fold_wanted = false;
        // Fold about half, so this is not needed again on the very next message.
        let n = fold_end(&self.history, self.history.len() / 2);
        if let Err(e) = self.start_fold(n, None) {
            tracing::info!(reason = %e, "not folding");
        }
    }

    /// Summarize the first `n` turns of the history (with what the user asked
    /// it to keep) in the background.
    fn start_fold(&mut self, n: usize, keep: Option<&str>) -> Result<(), String> {
        let profile = self
            .cfg
            .chat_profile()
            .cloned()
            .ok_or("There's no model set up yet. Add one in Settings (the gear above).")?;
        let conv = self
            .conversation
            .clone()
            .filter(|_| n > 0)
            .ok_or("There's nothing to fold yet: the chat is short enough as it is.")?;
        if self.history_ids[..n].iter().any(String::is_empty) {
            return Err("Some of those messages weren't saved, so I can't fold them.".into());
        }
        let key = load_key(&profile)?;
        let request = build_summary_request_keeping(
            &profile,
            self.summary.as_deref(),
            &self.history[..n],
            keep,
        );
        let job = self.agent().send_summary(profile, key, request);
        tracing::info!(turns = n, "folding old turns into a summary");
        self.summary_job = Some((job, conv, n));
        Ok(())
    }

    /// `/compact [what to keep]`: fold everything but the last exchange now.
    fn compact_command(&mut self, keep: &str) -> Result<String, String> {
        if self.chat_turn.is_some() {
            return Err("I'm still answering. Try /compact when I'm done.".into());
        }
        if self.summary_job.is_some() {
            return Ok("I'm already folding older messages into a summary.".into());
        }
        let n = fold_end(&self.history, self.history.len().saturating_sub(2));
        self.start_fold(n, Some(keep))?;
        self.fold_wanted = false;
        self.compact_asked = true;
        Ok(format!(
            "Folding {n} earlier message{} into a short summary. I'll say when it's done.",
            if n == 1 { "" } else { "s" }
        ))
    }

    /// No model configured: keep the phase-1 behaviour and save the text.
    fn capture_to_inbox(&mut self, text: &str) -> String {
        let reply = match &self.store {
            Some(store) => match store.capture_inbox(&self.workspace.0, text, "chat") {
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

    fn push_turn(&mut self, role: Role, text: String, saved_id: String) {
        self.history.push(Turn {
            id: self.next_turn_id,
            role,
            text,
        });
        self.history_ids.push(saved_id);
        self.next_turn_id += 1;
    }

    /// The reply ended (finished or stopped): save it and add it to the history.
    fn finish_turn(&mut self, t: ChatTurn) {
        let guess = || t.estimate.saturating_add(estimate_tokens(&t.reply));
        self.show_context(Some(t.used.unwrap_or_else(guess)));
        for n in &t.notes {
            self.save_message(MessageRole::Note, n, None);
        }
        self.push_turn(Role::User, t.user, t.user_id);
        if !t.reply.trim().is_empty() {
            let id = self.save_message(MessageRole::Assistant, &t.reply, None);
            self.push_turn(Role::Assistant, t.reply, id);
        }
        self.after_tools();
    }

    /// Follow up on the tools a reply used.
    fn after_tools(&mut self) {
        let actions =
            std::mem::take(&mut *self.tool_actions.lock().unwrap_or_else(|e| e.into_inner()));
        for a in actions {
            self.apply_action(a);
        }
        self.award_calls();
        self.touch_notes();
        self.arm_recap(RECAP_MS);
    }

    /// Take every queued agent event and turn it into panel updates.
    fn drain_agent(&mut self) -> Vec<UiOp> {
        let mut events = Vec::new();
        if let Some(agent) = &self.agent {
            while let Some(ev) = agent.try_recv() {
                events.push(ev);
            }
        }
        let events = self.take_job_events(events);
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
                    Delta::ToolCall { .. } => {}
                    Delta::Done {
                        finish_reason,
                        usage,
                    } => {
                        tracing::info!(?finish_reason, ?usage, "chat reply done");
                        if let (Some(c), Some(u)) = (&mut self.chat_turn, &usage) {
                            c.used = u
                                .prompt_tokens
                                .map(|p| p.saturating_add(u.completion_tokens.unwrap_or(0)));
                        }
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
                    self.finish_turn(t);
                    self.maybe_fold();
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
                        self.finish_turn(t);
                        self.maybe_fold();
                    } else {
                        tracing::warn!(error = %error, "chat failed");
                        let msg = format!("Sorry, that didn't work: {error}");
                        self.save_message(MessageRole::Note, &msg, None);
                        ops.push(UiOp::Reply(msg));
                        self.feed(Input::Error);
                        // A tool may have run before the failure.
                        self.after_tools();
                    }
                }
                AgentEvent::ToolStarted { job, name } if Some(job) == chat_job => {
                    tracing::info!(tool = %name, "tool started");
                }
                AgentEvent::ToolFinished {
                    job,
                    name,
                    user_note,
                    is_error,
                } if Some(job) == chat_job => {
                    tracing::info!(tool = %name, is_error, "tool finished");
                    if let Some(n) = user_note.filter(|n| !n.trim().is_empty()) {
                        let note = format!("*{}*", littleguy_work::fmt::md(n.trim()));
                        if let Some(c) = &mut self.chat_turn {
                            c.notes.push(note.clone());
                        }
                        ops.push(UiOp::Note(note));
                    }
                }
                AgentEvent::Transcript {
                    step_limit_reached, ..
                } => {
                    if step_limit_reached {
                        tracing::info!("tool step limit reached");
                    }
                }
                AgentEvent::Summary { job, result }
                    if self.notes_job.as_ref().and_then(|n| n.job) == Some(job) =>
                {
                    self.on_recap(result.map_err(|e| e.to_string()));
                }
                AgentEvent::Summary { job, result } => {
                    let Some((want, conv, n)) = self.summary_job.take() else {
                        continue;
                    };
                    if want != job {
                        self.summary_job = Some((want, conv, n));
                        continue;
                    }
                    let told = std::mem::take(&mut self.compact_asked);
                    match result {
                        Ok(text) if self.conversation.as_deref() == Some(conv.as_str()) => {
                            let upto = self.history_ids[n - 1].clone();
                            if let Some(store) = &self.store {
                                if let Err(e) = store.set_conversation_summary(
                                    &self.workspace.0,
                                    &conv,
                                    &text,
                                    &upto,
                                    now_ms(),
                                ) {
                                    tracing::warn!(error = %e, "could not save the summary");
                                }
                            }
                            self.summary = Some(text);
                            self.history.drain(..n);
                            self.history_ids.drain(..n);
                            tracing::info!(folded = n, "summary saved");
                            self.show_context(None);
                            if told {
                                let pct = self.context.map_or(0, |(used, limit)| {
                                    crate::ui::bubble::Context { used, limit }.percent()
                                });
                                ops.push(UiOp::Note(format!(
                                    "*Folded {n} message{} into a summary. Context is now about {pct}%.*",
                                    if n == 1 { "" } else { "s" }
                                )));
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            tracing::warn!(error = %e, "summary failed");
                            if told {
                                ops.push(UiOp::Note(format!("*I couldn't fold the chat: {e}*")));
                            }
                        }
                    }
                }
                AgentEvent::ConnectionTested { job, result } => {
                    ops.push(UiOp::Tested(job, result));
                }
                _ => {}
            }
        }
        // XP and achievements from the model's tool calls.
        if let Some(notes) = self.take_reward_notes() {
            ops.push(UiOp::Note(notes));
        }
        ops.extend(self.take_job_notes().into_iter().map(UiOp::Note));
        ops
    }

    fn set_quiet(&mut self, on: bool) {
        if on == self.quiet {
            return;
        }
        self.quiet = on;
        self.save_setting("quiet_mode", if on { "true" } else { "false" });
        self.feed(Input::SetQuiet(on || self.focus.is_some()));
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

    /// (Re-)register the chat hotkey from the config. A problem (another
    /// app owns the keys) is said once in the chat and logged.
    /// Register the chat's hotkey. If that fails, say so in the chat: once
    /// for each problem, or every time when it was just changed (`chosen`).
    fn register_hotkey(&mut self, chosen: bool) {
        let spec = self.cfg.app.hotkey.clone();
        let mut got = crate::hotkey::register(self.sprite, crate::hotkey::ID, &spec);
        let mut problem = got.as_ref().err().cloned();
        if problem.is_some() && spec == littleguy_core::hotkey::DEFAULT_HOTKEY {
            // The default is popular: use another rather than none.
            let spare =
                crate::hotkey::register(self.sprite, crate::hotkey::ID, crate::hotkey::SPARE);
            if let Ok(Some(h)) = &spare {
                problem = Some(format!(
                    "{spec} is already used by another app, so {h} opens the chat instead. You can pick another in Settings (Companion)."
                ));
                got = spare;
            }
        }
        match got {
            Ok(Some(h)) => tracing::info!(hotkey = %h, "chat hotkey registered"),
            Ok(None) => tracing::info!("chat hotkey off"),
            Err(_) => {}
        }
        let said = self
            .store
            .as_ref()
            .and_then(|s| s.get_setting("hotkey_problem").ok().flatten())
            .unwrap_or_default();
        let problem = problem.unwrap_or_default();
        if said != problem {
            self.save_setting("hotkey_problem", &problem);
        }
        if !problem.is_empty() {
            tracing::warn!(%problem, "chat hotkey not as set");
            if chosen || said != problem {
                let ws = self.workspace.0.clone();
                self.job_note(&ws, &littleguy_work::fmt::md(&problem));
            }
        }
    }

    /// Register the screen hotkey. A problem is said in the chat once, or
    /// every time it was just changed (`chosen`).
    fn register_screen_hotkey(&mut self, chosen: bool) {
        let spec = self.cfg.app.screen_hotkey.clone();
        let problem = match crate::hotkey::register(self.sprite, crate::hotkey::SCREEN_ID, &spec) {
            Ok(Some(h)) => {
                tracing::info!(hotkey = %h, "screen hotkey registered");
                String::new()
            }
            Ok(None) => {
                tracing::info!("screen hotkey off");
                String::new()
            }
            Err(e) => e,
        };
        let said = self
            .store
            .as_ref()
            .and_then(|s| s.get_setting("screen_hotkey_problem").ok().flatten())
            .unwrap_or_default();
        if said != problem {
            self.save_setting("screen_hotkey_problem", &problem);
        }
        if !problem.is_empty() {
            tracing::warn!(%problem, "screen hotkey not as set");
            if chosen || said != problem {
                let ws = self.workspace.0.clone();
                self.job_note(&ws, &littleguy_work::fmt::md(&problem));
            }
        }
    }

    /// What the settings window opens with: config.toml as it is on disk now
    /// (or, if it does not load, what the app runs with and why).
    fn settings_data(&mut self) -> settings::OpenData {
        let mcp_signed_in = self
            .mcp_auth_states()
            .into_iter()
            .filter_map(|(id, signed)| signed.then_some(id))
            .collect();
        let path = self.paths.config_file();
        let (base, load_error) = match AppConfig::load(&path) {
            Ok(c) => (c, None),
            Err(e) => (self.cfg.clone(), Some(e.to_string())),
        };
        let mon = self.monitor();
        settings::OpenData {
            companion: crate::ui::form::CompanionForm {
                characters: self.menu_items(),
                portraits: self
                    .packs
                    .iter()
                    .map(|p| std::sync::Arc::new(crate::ui::form::Portrait::of(p)))
                    .collect(),
                character: self.current,
                hotkey: if base.app.hotkey == "off" {
                    String::new()
                } else {
                    base.app.hotkey.clone()
                },
                screen_hotkey: if base.app.screen_hotkey == "off" {
                    String::new()
                } else {
                    base.app.screen_hotkey.clone()
                },
                quiet: self.quiet,
                reduced_motion: self.reduced_motion,
                text_size: self.text_size,
                windows_text_size: crate::ui::windows_text_size(),
                always_on_top: base.app.always_on_top,
                hide_in_fullscreen: base.app.hide_in_fullscreen,
                launch_at_login: crate::startup::is_enabled(),
                check_updates: base.update.check,
                limits: base.limits.clone(),
                cheats: self.cheats_form(String::new()),
                notes: crate::ui::form::NotesForm {
                    on: base.notes.on,
                    folder: crate::notes::root(&base.notes)
                        .map_or(String::new(), |p| p.display().to_string()),
                    recap: base.notes.recap,
                    own: self.paths.root.clone(),
                },
                mail: crate::ui::form::MailForm {
                    here: false,
                    exe: crate::mail::exe(),
                },
                calendar: crate::ui::form::CalendarForm {
                    on: base.calendar.on,
                    link: match crate::calendar::has_link() {
                        true => crate::ui::form::KeyState::Stored,
                        false => crate::ui::form::KeyState::Missing,
                    },
                    file: base
                        .calendar
                        .file
                        .as_ref()
                        .map_or(String::new(), |p| p.display().to_string()),
                },
                teams: crate::ui::form::TeamsForm {
                    exe: crate::mail::TEAMS.program(),
                    ..Default::default()
                },
                workspace: self.workspace.clone(),
                memories: self.memory_rows(),
            },
            mcp_signed_in,
            base,
            load_error,
            config_path: path,
            work: mon.work,
            // Room for its full width, and enough of its height.
            dpi: crate::ui::fit_dpi(
                crate::ui::zoomed(mon.dpi),
                mon.dpi,
                settings::W,
                360.0,
                mon.work,
            ),
            topmost: self.cfg.app.always_on_top,
        }
    }

    /// After Save: the same paths the tray uses for character, quiet and
    /// reduced motion (the database stays their source of truth); window
    /// order and the full-screen check follow the new config at once.
    /// The open workspace's memories, for Settings.
    fn memory_rows(&self) -> Vec<crate::ui::form::MemoryRow> {
        let Some(store) = &self.store else {
            return Vec::new();
        };
        match store.list_memories(&self.workspace.0) {
            Ok(ms) => ms
                .into_iter()
                .map(|m| crate::ui::form::MemoryRow {
                    id: m.id,
                    seq: m.seq,
                    text: m.text,
                    pinned: m.pinned,
                    by_model: m.source == littleguy_store::MemorySource::Model,
                    pin: m.pinned,
                    forget: false,
                })
                .collect(),
            Err(e) => {
                tracing::warn!(error = %e, "memories not listed for Settings");
                Vec::new()
            }
        }
    }

    /// Pin, unpin and forget what Settings said to.
    fn apply_memory_changes(&mut self, ws: &str, changes: &[crate::ui::form::MemoryChange]) {
        use crate::ui::form::MemoryChange;
        let Some(store) = &self.store else { return };
        let now = now_ms();
        for c in changes {
            let done = match c {
                MemoryChange::Pin { id, pinned } => store.set_memory_pinned(ws, id, *pinned, now),
                MemoryChange::Forget { id } => store.delete_memory(ws, id).map(|_| ()),
            };
            if let Err(e) = done {
                tracing::warn!(error = %e, "memory change from Settings failed");
            }
        }
        if !changes.is_empty() {
            tracing::info!(changes = changes.len(), "memories changed in Settings");
            self.touch_notes();
        }
    }

    fn apply_settings(&mut self, cfg: &AppConfig, applied: &settings::Applied) {
        self.apply_memory_changes(&applied.workspace, &applied.memories);
        let hotkey_changed = cfg.app.hotkey != self.cfg.app.hotkey;
        let screen_changed = cfg.app.screen_hotkey != self.cfg.app.screen_hotkey;
        let on_top = cfg.app.always_on_top;
        let on_top_changed = on_top != self.cfg.app.always_on_top;
        let removed: Vec<String> = self
            .cfg
            .mcp_servers
            .iter()
            .filter(|old| !cfg.mcp_servers.iter().any(|s| s.id == old.id))
            .map(|s| s.id.clone())
            .collect();
        self.cfg = cfg.clone();
        // Another model, or more room in this one.
        self.show_context(None);
        if hotkey_changed {
            self.register_hotkey(true);
        }
        if screen_changed {
            self.register_screen_hotkey(true);
        }
        self.update_mcp(&removed);
        self.sync_notes();
        self.sync_calendar();
        if cfg.app.launch_at_login != crate::startup::is_enabled() {
            match crate::startup::set(cfg.app.launch_at_login) {
                Ok(()) => tracing::info!(on = cfg.app.launch_at_login, "launch at login changed"),
                Err(e) => {
                    tracing::warn!(error = %e, "could not change launch at login");
                    message_box(&format!(
                        "I couldn't change \"Launch at Windows login\": {e}"
                    ));
                }
            }
        }
        if let Some(id) = &applied.character {
            self.set_character(id);
        }
        self.set_quiet(applied.quiet);
        self.set_reduced_motion(applied.reduced_motion);
        self.set_text_size(applied.text_size);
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
            tray::cmd::WARDROBE => return Some(ChatAction::Wardrobe),
            tray::cmd::IMPORT_PACK => return Some(ChatAction::Import),
            tray::cmd::MAKE_CHARACTER => return Some(ChatAction::Make),
            tray::cmd::PAUSE_JOBS => {
                self.jobs_paused = !self.jobs_paused;
                self.save_setting(
                    "jobs_paused",
                    if self.jobs_paused { "true" } else { "false" },
                );
                tracing::info!(paused = self.jobs_paused, "jobs paused");
                self.pump_jobs();
            }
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
            tray::cmd::UPDATE => {
                let said = self.update_command(crate::update::Ask::Install);
                let said = said.unwrap_or_else(|e| e);
                let ws = self.workspace.0.clone();
                self.job_note(&ws, &said);
            }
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
    Wardrobe,
    Import,
    Make,
    Exit,
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| match a.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => None,
    })
}

fn dice() -> crate::fun::Dice {
    crate::fun::Dice::new(Timestamp::now().as_nanosecond() as u64)
}

fn show_chat() {
    let Some((p, topmost, transcript)) = with_app(|app| {
        if app.hidden_by_user {
            app.hidden_by_user = false;
            app.update_visibility();
        }
        app.look_at_day();
        let transcript = app.transcript_stale.then(|| app.take_transcript());
        // Opening the chat is "seen it" for a finished watch.
        app.feed(Input::NotifyCleared);
        (app.chat_placement(), app.cfg.app.always_on_top, transcript)
    }) else {
        return;
    };
    chat::show(&p, topmost);
    if let Some(t) = transcript {
        chat::set_transcript(&t);
    }
}

/// The global hotkey: open the chat and put the cursor in its input; if it
/// is already open and in front, close it.
fn hotkey_pressed() {
    let front = chat::hwnd().is_some_and(|h| unsafe { GetForegroundWindow() } == h);
    if chat::is_open() && front {
        chat::hide();
    } else {
        show_chat();
    }
}

/// The screen hotkey: a picture of the window in front (or, if that's
/// ours, the one before it) for the next message.
fn screen_hotkey_pressed() {
    let front = unsafe { GetForegroundWindow() };
    let target = if is_ours(front) {
        HWND(LAST_OTHER.load(Ordering::Relaxed) as *mut _)
    } else {
        front
    };
    let said = with_app(|a| a.attach_window((!target.is_invalid()).then_some(target)));
    if let Some(said) = said {
        show_chat();
        match said {
            Ok(t) => chat::push_note(&t),
            Err(e) => chat::push_note(&e),
        }
    }
}

/// Files dropped on the pet or the chat.
pub fn files_dropped(paths: Vec<std::path::PathBuf>) {
    if let Some(Some((text, buttons))) = with_app(|a| a.attach_files(paths)) {
        show_chat();
        chat::push_note_with(&text, &buttons);
    }
}

/// A window of this app (the pet, the chat, Settings, ...).
fn is_ours(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id()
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
    answer(text, true)
}

/// A click on one of the chat's circles: the command's answer, without the
/// XP of a message.
pub fn look_up(text: &str) -> Submitted {
    answer(text, false)
}

fn answer(text: &str, earns: bool) -> Submitted {
    with_app(|a| a.submit_chat(text, earns))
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

/// Open a meeting's link in the browser (or the meeting's own app). Only
/// links to the services `littleguy_calendar::join` knows.
fn open_meeting(link: &str) {
    if !littleguy_calendar::join::is_meeting(link) {
        tracing::warn!("not a meeting link; not opened");
        return;
    }
    let u = wide(link);
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(u.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (r.0 as isize) <= 32 {
        tracing::warn!(code = r.0 as isize, "could not open a meeting link");
    }
}

/// Show a folder in Explorer.
pub fn open_folder(dir: &Path) {
    if !dir.is_dir() {
        return;
    }
    let path = wide(&dir.display().to_string());
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("explore"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (r.0 as isize) <= 32 {
        tracing::warn!(code = r.0 as isize, "could not open a folder");
    }
}

/// Read the profile's API key from Credential Manager (none for a local model).
/// At or past three quarters of the model's context.
/// How long an approval card waits, from the limits.
fn answer_ms(l: &littleguy_core::config::LimitsSection) -> i64 {
    i64::from(l.answer_minutes) * 60_000
}

/// How long one MCP tool call may run, from the limits.
fn call_timeout(l: &littleguy_core::config::LimitsSection) -> std::time::Duration {
    std::time::Duration::from_secs(u64::from(l.call_seconds))
}

fn nearly_full(used: u32, limit: u32) -> bool {
    limit > 0 && u64::from(used) * 4 >= u64::from(limit) * 3
}

/// How many of the first `upto` turns to fold so the fold ends on an
/// assistant turn (0: none).
fn fold_end(history: &[Turn], upto: usize) -> usize {
    let mut n = upto.min(history.len());
    while n > 0 && history[n - 1].role != Role::Assistant {
        n -= 1;
    }
    n
}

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
            UiOp::Note(t) => chat::push_note(&t),
            UiOp::Tested(job, result) => settings::on_test_result(job, result),
        }
    }
}

/// Settings' Sign in button for a saved server.
pub fn mcp_sign_in(id: &str) -> Result<(), String> {
    with_app(|a| a.sign_in(id)).unwrap_or_else(|| Err("Little Guy is busy; try again.".into()))
}

/// Settings' Sign out button.
pub fn mcp_sign_out(id: &str) -> Result<(), String> {
    with_app(|a| a.sign_out(id)).unwrap_or_else(|| Err("Little Guy is busy; try again.".into()))
}

fn post_to_sprite(msg: u32) {
    let h = SPRITE_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut _)), msg, WPARAM(0), LPARAM(0));
        }
    }
}

/// Where a frame's head ends: its middle, and the first row below it.
fn neck(anim: &littleguy_character::Animation, index: usize) -> Option<(usize, usize)> {
    use littleguy_character::AnchorName;
    let at = |a| anim.anchors.get(&a).and_then(|p| p.get(index));
    let (head, face) = (at(AnchorName::Head)?, at(AnchorName::Face)?);
    let chin = face.1 + (face.1.saturating_sub(head.1) * 2 / 3).max(3);
    Some((face.0 as usize, chin as usize))
}

/// Run `f` on the app (a scheduler step), then show any results in the chat.
/// False if the app was busy (asking something in a message box, say).
fn jobs_tick(f: impl FnOnce(&mut App)) -> bool {
    let notes = with_app(|a| {
        f(a);
        a.take_job_notes()
    });
    let Some(notes) = notes else { return false };
    for n in notes {
        chat::push_note(&n);
    }
    true
}

/// A one-shot timer's work; it fires again if the app was busy.
fn timer_tick(hwnd: HWND, id: usize, f: impl FnOnce(&mut App)) {
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
    if !jobs_tick(f) {
        unsafe {
            SetTimer(Some(hwnd), id, LATER_MS, None);
        }
    }
}

/// The app was busy when something came in: look again soon.
fn look_later(hwnd: HWND) {
    unsafe {
        SetTimer(Some(hwnd), TIMER_LATER, LATER_MS, None);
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

/// `/wardrobe` and the tray's "Wardrobe..." item.
pub fn open_wardrobe() {
    let data = with_app(|a| {
        let mon = a.monitor();
        let at = wardrobe::Place {
            work: mon.work,
            dpi: crate::ui::zoomed(mon.dpi),
            topmost: a.cfg.app.always_on_top,
        };
        a.wardrobe_data().map(|d| (d, at))
    });
    match data {
        Some(Some((data, at))) => wardrobe::open(data, at),
        _ => tracing::warn!("the wardrobe could not be opened"),
    }
}

/// The "Make a character" window.
pub fn open_maker() {
    let at = with_app(|a| {
        let mon = a.monitor();
        maker::Place {
            work: mon.work,
            dpi: crate::ui::zoomed(mon.dpi),
            topmost: a.cfg.app.always_on_top,
        }
    });
    if let Some(at) = at {
        maker::open(at);
    }
}

/// "Make it" in that window: save the character and put it on screen.
pub fn make_character(w: maker::Wanted) {
    with_app(|a| a.make_character(w));
}

/// The wardrobe window: an item was clicked. Returns what to say there.
pub fn wardrobe_pick(id: &str) -> Option<String> {
    with_app(|a| a.wardrobe_pick(id)).flatten()
}

/// The wardrobe window: "Surprise me".
pub fn wardrobe_surprise() -> Option<String> {
    with_app(|a| a.wardrobe_surprise()).flatten()
}

/// The wardrobe window: "Take it all off".
pub fn wardrobe_clear() -> Option<String> {
    with_app(|a| a.wardrobe_clear()).flatten()
}

/// Called by the settings window after a successful Save.
pub fn apply_settings(cfg: &AppConfig, applied: &settings::Applied) {
    with_app(|a| a.apply_settings(cfg, applied));
}

/// Settings: a cheat code was typed.
pub fn cheat(typed: &str) -> Option<crate::ui::form::CheatsForm> {
    with_app(|a| {
        let said = a.cheat(typed);
        a.cheats_form(said)
    })
}

/// Settings: a found cheat code's box was ticked or unticked.
pub fn set_effect(
    effect: littleguy_rewards::Effect,
    on: bool,
) -> Option<crate::ui::form::CheatsForm> {
    with_app(|a| {
        let said = a.set_effect(effect, on);
        a.cheats_form(said)
    })
}

/// Ctrl with + (1), - (-1) or 0 (0) in the chat: the text's size.
pub fn zoom_text(step: i32) {
    with_app(|a| match step {
        0 => {
            a.set_text_size(0);
            a.set_chat_size(None);
        }
        s => {
            let next = crate::ui::next_text_size(crate::ui::text_size(), s > 0);
            a.set_text_size(next);
        }
    });
    crate::ui::uia::announce(&format!("Text size {}%", crate::ui::text_size()));
}

/// The chat was dragged to this size (DIP); `None` is as it was.
pub fn chat_resized(w: Option<f32>, h: Option<f32>) {
    with_app(|a| {
        use crate::ui::bubble::{PANEL_H, PANEL_W};
        let (w0, h0) = a.chat_size.unwrap_or((PANEL_W, PANEL_H));
        a.set_chat_size(Some((w.unwrap_or(w0), h.unwrap_or(h0))));
    });
}

/// "420x548"
fn parse_size(s: &str) -> Option<(f32, f32)> {
    let (w, h) = s.split_once('x')?;
    let ok = |n: f32| (100.0..=20_000.0).contains(&n).then_some(n);
    Some((ok(w.parse().ok()?)?, ok(h.parse().ok()?)?))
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
    let Some((visible, quiet, reduced, paused, chars, current, update)) = with_app(|a| {
        (
            !a.hidden_by_user,
            a.quiet,
            a.reduced_motion,
            a.jobs_paused,
            a.menu_items(),
            a.current,
            a.update_label(),
        )
    }) else {
        return;
    };
    let state = MenuState {
        visible,
        quiet,
        reduced_motion: reduced,
        jobs_paused: paused,
        characters: &chars,
        current,
        update,
    };
    let chosen = Tray::show_menu(hwnd, &state, PREVIEW_BASE);
    if chosen == 0 {
        return;
    }
    match with_app(|a| a.command(chosen)).flatten() {
        Some(ChatAction::Show) => show_chat(),
        Some(ChatAction::Settings) => open_settings(),
        Some(ChatAction::Wardrobe) => open_wardrobe(),
        Some(ChatAction::Import) => {
            // The file dialog is modal: run it with no app state borrowed.
            if let Some(path) = crate::ui::pick::pack_file(hwnd) {
                with_app(|a| a.import_pack(&path));
            }
        }
        Some(ChatAction::Make) => open_maker(),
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
            WM_TIMER if wparam.0 == TIMER_JOBS => {
                timer_tick(hwnd, TIMER_JOBS, App::pump_jobs);
                After::Nothing
            }
            WM_HOTKEY if wparam.0 as i32 == crate::hotkey::ID => {
                hotkey_pressed();
                After::Nothing
            }
            WM_HOTKEY if wparam.0 as i32 == crate::hotkey::SCREEN_ID => {
                screen_hotkey_pressed();
                After::Nothing
            }
            WM_DROPFILES => {
                files_dropped(crate::attach::dropped(HDROP(wparam.0 as *mut _)));
                After::Nothing
            }
            WM_ATTACH => {
                match with_app(App::on_attach_done) {
                    Some(notes) => {
                        if !notes.is_empty() {
                            show_chat();
                        }
                        for (text, buttons) in notes {
                            chat::push_note_with(&text, &buttons);
                        }
                    }
                    None => look_later(hwnd),
                }
                After::Nothing
            }
            WM_SCRIPT_DONE => {
                if !jobs_tick(App::on_script_done) {
                    look_later(hwnd);
                }
                After::Nothing
            }
            WM_WARDROBE if wparam.0 == 1 => {
                open_maker();
                After::Nothing
            }
            WM_WARDROBE if wparam.0 == 2 => {
                open_settings();
                After::Nothing
            }
            WM_WARDROBE => {
                open_wardrobe();
                After::Nothing
            }
            WM_WATCH => {
                if !jobs_tick(App::on_watch_done) {
                    look_later(hwnd);
                }
                After::Nothing
            }
            WM_NOTES if wparam.0 == 1 => {
                let dir = with_app(|a| a.notes_for(&a.workspace.0)).flatten();
                if let Some(n) = dir {
                    open_folder(n.dir());
                }
                After::Nothing
            }
            WM_UPDATE => {
                match with_app(App::on_update_done) {
                    Some(exit) => {
                        let notes = with_app(App::take_job_notes).unwrap_or_default();
                        for n in notes {
                            chat::push_note(&n);
                        }
                        if exit {
                            exit_app();
                        }
                    }
                    None => look_later(hwnd),
                }
                After::Nothing
            }
            WM_NOTES => {
                if !jobs_tick(App::on_notes_done) {
                    look_later(hwnd);
                }
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_NOTES => {
                timer_tick(hwnd, TIMER_NOTES, App::pump_notes);
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_RECAP => {
                timer_tick(hwnd, TIMER_RECAP, App::on_recap_timer);
                After::Nothing
            }
            WM_CALENDAR => {
                if !jobs_tick(App::on_calendar_done) {
                    look_later(hwnd);
                }
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_CALENDAR => {
                timer_tick(hwnd, TIMER_CALENDAR, App::read_calendar);
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_MEETING => {
                timer_tick(hwnd, TIMER_MEETING, App::pump_meetings);
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_REMIND => {
                timer_tick(hwnd, TIMER_REMIND, App::pump_reminders);
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_FOCUS => {
                timer_tick(hwnd, TIMER_FOCUS, App::on_focus_timer);
                After::Nothing
            }
            WM_APPROVAL => {
                match with_app(|a| a.approval_changed()) {
                    // A new card or a lapsed one: older cards' buttons go.
                    Some(Some((note, buttons))) => {
                        chat::drop_buttons(is_approval_command);
                        chat::push_note_with(&note, &buttons);
                    }
                    Some(None) => {}
                    None => look_later(hwnd),
                }
                After::Nothing
            }
            WM_TIMER if wparam.0 == TIMER_LATER => {
                let _ = KillTimer(Some(hwnd), TIMER_LATER);
                for m in [
                    WM_SCRIPT_DONE,
                    WM_WATCH,
                    WM_APPROVAL,
                    WM_MCP,
                    WM_NOTES,
                    WM_UPDATE,
                    WM_CALENDAR,
                ] {
                    post_to_sprite(m);
                }
                After::Nothing
            }
            WM_MCP => {
                match with_app(|a| a.drain_mcp()) {
                    Some(news) => {
                        for (id, msg, signed_in, failed) in news {
                            settings::on_mcp_news(&id, &msg, signed_in, failed);
                        }
                    }
                    None => look_later(hwnd),
                }
                After::Nothing
            }
            // Back from sleep, or the clock or time zone changed: look again.
            WM_POWERBROADCAST
                if wparam.0 == PBT_APMRESUMEAUTOMATIC as usize
                    || wparam.0 == PBT_APMRESUMESUSPEND as usize =>
            {
                jobs_tick(App::pump_jobs);
                jobs_tick(App::pump_reminders);
                After::Nothing
            }
            WM_TIMECHANGE => {
                jobs_tick(App::pump_jobs);
                jobs_tick(App::pump_reminders);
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
            WM_SETTINGCHANGE => {
                // Perhaps Windows' text size.
                with_app(|a| a.follow_text_size());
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
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if !hwnd.is_invalid() && !is_ours(hwnd) {
        LAST_OTHER.store(hwnd.0 as isize, Ordering::Relaxed);
    }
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

/// The job an agent event belongs to.
fn event_job(ev: &AgentEvent) -> Option<JobId> {
    Some(match ev {
        AgentEvent::Delta { job, .. }
        | AgentEvent::ToolStarted { job, .. }
        | AgentEvent::ToolFinished { job, .. }
        | AgentEvent::Transcript { job, .. }
        | AgentEvent::Finished { job }
        | AgentEvent::Failed { job, .. }
        | AgentEvent::ConnectionTested { job, .. }
        | AgentEvent::Summary { job, .. } => *job,
    })
}

/// Yes/No question; true for Yes.
fn confirm(text: &str) -> bool {
    let t = wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(t.as_ptr()),
            w!("Little Guy"),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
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

/// True while another copy holds the single-instance mutex.
pub fn is_running() -> bool {
    match SingleInstance::acquire() {
        Some(guard) => {
            drop(guard);
            false
        }
        None => true,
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

/// Windows' Settings > Accessibility > Visual effects > "Animation effects".
fn windows_animations_on() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut on as *mut windows::core::BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    on.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_at_three_quarters() {
        assert!(!nearly_full(7_499, 10_000));
        assert!(nearly_full(7_500, 10_000));
        assert!(nearly_full(u32::MAX, u32::MAX));
        assert!(!nearly_full(5, 0));
        let turn = |id, role| Turn {
            id,
            role,
            text: String::new(),
        };
        let h = [
            turn(1, Role::User),
            turn(2, Role::Assistant),
            turn(3, Role::User),
            turn(4, Role::Assistant),
            turn(5, Role::User),
        ];
        // Ends on an assistant turn, never past the history.
        assert_eq!(fold_end(&h, 3), 2);
        assert_eq!(fold_end(&h, 4), 4);
        assert_eq!(fold_end(&h, 99), 4);
        assert_eq!(fold_end(&h, 1), 0);
        // `/compact` keeps the last exchange.
        assert_eq!(fold_end(&h, h.len() - 2), 2);
    }

    #[test]
    fn chat_sizes_parse() {
        assert_eq!(parse_size("500x640"), Some((500.0, 640.0)));
        for bad in ["", "500", "x", "0x0", "NaNx500", "500x-3"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
    }

    #[test]
    fn approval_answers_parse() {
        let a = |approve, always, card: Option<&str>| {
            Some(ApprovalAnswer {
                approve,
                always,
                card: card.map(str::to_string),
            })
        };
        assert_eq!(parse_approval("/approve"), a(true, false, None));
        assert_eq!(parse_approval(" /Approve  Always "), a(true, true, None));
        assert_eq!(parse_approval("/deny"), a(false, false, None));
        assert_eq!(
            parse_approval("/approve always 3f9a1c2e"),
            a(true, true, Some("3f9a1c2e"))
        );
        assert_eq!(
            parse_approval("/deny 3F9A1C2E"),
            a(false, false, Some("3f9a1c2e"))
        );
        // "always" only approves; anything else isn't an answer at all.
        for t in [
            "/deny always",
            "/approve please",
            "/approve 3f9a",
            "/approve 3f9a1c2e always",
            "/approver",
            "approve",
        ] {
            assert_eq!(parse_approval(t), None, "{t}");
        }
    }
}
