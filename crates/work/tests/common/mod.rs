#![allow(dead_code)]

use littleguy_store::{Store, GENERAL_WORKSPACE};
use littleguy_work::jiff::civil::date;
use littleguy_work::jiff::tz::TimeZone;
use littleguy_work::jiff::Timestamp;
use littleguy_work::{run_command, Ctx, Reply};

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

pub fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.create_workspace_at("other", "Other", 0).unwrap();
    s
}

/// Run a command in `ws` at `when`; panics if it is not a command.
pub fn cmd_at(s: &Store, ws: &str, when: Timestamp, input: &str) -> Reply {
    let tz = tz();
    let ctx = Ctx {
        workspace_id: ws,
        now: when,
        tz: &tz,
        export_dir: None,
    };
    run_command(s, &ctx, input).unwrap_or_else(|| panic!("{input} is not a command"))
}

pub fn cmd(s: &Store, input: &str) -> Reply {
    cmd_at(s, WS, now(), input)
}

/// Run a command that must succeed; returns its Markdown.
pub fn ok(s: &Store, input: &str) -> String {
    let r = cmd(s, input);
    assert!(!r.is_error, "{input} failed: {}", r.markdown);
    r.markdown
}

pub fn ok_at(s: &Store, when: Timestamp, input: &str) -> String {
    let r = cmd_at(s, WS, when, input);
    assert!(!r.is_error, "{input} failed: {}", r.markdown);
    r.markdown
}

pub fn err(s: &Store, input: &str) -> String {
    let r = cmd(s, input);
    assert!(r.is_error, "{input} should fail but said: {}", r.markdown);
    r.markdown
}
