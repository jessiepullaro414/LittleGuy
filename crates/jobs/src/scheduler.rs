//! The scheduler: no threads, no polling. The app asks [`next_wake`] when
//! to look again, sets one timer, and calls [`due`] when it fires (and on
//! start and on resume from sleep). [`due`] claims the runs that are due;
//! the app runs them and reports each with [`finish`].
//!
//! - Jobs never run while the app is closed. Slots missed while it was
//!   closed or asleep are handled by the job's missed-run policy on the
//!   next [`due`]: coalesce (default) runs once for all of them, skip drops
//!   them unless the latest is on time (within the grace period), replay
//!   runs the most recent ones up to the job's cap.
//! - A job runs only if it is approved; scheduled runs also need it
//!   enabled. Approval is never implied: a pending approval stays pending.
//! - Each slot has at most one run (unique in the store), and claiming a
//!   slot is a compare-and-swap on the job's next slot, so calling [`due`]
//!   twice, or from two connections, never runs a slot twice.
//! - At most [`SchedulerConfig::max_concurrent`] runs at once, and never two
//!   runs of one job at once. Runs over the limit stay queued; call [`due`]
//!   again after each [`finish`].
//! - A failed scheduled run backs off: the next slot is moved to the first
//!   one at least `base * 2^(failures - 1)` (capped) after the failure.
//!   Failed runs are never retried on their own: a job may have changed
//!   things before it failed.

use crate::model::{Builtin, JobAction, Notification, ToolScope};
use crate::schedule::Schedule;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use littleguy_store::{Job, JobRun, JobRunStatus, MissedPolicy, NotifyRule, Store};
use littleguy_work::{Command, Ctx, WorkError};
use std::collections::{HashSet, VecDeque};

/// Scheduler limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerConfig {
    /// Runs claimed at the same time, across all jobs.
    pub max_concurrent: u32,
    /// How late a slot may be and still count as on time (skip policy).
    pub grace_ms: i64,
    /// First backoff after a failure.
    pub backoff_base_ms: i64,
    /// Longest backoff.
    pub backoff_max_ms: i64,
    /// Missed slots counted one by one before the scan jumps to the last
    /// day (the count is then a lower bound).
    pub catchup_scan: u32,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            max_concurrent: 2,
            grace_ms: 2 * 60_000,
            backoff_base_ms: 60_000,
            backoff_max_ms: 6 * 3_600_000,
            catchup_scan: 2000,
        }
    }
}

/// A run the app must carry out now, then report with [`finish`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedRun {
    /// Run id.
    pub run_id: String,
    /// Job id.
    pub job_id: String,
    /// The job's workspace: run it there, and nowhere else.
    pub workspace_id: String,
    /// Job number.
    pub job_seq: i64,
    /// Job name.
    pub job_name: String,
    /// The slot this run stands for.
    pub scheduled_for: Timestamp,
    /// Started by `/job run`.
    pub manual: bool,
    /// Missed slots folded into, or dropped before, this run.
    pub missed: u32,
    /// What to do.
    pub action: JobAction,
    /// Tools a prompt job may use.
    pub tool_scope: ToolScope,
    /// When to notify.
    pub notify: NotifyRule,
    /// The job's time zone (IANA).
    pub tz: String,
    /// "Weekdays at 08:30".
    pub schedule: String,
}

/// How a run ended, as reported by the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// Done; `summary` is what to show (Markdown for prompts and builtins).
    Succeeded {
        /// Result.
        summary: String,
    },
    /// Failed.
    Failed {
        /// What went wrong, for the user.
        error: String,
    },
    /// Stopped at a step that needs the user's approval; nothing after it
    /// ran, and it will not continue on its own.
    Blocked {
        /// What is waiting.
        reason: String,
    },
    /// Stopped by the user.
    Cancelled,
}

impl RunOutcome {
    fn status(&self) -> JobRunStatus {
        match self {
            RunOutcome::Succeeded { .. } => JobRunStatus::Succeeded,
            RunOutcome::Failed { .. } => JobRunStatus::Failed,
            RunOutcome::Blocked { .. } => JobRunStatus::Blocked,
            RunOutcome::Cancelled => JobRunStatus::Cancelled,
        }
    }

