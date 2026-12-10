mod common;

use common::{add_job, add_job_as, at, local, now, slots, store, tz, WS};
use littleguy_jobs::{
    due, due_with, finish, finish_with, next_wake, next_wake_with, notification, prompt_for_model,
    queue_manual_run, recover_interrupted, run_builtin, ClaimedRun, JobAction, RunOutcome,
    SchedulerConfig, ToolScope,
};
use littleguy_store::{JobRunStatus, MissedPolicy, NotifyRule, Provenance, Store};
use littleguy_work::jiff::Timestamp;

fn ok() -> RunOutcome {
    RunOutcome::Succeeded {
        summary: "done".into(),
    }
}

fn failed() -> RunOutcome {
    RunOutcome::Failed {
        error: "model offline".into(),
    }
}

fn runs_of(s: &Store, job_id: &str) -> Vec<(String, JobRunStatus, u32)> {
    let mut v: Vec<_> = s
        .list_job_runs(WS, job_id, 100)
        .unwrap()
        .into_iter()
        .map(|r| {
            (
                local(Timestamp::from_millisecond(r.scheduled_for).unwrap()),
                r.status,
                r.missed,
            )
        })
        .collect();
    v.reverse();
    v
}

fn next_of(s: &Store, job_id: &str) -> Option<String> {
    s.get_job(WS, job_id)
        .unwrap()
        .unwrap()
        .next_run_ms
        .map(|ms| local(Timestamp::from_millisecond(ms).unwrap()))
}

#[test]
fn on_time_run_claims_once() {
    let s = store();
    let job = add_job(
        &s,
        WS,
        "every weekday at 8:30",
        now(),
        MissedPolicy::Coalesce,
    );
    assert_eq!(next_of(&s, &job.id).as_deref(), Some("2026-12-10T08:30"));
    assert_eq!(
        next_wake(&s, now()).unwrap().map(local).as_deref(),
        Some("2026-12-10T08:30")
    );
    // Not due yet.
    assert!(due(&s, at(2026, 12, 10, 8, 29)).unwrap().is_empty());
    let t = at(2026, 12, 10, 8, 30);
    let claimed = due(&s, t).unwrap();
    assert_eq!(slots(&claimed), ["2026-12-10T08:30"]);
    let r = &claimed[0];
    assert_eq!((r.job_seq, r.missed, r.manual), (job.seq, 0, false));
    assert_eq!(r.schedule, "Weekdays at 08:30");
    assert_eq!(r.workspace_id, WS);
    // Duplicate claims: calling again gives nothing.
    assert!(due(&s, t).unwrap().is_empty());
    assert!(due(&s, at(2026, 12, 10, 8, 31)).unwrap().is_empty());
    assert_eq!(next_of(&s, &job.id).as_deref(), Some("2026-12-11T08:30"));
    let f = finish(&s, r, &ok(), t).unwrap();
    assert!(f.recorded);
    // Finishing twice changes nothing.
    assert!(!finish(&s, r, &failed(), t).unwrap().recorded);
    assert_eq!(
        runs_of(&s, &job.id),
        [("2026-12-10T08:30".into(), JobRunStatus::Succeeded, 0)]
    );
    let j = s.get_job(WS, &job.id).unwrap().unwrap();
    assert_eq!(j.last_run_ms, Some(t.as_millisecond()));
}

#[test]
fn duplicate_claims_across_connections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lg.db");
    let a = Store::open(&path).unwrap();
    let b = Store::open(&path).unwrap();
    let job = add_job(&a, WS, "every day at 5pm", now(), MissedPolicy::Coalesce);
    let t = at(2026, 12, 9, 17, 0);
    let first = due(&a, t).unwrap();
    let second = due(&b, t).unwrap();
    assert_eq!(first.len() + second.len(), 1);
    // Even if a second scheduler inserted the same slot, the store refuses it.
    assert!(a
        .insert_job_run(
            WS,
            &job.id,
            t.as_millisecond(),
            false,
            0,
            JobRunStatus::Queued,
            "",
            0
        )
        .unwrap()
        .is_none());
}

