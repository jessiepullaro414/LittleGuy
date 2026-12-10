//! `/jobs`, `/job ...`, `/scripts`, `/script ...`. Instant and offline, in
//! the current workspace only. Approving, enabling, running and deleting
//! happen only here: the model has no tool for any of them.

use crate::model::{Builtin, JobAction, ToolScope, MAX_PROMPT_CHARS};
use crate::schedule::{fmt_local, fmt_next, parse_schedule, Schedule};
use crate::scheduler::{job_schedule, queue_manual_run};
use crate::scripts::{edit_script_body, fingerprint, save_script, sha256_hex, ApprovedScript};
use jiff::Timestamp;
use littleguy_store::{
    Job, JobActionKind, MissedPolicy, NewJob, NotifyRule, Provenance, Script, ScriptLanguage, Store,
};
use littleguy_work::fmt::{clip, md};
use littleguy_work::report::parse_range;
use littleguy_work::{Action, Button, Ctx, Reply, WorkError};
use std::fmt::Write as _;

/// A parsed jobs or scripts command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobsCommand {
    /// `/jobs`
    Jobs,
    /// `/job` or `/job help`
    JobHelp,
    /// `/job add <schedule> : <action>`
    JobAdd {
        /// Schedule words.
        schedule: String,
        /// `/agenda`, `/report <range>`, `/script <n>`, or a prompt.
        action: String,
    },
    /// `/job <n>` or `/job show <n>`
    JobShow(i64),
    /// `/job pause <n>`
    JobPause(i64),
    /// `/job resume <n>`
    JobResume(i64),
    /// `/job delete <n>`
    JobDelete(i64),
    /// `/job run <n>`
    JobRun(i64),
    /// `/job approve <n>`
    JobApprove(i64),
    /// `/job rename <n> <name>`
    JobRename(i64, String),
    /// `/job when <n> <schedule>`
    JobWhen(i64, String),
    /// `/job notify <n> always|failures|never|critical`
    JobNotify(i64, NotifyRule),
    /// `/job missed <n> coalesce|skip|replay [cap]`
    JobMissed(i64, MissedPolicy, u32),
    /// `/scripts`
    Scripts,
    /// `/script` or `/script help`
    ScriptHelp,
    /// `/script add powershell|python <name>` + body on the next lines
    ScriptAdd {
        /// Language.
        language: ScriptLanguage,
        /// Name.
        name: String,
        /// Body.
        body: String,
    },
    /// `/script edit <n>` + new body on the next lines
    ScriptEdit(i64, String),
    /// `/script show <n>`
    ScriptShow(i64),
    /// `/script approve <n> [fingerprint] [run]`
    ScriptApprove {
        /// Script number.
        n: i64,
        /// Approve only if the body still has this fingerprint.
        fingerprint: Option<String>,
        /// Run it straight after approving.
        run: bool,
    },
    /// `/script run <n>`
    ScriptRun(i64),
    /// `/script delete <n>`
    ScriptDelete(i64),
}

const JOB_HELP: &str = "\
**Jobs** run on a schedule while Little Guy is open.

- `/job add every weekday at 8:30 : /agenda`
- `/job add every friday at 4pm : /report week`
- `/job add every 2 hours : check my open PRs and list the ones waiting on me`
- `/job add on the 1st of every month at 9am : /script 2`
- `/jobs` · `/job 3` · `/job run 3` · `/job pause 3` · `/job resume 3` · `/job delete 3`
- `/job approve 3` (jobs the model proposes wait for this)
- `/job rename 3 <name>` · `/job when 3 <schedule>`
- `/job notify 3 always|failures|never|critical` (critical shows in quiet mode)
- `/job missed 3 coalesce|skip|replay [n]` (slots missed while closed or asleep)

Schedules: every day at 5pm, every weekday at 8:30, every mon and thu at 9am, every 2 hours, every 30 minutes on weekdays between 9am and 5pm, on the 1st of every month at 9am, tomorrow at 9am, dec 12 at 3pm.";

const SCRIPT_HELP: &str = "\
**Scripts** are saved PowerShell or Python. They run as you, with your files and network: they are not sandboxed, so every script needs your review and approval, and any change needs it again.

- `/script add powershell Disk check` with the script on the following lines
- `/scripts` · `/script show 2` · `/script approve 2` · `/script run 2` · `/script delete 2`
- `/script approve 2 run` approves it and runs it straight away
- `/script edit 2` with the new script on the following lines (clears the approval)";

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

/// Split `/job add` text at the first colon that is not inside a time
/// (a colon with digits on both sides, as in 8:30, is part of the time).
fn split_action(s: &str) -> Option<(&str, &str)> {
    let b = s.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        if c == b':' {
            let digit_before = i > 0 && b[i - 1].is_ascii_digit();
            let digit_after = b.get(i + 1).is_some_and(u8::is_ascii_digit);
            if !(digit_before && digit_after) {
                return Some((s[..i].trim(), s[i + 1..].trim()));
            }
        }
    }
    None
}

