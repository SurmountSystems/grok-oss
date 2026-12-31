//! Bridge ACP tool calls and results once. Never execute the same call twice.
//!
//! Permission denial is enforced before any local run; see [`super::permissions`].
//! GitHub #373.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::events::SamplingEvent;
use crate::types::RequestId;

use super::permissions::{AcpPermissionOutcome, permission_allows_execution};
use super::stream::AcpSessionUpdate;
use super::types::{OpenCodeAcpError, PermissionDecision};

/// Why a tool call was not executed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolBridgeError {
    UnknownCall { call_id: String },
    AlreadyExecuted { call_id: String },
    PermissionDenied { call_id: String, reason: String },
    ToolFailed { call_id: String, reason: String },
}

impl fmt::Display for ToolBridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCall { call_id } => write!(f, "unknown ACP tool call {call_id}"),
            Self::AlreadyExecuted { call_id } => {
                write!(f, "ACP tool call {call_id} already executed")
            }
            Self::PermissionDenied { call_id, reason } => {
                write!(f, "ACP tool call {call_id} denied: {reason}")
            }
            Self::ToolFailed { call_id, reason } => {
                write!(f, "ACP tool call {call_id} failed: {reason}")
            }
        }
    }
}

impl std::error::Error for ToolBridgeError {}

fn terminal_tool_status(status: Option<&str>) -> bool {
    matches!(status, Some("completed" | "failed"))
}

/// Lifecycle of one bridged ACP tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCallPhase {
    Pending,
    InProgress,
    Completed,
    Failed,
    Denied,
}

/// Observed ACP tool call. Arguments are JSON, never credentials logs.
#[derive(Debug, Clone)]
pub struct ToolCallRecord {
    pub call_id: String,
    pub name: String,
    pub tool_index: u32,
    pub arguments: Option<serde_json::Value>,
    pub result: Option<serde_json::Value>,
    pub phase: ToolCallPhase,
    executed: bool,
    denied: bool,
}

impl ToolCallRecord {
    pub fn was_executed(&self) -> bool {
        self.executed
    }

    pub fn was_denied(&self) -> bool {
        self.denied
    }
}

/// Tool call handed to a grok-oss execute callback. One id, one run.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgedToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Option<serde_json::Value>,
}

/// Result of one bridged execute. Do not emit twice for the same `id`.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgedToolResult {
    pub id: String,
    pub output: String,
}

impl BridgedToolResult {
    /// Output text for the ACP `fs/read_text_file` reply.
    pub fn as_str(&self) -> Option<&str> {
        Some(self.output.as_str())
    }
}

impl fmt::Display for BridgedToolResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.output)
    }
}

impl From<&ToolCallRecord> for BridgedToolCall {
    fn from(record: &ToolCallRecord) -> Self {
        Self {
            id: record.call_id.clone(),
            name: record.name.clone(),
            arguments: record.arguments.clone(),
        }
    }
}

/// Execute callback for one bridged ACP tool call. One id, one run.
pub type ToolBridgeCallback =
    Arc<dyn Fn(BridgedToolCall) -> Result<BridgedToolResult, OpenCodeAcpError> + Send + Sync>;

/// Bridges `tool_call` / `tool_call_update` into sampler events and a single execute path.
#[derive(Debug, Clone)]
pub struct AcpToolBridge {
    request_id: RequestId,
    next_tool_index: u32,
    calls: HashMap<String, ToolCallRecord>,
}

impl AcpToolBridge {
    pub fn new(request_id: impl Into<RequestId>) -> Self {
        Self {
            request_id: request_id.into(),
            next_tool_index: 0,
            calls: HashMap::new(),
        }
    }

    pub fn get(&self, call_id: &str) -> Option<&ToolCallRecord> {
        self.calls.get(call_id)
    }

    pub fn was_executed(&self, call_id: &str) -> bool {
        self.calls.get(call_id).is_some_and(|c| c.executed)
    }

    pub fn was_denied(&self, call_id: &str) -> bool {
        self.calls.get(call_id).is_some_and(|c| c.denied)
    }

