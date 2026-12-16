//! Slash commands: parsing and execution. Instant and offline.

use crate::agenda::{agenda, sort_by_due};
use crate::fmt::{clip, duration, md, plural, task_line};
use crate::report::{parse_range, report_data, report_markdown};
use crate::when::{add_days, fmt_due, hhmm, local_date, parse_when, start_of_day_ms};
use crate::{user, Action, Ctx, Reply, WorkError};
use jiff::Timestamp;
use littleguy_store::{
    Evidence, JournalKind, MemorySource, NewTask, Priority, SearchKind, Store, Task, TaskFilter,
    TaskPatch, TaskStatus, TriageTarget,
};
use std::fmt::Write as _;

/// Which tasks `/tasks` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TasksView {
    /// Open, in progress, blocked (default).
    Active,
    /// Every status.
    All,
    /// Recently completed.
    Done,
    /// Active tasks with a tag.
    Tag(String),
}

/// A parsed slash command. Dates and ranges stay as typed; they are
/// resolved against `now` when the command runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `/help`
    Help,
    /// `/task <title> [due <when>] [!priority] [#tag]...`
    AddTask {
        /// Title.
        title: String,
        /// The `<when>` after `due`.
        when: Option<String>,
        /// `!high`, `!urgent`, `!low`, `!normal`.
        priority: Option<Priority>,
        /// `#tag`s.
        tags: Vec<String>,
    },
    /// `/tasks [all|done|#tag]`
    Tasks(TasksView),
    /// `/done <n>`
    Done(i64),
    /// `/start <n>`
    Start(i64),
    /// `/reopen <n>`
    Reopen(i64),
    /// `/cancel <n>`
    Cancel(i64),
    /// `/block <n> [on <m>]`
    Block {
        /// Task.
        n: i64,
        /// Task it waits on.
        on: Option<i64>,
    },
    /// `/due <n> <when>|none`
    Due {
        /// Task.
        n: i64,
        /// `None` clears the due date.
        when: Option<String>,
    },
    /// `/edit <n> <new title>`
    Edit {
        /// Task.
        n: i64,
        /// New title.
        title: String,
    },
    /// `/agenda`
    Agenda,
    /// `/inbox`
    Inbox,
    /// `/triage <n> task|journal [kind]|note|drop`
    Triage {
        /// Inbox item.
        n: i64,
        /// Target.
        into: TriageTarget,
        /// Journal kind for `journal`.
        kind: Option<JournalKind>,
    },
    /// `/journal [kind] <text>`
    Journal {
        /// Kind (default note).
        kind: JournalKind,
        /// Text.
        text: String,
    },
    /// `/log`
    Log,
    /// `/remember <text>`
    Remember(String),
    /// `/memories`
    Memories,
    /// `/memories export`
    MemoriesExport,
    /// `/forget <n>`
    Forget(i64),
    /// `/pin <n>`
    Pin(i64),
    /// `/search <words>`
    Search(String),
    /// `/report <range>`
    Report(String),
    /// `/time`
    Time,
    /// `/time today`
    TimeToday,
    /// `/time add <duration> [#n] [note]`
    TimeAdd {
        /// Minutes.
        minutes: i64,
        /// Task.
        task: Option<i64>,
        /// Note.
        note: String,
    },
    /// `/stop`
    Stop,
    /// `/ws`
    Workspace,
    /// `/ws list`
    WorkspaceList,
    /// `/ws <name>`
    WorkspaceSwitch(String),
    /// `/undo`
    Undo,
}

const HELP: &str = "\
**Tasks**
- `/task Renew cert due fri at 3pm !high #ops`
- `/tasks` (or `all`, `done`, `#tag`) · `/agenda`
- `/done 3` · `/start 3` · `/block 3 on 5` · `/due 3 tomorrow` · `/edit 3 New title` · `/cancel 3` · `/reopen 3`

**Inbox and journal**
- `/inbox` · `/triage 2 task|journal [kind]|note|drop`
- `/journal decision use retries with jitter` · `/log`
- `/report week` (or `last week`, `month`, `2026-12-01..2026-12-11`)

**Memory and search**
- `/remember Sam owns the build box` (kept in every chat here) · `/memories` · `/pin 2` · `/forget 2` · `/memories export`
- Settings lists the memories too, to pin or forget.
- `/search cert renewal`

**Time and workspaces**
- `/time` · `/time today` · `/time add 45m #3 review` · `/stop`
- `/ws` · `/ws list` · `/ws Project name`
- `/new` starts a fresh chat (the old one stays saved).
- `/undo` reverses the model's last change here.

**Jobs and scripts**
- `/job add every weekday at 8:30 : /agenda` · `/jobs` · `/job 2` · `/job run 2` · `/job pause 2`
- `/script add powershell <name>` (body on the next lines) · `/scripts` · `/script approve 1` · `/script run 1`

**Helpers**
- Ctrl+Alt+Space opens this chat from any app (change it in Settings).
- The Up arrow brings back what you sent before, to edit and send again.
- Type `/` for the commands; Tab takes one. Ctrl+Shift+C copies my last answer, Ctrl+N starts a new chat.
- Hard to read? Ctrl and + or - changes the text size (or `/text 150`). Drag the chat's edges to resize it; Ctrl+0 puts both back.
- `/remind 10m check the oven` · `/remind tomorrow at 9am stand-up` · `/remind` · `/remind cancel 1`
- `/watch cargo` · `/watch C:\\builds\\out.log until Finished` · `/watch stop 1`
- `/watch gh owner/repo` · `/watch gh owner/repo then get files` (a GitHub Actions run, and what it made)
- `/get https://example.com/file.zip` · `/reach` (what the model can open by itself)
- `/notes` (what needs you) · `/notes open` · `/notes today` · `/notes add call Sam` · `/notes done 1` · `/notes update`
- `/focus 25 write the report` · `/focus` · `/focus stop`
- `/update` (look for a new version) · `/update install` · `/update skip` · `/update off`
- `/meetings` (today's, from your calendar) · `/meetings tomorrow` · `/meetings join` · `/meetings update`
- `/digest` · `/digest save` · `/digest add C:\\code`
- `/clip` · `/clip what does this mean?` · `/clip task` · `/clip remember`
- Drop a file (text, Word, Excel, PowerPoint, PDF, email, ebook, zip or a picture) on me or the chat, then ask about it.
- Ctrl+Alt+Shift+S takes a picture of the window you're in to ask about; `/screen` does it from here. `/detach` drops what's waiting to be sent.

**Wardrobe and treats**
- `/wardrobe` opens the wardrobe: click things to try them on · `/wardrobe list`
- `/make` makes a character from a picture of your pet (or the tray menu: Character)
- `/wear party hat` · `/unwear head` · `/xp` · `/quests` · `/achievements` · `/context`
- `/outfit save movie night` · `/outfit movie night` · `/surprise`
- `/treat` (or `/treat a biscuit`) when Little Guy did a good job
- `/dance` · `/roll 2d6` · `/flip` · `/pick pizza, tacos or sushi` · `/8ball will it work?`

Due dates: today, tomorrow, fri, next mon, in 3 days, dec 12, 2026-12-12, eod; add `at 3pm` or `15:00`.";

/// Parse `input`. `None` means it is not a command (no leading `/` followed
/// by a word); send it to the model. `Some(Err(msg))` is a command that
/// could not be understood; show `msg`.
pub fn parse_command(input: &str) -> Option<Result<Command, String>> {
    let s = input.trim();
    let body = s.strip_prefix('/')?;
    let (name, rest) = match body.find(char::is_whitespace) {
        Some(i) => (&body[..i], body[i..].trim()),
        None => (body, ""),
    };
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphabetic() || c == '?') {
        return None; // "/usr/bin", "/ 3", "//x": not a command
    }
    Some(parse_named(&name.to_ascii_lowercase(), rest))
}

