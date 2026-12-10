//! Reports: what was completed and journalled in a range of local days.

use crate::fmt::md;
use crate::when::{add_days, fmt_date, iso_local, local_date, parse_iso_date, start_of_day_ms};
use crate::WorkError;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use littleguy_store::{Evidence, JournalEntry, JournalKind, Store, Task};
use serde_json::{json, Value};
use std::collections::HashMap;

/// Longest range a report covers.
pub const MAX_REPORT_DAYS: i64 = 400;

/// Inclusive range of local calendar days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayRange {
    /// First day.
    pub from: Date,
    /// Last day (inclusive).
    pub to: Date,
}

impl DayRange {
    /// Check order and length.
    pub fn new(from: Date, to: Date) -> Result<Self, String> {
        if from > to {
            return Err(format!("The range starts ({from}) after it ends ({to})."));
        }
        if add_days(from, MAX_REPORT_DAYS) <= to {
            return Err(format!(
                "That's more than {MAX_REPORT_DAYS} days; pick a shorter range."
            ));
        }
        Ok(Self { from, to })
    }

    /// `[start of from, start of the day after to)` as unix ms in `tz`.
    pub fn bounds_ms(&self, tz: &TimeZone) -> (i64, i64) {
        (
            start_of_day_ms(self.from, tz),
            start_of_day_ms(add_days(self.to, 1), tz),
        )
    }
}

/// Parse `week | last week | month | last month | today | yesterday |
/// YYYY-MM-DD..YYYY-MM-DD`. "week" is Monday of this week through today;
/// "month" is the 1st through today.
pub fn parse_range(arg: &str, now: Timestamp, tz: &TimeZone) -> Result<DayRange, String> {
    let today = local_date(now, tz);
    let a = arg.trim().to_lowercase();
    let monday = add_days(today, -i64::from(today.weekday().to_monday_zero_offset()));
    match a.as_str() {
        "" | "week" | "this week" => DayRange::new(monday, today),
        "last week" => DayRange::new(add_days(monday, -7), add_days(monday, -1)),
        "month" | "this month" => DayRange::new(today.first_of_month(), today),
        "last month" => {
            let last = add_days(today.first_of_month(), -1);
            DayRange::new(last.first_of_month(), last)
        }
        "today" => DayRange::new(today, today),
        "yesterday" => {
            let y = add_days(today, -1);
            DayRange::new(y, y)
        }
        _ => {
            let (f, t) = a.split_once("..").ok_or_else(|| {
                "Try /report week, last week, month, last month or 2026-12-01..2026-12-11."
                    .to_string()
            })?;
            let parse = |s: &str| {
                parse_iso_date(s.trim()).unwrap_or_else(|| {
                    Err(format!("\"{}\" isn't a date like 2026-12-01.", s.trim()))
                })
            };
            DayRange::new(parse(f)?, parse(t)?)
        }
    }
}

/// The facts a report is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportData {
    /// The days covered.
    pub range: DayRange,
    /// Tasks completed in range, oldest completion first.
    pub completed: Vec<Task>,
    /// Journal entries written in range, oldest first.
    pub journal: Vec<JournalEntry>,
    /// `#n` of tasks linked from journal entries, by task id.
    pub task_numbers: HashMap<String, i64>,
}

/// Collect report facts for `range` in `ws`. Exactly the tasks with
/// `completed_ms` and the journal entries with `created_ms` inside
/// `[start of from, start of the day after to)` in `tz`.
pub fn report_data(
    store: &Store,
    ws: &str,
    range: DayRange,
    tz: &TimeZone,
) -> Result<ReportData, WorkError> {
    let (from_ms, to_ms) = range.bounds_ms(tz);
    let completed = store.tasks_completed_between(ws, from_ms, to_ms)?;
    let journal = store.list_journal_between(ws, from_ms, to_ms)?;
    let mut task_numbers = HashMap::new();
    for e in &journal {
        if let Some(id) = &e.task_id {
            if let Some(t) = store.get_task(ws, id)? {
                task_numbers.insert(id.clone(), t.seq);
            }
        }
    }
    Ok(ReportData {
        range,
        completed,
        journal,
        task_numbers,
    })
}