    /// Observe an ACP session update. Duplicate ids do not start a second run.
    pub fn observe_update(&mut self, update: &AcpSessionUpdate) -> Vec<SamplingEvent> {
        match update {
            AcpSessionUpdate::ToolCall {
                tool_call_id,
                title,
                kind,
                raw_input,
                status,
                raw_output,
            } => {
                let name = title.as_deref().or(kind.as_deref()).unwrap_or("unknown");
                if self.calls.contains_key(tool_call_id) {
                    return self.observe_tool_result(
                        tool_call_id,
                        status.as_deref(),
                        Some(name),
                        raw_output.clone(),
                    );
                }
                let mut events = self.observe_tool_call(
                    tool_call_id,
                    name,
                    raw_input.clone(),
                    status.as_deref(),
                );
                if terminal_tool_status(status.as_deref()) {
                    events.extend(self.observe_tool_result(
                        tool_call_id,
                        status.as_deref(),
                        Some(name),
                        raw_output.clone(),
                    ));
                }
                events
            }
            AcpSessionUpdate::ToolCallUpdate {
                tool_call_id,
                status,
                title,
                raw_output,
                ..
            } => self.observe_tool_result(
                tool_call_id,
                status.as_deref(),
                title.as_deref(),
                raw_output.clone(),
            ),
            _ => Vec::new(),
        }
    }

