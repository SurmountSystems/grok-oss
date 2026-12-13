//! Session-bus ACT: `interject`, `queue`, `type_text`, `key`, `touch`, `scroll`.
//!
//! `[bus] allow_act` and `[bus] readonly` are read from `$GROK_HOME/config.toml`.
//! Origin ids are bound to one successful act. Interject and queue must not
//! address an L3. A successful act attributes the TUI as `[bus: <client>]`
//! plus the text and appends a JSONL audit row.

use super::audit::{self, AuditError};
use super::config::load_bus_config;
use super::listen::{SessionLayer, live_meta};
use std::io;
use std::path::Path;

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

/// Accepted ACT payload. `tui_attribution` is `[bus: <client>]` then a space then the act text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActAccepted {
    pub tui_attribution: String,
    pub text: String,
    pub client: String,
    pub origin_id: String,
}

/// ACT failures named by the B3 and B6 tests.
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
    super::act_inbox::enqueue(
        request.session_id,
        super::act_inbox::PendingAct {
            method: method.to_owned(),
            text: request.text.to_owned(),
            client: request.client.to_owned(),
            origin_id: request.origin_id.to_owned(),
        },
    );
    Ok(ActAccepted {
        tui_attribution: format!("[bus: {}] {}", request.client, request.text),
        text: request.text.to_owned(),
        client: request.client.to_owned(),
        origin_id: request.origin_id.to_owned(),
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
    accept(request, "key", false)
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

pub use super::approve::{approve, deny};