/// Parse `input`. `None`: not one of these commands (let `littleguy_work`
/// or the model have it). `Some(Err)`: ours, but not understood.
pub fn parse_command(input: &str) -> Option<Result<JobsCommand, String>> {
    let s = input.trim();
    let body = s.strip_prefix('/')?;
    let (head, tail) = match body.split_once('\n') {
        Some((h, t)) => (h.trim_end(), Some(t)),
        None => (body, None),
    };
    let (name, rest) = match head.find(char::is_whitespace) {
        Some(i) => (&head[..i], head[i..].trim()),
        None => (head, ""),
    };
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "jobs" => Some(if rest.is_empty() || rest.eq_ignore_ascii_case("list") {
            Ok(JobsCommand::Jobs)
        } else {
            Err("`/jobs` doesn't take anything after it. Try `/job help`.".into())
        }),
        "scripts" => Some(if rest.is_empty() || rest.eq_ignore_ascii_case("list") {
            Ok(JobsCommand::Scripts)
        } else {
            Err("`/scripts` doesn't take anything after it. Try `/script help`.".into())
        }),
        "job" => Some(parse_job(rest, tail)),
        "script" => Some(parse_script(rest, tail)),
        _ => None,
    }
}

fn parse_job(rest: &str, tail: Option<&str>) -> Result<JobsCommand, String> {
    let rest = match tail {
        // A job is one line; allow a prompt to continue on the next lines.
        Some(t) => format!("{rest}\n{t}"),
        None => rest.to_owned(),
    };
    let rest = rest.trim();
    let (verb, args) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim()),
        None => (rest, ""),
    };
    let verb_l = verb.to_ascii_lowercase();
    let n_only = |what: &str| -> Result<i64, String> {
        let mut w = args.split_whitespace();
        match (w.next().and_then(|x| number(x, &[])), w.next()) {
            (Some(n), None) => Ok(n),
            _ => Err(format!("Which job? Try `/job {what} 3`.")),
        }
    };
    let n_and_rest = |what: &str, example: &str| -> Result<(i64, String), String> {
        let (first, more) = match args.find(char::is_whitespace) {
            Some(i) => (&args[..i], args[i..].trim()),
            None => (args, ""),
        };
        match number(first, &[]) {
            Some(n) if !more.is_empty() => Ok((n, more.to_owned())),
            _ => Err(format!("Try `/job {what} 3 {example}`.")),
        }
    };
    match verb_l.as_str() {
        "" | "help" | "?" => Ok(JobsCommand::JobHelp),
        "list" => Ok(JobsCommand::Jobs),
        "add" | "new" => match split_action(args) {
            Some((sch, act)) if !sch.is_empty() && !act.is_empty() => Ok(JobsCommand::JobAdd {
                schedule: sch.to_owned(),
                action: act.to_owned(),
            }),
            _ => Err(
                "Say when, a colon, then what: `/job add every weekday at 8:30 : /agenda`.".into(),
            ),
        },
        "show" => n_only("show").map(JobsCommand::JobShow),
        "pause" | "disable" => n_only("pause").map(JobsCommand::JobPause),
        "resume" | "enable" => n_only("resume").map(JobsCommand::JobResume),
        "delete" | "remove" => n_only("delete").map(JobsCommand::JobDelete),
        "run" => n_only("run").map(JobsCommand::JobRun),
        "approve" => n_only("approve").map(JobsCommand::JobApprove),
        "rename" => {
            n_and_rest("rename", "Morning check").map(|(n, s)| JobsCommand::JobRename(n, s))
        }
        "when" | "schedule" => {
            n_and_rest("when", "every weekday at 9am").map(|(n, s)| JobsCommand::JobWhen(n, s))
        }
        "notify" => {
            let (n, r) = n_and_rest("notify", "failures")?;
            let rule = match r.to_ascii_lowercase().as_str() {
                "always" | "all" => NotifyRule::Always,
                "failures" | "failure" | "errors" => NotifyRule::Failures,
                "never" | "off" | "none" => NotifyRule::Never,
                "critical" => NotifyRule::Critical,
                _ => return Err("Notify always, failures, never or critical.".into()),
            };
            Ok(JobsCommand::JobNotify(n, rule))
        }
        "missed" => {
            let (n, r) = n_and_rest("missed", "coalesce")?;
            let words: Vec<String> = r.split_whitespace().map(str::to_ascii_lowercase).collect();
            let w: Vec<&str> = words.iter().map(String::as_str).collect();
            match w.as_slice() {
                ["coalesce"] => Ok(JobsCommand::JobMissed(n, MissedPolicy::Coalesce, 3)),
                ["skip"] => Ok(JobsCommand::JobMissed(n, MissedPolicy::Skip, 3)),
                ["replay"] => Ok(JobsCommand::JobMissed(n, MissedPolicy::Replay, 3)),
                ["replay", cap] => match cap.parse::<u32>() {
                    Ok(c) if (1..=24).contains(&c) => {
                        Ok(JobsCommand::JobMissed(n, MissedPolicy::Replay, c))
                    }
                    _ => Err("Replay up to 1 to 24 missed runs, like `replay 3`.".into()),
                },
                _ => Err("Missed runs: coalesce (one run for all), skip, or replay [n].".into()),
            }
        }
        _ => match number(verb, &[]) {
            Some(n) if args.is_empty() => Ok(JobsCommand::JobShow(n)),
            _ => Err(format!(
                "I don't know `/job {}`. Type `/job help` for the list.",
                clip(verb, 30)
            )),
        },
    }
}