fn no_args(name: &str, rest: &str, c: Command) -> Result<Command, String> {
    if rest.is_empty() {
        Ok(c)
    } else {
        Err(format!("`/{name}` doesn't take anything after it."))
    }
}

/// "3", "#3", "m3", "J3", "i3" -> 3 (prefix letters accepted for clarity).
fn number(word: &str, prefixes: &[char]) -> Option<i64> {
    let w = word.trim_start_matches('#');
    let w = match w.chars().next() {
        Some(c) if prefixes.contains(&c.to_ascii_lowercase()) => &w[1..],
        _ => w,
    };
    if w.is_empty() || w.len() > 9 || !w.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    w.parse().ok().filter(|n| *n > 0)
}

fn one_number(name: &str, rest: &str, prefixes: &[char], what: &str) -> Result<i64, String> {
    let mut words = rest.split_whitespace();
    match (words.next().and_then(|w| number(w, prefixes)), words.next()) {
        (Some(n), None) => Ok(n),
        _ => Err(format!("Which {what}? Try `/{name} 3`.")),
    }
}

fn parse_priority(word: &str) -> Result<Priority, String> {
    Priority::parse(&word.to_lowercase())
        .ok_or_else(|| format!("Priority `!{word}`? Use !low, !normal, !high or !urgent."))
}

fn is_tag(word: &str) -> bool {
    word.strip_prefix('#')
        .and_then(|t| t.chars().next())
        .is_some_and(char::is_alphabetic)
}

fn parse_add_task(rest: &str) -> Result<Command, String> {
    if rest.is_empty() {
        return Err("What's the task? Try `/task Renew the cert due fri`.".into());
    }
    let mut priority = None;
    let mut tags = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    let (quoted, tail) = match rest.strip_prefix('"') {
        Some(r) => match r.find('"') {
            Some(end) => (Some(r[..end].trim()), &r[end + 1..]),
            None => return Err("The title's closing quote is missing.".into()),
        },
        None => (None, rest),
    };
    for w in tail.split_whitespace() {
        if let Some(p) = w.strip_prefix('!').filter(|p| !p.is_empty()) {
            if priority.replace(parse_priority(p)?).is_some() {
                return Err("Give one priority at most.".into());
            }
        } else if is_tag(w) {
            tags.push(w[1..].to_lowercase());
        } else {
            words.push(w);
        }
    }
    let (title, when) = if let Some(q) = quoted {
        match words.split_first() {
            None => (q.to_owned(), None),
            Some((first, more)) if first.eq_ignore_ascii_case("due") => {
                (q.to_owned(), Some(more.join(" ")))
            }
            Some(_) => return Err("Put the whole title inside the quotes, then `due ...`.".into()),
        }
    } else {
        match words.iter().rposition(|w| w.eq_ignore_ascii_case("due")) {
            Some(i) => (words[..i].join(" "), Some(words[i + 1..].join(" "))),
            None => (words.join(" "), None),
        }
    };
    if when.as_deref().is_some_and(str::is_empty) {
        return Err("Due when? Try `due fri` or `due dec 12 at 3pm`.".into());
    }
    if title.trim().is_empty() {
        return Err("The task needs a title.".into());
    }
    Ok(Command::AddTask {
        title,
        when,
        priority,
        tags,
    })
}

fn parse_duration_minutes(word: &str) -> Option<i64> {
    let w = word.to_lowercase();
    let (h, m) = if let Some((h, m)) = w.split_once('h') {
        let m = m.trim_end_matches("min").trim_end_matches('m');
        (h, if m.is_empty() { "0" } else { m })
    } else {
        let m = w.strip_suffix("min").or_else(|| w.strip_suffix('m'))?;
        ("0", m)
    };
    let h: i64 = h.parse().ok()?;
    let m: i64 = m.parse().ok()?;
    let total = h * 60 + m;
    (1..=24 * 60).contains(&total).then_some(total)
}

