mod common;

use common::{at, cmd, cmd_at, now, store, tz, WS};
use littleguy_jobs::{due, run_tool, tool_specs, ApprovedScript, JobAction};
use littleguy_store::{JobRunStatus, Provenance};
use littleguy_work::{Action, Button};
use serde_json::{json, Value};

#[test]
fn add_list_show_pause_resume_delete() {
    let s = store();
    let r = cmd(&s, "/job add every weekday at 8:30 : /agenda");
    assert!(!r.is_error, "{}", r.markdown);
    assert!(
        r.markdown
            .contains("Added job **1** Agenda: Weekdays at 08:30, next tomorrow 08:30"),
        "{}",
        r.markdown
    );
    assert!(r.markdown.contains("only run while Little Guy is open"));
    assert_eq!(r.actions, vec![Action::JobsChanged]);

    let r = cmd(&s, "/job add every friday at 4pm : /report last week");
    assert!(!r.is_error, "{}", r.markdown);
    let r = cmd(
        &s,
        "/job add every 2 hours : check my open PRs and list the ones waiting on me",
    );
    assert!(r.markdown.contains("read-only tools"), "{}", r.markdown);

    let r = cmd(&s, "/jobs");
    assert!(
        r.markdown
            .contains("**1** Agenda · Weekdays at 08:30 · next tomorrow 08:30"),
        "{}",
        r.markdown
    );
    assert!(r
        .markdown
        .contains("**2** Report (last week) · Every Fri at 16:00"));
    assert!(r.markdown.contains("**3** check my open PRs"));

    let r = cmd(&s, "/job 3");
    assert!(
        r.markdown.contains("asks the model: \"check my open PRs"),
        "{}",
        r.markdown
    );
    assert!(r.markdown.contains("Tools: read-only tools"));
    assert!(r.markdown.contains("Missed runs: run once for all of them"));
    assert!(r.markdown.contains("Made by: you"));

    let r = cmd(&s, "/job pause 1");
    assert!(r.markdown.contains("Paused job **1**"));
    assert!(cmd(&s, "/jobs").markdown.contains("_paused_"));
    let r = cmd(&s, "/job resume 1");
    assert!(r.markdown.contains("next tomorrow 08:30"), "{}", r.markdown);

    let r = cmd(&s, "/job when 1 every day at 7pm");
    assert!(
        r.markdown.contains("Every day at 19:00: next today 19:00"),
        "{}",
        r.markdown
    );
    let r = cmd(&s, "/job notify 1 critical");
    assert!(!r.is_error);
    let r = cmd(&s, "/job missed 1 replay 5");
    assert!(r.markdown.contains("replays up to 5"));
    let r = cmd(&s, "/job rename 1 Evening agenda");
    assert!(r.markdown.contains("Evening agenda"));
    assert!(cmd(&s, "/job 1").markdown.contains("even in quiet mode"));

    let r = cmd(&s, "/job delete 2");
    assert!(r.markdown.contains("Deleted job **2**"));
    assert!(cmd(&s, "/job 2").is_error);
    // Numbers are not reused.
    let r = cmd(&s, "/job add daily at 9am : /agenda");
    assert!(r.markdown.contains("job **4**"), "{}", r.markdown);
}

#[test]
fn bad_input_changes_nothing() {
    let s = store();
    let r = cmd(&s, "/job add every day at 5 : /agenda");
    assert!(r.is_error && r.markdown.contains("am or pm"));
    let r = cmd(&s, "/job add today at 9am : /agenda");
    assert!(r.is_error && r.markdown.contains("passed"));
    let r = cmd(&s, "/job add every day at 9am : /frobnicate");
    assert!(r.is_error);
    let r = cmd(&s, "/job add every day at 9am : /report sometime");
    assert!(r.is_error);
    let r = cmd(&s, "/job add every day at 9am : /script 7");
    assert!(r.is_error && r.markdown.contains("no script S7"));
    assert!(cmd(&s, "/jobs").markdown.contains("No jobs"));
    assert!(cmd(&s, "/job help").markdown.contains("/job add"));
    assert!(littleguy_jobs::run_command(
        &s,
        &littleguy_work::Ctx {
            workspace_id: WS,
            now: now(),
            tz: &tz(),
            export_dir: None
        },
        "/tasks"
    )
    .is_none());
}

