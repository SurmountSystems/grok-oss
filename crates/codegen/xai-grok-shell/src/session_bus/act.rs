//! Session-bus ACT: `interject`, `queue`, `type_text`, `key`, `touch`, `scroll`, `cancel`, `quit`.
//!
//! `[bus] allow_act` and `[bus] readonly` are read from `$GROK_HOME/config.toml`.
//! Origin ids are bound to one successful act. Interject and queue must not
//! address an L3. A successful act attributes the TUI as `[bus: <client>]`
//! plus the text and appends a JSONL audit row.
//! Wait-for-TUI: `accept` enqueues then waits for the pager to apply, filling
//! `applied` and `effect`. Socket drain on the TUI thread skips the wait.

use super::audit::{self, AuditError};
use super::config::load_bus_config;
use super::listen::{SessionLayer, live_meta};
use std::cell::Cell;
use std::io;
use std::path::Path;
use std::time::Duration;

thread_local! {
    static SKIP_APPLY_WAIT: Cell<bool> = const { Cell::new(false) };
}

/// How long `accept` waits for the TUI to apply an enqueued act.
const APPLY_WAIT: Duration = Duration::from_millis(400);

/// Skip the apply wait on this thread (TUI `poll_connects` / socket drain).
pub fn with_skip_apply_wait<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    SKIP_APPLY_WAIT.with(|flag| {
        let prev = flag.replace(true);
        let out = f();
        flag.set(prev);
        out
    })
}

fn apply_wait_skipped() -> bool {
    SKIP_APPLY_WAIT.with(Cell::get)
}

/// Inputs for ACT verbs. Tests pass temp XDG and GROK_HOME paths.
#[derive(Debug, Clone, Copy)]
pub struct ActRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub xdg_state_home: &'a Path,
    pub session_id: &'a str,
    pub client: &'a str,
    pub origin_id: &'a str,
    pub text: &'a str,
    pub target_layer: SessionLayer,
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
    /// The bus asked the TUI to quit; the session is exiting.
    SessionExiting,
    /// Multi-tab `bus quit` closed only the addressed tab.
    TabClosed,
    /// The plan review screen has focus; typed text was refused.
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

/// ACT failures named by the B3, B6, and E2 tests.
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
    /// Plan-panel Approve has no session-bus path.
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

fn origin_already_used(xdg_state_home: &Path, origin_id: &str) -> Result<bool, ActError> {
    match audit::load_audit_records(xdg_state_home) {
        Ok(records) => Ok(records
            .iter()
            .any(|row| row.origin_id.as_deref() == Some(origin_id))),
        Err(AuditError::Empty) => Ok(false),
        Err(err) => Err(err.into()),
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
/// Accepts `ctrl+c`, `ctrl+shift+c`, `ctrl+q`, the `-` separator, the
/// short `C-`/`S-` prefixes, and any case. Over the bus each one quits the
/// session the same way `bus quit` does.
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

fn is_escape_key(name: &str) -> bool {
    matches!(name.trim().to_ascii_lowercase().as_str(), "esc" | "escape")
}

fn predicted_effect(method: &str, text: &str) -> ActEffect {
    match method {
        "type" => ActEffect::Typed,
        "key" if is_escape_key(text) => ActEffect::CancelNeedsSecondPress,
        "key" if is_quit_key_name(text) => ActEffect::SessionExiting,
        "quit" if text.trim() == "all-tabs" => ActEffect::SessionExiting,
        "quit" => ActEffect::TabClosed,
        "key" | "press" | "pause" | "soft-stop" | "soft_stop" | "touch" | "scroll" => {
            ActEffect::KeySent
        }
        "interject" | "queue-send-now" => ActEffect::Interjected,
        "queue" | "queue-cancel" | "queue-edit" | "queue-move" | "queue-clear" => ActEffect::Queued,
        "cancel" => ActEffect::TurnCancelled,
        _ => ActEffect::KeySent,
    }
}

/// Shared ACT accept. `require_approve` is true for permission-prompt
/// `approve` / `deny` (`[bus] allow_approve` as well as `allow_act`).
pub(crate) fn accept(
    request: ActRequest<'_>,
    method: &str,
    require_approve: bool,
) -> Result<ActAccepted, ActError> {
    let _ = request.xdg_runtime_dir;
    let Some(_) = live_meta(request.session_id) else {
        return Err(ActError::NoSession {
            session_id: request.session_id.to_owned(),
        });
    };
    let cfg = load_bus_config(request.grok_home);
    if cfg.readonly {
        return Err(ActError::Readonly);
    }
    if !cfg.allow_act || (require_approve && !cfg.allow_approve) {
        return Err(ActError::ActDisabled);
    }
    if request.target_layer == SessionLayer::L3 {
        return Err(ActError::AddressesL3);
    }
    if origin_already_used(request.xdg_state_home, request.origin_id)? {
        return Err(ActError::OriginReused {
            origin_id: request.origin_id.to_owned(),
        });
    }
    audit::record_act(
        request.xdg_state_home,
        method,
        request.client,
        request.origin_id,
    )?;
    let pending = super::act_inbox::PendingAct {
        method: method.to_owned(),
        text: request.text.to_owned(),
        client: request.client.to_owned(),
        origin_id: request.origin_id.to_owned(),
    };
    if apply_wait_skipped() {
        super::act_inbox::enqueue(request.session_id, pending);
        return Ok(ActAccepted {
            tui_attribution: format!("[bus: {}] {}", request.client, request.text),
            text: request.text.to_owned(),
            client: request.client.to_owned(),
            origin_id: request.origin_id.to_owned(),
            applied: true,
            effect: predicted_effect(method, request.text),
        });
    }
    let rx = super::act_inbox::register_waiter(request.origin_id);
    super::act_inbox::enqueue(request.session_id, pending);
    let (applied, effect) = match rx.recv_timeout(APPLY_WAIT) {
        Ok((applied, label)) => (applied, ActEffect::from_label(label)),
        Err(_) => (false, ActEffect::NotAppliedTimeout),
    };
    Ok(ActAccepted {
        tui_attribution: format!("[bus: {}] {}", request.client, request.text),
        text: request.text.to_owned(),
        client: request.client.to_owned(),
        origin_id: request.origin_id.to_owned(),
        applied,
        effect,
    })
}

/// Inject text into the live session.
pub fn interject(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "interject", false)
}

/// Queue text for the live session.
pub fn queue(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "queue", false)
}

