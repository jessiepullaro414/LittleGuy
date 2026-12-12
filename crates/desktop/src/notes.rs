//! The notes folder (docs/notes.md): where it is, what goes in it from the
//! database, the write-up of a chat, the model's two tools and `/notes`.
//! The pages themselves are `littleguy-notes`.

use littleguy_agent::{ChatMessage, Request, Role, ToolExecutor, ToolResult, ToolSpec};
use littleguy_core::config::{ModelProfile, NotesSection};
use littleguy_mcp::{redact_line, CancellationToken, DEFAULT_MAX_RESULT_BYTES};
use littleguy_notes::{folder_name, Day, Event, Facts, Notes, Recap, Section, Stamp};
use littleguy_store::{MessageRole, Store};
use littleguy_work::agenda::agenda;
use littleguy_work::jiff::{tz::TimeZone, Timestamp};
use littleguy_work::when;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;

/// A workspace's folder in the notes folder.
const SETTING_DIR: &str = "notes_dir:";
/// Up to when its chats are written up (ms).
const SETTING_UPTO: &str = "notes_upto:";
/// Less talk than this isn't worth asking the model about.
const MIN_CHAT: usize = 300;
/// Most of one message, and of a chat, that the model is shown.
const MAX_MESSAGE: usize = 2000;
const MAX_CHAT: usize = 24_000;

/// Where the notes go unless another folder is chosen. Not in Documents,
/// which OneDrive may copy to the internet.
pub fn default_folder() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    home.is_absolute().then(|| home.join("Little Guy"))
}

pub fn root(cfg: &NotesSection) -> Option<PathBuf> {
    cfg.folder.clone().or_else(default_folder)
}

/// The folder typed in Settings. `own` is Little Guy's data folder.
pub fn check_folder(text: &str, own: &Path) -> Result<PathBuf, String> {
    let text = text.trim().trim_matches('"');
    let p = PathBuf::from(text);
    let on_drive = matches!(
        p.components().next(),
        Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::Disk(_))
    );
    let odd = p.components().any(|c| matches!(c, Component::ParentDir));
    if !on_drive || !p.is_absolute() || odd {
        return Err("type a full path on this computer, like C:\\Notes".into());
    }
    let p = match p.exists() {
        true => littleguy_reach::files::existing(text)?,
        false => p.components().collect(),
    };
    if p.is_file() {
        return Err("that's a file".into());
    }
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    if p.parent().is_none() || home.is_some_and(|h| h == p) {
        return Err("choose a folder of its own for them".into());
    }
    match littleguy_reach::files::unwritable(&p.join("NOW.md"), own) {
        Some(_) => Err("Windows or a program keeps its own files there".into()),
        None => Ok(p),
    }
}

pub fn stamp(at: Timestamp, tz: &TimeZone) -> Stamp {
    let z = tz.to_datetime(at);
    Stamp {
        date: z.strftime("%Y-%m-%d").to_string(),
        title: z.strftime("%A %-d %B %Y").to_string(),
        time: z.strftime("%H:%M").to_string(),
    }
}

pub fn stamp_ms(ms: i64, tz: &TimeZone) -> Stamp {
    stamp(Timestamp::from_millisecond(ms).unwrap_or_default(), tz)
}

/// A workspace's notes. Its folder is chosen once, so that a new name for
/// the workspace doesn't leave the notes behind.
pub fn open(store: &Store, cfg: &NotesSection, ws: &str) -> Option<Notes> {
    if !cfg.on {
        return None;
    }
    let root = root(cfg)?;
    let key = |id: &str| format!("{SETTING_DIR}{id}");
    let saved = |id: &str| store.get_setting(&key(id)).ok().flatten();
    if let Some(d) = saved(ws).filter(|d| *d == folder_name(d)) {
        return Some(Notes::new(&root, &d));
    }
    let all = store.list_workspaces().ok()?;
    let name = all
        .iter()
        .find(|w| w.id == ws)
        .map_or("General", |w| &w.name);
    let taken: Vec<String> = all
        .iter()
        .filter(|w| w.id != ws)
        .filter_map(|w| saved(&w.id))
        .map(|d| d.to_lowercase())
        .collect();
    let first = folder_name(name);
    let mut dir = first.clone();
    let mut n = 2;
    while taken.contains(&dir.to_lowercase()) {
        dir = format!("{first} {n}");
        n += 1;
    }
    if let Err(e) = store.set_setting(&key(ws), &dir) {
        tracing::warn!(error = %e, "could not save a notes folder's name");
        return None;
    }
    Some(Notes::new(&root, &dir))
}

