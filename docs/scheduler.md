# Scheduled jobs (phase 6)

A job is something Little Guy does on a schedule: show the agenda every
weekday morning, draft last week's report on Friday afternoon, ask the model
to check open pull requests every two hours, or run a reviewed script on the
1st of the month.

Jobs run **only while Little Guy is open**. Nothing is installed in Task
Scheduler or as a service. Slots missed while the app was closed, or the PC
was asleep, are handled by the job's missed-run policy when the app is back.

Code: `crates/jobs` (`littleguy-jobs`) over `crates/store`. Like the rest of
the productivity code, it never reads the clock itself: `now` and a time zone
are passed in, so every rule is tested with a fixed clock.

## Commands

| Command | Does |
|---|---|
| `/job add <schedule> : <action>` | Add a job. The action is `/agenda`, `/report [range]`, `/digest save` (today's digest into the journal, with the git commits from the `[digest]` folders), `/script <n>`, or any other text, which becomes a prompt for the model. |
| `/jobs` | List jobs with their schedule, next run and state (paused, needs approval). |
| `/job <n>` | Details: schedule, action, tools, notifications, missed-run policy, who made it, recent runs. |
| `/job run <n>` | Run now, once. The schedule is not changed. Works on a paused job, never on an unapproved one. |
| `/job pause <n>` · `/job resume <n>` | Stop or restart scheduled runs. |
| `/job approve <n>` | Approve and enable a job the model proposed. |
| `/job rename <n> <name>` · `/job when <n> <schedule>` | Rename, or give it a new schedule. |
| `/job notify <n> always\|failures\|never\|critical` | When to notify. `critical` also shows in quiet mode. |
| `/job missed <n> coalesce\|skip\|replay [cap]` | What to do with slots missed while closed or asleep. |
| `/job delete <n>` | Delete the job and its run history. User only. |

The colon in `/job add` separates schedule and action; a colon between
digits (`8:30`) belongs to the time. Jobs you add are approved and enabled
at once. A prompt job gets **read-only tools** by default.

## Schedules

Written in plain English and stored as structured data (`Schedule` in
`crates/jobs/src/schedule.rs`) with the workspace's time zone, fixed when
the job is made.

| You write | Stored as | Shown as |
|---|---|---|
| every day at 5pm | weekly, all days, 17:00 | Every day at 17:00 |
| every weekday at 8:30 | weekly, Mon-Fri, 08:30 | Weekdays at 08:30 |
| every monday and thursday at 9am | weekly, Mon+Thu, 09:00 | Every Mon and Thu at 09:00 |
| every mon, wed and fri at 9am and 5pm | weekly, 3 days, 2 times | Every Mon, Wed and Fri at 09:00 and 17:00 |
| every 2 hours | every 120 min from now | Every 2 hours |
| every 30 minutes on weekdays between 9am and 5pm | every 30 min in a daily window | Every 30 min on weekdays, 09:00-17:00 |
| on the 1st of every month at 9am | monthly, day 1, 09:00 | Monthly on the 1st at 09:00 |
| tomorrow at 9am · dec 12 at 3pm · fri 3pm · in 2 hours | once | Once, Sat 12 Dec 2026 15:00 |

Rules, chosen so the app never guesses:

- `8:30`, `17:15` without am/pm are 24-hour times. `1:00` to `6:59` without
  am/pm are refused ("2:30 in the afternoon is 2:30pm or 14:30"). A bare hour
  (`at 5`) is refused. `midnight` is 00:00, `noon` is 12:00.
- Intervals are 5 minutes to 24 hours. "every 2 hours" counts from the
  minute it was added. Windows include both ends ("between 9am and 5pm"
  runs at 17:00 too) and may not wrap past midnight.
- Monthly days stop at 28; the 29th to 31st and "last day" are refused
  rather than silently moved.
- "every 2 days", "every other day", "every year", a missing time, a time
  that has passed, and day/month dates like `3/4` are refused with a
  message that says what would work.

### Daylight saving time

Wall-clock schedules ("at 9am", "between 9am and 5pm") follow the local
clock. On the spring-forward day a time inside the gap (02:30 in most of
the US) runs once, at the same offset after the gap (03:30). On the
fall-back day a time in the repeated hour runs once, the first time. Elapsed
intervals ("every 2 hours" with no window) are exact durations and ignore
the clock change. A one-off time that doesn't exist, or that happens twice,
is refused.

## Missed runs

Each job has a missed-run policy, applied when the app starts or wakes up
and finds slots in the past:

- **coalesce** (default): one run for the latest missed slot. The run knows
  how many were missed and says so in the notification and in the model's
  prompt.
- **skip**: run only if the latest slot is at most 2 minutes late; otherwise
  record it as skipped.
- **replay** with a cap (1-24, default 3): run the most recent `cap` missed
  slots, one after another, oldest first. Older ones are dropped and counted.

After a very long absence the slot count stops at 2000 (then the scan jumps
to the last day), so a month away with a 5-minute job is still one quick
step.

## Safety rules

- Jobs never run while the app is closed.
- **Unapproved jobs never run.** Jobs the model proposes (`job_propose`)
  are stored disabled and unapproved, with no next run, until the user runs
  `/job approve <n>`. The database itself refuses an enabled, unapproved
  job.
- A pending approval never turns into execution. When a run needs the user
  (a tool call waiting for approval, an unapproved script), it ends as
  **blocked**, the user is told, and nothing retries it.
- A failed run is not retried. Failures postpone the next scheduled run
  (backoff: 1 min, 2, 4, ... up to 6 h, rounded up to the next real slot);
  one success resets it. Manual runs, blocked and cancelled runs don't count.
- Runs interrupted by the app closing are marked **interrupted** at the next
  start and are not run again.
- At most 2 runs at a time across all jobs, and one at a time per job. Every
  slot can be claimed once: claims are atomic, and the store has a unique
  `(job, slot)` key, so two calls (or two connections) never run a slot twice.

## Notifications and quiet mode

A finished run may produce a `Notification { title, body, critical }`. The
job's rule decides (`always`, `failures`, `never`, `critical`). Quiet mode
drops everything except `critical` jobs. Cancelled runs (the user's own
doing) never notify.

## How the app drives it (no threads, no polling)

The library owns no thread and no timer. The desktop:

1. At start: `recover_interrupted(store, now)`, then `due(store, now)`.
2. Runs what `due` returned, then `finish(store, &run, &outcome, now)` for
   each, then calls `due` again (replays and queued manual runs wait for a
   free slot).
3. Sets one timer for `next_wake(store, now)`: the earliest next run, or
   `now` when queued runs are waiting for capacity, or none.
4. Calls `due` when the timer fires, on resume from sleep
   (`WM_POWERBROADCAST`/`PBT_APMRESUMEAUTOMATIC`), after a clock or time
   zone change, and after any command that returns `Action::JobsChanged`,
   then re-arms the timer.

Each `ClaimedRun` says what to do:

- `JobAction::Builtin`: `run_builtin(store, &run, now)` gives the outcome
  (agenda or report text, computed locally).
- `JobAction::Prompt`: `prompt_for_model(&run)` gives the full prompt (it
  tells the model it runs unattended and must stop at anything that needs
  approval). Send it with the tools allowed by `run.tool_scope`.
- `JobAction::Script(id)`: see [scripts.md](scripts.md).

## Model tools

| Tool | Does |
|---|---|
| `job_propose` | Stores a job, **disabled and unapproved**, made by the model. Read-only or no tools; never critical. |
| `script_propose` | Stores a script, **unapproved**; may replace only a script the model wrote itself (the approval is cleared). |
| `jobs_list` · `scripts_list` | Read the current workspace's jobs and scripts. |

There is no tool to approve, enable, run or delete anything.

## Storage

Migration `0004_jobs.sql`: `jobs`, `job_runs` (unique per job and slot),
`scripts`, `script_runs`. STRICT tables, every row tied to a workspace,
triggers that refuse cross-workspace links and workspace changes, integer
milliseconds. Short numbers (`/job 3`, `/script 2`) come from `counters`
and are never reused.