/// Type text through the bus. Audit method is `type`.
pub fn type_text(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "type", false)
}

/// Send a key through the bus.
pub fn key(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    if !is_known_key_name(request.text) {
        return Err(ActError::UnknownKey {
            name: request.text.to_owned(),
        });
    }
    accept(request, "key", false)
}

/// Quit the live L1 gracefully, the same as the pager's own quit (issue #312).
/// Gated like every act: `[bus] allow_act`, `[bus] readonly`, and the
/// connected client. The last tab replies `session_exiting`. One of several
/// replies `tab_closed`. `--all-tabs` (act text `all-tabs`) replies
/// `session_exiting`. Skip-wait must not hide `tab_closed`.
pub fn quit(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "quit", false)
}

/// Send a touch through the bus.
pub fn touch(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    if request.text.trim().eq_ignore_ascii_case("approve")
        && !load_bus_config(request.grok_home).allow_plan_approve
    {
        return Err(ActError::PlanApproveHasNoBusPath);
    }
    accept(request, "touch", false)
}

/// Send a scroll through the bus.
pub fn scroll(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "scroll", false)
}

/// Apply a bus cancel and wait for the TUI reply. E1 `methods::cancel` calls this.
///
/// Signature: `pub fn apply_cancel(request: ActRequest<'_>) -> Result<ActAccepted, ActError>`
///
/// `request.text` is empty for the L1 turn, or the child session id when cancelling
/// a named child. One call stops the L1 turn (no second press). Escape still uses
/// the two-press path (`cancel_needs_second_press` then `turn_cancelled`).
pub fn apply_cancel(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "cancel", false)
}

/// Same as [`apply_cancel`]. E1 cancel routing may call either name.
pub fn cancel(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    apply_cancel(request)
}

/// Press an on-screen control. `request.text` is the control id.
pub fn press(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "press", false)
}

/// Set global pause. `request.text` is `on` or `off`.
pub fn pause(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "pause", false)
}

/// Set soft-stop. `request.text` is `on` or `off`.
pub fn soft_stop(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "soft-stop", false)
}

/// Remove a displayed queue row. `request.text` is the 1-based index or row id.
pub fn queue_cancel(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "queue-cancel", false)
}

/// Replace a displayed queue row's text.
pub fn queue_edit(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "queue-edit", false)
}

/// Interject a displayed queue row now.
pub fn queue_send_now(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "queue-send-now", false)
}

/// Reorder a displayed queue row. `request.text` is `FROM TO`.
pub fn queue_move(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "queue-move", false)
}

/// Empty the queue.
pub fn queue_clear(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept(request, "queue-clear", false)
}

pub use super::approve::{approve, deny};

#[cfg(test)]
mod tests {
    /// Consecutive `///` lines immediately above `pub fn quit`.
    fn rustdoc_immediately_above_quit(src: &str) -> String {
        let idx = src
            .find("\npub fn quit")
            .expect("act.rs must define pub fn quit");
        let mut docs: Vec<&str> = Vec::new();
        for line in src[..idx].lines().rev() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("///") {
                docs.push(rest.trim());
                continue;
            }
            if trimmed.is_empty() && docs.is_empty() {
                continue;
            }
            break;
        }
        docs.reverse();
        docs.join(" ")
    }

    fn sentence_states(docs: &str, subject: &str, effect: &str) -> bool {
        let normalized = docs.replace('`', "");
        let subject = subject.to_ascii_lowercase();
        let effect = effect.to_ascii_lowercase();
        normalized.split('.').any(|sentence| {
            let sentence = sentence.to_ascii_lowercase();
            sentence.contains(&subject) && sentence.contains(&effect)
        })
    }

    #[test]
    fn act_rs_quit_rustdoc_covers_last_tab_one_of_several_and_all_tabs() {
        const SRC: &str = include_str!("act.rs");
        let docs = rustdoc_immediately_above_quit(SRC);
        assert!(
            sentence_states(&docs, "last tab", "session_exiting"),
            "quit rustdoc must state last tab session_exiting, got {docs:?}"
        );
        assert!(
            sentence_states(&docs, "one of several", "tab_closed"),
            "quit rustdoc must state one of several tab_closed, got {docs:?}"
        );
        assert!(
            sentence_states(&docs, "--all-tabs", "session_exiting"),
            "quit rustdoc must state --all-tabs session_exiting, got {docs:?}"
        );
        let no_ticks = docs.replace('`', "").to_ascii_lowercase();
        assert!(
            !no_ticks.contains("one tab replies tab_closed"),
            "quit rustdoc must not say that one tab replies tab_closed as the only one-tab case, got {docs:?}"
        );
    }
}
