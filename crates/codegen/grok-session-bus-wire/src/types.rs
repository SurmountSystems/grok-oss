//! Pure 0015 Session Bus wire value types, constants, and text/key helpers.

use std::io;

use crate::audit::AuditError;
use crate::look_contract::{BgCommandRow, DescendantRow};

/// Cap on concurrent bus subscribers for one L1 (0015).
pub const MAX_SUBSCRIBERS: usize = 8;

/// Last N events retained per session (0015 4.10).
pub const EVENT_RING_SIZE: usize = 1024;

/// Default `[bus] long_thinking_secs` when the caller does not pass another value.
pub const DEFAULT_LONG_THINKING_SECS: u64 = 600;

/// Which agent layer is requesting a bind or targeted by an act. Only L1 owns a socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLayer {
    L1,
    L2,
    L3,
}

/// One turn in a look snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TurnSummary {
    pub id: String,
    pub summary: String,
    /// ISO 8601 UTC. Omit when the source has no real time.
    pub started_at: Option<String>,
}

/// One full transcript turn. Not a look summary and not the whole session dump.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranscriptTurn {
    pub id: String,
    pub text: String,
    /// ISO 8601 UTC. Omit when the source has no real time.
    pub started_at: Option<String>,
}

const SYSTEM_REMINDER_OPEN: &str = "<system-reminder>";
const SYSTEM_REMINDER_CLOSE: &str = "</system-reminder>";

/// Strip every `<system-reminder>...</system-reminder>` block, including nested tags.
#[must_use]
pub fn strip_system_reminder_blocks(text: &str) -> String {
    let mut out = text.to_owned();
    while let Some(close) = out.find(SYSTEM_REMINDER_CLOSE) {
        let Some(head) = out.get(..close) else {
            break;
        };
        let Some(open) = head.rfind(SYSTEM_REMINDER_OPEN) else {
            break;
        };
        let end = close.saturating_add(SYSTEM_REMINDER_CLOSE.len());
        out.replace_range(open..end, "");
    }
    out
}

/// Remaining operator text after reminder strip. `None` when the prompt is only reminders.
#[must_use]
pub fn bus_prompt_text(raw: &str) -> Option<String> {
    let stripped = strip_system_reminder_blocks(raw);
    if stripped.trim().is_empty() {
        None
    } else {
        Some(stripped)
    }
}

pub fn sanitize_look_turns(turns: &[TurnSummary]) -> Vec<TurnSummary> {
    turns
        .iter()
        .filter_map(|turn| {
            let summary = bus_prompt_text(&turn.summary)?;
            Some(TurnSummary {
                id: turn.id.clone(),
                summary,
                started_at: turn.started_at.clone(),
            })
        })
        .collect()
}

pub fn last_three_look_turns(turns: &[TurnSummary]) -> Vec<TurnSummary> {
    let mut cleaned = sanitize_look_turns(turns);
    let skip = cleaned.len().saturating_sub(3);
    if skip > 0 {
        cleaned.drain(..skip);
    }
    cleaned
}

pub fn sanitize_transcript_turns(turns: &[TranscriptTurn]) -> Vec<TranscriptTurn> {
    turns
        .iter()
        .filter_map(|turn| {
            let text = bus_prompt_text(&turn.text)?;
            Some(TranscriptTurn {
                id: turn.id.clone(),
                text,
                started_at: turn.started_at.clone(),
            })
        })
        .collect()
}

/// Turns strictly after `since`. Empty `since` is every turn. Unknown id is `Err(())`.
#[allow(clippy::result_unit_err)]
pub fn turns_after_since(turns: &[TranscriptTurn], since: &str) -> Result<Vec<TranscriptTurn>, ()> {
    if since.is_empty() {
        return Ok(turns.to_vec());
    }
    let Some(cursor) = turns.iter().position(|turn| turn.id == since) else {
        return Err(());
    };
    Ok(turns
        .iter()
        .skip(cursor.saturating_add(1))
        .cloned()
        .collect())
}

/// Look payload: last turns, goal, plan, pending approval, todos, dirty files,
/// descendant rows, and running background shell commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLookState {
    pub turns: Vec<TurnSummary>,
    pub goal: Option<String>,
    pub plan: Option<String>,
    pub pending_approval: Option<String>,
    pub state: String,
    pub state_secs: u64,
    pub secs_since_tool_call: Option<u64>,
    pub pool_limits: Option<String>,
    pub todos: Vec<String>,
    pub dirty_files: Vec<String>,
    pub descendants: Vec<DescendantRow>,
    pub bg_commands: Vec<BgCommandRow>,
    pub truncated: bool,
}

impl Default for SessionLookState {
    fn default() -> Self {
        Self {
            turns: Vec::new(),
            goal: None,
            plan: None,
            pending_approval: None,
            state: "idle".into(),
            state_secs: 0,
            secs_since_tool_call: None,
            pool_limits: None,
            todos: Vec::new(),
            dirty_files: Vec::new(),
            descendants: Vec::new(),
            bg_commands: Vec::new(),
            truncated: false,
        }
    }
}

/// One bus event. `seq` increases within `session`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusEvent {
    pub seq: u64,
    pub kind: String,
    pub session: String,
    pub turn_id: Option<String>,
    pub summary: String,
    pub monotonic_ns: u64,
    pub wall_clock: String,
}