fn every_30_from_10() -> (Store, String) {
    let s = store();
    // Created at 10:00, so slots are 10:30, 11:00, ...
    let job = add_job(
        &s,
        WS,
        "every 30 minutes",
        at(2026, 12, 9, 10, 0),
        MissedPolicy::Coalesce,
    );
    let c = due(&s, at(2026, 12, 9, 10, 30)).unwrap();
    assert_eq!(slots(&c), ["2026-12-09T10:30"]);
    finish(&s, &c[0], &ok(), at(2026, 12, 9, 10, 31)).unwrap();
    (s, job.id)
}

#[test]
fn sleep_resume_coalesce_gives_one_run() {
    let (s, id) = every_30_from_10();
    // The PC sleeps; now jumps to 15:10 (slots 11:00 ... 15:00 were missed).
    let t = at(2026, 12, 9, 15, 10);
    let c = due(&s, t).unwrap();
    assert_eq!(slots(&c), ["2026-12-09T15:00"]);
    assert_eq!(c[0].missed, 8);
    assert!(due(&s, t).unwrap().is_empty());
    assert_eq!(next_of(&s, &id).as_deref(), Some("2026-12-09T15:30"));
    let n = notification(&c[0], &ok(), false).unwrap();
    assert!(n.body.contains("8 missed"), "{}", n.body);
}

#[test]
fn sleep_resume_replay_is_capped() {
    let (s, id) = every_30_from_10();
    let j = s.get_job(WS, &id).unwrap().unwrap();
    s.update_job(
        WS,
        &id,
        &littleguy_store::JobPatch {
            missed: Some((MissedPolicy::Replay, 3)),
            ..Default::default()
        },
        0,
    )
    .unwrap();
    assert_eq!(j.seq, 1);
    let t = at(2026, 12, 9, 15, 10);
    // Three runs are queued (the most recent slots); one job runs one at a time.
    let c = due(&s, t).unwrap();
    assert_eq!(slots(&c), ["2026-12-09T14:00"]);
    assert_eq!(c[0].missed, 6, "nine missed, three replayed");
    // The others wait; next_wake says "now" once this one finishes.
    assert!(due(&s, t).unwrap().is_empty());
    finish(&s, &c[0], &ok(), t).unwrap();
    assert_eq!(next_wake(&s, t).unwrap(), Some(t));
    let c2 = due(&s, t).unwrap();
    assert_eq!(slots(&c2), ["2026-12-09T14:30"]);
    finish(&s, &c2[0], &ok(), t).unwrap();
    let c3 = due(&s, t).unwrap();
    assert_eq!(slots(&c3), ["2026-12-09T15:00"]);
    finish(&s, &c3[0], &ok(), t).unwrap();
    assert!(due(&s, t).unwrap().is_empty());
    assert_eq!(
        next_wake(&s, t).unwrap().map(local).as_deref(),
        Some("2026-12-09T15:30")
    );
    let statuses: Vec<_> = runs_of(&s, &id).into_iter().map(|r| r.1).collect();
    assert_eq!(statuses.len(), 4);
    assert!(statuses.iter().all(|st| *st == JobRunStatus::Succeeded));
}

#[test]
fn sleep_resume_skip_drops_late_slots() {
    let (s, id) = every_30_from_10();
    s.update_job(
        WS,
        &id,
        &littleguy_store::JobPatch {
            missed: Some((MissedPolicy::Skip, 3)),
            ..Default::default()
        },
        0,
    )
    .unwrap();
    // 10 minutes late: skipped, recorded, nothing to run.
    let t = at(2026, 12, 9, 15, 10);
    assert!(due(&s, t).unwrap().is_empty());
    let last = runs_of(&s, &id).pop().unwrap();
    assert_eq!(last, ("2026-12-09T15:00".into(), JobRunStatus::Skipped, 9));
    assert_eq!(next_of(&s, &id).as_deref(), Some("2026-12-09T15:30"));
    // A minute late is within the grace period: it runs.
    let c = due(&s, at(2026, 12, 9, 15, 31)).unwrap();
    assert_eq!(slots(&c), ["2026-12-09T15:30"]);
}

