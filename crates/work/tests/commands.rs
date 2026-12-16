mod common;

use common::*;
use littleguy_store::{Store, TaskFilter, TaskStatus};
use littleguy_work::agenda::agenda;
use littleguy_work::jiff::Timestamp;
use littleguy_work::{run_command, Action, Ctx};

fn ms(t: Timestamp, delta: i64) -> Timestamp {
    Timestamp::from_millisecond(t.as_millisecond() + delta).unwrap()
}

#[test]
fn not_a_command_goes_to_the_model() {
    let s = store();
    let tz = tz();
    let ctx = Ctx {
        workspace_id: WS,
        now: now(),
        tz: &tz,
        export_dir: None,
    };
    assert!(run_command(&s, &ctx, "remind me to renew the cert").is_none());
    assert!(run_command(&s, &ctx, "/usr/bin is a path").is_none());
    assert!(err(&s, "/frobnicate").contains("/help"));
    assert!(ok(&s, "/help").contains("/task"));
}

#[test]
fn task_lifecycle() {
    let s = store();
    let m = ok(&s, "/task Renew the gateway cert due fri at 3pm !high #ops");
    assert!(
        m.contains("**#1**") && m.contains("due Fri 11 Dec 15:00") && m.contains("high"),
        "{m}"
    );
    assert!(m.contains("\\#ops"), "{m}");
    ok(&s, "/task Write **the** runbook");
    let m = ok(&s, "/tasks");
    assert!(m.contains("Open tasks** (2)"), "{m}");
    assert!(m.contains("Write \\*\\*the\\*\\* runbook"), "escaped: {m}");
    assert!(
        m.find("#1").unwrap() < m.find("#2").unwrap(),
        "due first: {m}"
    );
    assert!(ok(&s, "/tasks #ops").contains("#1"));
    assert!(ok(&s, "/tasks #nope").contains("No open tasks tagged"));

    // Start: in progress plus a running timer.
    assert!(ok(&s, "/start 1").contains("Timer running"));
    assert_eq!(
        s.get_task_by_seq(WS, 1).unwrap().unwrap().status,
        TaskStatus::InProgress
    );
    let later = ms(now(), 25 * 60_000);
    let m = ok_at(&s, later, "/start 2");
    assert!(m.contains("Stopped the timer for #1 at 25 min"), "{m}");
    // Done stops its timer and asks the app to celebrate.
    let r = cmd_at(&s, WS, ms(later, 10 * 60_000), "/done 2");
    assert!(!r.is_error);
    assert!(
        r.markdown.contains("Timer stopped at 10 min"),
        "{}",
        r.markdown
    );
    let t2 = s.get_task_by_seq(WS, 2).unwrap().unwrap();
    assert_eq!(
        r.actions,
        vec![Action::TaskCompleted {
            task_id: t2.id.clone()
        }]
    );
    assert!(s.open_time_entry(WS).unwrap().is_none());
    assert!(ok(&s, "/done 2").contains("already done"));
    assert!(err(&s, "/start 2").contains("/reopen 2"));
    assert!(ok(&s, "/reopen 2").contains("Reopened"));
    assert_eq!(
        s.get_task_by_seq(WS, 2).unwrap().unwrap().completed_ms,
        None
    );

    // Block, due, edit, cancel.
    let m = ok(&s, "/block 2 on 1");
    assert!(m.contains("waiting on **#1**"), "{m}");
    assert!(err(&s, "/block 1 on 2").contains("wait on each other"));
    assert!(ok(&s, "/due 1 none").contains("no due date"));
    assert!(ok(&s, "/due 1 tomorrow").contains("due tomorrow"));
    assert!(ok(&s, "/due 1 2026-12-01").contains("already past"));
    assert!(err(&s, "/due 1 12/12").contains("day/month"));
    assert!(ok(&s, "/edit 1 Renew the cert").contains("Renew the cert"));
    assert!(ok(&s, "/cancel 1").contains("Cancelled"));
    assert!(ok(&s, "/tasks all").contains("cancelled"));
    assert!(err(&s, "/done 99").contains("no task #99"));
    let e = err(&s, "/task x due someday");
    assert!(
        e.contains("don't understand") && e.contains("quotes"),
        "{e}"
    );
    // Nothing was created by the failed command.
    assert_eq!(s.list_tasks(WS, &TaskFilter::default()).unwrap().len(), 2);
}

