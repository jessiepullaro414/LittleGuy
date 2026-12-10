# ADR 0007: Scheduler and scripts

Date: 2026-12-09. Status: accepted.

## Context

Phase 6 adds recurring jobs, notifications, a PowerShell/Python runner and a
reviewed script library. The plan requires: jobs only while the app is open,
a missed-run policy (default coalesce), bounded concurrency, backoff,
deduplication, quiet mode, and that pending approvals never turn into
execution. Scripts must be cleaned up completely, run under policy rather
than around it, and must not be described as sandboxed.

## Decisions

### A library, driven by the app

`crates/jobs` owns no thread and no timer. The desktop calls
`due(store, now)` and `finish(...)`, and arms one timer for
`next_wake(store, now)`. Resume from sleep and job edits just call `due`
again. Time is always passed in, so sleep/resume, DST and backoff are
tested with fixed clocks.

### Claims are atomic and unique

`due` runs in one store transaction. A job's `next_run_ms` advances with a
compare-and-swap, so a slot is expanded once even with two connections, and
`job_runs` has `UNIQUE(job_id, scheduled_for)` as a second guard. Runs are
queued first and claimed second, up to `max_concurrent` (2) overall and one
per job. A run's state moves queued → running → final, and finishing twice
changes nothing.

### Missed runs

Coalesce (default) gives one run for the latest slot, with the missed count.
Skip runs a slot only within a 2-minute grace. Replay runs the last `cap`
slots (1-24). The count stops at 2000 slots, then jumps to the last day, so
long absences stay cheap.

### Failures postpone, never retry

A failed scheduled run increases `failure_count`, and the next run moves to
the first real slot at least `1 min * 2^(n-1)` (max 6 h) away. There are no
automatic retries, because jobs have side effects (a model prompt, a script).
Blocked runs (waiting for the user), cancelled runs and manual runs don't
count. A failed one-off is not retried. Runs left `running` by a crash
become `interrupted` at the next start and are not rerun.

### Approval is structural

- A model-made job is stored disabled, unapproved and with no next run. The
  database refuses `enabled = 1` without `approved_ms`, and `due` skips
  any queued run of an unapproved job.
- Scripts start unapproved, even the user's own, because a script added in
  chat is text the user may not have read. `approved_sha256` must equal
  `sha256` (CHECK), and every body change clears it.
- The runner takes only an `ApprovedScript` (private fields; built by
  re-hashing the stored body), so an unapproved body can't reach it.
- Model tools can propose and list, never approve, enable, run or delete.

### Schedules

Natural language is parsed into a tagged JSON `Schedule` (weekly days ×
times, monthly day 1-28, elapsed interval, interval within a daily window,
once). Anything ambiguous is refused, in the same style as `when.rs`.
`H:MM` without am/pm is 24-hour, and 1:00-6:59 is refused, so
"weekdays at 8:30" works but "at 2:30" is not silently 02:30. Wall-clock
times use jiff's compatible disambiguation: a gap time moves forward by the
gap, and a fold time runs at its first occurrence. Elapsed intervals are
exact durations. The time zone is stored per job and fixed at creation.

### Runner

- `powershell.exe -NoLogo -NoProfile -NonInteractive -File`, and never
  `-ExecutionPolicy`. A policy block is detected from stderr and reported.
- Python is run with `-I -X utf8`, via an explicit path, `py.exe` or
  `python.exe`.
- Explicit argv only. The working folder must be inside an approved folder
  list (default since 2026-12-10: Little Guy's own `scripts` folder, since
  the folder only sets where a script starts and is not a sandbox). The environment is cleared and then filled from an
  allowlist. `CREATE_NO_WINDOW`.
- Refused when the app is elevated, so a script never inherits admin rights.
- The process is started suspended, assigned to a Job Object
  (`KILL_ON_JOB_CLOSE`), then resumed. Timeout, cancel, drop and a normal
  exit all terminate the job, so leftover background processes end with the
  script.
- Each stream is capped at 64 KB and read to the end on its own thread.
- Scripts are documented as **not sandboxed**. A real sandbox (AppContainer,
  a restricted token, Windows Sandbox) would break most useful scripts and
  is out of scope.

### Counters

`counters.kind` gained `job` and `script`. SQLite can't alter a CHECK, so
0004 rebuilds `counters`. A later migration that rebuilds it must keep every
kind.

## Consequences

- Nothing runs while the app is closed. A user who wants overnight jobs
  needs a separately authorized service, which is not planned.
- PowerShell 5.1 output in non-ASCII code pages may decode imperfectly
  unless the script sets UTF-8 output.
- The desktop must add handling for `Action::RunJob`, `Action::RunScript`
  and `Action::JobsChanged`, a timer, resume handling, tray notifications
  and the approval flow for blocked runs.