/// What the database knows, for the pages: what is due, and the last `days`.
/// `meetings`: today's, for its page.
pub fn facts(
    store: &Store,
    ws: &str,
    meetings: &[String],
    now: Timestamp,
    tz: &TimeZone,
    days: i64,
) -> Result<Facts, String> {
    let a = agenda(store, ws, now, tz).map_err(|e| format!("{e:?}"))?;
    let task = |t: &littleguy_store::Task| {
        let due = t
            .due
            .map(|d| format!(", due {}", when::fmt_due(d, now, tz)));
        format!("#{} {}{}", t.seq, t.title, due.unwrap_or_default())
    };
    let tasks = |title: &str, list: &[littleguy_store::Task]| Section {
        title: title.into(),
        lines: list.iter().take(30).map(task).collect(),
    };
    let waiting = a.blocked.iter().take(30).map(|b| {
        let on: Vec<String> = b.waiting_on.iter().map(|n| format!("#{n}")).collect();
        match on.is_empty() {
            true => task(&b.task),
            false => format!("{}, waiting on {}", task(&b.task), on.join(", ")),
        }
    });
    let mut now_ = vec![
        tasks("Overdue", &a.overdue),
        tasks("Today", &a.today),
        tasks("This week", &a.upcoming),
        Section {
            title: "Waiting".into(),
            lines: waiting.collect(),
        },
    ];
    if a.inbox_untriaged > 0 {
        let what = match a.inbox_untriaged {
            1 => "1 note to sort".to_string(),
            n => format!("{n} notes to sort"),
        };
        now_.push(Section {
            title: "Inbox".into(),
            lines: vec![what],
        });
    }
    let today = when::local_date(now, tz);
    let mut out = Vec::new();
    for back in 0..days {
        let d = when::add_days(today, -back);
        let from = when::start_of_day_ms(d, tz);
        let to = when::start_of_day_ms(when::add_days(d, 1), tz);
        let done = store
            .tasks_completed_between(ws, from, to)
            .map_err(|e| e.to_string())?;
        let journal = store
            .list_journal_between(ws, from, to)
            .map_err(|e| e.to_string())?;
        let at = stamp_ms(from, tz);
        out.push(Day {
            date: at.date,
            title: at.title,
            sections: vec![
                Section {
                    title: "Meetings".into(),
                    lines: match back {
                        0 => meetings.to_vec(),
                        _ => Vec::new(),
                    },
                },
                Section {
                    title: "Tasks done".into(),
                    lines: done
                        .iter()
                        .map(|t| format!("#{} {}", t.seq, t.title))
                        .collect(),
                },
                Section {
                    title: "Journal".into(),
                    lines: journal
                        .iter()
                        .map(|j| format!("{} {}", when::hhmm(j.created_ms, tz), j.text))
                        .collect(),
                },
            ],
        });
    }
    let memories = store.list_memories(ws).map_err(|e| e.to_string())?;
    Ok(Facts {
        now: now_,
        days: out,
        memories: memories.into_iter().map(|m| m.text).collect(),
    })
}

/// Bring a workspace's pages up to date. Slow enough for a thread.
pub fn refresh(
    store: &Store,
    cfg: &NotesSection,
    ws: &str,
    events: &[Event],
    meetings: &[String],
    now: Timestamp,
    tz: &TimeZone,
) -> Result<(), String> {
    let Some(notes) = open(store, cfg, ws) else {
        return Ok(());
    };
    // The first time, there is a week to look back on.
    let days = if notes.is_new() { 7 } else { 2 };
    let facts = facts(store, ws, meetings, now, tz, days)?;
    notes.refresh(&facts, events, &stamp(now, tz))
}

/// Something that happened, as a line. Its secrets and its Markdown go.
pub fn event(at: Stamp, text: &str, heads_up: bool) -> Event {
    Event {
        at,
        text: clean(&text.replace("**", "").replace('`', "'")),
        heads_up,
    }
}

/// `text` without what looks like a password or a key.
fn clean(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|l| {
            let plain = l.split_whitespace().collect::<Vec<_>>().join(" ");
            match redact_line(l, 64 * 1024) {
                r if r == plain => l.to_string(),
                r => r,
            }
        })
        .collect();
    lines.join("\n")
}

// ---- writing up a chat ------------------------------------------------------

