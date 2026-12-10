//! Store API for scheduled jobs, their runs, the script library and script
//! runs (phase 6, migration 0004).
//!
//! This layer stores and checks; it does not interpret schedules, run
//! anything or hash bodies. `littleguy-jobs` owns those rules and is the
//! only intended caller. What the schema guarantees on its own:
//! - a job is enabled only after it is approved;
//! - a script's approval names the exact body (`approved_sha256 = sha256`),
//!   and every body change here clears it;
//! - a job slot (`job_id`, `scheduled_for`) has at most one run;
//! - nothing links across workspaces.
//!
//! Scheduler methods are per workspace like everything else; the scheduler
//! walks the workspaces itself.

use crate::error::{Result, StoreError};
use crate::model::invalid;
use crate::Store;
use rusqlite::{params, OptionalExtension, Row};

macro_rules! jobs_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $($(#[$vmeta:meta])* $variant:ident => $s:literal),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            /// Every value, in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The stored spelling.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $s),+
                }
            }

            /// Parse the stored spelling (exact, lowercase).
            pub fn parse(s: &str) -> Option<Self> {
                match s {
                    $($s => Some($name::$variant),)+
                    _ => None,
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl rusqlite::types::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(
                v: rusqlite::types::ValueRef<'_>,
            ) -> rusqlite::types::FromSqlResult<Self> {
                let s = v.as_str()?;
                $name::parse(s).ok_or_else(|| {
                    rusqlite::types::FromSqlError::Other(
                        format!("bad {} value", stringify!($name)).into(),
                    )
                })
            }
        }
    };
}

jobs_enum! {
    /// Who wrote a job or a script body.
    Provenance {
        /// The user, by command.
        User => "user",
        /// The model, through a tool (starts unapproved).
        Model => "model",
    }
}

jobs_enum! {
    /// What a job does; the details are in [`Job::action_json`].
    JobActionKind {
        /// Send a prompt to the model.
        Prompt => "prompt",
        /// A built-in computed locally (agenda, report).
        Builtin => "builtin",
        /// Run a script from the library.
        Script => "script",
    }
}

jobs_enum! {
    /// When a finished run notifies.
    NotifyRule {
        /// Every finished run (default).
        Always => "always",
        /// Only failed or blocked runs.
        Failures => "failures",
        /// Never; runs are still recorded.
        Never => "never",
        /// Every finished run, and it shows even in quiet mode.
        Critical => "critical",
    }
}

jobs_enum! {
    /// What happens to slots missed while the app was closed or asleep.
    MissedPolicy {
        /// One run stands for all missed slots (default).
        Coalesce => "coalesce",
        /// Missed slots are dropped; only an on-time slot runs.
        Skip => "skip",
        /// The most recent missed slots run, up to `replay_cap`.
        Replay => "replay",
    }
}

jobs_enum! {
    /// State of one job run.
    JobRunStatus {
        /// Created, waiting for a free slot.
        Queued => "queued",
        /// Claimed by the app.
        Running => "running",
        /// Finished well.
        Succeeded => "succeeded",
        /// Finished with an error.
        Failed => "failed",
        /// Stopped at something that needs the user's approval; nothing
        /// after that point ran.
        Blocked => "blocked",
        /// Stopped by the user.
        Cancelled => "cancelled",
        /// Not run (missed under the skip policy, or the job was paused).
        Skipped => "skipped",
        /// The app ended while it was running.
        Interrupted => "interrupted",
    }
}

impl JobRunStatus {
    /// A final state.
    pub fn is_final(self) -> bool {
        !matches!(self, JobRunStatus::Queued | JobRunStatus::Running)
    }
}

jobs_enum! {
    /// Script language.
    ScriptLanguage {
        /// Windows PowerShell (`powershell.exe`).
        PowerShell => "powershell",
        /// Python 3.
        Python => "python",
    }
}

jobs_enum! {
    /// State of one script run.
    ScriptRunStatus {
        /// Started.
        Running => "running",
        /// Exit code 0.
        Succeeded => "succeeded",
        /// Non-zero exit, or it could not start.
        Failed => "failed",
        /// Killed at its time limit.
        TimedOut => "timed_out",
        /// Killed by the user.
        Cancelled => "cancelled",
        /// Not started: not approved, changed since approval, or refused
        /// by policy.
        Refused => "refused",
    }
}

/// Longest stored job-run summary, in characters.
pub const MAX_RUN_SUMMARY_CHARS: usize = 2000;
/// Longest stored stdout or stderr of a script run, in characters.
pub const MAX_STORED_OUTPUT_CHARS: usize = 8192;
/// Longest script body, in bytes.
pub const MAX_SCRIPT_BODY_BYTES: usize = 64 * 1024;

/// A new job. `littleguy-jobs` builds and validates the JSON fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewJob {
    /// Display name.
    pub name: String,
    /// Structured schedule (JSON).
    pub schedule_json: String,
    /// The words the schedule was made from.
    pub schedule_text: String,
    /// IANA time zone of the schedule's local times.
    pub tz: String,
    /// Action kind.
    pub action_kind: JobActionKind,
    /// Action details (JSON).
    pub action_json: String,
    /// Script for a script action (same workspace).
    pub script_id: Option<String>,
    /// Tool scope (JSON).
    pub tool_scope_json: String,
    /// Notification rule.
    pub notify: NotifyRule,
    /// Missed-run policy.
    pub missed: MissedPolicy,
    /// Cap for [`MissedPolicy::Replay`], 1 to 24.
    pub replay_cap: u32,
    /// Who created it. A model-created job is always stored unapproved and
    /// disabled, whatever `approved` and `enabled` say.
    pub source: Provenance,
    /// Conversation it came from (same workspace), if any.
    pub conversation_id: Option<String>,
    /// Approve it now (user-created jobs only).
    pub approved: bool,
    /// Enable it now (requires approval).
    pub enabled: bool,
    /// First slot, if any.
    pub next_run_ms: Option<i64>,
}