#[test]
fn workspaces_have_their_own_numbers() {
    let s = store();
    ok(&s, "/task general one");
    let r = cmd_at(&s, "other", now(), "/task other one");
    assert!(r.markdown.contains("**#1**"));
    let r = cmd_at(&s, "other", now(), "/done 1");
    assert!(!r.is_error);
    // General's #1 is untouched.
    assert_eq!(
        s.get_task_by_seq(WS, 1).unwrap().unwrap().status,
        TaskStatus::Open
    );
    assert!(cmd_at(&s, "other", now(), "/done 2").is_error);
    assert!(!ok(&s, "/search other").contains("other one"));
}

#[test]
fn agenda_buckets() {
    let s = store();
    for c in [
        "/task yesterday whole day due 2026-12-08", // 1 overdue
        "/task this morning due today at 9am",      // 2 overdue (time passed)
        "/task today whole day due today",          // 3 today
        "/task this afternoon due today at 3pm",    // 4 today
        "/task in a week due dec 16",               // 5 upcoming (today + 7)
        "/task eight days out due dec 17",          // 6 beyond the horizon
        "/task blocked one due tomorrow",           // 7 blocked
        "/task waits on 3",                         // 8 blocked by dependency
        "/task \"no due date\"",                    // 9
        "/task finished due dec 8",                 // 10 done
        "/task tomorrow due tomorrow !urgent",      // 11 upcoming, sorts first
    ] {
        ok(&s, c);
    }
    ok(&s, "/block 7");
    let t8 = s.get_task_by_seq(WS, 8).unwrap().unwrap();
    let t3 = s.get_task_by_seq(WS, 3).unwrap().unwrap();
    s.add_task_dep(WS, &t8.id, &t3.id, 0).unwrap();
    ok(&s, "/done 10");
    s.capture_inbox(WS, "idea one", "chat").unwrap();
    s.capture_inbox(WS, "idea two", "chat").unwrap();
    s.capture_inbox("other", "not ours", "chat").unwrap();

    let a = agenda(&s, WS, now(), &tz()).unwrap();
    let seqs = |v: &[littleguy_store::Task]| v.iter().map(|t| t.seq).collect::<Vec<_>>();
    assert_eq!(seqs(&a.overdue), vec![1, 2]);
    assert_eq!(seqs(&a.today), vec![4, 3], "timed 15:00 before end of day");
    assert_eq!(seqs(&a.upcoming), vec![11, 5]);
    assert_eq!(
        a.blocked
            .iter()
            .map(|b| (b.task.seq, b.waiting_on.clone()))
            .collect::<Vec<_>>(),
        vec![(7, vec![]), (8, vec![3])]
    );
    assert_eq!(a.no_due, 1, "only #9; #6 is due, just later");
    assert_eq!(a.inbox_untriaged, 2);

    let m = ok(&s, "/agenda");
    for want in [
        "**Overdue**",
        "**Today**",
        "**Next 7 days**",
        "**Blocked**",
        "waiting on #3",
        "2 inbox items",
    ] {
        assert!(m.contains(want), "{want} in {m}");
    }
    assert!(
        !m.contains("eight days out") && !m.contains("finished"),
        "{m}"
    );
    // Just after midnight, today's whole-day task is overdue.
    let a = agenda(&s, WS, at(2026, 12, 10, 0, 1), &tz()).unwrap();
    assert!(seqs(&a.overdue).contains(&3));
}