    /// The text for the run record and notifications.
    pub fn text(&self) -> &str {
        match self {
            RunOutcome::Succeeded { summary } => summary,
            RunOutcome::Failed { error } => error,
            RunOutcome::Blocked { reason } => reason,
            RunOutcome::Cancelled => "Cancelled.",
        }
    }
}

/// What [`finish`] recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// `false` if the run had already been finished (nothing changed).
    pub recorded: bool,
    /// Consecutive failures of the job now.
    pub failure_count: u32,
    /// The job's next slot now (after any backoff).
    pub next_run: Option<Timestamp>,
}

fn ts(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// The job's schedule and zone, or why they can't be read.
pub fn job_schedule(job: &Job) -> Result<(Schedule, TimeZone), String> {
    let sch = Schedule::from_json(&job.schedule_json)?;
    let tz = TimeZone::get(&job.tz).map_err(|e| format!("unknown time zone {}: {e}", job.tz))?;
    Ok((sch, tz))
}

/// Backoff after `failures` consecutive failures.
pub fn backoff_ms(failures: u32, cfg: &SchedulerConfig) -> i64 {
    if failures == 0 {
        return 0;
    }
    let shift = (failures - 1).min(30);
    cfg.backoff_base_ms
        .saturating_mul(1_i64 << shift)
        .min(cfg.backoff_max_ms)
}

/// Mark runs left `running` by an earlier session as interrupted. Call once
/// at app start, before the first [`due`] (not on resume from sleep).
pub fn recover_interrupted(store: &Store, now: Timestamp) -> Result<usize, WorkError> {
    let now_ms = now.as_millisecond();
    store.atomically(|s| -> Result<usize, WorkError> {
        let mut n = 0;
        for ws in s.list_workspaces()? {
            n += s.interrupt_running_job_runs(&ws.id, now_ms)?;
        }
        if n > 0 {
            tracing::info!(count = n, "job runs interrupted by the last shutdown");
        }
        Ok(n)
    })
}

/// [`due_with`] with the default limits.
pub fn due(store: &Store, now: Timestamp) -> Result<Vec<ClaimedRun>, WorkError> {
    due_with(store, now, &SchedulerConfig::default())
}

/// Turn due slots into runs (applying each job's missed-run policy) and
/// claim as many queued runs as the limits allow, in one transaction.
pub fn due_with(
    store: &Store,
    now: Timestamp,
    cfg: &SchedulerConfig,
) -> Result<Vec<ClaimedRun>, WorkError> {
    let now_ms = now.as_millisecond();
    store.atomically(|s| -> Result<Vec<ClaimedRun>, WorkError> {
        let workspaces = s.list_workspaces()?;
        for ws in &workspaces {
            for job in s.jobs_due(&ws.id, now_ms)? {
                expand(s, &job, now_ms, cfg)?;
            }
        }
        // Claim.
        let mut running = 0u32;
        let mut queued: Vec<JobRun> = Vec::new();
        for ws in &workspaces {
            running += s.count_running_job_runs(&ws.id, None)?;
            queued.extend(s.queued_job_runs(&ws.id)?);
        }
        queued.sort_by_key(|r| (r.scheduled_for, r.created_ms));
        let mut busy: HashSet<String> = HashSet::new();
        let mut claimed = Vec::new();
        for run in queued {
            if running >= cfg.max_concurrent {
                break;
            }
            let ws = run.workspace_id.as_str();
            let Some(job) = s.get_job(ws, &run.job_id)? else {
                continue;
            };
            if !job.is_approved() {
                s.finish_job_run(ws, &run.id, JobRunStatus::Skipped, "Not approved.", now_ms)?;
                continue;
            }
            if !job.enabled && !run.manual {
                s.finish_job_run(
                    ws,
                    &run.id,
                    JobRunStatus::Skipped,
                    "The job is paused.",
                    now_ms,
                )?;
                continue;
            }
            if busy.contains(&job.id) || s.count_running_job_runs(ws, Some(&job.id))? > 0 {
                continue;
            }
            let action = match JobAction::from_json(&job.action_json) {
                Ok(a) => a,
                Err(e) => {
                    tracing::warn!(job = job.seq, error = %e, "job action unreadable");
                    s.finish_job_run(ws, &run.id, JobRunStatus::Failed, &e, now_ms)?;
                    continue;
                }
            };
            let schedule = job_schedule(&job)
                .map(|(sch, tz)| sch.describe(&tz))
                .unwrap_or_else(|_| job.schedule_text.clone());
            if s.start_job_run(ws, &run.id, now_ms)? {
                running += 1;
                busy.insert(job.id.clone());
                claimed.push(ClaimedRun {
                    run_id: run.id,
                    job_id: job.id,
                    workspace_id: job.workspace_id,
                    job_seq: job.seq,
                    job_name: job.name,
                    scheduled_for: ts(run.scheduled_for),
                    manual: run.manual,
                    missed: run.missed,
                    action,
                    tool_scope: ToolScope::from_json(&job.tool_scope_json),
                    notify: job.notify,
                    tz: job.tz,
                    schedule,
                });
            }
        }
        if !claimed.is_empty() {
            tracing::info!(count = claimed.len(), "job runs claimed");
        }
        Ok(claimed)
    })
}

/// Create the runs for a due job's slots and advance its next slot.
fn expand(s: &Store, job: &Job, now_ms: i64, cfg: &SchedulerConfig) -> Result<(), WorkError> {
    let Some(first) = job.next_run_ms else {
        return Ok(());
    };
    let (sch, tz) = match job_schedule(job) {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!(job = job.seq, error = %e, "job schedule unreadable; not run");
            return Ok(());
        }
    };
    let keep = match job.missed {
        MissedPolicy::Replay => usize::try_from(job.replay_cap.max(1)).unwrap_or(1),
        _ => 1,
    };
    let mut recent: VecDeque<i64> = VecDeque::with_capacity(keep + 1);
    let mut count: u32 = 0;
    let mut cur = Some(first);
    while let Some(t) = cur {
        if t > now_ms {
            break;
        }
        count = count.saturating_add(1);
        recent.push_back(t);
        if recent.len() > keep {
            recent.pop_front();
        }
        // After a long gap, jump to the last day instead of walking every
        // slot (the count is then a lower bound).
        let from = if count == cfg.catchup_scan {
            t.max(now_ms - 86_400_000)
        } else {
            t
        };
        cur = sch
            .next_run(ts(from), &tz)
            .map(Timestamp::as_millisecond)
            .filter(|n| *n > t);
    }
    let Some(&latest) = recent.back() else {
        return Ok(());
    };
    if !s.advance_job_slot(&job.workspace_id, &job.id, first, cur, now_ms)? {
        return Ok(()); // another scheduler took it
    }
    let ws = job.workspace_id.as_str();
    let queued = |at: i64, missed: u32| -> Result<(), WorkError> {
        s.insert_job_run(
            ws,
            &job.id,
            at,
            false,
            missed,
            JobRunStatus::Queued,
            "",
            now_ms,
        )?;
        Ok(())
    };
    match job.missed {
        MissedPolicy::Coalesce => queued(latest, count - 1)?,
        MissedPolicy::Skip => {
            if now_ms - latest <= cfg.grace_ms {
                queued(latest, count - 1)?;
            } else {
                s.insert_job_run(
                    ws,
                    &job.id,
                    latest,
                    false,
                    count,
                    JobRunStatus::Skipped,
                    "Missed while the app was closed or asleep.",
                    now_ms,
                )?;
            }
        }
        MissedPolicy::Replay => {
            let n = u32::try_from(recent.len()).unwrap_or(u32::MAX);
            let dropped = count.saturating_sub(n);
            for (i, t) in recent.iter().enumerate() {
                queued(*t, if i == 0 { dropped } else { 0 })?;
            }
        }
    }
    tracing::debug!(job = job.seq, slots = count, "job slots expanded");
    Ok(())
}

