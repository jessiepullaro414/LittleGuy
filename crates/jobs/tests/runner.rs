//! Script runner tests. They start real PowerShell (and, if installed,
//! Python) processes in temporary folders that are removed afterwards.
#![cfg(windows)]

mod common;

use common::{now, store, WS};
use littleguy_jobs::runner::{find_python, is_elevated, pid_is_running};
use littleguy_jobs::scripts::{edit_script_body, save_script};
use littleguy_jobs::{
    begin_script_run, due, finish, record_refusal, record_script_result, run_script, spawn_script,
    ApprovedScript, CancelToken, RunConfig, RunError, RunOutcome, ScriptEnd,
};
use littleguy_store::{
    JobActionKind, MissedPolicy, NewJob, NotifyRule, Provenance, ScriptLanguage, ScriptRunStatus,
    Store,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Scripts don't run for an administrator, which is what GitHub's test
/// machines are; `a_script_never_runs_elevated` is the test there.
macro_rules! unless_elevated {
    () => {
        if is_elevated() {
            eprintln!("skipped: running as an administrator");
            return;
        }
    };
}

fn approved(s: &Store, lang: ScriptLanguage, body: &str) -> ApprovedScript {
    let sc = save_script(s, WS, "test", "", lang, body, Provenance::User, None, 1).unwrap();
    s.approve_script(WS, &sc.id, &sc.sha256, 2).unwrap();
    ApprovedScript::load(s, WS, &sc.id).unwrap()
}

fn cfg(dir: &Path) -> RunConfig {
    let mut c = RunConfig::new(dir, vec![dir.to_path_buf()]);
    c.timeout = Duration::from_secs(60);
    c
}

fn ps(s: &Store, body: &str, dir: &Path) -> littleguy_jobs::ScriptOutput {
    let a = approved(s, ScriptLanguage::PowerShell, body);
    run_script(&a, &cfg(dir), &CancelToken::new()).unwrap()
}

/// Wait until none of `pids` is running (up to 10 s).
fn all_gone(pids: &[u32]) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if pids.iter().all(|p| !pid_is_running(*p)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn parse_pids(text: &str) -> Vec<u32> {
    text.split_whitespace()
        .filter_map(|w| w.rsplit('=').next())
        .filter_map(|n| n.trim().parse().ok())
        .collect()
}

/// A script that starts a child PowerShell, which starts a long-running
/// grandchild, prints all three process ids (and writes them to pids.txt),
/// then sleeps.
const TREE: &str = r#"
$inner = 'Start-Sleep -Seconds 600'
$mid = "`$g = Start-Process powershell.exe -ArgumentList '-NoProfile','-NonInteractive','-Command','$inner' -PassThru -WindowStyle Hidden; Set-Content -Path grandchild.txt -Value `$g.Id; Start-Sleep -Seconds 600"
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($mid))
$c = Start-Process powershell.exe -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand',$enc -PassThru -WindowStyle Hidden
for ($i = 0; $i -lt 300 -and -not (Test-Path grandchild.txt); $i++) { Start-Sleep -Milliseconds 100 }
$gc = (Get-Content grandchild.txt -Raw).Trim()
Write-Output "self=$PID child=$($c.Id) grandchild=$gc"
Set-Content -Path pids.txt -Value "self=$PID child=$($c.Id) grandchild=$gc"
Start-Sleep -Seconds 600
"#;

fn wait_for_pids(dir: &Path) -> Vec<u32> {
    let f = dir.join("pids.txt");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if let Ok(t) = std::fs::read_to_string(&f) {
            let p = parse_pids(&t);
            if p.len() == 3 {
                return p;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the script never wrote its process ids");
}

#[test]
fn output_and_exit_codes() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let o = ps(
        &s,
        "Write-Output 'hello'\n[Console]::Error.WriteLine('oops')\nexit 0",
        dir.path(),
    );
    assert_eq!(o.end, ScriptEnd::Exited(0), "{o:?}");
    assert!(o.succeeded());
    assert_eq!(o.stdout.trim(), "hello");
    assert_eq!(o.stderr.trim(), "oops");
    assert!(!o.blocked_by_policy);

    let o = ps(&s, "Write-Output 'partial'\nexit 3", dir.path());
    assert_eq!(o.end, ScriptEnd::Exited(3));
    assert!(!o.succeeded());
    assert!(o.headline().contains("Exit code 3"));
}

#[test]
fn working_folder_arguments_and_environment() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    let a = approved(
        &s,
        ScriptLanguage::PowerShell,
        "Write-Output (Get-Location).Path\nWrite-Output \"args=$($args -join ',')\"\nWrite-Output \"cargo=[$env:CARGO_MANIFEST_DIR]\"\nWrite-Output \"set=[$env:LG_TEST_VALUE]\"\nWrite-Output \"root=[$env:SystemRoot]\"",
    );
    let mut c = RunConfig::new(&sub, vec![dir.path().to_path_buf()]);
    c.args = vec!["one".into(), "two words".into()];
    c.env_set = vec![("LG_TEST_VALUE".into(), "x1".into())];
    let o = run_script(&a, &c, &CancelToken::new()).unwrap();
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(
        PathBuf::from(lines[0]).canonicalize().unwrap(),
        sub.canonicalize().unwrap()
    );
    assert_eq!(lines[1], "args=one,two words");
    // Cargo sets CARGO_MANIFEST_DIR for this test; the script must not see it.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert_eq!(lines[2], "cargo=[]");
    assert_eq!(lines[3], "set=[x1]");
    assert_ne!(lines[4], "root=[]");
}

#[test]
fn working_folder_outside_approved_dirs_is_refused() {
    unless_elevated!();
    let s = store();
    let approved_dir = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let a = approved(&s, ScriptLanguage::PowerShell, "Write-Output hi");
    let c = RunConfig::new(elsewhere.path(), vec![approved_dir.path().to_path_buf()]);
    assert!(matches!(
        run_script(&a, &c, &CancelToken::new()),
        Err(RunError::CwdNotApproved(_))
    ));
    // `..` cannot climb out.
    let sneaky = approved_dir
        .path()
        .join("..")
        .join(elsewhere.path().file_name().unwrap());
    let c = RunConfig::new(&sneaky, vec![approved_dir.path().to_path_buf()]);
    assert!(matches!(
        run_script(&a, &c, &CancelToken::new()),
        Err(RunError::CwdNotApproved(_))
    ));
    let c = RunConfig::new(approved_dir.path(), vec![]);
    assert_eq!(
        run_script(&a, &c, &CancelToken::new()).unwrap_err(),
        RunError::NoApprovedDirs
    );
    let c = RunConfig::new(
        approved_dir.path().join("missing"),
        vec![approved_dir.path().to_path_buf()],
    );
    assert!(matches!(
        run_script(&a, &c, &CancelToken::new()),
        Err(RunError::BadCwd(_))
    ));
}

#[test]
fn output_is_capped_and_drained() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let a = approved(
        &s,
        ScriptLanguage::PowerShell,
        "$line = 'x' * 1000\nfor ($i = 0; $i -lt 300; $i++) { [Console]::Out.WriteLine($line) }\nexit 0",
    );
    let mut c = cfg(dir.path());
    c.max_output_bytes = 4096;
    let o = run_script(&a, &c, &CancelToken::new()).unwrap();
    // 300 KB written, 4 KB kept, and the script still finished.
    assert_eq!(o.end, ScriptEnd::Exited(0));
    assert_eq!(o.stdout.len(), 4096);
    assert!(o.stdout_truncated);
    assert!(!o.stderr_truncated);
}