#[test]
fn run_now_queues_a_manual_run() {
    let s = store();
    cmd(&s, "/job add every day at 5pm : /agenda");
    let r = cmd(&s, "/job run 1");
    assert!(!r.is_error, "{}", r.markdown);
    let job = s.get_job_by_seq(WS, 1).unwrap().unwrap();
    assert_eq!(
        r.actions,
        vec![Action::RunJob {
            job_id: job.id.clone()
        }]
    );
    let c = due(&s, now()).unwrap();
    assert_eq!(c.len(), 1);
    assert!(c[0].manual);
    // The schedule is untouched.
    assert_eq!(
        s.get_job(WS, &job.id).unwrap().unwrap().next_run_ms,
        Some(at(2026, 12, 9, 17, 0).as_millisecond())
    );
}

#[test]
fn workspaces_do_not_see_each_other() {
    let s = store();
    cmd(&s, "/job add every day at 5pm : /agenda");
    let r = cmd_at(&s, "other", now(), "/job 1");
    assert!(r.is_error && r.markdown.contains("no job 1"));
    let r = cmd_at(&s, "other", now(), "/job delete 1");
    assert!(r.is_error);
    assert_eq!(s.list_jobs(WS).unwrap().len(), 1);
}

fn ps_script(s: &littleguy_store::Store) {
    let r = cmd(
        s,
        "/script add powershell Disk check\nGet-PSDrive C | Select-Object Used,Free",
    );
    assert!(!r.is_error, "{}", r.markdown);
    assert!(r.markdown.contains("Saved script **S1**"));
}

#[test]
fn scripts_need_review_and_approval() {
    let s = store();
    ps_script(&s);
    let r = cmd(&s, "/scripts");
    assert!(
        r.markdown
            .contains("**S1** Disk check · PowerShell · _not approved_"),
        "{}",
        r.markdown
    );
    // Not approved: it won't run, but the reply shows it with buttons to
    // approve this exact version (by fingerprint).
    let r = cmd(&s, "/script run 1");
    assert!(
        r.actions.is_empty() && r.markdown.contains("isn't approved"),
        "{}",
        r.markdown
    );
    assert!(r.markdown.contains("```powershell\nGet-PSDrive C"));
    let fp0 = s.get_script_by_seq(WS, 1).unwrap().unwrap().sha256[..8].to_string();
    assert_eq!(
        r.buttons,
        vec![
            Button::new("Approve and run", format!("/script approve 1 {fp0} run")),
            Button::new("Approve", format!("/script approve 1 {fp0}")),
        ]
    );
    let r = cmd(&s, "/script show S1");
    assert!(
        r.markdown.contains("```powershell\nGet-PSDrive C"),
        "{}",
        r.markdown
    );
    assert!(r.markdown.contains("aren't sandboxed"));
    let sc = s.get_script_by_seq(WS, 1).unwrap().unwrap();
    let fp = &sc.sha256[..8];
    assert!(r.markdown.contains(fp));
    // A stale fingerprint is refused.
    let r = cmd(&s, "/script approve 1 00000000");
    assert!(r.is_error && r.markdown.contains("changed since"));
    let r = cmd(&s, &format!("/script approve 1 {fp}"));
    assert!(!r.is_error, "{}", r.markdown);
    let r = cmd(&s, "/script run 1");
    assert_eq!(
        r.actions,
        vec![Action::RunScript {
            script_id: sc.id.clone()
        }]
    );
    // Editing clears the approval.
    let r = cmd(&s, "/script edit 1\nGet-Date");
    assert!(
        r.markdown.contains("approval was cleared"),
        "{}",
        r.markdown
    );
    assert!(cmd(&s, "/script run 1").actions.is_empty());
    assert!(ApprovedScript::load(&s, WS, &sc.id).is_err());
    let r = cmd(&s, "/script approve 1");
    assert!(!r.is_error);
    assert_eq!(
        ApprovedScript::load(&s, WS, &sc.id).unwrap().body(),
        "Get-Date"
    );
}

