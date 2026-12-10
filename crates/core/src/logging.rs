//! Diagnostics: `tracing` to a daily-rolled file under the logs folder.
//!
//! Rule for every crate: log ids, counts, durations and states, never message
//! text, tool output, credentials or file contents. Sensitive values are wrapped
//! in [`crate::Secret`] / [`crate::UserText`] whose `Debug` output is redacted.

use std::path::Path;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

/// Start file logging. Keep the guard alive for the life of the program so the
/// background writer flushes on exit. `LITTLEGUY_LOG` sets the filter (default `info`).
pub fn init(logs_dir: &Path) -> std::io::Result<WorkerGuard> {
    std::fs::create_dir_all(logs_dir)?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("littleguy")
        .filename_suffix("log")
        .max_log_files(14)
        .build(logs_dir)
        .map_err(std::io::Error::other)?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter =
        EnvFilter::try_from_env("LITTLEGUY_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .with_target(true)
        .try_init();
    Ok(guard)
}