/// Up to when a workspace's chats have been written up.
pub fn upto(store: &Store, ws: &str) -> i64 {
    let s = store.get_setting(&format!("{SETTING_UPTO}{ws}"));
    s.ok().flatten().and_then(|s| s.parse().ok()).unwrap_or(0)
}

pub fn set_upto(store: &Store, ws: &str, ms: i64) -> Result<(), String> {
    store
        .set_setting(&format!("{SETTING_UPTO}{ws}"), &ms.to_string())
        .map_err(|e| e.to_string())
}

/// Talk that isn't written up yet.
#[derive(Debug, PartialEq, Eq)]
pub struct Talk {
    pub text: String,
    /// When the last of it was said.
    pub upto: i64,
}

/// What was said in a workspace since `since`, the oldest first, as much as
/// fits in `room`. None if it is too little to bother with; `all` is for
/// when the user asks.
pub fn talk(
    store: &Store,
    ws: &str,
    since: i64,
    room: usize,
    all: bool,
    tz: &TimeZone,
) -> Result<Option<Talk>, String> {
    let err = |e: littleguy_store::StoreError| e.to_string();
    let mut said = Vec::new();
    for c in store.list_conversations(ws, 20).map_err(err)? {
        // The latest first, so the rest are older still.
        if c.updated_ms <= since {
            break;
        }
        said.extend(store.recent_messages(ws, &c.id, 200).map_err(err)?);
    }
    // A message with `meta` is a command, or a note about one.
    said.retain(|m| {
        m.created_ms > since
            && m.meta.is_none()
            && matches!(m.role, MessageRole::User | MessageRole::Assistant)
    });
    said.sort_by_key(|m| m.created_ms);
    let (mut text, mut upto, mut used) = (String::new(), since, 0);
    for m in &said {
        let who = match m.role {
            MessageRole::User => "User",
            _ => "Assistant",
        };
        let body: String = m.text.chars().take(MAX_MESSAGE).collect();
        let l = format!("{who} ({}): {body}\n\n", stamp_ms(m.created_ms, tz).time);
        // Messages of the same moment stay together.
        if used > 0 && used + l.chars().count() > room && m.created_ms > upto {
            break;
        }
        used += l.chars().count();
        text.push_str(&l);
        upto = m.created_ms;
    }
    let asked = said.iter().any(|m| m.role == MessageRole::User);
    let enough = used > 0 && (all || (asked && used >= MIN_CHAT));
    Ok(enough.then_some(Talk { text, upto }))
}

/// How much talk a model is shown at once, in characters.
pub fn room(p: &ModelProfile) -> usize {
    (p.context_tokens.saturating_sub(2500) as usize * 2).clamp(2500, MAX_CHAT)
}

/// Ask the model to write up `talk`.
pub fn recap_request(
    p: &ModelProfile,
    talk: &Talk,
    shown: &[String],
    topics: &[String],
) -> Request {
    let day = littleguy_notes::recap::context(shown, topics);
    let body = format!(
        "{day}\n<conversation>\n{}</conversation>\n\nWrite the notes now.",
        // It can't end early.
        talk.text.replace("</conversation", "< /conversation")
    );
    let system = littleguy_notes::recap::SYSTEM;
    let estimate = littleguy_agent::estimate_tokens(system)
        + littleguy_agent::estimate_tokens(&body)
        + littleguy_agent::REPLY_PRIMING;
    Request {
        model: p.model.clone(),
        messages: vec![
            ChatMessage::new(Role::System, system),
            ChatMessage::new(Role::User, body),
        ],
        // Some think first.
        max_tokens: p.max_output_tokens.min(1500),
        temperature: p.temperature.min(0.3),
        stream: p.supports_streaming,
        dropped_turn_ids: Vec::new(),
        estimated_prompt_tokens: estimate,
        tools: Vec::new(),
    }
}

/// What the model made of it.
pub fn recap(answer: &str) -> Recap {
    // Some show their thinking.
    let answer = answer.rsplit("</think>").next().unwrap_or(answer);
    let mut r = littleguy_notes::recap::parse(answer);
    for s in r.happened.iter_mut().chain(&mut r.care) {
        *s = clean(s);
    }
    for (_, name, fact) in &mut r.facts {
        *name = clean(name);
        *fact = clean(fact);
    }
    r
}

// ---- the model's tools ------------------------------------------------------

pub struct NotesTools {
    /// The tools besides these.
    pub base: Option<Arc<dyn ToolExecutor>>,
    pub notes: Notes,
    pub tz: TimeZone,
}

