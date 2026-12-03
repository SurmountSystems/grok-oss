//! Process manager utilities.
//!
//! The `ProcessManager` trait has been replaced by `TerminalBackend` in `computer/types.rs`.
//! This module retains the `format_system_time_rfc3339` utility and re-exports from types.

// Re-export types from computer::types (canonical location)
pub use crate::computer::types::{KillOutcome, KillSource, TaskSnapshot};

/// Format a SystemTime as an RFC 3339 string.
pub fn format_system_time_rfc3339(time: std::time::SystemTime) -> String {
    match jiff::Timestamp::try_from(time) {
        Ok(ts) => format!("{ts:.0}"),
        Err(_) => format!("{:.0}", jiff::Timestamp::now()),
    }
}