#[test]
fn report_boundaries_are_exact() {
    let s = store();
    let start = at(2026, 12, 7, 0, 0); // Mon 00:00 New York
    let end = at(2026, 12, 9, 0, 0); // Wed 00:00: first instant after the range
    let cases = [
        ("before", ms(start, -1), false),
        ("first-instant", start, true),
        ("last-instant", ms(end, -1), true),
        ("after", end, false),
    ];
    for (i, (name, when, _)) in cases.iter().enumerate() {
        ok(&s, &format!("/task task-{name}"));
        ok_at(&s, *when, &format!("/done {}", i + 1));
        ok_at(&s, *when, &format!("/journal finding journal-{name}"));
    }
    // Completed in range but reopened since: not done, not reported.
    ok(&s, "/task task-reopened");
    ok_at(&s, ms(start, 3_600_000), "/done 5");
    ok(&s, "/reopen 5");
    // Another workspace's work in range: not reported.
    cmd_at(&s, "other", ms(start, 1), "/task task-other");
    cmd_at(&s, "other", ms(start, 2), "/done 1");
    cmd_at(&s, "other", ms(start, 2), "/journal finding journal-other");

    let m = ok(&s, "/report 2026-12-07..2026-12-08");
    for (name, _, included) in cases {
        assert_eq!(
            m.contains(&format!("task-{name}")),
            included,
            "task-{name}: {m}"
        );
        assert_eq!(
            m.contains(&format!("journal-{name}")),
            included,
            "journal-{name}: {m}"
        );
    }
    assert!(!m.contains("reopened") && !m.contains("other"), "{m}");
    assert!(
        m.contains("(#2, Mon 7 Dec)") && m.contains("(#3, Tue 8 Dec)"),
        "{m}"
    );
    assert!(
        m.contains("(J2, Mon 7 Dec)") && m.contains("(J3, Tue 8 Dec)"),
        "{m}"
    );
    assert!(m.contains("2 completed tasks and 2 journal entries"), "{m}");

    // "week" is Monday through today (Wednesday): adds the "after" items.
    let m = ok(&s, "/report week");
    assert!(
        m.contains("task-after") && !m.contains("task-before"),
        "{m}"
    );
    let m = ok(&s, "/report last week");
    assert!(
        m.contains("task-before") && !m.contains("task-after"),
        "{m}"
    );
    assert!(err(&s, "/report 2026-12-09..2026-12-01").contains("after it ends"));
    assert!(err(&s, "/report soon").contains("Try /report"));
    assert!(ok(&s, "/report 2026-01-01..2026-01-02").contains("Nothing completed"));
}

#[test]
fn report_day_follows_dst() {
    // 2026-11-01 is 25 hours long in New York.
    let s = store();
    ok(&s, "/task long day");
    ok_at(&s, at(2026, 11, 1, 23, 30), "/done 1");
    ok_at(&s, at(2026, 11, 2, 0, 0), "/journal note next day");
    let m = ok(&s, "/report 2026-11-01..2026-11-01");
    assert!(m.contains("long day") && !m.contains("next day"), "{m}");
}

#[test]
fn inbox_triage() {
    let s = store();
    for t in [
        "call the vendor",
        "retries need jitter",
        "random thought",
        "a long one",
    ] {
        s.capture_inbox(WS, t, "chat").unwrap();
    }
    let m = ok(&s, "/inbox");
    assert!(
        m.contains("**I1** call the vendor") && m.contains("(4)"),
        "{m}"
    );
    assert!(ok(&s, "/triage 1 task").contains("I1 is now task **#1**"));
    assert_eq!(s.get_task_by_seq(WS, 1).unwrap().unwrap().source, "inbox");
    assert!(ok(&s, "/triage I2 journal decision").contains("J1** (decision)"));
    assert!(ok(&s, "/triage 3 drop").contains("Dropped"));
    assert!(err(&s, "/triage 3 note").contains("already triaged"));
    assert!(err(&s, "/triage 9 note").contains("no inbox item"));
    assert!(ok(&s, "/triage 4 note").contains("(note)"));
    assert!(ok(&s, "/inbox").contains("empty"));
}

#[test]
fn journal_and_log() {
    let s = store();
    assert!(ok(&s, "/journal decision use retries with jitter").contains("J1** (decision)"));
    ok_at(&s, at(2026, 12, 8, 12, 0), "/journal yesterday's note");
    let m = ok(&s, "/log");
    assert!(m.contains("retries") && !m.contains("yesterday"), "{m}");
    assert!(m.contains("10:30"), "{m}");
}