#[test]
fn timeout_kills_the_whole_tree() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let a = approved(&s, ScriptLanguage::PowerShell, TREE);
    let mut c = cfg(dir.path());
    c.timeout = Duration::from_secs(20);
    let started = Instant::now();
    let o = run_script(&a, &c, &CancelToken::new()).unwrap();
    assert_eq!(o.end, ScriptEnd::TimedOut, "{o:?}");
    assert!(started.elapsed() < Duration::from_secs(40));
    // The ids it printed before it was killed.
    let pids = parse_pids(&o.stdout);
    assert_eq!(pids.len(), 3, "stdout: {} stderr: {}", o.stdout, o.stderr);
    assert!(all_gone(&pids), "still running: {pids:?}");
    assert!(o.headline().contains("time limit"));
}

#[test]
fn cancel_kills_the_whole_tree() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let a = approved(&s, ScriptLanguage::PowerShell, TREE);
    let c = cfg(dir.path());
    let token = CancelToken::new();
    let t2 = token.clone();
    let d = dir.path().to_path_buf();
    let watcher = std::thread::spawn(move || {
        let pids = wait_for_pids(&d);
        t2.cancel();
        pids
    });
    let o = run_script(&a, &c, &token).unwrap();
    let pids = watcher.join().unwrap();
    assert_eq!(o.end, ScriptEnd::Cancelled);
    assert!(o.stdout.contains("grandchild="));
    assert!(all_gone(&pids), "still running: {pids:?}");
}

