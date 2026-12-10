//! Little Guy core: configuration, typed domain events, redaction wrappers,
//! app paths and logging. No UI and no network here; every other crate builds on it.

pub mod config;
pub mod credentials;
pub mod events;
pub mod hotkey;
pub mod instructions;
pub mod logging;
pub mod paths;
pub mod secret;

pub use config::{AppConfig, ConfigError};
pub use events::{DomainEvent, Envelope, EventId, GENERAL_WORKSPACE};
pub use paths::AppPaths;
pub use secret::{Secret, UserText};
