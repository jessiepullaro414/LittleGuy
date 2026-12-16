//! What Little Guy can reach outside its own database: web pages and
//! downloads ([`web`]), files ([`files`]), dropped files ([`attach`]), GitHub Actions runs
//! ([`github`]) and Little Guy's own updates ([`update`]).
//!
//! Everything here is blocking, for a worker thread, and takes a [`Stop`] to
//! ask whether to give up. Nothing here asks the user: the app decides what
//! may run (docs/reach.md) and this crate holds the limits that hold
//! whatever the answer.

pub mod attach;
pub mod files;
mod formats;
pub mod github;
pub mod update;
pub mod web;

/// Whether to give up now (the user pressed Stop).
pub type Stop<'a> = &'a (dyn Fn() -> bool + Sync);

/// What work that was stopped returns as its error.
pub const STOPPED: &str = "Stopped.";