fn day_of(ms: i64, tz: &TimeZone, today: Date) -> String {
    let d = tz
        .to_datetime(Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH))
        .date();
    fmt_date(d, today)
}

fn evidence_mark(e: Evidence) -> &'static str {
    match e {
        Evidence::User => "",
        Evidence::Tool => ", from tool output",
        Evidence::Inference => ", _inferred, unconfirmed_",
    }
}

const SECTIONS: [(JournalKind, &str); 7] = [
    (JournalKind::Done, "Other work done"),
    (JournalKind::Decision, "Decisions"),
    (JournalKind::Finding, "Findings"),
    (JournalKind::Troubleshooting, "Troubleshooting"),
    (JournalKind::Blocker, "Blockers"),
    (JournalKind::Reference, "References"),
    (JournalKind::Note, "Notes"),
];

/// A Markdown draft: completed tasks, then journal entries by kind, each
/// with its reference (`#n`, `Jn`, date) and evidence.
pub fn report_markdown(data: &ReportData, ws_name: &str, now: Timestamp, tz: &TimeZone) -> String {
    let today = local_date(now, tz);
    let r = data.range;
    let title = if r.from == r.to {
        fmt_date(r.from, today)
    } else {
        format!("{} – {}", fmt_date(r.from, today), fmt_date(r.to, today))
    };
    let mut s = format!("### Report: {title}\n_{}_\n\n", md(ws_name));
    if data.completed.is_empty() && data.journal.is_empty() {
        s.push_str("Nothing completed or journalled in this range.\n");
        return s;
    }
    if !data.completed.is_empty() {
        s.push_str("**Completed**\n\n");
        for t in &data.completed {
            let when = t
                .completed_ms
                .map(|ms| day_of(ms, tz, today))
                .unwrap_or_default();
            s.push_str(&format!("- {} (#{}, {when})\n", md(&t.title), t.seq));
        }
        s.push('\n');
    }
    for (kind, heading) in SECTIONS {
        let entries: Vec<&JournalEntry> = data.journal.iter().filter(|e| e.kind == kind).collect();
        if entries.is_empty() {
            continue;
        }
        s.push_str(&format!("**{heading}**\n\n"));
        for e in entries {
            let task = e
                .task_id
                .as_ref()
                .and_then(|id| data.task_numbers.get(id))
                .map(|n| format!(", #{n}"))
                .unwrap_or_default();
            s.push_str(&format!(
                "- {} (J{}, {}{task}{})\n",
                md(&e.text),
                e.seq,
                day_of(e.created_ms, tz, today),
                evidence_mark(e.evidence)
            ));
        }
        s.push('\n');
    }
    s.push_str(&format!(
        "_Draft from {} and {}. Nothing has been sent anywhere._",
        crate::fmt::plural(data.completed.len(), "completed task", "completed tasks"),
        crate::fmt::plural(data.journal.len(), "journal entry", "journal entries"),
    ));
    s
}

/// The same facts as JSON for the model (`report_data` tool).
pub fn report_json(data: &ReportData, tz: &TimeZone) -> Value {
    json!({
        "from": data.range.from.to_string(),
        "to": data.range.to.to_string(),
        "completed_tasks": data.completed.iter().map(|t| json!({
            "ref": format!("#{}", t.seq),
            "title": t.title,
            "completed": t.completed_ms.map(|ms| iso_local(ms, tz)),
            "tags": t.tags,
            "requester": t.requester,
        })).collect::<Vec<_>>(),
        "journal": data.journal.iter().map(|e| json!({
            "ref": format!("J{}", e.seq),
            "kind": e.kind.as_str(),
            "text": e.text,
            "evidence": e.evidence.as_str(),
            "written": iso_local(e.created_ms, tz),
            "task": e.task_id.as_ref().and_then(|id| data.task_numbers.get(id)).map(|n| format!("#{n}")),
        })).collect::<Vec<_>>(),
    })
}
