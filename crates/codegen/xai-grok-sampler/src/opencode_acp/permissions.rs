//! Bridge ACP `session/request_permission` through grok-oss permission policy.
//!
//! Policy Deny cannot be overridden by a prompter. Policy Ask never auto-allows.
//! Denial must not run the tool. GitHub #373.

use serde::{Deserialize, Serialize};

/// grok-oss policy decision. Ask never auto-allows. Deny is final.
///
/// The stdio callback type is [`super::types::PermissionDecision`] (`Allow` / `Deny`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrokPermissionDecision {
    Allow,
    Ask,
    Deny { reason: String },
}

/// ACP permission option kinds (`allow_once`, `allow_always`, `reject_once`, `reject_always`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpPermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    #[serde(other)]
    Other,
}

impl AcpPermissionOptionKind {
    pub fn allows(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }

    pub fn rejects(self) -> bool {
        matches!(self, Self::RejectOnce | Self::RejectAlways)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpPermissionOption {
    #[serde(rename = "optionId")]
    pub option_id: String,
    pub name: String,
    pub kind: AcpPermissionOptionKind,
}

/// ACP `session/request_permission` params (subset used for policy).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpPermissionRequest {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    #[serde(rename = "toolCall")]
    pub tool_call: AcpPermissionToolCall,
    #[serde(default)]
    pub options: Vec<AcpPermissionOption>,
}

impl AcpPermissionRequest {
    pub fn tool_call_id(&self) -> &str {
        &self.tool_call.tool_call_id
    }