#[test]
fn long_downtime_is_bounded() {
    let s = store();
    let job = add_job(&s, WS, "every 5 minutes", now(), MissedPolicy::Coalesce);
    // Thirty days closed: 8640 slots. One run, quickly.
    let later = Timestamp::from_millisecond(now().as_millisecond() + 30 * 86_400_000).unwrap();
    let started = std::time::Instant::now();
    let c = due(&s, later).unwrap();
    assert!(started.elapsed().as_secs() < 5);
    assert_eq!(c.len(), 1);
    assert!(c[0].missed >= 2000, "{}", c[0].missed);
    assert!(c[0].scheduled_for <= later);
    assert!(later.as_millisecond() - c[0].scheduled_for.as_millisecond() < 5 * 60_000);
    let next = s
        .get_job(WS, &job.id)
        .unwrap()
        .unwrap()
        .next_run_ms
        .unwrap();
    assert!(next > later.as_millisecond() && next <= later.as_millisecond() + 5 * 60_000);
}

#[test]
fn bounded_concurrency() {
    let s = store();
    let t0 = at(2026, 12, 9, 10, 0);
    for _ in 0..3 {
        add_job(&s, WS, "every day at 5pm", t0, MissedPolicy::Coalesce);
    }
    let t = at(2026, 12, 9, 17, 0);
    let cfg = SchedulerConfig {
        max_concurrent: 2,
        ..SchedulerConfig::default()
    };
    let c = due_with(&s, t, &cfg).unwrap();
    assert_eq!(c.len(), 2);
    // Full: the next wake is tomorrow's slot, not "now".
    assert_eq!(
        next_wake_with(&s, t, &cfg).unwrap().map(local).as_deref(),
        Some("2026-12-10T17:00")
    );
    assert!(due_with(&s, t, &cfg).unwrap().is_empty());
    finish(&s, &c[0], &ok(), t).unwrap();
    assert_eq!(next_wake_with(&s, t, &cfg).unwrap(), Some(t));
    let c3 = due_with(&s, t, &cfg).unwrap();
    assert_eq!(c3.len(), 1);
    assert!(c3[0].job_id != c[0].job_id && c3[0].job_id != c[1].job_id);
}

#[test]
fn backoff_postpones_after_failures() {
    let s = store();
    let job = add_job(
        &s,
        WS,
        "every 5 minutes",
        at(2026, 12, 9, 10, 0),
        MissedPolicy::Coalesce,
    );
    let cfg = SchedulerConfig {
        backoff_base_ms: 10 * 60_000,
        ..SchedulerConfig::default()
    };
    let mut t = at(2026, 12, 9, 10, 5);
    let c = due_with(&s, t, &cfg).unwrap();
    let f = finish_with(&s, &c[0], &failed(), t, &cfg).unwrap();
    // First failure: 10 min backoff, so 10:10 is skipped, next 10:15.
    assert_eq!(f.failure_count, 1);
    assert_eq!(f.next_run.map(local).as_deref(), Some("2026-12-09T10:15"));
    t = at(2026, 12, 9, 10, 15);
    let c = due_with(&s, t, &cfg).unwrap();
    assert_eq!(c[0].missed, 0, "backed-off slots are not missed slots");
    let f = finish_with(&s, &c[0], &failed(), t, &cfg).unwrap();
    // Second: 20 min, next 10:35.
    assert_eq!(f.failure_count, 2);
    assert_eq!(f.next_run.map(local).as_deref(), Some("2026-12-09T10:35"));
    // A manual run failing does not count.
    queue_manual_run(&s, WS, &job.id, at(2026, 12, 9, 10, 20)).unwrap();
    let m = due_with(&s, at(2026, 12, 9, 10, 20), &cfg).unwrap();
    assert!(m[0].manual);
    let f = finish_with(&s, &m[0], &failed(), at(2026, 12, 9, 10, 21), &cfg).unwrap();
    assert_eq!(f.failure_count, 2);
    // A success resets it.
    t = at(2026, 12, 9, 10, 35);
    let c = due_with(&s, t, &cfg).unwrap();
    let f = finish_with(&s, &c[0], &ok(), t, &cfg).unwrap();
    assert_eq!(f.failure_count, 0);
    assert_eq!(f.next_run.map(local).as_deref(), Some("2026-12-09T10:40"));
    // Failed runs are never retried on their own.
    let failed_runs = runs_of(&s, &job.id)
        .into_iter()
        .filter(|r| r.1 == JobRunStatus::Failed)
        .count();
    assert_eq!(failed_runs, 3);
}