/// Named TUI effect after apply, or `not_applied_timeout` if the wait expired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActEffect {
    Typed,
    KeySent,
    CancelNeedsSecondPress,
    TurnCancelled,
    Queued,
    TurnStarted,
    Interjected,
    UnknownKey,
    SessionExiting,
    TabClosed,
    PlanReviewOpen,
    NotAppliedTimeout,
}

impl ActEffect {
    /// Spec labels used in act replies.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Typed => "typed",
            Self::KeySent => "key_sent",
            Self::CancelNeedsSecondPress => "cancel_needs_second_press",
            Self::TurnCancelled => "turn_cancelled",
            Self::Queued => "queued",
            Self::TurnStarted => "turn_started",
            Self::Interjected => "interjected",
            Self::UnknownKey => "unknown_key",
            Self::SessionExiting => "session_exiting",
            Self::TabClosed => "tab_closed",
            Self::PlanReviewOpen => "plan_review_open",
            Self::NotAppliedTimeout => "not_applied_timeout",
        }
    }

    #[must_use]
    pub fn from_label(label: &str) -> Self {
        match label {
            "typed" => Self::Typed,
            "key_sent" => Self::KeySent,
            "cancel_needs_second_press" => Self::CancelNeedsSecondPress,
            "turn_cancelled" => Self::TurnCancelled,
            "queued" => Self::Queued,
            "turn_started" => Self::TurnStarted,
            "interjected" => Self::Interjected,
            "unknown_key" => Self::UnknownKey,
            "session_exiting" => Self::SessionExiting,
            "tab_closed" => Self::TabClosed,
            "plan_review_open" => Self::PlanReviewOpen,
            _ => Self::NotAppliedTimeout,
        }
    }
}

/// Accepted ACT payload. `tui_attribution` is `[bus: <client>]` then a space then the act text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActAccepted {
    pub tui_attribution: String,
    pub text: String,
    pub client: String,
    pub origin_id: String,
    pub applied: bool,
    pub effect: ActEffect,
}

/// ACT failures.
#[derive(Debug, thiserror::Error)]
pub enum ActError {
    #[error("act is disabled")]
    ActDisabled,
    #[error("bus is readonly")]
    Readonly,
    #[error("origin id {origin_id} was already used")]
    OriginReused { origin_id: String },
    #[error("act must not address an L3")]
    AddressesL3,
    #[error("no live L1 session {session_id}")]
    NoSession { session_id: String },
    #[error("plan-panel Approve has no bus path")]
    PlanApproveHasNoBusPath,
    #[error("unknown key name {name}")]
    UnknownKey { name: String },
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl ActError {
    /// Wire code for the named ACT errors.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::ActDisabled => "act_disabled",
            Self::Readonly => "readonly",
            Self::OriginReused { .. } => "origin_reused",
            Self::AddressesL3 => "addresses_l3",
            Self::NoSession { .. } => "no_session",
            Self::PlanApproveHasNoBusPath => "plan_approve_has_no_bus_path",
            Self::UnknownKey { .. } => "unknown_key",
            Self::Io(_) => "io",
        }
    }
}

impl From<AuditError> for ActError {
    fn from(err: AuditError) -> Self {
        match err {
            AuditError::Io(err) => Self::Io(err),
            AuditError::Empty => Self::Io(io::Error::new(
                io::ErrorKind::NotFound,
                "bus audit log has no records",
            )),
        }
    }
}

/// Known bus key names: enter/return, esc/escape, tab, backspace, one
/// character, or a quit key (see [`is_quit_key_name`]).
#[must_use]
pub fn is_known_key_name(name: &str) -> bool {
    if is_quit_key_name(name) {
        return true;
    }
    match name.trim().to_ascii_lowercase().as_str() {
        "enter" | "return" | "esc" | "escape" | "tab" | "backspace" => true,
        other => other.chars().count() == 1,
    }
}

/// The pager quit keys: Ctrl+C, Ctrl+Shift+C and Ctrl+Q (issue #312).
#[must_use]
pub fn is_quit_key_name(name: &str) -> bool {
    let lowered = name.trim().to_ascii_lowercase();
    let parts: Vec<&str> = lowered.split(['+', '-']).collect();
    let Some((key, modifiers)) = parts.split_last() else {
        return false;
    };
    let mut ctrl = false;
    let mut shift = false;
    for modifier in modifiers {
        match *modifier {
            "ctrl" | "control" | "c" => ctrl = true,
            "shift" | "s" => shift = true,
            _ => return false,
        }
    }
    ctrl && matches!((*key, shift), ("c", _) | ("q", false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminder_strip_and_quit_key_matching() {
        assert_eq!(
            bus_prompt_text("<system-reminder>hi</system-reminder>hello").as_deref(),
            Some("hello")
        );
        assert_eq!(
            bus_prompt_text("<system-reminder>only</system-reminder>"),
            None
        );
        assert!(is_quit_key_name("ctrl+c"));
        assert!(is_quit_key_name("Ctrl+Shift+C"));
        assert!(is_quit_key_name("C-q"));
        assert!(!is_quit_key_name("ctrl+shift+q"));
        assert!(is_known_key_name("enter"));
    }
}