    pub fn tool_name(&self) -> &str {
        self.tool_call
            .title
            .as_deref()
            .or(self.tool_call.kind.as_deref())
            .unwrap_or("unknown")
    }
}

/// Alias for the ACP permission request body.
pub type PermissionRequest = AcpPermissionRequest;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcpPermissionToolCall {
    #[serde(rename = "toolCallId")]
    pub tool_call_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

/// Outcome returned to the ACP agent. `allow: false` and `Cancelled` must not run the tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpPermissionOutcome {
    Selected { option_id: String, allow: bool },
    Cancelled,
}

impl AcpPermissionOutcome {
    pub fn deny_reason(&self) -> String {
        match self {
            Self::Selected {
                option_id,
                allow: false,
            } => format!("rejected ({option_id})"),
            Self::Cancelled => "permission cancelled".to_string(),
            Self::Selected {
                option_id,
                allow: true,
            } => {
                format!("selected {option_id}")
            }
        }
    }
}

#[must_use]
pub fn permission_allows_execution(outcome: &AcpPermissionOutcome) -> bool {
    matches!(outcome, AcpPermissionOutcome::Selected { allow: true, .. })
}

/// Policy grok-oss would apply. Never bypassed by [`resolve_acp_permission`].
pub trait GrokPermissionPolicy {
    fn decide(&self, request: &AcpPermissionRequest) -> GrokPermissionDecision;
}

/// User prompt used only when policy is [`GrokPermissionDecision::Ask`].
pub trait PermissionPrompter {
    fn prompt(&self, request: &AcpPermissionRequest) -> AcpPermissionOutcome;
}

/// Fixed policy for tests and for wiring a precomputed grok-oss decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixedPolicy(pub GrokPermissionDecision);

impl GrokPermissionPolicy for FixedPolicy {
    fn decide(&self, _request: &AcpPermissionRequest) -> GrokPermissionDecision {
        self.0.clone()
    }
}

/// Resolve ACP permission through grok-oss policy, then (only on Ask) the user.
///
/// Deny is final: a prompter that would allow cannot override it.
/// Ask never auto-allows; missing/cancelled prompt is a denial.
pub fn resolve_acp_permission(
    policy: &dyn GrokPermissionPolicy,
    prompter: &dyn PermissionPrompter,
    request: &AcpPermissionRequest,
) -> AcpPermissionOutcome {
    match policy.decide(request) {
        GrokPermissionDecision::Allow => select_allow(request),
        GrokPermissionDecision::Deny { .. } => select_reject(request),
        GrokPermissionDecision::Ask => match prompter.prompt(request) {
            AcpPermissionOutcome::Selected { option_id, allow } => {
                AcpPermissionOutcome::Selected { option_id, allow }
            }
            AcpPermissionOutcome::Cancelled => AcpPermissionOutcome::Cancelled,
        },
    }
}

pub fn select_allow(request: &AcpPermissionRequest) -> AcpPermissionOutcome {
    request
        .options
        .iter()
        .find(|option| option.kind.allows())
        .map(|option| AcpPermissionOutcome::Selected {
            option_id: option.option_id.clone(),
            allow: true,
        })
        .unwrap_or(AcpPermissionOutcome::Selected {
            option_id: "allow-once".to_string(),
            allow: true,
        })
}

pub fn select_reject(request: &AcpPermissionRequest) -> AcpPermissionOutcome {
    request
        .options
        .iter()
        .find(|option| option.kind.rejects())
        .map(|option| AcpPermissionOutcome::Selected {
            option_id: option.option_id.clone(),
            allow: false,
        })
        .unwrap_or(AcpPermissionOutcome::Cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn sample_request(tool_call_id: &str, title: &str) -> AcpPermissionRequest {
        AcpPermissionRequest {
            session_id: "s-opencode".to_string(),
            tool_call: AcpPermissionToolCall {
                tool_call_id: tool_call_id.to_string(),
                title: Some(title.to_string()),
                kind: Some("edit".to_string()),
            },
            options: vec![
                AcpPermissionOption {
                    option_id: "allow-once".to_string(),
                    name: "Allow once".to_string(),
                    kind: AcpPermissionOptionKind::AllowOnce,
                },
                AcpPermissionOption {
                    option_id: "reject-once".to_string(),
                    name: "Reject".to_string(),
                    kind: AcpPermissionOptionKind::RejectOnce,
                },
            ],
        }
    }

    struct CountingPrompter {
        calls: Cell<u32>,
        outcome: AcpPermissionOutcome,
    }

    impl PermissionPrompter for CountingPrompter {
        fn prompt(&self, _request: &AcpPermissionRequest) -> AcpPermissionOutcome {
            self.calls.set(self.calls.get().saturating_add(1));
            self.outcome.clone()
        }
    }

    #[test]
    fn opencode_acp_permission_approval_and_denial() {
        let request = sample_request("tc-edit-1", "write");
        let silent = CountingPrompter {
            calls: Cell::new(0),
            outcome: AcpPermissionOutcome::Selected {
                option_id: "allow-once".to_string(),
                allow: true,
            },
        };

        let allowed = resolve_acp_permission(
            &FixedPolicy(GrokPermissionDecision::Allow),
            &silent,
            &request,
        );
        assert!(
            permission_allows_execution(&allowed),
            "policy Allow must approve, got {allowed:?}"
        );
        assert_eq!(silent.calls.get(), 0, "policy Allow must not prompt");

        let bypass = CountingPrompter {
            calls: Cell::new(0),
            outcome: AcpPermissionOutcome::Selected {
                option_id: "allow-once".to_string(),
                allow: true,
            },
        };
        let denied = resolve_acp_permission(
            &FixedPolicy(GrokPermissionDecision::Deny {
                reason: "outside workspace".to_string(),
            }),
            &bypass,
            &request,
        );
        assert!(
            !permission_allows_execution(&denied),
            "policy Deny must not run the tool even if the prompter would allow: {denied:?}"
        );
        assert_eq!(
            bypass.calls.get(),
            0,
            "policy Deny must not consult the prompter"
        );

        let ask_allow = CountingPrompter {
            calls: Cell::new(0),
            outcome: AcpPermissionOutcome::Selected {
                option_id: "allow-once".to_string(),
                allow: true,
            },
        };
        let asked = resolve_acp_permission(
            &FixedPolicy(GrokPermissionDecision::Ask),
            &ask_allow,
            &request,
        );
        assert!(
            permission_allows_execution(&asked),
            "user approval on Ask must allow, got {asked:?}"
        );
        assert_eq!(ask_allow.calls.get(), 1);

        let ask_deny = CountingPrompter {
            calls: Cell::new(0),
            outcome: AcpPermissionOutcome::Cancelled,
        };
        let refused = resolve_acp_permission(
            &FixedPolicy(GrokPermissionDecision::Ask),
            &ask_deny,
            &request,
        );
        assert!(
            !permission_allows_execution(&refused),
            "user denial on Ask must not run the tool: {refused:?}"
        );
        assert_eq!(ask_deny.calls.get(), 1);

        let auto_ask = CountingPrompter {
            calls: Cell::new(0),
            outcome: AcpPermissionOutcome::Cancelled,
        };
        let not_auto = resolve_acp_permission(
            &FixedPolicy(GrokPermissionDecision::Ask),
            &auto_ask,
            &request,
        );
        assert!(
            !permission_allows_execution(&not_auto),
            "Ask must not auto-approve without a real user allow"
        );

        let from_allow = select_allow(&request);
        assert!(
            permission_allows_execution(&from_allow),
            "select_allow must approve, got {from_allow:?}"
        );
        let from_deny = select_reject(&request);
        assert!(
            !permission_allows_execution(&from_deny),
            "select_reject must not run the tool, got {from_deny:?}"
        );
    }
}