fn parse_named(name: &str, rest: &str) -> Result<Command, String> {
    let task_n = |cmd: &str| one_number(cmd, rest, &[], "task number");
    match name {
        "help" | "?" => Ok(Command::Help),
        "task" => parse_add_task(rest),
        "tasks" => match rest.to_lowercase().as_str() {
            "" => Ok(Command::Tasks(TasksView::Active)),
            "all" => Ok(Command::Tasks(TasksView::All)),
            "done" => Ok(Command::Tasks(TasksView::Done)),
            t if is_tag(t) && !t.contains(char::is_whitespace) => {
                Ok(Command::Tasks(TasksView::Tag(t[1..].to_owned())))
            }
            _ => Err("Try `/tasks`, `/tasks all`, `/tasks done` or `/tasks #tag`.".into()),
        },
        "done" => task_n("done").map(Command::Done),
        "start" => task_n("start").map(Command::Start),
        "reopen" => task_n("reopen").map(Command::Reopen),
        "cancel" => task_n("cancel").map(Command::Cancel),
        "block" => {
            let w: Vec<&str> = rest.split_whitespace().collect();
            match w.as_slice() {
                [n] => number(n, &[]).map(|n| Command::Block { n, on: None }),
                [n, on, m] if on.eq_ignore_ascii_case("on") => number(n, &[])
                    .zip(number(m, &[]))
                    .map(|(n, m)| Command::Block { n, on: Some(m) }),
                _ => None,
            }
            .ok_or_else(|| "Try `/block 3` or `/block 3 on 5`.".into())
        }
        "due" => {
            let (n, when) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let n = number(n, &[]).ok_or("Try `/due 3 fri` or `/due 3 none`.")?;
            let when = when.trim();
            match when.to_lowercase().as_str() {
                "" => Err("Due when? Try `/due 3 fri` or `/due 3 none`.".into()),
                "none" | "clear" | "off" => Ok(Command::Due { n, when: None }),
                _ => Ok(Command::Due {
                    n,
                    when: Some(when.to_owned()),
                }),
            }
        }
        "edit" => {
            let (n, title) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            match number(n, &[]) {
                Some(n) if !title.trim().is_empty() => Ok(Command::Edit {
                    n,
                    title: title.trim().to_owned(),
                }),
                _ => Err("Try `/edit 3 New title`.".into()),
            }
        }
        "agenda" => no_args(name, rest, Command::Agenda),
        "inbox" => no_args(name, rest, Command::Inbox),
        "triage" => {
            let w: Vec<String> = rest.split_whitespace().map(str::to_lowercase).collect();
            let hint = "Try `/triage 2 task`, `/triage 2 journal decision`, `/triage 2 note` or `/triage 2 drop`.";
            let n = w.first().and_then(|n| number(n, &['i'])).ok_or(hint)?;
            match w
                .iter()
                .skip(1)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .as_slice()
            {
                ["task"] => Ok(Command::Triage {
                    n,
                    into: TriageTarget::Task,
                    kind: None,
                }),
                ["note"] => Ok(Command::Triage {
                    n,
                    into: TriageTarget::Note,
                    kind: None,
                }),
                ["drop"] => Ok(Command::Triage {
                    n,
                    into: TriageTarget::Drop,
                    kind: None,
                }),
                ["journal"] => Ok(Command::Triage {
                    n,
                    into: TriageTarget::Journal,
                    kind: None,
                }),
                ["journal", k] => JournalKind::parse(k)
                    .map(|k| Command::Triage {
                        n,
                        into: TriageTarget::Journal,
                        kind: Some(k),
                    })
                    .ok_or_else(|| format!("Journal kind `{k}`? Use {}.", kinds_list())),
                _ => Err(hint.into()),
            }
        }
        "journal" => {
            let (first, more) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            match JournalKind::parse(&first.to_lowercase()) {
                Some(kind) if more.trim().is_empty() => Err(format!("What's the {kind}?")),
                Some(kind) => Ok(Command::Journal {
                    kind,
                    text: more.trim().to_owned(),
                }),
                None if rest.is_empty() => Err(format!(
                    "What happened? Try `/journal decision use retries`. Kinds: {}.",
                    kinds_list()
                )),
                None => Ok(Command::Journal {
                    kind: JournalKind::Note,
                    text: rest.to_owned(),
                }),
            }
        }
        "log" => no_args(name, rest, Command::Log),
        "remember" => {
            if rest.is_empty() {
                Err("What should I remember? Try `/remember Sam owns the build box`.".into())
            } else {
                Ok(Command::Remember(rest.to_owned()))
            }
        }
        "memories" => match rest.to_lowercase().as_str() {
            "" => Ok(Command::Memories),
            "export" => Ok(Command::MemoriesExport),
            _ => Err("Try `/memories` or `/memories export`.".into()),
        },
        "forget" => one_number(name, rest, &['m'], "memory").map(Command::Forget),
        "pin" => one_number(name, rest, &['m'], "memory").map(Command::Pin),
        "search" => {
            if rest.is_empty() {
                Err("Search for what? Try `/search cert renewal`.".into())
            } else {
                Ok(Command::Search(rest.to_owned()))
            }
        }
        "report" => Ok(Command::Report(rest.to_owned())),
        "time" => {
            let w: Vec<&str> = rest.split_whitespace().collect();
            match w.as_slice() {
                [] => Ok(Command::Time),
                [t] if t.eq_ignore_ascii_case("today") => Ok(Command::TimeToday),
                [add, d, more @ ..] if add.eq_ignore_ascii_case("add") => {
                    let minutes = parse_duration_minutes(d).ok_or_else(|| {
                        format!("How long is `{d}`? Try 45m, 1h or 1h30m (up to 24h).")
                    })?;
                    let (task, note) = match more.split_first() {
                        Some((t, n)) if t.starts_with('#') => (
                            Some(
                                number(t, &[])
                                    .ok_or_else(|| format!("`{t}` isn't a task number."))?,
                            ),
                            n.join(" "),
                        ),
                        _ => (None, more.join(" ")),
                    };
                    Ok(Command::TimeAdd {
                        minutes,
                        task,
                        note,
                    })
                }
                _ => Err("Try `/time`, `/time today` or `/time add 45m #3 review`.".into()),
            }
        }
        "stop" => no_args(name, rest, Command::Stop),
        "ws" => match rest {
            "" => Ok(Command::Workspace),
            r if r.eq_ignore_ascii_case("list") => Ok(Command::WorkspaceList),
            r => Ok(Command::WorkspaceSwitch(r.to_owned())),
        },
        "undo" => no_args(name, rest, Command::Undo),
        other => Err(format!(
            "I don't know `/{other}`. Type `/help` for the list."
        )),
    }
}