fn parse_script(rest: &str, tail: Option<&str>) -> Result<JobsCommand, String> {
    let (verb, args) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim()),
        None => (rest, ""),
    };
    let verb_l = verb.to_ascii_lowercase();
    // A one-line form: `... : body`.
    let (args, inline_body) = match (tail, args.split_once(" : ")) {
        (None, Some((a, b))) if matches!(verb_l.as_str(), "add" | "new" | "edit") => {
            (a.trim(), Some(b.to_owned()))
        }
        _ => (args, None),
    };
    let body = tail.map(str::to_owned).or(inline_body);
    let n_only = |what: &str| -> Result<i64, String> {
        let mut w = args.split_whitespace();
        match (w.next().and_then(|x| number(x, &['s'])), w.next()) {
            (Some(n), None) => Ok(n),
            _ => Err(format!("Which script? Try `/script {what} 2`.")),
        }
    };
    match verb_l.as_str() {
        "" | "help" | "?" => Ok(JobsCommand::ScriptHelp),
        "list" => Ok(JobsCommand::Scripts),
        "add" | "new" => {
            let (lang, name) = match args.find(char::is_whitespace) {
                Some(i) => (&args[..i], args[i..].trim()),
                None => (args, ""),
            };
            let language = match lang.to_ascii_lowercase().as_str() {
                "powershell" | "ps" | "ps1" | "pwsh" => ScriptLanguage::PowerShell,
                "python" | "py" => ScriptLanguage::Python,
                _ => {
                    return Err(
                        "Which language? `/script add powershell <name>` or `/script add python <name>`, then the script on the next lines."
                            .into(),
                    )
                }
            };
            if name.is_empty() {
                return Err("Give it a name: `/script add powershell Disk check`.".into());
            }
            match body {
                Some(b) if !b.trim().is_empty() => Ok(JobsCommand::ScriptAdd {
                    language,
                    name: name.to_owned(),
                    body: b,
                }),
                _ => Err("Put the script on the lines after `/script add ...` (Shift+Enter for a new line).".into()),
            }
        }
        "edit" => {
            let n = n_only("edit")?;
            match body {
                Some(b) if !b.trim().is_empty() => Ok(JobsCommand::ScriptEdit(n, b)),
                _ => Err("Put the new script on the lines after `/script edit 2`.".into()),
            }
        }
        "show" => n_only("show").map(JobsCommand::ScriptShow),
        "run" => n_only("run").map(JobsCommand::ScriptRun),
        "delete" | "remove" => n_only("delete").map(JobsCommand::ScriptDelete),
        "approve" => {
            let mut w = args.split_whitespace();
            let n = w
                .next()
                .and_then(|x| number(x, &['s']))
                .ok_or("Which script? Try `/script approve 2`.")?;
            let (mut fingerprint, mut run) = (None, false);
            for word in w {
                let word = word.to_ascii_lowercase();
                if word == "run" && !run {
                    run = true;
                } else if fingerprint.is_none()
                    && !run
                    && word.len() >= 8
                    && word.chars().all(|c| c.is_ascii_hexdigit())
                {
                    fingerprint = Some(word);
                } else {
                    return Err("Try `/script approve 2`, or `/script approve 2 run` to run it straight away (optionally with the fingerprint `/script show` gave, before `run`).".into());
                }
            }
            Ok(JobsCommand::ScriptApprove {
                n,
                fingerprint,
                run,
            })
        }
        _ => match number(verb, &['s']) {
            Some(n) if args.is_empty() => Ok(JobsCommand::ScriptShow(n)),
            _ => Err(format!(
                "I don't know `/script {}`. Type `/script help` for the list.",
                clip(verb, 30)
            )),
        },
    }
}

fn ok(markdown: impl Into<String>) -> Reply {
    Reply {
        markdown: markdown.into(),
        actions: Vec::new(),
        is_error: false,
        buttons: Vec::new(),
    }
}

fn err(markdown: impl Into<String>) -> Reply {
    Reply {
        markdown: markdown.into(),
        actions: Vec::new(),
        is_error: true,
        buttons: Vec::new(),
    }
}

fn user(msg: impl Into<String>) -> WorkError {
    WorkError::User(msg.into())
}

/// Parse and run `input` in `ctx`'s workspace. `None` when the text is not
/// a jobs or scripts command (pass it on to `littleguy_work::run_command`).
pub fn run_command(store: &Store, ctx: &Ctx<'_>, input: &str) -> Option<Reply> {
    Some(match parse_command(input)? {
        Err(m) => err(m),
        Ok(cmd) => execute(store, ctx, &cmd),
    })
}

/// Run a parsed command. A failed command changes nothing.
pub fn execute(store: &Store, ctx: &Ctx<'_>, cmd: &JobsCommand) -> Reply {
    match exec(store, ctx, cmd) {
        Ok(r) => r,
        Err(e) => err(e.message()),
    }
}

fn job_by_n(store: &Store, ctx: &Ctx<'_>, n: i64) -> Result<Job, WorkError> {
    store.get_job_by_seq(ctx.workspace_id, n)?.ok_or_else(|| {
        user(format!(
            "There's no job {n} in this workspace. `/jobs` lists them."
        ))
    })
}