#[test]
fn memories() {
    let s = store();
    // `/remember` pins: asked for in so many words, it's in every chat.
    assert!(ok(&s, "/remember Sam owns the build box").contains("M1"));
    assert!(ok(&s, "/remember prefers short answers").contains("every chat here"));
    assert!(ok(&s, "/pin 1").contains("Unpinned M1"));
    let m = ok(&s, "/memories");
    assert!(
        m.find("M2").unwrap() < m.find("M1").unwrap(),
        "pinned first: {m}"
    );
    assert!(ok(&s, "/pin m1").contains("Pinned M1"));
    assert!(ok(&s, "/forget 1").contains("Forgotten"));
    assert!(err(&s, "/forget 1").contains("no memory M1"));
    assert!(
        cmd_at(&s, "other", now(), "/forget 2").is_error,
        "other workspace"
    );

    // Export.
    let dir = tempfile::tempdir().unwrap();
    let tz = tz();
    let ctx = Ctx {
        workspace_id: WS,
        now: now(),
        tz: &tz,
        export_dir: Some(dir.path()),
    };
    let r = run_command(&s, &ctx, "/memories export").unwrap();
    assert!(!r.is_error, "{}", r.markdown);
    let Some(Action::FileWritten { path }) = r.actions.first() else {
        panic!("{r:?}")
    };
    assert!(path.ends_with("little-guy-memories-general-2026-12-09.md"));
    let doc = std::fs::read_to_string(path).unwrap();
    assert!(
        doc.contains("prefers short answers") && doc.contains("M2"),
        "{doc}"
    );
    assert!(err(&s, "/memories export").contains("isn't set up"));
}

#[test]
fn search_command() {
    let s = store();
    ok(&s, "/task Renew the gateway certificate");
    ok(
        &s,
        "/journal finding cert chain was missing an intermediate",
    );
    ok(&s, "/remember certs live in the ops vault");
    cmd_at(&s, "other", now(), "/task other cert work");
    let m = ok(&s, "/search cert");
    assert!(
        m.contains("task **#1**") && m.contains("journal **J1**") && m.contains("memory **M1**"),
        "{m}"
    );
    assert!(!m.contains("other cert"), "{m}");
    assert!(ok(&s, "/search zzz").contains("Nothing found"));
}

#[test]
fn time_tracking() {
    let s = store();
    ok(&s, "/task review");
    assert!(ok(&s, "/time").contains("No timer running"));
    ok_at(&s, at(2026, 12, 9, 9, 0), "/start 1");
    let m = ok_at(&s, at(2026, 12, 9, 9, 40), "/time");
    assert!(
        m.contains("since 09:00 (40 min)") && m.contains("#1"),
        "{m}"
    );
    assert!(ok_at(&s, at(2026, 12, 9, 10, 0), "/stop").contains("Stopped after 1 h 00 min"));
    assert!(ok(&s, "/stop").contains("No timer"));
    assert!(ok(&s, "/time add 30m #1 notes").contains("Added 30 min on **#1**"));
    let m = ok(&s, "/time today");
    assert!(
        m.contains("**Total** 1 h 30 min") && m.contains("added by hand"),
        "{m}"
    );
    assert!(err(&s, "/time add 30m #9").contains("no task #9"));
}

#[test]
fn workspace_switching() {
    let s = store();
    assert!(ok(&s, "/ws").contains("You're in **General**"));
    let r = cmd(&s, "/ws other");
    assert!(!r.is_error);
    assert_eq!(
        r.actions,
        vec![Action::SwitchWorkspace {
            id: "other".into(),
            name: "Other".into()
        }]
    );
    let r = cmd(&s, "/ws Garage Project");
    assert!(
        r.markdown.contains("Created workspace **Garage Project**"),
        "{}",
        r.markdown
    );
    let Some(Action::SwitchWorkspace { id, .. }) = r.actions.first() else {
        panic!()
    };
    assert!(s.get_workspace(id).unwrap().is_some());
    // Same name again switches rather than creating.
    let r = cmd(&s, "/ws garage project");
    assert!(r.markdown.starts_with("Switched"), "{}", r.markdown);
    assert!(ok(&s, "/ws general").contains("already in"));
    let m = ok(&s, "/ws list");
    assert!(
        m.contains("General · _current_") && m.contains("Garage Project"),
        "{m}"
    );
}