impl NotesTools {
    fn run(&self, name: &str, args: &Value) -> Result<ToolResult, String> {
        let arg = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").trim();
        let now = stamp(Timestamp::now(), &self.tz);
        if name == "notes_read" {
            let what = match arg("note") {
                "" => "now",
                w => w,
            };
            let text = self.notes.read(what, &now)?;
            let max = DEFAULT_MAX_RESULT_BYTES - 400;
            return Ok(ToolResult::ok(littleguy_mcp::untrusted(
                "from the notes",
                &text,
                max,
            )));
        }
        let (note, text) = (arg("note"), arg("text"));
        if note.is_empty() || text.is_empty() {
            return Err("`note` and `text` are both needed.".into());
        }
        let replace = args.get("replace").and_then(Value::as_bool) == Some(true);
        let said = self.notes.write(note, &clean(text), replace, &now)?;
        Ok(ToolResult::ok(format!("{said}.")).with_note(format!("Notes: {said}")))
    }
}

const TOOLS: [&str; 2] = ["notes_read", "notes_write"];

impl ToolExecutor for NotesTools {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut out = self.base.as_ref().map(|b| b.specs()).unwrap_or_default();
        let s = json!({"type": "string"});
        out.push(ToolSpec {
            name: TOOLS[0].into(),
            description: "Open one of your notes, or search them.".into(),
            parameters: json!({"type": "object", "properties": {
                "note": {"type": "string", "description": "projects/x, people/x, notes/x, now, today, index, or words to find"}
            }, "required": ["note"]}),
        });
        out.push(ToolSpec {
            name: TOOLS[1].into(),
            description: "Keep something in your notes.".into(),
            parameters: json!({"type": "object", "properties": {
                "note": {"type": "string", "description": "projects/x, people/x or notes/x for lasting facts; now for what the user must act on; today for what happened"},
                "text": s,
                "replace": {"type": "boolean", "description": "rewrite the whole note"}
            }, "required": ["note", "text"]}),
        });
        out
    }

    fn call(&self, name: &str, args: &Value) -> ToolResult {
        self.call_cancellable(name, args, &CancellationToken::new())
    }

    fn call_cancellable(&self, name: &str, args: &Value, cancel: &CancellationToken) -> ToolResult {
        if TOOLS.contains(&name) {
            return self.run(name, args).unwrap_or_else(ToolResult::error);
        }
        match &self.base {
            Some(b) => b.call_cancellable(name, args, cancel),
            None => ToolResult::error(format!("There is no tool {name}.")),
        }
    }
}

// ---- /notes -----------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum Ask {
    Show,
    Open,
    Today,
    On,
    Off,
    Update,
    Add(String),
    /// Numbers in the list that `/notes` shows.
    Done(Vec<usize>),
}

pub fn parse(rest: &str) -> Result<Ask, String> {
    let (word, tail) = match rest.trim().split_once(char::is_whitespace) {
        Some((w, t)) => (w, t.trim()),
        None => (rest.trim(), ""),
    };
    Ok(match (word.to_ascii_lowercase().as_str(), tail) {
        ("", _) => Ask::Show,
        ("open", "") => Ask::Open,
        ("today", "") => Ask::Today,
        ("on", "") => Ask::On,
        ("off", "") => Ask::Off,
        ("update", "") => Ask::Update,
        ("add", t) if !t.is_empty() => Ask::Add(t.to_string()),
        ("done", t) if !t.is_empty() => {
            let all: Result<Vec<usize>, _> = t
                .split([',', ' '])
                .filter(|s| !s.is_empty())
                .map(|s| s.trim_start_matches('#').parse())
                .collect();
            Ask::Done(all.map_err(|_| "Give its number: `/notes done 2`.")?)
        }
        _ => {
            return Err(
                "Try `/notes`, `/notes open`, `/notes today`, `/notes add call Sam by Friday`, `/notes done 1`, `/notes update`, or `/notes on` and `/notes off`."
                    .into(),
            )
        }
    })
}

/// `/notes`: what needs the user.
pub fn show(notes: &Notes) -> String {
    let heads = notes.heads_up();
    let mut s = match heads.is_empty() {
        true => "**Nothing needs you right now.**".to_string(),
        false => "**What needs you**\n".to_string(),
    };
    for (i, h) in heads.iter().enumerate() {
        s.push_str(&format!("\n{}. {}", i + 1, littleguy_work::fmt::md(h)));
    }
    s.push_str(&format!(
        "\n\nThe notes are in {}. `/notes open` · `/notes today` · `/notes add ...` · `/notes done 1` · `/notes update`",
        crate::mcp_glue::code(&notes.dir().display().to_string())
    ));
    s
}

