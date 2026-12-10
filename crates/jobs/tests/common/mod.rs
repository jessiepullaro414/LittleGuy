#![allow(dead_code)]

use littleguy_jobs::{parse_schedule, ClaimedRun};
use littleguy_store::{
    Job, JobActionKind, MissedPolicy, NewJob, NotifyRule, Provenance, Store, GENERAL_WORKSPACE,
};
use littleguy_work::jiff::civil::date;
use littleguy_work::jiff::tz::TimeZone;
use littleguy_work::jiff::Timestamp;
use littleguy_work::{Ctx, Reply};

pub const WS: &str = GENERAL_WORKSPACE;

pub fn tz() -> TimeZone {
    TimeZone::get("America/New_York").unwrap()
}

/// Local time in New York.
pub fn at(y: i16, m: i8, d: i8, h: i8, mi: i8) -> Timestamp {
    tz().to_ambiguous_timestamp(date(y, m, d).at(h, mi, 0, 0))
        .compatible()
        .unwrap()
}

/// Wed 2026-12-09 10:30 New York.
pub fn now() -> Timestamp {
    at(2026, 12, 9, 10, 30)
}

/// "2026-12-10T08:30" in New York.
pub fn local(t: Timestamp) -> String {
    let dt = tz().to_datetime(t);
    format!("{}T{:02}:{:02}", dt.date(), dt.hour(), dt.minute())
}

pub fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.create_workspace_at("other", "Other", 0).unwrap();
    s
}

/// A user job running the agenda on `schedule`, created at `when`.
pub fn add_job(s: &Store, ws: &str, schedule: &str, when: Timestamp, missed: MissedPolicy) -> Job {
    add_job_as(s, ws, schedule, when, missed, Provenance::User)
}

pub fn add_job_as(
    s: &Store,
    ws: &str,
    schedule: &str,
    when: Timestamp,
    missed: MissedPolicy,
    source: Provenance,
) -> Job {
    let sch = parse_schedule(schedule, when, &tz()).unwrap();
    s.create_job(
        ws,
        &NewJob {
            name: format!("Job {schedule}"),
            schedule_json: sch.to_json(),
            schedule_text: schedule.into(),
            tz: "America/New_York".into(),
            action_kind: JobActionKind::Builtin,
            action_json: r#"{"kind":"builtin","value":{"name":"agenda"}}"#.into(),
            script_id: None,
            tool_scope_json: r#"{"kind":"none"}"#.into(),
            notify: NotifyRule::Always,
            missed,
            replay_cap: 3,
            source,
            conversation_id: None,
            approved: true,
            enabled: true,
            next_run_ms: sch.next_run(when, &tz()).map(|t| t.as_millisecond()),
        },
        when.as_millisecond(),
    )
    .unwrap()
}

pub fn cmd_at(s: &Store, ws: &str, when: Timestamp, input: &str) -> Reply {
    let tz = tz();
    let ctx = Ctx {
        workspace_id: ws,
        now: when,
        tz: &tz,
        export_dir: None,
    };
    littleguy_jobs::run_command(s, &ctx, input).expect("a jobs command")
}

pub fn cmd(s: &Store, input: &str) -> Reply {
    cmd_at(s, WS, now(), input)
}

pub fn slots(runs: &[ClaimedRun]) -> Vec<String> {
    runs.iter().map(|r| local(r.scheduled_for)).collect()
}
