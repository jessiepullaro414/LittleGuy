//! Little Guy: scheduled jobs and scripts (phase 6).
//!
//! A library for the desktop app; it has no threads and no timers of its
//! own. Time is injected (`now` plus a jiff time zone), as in
//! `littleguy_work`.
//!
//! - [`schedule`]: natural-language schedules ([`parse_schedule`]) into a
//!   structured, serde-able [`Schedule`] with DST-correct
//!   [`Schedule::next_run`] and a short [`Schedule::describe`].
//! - [`scheduler`]: [`due`] claims due runs (missed-run policy, dedupe,
//!   bounded concurrency), [`next_wake`] says when to look again, [`finish`]
//!   records the result (with backoff), [`notification`] decides what to
//!   show (quiet mode applied), [`run_builtin`] computes agenda and report
//!   jobs, [`prompt_for_model`] wraps a prompt job for the model.
//! - [`scripts`] and [`runner`]: the reviewed script library and the
//!   Windows runner. The runner only takes an [`ApprovedScript`], which only
//!   the store can produce, for the exact approved body. Scripts are not
//!   sandboxed: see the runner's docs.
//! - [`run_command`]: `/jobs`, `/job ...`, `/scripts`, `/script ...`.
//! - [`tool_specs`] / [`run_tool`]: model tools that can only propose
//!   (disabled, unapproved) and list.

mod commands;
pub mod model;
pub mod runner;
pub mod schedule;
pub mod scheduler;
pub mod scripts;
mod tools;

pub use commands::{execute, parse_command, run_command, JobsCommand};
pub use model::{Builtin, JobAction, Notification, ToolScope};
pub use runner::{
    run_script, spawn_script, CancelToken, RunConfig, RunError, RunningScript, ScriptEnd,
    ScriptOutput,
};
pub use schedule::{parse_schedule, Days, Schedule, TimeOfDay};
pub use scheduler::{
    due, due_with, finish, finish_with, next_wake, next_wake_with, notification, prompt_for_model,
    queue_manual_run, recover_interrupted, run_builtin, run_builtin_with, ClaimedRun, Finished,
    RunOutcome, SchedulerConfig,
};
pub use scripts::{
    begin_script_run, record_refusal, record_script_result, sha256_hex, ApprovedScript,
};
pub use tools::{handles_tool, run_tool, tool_specs};