/// A stored job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Id.
    pub id: String,
    /// Owning workspace.
    pub workspace_id: String,
    /// Per-workspace number.
    pub seq: i64,
    /// Display name.
    pub name: String,
    /// Structured schedule (JSON).
    pub schedule_json: String,
    /// The words the schedule was made from.
    pub schedule_text: String,
    /// IANA time zone.
    pub tz: String,
    /// Action kind.
    pub action_kind: JobActionKind,
    /// Action details (JSON).
    pub action_json: String,
    /// Script for a script action.
    pub script_id: Option<String>,
    /// Tool scope (JSON).
    pub tool_scope_json: String,
    /// Notification rule.
    pub notify: NotifyRule,
    /// Enabled (only ever true when approved).
    pub enabled: bool,
    /// When the user approved it; `None` = not approved.
    pub approved_ms: Option<i64>,
    /// Who created it.
    pub source: Provenance,
    /// Conversation it came from.
    pub conversation_id: Option<String>,
    /// Missed-run policy.
    pub missed: MissedPolicy,
    /// Cap for replay.
    pub replay_cap: u32,
    /// Next slot; `None` = nothing scheduled.
    pub next_run_ms: Option<i64>,
    /// Last time a run finished.
    pub last_run_ms: Option<i64>,
    /// Consecutive failed scheduled runs.
    pub failure_count: u32,
    /// Created.
    pub created_ms: i64,
    /// Last changed.
    pub updated_ms: i64,
}

impl Job {
    /// Approved by the user.
    pub fn is_approved(&self) -> bool {
        self.approved_ms.is_some()
    }
}

/// Changes the user may make to a job. `None` leaves a field alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobPatch {
    /// New name.
    pub name: Option<String>,
    /// New notification rule.
    pub notify: Option<NotifyRule>,
    /// New missed-run policy and replay cap.
    pub missed: Option<(MissedPolicy, u32)>,
    /// New schedule: (JSON, words, tz, next slot).
    pub schedule: Option<(String, String, String, Option<i64>)>,
}

/// One run of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRun {
    /// Id.
    pub id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Job.
    pub job_id: String,
    /// The slot it stands for.
    pub scheduled_for: i64,
    /// Started by the user (`/job run`).
    pub manual: bool,
    /// Missed slots folded into or dropped before this run.
    pub missed: u32,
    /// State.
    pub status: JobRunStatus,
    /// Created.
    pub created_ms: i64,
    /// Claimed.
    pub started_ms: Option<i64>,
    /// Finished.
    pub finished_ms: Option<i64>,
    /// Capped summary of the result.
    pub summary: String,
}

/// A new script. `sha256` is the lowercase hex SHA-256 of `body`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewScript {
    /// Display name.
    pub name: String,
    /// What it is for.
    pub description: String,
    /// Language.
    pub language: ScriptLanguage,
    /// Source code.
    pub body: String,
    /// SHA-256 of `body` (hex).
    pub sha256: String,
    /// Who wrote it.
    pub source: Provenance,
    /// Conversation it came from (same workspace), if any.
    pub conversation_id: Option<String>,
}

/// A stored script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// Id.
    pub id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Per-workspace number (shown as `Sn`).
    pub seq: i64,
    /// Display name.
    pub name: String,
    /// What it is for.
    pub description: String,
    /// Language.
    pub language: ScriptLanguage,
    /// Source code.
    pub body: String,
    /// SHA-256 of `body` as stored.
    pub sha256: String,
    /// Who wrote this version.
    pub source: Provenance,
    /// Conversation it came from.
    pub conversation_id: Option<String>,
    /// The approved body's hash; `None` = not approved.
    pub approved_sha256: Option<String>,
    /// When it was approved.
    pub approved_ms: Option<i64>,
    /// Created.
    pub created_ms: i64,
    /// Last changed.
    pub updated_ms: i64,
}

impl Script {
    /// Approved, for the body as stored. (The runner also re-hashes.)
    pub fn is_approved(&self) -> bool {
        self.approved_sha256.as_deref() == Some(self.sha256.as_str())
    }
}

/// One run of a script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptRun {
    /// Id.
    pub id: String,
    /// Workspace.
    pub workspace_id: String,
    /// Script.
    pub script_id: String,
    /// Job run that started it, if any.
    pub job_run_id: Option<String>,
    /// Hash of the body that ran.
    pub sha256: String,
    /// State.
    pub status: ScriptRunStatus,
    /// Process exit code.
    pub exit_code: Option<i64>,
    /// Started.
    pub started_ms: i64,
    /// Finished.
    pub finished_ms: Option<i64>,
    /// Capped stdout.
    pub stdout: String,
    /// Capped stderr.
    pub stderr: String,
}

const JOB_COLS: &str = "id, workspace_id, seq, name, schedule, schedule_text, tz, action_kind, \
     action, script_id, tool_scope, notify, enabled, approved_ms, source, conversation_id, \
     missed_policy, replay_cap, next_run_ms, last_run_ms, failure_count, created_ms, updated_ms";

fn job_row(r: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        seq: r.get(2)?,
        name: r.get(3)?,
        schedule_json: r.get(4)?,
        schedule_text: r.get(5)?,
        tz: r.get(6)?,
        action_kind: r.get(7)?,
        action_json: r.get(8)?,
        script_id: r.get(9)?,
        tool_scope_json: r.get(10)?,
        notify: r.get(11)?,
        enabled: r.get::<_, i64>(12)? != 0,
        approved_ms: r.get(13)?,
        source: r.get(14)?,
        conversation_id: r.get(15)?,
        missed: r.get(16)?,
        replay_cap: u32::try_from(r.get::<_, i64>(17)?).unwrap_or(1),
        next_run_ms: r.get(18)?,
        last_run_ms: r.get(19)?,
        failure_count: u32::try_from(r.get::<_, i64>(20)?).unwrap_or(u32::MAX),
        created_ms: r.get(21)?,
        updated_ms: r.get(22)?,
    })
}