fn kinds_list() -> String {
    JournalKind::ALL
        .iter()
        .map(|k| k.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Parse and run `input`. `None`: not a command, send it to the model.
pub fn run_command(store: &Store, ctx: &Ctx<'_>, input: &str) -> Option<Reply> {
    Some(match parse_command(input)? {
        Err(msg) => Reply::err(msg),
        Ok(cmd) => execute(store, ctx, &cmd),
    })
}

/// Run a parsed command. Failures come back as an error [`Reply`]; a
/// failed command changes nothing.
pub fn execute(store: &Store, ctx: &Ctx<'_>, cmd: &Command) -> Reply {
    match exec(store, ctx, cmd) {
        Ok(r) => r,
        Err(e) => Reply::err(e.message()),
    }
}

fn task_by_n(store: &Store, ctx: &Ctx<'_>, n: i64) -> Result<Task, WorkError> {
    store
        .get_task_by_seq(ctx.workspace_id, n)?
        .ok_or_else(|| user(format!("There's no task #{n} in this workspace.")))
}

fn set_status(store: &Store, ctx: &Ctx<'_>, t: &Task, st: TaskStatus) -> Result<Task, WorkError> {
    Ok(store.update_task(
        ctx.workspace_id,
        &t.id,
        &TaskPatch {
            status: Some(st),
            ..TaskPatch::default()
        },
        ctx.now_ms(),
    )?)
}

/// Stop the timer if it is running on `task_id`; returns its length.
fn stop_timer_on(store: &Store, ctx: &Ctx<'_>, task_id: &str) -> Result<Option<i64>, WorkError> {
    match store.open_time_entry(ctx.workspace_id)? {
        Some(e) if e.task_id.as_deref() == Some(task_id) => {
            let e = store
                .stop_timer(ctx.workspace_id, ctx.now_ms())?
                .unwrap_or(e);
            Ok(Some(e.end_ms.unwrap_or(e.start_ms) - e.start_ms))
        }
        _ => Ok(None),
    }
}

fn past_note(in_past: bool) -> &'static str {
    if in_past {
        " _(that's already past)_"
    } else {
        ""
    }
}

fn exec(store: &Store, ctx: &Ctx<'_>, cmd: &Command) -> Result<Reply, WorkError> {
    let ws = ctx.workspace_id;
    let now_ms = ctx.now_ms();
    let today = local_date(ctx.now, ctx.tz);
    match cmd {
        Command::Help => Ok(Reply::ok(HELP)),
        Command::AddTask {
            title,
            when,
            priority,
            tags,
        } => {
            let w = when
                .as_deref()
                .map(|s| parse_when(s, ctx.now, ctx.tz))
                .transpose()
                .map_err(|e| {
                    user(format!(
                        "{e} (If \"due\" is part of the title, put the title in quotes: `/task \"pay dues\"`.)"
                    ))
                })?;
            let mut nt = NewTask::titled(title.clone(), "command");
            nt.priority = priority.unwrap_or(Priority::Normal);
            nt.tags.clone_from(tags);
            nt.due = w.map(|w| w.due);
            let t = store.create_task(ws, &nt, now_ms)?;
            Ok(Reply::ok(format!(
                "Added {}{}",
                task_line(&t, ctx.now, ctx.tz),
                past_note(w.is_some_and(|w| w.in_past))
            )))
        }
        Command::Tasks(view) => list_tasks(store, ctx, view),
        Command::Done(n) => {
            let t = task_by_n(store, ctx, *n)?;
            if t.status == TaskStatus::Done {
                return Ok(Reply::ok(format!("**#{n}** is already done.")));
            }
            let (t, timed) = store.atomically(|_| -> Result<_, WorkError> {
                let t = set_status(store, ctx, &t, TaskStatus::Done)?;
                let timed = stop_timer_on(store, ctx, &t.id)?;
                Ok((t, timed))
            })?;
            let extra = timed
                .map(|ms| format!(" Timer stopped at {}.", duration(ms)))
                .unwrap_or_default();
            Ok(Reply::ok(format!(
                "Nice! Done: **#{}** {}.{extra}",
                t.seq,
                md(&t.title)
            ))
            .with(Action::TaskCompleted { task_id: t.id }))
        }
        Command::Start(n) => {
            let t = task_by_n(store, ctx, *n)?;
            if !t.status.is_active() {
                return Err(user(format!(
                    "**#{n}** is {}. `/reopen {n}` first if it needs more work.",
                    t.status.as_str()
                )));
            }
            let (t, stopped) = store.atomically(|_| -> Result<_, WorkError> {
                let t = set_status(store, ctx, &t, TaskStatus::InProgress)?;
                let (_, stopped) = store.start_timer(ws, Some(&t.id), "", now_ms)?;
                Ok((t, stopped))
            })?;
            let mut s = format!("Started **#{}** {}. Timer running.", t.seq, md(&t.title));
            if let Some(e) = stopped {
                let what = match e.task_id.as_deref().map(|id| store.get_task(ws, id)) {
                    Some(Ok(Some(p))) => format!("for #{}", p.seq),
                    _ => "that was running".into(),
                };
                let _ = write!(
                    s,
                    " (Stopped the timer {what} at {}.)",
                    duration(e.end_ms.unwrap_or(e.start_ms) - e.start_ms)
                );
            }
            Ok(Reply::ok(s))
        }
        Command::Reopen(n) => {
            let t = task_by_n(store, ctx, *n)?;
            if t.status == TaskStatus::Open {
                return Ok(Reply::ok(format!("**#{n}** is already open.")));
            }
            let t = set_status(store, ctx, &t, TaskStatus::Open)?;
            Ok(Reply::ok(format!(
                "Reopened {}",
                task_line(&t, ctx.now, ctx.tz)
            )))
        }
        Command::Cancel(n) => {
            let t = task_by_n(store, ctx, *n)?;
            if t.status == TaskStatus::Cancelled {
                return Ok(Reply::ok(format!("**#{n}** is already cancelled.")));
            }
            let t = store.atomically(|_| -> Result<_, WorkError> {
                let t = set_status(store, ctx, &t, TaskStatus::Cancelled)?;
                stop_timer_on(store, ctx, &t.id)?;
                Ok(t)
            })?;
            Ok(Reply::ok(format!(
                "Cancelled **#{}** {}.",
                t.seq,
                md(&t.title)
            )))
        }
        Command::Block { n, on } => {
            let t = task_by_n(store, ctx, *n)?;
            let other = on.map(|m| task_by_n(store, ctx, m)).transpose()?;
            if !t.status.is_active() {
                return Err(user(format!("**#{n}** is {}.", t.status.as_str())));
            }
            let t = store.atomically(|_| -> Result<_, WorkError> {
                if let Some(o) = &other {
                    store.add_task_dep(ws, &t.id, &o.id, now_ms)?;
                }
                set_status(store, ctx, &t, TaskStatus::Blocked)
            })?;
            let on = other
                .map(|o| format!(", waiting on **#{}** {}", o.seq, md(&o.title)))
                .unwrap_or_default();
            Ok(Reply::ok(format!(
                "**#{}** {} is blocked{on}.",
                t.seq,
                md(&t.title)
            )))
        }
        Command::Due { n, when } => {
            let t = task_by_n(store, ctx, *n)?;
            let w = when
                .as_deref()
                .map(|s| parse_when(s, ctx.now, ctx.tz))
                .transpose()
                .map_err(user)?;
            let t = store.update_task(
                ws,
                &t.id,
                &TaskPatch {
                    due: Some(w.map(|w| w.due)),
                    ..TaskPatch::default()
                },
                now_ms,
            )?;
            Ok(Reply::ok(match t.due {
                Some(d) => format!(
                    "**#{}** is now due {}.{}",
                    t.seq,
                    fmt_due(d, ctx.now, ctx.tz),
                    past_note(w.is_some_and(|w| w.in_past))
                ),
                None => format!("**#{}** has no due date now.", t.seq),
            }))
        }
        Command::Edit { n, title } => {
            let t = task_by_n(store, ctx, *n)?;
            let t = store.update_task(
                ws,
                &t.id,
                &TaskPatch {
                    title: Some(title.clone()),
                    ..TaskPatch::default()
                },
                now_ms,
            )?;
            Ok(Reply::ok(format!(
                "Renamed: {}",
                task_line(&t, ctx.now, ctx.tz)
            )))
        }
        Command::Agenda => show_agenda(store, ctx),
        Command::Inbox => {
            let items = store.list_untriaged_inbox(ws)?;
            if items.is_empty() {
                return Ok(Reply::ok("Inbox is empty."));
            }
            let mut s = format!("**Inbox** ({})\n\n", items.len());
            for i in items.iter().take(20) {
                let d = local_date(
                    Timestamp::from_millisecond(i.created_ms).unwrap_or(ctx.now),
                    ctx.tz,
                );
                let _ = writeln!(
                    s,
                    "- **I{}** {} _({})_",
                    i.seq,
                    md(&clip(&i.raw_text, 160)),
                    crate::when::fmt_day(d, today)
                );
            }
            if items.len() > 20 {
                let _ = writeln!(s, "- …and {} more", items.len() - 20);
            }
            s.push_str("\nTriage with `/triage 2 task`, `journal [kind]`, `note` or `drop`.");
            Ok(Reply::ok(s))
        }
        Command::Triage { n, into, kind } => {
            let r = store.atomically(|_| triage(store, ctx, *n, *into, *kind, "inbox"))?;
            let reply = Reply::ok(r.note);
            Ok(match r.created {
                Some(("journal", id)) => reply.with(Action::JournalAdded { entry_id: id }),
                _ => reply,
            })
        }
        Command::Journal { kind, text } => {
            let e = store.add_journal(ws, *kind, text, Evidence::User, None, now_ms)?;
            Ok(Reply::ok(format!(
                "Journal **J{}** ({}): {}",
                e.seq,
                e.kind,
                md(&clip(&e.text, 200))
            ))
            .with(Action::JournalAdded { entry_id: e.id }))
        }
        Command::Log => {
            let from = start_of_day_ms(today, ctx.tz);
            let to = start_of_day_ms(add_days(today, 1), ctx.tz);
            let entries = store.list_journal_between(ws, from, to)?;
            if entries.is_empty() {
                return Ok(Reply::ok(
                    "Nothing in the journal today. Add with `/journal decision ...`.",
                ));
            }
            let mut s = format!("**Today's journal** ({})\n\n", entries.len());
            for e in &entries {
                let _ = writeln!(
                    s,
                    "- **J{}** {} · {} · {}",
                    e.seq,
                    e.kind,
                    hhmm(e.created_ms, ctx.tz),
                    md(&clip(&e.text, 200))
                );
            }
            Ok(Reply::ok(s))
        }
        Command::Remember(text) => {
            // Asked for in so many words: pinned, so every chat here has it.
            let m = store.add_memory(ws, text, MemorySource::User, now_ms)?;
            store.set_memory_pinned(ws, &m.id, true, now_ms)?;
            Ok(Reply::ok(format!(
                "Got it, I'll keep that in mind in every chat here (**M{}**). `/pin {}` unpins it; `/forget {}` deletes it.",
                m.seq, m.seq, m.seq
            )))
        }
        Command::Memories => {
            let ms = store.list_memories(ws)?;
            if ms.is_empty() {
                return Ok(Reply::ok("No memories here yet. `/remember ...` adds one."));
            }
            let mut s = format!("**Memories** ({})\n\n", ms.len());
            for m in &ms {
                let _ = writeln!(
                    s,
                    "- **M{}** {}{}{}",
                    m.seq,
                    md(&clip(&m.text, 200)),
                    if m.pinned { " · pinned" } else { "" },
                    if m.source == MemorySource::Model {
                        " · saved by the model"
                    } else {
                        ""
                    }
                );
            }
            s.push_str("\n`/pin 2` toggles pinning, `/forget 2` deletes.");
            Ok(Reply::ok(s))
        }
        Command::MemoriesExport => export_memories(store, ctx),
        Command::Forget(n) => {
            let m = store
                .get_memory_by_seq(ws, *n)?
                .ok_or_else(|| user(format!("There's no memory M{n} here.")))?;
            store.delete_memory(ws, &m.id)?;
            Ok(Reply::ok(format!("Forgotten: M{n}.")))
        }
        Command::Pin(n) => {
            let m = store
                .get_memory_by_seq(ws, *n)?
                .ok_or_else(|| user(format!("There's no memory M{n} here.")))?;
            store.set_memory_pinned(ws, &m.id, !m.pinned, now_ms)?;
            Ok(Reply::ok(if m.pinned {
                format!("Unpinned M{n}.")
            } else {
                format!("Pinned M{n}: I'll keep it in mind in every chat here.")
            }))
        }
        Command::Search(q) => {
            let hits = store.search(ws, q, 10)?;
            if hits.is_empty() {
                return Ok(Reply::ok(format!("Nothing found for \"{}\".", md(q))));
            }
            let mut s = format!("**Found** {}\n\n", plural(hits.len(), "match", "matches"));
            for h in &hits {
                let d = local_date(
                    Timestamp::from_millisecond(h.created_ms).unwrap_or(ctx.now),
                    ctx.tz,
                );
                let label = match (h.kind, h.seq) {
                    (SearchKind::Task, Some(n)) => format!("task **#{n}**"),
                    (SearchKind::Journal, Some(n)) => format!("journal **J{n}**"),
                    (SearchKind::Memory, Some(n)) => format!("memory **M{n}**"),
                    (SearchKind::Inbox, Some(n)) => format!("inbox **I{n}**"),
                    _ => format!("chat, {}", crate::when::fmt_day(d, today)),
                };
                let _ = writeln!(s, "- {label}: {}", md(&clip(&h.snippet, 160)));
            }
            Ok(Reply::ok(s))
        }
        Command::Report(arg) => {
            let range = parse_range(arg, ctx.now, ctx.tz).map_err(user)?;
            let data = report_data(store, ws, range, ctx.tz)?;
            let name = store
                .get_workspace(ws)?
                .map_or_else(|| ws.to_owned(), |w| w.name);
            Ok(Reply::ok(report_markdown(&data, &name, ctx.now, ctx.tz))
                .with(Action::ReportDrafted))
        }
        Command::Time => {
            let total = today_total_ms(store, ctx)?;
            Ok(Reply::ok(match store.open_time_entry(ws)? {
                Some(e) => format!(
                    "Timer running{} since {} ({}). Today: {}. `/stop` to stop.",
                    timer_subject(store, ws, e.task_id.as_deref(), &e.note)?,
                    hhmm(e.start_ms, ctx.tz),
                    duration(now_ms - e.start_ms),
                    duration(total)
                ),
                None => format!(
                    "No timer running. Today: {}. `/start 3` starts one on a task.",
                    duration(total)
                ),
            }))
        }
        Command::TimeToday => {
            let (from, to) = (
                start_of_day_ms(today, ctx.tz),
                start_of_day_ms(add_days(today, 1), ctx.tz),
            );
            let entries = store.list_time_entries_between(ws, from, to)?;
            if entries.is_empty() {
                return Ok(Reply::ok("No time tracked today."));
            }
            let mut s = String::from("**Time today**\n\n");
            let mut total = 0;
            for e in &entries {
                let end = e.end_ms.unwrap_or(now_ms).min(to);
                let start = e.start_ms.max(from);
                let ms = (end - start).max(0);
                total += ms;
                let _ = writeln!(
                    s,
                    "- {}–{} · {}{}{}",
                    hhmm(start, ctx.tz),
                    if e.end_ms.is_some() {
                        hhmm(end, ctx.tz)
                    } else {
                        "now".into()
                    },
                    duration(ms),
                    timer_subject(store, ws, e.task_id.as_deref(), &e.note)?,
                    if e.manual { " _(added by hand)_" } else { "" }
                );
            }
            let _ = write!(s, "\n**Total** {}", duration(total));
            Ok(Reply::ok(s))
        }
        Command::TimeAdd {
            minutes,
            task,
            note,
        } => {
            let task = task.map(|n| task_by_n(store, ctx, n)).transpose()?;
            let e = store.add_manual_time(
                ws,
                task.as_ref().map(|t| t.id.as_str()),
                note,
                now_ms - minutes * 60_000,
                now_ms,
            )?;
            Ok(Reply::ok(format!(
                "Added {}{}.",
                duration(e.end_ms.unwrap_or(e.start_ms) - e.start_ms),
                timer_subject(store, ws, e.task_id.as_deref(), &e.note)?
            )))
        }
        Command::Stop => Ok(Reply::ok(match store.stop_timer(ws, now_ms)? {
            Some(e) => format!(
                "Stopped after {}{}.",
                duration(e.end_ms.unwrap_or(e.start_ms) - e.start_ms),
                timer_subject(store, ws, e.task_id.as_deref(), &e.note)?
            ),
            None => "No timer is running.".into(),
        })),
        Command::Workspace => {
            let name = store
                .get_workspace(ws)?
                .map_or_else(|| ws.to_owned(), |w| w.name);
            Ok(Reply::ok(format!(
                "You're in **{}**. `/ws list` shows all, `/ws Name` switches (or creates).",
                md(&name)
            )))
        }
        Command::WorkspaceList => {
            let mut s = String::from("**Workspaces**\n\n");
            for w in store.list_workspaces()? {
                let _ = writeln!(
                    s,
                    "- {}{}{}",
                    md(&w.name),
                    if w.id == ws { " · _current_" } else { "" },
                    if w.archived { " · archived" } else { "" }
                );
            }
            Ok(Reply::ok(s))
        }
        Command::WorkspaceSwitch(name) => switch_workspace(store, ctx, name),
        Command::Undo => Ok(Reply::ok(crate::undo::undo_last(
            store, ws, ctx.now, ctx.tz,
        )?)),
    }
}

fn timer_subject(
    store: &Store,
    ws: &str,
    task_id: Option<&str>,
    note: &str,
) -> Result<String, WorkError> {
    let mut s = String::new();
    if let Some(t) = task_id
        .map(|id| store.get_task(ws, id))
        .transpose()?
        .flatten()
    {
        let _ = write!(s, " on **#{}** {}", t.seq, md(&clip(&t.title, 60)));
    }
    if !note.is_empty() {
        let _ = write!(s, " ({})", md(&clip(note, 60)));
    }
    Ok(s)
}

fn today_total_ms(store: &Store, ctx: &Ctx<'_>) -> Result<i64, WorkError> {
    let today = local_date(ctx.now, ctx.tz);
    let (from, to) = (
        start_of_day_ms(today, ctx.tz),
        start_of_day_ms(add_days(today, 1), ctx.tz),
    );
    Ok(store
        .list_time_entries_between(ctx.workspace_id, from, to)?
        .iter()
        .map(|e| (e.end_ms.unwrap_or(ctx.now_ms()).min(to) - e.start_ms.max(from)).max(0))
        .sum())
}

fn list_tasks(store: &Store, ctx: &Ctx<'_>, view: &TasksView) -> Result<Reply, WorkError> {
    const MAX: usize = 25;
    let ws = ctx.workspace_id;
    let (mut tasks, heading, empty) = match view {
        TasksView::Active => (
            store.list_tasks(ws, &TaskFilter::active())?,
            "Open tasks".to_owned(),
            "No open tasks. Add one with `/task ...`.".to_owned(),
        ),
        TasksView::All => (
            store.list_tasks(ws, &TaskFilter::default())?,
            "All tasks".to_owned(),
            "No tasks yet.".to_owned(),
        ),
        TasksView::Done => (
            store.list_tasks(
                ws,
                &TaskFilter {
                    statuses: vec![TaskStatus::Done],
                    tag: None,
                },
            )?,
            "Done".to_owned(),
            "Nothing done yet.".to_owned(),
        ),
        TasksView::Tag(tag) => (
            store.list_tasks(
                ws,
                &TaskFilter {
                    tag: Some(tag.clone()),
                    ..TaskFilter::active()
                },
            )?,
            format!("Open tasks tagged \\#{}", md(tag)),
            format!("No open tasks tagged \\#{}.", md(tag)),
        ),
    };
    if tasks.is_empty() {
        return Ok(Reply::ok(empty));
    }
    match view {
        TasksView::Done => tasks.sort_by_key(|t| std::cmp::Reverse((t.completed_ms, t.seq))),
        TasksView::All => {}
        _ => sort_by_due(&mut tasks, ctx.tz),
    }
    let mut s = format!("**{heading}** ({})\n\n", tasks.len());
    for t in tasks.iter().take(MAX) {
        let _ = writeln!(s, "- {}", task_line(t, ctx.now, ctx.tz));
    }
    if tasks.len() > MAX {
        let _ = writeln!(s, "- …and {} more", tasks.len() - MAX);
    }
    Ok(Reply::ok(s))
}

fn show_agenda(store: &Store, ctx: &Ctx<'_>) -> Result<Reply, WorkError> {
    let a = agenda(store, ctx.workspace_id, ctx.now, ctx.tz)?;
    if a.is_empty() {
        let mut s = String::from("All clear: nothing overdue, due this week or blocked.");
        if a.no_due > 0 {
            let _ = write!(
                s,
                " {} with no due date.",
                plural(a.no_due, "open task", "open tasks")
            );
        }
        return Ok(Reply::ok(s));
    }
    let mut s = String::new();
    for (title, list) in [
        ("Overdue", &a.overdue),
        ("Today", &a.today),
        ("Next 7 days", &a.upcoming),
    ] {
        if list.is_empty() {
            continue;
        }
        let _ = writeln!(s, "**{title}**\n");
        for t in list.iter().take(15) {
            let _ = writeln!(s, "- {}", task_line(t, ctx.now, ctx.tz));
        }
        if list.len() > 15 {
            let _ = writeln!(s, "- …and {} more", list.len() - 15);
        }
        s.push('\n');
    }
    if !a.blocked.is_empty() {
        s.push_str("**Blocked**\n\n");
        for b in &a.blocked {
            let wait = if b.waiting_on.is_empty() {
                String::new()
            } else {
                let ns: Vec<String> = b.waiting_on.iter().map(|n| format!("#{n}")).collect();
                format!(" · waiting on {}", ns.join(", "))
            };
            let _ = writeln!(s, "- {}{wait}", task_line(&b.task, ctx.now, ctx.tz));
        }
        s.push('\n');
    }
    let mut foot = Vec::new();
    if a.no_due > 0 {
        foot.push(format!(
            "{} with no due date",
            plural(a.no_due, "open task", "open tasks")
        ));
    }
    if a.inbox_untriaged > 0 {
        foot.push(format!(
            "{} to triage (`/inbox`)",
            plural(
                usize::try_from(a.inbox_untriaged).unwrap_or(0),
                "inbox item",
                "inbox items"
            )
        ));
    }
    if !foot.is_empty() {
        let _ = write!(s, "_{}_", foot.join(" · "));
    }
    Ok(Reply::ok(s.trim_end().to_owned()))
}

/// Result of triaging one inbox item.
pub(crate) struct Triaged {
    pub note: String,
    pub inbox_id: String,
    pub created: Option<(&'static str, String)>,
    pub seq: i64,
}

/// Triage inbox item `n`. Run inside a transaction.
pub(crate) fn triage(
    store: &Store,
    ctx: &Ctx<'_>,
    n: i64,
    into: TriageTarget,
    kind: Option<JournalKind>,
    task_source: &str,
) -> Result<Triaged, WorkError> {
    triage_with_title(store, ctx, n, into, kind, task_source, None, Evidence::User)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn triage_with_title(
    store: &Store,
    ctx: &Ctx<'_>,
    n: i64,
    into: TriageTarget,
    kind: Option<JournalKind>,
    task_source: &str,
    title: Option<&str>,
    evidence: Evidence,
) -> Result<Triaged, WorkError> {
    let ws = ctx.workspace_id;
    let now_ms = ctx.now_ms();
    let item = store
        .get_inbox_by_seq(ws, n)?
        .ok_or_else(|| user(format!("There's no inbox item I{n} here.")))?;
    if item.triaged {
        return Err(user(format!("I{n} was already triaged.")));
    }
    let text = item.raw_text.trim();
    let (created, note) = match into {
        TriageTarget::Task => {
            let mut nt = NewTask::titled(
                title.map_or_else(|| clip(text, 200), str::to_owned),
                task_source,
            );
            if title.is_some() || text.chars().count() > 200 {
                nt.description = text.to_owned();
            }
            let t = store.create_task(ws, &nt, now_ms)?;
            let note = format!("I{n} is now task {}", task_line(&t, ctx.now, ctx.tz));
            (Some(("task", t.id)), note)
        }
        TriageTarget::Journal | TriageTarget::Note => {
            let k = if into == TriageTarget::Note {
                JournalKind::Note
            } else {
                kind.unwrap_or(JournalKind::Note)
            };
            let e = store.add_journal(ws, k, text, evidence, None, now_ms)?;
            (
                Some(("journal", e.id)),
                format!("I{n} is now journal **J{}** ({k}).", e.seq),
            )
        }
        TriageTarget::Drop => (None, format!("Dropped I{n}.")),
    };
    store.mark_inbox_triaged(
        ws,
        &item.id,
        into,
        created.as_ref().map(|(_, id)| id.as_str()),
        now_ms,
    )?;
    Ok(Triaged {
        note,
        inbox_id: item.id,
        created,
        seq: n,
    })
}

fn export_memories(store: &Store, ctx: &Ctx<'_>) -> Result<Reply, WorkError> {
    let dir = ctx
        .export_dir
        .ok_or_else(|| user("Export isn't set up (no export folder)."))?;
    let ws = store
        .get_workspace(ctx.workspace_id)?
        .ok_or_else(|| user("This workspace no longer exists."))?;
    let today = local_date(ctx.now, ctx.tz);
    let ms = store.list_memories(ctx.workspace_id)?;
    let mut doc = format!(
        "# Little Guy memories: {}\n\nExported {} ({}).\n\n",
        ws.name,
        today,
        plural(ms.len(), "memory", "memories")
    );
    for m in &ms {
        let d = local_date(
            Timestamp::from_millisecond(m.created_ms).unwrap_or(ctx.now),
            ctx.tz,
        );
        let _ = writeln!(
            doc,
            "- {}{} _(M{}, saved by {} on {})_",
            if m.pinned { "**pinned:** " } else { "" },
            md(&m.text),
            m.seq,
            if m.source == MemorySource::User {
                "you"
            } else {
                "the model"
            },
            d
        );
    }
    let slug: String = ws
        .name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() {
        "workspace".to_owned()
    } else {
        slug
    };
    std::fs::create_dir_all(dir)
        .map_err(|e| user(format!("Couldn't create the export folder: {e}")))?;
    let path = dir.join(format!("little-guy-memories-{slug}-{today}.md"));
    std::fs::write(&path, doc).map_err(|e| user(format!("Couldn't write the export: {e}")))?;
    Ok(Reply::ok(format!(
        "Exported {} to `{}`.",
        plural(ms.len(), "memory", "memories"),
        path.display()
    ))
    .with(Action::FileWritten { path }))
}

fn switch_workspace(store: &Store, ctx: &Ctx<'_>, name: &str) -> Result<Reply, WorkError> {
    let name = name.trim();
    if let Some(w) = store
        .find_workspace_by_name(name)?
        .or(store.get_workspace(name)?)
    {
        if w.id == ctx.workspace_id {
            return Ok(Reply::ok(format!("You're already in **{}**.", md(&w.name))));
        }
        let msg = format!("Switched to **{}**.", md(&w.name));
        return Ok(Reply::ok(msg).with(Action::SwitchWorkspace {
            id: w.id,
            name: w.name,
        }));
    }
    if name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(user("Workspace names are up to 40 characters on one line."));
    }
    let id = store.new_id()?;
    let w = store.create_workspace_at(&id, name, ctx.now_ms())?;
    Ok(Reply::ok(format!(
        "Created workspace **{}** and switched to it. Its tasks, journal, memories and chats are kept apart from other workspaces.",
        md(&w.name)
    ))
    .with(Action::SwitchWorkspace { id: w.id, name: w.name }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Command, String> {
        parse_command(s).expect("should be a command")
    }

    #[test]
    fn non_commands() {
        for s in [
            "hello",
            "what is /tasks?",
            "",
            " ",
            "/",
            "/usr/bin/env",
            "/ 3",
            "//task x",
            "/3",
        ] {
            assert!(parse_command(s).is_none(), "{s:?}");
        }
    }

    #[test]
    fn add_task_forms() {
        assert_eq!(
            p("/task Renew the gateway cert due fri at 3pm !high #ops #Certs"),
            Ok(Command::AddTask {
                title: "Renew the gateway cert".into(),
                when: Some("fri at 3pm".into()),
                priority: Some(Priority::High),
                tags: vec!["ops".into(), "certs".into()],
            })
        );
        // Last "due" splits; "#3" is not a tag.
        assert_eq!(
            p("/task review due diligence for #3 due tomorrow"),
            Ok(Command::AddTask {
                title: "review due diligence for #3".into(),
                when: Some("tomorrow".into()),
                priority: None,
                tags: vec![],
            })
        );
        assert_eq!(
            p("/TASK \"pay dues\" due dec 12"),
            Ok(Command::AddTask {
                title: "pay dues".into(),
                when: Some("dec 12".into()),
                priority: None,
                tags: vec![],
            })
        );
        assert_eq!(
            p("/task call Sam"),
            Ok(Command::AddTask {
                title: "call Sam".into(),
                when: None,
                priority: None,
                tags: vec![],
            })
        );
        assert!(p("/task").unwrap_err().contains("What's the task"));
        assert!(p("/task x due").unwrap_err().contains("Due when"));
        assert!(p("/task x !someday").unwrap_err().contains("Priority"));
        assert!(p("/task x !high !low")
            .unwrap_err()
            .contains("one priority"));
        assert!(p("/task \"x\" y")
            .unwrap_err()
            .contains("inside the quotes"));
        assert!(p("/task \"x").unwrap_err().contains("quote"));
        assert!(p("/task #ops due fri").unwrap_err().contains("title"));
    }

    #[test]
    fn numbered_commands() {
        assert_eq!(p("/done 3"), Ok(Command::Done(3)));
        assert_eq!(p("/done #3"), Ok(Command::Done(3)));
        assert_eq!(p("/start 12"), Ok(Command::Start(12)));
        assert!(p("/done").is_err());
        assert!(p("/done three").is_err());
        assert!(p("/done 3 4").is_err());
        assert!(p("/done 0").is_err());
        assert!(p("/done -1").is_err());
        assert_eq!(p("/block 3"), Ok(Command::Block { n: 3, on: None }));
        assert_eq!(
            p("/block 3 on #5"),
            Ok(Command::Block { n: 3, on: Some(5) })
        );
        assert!(p("/block 3 by 5").is_err());
        assert_eq!(
            p("/due 3 next fri"),
            Ok(Command::Due {
                n: 3,
                when: Some("next fri".into())
            })
        );
        assert_eq!(p("/due 3 none"), Ok(Command::Due { n: 3, when: None }));
        assert!(p("/due 3").is_err());
        assert!(p("/due x fri").is_err());
        assert_eq!(
            p("/edit 3 New  title"),
            Ok(Command::Edit {
                n: 3,
                title: "New  title".into()
            })
        );
        assert!(p("/edit 3").is_err());
        assert_eq!(p("/forget m2"), Ok(Command::Forget(2)));
        assert_eq!(p("/pin M2"), Ok(Command::Pin(2)));
        assert!(p("/forget j2").is_err());
    }

    #[test]
    fn other_commands() {
        assert_eq!(p("/tasks"), Ok(Command::Tasks(TasksView::Active)));
        assert_eq!(p("/tasks ALL"), Ok(Command::Tasks(TasksView::All)));
        assert_eq!(
            p("/tasks #ops"),
            Ok(Command::Tasks(TasksView::Tag("ops".into())))
        );
        assert!(p("/tasks soon").is_err());
        assert_eq!(p("/agenda"), Ok(Command::Agenda));
        assert!(p("/agenda tomorrow").unwrap_err().contains("doesn't take"));
        assert_eq!(
            p("/triage i2 journal decision"),
            Ok(Command::Triage {
                n: 2,
                into: TriageTarget::Journal,
                kind: Some(JournalKind::Decision)
            })
        );
        assert_eq!(
            p("/triage 2 drop"),
            Ok(Command::Triage {
                n: 2,
                into: TriageTarget::Drop,
                kind: None
            })
        );
        assert!(p("/triage 2 bin").is_err());
        assert!(p("/triage 2 journal vibes")
            .unwrap_err()
            .contains("Journal kind"));
        assert_eq!(
            p("/journal decision use retries with jitter"),
            Ok(Command::Journal {
                kind: JournalKind::Decision,
                text: "use retries with jitter".into()
            })
        );
        assert_eq!(
            p("/journal deployed the fix"),
            Ok(Command::Journal {
                kind: JournalKind::Note,
                text: "deployed the fix".into()
            })
        );
        assert!(p("/journal decision")
            .unwrap_err()
            .contains("What's the decision"));
        assert!(p("/journal").is_err());
        assert_eq!(p("/memories export"), Ok(Command::MemoriesExport));
        assert_eq!(p("/report"), Ok(Command::Report(String::new())));
        assert_eq!(p("/time"), Ok(Command::Time));
        assert_eq!(p("/time today"), Ok(Command::TimeToday));
        assert_eq!(
            p("/time add 1h30m #3 code review"),
            Ok(Command::TimeAdd {
                minutes: 90,
                task: Some(3),
                note: "code review".into()
            })
        );
        assert_eq!(
            p("/time add 45m"),
            Ok(Command::TimeAdd {
                minutes: 45,
                task: None,
                note: String::new()
            })
        );
        assert!(p("/time add 25h").is_err());
        assert!(p("/time add soon").is_err());
        assert_eq!(p("/ws"), Ok(Command::Workspace));
        assert_eq!(p("/ws list"), Ok(Command::WorkspaceList));
        assert_eq!(
            p("/ws Garage Project"),
            Ok(Command::WorkspaceSwitch("Garage Project".into()))
        );
        assert_eq!(p("/undo"), Ok(Command::Undo));
        assert_eq!(p("/help"), Ok(Command::Help));
        assert!(p("/frobnicate").unwrap_err().contains("/help"));
    }
}