#[test]
fn saving_offers_approve_and_run_in_one_step() {
    let s = store();
    let r = cmd(
        &s,
        "/script add powershell Disk check\nGet-PSDrive C | Select-Object Used,Free",
    );
    let sc = s.get_script_by_seq(WS, 1).unwrap().unwrap();
    let fp = sc.sha256[..8].to_string();
    assert!(r.markdown.contains(&fp), "{}", r.markdown);
    assert_eq!(r.buttons[0].command, format!("/script approve 1 {fp} run"));
    // The button's command approves and runs in one go.
    let r = cmd(&s, &r.buttons[0].command);
    assert!(!r.is_error, "{}", r.markdown);
    assert!(r.markdown.contains("Running it now"), "{}", r.markdown);
    assert_eq!(
        r.actions,
        vec![Action::RunScript {
            script_id: sc.id.clone()
        }]
    );
    // An edit made after the button was shown: its fingerprint no longer
    // matches, so nothing is approved and nothing runs.
    let shown = format!("/script approve 1 {fp} run");
    cmd(&s, "/script edit 1\nRemove-Item important.txt");
    let r = cmd(&s, &shown);
    assert!(
        r.is_error && r.markdown.contains("changed since"),
        "{}",
        r.markdown
    );
    assert!(r.actions.is_empty());
    assert!(ApprovedScript::load(&s, WS, &sc.id).is_err());
    // `run` without a fingerprint also works, and an approved script offers Run.
    let r = cmd(&s, "/script approve 1 run");
    assert_eq!(r.actions.len(), 1, "{}", r.markdown);
    let r = cmd(&s, "/script show 1");
    assert_eq!(r.buttons, vec![Button::new("Run it now", "/script run 1")]);
    for bad in [
        "/script approve 1 run abcd1234",
        "/script approve 1 run run",
        "/script approve 1 xyz",
    ] {
        assert!(cmd(&s, bad).is_error, "{bad}");
    }
}

#[test]
fn script_jobs_and_deletes() {
    let s = store();
    ps_script(&s);
    let r = cmd(&s, "/job add on the 1st of every month at 9am : /script 1");
    assert!(r.markdown.contains("isn't approved yet"), "{}", r.markdown);
    let r = cmd(&s, "/job 1");
    assert!(
        r.markdown.contains("runs script **S1** Disk check"),
        "{}",
        r.markdown
    );
    let r = cmd(&s, "/script delete 1");
    assert!(r.is_error && r.markdown.contains("job 1"), "{}", r.markdown);
    cmd(&s, "/job delete 1");
    let r = cmd(&s, "/script delete 1");
    assert!(!r.is_error, "{}", r.markdown);
    assert!(s.list_scripts(WS).unwrap().is_empty());
}

// ---- model tools ----

fn tool(s: &littleguy_store::Store, name: &str, args: Value) -> littleguy_work::ToolOutcome {
    run_tool(s, WS, None, name, &args, now(), &tz())
}

#[test]
fn the_model_cannot_approve_enable_or_run() {
    let names: Vec<String> = tool_specs().into_iter().map(|t| t.name).collect();
    assert_eq!(
        names,
        ["job_propose", "script_propose", "jobs_list", "scripts_list"]
    );
    let s = store();
    let o = tool(
        &s,
        "job_propose",
        json!({"name": "PR check", "schedule": "every weekday at 9am", "prompt": "List PRs waiting on me"}),
    );
    assert!(!o.is_error, "{}", o.result_for_model);
    assert!(o
        .user_note
        .contains("won't run until you approve it with /job approve 1"));
    let job = s.get_job_by_seq(WS, 1).unwrap().unwrap();
    assert!(!job.enabled && !job.is_approved());
    assert_eq!(job.source, Provenance::Model);
    assert_eq!(job.next_run_ms, None);
    // It never runs on its own.
    let far =
        littleguy_work::jiff::Timestamp::from_millisecond(now().as_millisecond() + 7 * 86_400_000)
            .unwrap();
    assert!(due(&s, far).unwrap().is_empty());
    // Sneaking extra fields in is refused.
    let o = tool(
        &s,
        "job_propose",
        json!({"name": "x", "schedule": "every day at 9am", "prompt": "x", "enabled": true}),
    );
    assert!(o.is_error);
    let o = tool(&s, "job_approve", json!({"job_number": 1}));
    assert!(o.is_error && o.result_for_model.contains("Unknown tool"));
    // The user approves it.
    let r = cmd(&s, "/jobs");
    assert!(
        r.markdown.contains("_needs approval_ (`/job approve 1`)"),
        "{}",
        r.markdown
    );
    assert!(cmd(&s, "/job resume 1").is_error);
    assert!(cmd(&s, "/job run 1").is_error);
    let r = cmd(&s, "/job approve 1");
    assert!(
        r.markdown.contains("Approved and enabled"),
        "{}",
        r.markdown
    );
    assert!(r.markdown.contains("Made by: the model"));
    let job = s.get_job_by_seq(WS, 1).unwrap().unwrap();
    assert!(job.enabled && job.is_approved());
    assert_eq!(
        JobAction::from_json(&job.action_json).unwrap(),
        JobAction::Prompt("List PRs waiting on me".into())
    );
    // Audited.
    let calls = s.list_tool_calls(WS, 10).unwrap();
    assert!(calls
        .iter()
        .any(|c| c.name == "job_propose" && c.result_summary.starts_with("Proposed job 1")));
}