/// `/notes today`: the day's page, without what is only for the file.
pub fn today(notes: &Notes, now: &Stamp) -> String {
    let Ok(page) = notes.read("today", now) else {
        return "Nothing is noted for today yet.".into();
    };
    let shown: Vec<&str> = page
        .lines()
        .filter(|l| !l.starts_with("<!--"))
        .take(80)
        .collect();
    shown.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use littleguy_core::GENERAL_WORKSPACE;

    struct Bench(PathBuf, Store, NotesSection);

    impl Bench {
        fn new(name: &str) -> Bench {
            let d = std::env::temp_dir().join(format!("lg-dnotes-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let cfg = NotesSection {
                on: true,
                folder: Some(d.clone()),
                ..NotesSection::default()
            };
            Bench(d, Store::open_in_memory().unwrap(), cfg)
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn now() -> Timestamp {
        "2026-12-11T15:00:00Z".parse().unwrap()
    }

    #[test]
    fn the_pages_come_from_the_database() {
        let b = Bench::new("pages");
        let (s, ws) = (&b.1, GENERAL_WORKSPACE);
        let ctx = Ctx {
            workspace_id: ws,
            now: now(),
            tz: &TimeZone::UTC,
            export_dir: None,
        };
        for c in [
            "/task Renew cert due today",
            "/task Ship it",
            "/done 2",
            "/journal decision use retries",
            "/remember Sam owns the build box",
        ] {
            let r = littleguy_work::run_command(s, &ctx, c).unwrap();
            assert!(!r.is_error, "{c}: {}", r.markdown);
        }
        let e = event(stamp(now(), &TimeZone::UTC), "**Watch 1** failed", true);
        let later = now() + std::time::Duration::from_secs(3600);
        let meetings = ["16:00-16:30 Team sync".to_string()];
        refresh(s, &b.2, ws, &[e], &meetings, later, &TimeZone::UTC).unwrap();
        let n = open(s, &b.2, ws).unwrap();
        let read = |p: &str| std::fs::read_to_string(n.dir().join(p)).unwrap();
        assert!(
            read("NOW.md").contains("#1 Renew cert, due"),
            "{}",
            read("NOW.md")
        );
        assert!(read("NOW.md").contains("- [ ] Watch 1 failed"));
        let day = std::fs::read_dir(n.dir().join("daily")).unwrap();
        let day: String = day
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        assert!(day.contains("- 15:00 Watch 1 failed"), "{day}");
        assert!(
            day.contains("## Meetings\n\n- 16:00-16:30 Team sync"),
            "{day}"
        );
        assert!(read("MEMORY.md").contains("Sam owns"));
        assert!(show(&n).contains("1. Watch 1 failed"));
    }

    use littleguy_work::Ctx;

    #[test]
    fn each_workspace_keeps_its_own_folder() {
        let b = Bench::new("ws");
        let s = &b.1;
        let a = s.create_workspace("a", "My: Project?").unwrap();
        let c = s.create_workspace("c", "My Project").unwrap();
        let dir = |id: &str| {
            let n = open(s, &b.2, id).unwrap();
            n.dir().strip_prefix(&b.0).unwrap().display().to_string()
        };
        assert_eq!(dir(GENERAL_WORKSPACE), "General");
        assert_eq!(dir(&a.id), "My Project");
        assert_eq!(dir(&c.id), "My Project 2");
        assert_eq!(dir(&a.id), "My Project");
        // A setting that was tampered with leads nowhere else.
        s.set_setting(&format!("{SETTING_DIR}{}", a.id), "..\\..\\x")
            .unwrap();
        assert_eq!(dir(&a.id), "My Project");
        let off = NotesSection::default();
        assert!(open(s, &off, GENERAL_WORKSPACE).is_none());
    }

    #[test]
    fn talk_is_taken_once_and_in_order() {
        let b = Bench::new("talk");
        let (s, ws) = (&b.1, GENERAL_WORKSPACE);
        let tz = TimeZone::UTC;
        let c = s.create_conversation(ws, "t", 1000).unwrap();
        let say = |role, text: &str, meta, at| {
            s.add_message(ws, &c.id, role, text, meta, at).unwrap();
        };
        assert_eq!(talk(s, ws, 0, 9000, true, &tz).unwrap(), None);
        say(MessageRole::User, "hello", None, 2000);
        say(MessageRole::Assistant, "hi", None, 3000);
        say(
            MessageRole::User,
            "/tasks",
            Some("{\"kind\":\"command\"}"),
            4000,
        );
        say(MessageRole::Note, "a note", None, 5000);
        // Too little to bother the model with, unless asked.
        assert_eq!(talk(s, ws, 0, 9000, false, &tz).unwrap(), None);
        let t = talk(s, ws, 0, 9000, true, &tz).unwrap().unwrap();
        assert!(t.text.contains("User (00:00): hello") && t.text.contains(": hi"));
        assert!(!t.text.contains("/tasks") && !t.text.contains("a note"));
        assert_eq!(t.upto, 3000);
        for i in 0..10 {
            say(MessageRole::User, &"word ".repeat(100), None, 6000 + i);
        }
        let t = talk(s, ws, 3000, 1200, false, &tz).unwrap().unwrap();
        assert!(t.upto > 6000 && t.upto < 6009 && t.text.len() < 1300);
        // The rest comes next.
        let mut at = t.upto;
        while let Some(t) = talk(s, ws, at, 1200, true, &tz).unwrap() {
            assert!(t.upto > at);
            at = t.upto;
        }
        assert_eq!(at, 6009);
        set_upto(s, ws, at).unwrap();
        assert_eq!(upto(s, ws), 6009);
    }

    #[test]
    fn secrets_stay_out() {
        let key = format!("ghp_{}", "a1B2".repeat(9));
        let r = recap(&format!(
            "<think>CARE: no</think>HAPPENED: The key is {key}\nNOTE x: password=hunter2 works"
        ));
        assert!(r.care.is_empty());
        assert_eq!(r.happened, ["The key is [redacted]"]);
        assert!(!format!("{r:?}").contains("hunter2"));
        assert_eq!(clean("- a\n  - b  c"), "- a\n  - b  c");
    }

    #[test]
    fn the_model_reads_and_writes_only_notes() {
        let b = Bench::new("tools");
        let t = NotesTools {
            base: None,
            notes: open(&b.1, &b.2, GENERAL_WORKSPACE).unwrap(),
            tz: TimeZone::UTC,
        };
        let w = t.call(
            "notes_write",
            &json!({"note": "projects/app", "text": "Uses Rust"}),
        );
        assert!(!w.is_error, "{}", w.content);
        assert_eq!(w.user_note.as_deref(), Some("Notes: Started projects/app"));
        let r = t.call("notes_read", &json!({"note": "rust"}));
        assert!(r.content.contains("projects/app"), "{}", r.content);
        assert!(t.call("notes_write", &json!({"note": "x"})).is_error);
        assert!(
            t.call("notes_write", &json!({"note": "../x/y", "text": "z"}))
                .is_error
        );
        assert!(t.call("other", &json!({})).is_error);
        // They cost little of a small model's room.
        let cost = littleguy_agent::estimate_tools_tokens(&t.specs());
        assert!(cost < 320, "{cost}");
    }

    #[test]
    fn folders_that_wont_do() {
        let own = std::env::temp_dir().join("lg-own");
        for bad in [
            "",
            "notes",
            "C:\\",
            "\\\\server\\x",
            "C:\\a\\..\\b",
            "C:\\Windows\\x",
        ] {
            assert!(check_folder(bad, &own).is_err(), "{bad}");
        }
        let home = std::env::var("USERPROFILE").unwrap();
        assert!(check_folder(&home, &own).is_err());
        assert!(check_folder(&own.display().to_string(), &own).is_err());
        assert_eq!(
            check_folder(" \"C:\\My Notes\\\" ", &own).unwrap(),
            PathBuf::from("C:\\My Notes")
        );
        if let Some(d) = default_folder() {
            assert!(check_folder(&d.display().to_string(), &own).is_ok());
        }
    }

    #[test]
    fn what_can_be_asked() {
        assert_eq!(parse("").unwrap(), Ask::Show);
        assert_eq!(parse(" OPEN ").unwrap(), Ask::Open);
        assert_eq!(parse("add call Sam").unwrap(), Ask::Add("call Sam".into()));
        assert_eq!(parse("done 1, #3").unwrap(), Ask::Done(vec![1, 3]));
        for bad in ["done", "done x", "add", "open x", "what"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