#[test]
fn unapproved_jobs_never_run() {
    let s = store();
    let job = add_job_as(
        &s,
        WS,
        "every 5 minutes",
        now(),
        MissedPolicy::Coalesce,
        Provenance::Model,
    );
    assert!(!job.enabled && !job.is_approved());
    let far = Timestamp::from_millisecond(now().as_millisecond() + 86_400_000).unwrap();
    assert!(due(&s, far).unwrap().is_empty());
    assert_eq!(next_wake(&s, far).unwrap(), None);
    let e = queue_manual_run(&s, WS, &job.id, far).unwrap_err();
    assert!(e.message().contains("isn't approved"));
    // Only the user's approval makes it run.
    s.approve_job(
        WS,
        &job.id,
        Some(far.as_millisecond()),
        far.as_millisecond(),
    )
    .unwrap();
    assert_eq!(due(&s, far).unwrap().len(), 1);
}

#[test]
fn blocked_runs_wait_for_the_user() {
    let s = store();
    let job = add_job(&s, WS, "every day at 5pm", now(), MissedPolicy::Coalesce);
    let t = at(2026, 12, 9, 17, 0);
    let c = due(&s, t).unwrap();
    let blocked = RunOutcome::Blocked {
        reason: "Waiting for approval to comment on a pull request.".into(),
    };
    let f = finish(&s, &c[0], &blocked, t).unwrap();
    assert_eq!(f.failure_count, 0);
    // Nothing re-runs it: not later today, not on resume.
    assert!(due(&s, at(2026, 12, 9, 23, 0)).unwrap().is_empty());
    assert_eq!(runs_of(&s, &job.id)[0].1, JobRunStatus::Blocked);
    let n = notification(&c[0], &blocked, true);
    assert!(n.is_none(), "quiet mode hides a non-critical job");
    let n = notification(&c[0], &blocked, false).unwrap();
    assert!(n.title.ends_with("needs you"));
}

#[test]
fn paused_jobs_skip_queued_runs_but_run_by_hand() {
    let s = store();
    let job = add_job(&s, WS, "every day at 5pm", now(), MissedPolicy::Coalesce);
    let cfg = SchedulerConfig {
        max_concurrent: 0,
        ..SchedulerConfig::default()
    };
    let t = at(2026, 12, 9, 17, 0);
    // Expanded but not claimed (no capacity), then paused.
    assert!(due_with(&s, t, &cfg).unwrap().is_empty());
    s.set_job_enabled(WS, &job.id, false, None, 0).unwrap();
    assert!(due(&s, t).unwrap().is_empty());
    assert_eq!(runs_of(&s, &job.id)[0].1, JobRunStatus::Skipped);
    // A manual run of a paused (approved) job is allowed.
    let t2 = at(2026, 12, 9, 17, 5);
    queue_manual_run(&s, WS, &job.id, t2).unwrap();
    let c = due(&s, t2).unwrap();
    assert_eq!(c.len(), 1);
    assert!(c[0].manual);
}

#[test]
fn interrupted_runs_are_not_rerun() {
    let s = store();
    let job = add_job(&s, WS, "every day at 5pm", now(), MissedPolicy::Coalesce);
    let t = at(2026, 12, 9, 17, 0);
    assert_eq!(due(&s, t).unwrap().len(), 1);
    // The app closes mid-run; on the next start:
    assert_eq!(recover_interrupted(&s, at(2026, 12, 9, 18, 0)).unwrap(), 1);
    assert!(due(&s, at(2026, 12, 9, 18, 0)).unwrap().is_empty());
    assert_eq!(runs_of(&s, &job.id)[0].1, JobRunStatus::Interrupted);
}

#[test]
fn one_off_runs_once() {
    let s = store();
    let job = add_job(&s, WS, "tomorrow at 9am", now(), MissedPolicy::Coalesce);
    // The app was closed at 9am; on start at 11am, coalesce still runs it.
    let t = at(2026, 12, 10, 11, 0);
    let c = due(&s, t).unwrap();
    assert_eq!(slots(&c), ["2026-12-10T09:00"]);
    finish(&s, &c[0], &ok(), t).unwrap();
    assert_eq!(next_of(&s, &job.id), None);
    assert!(due(&s, at(2027, 1, 1, 0, 0)).unwrap().is_empty());
    assert_eq!(next_wake(&s, t).unwrap(), None);
}