    fn observe_tool_call(
        &mut self,
        call_id: &str,
        name: &str,
        arguments: Option<serde_json::Value>,
        status: Option<&str>,
    ) -> Vec<SamplingEvent> {
        if self.calls.contains_key(call_id) {
            return Vec::new();
        }
        let tool_index = self.next_tool_index;
        self.next_tool_index = self.next_tool_index.saturating_add(1);
        let arguments_delta = arguments
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok());
        let phase = match status {
            Some("completed") => ToolCallPhase::Completed,
            Some("failed") => ToolCallPhase::Failed,
            Some("in_progress") => ToolCallPhase::InProgress,
            _ => ToolCallPhase::Pending,
        };
        self.calls.insert(
            call_id.to_string(),
            ToolCallRecord {
                call_id: call_id.to_string(),
                name: name.to_string(),
                tool_index,
                arguments,
                result: None,
                phase,
                executed: false,
                denied: false,
            },
        );
        vec![
            SamplingEvent::ToolCallDelta {
                request_id: self.request_id.clone(),
                tool_index,
                id: Some(call_id.to_string()),
                name: Some(name.to_string()),
                arguments_delta,
            },
            SamplingEvent::BackendToolCallStarted {
                request_id: self.request_id.clone(),
                call_id: call_id.to_string(),
                name: name.to_string(),
            },
        ]
    }

    fn observe_tool_result(
        &mut self,
        call_id: &str,
        status: Option<&str>,
        title: Option<&str>,
        raw_output: Option<serde_json::Value>,
    ) -> Vec<SamplingEvent> {
        if let Some(existing) = self.calls.get_mut(call_id) {
            if existing.denied || existing.executed {
                return Vec::new();
            }
            if let Some(name) = title {
                existing.name = name.to_string();
            }
            existing.result = raw_output.clone();
            let terminal = matches!(status, Some("completed" | "failed") | None);
            if terminal {
                existing.executed = true;
                existing.phase = if status == Some("failed") {
                    ToolCallPhase::Failed
                } else {
                    ToolCallPhase::Completed
                };
                return vec![SamplingEvent::BackendToolCallCompleted {
                    request_id: self.request_id.clone(),
                    call_id: call_id.to_string(),
                    name: existing.name.clone(),
                    result: raw_output,
                }];
            }
            existing.phase = ToolCallPhase::InProgress;
            return Vec::new();
        }
        let started =
            self.observe_tool_call(call_id, title.unwrap_or("unknown"), None, Some("pending"));
        let mut rest = self.observe_tool_result(call_id, status, title, raw_output);
        let mut out = started;
        out.append(&mut rest);
        out
    }

    /// Record a local result. Fails if the call already ran or was denied.
    pub fn record_result(
        &mut self,
        call_id: &str,
        result: serde_json::Value,
    ) -> Result<Vec<SamplingEvent>, ToolBridgeError> {
        let existing = self
            .calls
            .get_mut(call_id)
            .ok_or_else(|| ToolBridgeError::UnknownCall {
                call_id: call_id.to_string(),
            })?;
        if existing.denied {
            return Err(ToolBridgeError::PermissionDenied {
                call_id: call_id.to_string(),
                reason: "permission already denied".to_string(),
            });
        }
        if existing.executed {
            return Err(ToolBridgeError::AlreadyExecuted {
                call_id: call_id.to_string(),
            });
        }
        existing.executed = true;
        existing.phase = ToolCallPhase::Completed;
        existing.result = Some(result.clone());
        Ok(vec![SamplingEvent::BackendToolCallCompleted {
            request_id: self.request_id.clone(),
            call_id: call_id.to_string(),
            name: existing.name.clone(),
            result: Some(result),
        }])
    }

    pub fn mark_denied(&mut self, call_id: &str, reason: impl Into<String>) -> ToolBridgeError {
        let reason = reason.into();
        if let Some(existing) = self.calls.get_mut(call_id) {
            existing.denied = true;
            existing.phase = ToolCallPhase::Denied;
        }
        ToolBridgeError::PermissionDenied {
            call_id: call_id.to_string(),
            reason,
        }
    }

    /// Run `run` at most once, and only when grok-oss permission allowed the call.
    pub fn execute_once_if_allowed<F, T, E>(
        &mut self,
        call_id: &str,
        outcome: &AcpPermissionOutcome,
        run: F,
    ) -> Result<(T, Vec<SamplingEvent>), ToolBridgeError>
    where
        F: FnOnce(&ToolCallRecord) -> Result<T, E>,
        E: fmt::Display,
    {
        if !permission_allows_execution(outcome) {
            return Err(self.mark_denied(call_id, outcome.deny_reason()));
        }
        let snapshot =
            self.calls
                .get(call_id)
                .cloned()
                .ok_or_else(|| ToolBridgeError::UnknownCall {
                    call_id: call_id.to_string(),
                })?;
        if snapshot.denied {
            return Err(ToolBridgeError::PermissionDenied {
                call_id: call_id.to_string(),
                reason: "permission already denied".to_string(),
            });
        }
        if snapshot.executed {
            return Err(ToolBridgeError::AlreadyExecuted {
                call_id: call_id.to_string(),
            });
        }
        if let Some(existing) = self.calls.get_mut(call_id) {
            existing.phase = ToolCallPhase::InProgress;
            existing.executed = true;
        }
        match run(&snapshot) {
            Ok(value) => {
                let events = self
                    .calls
                    .get_mut(call_id)
                    .map(|existing| {
                        existing.phase = ToolCallPhase::Completed;
                        SamplingEvent::BackendToolCallCompleted {
                            request_id: self.request_id.clone(),
                            call_id: call_id.to_string(),
                            name: existing.name.clone(),
                            result: existing.result.clone(),
                        }
                    })
                    .into_iter()
                    .collect();
                Ok((value, events))
            }
            Err(err) => {
                if let Some(existing) = self.calls.get_mut(call_id) {
                    existing.phase = ToolCallPhase::Failed;
                }
                Err(ToolBridgeError::ToolFailed {
                    call_id: call_id.to_string(),
                    reason: err.to_string(),
                })
            }
        }
    }

    /// Same as [`Self::execute_once_if_allowed`] using [`PermissionDecision`].
    pub fn execute_once_if_decision_allows<F, T, E>(
        &mut self,
        call_id: &str,
        decision: PermissionDecision,
        run: F,
    ) -> Result<(T, Vec<SamplingEvent>), ToolBridgeError>
    where
        F: FnOnce(&ToolCallRecord) -> Result<T, E>,
        E: fmt::Display,
    {
        if !decision.allows() {
            return Err(self.mark_denied(call_id, "permission denied"));
        }
        let allow = AcpPermissionOutcome::Selected {
            option_id: "allow-once".to_string(),
            allow: true,
        };
        self.execute_once_if_allowed(call_id, &allow, run)
    }

    /// Run the stdio `with_tool_bridge` callback at most once.
    pub fn execute_bridged_once<E>(
        &mut self,
        call_id: &str,
        decision: PermissionDecision,
        run: impl FnOnce(BridgedToolCall) -> Result<BridgedToolResult, E>,
    ) -> Result<(BridgedToolResult, Vec<SamplingEvent>), ToolBridgeError>
    where
        E: fmt::Display,
    {
        let (result, mut events) =
            self.execute_once_if_decision_allows(call_id, decision, |record| {
                run(BridgedToolCall::from(record))
            })?;
        let output = serde_json::Value::String(result.output.clone());
        if let Some(existing) = self.calls.get_mut(call_id) {
            existing.result = Some(output.clone());
            existing.phase = ToolCallPhase::Completed;
        }
        for event in &mut events {
            if let SamplingEvent::BackendToolCallCompleted { result: slot, .. } = event {
                *slot = Some(output.clone());
            }
        }
        Ok((result, events))
    }
}