/// [`next_wake_with`] with the default limits.
pub fn next_wake(store: &Store, now: Timestamp) -> Result<Option<Timestamp>, WorkError> {
    next_wake_with(store, now, &SchedulerConfig::default())
}

/// When the app should call [`due`] next: `now` if a queued run can be
/// claimed, otherwise the earliest next slot (possibly in the past, after
/// sleep: then call [`due`] at once), or `None` when nothing is scheduled.
pub fn next_wake_with(
    store: &Store,
    now: Timestamp,
    cfg: &SchedulerConfig,
) -> Result<Option<Timestamp>, WorkError> {
    let mut best: Option<i64> = None;
    let mut running = 0u32;
    let mut claimable = false;
    for ws in store.list_workspaces()? {
        running += store.count_running_job_runs(&ws.id, None)?;
        for q in store.queued_job_runs(&ws.id)? {
            if store.count_running_job_runs(&ws.id, Some(&q.job_id))? == 0 {
                claimable = true;
            }
        }
        if let Some(n) = store.next_job_slot_ms(&ws.id)? {
            best = Some(best.map_or(n, |b| b.min(n)));
        }
    }
    if claimable && running < cfg.max_concurrent {
        return Ok(Some(now));
    }
    Ok(best.map(ts))
}

/// [`finish_with`] with the default limits.
pub fn finish(
    store: &Store,
    run: &ClaimedRun,
    outcome: &RunOutcome,
    now: Timestamp,
) -> Result<Finished, WorkError> {
    finish_with(store, run, outcome, now, &SchedulerConfig::default())
}