fn script_by_n(store: &Store, ctx: &Ctx<'_>, n: i64) -> Result<Script, WorkError> {
    store
        .get_script_by_seq(ctx.workspace_id, n)?
        .ok_or_else(|| {
            user(format!(
                "There's no script S{n} in this workspace. `/scripts` lists them."
            ))
        })
}

fn tz_name(ctx: &Ctx<'_>) -> Result<String, WorkError> {
    ctx.tz.iana_name().map(str::to_owned).ok_or_else(|| {
        user("I can't tell the name of this PC's time zone, so I can't schedule jobs.")
    })
}

fn lang_name(l: ScriptLanguage) -> &'static str {
    match l {
        ScriptLanguage::PowerShell => "PowerShell",
        ScriptLanguage::Python => "Python",
    }
}

/// What a job does, in a few words.
fn action_phrase(store: &Store, ws: &str, job: &Job) -> String {
    match JobAction::from_json(&job.action_json) {
        Ok(JobAction::Prompt(p)) => format!("asks the model: \"{}\"", md(&clip(&p, 200))),
        Ok(JobAction::Builtin(Builtin::Agenda)) => "shows the agenda".into(),
        Ok(JobAction::Builtin(Builtin::Report(r))) => {
            format!("drafts the report for {}", md(&r))
        }
        Ok(JobAction::Builtin(Builtin::Digest)) => "saves the day's digest in the journal".into(),
        Ok(JobAction::Script(id)) => match store.get_script(ws, &id) {
            Ok(Some(s)) => format!("runs script **S{}** {}", s.seq, md(&clip(&s.name, 60))),
            _ => "runs a script that no longer exists".into(),
        },
        Err(_) => "(damaged action)".into(),
    }
}

fn state_phrase(job: &Job, ctx: &Ctx<'_>) -> String {
    if !job.is_approved() {
        return format!("_needs approval_ (`/job approve {}`)", job.seq);
    }
    if !job.enabled {
        return "_paused_".into();
    }
    match job
        .next_run_ms
        .and_then(|ms| Timestamp::from_millisecond(ms).ok())
    {
        Some(t) => format!("next {}", fmt_next(t, ctx.now, ctx.tz)),
        None => "_finished_".into(),
    }
}

fn describe_schedule(job: &Job, ctx: &Ctx<'_>) -> String {
    match job_schedule(job) {
        Ok((sch, tz)) => {
            let mut s = sch.describe(&tz);
            if ctx.tz.iana_name() != Some(job.tz.as_str()) {
                let _ = write!(s, " ({})", job.tz);
            }
            s
        }
        Err(_) => format!("\"{}\" (unreadable)", md(&job.schedule_text)),
    }
}

fn job_line(ctx: &Ctx<'_>, job: &Job) -> String {
    let mut s = format!(
        "**{}** {} · {} · {}",
        job.seq,
        md(&clip(&job.name, 60)),
        describe_schedule(job, ctx),
        state_phrase(job, ctx)
    );
    if job.failure_count > 0 {
        let _ = write!(s, " · failed {}× in a row", job.failure_count);
    }
    s
}

fn job_details(store: &Store, ctx: &Ctx<'_>, job: &Job) -> Result<String, WorkError> {
    let mut s = format!("**Job {}: {}**\n\n", job.seq, md(&clip(&job.name, 100)));
    let _ = writeln!(s, "- When: {}", describe_schedule(job, ctx));
    let _ = writeln!(s, "- Does: {}", action_phrase(store, ctx.workspace_id, job));
    if job.action_kind == JobActionKind::Prompt {
        let _ = writeln!(
            s,
            "- Tools: {}",
            ToolScope::from_json(&job.tool_scope_json).describe()
        );
    }
    let notify = match job.notify {
        NotifyRule::Always => "every run",
        NotifyRule::Failures => "only when it fails or needs you",
        NotifyRule::Never => "never",
        NotifyRule::Critical => "every run, even in quiet mode",
    };
    let _ = writeln!(s, "- Notifies: {notify}");
    let missed = match job.missed {
        MissedPolicy::Coalesce => "run once for all of them".to_owned(),
        MissedPolicy::Skip => "skip them".to_owned(),
        MissedPolicy::Replay => format!("replay up to {}", job.replay_cap),
    };
    let _ = writeln!(s, "- Missed runs: {missed}");
    let made = match job.source {
        Provenance::User => "you",
        Provenance::Model => "the model",
    };
    let _ = writeln!(s, "- Made by: {made}");
    let _ = writeln!(s, "- State: {}", state_phrase(job, ctx));
    let runs = store.list_job_runs(ctx.workspace_id, &job.id, 5)?;
    if !runs.is_empty() {
        s.push_str("\n**Last runs**\n\n");
        for r in runs {
            let at = Timestamp::from_millisecond(r.scheduled_for).unwrap_or(Timestamp::UNIX_EPOCH);
            let _ = write!(s, "- {} · {}", fmt_local(at, ctx.tz), r.status);
            if r.manual {
                s.push_str(" · by hand");
            }
            if r.missed > 0 {
                let _ = write!(s, " · {} missed", r.missed);
            }
            if !r.summary.is_empty() {
                let _ = write!(s, " · {}", md(&clip(&r.summary, 100)));
            }
            s.push('\n');
        }
    }
    Ok(s.trim_end().to_owned())
}