#[cfg(test)]
mod tests {
    use super::super::permissions::AcpPermissionOutcome;
    use super::super::stream::AcpSessionUpdate;
    use super::super::types::PermissionDecision;
    use super::*;
    use std::cell::Cell;

    fn started_ids(events: &[SamplingEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|ev| match ev {
                SamplingEvent::BackendToolCallStarted { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect()
    }

    fn completed_ids(events: &[SamplingEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|ev| match ev {
                SamplingEvent::BackendToolCallCompleted { call_id, .. } => Some(call_id.as_str()),
                _ => None,
            })
            .collect()
    }

    fn delta_ids(events: &[SamplingEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|ev| match ev {
                SamplingEvent::ToolCallDelta { id: Some(id), .. } => Some(id.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn opencode_acp_bridges_tool_calls_and_results() {
        let mut bridge = AcpToolBridge::new("opencode-tools-1");
        let call = AcpSessionUpdate::tool_call(
            "tc-read-1",
            "read",
            serde_json::json!({"path": "/tmp/note.md"}),
        );
        let started = bridge.observe_update(&call);
        assert_eq!(delta_ids(&started), vec!["tc-read-1"]);
        assert_eq!(started_ids(&started), vec!["tc-read-1"]);
        assert!(!bridge.was_executed("tc-read-1"));

        let duplicate_start = bridge.observe_update(&call);
        assert!(
            duplicate_start.is_empty(),
            "second tool_call for the same id must not start another execute: {duplicate_start:?}"
        );

        let allow = AcpPermissionOutcome::Selected {
            option_id: "allow-once".to_string(),
            allow: true,
        };
        let ran = Cell::new(0u32);
        let first = bridge
            .execute_once_if_allowed("tc-read-1", &allow, |_| {
                ran.set(ran.get().saturating_add(1));
                Ok::<_, &str>(())
            })
            .expect("first allowed execute");
        assert_eq!(ran.get(), 1);
        assert_eq!(completed_ids(&first.1), vec!["tc-read-1"]);
        assert!(bridge.was_executed("tc-read-1"));

        let second = bridge.execute_once_if_allowed("tc-read-1", &allow, |_| {
            ran.set(ran.get().saturating_add(1));
            Ok::<_, &str>(())
        });
        assert!(
            matches!(second, Err(ToolBridgeError::AlreadyExecuted { .. })),
            "must not execute the same ACP tool call twice, got {second:?}"
        );
        assert_eq!(ran.get(), 1);

        let mut result_bridge = AcpToolBridge::new("opencode-tools-2");
        result_bridge.observe_update(&AcpSessionUpdate::tool_call(
            "tc-write-1",
            "write",
            serde_json::json!({"path": "/tmp/out.md"}),
        ));
        let completed = result_bridge.observe_update(&AcpSessionUpdate::tool_result(
            "tc-write-1",
            serde_json::json!({"ok": true}),
        ));
        assert_eq!(completed_ids(&completed), vec!["tc-write-1"]);
        assert!(result_bridge.was_executed("tc-write-1"));
        let again = result_bridge.execute_once_if_allowed("tc-write-1", &allow, |_| {
            ran.set(ran.get().saturating_add(1));
            Ok::<_, &str>(())
        });
        assert!(
            matches!(again, Err(ToolBridgeError::AlreadyExecuted { .. })),
            "OpenCode-completed calls must not also run locally: {again:?}"
        );
        assert_eq!(ran.get(), 1);

        let deny = AcpPermissionOutcome::Cancelled;
        let mut denied_bridge = AcpToolBridge::new("opencode-tools-3");
        denied_bridge.observe_update(&AcpSessionUpdate::tool_call(
            "tc-bash-1",
            "bash",
            serde_json::json!({"command": "echo hi"}),
        ));
        let denied = denied_bridge.execute_once_if_allowed("tc-bash-1", &deny, |_| {
            ran.set(ran.get().saturating_add(1));
            Ok::<_, &str>(())
        });
        assert!(
            matches!(denied, Err(ToolBridgeError::PermissionDenied { .. })),
            "denial must not run the tool, got {denied:?}"
        );
        assert_eq!(ran.get(), 1);
        assert!(!denied_bridge.was_executed("tc-bash-1"));
        assert!(denied_bridge.was_denied("tc-bash-1"));

        let mut mock_style = AcpToolBridge::new("opencode-tools-4");
        mock_style.observe_update(&AcpSessionUpdate::tool_call(
            "call-1",
            "read",
            serde_json::json!({"path": "README.md"}),
        ));
        let mock_done =
            mock_style.observe_update(&AcpSessionUpdate::tool_call_completed("call-1", "read"));
        assert_eq!(completed_ids(&mock_done), vec!["call-1"]);
        assert!(mock_style.was_executed("call-1"));

        let mut decision_bridge = AcpToolBridge::new("opencode-tools-5");
        decision_bridge.observe_update(&AcpSessionUpdate::tool_call(
            "call-1",
            "read",
            serde_json::json!({"path": "README.md"}),
        ));
        let denied_decision =
            decision_bridge.execute_bridged_once("call-1", PermissionDecision::Deny, |_| {
                ran.set(ran.get().saturating_add(1));
                Ok::<_, &str>(BridgedToolResult {
                    id: "call-1".to_string(),
                    output: "should not run".to_string(),
                })
            });
        assert!(
            matches!(
                denied_decision,
                Err(ToolBridgeError::PermissionDenied { .. })
            ),
            "PermissionDecision::Deny must not run the tool: {denied_decision:?}"
        );
        assert_eq!(ran.get(), 1);
        assert!(!decision_bridge.was_executed("call-1"));

        let mut allow_bridge = AcpToolBridge::new("opencode-tools-6");
        allow_bridge.observe_update(&AcpSessionUpdate::tool_call(
            "call-1",
            "read",
            serde_json::json!({"path": "README.md"}),
        ));
        let allowed = allow_bridge
            .execute_bridged_once("call-1", PermissionDecision::Allow, |call| {
                ran.set(ran.get().saturating_add(1));
                Ok::<_, &str>(BridgedToolResult {
                    id: call.id,
                    output: "README contents".to_string(),
                })
            })
            .expect("allow must run once");
        assert_eq!(allowed.0.output, "README contents");
        assert_eq!(completed_ids(&allowed.1), vec!["call-1"]);
        let twice = allow_bridge.execute_bridged_once("call-1", PermissionDecision::Allow, |_| {
            ran.set(ran.get().saturating_add(1));
            Ok::<_, &str>(BridgedToolResult {
                id: "call-1".to_string(),
                output: "second".to_string(),
            })
        });
        assert!(matches!(
            twice,
            Err(ToolBridgeError::AlreadyExecuted { .. })
        ));
        assert_eq!(ran.get(), 2);
    }
}