/// Record how a claimed run ended. A failed scheduled run counts toward the
/// job's backoff; a success resets it; manual runs, blocks and cancels do
/// not change it. Finishing twice changes nothing the second time.
pub fn finish_with(
    store: &Store,
    run: &ClaimedRun,
    outcome: &RunOutcome,
    now: Timestamp,
    cfg: &SchedulerConfig,
) -> Result<Finished, WorkError> {
    let now_ms = now.as_millisecond();
    let ws = run.workspace_id.as_str();
    store.atomically(|s| -> Result<Finished, WorkError> {
        let recorded =
            s.finish_job_run(ws, &run.run_id, outcome.status(), outcome.text(), now_ms)?;
        let Some(job) = s.get_job(ws, &run.job_id)? else {
            return Ok(Finished {
                recorded,
                failure_count: 0,
                next_run: None,
            });
        };
        if !recorded {
            return Ok(Finished {
                recorded,
                failure_count: job.failure_count,
                next_run: job.next_run_ms.map(ts),
            });
        }
        let mut failures = job.failure_count;
        let mut next = job.next_run_ms;
        match outcome {
            RunOutcome::Succeeded { .. } => failures = 0,
            RunOutcome::Failed { .. } if !run.manual => {
                failures = failures.saturating_add(1);
                let until = now_ms.saturating_add(backoff_ms(failures, cfg));
                if let (Some(n), Ok((sch, tz))) = (next, job_schedule(&job)) {
                    if n < until {
                        next = sch
                            .next_run(ts(until - 1), &tz)
                            .map(Timestamp::as_millisecond);
                    }
                }
            }
            _ => {}
        }
        s.set_job_after_run(ws, &job.id, now_ms, failures, next)?;
        Ok(Finished {
            recorded,
            failure_count: failures,
            next_run: next.map(ts),
        })
    })
}

/// Queue a manual run of an approved job (`/job run`). It is claimed by the
/// next [`due`]. Paused jobs may be run by hand; unapproved ones never.
pub fn queue_manual_run(
    store: &Store,
    ws: &str,
    job_id: &str,
    now: Timestamp,
) -> Result<JobRun, WorkError> {
    let job = store
        .get_job(ws, job_id)?
        .ok_or_else(|| WorkError::User("That job doesn't exist here.".into()))?;
    if !job.is_approved() {
        return Err(WorkError::User(format!(
            "Job {} isn't approved, so it can't run. Check it with `/job {}`, then `/job approve {}`.",
            job.seq, job.seq, job.seq
        )));
    }
    let now_ms = now.as_millisecond();
    store
        .insert_job_run(
            ws,
            job_id,
            now_ms,
            true,
            0,
            JobRunStatus::Queued,
            "",
            now_ms,
        )?
        .ok_or_else(|| WorkError::User("That job was just started.".into()))
}

/// Run a built-in job's action now (agenda, report or digest) in the run's
/// workspace and the job's time zone. Not for other actions. A digest made
/// here has no git commits: the app gathers those and calls
/// [`run_builtin_with`].
pub fn run_builtin(store: &Store, run: &ClaimedRun, now: Timestamp) -> RunOutcome {
    run_builtin_with(store, run, now, &[], false)
}