/// Resolve the action part of `/job add`.
fn parse_action(
    store: &Store,
    ctx: &Ctx<'_>,
    text: &str,
) -> Result<(JobAction, String), WorkError> {
    let t = text.trim();
    if let Some(cmd) = t.strip_prefix('/') {
        let (name, rest) = match cmd.find(char::is_whitespace) {
            Some(i) => (&cmd[..i], cmd[i..].trim()),
            None => (cmd, ""),
        };
        return match name.to_ascii_lowercase().as_str() {
            "agenda" if rest.is_empty() => Ok((JobAction::Builtin(Builtin::Agenda), "Agenda".into())),
            "digest" if rest.eq_ignore_ascii_case("save") => {
                Ok((JobAction::Builtin(Builtin::Digest), "Day digest".into()))
            }
            "report" => {
                let range = if rest.is_empty() { "week" } else { rest };
                parse_range(range, ctx.now, ctx.tz).map_err(user)?;
                Ok((
                    JobAction::Builtin(Builtin::Report(range.to_lowercase())),
                    format!("Report ({})", range.to_lowercase()),
                ))
            }
            "script" => {
                let n = number(rest, &['s'])
                    .ok_or_else(|| user("Which script? Try `: /script 2`."))?;
                let s = script_by_n(store, ctx, n)?;
                Ok((JobAction::Script(s.id), s.name))
            }
            _ => Err(user(
                "A job can run `/agenda`, `/report <range>`, `/digest save`, `/script <n>`, or a request for the model in plain words.",
            )),
        };
    }
    if t.chars().count() > MAX_PROMPT_CHARS {
        return Err(user(format!(
            "That request is too long ({MAX_PROMPT_CHARS} characters at most)."
        )));
    }
    Ok((JobAction::Prompt(t.to_owned()), clip(t, 40)))
}

fn next_slot(sch: &Schedule, now: Timestamp, tz_name: &str) -> Result<Option<i64>, WorkError> {
    let tz = jiff::tz::TimeZone::get(tz_name).map_err(|e| user(e.to_string()))?;
    Ok(sch.next_run(now, &tz).map(Timestamp::as_millisecond))
}

/// The buttons under an unapproved script: approve this exact version (by
/// its fingerprint) and run it, or just approve it.
fn approve_buttons(sc: &Script) -> Vec<Button> {
    let fp = fingerprint(&sc.sha256);
    vec![
        Button::new(
            "Approve and run",
            format!("/script approve {} {fp} run", sc.seq),
        ),
        Button::new("Approve", format!("/script approve {} {fp}", sc.seq)),
    ]
}

/// `/script show`: the whole body and its fingerprint, after `lead`, with
/// buttons to approve it (or run it, once approved).
fn show_script(store: &Store, ws: &str, sc: &Script, lead: &str) -> Result<Reply, WorkError> {
    let mut s = format!(
        "{lead}**Script S{}: {}** · {}\n\n",
        sc.seq,
        md(&clip(&sc.name, 100)),
        lang_name(sc.language)
    );
    if !sc.description.is_empty() {
        let _ = writeln!(s, "{}\n", md(&clip(&sc.description, 400)));
    }
    let made = match sc.source {
        Provenance::User => "you",
        Provenance::Model => "the model",
    };
    let _ = writeln!(
        s,
        "Written by {made} · fingerprint `{}` · {}\n",
        fingerprint(&sc.sha256),
        if sc.is_approved() {
            "approved"
        } else {
            "not approved"
        }
    );
    let lang = match sc.language {
        ScriptLanguage::PowerShell => "powershell",
        ScriptLanguage::Python => "python",
    };
    s.push_str(&fenced(&sc.body, lang));
    let users = store.jobs_using_script(ws, &sc.id)?;
    if !users.is_empty() {
        let ns: Vec<String> = users.iter().map(|j| format!("job {j}")).collect();
        let _ = write!(s, "\n\nUsed by {}.", ns.join(", "));
    }
    let mut r = if sc.is_approved() {
        let mut r = ok(s);
        r.buttons = vec![Button::new("Run it now", format!("/script run {}", sc.seq))];
        r
    } else {
        let _ = write!(
            s,
            "\n\nScripts aren't sandboxed: this runs as you, with your files and network. If it looks right, approve it (`/script approve {} {}`, add `run` to run it straight away).",
            sc.seq,
            fingerprint(&sc.sha256)
        );
        let mut r = ok(s);
        r.buttons = approve_buttons(sc);
        r
    };
    r.is_error = false;
    Ok(r)
}

fn script_line(s: &Script) -> String {
    let mut line = format!(
        "**S{}** {} · {}",
        s.seq,
        md(&clip(&s.name, 60)),
        lang_name(s.language)
    );
    if s.is_approved() {
        line.push_str(" · approved");
    } else {
        let _ = write!(line, " · _not approved_ (`/script show {}`)", s.seq);
    }
    if s.source == Provenance::Model {
        line.push_str(" · by the model");
    }
    line
}

/// A code fence longer than any run of backticks in `body`.
fn fenced(body: &str, lang: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in body.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{lang}\n{}\n{fence}", body.trim_end_matches('\n'))
}