const RUN_COLS: &str = "id, workspace_id, job_id, scheduled_for, manual, missed, status, \
     created_ms, started_ms, finished_ms, summary";

fn run_row(r: &Row<'_>) -> rusqlite::Result<JobRun> {
    Ok(JobRun {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        job_id: r.get(2)?,
        scheduled_for: r.get(3)?,
        manual: r.get::<_, i64>(4)? != 0,
        missed: u32::try_from(r.get::<_, i64>(5)?).unwrap_or(u32::MAX),
        status: r.get(6)?,
        created_ms: r.get(7)?,
        started_ms: r.get(8)?,
        finished_ms: r.get(9)?,
        summary: r.get(10)?,
    })
}

const SCRIPT_COLS: &str = "id, workspace_id, seq, name, description, language, body, sha256, \
     source, conversation_id, approved_sha256, approved_ms, created_ms, updated_ms";

fn script_row(r: &Row<'_>) -> rusqlite::Result<Script> {
    Ok(Script {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        seq: r.get(2)?,
        name: r.get(3)?,
        description: r.get(4)?,
        language: r.get(5)?,
        body: r.get(6)?,
        sha256: r.get(7)?,
        source: r.get(8)?,
        conversation_id: r.get(9)?,
        approved_sha256: r.get(10)?,
        approved_ms: r.get(11)?,
        created_ms: r.get(12)?,
        updated_ms: r.get(13)?,
    })
}

const SRUN_COLS: &str = "id, workspace_id, script_id, job_run_id, sha256, status, exit_code, \
     started_ms, finished_ms, stdout, stderr";

fn srun_row(r: &Row<'_>) -> rusqlite::Result<ScriptRun> {
    Ok(ScriptRun {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        script_id: r.get(2)?,
        job_run_id: r.get(3)?,
        sha256: r.get(4)?,
        status: r.get(5)?,
        exit_code: r.get(6)?,
        started_ms: r.get(7)?,
        finished_ms: r.get(8)?,
        stdout: r.get(9)?,
        stderr: r.get(10)?,
    })
}

/// First `max` characters of `s`, marking a cut with an ellipsis.
pub(crate) fn cap_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn check_name(name: &str, what: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(invalid(format!("a {what} needs a name")));
    }
    if n.chars().count() > 100 {
        return Err(invalid(format!(
            "that {what} name is too long (100 characters at most)"
        )));
    }
    Ok(n.to_owned())
}

fn check_sha(sha: &str) -> Result<()> {
    if sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(invalid("a script hash must be 64 lowercase hex characters"))
    }
}

fn check_body(body: &str) -> Result<()> {
    if body.trim().is_empty() {
        return Err(invalid("a script needs a body"));
    }
    if body.len() > MAX_SCRIPT_BODY_BYTES {
        return Err(invalid(format!(
            "that script is too long ({} KB at most)",
            MAX_SCRIPT_BODY_BYTES / 1024
        )));
    }
    Ok(())
}

fn check_replay_cap(cap: u32) -> Result<i64> {
    if (1..=24).contains(&cap) {
        Ok(i64::from(cap))
    } else {
        Err(invalid("the replay cap is 1 to 24 runs"))
    }
}

impl Store {
    // ---- jobs ----

    /// Create a job with the next job number of its workspace. A job from
    /// the model is stored unapproved and disabled regardless of `new`.
    pub fn create_job(&self, workspace_id: &str, new: &NewJob, now_ms: i64) -> Result<Job> {
        let name = check_name(&new.name, "job")?;
        let cap = check_replay_cap(new.replay_cap)?;
        let approved = new.approved && new.source == Provenance::User;
        let enabled = new.enabled && approved;
        if (new.action_kind == JobActionKind::Script) != new.script_id.is_some() {
            return Err(invalid("a script job names exactly one script"));
        }
        if let Some(sid) = &new.script_id {
            if self.get_script(workspace_id, sid)?.is_none() {
                return Err(StoreError::NotFound("script"));
            }
        }
        let job = self.atomically(|s| -> Result<Job> {
            let id = s.new_id()?;
            let seq = s.next_seq(workspace_id, "job")?;
            s.conn().execute(
                &format!(
                    "INSERT INTO jobs ({JOB_COLS}) VALUES
                     (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                      ?17, ?18, ?19, NULL, 0, ?20, ?20)"
                ),
                params![
                    id,
                    workspace_id,
                    seq,
                    name,
                    new.schedule_json,
                    new.schedule_text,
                    new.tz,
                    new.action_kind,
                    new.action_json,
                    new.script_id,
                    new.tool_scope_json,
                    new.notify,
                    i64::from(enabled),
                    approved.then_some(now_ms),
                    new.source,
                    new.conversation_id,
                    new.missed,
                    cap,
                    new.next_run_ms,
                    now_ms,
                ],
            )?;
            s.get_job(workspace_id, &id)?
                .ok_or(StoreError::NotFound("job"))
        })?;
        tracing::debug!(workspace = workspace_id, seq = job.seq, "job created");
        Ok(job)
    }