#[test]
fn workspaces_are_kept() {
    let s = store();
    add_job(
        &s,
        "other",
        "every day at 5pm",
        now(),
        MissedPolicy::Coalesce,
    );
    let c = due(&s, at(2026, 12, 9, 17, 0)).unwrap();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].workspace_id, "other");
    assert!(s.list_job_runs(WS, &c[0].job_id, 10).unwrap().is_empty());
    assert_eq!(s.list_job_runs("other", &c[0].job_id, 10).unwrap().len(), 1);
}

#[test]
fn builtins_and_prompts() {
    let s = store();
    add_job(&s, WS, "every day at 5pm", now(), MissedPolicy::Coalesce);
    let t = at(2026, 12, 9, 17, 0);
    let c = due(&s, t).unwrap();
    match run_builtin(&s, &c[0], t) {
        RunOutcome::Succeeded { summary } => assert!(summary.contains("All clear"), "{summary}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(prompt_for_model(&c[0]), None);

    let mut p: ClaimedRun = c[0].clone();
    p.action = JobAction::Prompt("List my open PRs".into());
    p.tool_scope = ToolScope::ReadOnly;
    p.missed = 2;
    let text = prompt_for_model(&p).unwrap();
    assert!(text.contains("running unattended"));
    assert!(text.contains("2 earlier run(s) missed"));
    assert!(text.ends_with("Task:\nList my open PRs"));
    assert!(matches!(run_builtin(&s, &p, t), RunOutcome::Failed { .. }));
}

#[test]
fn notifications_follow_rules_and_quiet_mode() {
    let s = store();
    add_job(&s, WS, "every day at 5pm", now(), MissedPolicy::Coalesce);
    let c = due(&s, at(2026, 12, 9, 17, 0)).unwrap();
    let mut r = c[0].clone();
    let md = RunOutcome::Succeeded {
        summary: "**Today**\n\n- \\#3 Renew cert".into(),
    };
    let n = notification(&r, &md, false).unwrap();
    assert_eq!(n.body, "Today\n\n- #3 Renew cert");
    assert!(!n.critical);
    assert!(notification(&r, &md, true).is_none());
    assert!(notification(&r, &RunOutcome::Cancelled, false).is_none());
    r.notify = NotifyRule::Failures;
    assert!(notification(&r, &md, false).is_none());
    assert!(notification(&r, &failed(), false)
        .unwrap()
        .title
        .ends_with("failed"));
    r.notify = NotifyRule::Never;
    assert!(notification(&r, &failed(), false).is_none());
    r.notify = NotifyRule::Critical;
    let n = notification(&r, &failed(), true).unwrap();
    assert!(n.critical);
}

#[test]
fn time_zone_of_the_job_is_used() {
    // A job made in Tokyo keeps Tokyo's 9am even when the app's zone differs.
    let s = store();
    let tokyo = littleguy_work::jiff::tz::TimeZone::get("Asia/Tokyo").unwrap();
    let sch = littleguy_jobs::parse_schedule("every day at 9am", now(), &tokyo).unwrap();
    let job = s
        .create_job(
            WS,
            &littleguy_store::NewJob {
                name: "Tokyo".into(),
                schedule_json: sch.to_json(),
                schedule_text: "every day at 9am".into(),
                tz: "Asia/Tokyo".into(),
                action_kind: littleguy_store::JobActionKind::Builtin,
                action_json: JobAction::Builtin(littleguy_jobs::Builtin::Agenda).to_json(),
                script_id: None,
                tool_scope_json: ToolScope::None.to_json(),
                notify: NotifyRule::Always,
                missed: MissedPolicy::Coalesce,
                replay_cap: 3,
                source: Provenance::User,
                conversation_id: None,
                approved: true,
                enabled: true,
                next_run_ms: sch.next_run(now(), &tokyo).map(|t| t.as_millisecond()),
            },
            0,
        )
        .unwrap();
    let t = Timestamp::from_millisecond(job.next_run_ms.unwrap()).unwrap();
    let c = due(&s, t).unwrap();
    assert_eq!(c[0].tz, "Asia/Tokyo");
    finish(&s, &c[0], &ok(), t).unwrap();
    let next = Timestamp::from_millisecond(
        s.get_job(WS, &job.id)
            .unwrap()
            .unwrap()
            .next_run_ms
            .unwrap(),
    )
    .unwrap();
    assert_eq!(tokyo.to_datetime(next).hour(), 9);
    assert_eq!(next.as_millisecond() - t.as_millisecond(), 86_400_000);
    let _ = tz();
}