#[test]
fn dropping_a_running_script_kills_the_tree() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let a = approved(&s, ScriptLanguage::PowerShell, TREE);
    let running = spawn_script(&a, &cfg(dir.path())).unwrap();
    let pids = wait_for_pids(dir.path());
    assert_eq!(pids[0], running.pid());
    assert!(pids.iter().all(|p| pid_is_running(*p)));
    drop(running);
    assert!(all_gone(&pids), "still running: {pids:?}");
}

#[test]
fn leftover_processes_end_with_the_script() {
    unless_elevated!();
    // The script starts a background process and exits at once.
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let o = ps(
        &s,
        "$c = Start-Process powershell.exe -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 600' -PassThru -WindowStyle Hidden\nWrite-Output \"child=$($c.Id)\"\nexit 0",
        dir.path(),
    );
    assert_eq!(o.end, ScriptEnd::Exited(0));
    let pids = parse_pids(&o.stdout);
    assert_eq!(pids.len(), 1);
    assert!(all_gone(&pids));
}

#[test]
fn execution_policy_is_respected_and_reported() {
    unless_elevated!();
    // A Process-scope Restricted policy (as an administrator might set)
    // must stop the script; the runner never passes -ExecutionPolicy.
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let a = approved(&s, ScriptLanguage::PowerShell, "Write-Output 'ran'");
    let mut c = cfg(dir.path());
    c.env_set = vec![("PSExecutionPolicyPreference".into(), "Restricted".into())];
    let o = run_script(&a, &c, &CancelToken::new()).unwrap();
    if o.stdout.contains("ran") {
        eprintln!("skipped: a machine or user policy overrides the process scope here");
        return;
    }
    assert!(o.blocked_by_policy, "{o:?}");
    assert!(o.headline().contains("execution policy"));
}

#[test]
fn unapproved_and_edited_scripts_are_refused() {
    let s = store();
    let sc = save_script(
        &s,
        WS,
        "x",
        "",
        ScriptLanguage::PowerShell,
        "Write-Output hi",
        Provenance::Model,
        None,
        1,
    )
    .unwrap();
    // No token, so no run (run_script only takes an ApprovedScript).
    let e = ApprovedScript::load(&s, WS, &sc.id).unwrap_err();
    assert!(e.message().contains("isn't approved"));
    record_refusal(&s, WS, &sc.id, None, 2).unwrap();
    let runs = s.list_script_runs(WS, &sc.id, 5).unwrap();
    assert_eq!(runs[0].status, ScriptRunStatus::Refused);

    s.approve_script(WS, &sc.id, &sc.sha256, 3).unwrap();
    let token = ApprovedScript::load(&s, WS, &sc.id).unwrap();
    edit_script_body(
        &s,
        WS,
        &sc.id,
        "Write-Output bye",
        Provenance::Model,
        None,
        4,
    )
    .unwrap();
    assert!(ApprovedScript::load(&s, WS, &sc.id).is_err());
    // A token loaded before the edit carries the approved body only.
    assert_eq!(token.body(), "Write-Output hi");
}