    /// One job by id, within a workspace.
    pub fn get_job(&self, workspace_id: &str, id: &str) -> Result<Option<Job>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {JOB_COLS} FROM jobs WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                job_row,
            )
            .optional()?)
    }

    /// One job by its number.
    pub fn get_job_by_seq(&self, workspace_id: &str, seq: i64) -> Result<Option<Job>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {JOB_COLS} FROM jobs WHERE workspace_id = ?1 AND seq = ?2"),
                params![workspace_id, seq],
                job_row,
            )
            .optional()?)
    }

    /// All jobs of a workspace, by number.
    pub fn list_jobs(&self, workspace_id: &str) -> Result<Vec<Job>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {JOB_COLS} FROM jobs WHERE workspace_id = ?1 ORDER BY seq"
        ))?;
        let rows = stmt.query_map([workspace_id], job_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Apply a user's patch (name, notification, missed policy, schedule).
    /// Approval and enabled state are unchanged.
    pub fn update_job(
        &self,
        workspace_id: &str,
        id: &str,
        patch: &JobPatch,
        now_ms: i64,
    ) -> Result<Job> {
        self.atomically(|s| -> Result<Job> {
            let mut j = s
                .get_job(workspace_id, id)?
                .ok_or(StoreError::NotFound("job"))?;
            if let Some(n) = &patch.name {
                j.name = check_name(n, "job")?;
            }
            if let Some(n) = patch.notify {
                j.notify = n;
            }
            if let Some((p, cap)) = patch.missed {
                check_replay_cap(cap)?;
                j.missed = p;
                j.replay_cap = cap;
            }
            if let Some((json, text, tz, next)) = &patch.schedule {
                j.schedule_json.clone_from(json);
                j.schedule_text.clone_from(text);
                j.tz.clone_from(tz);
                j.next_run_ms = *next;
            }
            s.conn().execute(
                "UPDATE jobs SET name = ?3, notify = ?4, missed_policy = ?5, replay_cap = ?6,
                     schedule = ?7, schedule_text = ?8, tz = ?9, next_run_ms = ?10,
                     updated_ms = ?11
                 WHERE workspace_id = ?1 AND id = ?2",
                params![
                    workspace_id,
                    id,
                    j.name,
                    j.notify,
                    j.missed,
                    i64::from(j.replay_cap),
                    j.schedule_json,
                    j.schedule_text,
                    j.tz,
                    j.next_run_ms,
                    now_ms
                ],
            )?;
            s.get_job(workspace_id, id)?
                .ok_or(StoreError::NotFound("job"))
        })
    }

    /// The user approves a job: it is enabled with `next_run_ms` as its
    /// next slot. Call only from a user action, never from a model tool.
    pub fn approve_job(
        &self,
        workspace_id: &str,
        id: &str,
        next_run_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<Job> {
        let n = self.conn().execute(
            "UPDATE jobs SET approved_ms = ?3, enabled = 1, next_run_ms = ?4,
                 failure_count = 0, updated_ms = ?3
             WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id, now_ms, next_run_ms],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("job"));
        }
        self.get_job(workspace_id, id)?
            .ok_or(StoreError::NotFound("job"))
    }

    /// Pause (`enabled = false`) or resume a job. Resuming sets the next
    /// slot and clears the failure count; an unapproved job cannot be
    /// resumed.
    pub fn set_job_enabled(
        &self,
        workspace_id: &str,
        id: &str,
        enabled: bool,
        next_run_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<Job> {
        let j = self
            .get_job(workspace_id, id)?
            .ok_or(StoreError::NotFound("job"))?;
        if enabled && !j.is_approved() {
            return Err(invalid("that job isn't approved yet"));
        }
        if enabled {
            self.conn().execute(
                "UPDATE jobs SET enabled = 1, next_run_ms = ?3, failure_count = 0, updated_ms = ?4
                 WHERE workspace_id = ?1 AND id = ?2",
                params![workspace_id, id, next_run_ms, now_ms],
            )?;
        } else {
            self.conn().execute(
                "UPDATE jobs SET enabled = 0, updated_ms = ?3 WHERE workspace_id = ?1 AND id = ?2",
                params![workspace_id, id, now_ms],
            )?;
        }
        self.get_job(workspace_id, id)?
            .ok_or(StoreError::NotFound("job"))
    }

    /// Delete a job and its run history (user only). Returns whether it
    /// existed.
    pub fn delete_job(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "DELETE FROM jobs WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }

    // ---- scheduler support ----

    /// Enabled, approved jobs whose next slot is at or before `now_ms`.
    pub fn jobs_due(&self, workspace_id: &str, now_ms: i64) -> Result<Vec<Job>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {JOB_COLS} FROM jobs
             WHERE workspace_id = ?1 AND enabled = 1 AND approved_ms IS NOT NULL
               AND next_run_ms IS NOT NULL AND next_run_ms <= ?2
             ORDER BY next_run_ms, seq"
        ))?;
        let rows = stmt.query_map(params![workspace_id, now_ms], job_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Earliest next slot of an enabled, approved job in this workspace.
    pub fn next_job_slot_ms(&self, workspace_id: &str) -> Result<Option<i64>> {
        Ok(self.conn().query_row(
            "SELECT min(next_run_ms) FROM jobs
             WHERE workspace_id = ?1 AND enabled = 1 AND approved_ms IS NOT NULL",
            [workspace_id],
            |r| r.get(0),
        )?)
    }

    /// Move a job's next slot from `expected` to `next`, only if it is
    /// still `expected` and the job is still enabled and approved (a
    /// compare-and-swap, so two schedulers never expand one slot twice).
    pub fn advance_job_slot(
        &self,
        workspace_id: &str,
        id: &str,
        expected: i64,
        next: Option<i64>,
        now_ms: i64,
    ) -> Result<bool> {
        Ok(self.conn().execute(
            "UPDATE jobs SET next_run_ms = ?4, updated_ms = ?5
             WHERE workspace_id = ?1 AND id = ?2 AND next_run_ms = ?3
               AND enabled = 1 AND approved_ms IS NOT NULL",
            params![workspace_id, id, expected, next, now_ms],
        )? > 0)
    }

    /// Record what a finished run means for its job: last run, failure
    /// count and (after a failure) a postponed next slot.
    pub fn set_job_after_run(
        &self,
        workspace_id: &str,
        id: &str,
        last_run_ms: i64,
        failure_count: u32,
        next_run_ms: Option<i64>,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE jobs SET last_run_ms = ?3, failure_count = ?4, next_run_ms = ?5
             WHERE workspace_id = ?1 AND id = ?2",
            params![
                workspace_id,
                id,
                last_run_ms,
                i64::from(failure_count),
                next_run_ms
            ],
        )?;
        Ok(())
    }

    /// Add a run for a slot. Returns `None` (and changes nothing) if that
    /// slot already has a run.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_job_run(
        &self,
        workspace_id: &str,
        job_id: &str,
        scheduled_for: i64,
        manual: bool,
        missed: u32,
        status: JobRunStatus,
        summary: &str,
        now_ms: i64,
    ) -> Result<Option<JobRun>> {
        if status == JobRunStatus::Running {
            return Err(invalid("a run starts queued"));
        }
        let id = self.new_id()?;
        let finished = status.is_final().then_some(now_ms);
        let n = self.conn().execute(
            &format!(
                "INSERT INTO job_runs ({RUN_COLS}) VALUES
                 (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9, ?10)
                 ON CONFLICT (job_id, scheduled_for) DO NOTHING"
            ),
            params![
                id,
                workspace_id,
                job_id,
                scheduled_for,
                i64::from(manual),
                i64::from(missed),
                status,
                now_ms,
                finished,
                cap_chars(summary, MAX_RUN_SUMMARY_CHARS),
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_job_run(workspace_id, &id)
    }

    /// One run by id.
    pub fn get_job_run(&self, workspace_id: &str, id: &str) -> Result<Option<JobRun>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {RUN_COLS} FROM job_runs WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                run_row,
            )
            .optional()?)
    }

    /// Queued runs of a workspace, oldest slot first.
    pub fn queued_job_runs(&self, workspace_id: &str) -> Result<Vec<JobRun>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {RUN_COLS} FROM job_runs WHERE workspace_id = ?1 AND status = 'queued'
             ORDER BY scheduled_for, created_ms, rowid"
        ))?;
        let rows = stmt.query_map([workspace_id], run_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Number of running runs in a workspace (`job_id` limits it to one job).
    pub fn count_running_job_runs(&self, workspace_id: &str, job_id: Option<&str>) -> Result<u32> {
        let n: i64 = self.conn().query_row(
            "SELECT count(*) FROM job_runs
             WHERE workspace_id = ?1 AND status = 'running' AND (?2 IS NULL OR job_id = ?2)",
            params![workspace_id, job_id],
            |r| r.get(0),
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Claim a queued run (queued -> running). `false` if it was not queued.
    pub fn start_job_run(&self, workspace_id: &str, id: &str, now_ms: i64) -> Result<bool> {
        Ok(self.conn().execute(
            "UPDATE job_runs SET status = 'running', started_ms = ?3
             WHERE workspace_id = ?1 AND id = ?2 AND status = 'queued'",
            params![workspace_id, id, now_ms],
        )? > 0)
    }

    /// Finish a queued or running run with a final status. `false` if it
    /// had already finished. The summary is capped.
    pub fn finish_job_run(
        &self,
        workspace_id: &str,
        id: &str,
        status: JobRunStatus,
        summary: &str,
        now_ms: i64,
    ) -> Result<bool> {
        if !status.is_final() {
            return Err(invalid("finish a run with a final status"));
        }
        Ok(self.conn().execute(
            "UPDATE job_runs SET status = ?3, summary = ?4, finished_ms = ?5
             WHERE workspace_id = ?1 AND id = ?2 AND status IN ('queued', 'running')",
            params![
                workspace_id,
                id,
                status,
                cap_chars(summary, MAX_RUN_SUMMARY_CHARS),
                now_ms
            ],
        )? > 0)
    }

    /// Mark every running run of a workspace interrupted (the app ended
    /// while they ran). Returns how many.
    pub fn interrupt_running_job_runs(&self, workspace_id: &str, now_ms: i64) -> Result<usize> {
        Ok(self.conn().execute(
            "UPDATE job_runs SET status = 'interrupted', finished_ms = ?2,
                 summary = 'The app closed while this was running.'
             WHERE workspace_id = ?1 AND status = 'running'",
            params![workspace_id, now_ms],
        )?)
    }

    /// The latest runs of a job, newest slot first.
    pub fn list_job_runs(
        &self,
        workspace_id: &str,
        job_id: &str,
        limit: u32,
    ) -> Result<Vec<JobRun>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {RUN_COLS} FROM job_runs WHERE workspace_id = ?1 AND job_id = ?2
             ORDER BY scheduled_for DESC, rowid DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![workspace_id, job_id, i64::from(limit)], run_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // ---- scripts ----

    /// Save a script with the next script number. It starts unapproved.
    pub fn create_script(
        &self,
        workspace_id: &str,
        new: &NewScript,
        now_ms: i64,
    ) -> Result<Script> {
        let name = check_name(&new.name, "script")?;
        check_body(&new.body)?;
        check_sha(&new.sha256)?;
        let script = self.atomically(|s| -> Result<Script> {
            let id = s.new_id()?;
            let seq = s.next_seq(workspace_id, "script")?;
            s.conn().execute(
                &format!(
                    "INSERT INTO scripts ({SCRIPT_COLS}) VALUES
                     (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, ?11, ?11)"
                ),
                params![
                    id,
                    workspace_id,
                    seq,
                    name,
                    new.description.trim(),
                    new.language,
                    new.body,
                    new.sha256,
                    new.source,
                    new.conversation_id,
                    now_ms
                ],
            )?;
            s.get_script(workspace_id, &id)?
                .ok_or(StoreError::NotFound("script"))
        })?;
        tracing::debug!(workspace = workspace_id, seq = script.seq, "script saved");
        Ok(script)
    }

    /// One script by id.
    pub fn get_script(&self, workspace_id: &str, id: &str) -> Result<Option<Script>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {SCRIPT_COLS} FROM scripts WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                script_row,
            )
            .optional()?)
    }

    /// One script by its number.
    pub fn get_script_by_seq(&self, workspace_id: &str, seq: i64) -> Result<Option<Script>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {SCRIPT_COLS} FROM scripts WHERE workspace_id = ?1 AND seq = ?2"),
                params![workspace_id, seq],
                script_row,
            )
            .optional()?)
    }

    /// All scripts of a workspace, by number.
    pub fn list_scripts(&self, workspace_id: &str) -> Result<Vec<Script>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {SCRIPT_COLS} FROM scripts WHERE workspace_id = ?1 ORDER BY seq"
        ))?;
        let rows = stmt.query_map([workspace_id], script_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Replace a script's body. Always clears its approval; `source` and
    /// `conversation_id` record who wrote the new version.
    #[allow(clippy::too_many_arguments)]
    pub fn update_script_body(
        &self,
        workspace_id: &str,
        id: &str,
        body: &str,
        sha256: &str,
        source: Provenance,
        conversation_id: Option<&str>,
        now_ms: i64,
    ) -> Result<Script> {
        check_body(body)?;
        check_sha(sha256)?;
        let n = self.conn().execute(
            "UPDATE scripts SET body = ?3, sha256 = ?4, source = ?5, conversation_id = ?6,
                 approved_sha256 = NULL, approved_ms = NULL, updated_ms = ?7
             WHERE workspace_id = ?1 AND id = ?2",
            params![
                workspace_id,
                id,
                body,
                sha256,
                source,
                conversation_id,
                now_ms
            ],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound("script"));
        }
        self.get_script(workspace_id, id)?
            .ok_or(StoreError::NotFound("script"))
    }

    /// The user approves the body whose hash is `reviewed_sha256`. Refused
    /// if the body changed since (the hash no longer matches). Call only
    /// from a user action, never from a model tool.
    pub fn approve_script(
        &self,
        workspace_id: &str,
        id: &str,
        reviewed_sha256: &str,
        now_ms: i64,
    ) -> Result<Script> {
        let n = self.conn().execute(
            "UPDATE scripts SET approved_sha256 = sha256, approved_ms = ?4
             WHERE workspace_id = ?1 AND id = ?2 AND sha256 = ?3",
            params![workspace_id, id, reviewed_sha256, now_ms],
        )?;
        if n == 0 {
            return match self.get_script(workspace_id, id)? {
                None => Err(StoreError::NotFound("script")),
                Some(_) => Err(invalid(
                    "that script changed since you reviewed it; look at it again before approving",
                )),
            };
        }
        self.get_script(workspace_id, id)?
            .ok_or(StoreError::NotFound("script"))
    }

    /// Withdraw a script's approval. Returns whether it was approved.
    pub fn revoke_script_approval(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.conn().execute(
            "UPDATE scripts SET approved_sha256 = NULL, approved_ms = NULL
             WHERE workspace_id = ?1 AND id = ?2 AND approved_sha256 IS NOT NULL",
            params![workspace_id, id],
        )? > 0)
    }

    /// Numbers of the jobs that run a script.
    pub fn jobs_using_script(&self, workspace_id: &str, script_id: &str) -> Result<Vec<i64>> {
        let mut stmt = self.conn().prepare(
            "SELECT seq FROM jobs WHERE workspace_id = ?1 AND script_id = ?2 ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![workspace_id, script_id], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Delete a script and its run history (user only). Refused while a job
    /// uses it. Returns whether it existed.
    pub fn delete_script(&self, workspace_id: &str, id: &str) -> Result<bool> {
        let users = self.jobs_using_script(workspace_id, id)?;
        if !users.is_empty() {
            let ns: Vec<String> = users.iter().map(|n| format!("job {n}")).collect();
            return Err(invalid(format!(
                "that script is used by {}; delete or change those first",
                ns.join(", ")
            )));
        }
        Ok(self.conn().execute(
            "DELETE FROM scripts WHERE workspace_id = ?1 AND id = ?2",
            params![workspace_id, id],
        )? > 0)
    }

    // ---- script runs ----

    /// Record that a script started (or, with a final status such as
    /// `Refused`, that it did not).
    pub fn start_script_run(
        &self,
        workspace_id: &str,
        script_id: &str,
        job_run_id: Option<&str>,
        sha256: &str,
        status: ScriptRunStatus,
        now_ms: i64,
    ) -> Result<ScriptRun> {
        check_sha(sha256)?;
        let id = self.new_id()?;
        let finished = (status != ScriptRunStatus::Running).then_some(now_ms);
        self.conn().execute(
            &format!(
                "INSERT INTO script_runs ({SRUN_COLS}) VALUES
                 (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, '', '')"
            ),
            params![
                id,
                workspace_id,
                script_id,
                job_run_id,
                sha256,
                status,
                now_ms,
                finished
            ],
        )?;
        self.get_script_run(workspace_id, &id)?
            .ok_or(StoreError::NotFound("script run"))
    }

    /// Finish a running script run. Output is capped. `false` if it had
    /// already finished.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_script_run(
        &self,
        workspace_id: &str,
        id: &str,
        status: ScriptRunStatus,
        exit_code: Option<i64>,
        stdout: &str,
        stderr: &str,
        now_ms: i64,
    ) -> Result<bool> {
        if status == ScriptRunStatus::Running {
            return Err(invalid("finish a script run with a final status"));
        }
        Ok(self.conn().execute(
            "UPDATE script_runs SET status = ?3, exit_code = ?4, stdout = ?5, stderr = ?6,
                 finished_ms = ?7
             WHERE workspace_id = ?1 AND id = ?2 AND status = 'running'",
            params![
                workspace_id,
                id,
                status,
                exit_code,
                cap_chars(stdout, MAX_STORED_OUTPUT_CHARS),
                cap_chars(stderr, MAX_STORED_OUTPUT_CHARS),
                now_ms
            ],
        )? > 0)
    }

    /// One script run by id.
    pub fn get_script_run(&self, workspace_id: &str, id: &str) -> Result<Option<ScriptRun>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {SRUN_COLS} FROM script_runs WHERE workspace_id = ?1 AND id = ?2"),
                params![workspace_id, id],
                srun_row,
            )
            .optional()?)
    }

    /// The latest runs of a script, newest first.
    pub fn list_script_runs(
        &self,
        workspace_id: &str,
        script_id: &str,
        limit: u32,
    ) -> Result<Vec<ScriptRun>> {
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {SRUN_COLS} FROM script_runs WHERE workspace_id = ?1 AND script_id = ?2
             ORDER BY started_ms DESC, rowid DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![workspace_id, script_id, i64::from(limit)], srun_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GENERAL_WORKSPACE as WS;

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        s.create_workspace_at("other", "Other", 0).unwrap();
        s
    }

    fn new_job(source: Provenance) -> NewJob {
        NewJob {
            name: "Morning agenda".into(),
            schedule_json: r#"{"type":"weekly"}"#.into(),
            schedule_text: "every weekday at 8:30".into(),
            tz: "America/New_York".into(),
            action_kind: JobActionKind::Builtin,
            action_json: r#"{"kind":"builtin"}"#.into(),
            script_id: None,
            tool_scope_json: r#"{"kind":"none"}"#.into(),
            notify: NotifyRule::Always,
            missed: MissedPolicy::Coalesce,
            replay_cap: 3,
            source,
            conversation_id: None,
            approved: true,
            enabled: true,
            next_run_ms: Some(1_000),
        }
    }

    fn new_script(source: Provenance) -> NewScript {
        NewScript {
            name: "Disk check".into(),
            description: String::new(),
            language: ScriptLanguage::PowerShell,
            body: "Get-PSDrive C".into(),
            sha256: SHA_A.into(),
            source,
            conversation_id: None,
        }
    }

    #[test]
    fn counters_keep_old_kinds_and_add_new_ones() {
        let s = store();
        let i = s.capture_inbox_at(WS, "x", "test", 1).unwrap();
        assert_eq!(i.seq, 1);
        let j1 = s.create_job(WS, &new_job(Provenance::User), 1).unwrap();
        let j2 = s.create_job(WS, &new_job(Provenance::User), 1).unwrap();
        let other = s
            .create_job("other", &new_job(Provenance::User), 1)
            .unwrap();
        assert_eq!((j1.seq, j2.seq, other.seq), (1, 2, 1));
        let sc = s
            .create_script(WS, &new_script(Provenance::User), 1)
            .unwrap();
        assert_eq!(sc.seq, 1);
        // Numbers are never reused.
        assert!(s.delete_job(WS, &j2.id).unwrap());
        assert_eq!(
            s.create_job(WS, &new_job(Provenance::User), 1).unwrap().seq,
            3
        );
    }

    #[test]
    fn model_jobs_start_unapproved_and_cannot_be_enabled() {
        let s = store();
        let j = s.create_job(WS, &new_job(Provenance::Model), 5).unwrap();
        assert!(!j.enabled && !j.is_approved());
        let e = s.set_job_enabled(WS, &j.id, true, Some(10), 6).unwrap_err();
        assert!(e.to_string().contains("isn't approved"));
        // The schema refuses it too.
        assert!(s
            .conn()
            .execute("UPDATE jobs SET enabled = 1 WHERE id = ?1", [&j.id])
            .is_err());
        assert!(s.jobs_due(WS, i64::MAX).unwrap().is_empty());
        let j = s.approve_job(WS, &j.id, Some(10), 7).unwrap();
        assert!(j.enabled && j.approved_ms == Some(7) && j.next_run_ms == Some(10));
        assert_eq!(s.jobs_due(WS, 10).unwrap().len(), 1);
        assert!(s.jobs_due(WS, 9).unwrap().is_empty());
    }

    #[test]
    fn runs_dedupe_and_move_through_states() {
        let s = store();
        let j = s.create_job(WS, &new_job(Provenance::User), 1).unwrap();
        let r = s
            .insert_job_run(WS, &j.id, 100, false, 0, JobRunStatus::Queued, "", 2)
            .unwrap()
            .unwrap();
        assert!(s
            .insert_job_run(WS, &j.id, 100, false, 0, JobRunStatus::Queued, "", 3)
            .unwrap()
            .is_none());
        assert_eq!(s.queued_job_runs(WS).unwrap().len(), 1);
        assert!(s.start_job_run(WS, &r.id, 4).unwrap());
        assert!(!s.start_job_run(WS, &r.id, 4).unwrap());
        assert_eq!(s.count_running_job_runs(WS, None).unwrap(), 1);
        assert_eq!(s.count_running_job_runs(WS, Some(&j.id)).unwrap(), 1);
        let long = "x".repeat(5000);
        assert!(s
            .finish_job_run(WS, &r.id, JobRunStatus::Succeeded, &long, 5)
            .unwrap());
        assert!(!s
            .finish_job_run(WS, &r.id, JobRunStatus::Failed, "", 6)
            .unwrap());
        let r = s.get_job_run(WS, &r.id).unwrap().unwrap();
        assert_eq!(r.status, JobRunStatus::Succeeded);
        assert_eq!(r.summary.chars().count(), MAX_RUN_SUMMARY_CHARS);
        assert_eq!(r.finished_ms, Some(5));
    }

    #[test]
    fn advance_is_compare_and_swap() {
        let s = store();
        let j = s.create_job(WS, &new_job(Provenance::User), 1).unwrap();
        assert!(s
            .advance_job_slot(WS, &j.id, 1_000, Some(2_000), 5)
            .unwrap());
        assert!(!s
            .advance_job_slot(WS, &j.id, 1_000, Some(3_000), 5)
            .unwrap());
        assert_eq!(
            s.get_job(WS, &j.id).unwrap().unwrap().next_run_ms,
            Some(2_000)
        );
        s.set_job_enabled(WS, &j.id, false, None, 6).unwrap();
        assert!(!s
            .advance_job_slot(WS, &j.id, 2_000, Some(3_000), 7)
            .unwrap());
    }

    #[test]
    fn interrupted_runs() {
        let s = store();
        let j = s.create_job(WS, &new_job(Provenance::User), 1).unwrap();
        let r = s
            .insert_job_run(WS, &j.id, 100, false, 0, JobRunStatus::Queued, "", 2)
            .unwrap()
            .unwrap();
        s.start_job_run(WS, &r.id, 3).unwrap();
        assert_eq!(s.interrupt_running_job_runs("other", 4).unwrap(), 0);
        assert_eq!(s.interrupt_running_job_runs(WS, 4).unwrap(), 1);
        let r = s.get_job_run(WS, &r.id).unwrap().unwrap();
        assert_eq!(r.status, JobRunStatus::Interrupted);
    }

    #[test]
    fn editing_a_body_clears_approval() {
        let s = store();
        let sc = s
            .create_script(WS, &new_script(Provenance::Model), 1)
            .unwrap();
        assert!(!sc.is_approved());
        // Approving a hash other than the current body's is refused.
        let e = s.approve_script(WS, &sc.id, SHA_B, 2).unwrap_err();
        assert!(e.to_string().contains("changed since"));
        let sc = s.approve_script(WS, &sc.id, SHA_A, 2).unwrap();
        assert!(sc.is_approved());
        assert_eq!(sc.approved_ms, Some(2));
        let sc = s
            .update_script_body(WS, &sc.id, "Get-Date", SHA_B, Provenance::User, None, 3)
            .unwrap();
        assert!(!sc.is_approved());
        assert_eq!(sc.approved_sha256, None);
        assert_eq!(sc.source, Provenance::User);
        // The schema refuses a body change that keeps the approval.
        let sc = s.approve_script(WS, &sc.id, SHA_B, 4).unwrap();
        assert!(s
            .conn()
            .execute(
                "UPDATE scripts SET body = 'x', sha256 = ?2 WHERE id = ?1",
                params![sc.id, SHA_A]
            )
            .is_err());
    }

    #[test]
    fn scripts_in_use_cannot_be_deleted() {
        let s = store();
        let sc = s
            .create_script(WS, &new_script(Provenance::User), 1)
            .unwrap();
        let mut nj = new_job(Provenance::User);
        nj.action_kind = JobActionKind::Script;
        nj.script_id = Some(sc.id.clone());
        let j = s.create_job(WS, &nj, 1).unwrap();
        assert_eq!(s.jobs_using_script(WS, &sc.id).unwrap(), vec![j.seq]);
        let e = s.delete_script(WS, &sc.id).unwrap_err();
        assert!(e.to_string().contains("job 1"));
        s.delete_job(WS, &j.id).unwrap();
        assert!(s.delete_script(WS, &sc.id).unwrap());
        // A script job must name a script, and only a script job may.
        let mut bad = new_job(Provenance::User);
        bad.action_kind = JobActionKind::Script;
        assert!(s.create_job(WS, &bad, 1).is_err());
    }

    #[test]
    fn workspaces_stay_apart() {
        let s = store();
        let sc = s
            .create_script("other", &new_script(Provenance::User), 1)
            .unwrap();
        let j = s
            .create_job("other", &new_job(Provenance::User), 1)
            .unwrap();
        assert!(s.get_job(WS, &j.id).unwrap().is_none());
        assert!(s.get_script(WS, &sc.id).unwrap().is_none());
        assert!(s.list_jobs(WS).unwrap().is_empty());
        assert!(s.list_scripts(WS).unwrap().is_empty());
        assert!(s.jobs_due(WS, i64::MAX).unwrap().is_empty());
        assert!(!s.delete_job(WS, &j.id).unwrap());
        assert!(matches!(
            s.approve_script(WS, &sc.id, SHA_A, 2),
            Err(StoreError::NotFound(_))
        ));
        // A job here cannot use another workspace's script.
        let mut nj = new_job(Provenance::User);
        nj.action_kind = JobActionKind::Script;
        nj.script_id = Some(sc.id.clone());
        assert!(matches!(
            s.create_job(WS, &nj, 1),
            Err(StoreError::NotFound(_))
        ));
        // Runs cannot be filed under another workspace's job.
        assert!(s
            .insert_job_run(WS, &j.id, 1, false, 0, JobRunStatus::Queued, "", 1)
            .is_err());
        assert!(s
            .start_script_run(WS, &sc.id, None, SHA_A, ScriptRunStatus::Running, 1)
            .is_err());
        assert!(s
            .conn()
            .execute(
                "UPDATE jobs SET workspace_id = 'general' WHERE id = ?1",
                [&j.id]
            )
            .is_err());
    }

    #[test]
    fn script_runs_are_capped() {
        let s = store();
        let sc = s
            .create_script(WS, &new_script(Provenance::User), 1)
            .unwrap();
        let r = s
            .start_script_run(WS, &sc.id, None, SHA_A, ScriptRunStatus::Running, 2)
            .unwrap();
        let big = "y".repeat(20_000);
        assert!(s
            .finish_script_run(WS, &r.id, ScriptRunStatus::Failed, Some(1), &big, "e", 3)
            .unwrap());
        let r = s.get_script_run(WS, &r.id).unwrap().unwrap();
        assert_eq!(r.stdout.chars().count(), MAX_STORED_OUTPUT_CHARS);
        assert_eq!(r.exit_code, Some(1));
        assert_eq!(s.list_script_runs(WS, &sc.id, 5).unwrap().len(), 1);
        let refused = s
            .start_script_run(WS, &sc.id, None, SHA_A, ScriptRunStatus::Refused, 4)
            .unwrap();
        assert_eq!(refused.finished_ms, Some(4));
    }
}