#[test]
fn job_propose_checks_its_input() {
    let s = store();
    let o = tool(
        &s,
        "job_propose",
        json!({"name": "x", "schedule": "every day at 5", "prompt": "x"}),
    );
    assert!(o.is_error && o.user_note.contains("am or pm"));
    let o = tool(
        &s,
        "job_propose",
        json!({"name": "x", "schedule": "every day at 5pm"}),
    );
    assert!(o.is_error && o.user_note.contains("exactly one"));
    let o = tool(
        &s,
        "job_propose",
        json!({"name": "x", "schedule": "every day at 5pm", "prompt": "x", "builtin": "agenda"}),
    );
    assert!(o.is_error);
    let o = tool(
        &s,
        "job_propose",
        json!({"name": "Weekly", "schedule": "every fri at 4pm", "builtin": "report", "report_range": "last week"}),
    );
    assert!(!o.is_error, "{}", o.result_for_model);
    assert!(s.list_jobs("other").unwrap().is_empty());
}

#[test]
fn script_propose_is_unapproved_and_cannot_replace_user_scripts() {
    let s = store();
    ps_script(&s);
    let o = tool(
        &s,
        "script_propose",
        json!({"name": "Hello", "language": "python", "body": "print('hi')", "description": "Says hi"}),
    );
    assert!(!o.is_error, "{}", o.result_for_model);
    let sc = s.get_script_by_seq(WS, 2).unwrap().unwrap();
    assert!(!sc.is_approved());
    assert_eq!(sc.source, Provenance::Model);
    // Replacing the user's script is refused.
    let o = tool(
        &s,
        "script_propose",
        json!({"name": "x", "language": "powershell", "body": "Remove-Item C:\\x", "replace_script_number": 1}),
    );
    assert!(
        o.is_error && o.user_note.contains("written by the user"),
        "{}",
        o.user_note
    );
    // Replacing its own clears any approval.
    cmd(&s, "/script approve 2");
    assert!(s.get_script(WS, &sc.id).unwrap().unwrap().is_approved());
    let o = tool(
        &s,
        "script_propose",
        json!({"name": "Hello", "language": "python", "body": "print('bye')", "replace_script_number": 2}),
    );
    assert!(!o.is_error, "{}", o.result_for_model);
    assert!(!s.get_script(WS, &sc.id).unwrap().unwrap().is_approved());

    let o = tool(&s, "scripts_list", json!({"include_body": true}));
    let v: Value = serde_json::from_str(&o.result_for_model).unwrap();
    let list = v["data"]["scripts"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[1]["body"], "print('bye')");
    assert_eq!(list[1]["approved"], false);
    assert_eq!(list[0]["written_by"], "user");
}

#[test]
fn jobs_list_reports_state() {
    let s = store();
    cmd(&s, "/job add every weekday at 8:30 : /agenda");
    tool(
        &s,
        "job_propose",
        json!({"name": "PR check", "schedule": "every 2 hours", "prompt": "x"}),
    );
    let o = tool(&s, "jobs_list", json!({}));
    let v: Value = serde_json::from_str(&o.result_for_model).unwrap();
    let jobs = v["data"]["jobs"].as_array().unwrap();
    assert_eq!(jobs[0]["schedule"], "Weekdays at 08:30");
    assert_eq!(jobs[0]["approved"], true);
    assert_eq!(jobs[0]["next_run"], "Thu 10 Dec 2026 08:30");
    assert_eq!(jobs[1]["approved"], false);
    assert_eq!(jobs[1]["proposed_by_model"], true);
    assert_eq!(jobs[1]["next_run"], Value::Null);
    let o = tool(&s, "jobs_list", json!({"x": 1}));
    assert!(o.is_error);
    let _ = JobRunStatus::Queued;
}

#[test]
fn a_job_can_save_the_day_digest() {
    let s = store();
    let r = cmd(&s, "/job add every weekday at 17:30 : /digest save");
    assert!(!r.is_error, "{}", r.markdown);
    assert!(
        r.markdown.contains("Added job **1** Day digest"),
        "{}",
        r.markdown
    );
    let r = cmd(&s, "/job 1");
    assert!(
        r.markdown.contains("saves the day's digest in the journal"),
        "{}",
        r.markdown
    );
    let r = cmd(&s, "/job add daily at 5pm : /digest");
    assert!(
        r.is_error && r.markdown.contains("/digest save"),
        "{}",
        r.markdown
    );
}