#[test]
fn offline_capture_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lg.db");
    {
        let s = Store::open(&path).unwrap();
        s.capture_inbox(WS, "captured while offline", "chat")
            .unwrap();
        ok(&s, "/task survive a restart due fri");
        ok_at(&s, at(2026, 12, 9, 9, 0), "/start 1");
        ok(&s, "/remember the walrus likes herring");
    }
    let s = Store::open(&path).unwrap();
    assert!(ok(&s, "/inbox").contains("captured while offline"));
    let m = ok(&s, "/tasks");
    assert!(
        m.contains("survive a restart") && m.contains("in progress"),
        "{m}"
    );
    let m = ok(&s, "/time");
    assert!(
        m.contains("since 09:00 (1 h 30 min)"),
        "timer survived: {m}"
    );
    assert!(ok(&s, "/memories").contains("pinned"));
    assert!(ok(&s, "/task next one").contains("**#2**"));
}

#[test]
fn undo_with_nothing_to_undo() {
    let s = store();
    assert!(ok(&s, "/undo").contains("Nothing to undo"));
}

#[test]
fn digest_lists_commits_tasks_and_journal_and_saves_once() {
    use littleguy_work::digest::{self, RepoLog};
    let s = store();
    ok(&s, "/task Renew the cert");
    ok_at(&s, at(2026, 12, 9, 9, 0), "/task Old one");
    ok(&s, "/done 1");
    ok(&s, "/journal decision keep the retry loop");
    let tz = tz();
    let ctx = Ctx {
        workspace_id: WS,
        now: now(),
        tz: &tz,
        export_dir: None,
    };
    assert_eq!(digest::since_iso(&ctx), "2026-12-09T00:00:00-05:00");
    let repos = vec![
        RepoLog {
            name: "tools".into(),
            commits: vec!["Fix the *parser*".into(), "Add tests".into()],
            ..Default::default()
        },
        RepoLog {
            name: "broken".into(),
            error: Some("not a git repository".into()),
            ..Default::default()
        },
    ];
    let r = digest::show(&s, &ctx, &repos, true);
    assert!(!r.is_error, "{}", r.markdown);
    let m = &r.markdown;
    assert!(m.contains("**Today, Wed 9 Dec**"), "{m}");
    assert!(
        m.contains("**Commits** (2)") && m.contains(r"tools: Fix the \*parser\*"),
        "{m}"
    );
    assert!(
        m.contains("**Tasks done** (1)") && m.contains("#1 Renew the cert"),
        "{m}"
    );
    assert!(m.contains("decision: keep the retry loop"), "{m}");
    assert!(
        m.contains("Couldn't read broken: not a git repository"),
        "{m}"
    );
    assert!(!m.contains("Old one"), "{m}");

    let saved = digest::save(&s, &ctx, &repos, true);
    assert!(
        !saved.is_error && saved.markdown.contains("Saved in the journal as **J2**"),
        "{}",
        saved.markdown
    );
    assert!(matches!(
        saved.actions[..],
        [littleguy_work::Action::JournalAdded { .. }]
    ));
    // A saved digest is not part of the next one.
    let again = digest::show(&s, &ctx, &repos, true);
    assert!(
        again.markdown.contains("**Journal** (1)"),
        "{}",
        again.markdown
    );
}

#[test]
fn an_empty_digest_says_how_to_add_folders() {
    use littleguy_work::digest;
    let s = store();
    let tz = tz();
    let ctx = Ctx {
        workspace_id: WS,
        now: now(),
        tz: &tz,
        export_dir: None,
    };
    let r = digest::save(&s, &ctx, &[], false);
    assert!(
        r.markdown.contains("Nothing yet") && r.markdown.contains("/digest add"),
        "{}",
        r.markdown
    );
    assert!(r.actions.is_empty());
}