#[test]
fn script_job_end_to_end() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let a = approved(
        &s,
        ScriptLanguage::PowerShell,
        "Write-Output 'checked'\nexit 2",
    );
    let job = s
        .create_job(
            WS,
            &NewJob {
                name: "Check".into(),
                schedule_json: littleguy_jobs::parse_schedule(
                    "every day at 5pm",
                    now(),
                    &common::tz(),
                )
                .unwrap()
                .to_json(),
                schedule_text: "every day at 5pm".into(),
                tz: "America/New_York".into(),
                action_kind: JobActionKind::Script,
                action_json: littleguy_jobs::JobAction::Script(a.id().to_owned()).to_json(),
                script_id: Some(a.id().to_owned()),
                tool_scope_json: littleguy_jobs::ToolScope::None.to_json(),
                notify: NotifyRule::Failures,
                missed: MissedPolicy::Coalesce,
                replay_cap: 3,
                source: Provenance::User,
                conversation_id: None,
                approved: true,
                enabled: true,
                next_run_ms: Some(now().as_millisecond()),
            },
            0,
        )
        .unwrap();
    let claimed = due(&s, now()).unwrap();
    let run = &claimed[0];
    let script_id = run.action.script_id().unwrap();
    // On the UI thread: check approval and record the start.
    let token = ApprovedScript::load(&s, &run.workspace_id, script_id).unwrap();
    let srun = begin_script_run(&s, &token, Some(&run.run_id), 10).unwrap();
    // On a worker thread: run it.
    let c = cfg(dir.path());
    let result = std::thread::spawn(move || run_script(&token, &c, &CancelToken::new()))
        .join()
        .unwrap();
    // Back on the UI thread: record and finish.
    let outcome = record_script_result(&s, WS, &srun, &result, 20).unwrap();
    match &outcome {
        RunOutcome::Failed { error } => {
            assert!(error.contains("Exit code 2"), "{error}");
            assert!(error.contains("checked"));
        }
        o => panic!("{o:?}"),
    }
    let f = finish(&s, run, &outcome, now()).unwrap();
    assert_eq!(f.failure_count, 1);
    let sr = s.get_script_run(WS, &srun).unwrap().unwrap();
    assert_eq!(sr.status, ScriptRunStatus::Failed);
    assert_eq!(sr.exit_code, Some(2));
    assert_eq!(sr.job_run_id.as_deref(), Some(run.run_id.as_str()));
    assert!(littleguy_jobs::notification(run, &outcome, false).is_some());
    let _ = job;
}

fn python_or_skip(s: &Store, dir: &Path) -> Option<RunConfig> {
    let py = match find_python(None) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("skipped: {e}");
            return None;
        }
    };
    let mut c = cfg(dir);
    c.python = Some(py);
    let probe = approved(s, ScriptLanguage::Python, "print('ok')");
    match run_script(&probe, &c, &CancelToken::new()) {
        Ok(o) if o.stdout.trim() == "ok" => Some(c),
        other => {
            eprintln!("skipped: Python doesn't run here: {other:?}");
            None
        }
    }
}

#[test]
fn python_scripts() {
    unless_elevated!();
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let Some(mut c) = python_or_skip(&s, dir.path()) else {
        return;
    };
    c.args = vec!["a b".into(), "c".into()];
    let a = approved(
        &s,
        ScriptLanguage::Python,
        "import os, sys\nprint(sys.argv[1:])\nprint('café')\nprint(os.environ.get('CARGO_MANIFEST_DIR'))\nsys.stderr.write('warn\\n')\nsys.exit(4)",
    );
    let o = run_script(&a, &c, &CancelToken::new()).unwrap();
    assert_eq!(o.end, ScriptEnd::Exited(4), "{o:?}");
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert_eq!(lines[0], "['a b', 'c']");
    assert_eq!(lines[1], "café");
    assert_eq!(lines[2], "None");
    assert_eq!(o.stderr.trim(), "warn");

    let slow = approved(&s, ScriptLanguage::Python, "import time\ntime.sleep(60)");
    c.timeout = Duration::from_secs(2);
    let o = run_script(&slow, &c, &CancelToken::new()).unwrap();
    assert_eq!(o.end, ScriptEnd::TimedOut);
}

#[test]
fn missing_python_is_reported() {
    let e = find_python(Some(Path::new(r"C:\definitely\not\python.exe"))).unwrap_err();
    assert!(matches!(e, RunError::InterpreterNotFound(_)));
}

#[test]
fn a_script_never_runs_elevated() {
    if !is_elevated() {
        return;
    }
    let s = store();
    let dir = tempfile::tempdir().unwrap();
    let a = approved(&s, ScriptLanguage::PowerShell, "Write-Output hi");
    let r = run_script(&a, &cfg(dir.path()), &CancelToken::new());
    assert!(matches!(r, Err(RunError::Elevated)));
}