/// [`run_builtin`] with today's commits for a digest (`folders_set`: the
/// app has digest folders).
pub fn run_builtin_with(
    store: &Store,
    run: &ClaimedRun,
    now: Timestamp,
    repos: &[littleguy_work::digest::RepoLog],
    folders_set: bool,
) -> RunOutcome {
    let JobAction::Builtin(b) = &run.action else {
        return RunOutcome::Failed {
            error: "Not a built-in job.".into(),
        };
    };
    let tz = match TimeZone::get(&run.tz) {
        Ok(tz) => tz,
        Err(e) => {
            return RunOutcome::Failed {
                error: format!("Unknown time zone {}: {e}", run.tz),
            }
        }
    };
    let ctx = Ctx {
        workspace_id: &run.workspace_id,
        now,
        tz: &tz,
        export_dir: None,
    };
    let reply = match b {
        Builtin::Agenda => littleguy_work::execute(store, &ctx, &Command::Agenda),
        Builtin::Report(range) => {
            littleguy_work::execute(store, &ctx, &Command::Report(range.clone()))
        }
        Builtin::Digest => littleguy_work::digest::save(store, &ctx, repos, folders_set),
    };
    if reply.is_error {
        RunOutcome::Failed {
            error: reply.markdown,
        }
    } else {
        RunOutcome::Succeeded {
            summary: reply.markdown,
        }
    }
}

/// The user message for a prompt job's model run, or `None` for other
/// actions. It says the run is unattended, so approvals wait for the user.
pub fn prompt_for_model(run: &ClaimedRun) -> Option<String> {
    let JobAction::Prompt(text) = &run.action else {
        return None;
    };
    let missed = if run.missed > 0 {
        format!(
            " It also stands for {} earlier run(s) missed while the app was closed or asleep.",
            run.missed
        )
    } else {
        String::new()
    };
    Some(format!(
        "This is scheduled job {} \"{}\" ({}), running unattended.{missed} \
         Anything that needs the user's approval will wait for them: say what is waiting and \
         stop there; don't retry it another way.\n\nTask:\n{}",
        run.job_seq, run.job_name, run.schedule, text
    ))
}

/// Markdown to plain text, roughly: drops emphasis markers and escapes.
fn plain(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut chars = md.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            '*' | '_' | '`' => {}
            c => out.push(c),
        }
    }
    out
}

fn clip_lines(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() <= max {
        t.to_owned()
    } else {
        let mut s: String = t.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

/// The notification for a finished run, or `None` when the job's rule or
/// quiet mode says to stay silent. Quiet mode only lets critical jobs
/// through. Cancelled runs never notify (the user did it).
pub fn notification(run: &ClaimedRun, outcome: &RunOutcome, quiet: bool) -> Option<Notification> {
    let critical = run.notify == NotifyRule::Critical;
    let show = !matches!(
        (run.notify, outcome),
        (NotifyRule::Never, _)
            | (_, RunOutcome::Cancelled)
            | (NotifyRule::Failures, RunOutcome::Succeeded { .. })
    );
    if !show || (quiet && !critical) {
        return None;
    }
    let title = match outcome {
        RunOutcome::Failed { .. } => format!("{} failed", run.job_name),
        RunOutcome::Blocked { .. } => format!("{} needs you", run.job_name),
        _ => run.job_name.clone(),
    };
    let mut body = clip_lines(&plain(outcome.text()), 240);
    if run.missed > 0 {
        body.push_str(&format!(" ({} missed run(s) folded in.)", run.missed));
    }
    Some(Notification {
        title: clip_lines(&title, 80),
        body,
        critical,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let c = SchedulerConfig::default();
        assert_eq!(backoff_ms(0, &c), 0);
        assert_eq!(backoff_ms(1, &c), 60_000);
        assert_eq!(backoff_ms(2, &c), 120_000);
        assert_eq!(backoff_ms(4, &c), 480_000);
        assert_eq!(backoff_ms(40, &c), c.backoff_max_ms);
    }

    #[test]
    fn plain_text() {
        assert_eq!(plain("**Today**\n\n- \\#3 _x_"), "Today\n\n- #3 x");
    }
}