fn exec(store: &Store, ctx: &Ctx<'_>, cmd: &JobsCommand) -> Result<Reply, WorkError> {
    let ws = ctx.workspace_id;
    let now_ms = ctx.now.as_millisecond();
    match cmd {
        JobsCommand::JobHelp => Ok(ok(JOB_HELP)),
        JobsCommand::ScriptHelp => Ok(ok(SCRIPT_HELP)),
        JobsCommand::Jobs => {
            let jobs = store.list_jobs(ws)?;
            if jobs.is_empty() {
                return Ok(ok(
                    "No jobs here yet. Try `/job add every weekday at 8:30 : /agenda`, or `/job help`.",
                ));
            }
            let mut s = String::from("**Jobs**\n\n");
            for j in &jobs {
                let _ = writeln!(s, "- {}", job_line(ctx, j));
            }
            Ok(ok(s.trim_end().to_owned()))
        }
        JobsCommand::JobAdd { schedule, action } => {
            let tz = tz_name(ctx)?;
            let sch = parse_schedule(schedule, ctx.now, ctx.tz).map_err(user)?;
            let (action, name) = parse_action(store, ctx, action)?;
            let next = next_slot(&sch, ctx.now, &tz)?;
            let scope = match action {
                JobAction::Prompt(_) => ToolScope::ReadOnly,
                _ => ToolScope::None,
            };
            let job = store.create_job(
                ws,
                &NewJob {
                    name,
                    schedule_json: sch.to_json(),
                    schedule_text: schedule.clone(),
                    tz,
                    action_kind: action.kind(),
                    action_json: action.to_json(),
                    script_id: action.script_id().map(str::to_owned),
                    tool_scope_json: scope.to_json(),
                    notify: NotifyRule::Always,
                    missed: MissedPolicy::Coalesce,
                    replay_cap: 3,
                    source: Provenance::User,
                    conversation_id: None,
                    approved: true,
                    enabled: true,
                    next_run_ms: next,
                },
                now_ms,
            )?;
            let mut s = format!(
                "Added job **{}** {}: {}, {}.",
                job.seq,
                md(&clip(&job.name, 60)),
                describe_schedule(&job, ctx),
                state_phrase(&job, ctx)
            );
            if matches!(action, JobAction::Prompt(_)) {
                s.push_str(" It uses read-only tools; anything else waits for your approval.");
            }
            if let JobAction::Script(id) = &action {
                if let Some(sc) = store.get_script(ws, id)? {
                    if !sc.is_approved() {
                        let _ = write!(
                            s,
                            " Script **S{}** isn't approved yet, so the job will fail until you approve it.",
                            sc.seq
                        );
                    }
                }
            }
            s.push_str(" Jobs only run while Little Guy is open.");
            let mut r = ok(s);
            r.actions.push(Action::JobsChanged);
            Ok(r)
        }
        JobsCommand::JobShow(n) => {
            let job = job_by_n(store, ctx, *n)?;
            Ok(ok(job_details(store, ctx, &job)?))
        }
        JobsCommand::JobPause(n) => {
            let job = job_by_n(store, ctx, *n)?;
            if !job.enabled {
                return Ok(ok(format!("Job **{n}** is already paused.")));
            }
            store.set_job_enabled(ws, &job.id, false, None, now_ms)?;
            let mut r = ok(format!("Paused job **{n}** {}.", md(&clip(&job.name, 60))));
            r.actions.push(Action::JobsChanged);
            Ok(r)
        }
        JobsCommand::JobResume(n) => {
            let job = job_by_n(store, ctx, *n)?;
            if !job.is_approved() {
                return Err(user(format!(
                    "Job {n} isn't approved yet. Check it with `/job {n}`, then `/job approve {n}`."
                )));
            }
            let (sch, _) = job_schedule(&job).map_err(user)?;
            let next = next_slot(&sch, ctx.now, &job.tz)?;
            if next.is_none() {
                return Err(user(format!(
                    "Job {n} was a one-off whose time has passed. Give it a new time with `/job when {n} <when>`."
                )));
            }
            let job = store.set_job_enabled(ws, &job.id, true, next, now_ms)?;
            let mut r = ok(format!(
                "Resumed job **{n}** {}: {}.",
                md(&clip(&job.name, 60)),
                state_phrase(&job, ctx)
            ));
            r.actions.push(Action::JobsChanged);
            Ok(r)
        }
        JobsCommand::JobApprove(n) => {
            let job = job_by_n(store, ctx, *n)?;
            if job.is_approved() {
                return Ok(ok(format!("Job **{n}** is already approved.")));
            }
            let (sch, _) = job_schedule(&job).map_err(user)?;
            let next = next_slot(&sch, ctx.now, &job.tz)?;
            if next.is_none() {
                return Err(user(format!(
                    "Job {n}'s time has passed. Give it a new time with `/job when {n} <when>` first."
                )));
            }
            let job = store.approve_job(ws, &job.id, next, now_ms)?;
            let mut review = None;
            let mut s = format!(
                "Approved and enabled.\n\n{}",
                job_details(store, ctx, &job)?
            );
            if let Some(sid) = &job.script_id {
                if let Some(sc) = store.get_script(ws, sid)? {
                    if !sc.is_approved() {
                        let _ = write!(
                            s,
                            "\n\nScript **S{}** still needs its own approval: `/script show {}`.",
                            sc.seq, sc.seq
                        );
                        review = Some(sc.seq);
                    }
                }
            }
            let mut r = ok(s);
            if let Some(n) = review {
                r.buttons = vec![Button::new(
                    format!("Show script S{n}"),
                    format!("/script show {n}"),
                )];
            }
            r.actions.push(Action::JobsChanged);
            Ok(r)
        }
        JobsCommand::JobDelete(n) => {
            let job = job_by_n(store, ctx, *n)?;
            store.delete_job(ws, &job.id)?;
            let mut r = ok(format!(
                "Deleted job **{n}** {} and its run history.",
                md(&clip(&job.name, 60))
            ));
            r.actions.push(Action::JobsChanged);
            Ok(r)
        }
        JobsCommand::JobRun(n) => {
            let job = job_by_n(store, ctx, *n)?;
            queue_manual_run(store, ws, &job.id, ctx.now)?;
            let mut r = ok(format!(
                "Running job **{n}** {} now.",
                md(&clip(&job.name, 60))
            ));
            r.actions.push(Action::RunJob {
                job_id: job.id.clone(),
            });
            Ok(r)
        }
        JobsCommand::JobRename(n, name) => {
            let job = job_by_n(store, ctx, *n)?;
            let job = store.update_job(
                ws,
                &job.id,
                &littleguy_store::JobPatch {
                    name: Some(name.clone()),
                    ..Default::default()
                },
                now_ms,
            )?;
            Ok(ok(format!("Job **{n}** is now {}.", md(&job.name))))
        }
        JobsCommand::JobWhen(n, text) => {
            let job = job_by_n(store, ctx, *n)?;
            let tz = tz_name(ctx)?;
            let sch = parse_schedule(text, ctx.now, ctx.tz).map_err(user)?;
            let next = next_slot(&sch, ctx.now, &tz)?;
            let job = store.update_job(
                ws,
                &job.id,
                &littleguy_store::JobPatch {
                    schedule: Some((sch.to_json(), text.clone(), tz, next)),
                    ..Default::default()
                },
                now_ms,
            )?;
            let mut r = ok(format!(
                "Job **{n}** now runs {}: {}.",
                describe_schedule(&job, ctx),
                state_phrase(&job, ctx)
            ));
            r.actions.push(Action::JobsChanged);
            Ok(r)
        }
        JobsCommand::JobNotify(n, rule) => {
            let job = job_by_n(store, ctx, *n)?;
            store.update_job(
                ws,
                &job.id,
                &littleguy_store::JobPatch {
                    notify: Some(*rule),
                    ..Default::default()
                },
                now_ms,
            )?;
            Ok(ok(format!("Job **{n}** notifies: {rule}.")))
        }
        JobsCommand::JobMissed(n, policy, cap) => {
            let job = job_by_n(store, ctx, *n)?;
            store.update_job(
                ws,
                &job.id,
                &littleguy_store::JobPatch {
                    missed: Some((*policy, *cap)),
                    ..Default::default()
                },
                now_ms,
            )?;
            let what = match policy {
                MissedPolicy::Coalesce => "runs once for all missed slots".to_owned(),
                MissedPolicy::Skip => "skips missed slots".to_owned(),
                MissedPolicy::Replay => format!("replays up to {cap} missed slots"),
            };
            Ok(ok(format!("Job **{n}** {what}.")))
        }
        JobsCommand::Scripts => {
            let scripts = store.list_scripts(ws)?;
            if scripts.is_empty() {
                return Ok(ok(
                    "No scripts here yet. `/script help` shows how to add one.",
                ));
            }
            let mut s = String::from("**Scripts**\n\n");
            for sc in &scripts {
                let _ = writeln!(s, "- {}", script_line(sc));
            }
            Ok(ok(s.trim_end().to_owned()))
        }
        JobsCommand::ScriptAdd {
            language,
            name,
            body,
        } => {
            let sc = save_script(
                store,
                ws,
                name,
                "",
                *language,
                body,
                Provenance::User,
                None,
                now_ms,
            )?;
            let mut r = ok(format!(
                "Saved script **S{n}** {} (fingerprint `{fp}`). It runs only once you approve it. Scripts aren't sandboxed: it will run as you, with your files and network.",
                md(&clip(&sc.name, 60)),
                n = sc.seq,
                fp = fingerprint(&sc.sha256),
            ));
            r.buttons = approve_buttons(&sc);
            Ok(r)
        }
        JobsCommand::ScriptEdit(n, body) => {
            let sc = script_by_n(store, ctx, *n)?;
            if sha256_hex(body) == sc.sha256 {
                return Ok(ok(format!("Script **S{n}** is unchanged.")));
            }
            edit_script_body(store, ws, &sc.id, body, Provenance::User, None, now_ms)?;
            let sc = script_by_n(store, ctx, *n)?;
            let mut r = ok(format!(
                "Updated script **S{n}** (fingerprint `{}`). Its approval was cleared, so it runs only once you approve this version.",
                fingerprint(&sc.sha256)
            ));
            r.buttons = approve_buttons(&sc);
            Ok(r)
        }
        JobsCommand::ScriptShow(n) => {
            let sc = script_by_n(store, ctx, *n)?;
            show_script(store, ws, &sc, "")
        }
        JobsCommand::ScriptApprove {
            n,
            fingerprint: fp,
            run,
        } => {
            let sc = script_by_n(store, ctx, *n)?;
            if let Some(fp) = fp {
                if !sc.sha256.starts_with(fp.as_str()) || fp.len() < 8 {
                    return Err(user(format!(
                        "Script S{n} has changed since that fingerprint (it's now `{}`), so it wasn't approved. Look at it again with `/script show {n}`.",
                        fingerprint(&sc.sha256)
                    )));
                }
            }
            let mut text = if sc.is_approved() {
                format!("Script **S{n}** is already approved.")
            } else {
                store.approve_script(ws, &sc.id, &sc.sha256, now_ms)?;
                format!(
                    "Approved script **S{n}** {} (fingerprint `{}`). Any change to it will need approval again.",
                    md(&clip(&sc.name, 60)),
                    fingerprint(&sc.sha256)
                )
            };
            if !*run {
                let mut r = ok(text);
                r.buttons = vec![Button::new("Run it now", format!("/script run {n}"))];
                return Ok(r);
            }
            ApprovedScript::load(store, ws, &sc.id)?;
            text.push_str(" Running it now…");
            let mut r = ok(text);
            r.actions.push(Action::RunScript {
                script_id: sc.id.clone(),
            });
            Ok(r)
        }
        JobsCommand::ScriptRun(n) => {
            let sc = script_by_n(store, ctx, *n)?;
            if !sc.is_approved() {
                return show_script(
                    store,
                    ws,
                    &sc,
                    &format!("**Script S{n} isn't approved yet, so it didn't run.** Here it is to check first.\n\n"),
                );
            }
            ApprovedScript::load(store, ws, &sc.id)?;
            let mut r = ok(format!(
                "Running script **S{n}** {}…",
                md(&clip(&sc.name, 60))
            ));
            r.actions.push(Action::RunScript {
                script_id: sc.id.clone(),
            });
            Ok(r)
        }
        JobsCommand::ScriptDelete(n) => {
            let sc = script_by_n(store, ctx, *n)?;
            store.delete_script(ws, &sc.id)?;
            Ok(ok(format!(
                "Deleted script **S{n}** {} and its run history.",
                md(&clip(&sc.name, 60))
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<JobsCommand, String> {
        parse_command(s).expect("ours")
    }

    #[test]
    fn not_ours() {
        assert!(parse_command("/tasks").is_none());
        assert!(parse_command("hello").is_none());
        assert!(parse_command("/jobsite").is_none());
    }

    #[test]
    fn job_forms() {
        assert_eq!(
            p("/job add every weekday at 8:30 : /agenda"),
            Ok(JobsCommand::JobAdd {
                schedule: "every weekday at 8:30".into(),
                action: "/agenda".into()
            })
        );
        assert_eq!(
            p("/job add every weekday at 8:30: check PRs"),
            Ok(JobsCommand::JobAdd {
                schedule: "every weekday at 8:30".into(),
                action: "check PRs".into()
            })
        );
        assert_eq!(
            p("/job add every day at 17:00 : x"),
            Ok(JobsCommand::JobAdd {
                schedule: "every day at 17:00".into(),
                action: "x".into()
            })
        );
        assert!(p("/job add every day at 5pm").is_err());
        assert_eq!(p("/job 3"), Ok(JobsCommand::JobShow(3)));
        assert_eq!(p("/job run #3"), Ok(JobsCommand::JobRun(3)));
        assert_eq!(p("/job approve 3"), Ok(JobsCommand::JobApprove(3)));
        assert_eq!(
            p("/job missed 3 replay 5"),
            Ok(JobsCommand::JobMissed(3, MissedPolicy::Replay, 5))
        );
        assert_eq!(
            p("/job notify 3 critical"),
            Ok(JobsCommand::JobNotify(3, NotifyRule::Critical))
        );
        assert!(p("/job pause").is_err());
        assert!(p("/job frobnicate 3").is_err());
        assert_eq!(p("/jobs"), Ok(JobsCommand::Jobs));
    }

    #[test]
    fn script_forms() {
        assert_eq!(
            p("/script add powershell Disk check\nGet-PSDrive C\nGet-Date"),
            Ok(JobsCommand::ScriptAdd {
                language: ScriptLanguage::PowerShell,
                name: "Disk check".into(),
                body: "Get-PSDrive C\nGet-Date".into()
            })
        );
        assert_eq!(
            p("/script add python Hello : print('hi')"),
            Ok(JobsCommand::ScriptAdd {
                language: ScriptLanguage::Python,
                name: "Hello".into(),
                body: "print('hi')".into()
            })
        );
        assert!(p("/script add ruby X\nputs 1").is_err());
        assert!(p("/script add powershell X").is_err());
        assert_eq!(p("/script show S2"), Ok(JobsCommand::ScriptShow(2)));
        assert_eq!(
            p("/script approve 2 ABCD1234"),
            Ok(JobsCommand::ScriptApprove {
                n: 2,
                fingerprint: Some("abcd1234".into()),
                run: false
            })
        );
        assert_eq!(
            p("/script edit 2\nGet-Date"),
            Ok(JobsCommand::ScriptEdit(2, "Get-Date".into()))
        );
    }

    #[test]
    fn fences_outgrow_backticks() {
        assert_eq!(fenced("a", "py"), "```py\na\n```");
        assert_eq!(fenced("x ```` y", ""), "`````\nx ```` y\n`````");
    }
}
