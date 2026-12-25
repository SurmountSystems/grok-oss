//! Nested child `retry_state` on coordinator wait results.
//!
//! After a wait deadline, a nested agent stalled in model-retry or auth retry
//! is reported to the parent. A healthy still-running wait, including a healthy
//! `just check-remote` wait, stays the normal deadline result. SuperGrok is a
//! paid product. Never tell anyone to /login.

use super::WaitHint;
use xai_tool_types::ChildRetryState;

/// True when the child retry loop is model-retry or auth retry, not a live stream.
pub(crate) fn retry_state_is_stall(retry: &ChildRetryState) -> bool {
    let phase = retry.phase.as_deref().unwrap_or("");
    if phase.eq_ignore_ascii_case("stream_resumed") {
        return false;
    }
    let kind = retry.kind.as_deref().unwrap_or("").to_ascii_lowercase();
    let reason = retry.reason.as_deref().unwrap_or("").to_ascii_lowercase();
    let auth = kind == "auth"
        || kind == "nested_auth"
        || kind.contains("auth")
        || reason.contains("401")
        || reason.contains("re-authenticated");
    let model = kind == "model-retry" || kind == "model" || kind.contains("model-retry");
    auth || model
}

/// Strip login CTAs so a parent wait never tells anyone to /login.
pub(crate) fn sanitize_retry_reason(reason: &str) -> String {
    let mut out = reason.replace("/login", "");
    out = out.replace("/Login", "");
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    out.trim().to_string()
}

pub(crate) fn format_retry_state_lines(retry: &ChildRetryState) -> String {
    let phase = retry.phase.as_deref().unwrap_or("retrying");
    let kind = retry.kind.as_deref().unwrap_or("unknown");
    let mut line = format!("retry_state phase={phase} kind={kind}");
    match (retry.attempt, retry.max_retries) {
        (Some(attempt), Some(max)) => line.push_str(&format!(" attempt={attempt} of {max}")),
        (Some(attempt), None) => line.push_str(&format!(" attempt={attempt}")),
        (None, Some(max)) => line.push_str(&format!(" max_retries={max}")),
        (None, None) => {}
    }
    if let Some(reason) = retry.reason.as_deref() {
        let sanitized = sanitize_retry_reason(reason);
        if !sanitized.is_empty() {
            line.push('\n');
            line.push_str("retry_state reason=");
            line.push_str(&sanitized);
        }
    }
    line
}

/// Append retry_state to the snapshot body. `stalled` is true only after a wait
/// deadline while the child is still running in model-retry or auth retry.
pub(crate) fn append_retry_state_body(
    mut body: String,
    retry: Option<&ChildRetryState>,
    wait_hint: WaitHint,
    still_running: bool,
) -> (String, bool) {
    let Some(retry) = retry else {
        return (body, false);
    };
    let stalled = still_running
        && matches!(wait_hint, WaitHint::Elapsed { .. })
        && retry_state_is_stall(retry);
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    if stalled {
        body.push_str(
            "Subagent is stalled in a model-retry or auth retry after this wait deadline.\n",
        );
    }
    body.push_str(&format_retry_state_lines(retry));
    (body, stalled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::implementations::grok_build::task::backend::{
        SubagentBackend, SubagentBackendResource,
    };
    use crate::implementations::grok_build::task::types::{
        SubagentCancelOutcome, SubagentDescribeOutcome, SubagentRequest, SubagentResult,
        SubagentSnapshot, SubagentSnapshotStatus, SubagentValidateTypeOutcome,
    };
    use crate::implementations::grok_build::task_output::TaskOutputTool;
    use crate::implementations::grok_build::task_output::test_helpers::{
        make_snapshot, resources_with_terminal,
    };
    use crate::types::resources::Resources;
    use crate::types::tool_metadata::test_ctx;
    use std::sync::Arc;
    use std::time::Duration;
    use xai_tool_runtime::ToolError;
    use xai_tool_types::{ChildRetryState, TaskOutputOutput, TaskOutputToolInput};

    fn auth_retry_state() -> ChildRetryState {
        ChildRetryState {
            attempt: Some(1),
            max_retries: Some(3),
            kind: Some("auth".to_string()),
            reason: Some("Re-authenticated after 401; retrying request".to_string()),
            phase: Some("retrying".to_string()),
        }
    }

    fn running_snapshot(id: &str) -> SubagentSnapshot {
        SubagentSnapshot {
            subagent_id: id.to_string(),
            description: "nested work".to_string(),
            subagent_type: "general-purpose".to_string(),
            status: SubagentSnapshotStatus::Running {
                turn_count: 2,
                tool_call_count: 4,
                tokens_used: 8_000,
                context_window_tokens: 128_000,
                context_usage_pct: 6,
                tools_used: vec!["bash".to_string()],
                error_count: 0,
            },
            started_at_epoch_ms: 1_700_000_000_000,
            duration_ms: 3_000,
            persona: None,
            retry_state: None,
        }
    }

    struct FakeRetryChildBackend {
        snapshot: SubagentSnapshot,
        retry: Option<ChildRetryState>,
        block_delay: Duration,
    }

    #[async_trait::async_trait]
    impl SubagentBackend for FakeRetryChildBackend {
        async fn spawn(
            &self,
            _request: SubagentRequest,
            _registered_tx: Option<tokio::sync::oneshot::Sender<()>>,
        ) -> Result<SubagentResult, ToolError> {
            Err(ToolError::custom("unsupported", "spawn unsupported"))
        }

        async fn query(
            &self,
            _id: &str,
            block: bool,
            timeout_ms: Option<u64>,
        ) -> Option<SubagentSnapshot> {
            if block {
                let wait = timeout_ms
                    .map(Duration::from_millis)
                    .unwrap_or(self.block_delay)
                    .min(self.block_delay);
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
            }
            Some(self.snapshot.clone())
        }

        async fn child_retry_state(&self, _id: &str) -> Option<ChildRetryState> {
            self.retry.clone()
        }

        async fn cancel(&self, _id: &str) -> SubagentCancelOutcome {
            SubagentCancelOutcome::NotFound
        }

        async fn validate_type(
            &self,
            _subagent_type: &str,
            _parent_session_id: &str,
        ) -> SubagentValidateTypeOutcome {
            SubagentValidateTypeOutcome::ValidationUnavailable
        }

        async fn describe_subagent_type(
            &self,
            _subagent_type: &str,
            _harness_agent_type: Option<&str>,
            _parent_session_id: &str,
        ) -> SubagentDescribeOutcome {
            SubagentDescribeOutcome::Unavailable
        }
    }

    fn resources_with_fake_child(backend: FakeRetryChildBackend) -> Resources {
        let mut resources = resources_with_terminal(None);
        resources.insert(SubagentBackendResource(Arc::new(backend)));
        resources
    }

    fn output_must_not_tell_login(output: &str) {
        let lower = output.to_ascii_lowercase();
        assert!(
            !lower.contains("/login"),
            "parent wait must not tell anyone to /login: {output}"
        );
        assert!(
            !lower.contains("run /login"),
            "parent wait must not tell anyone to /login: {output}"
        );
    }

    fn model_retry_state() -> ChildRetryState {
        ChildRetryState {
            attempt: Some(2),
            max_retries: Some(3),
            kind: Some("model-retry".to_string()),
            reason: Some("transient model error".to_string()),
            phase: Some("retrying".to_string()),
        }
    }

    fn elapsed_deadline() -> WaitHint {
        WaitHint::Elapsed {
            requested: Duration::from_millis(40),
            waited: Duration::from_millis(40),
        }
    }

    #[test]
    fn retry_state_is_stall_for_auth_and_model_retry_not_live_stream() {
        assert!(retry_state_is_stall(&auth_retry_state()));
        assert!(retry_state_is_stall(&model_retry_state()));
        let mut resumed = auth_retry_state();
        resumed.phase = Some("stream_resumed".to_string());
        assert!(
            !retry_state_is_stall(&resumed),
            "a live stream_resumed retry_state is ordinary progress, not a stall"
        );
        assert!(
            !retry_state_is_stall(&ChildRetryState::default()),
            "empty retry_state is not a stall"
        );
    }

    #[test]
    fn sanitize_retry_reason_drops_login_cta() {
        let out = sanitize_retry_reason(
            "Re-authenticated after 401. Run /login to re-authenticate, then resend.",
        );
        output_must_not_tell_login(&out);
        assert!(out.contains("Re-authenticated after 401"));
    }

    #[test]
    fn healthy_nested_deadline_stays_still_running() {
        let snap = running_snapshot("sub-healthy");
        match super::super::format_subagent_snapshot(&snap, elapsed_deadline()) {
            TaskOutputOutput::Result(r) => {
                assert_eq!(r.status, "running");
                assert!(
                    !r.stalled,
                    "ordinary nested progress after a wait deadline is not a stall"
                );
                assert!(r.retry_state.is_none());
                assert!(
                    !r.output.contains("stalled"),
                    "healthy deadline output must not name a stall: {}",
                    r.output
                );
                assert!(
                    r.output.contains("still working") || r.output.contains("Waited"),
                    "healthy deadline must keep the normal still-running result: {}",
                    r.output
                );
                output_must_not_tell_login(&r.output);
            }
            other => panic!("Expected Result, got {other:?}"),
        }
    }

    #[test]
    fn model_retry_after_deadline_is_a_stall() {
        let snap = running_snapshot("sub-model");
        match super::super::format_subagent_snapshot_with_retry(
            &snap,
            elapsed_deadline(),
            Some(&model_retry_state()),
        ) {
            TaskOutputOutput::Result(r) => {
                assert!(r.stalled);
                assert_eq!(
                    r.retry_state.as_ref().and_then(|s| s.kind.as_deref()),
                    Some("model-retry")
                );
                assert!(
                    r.output.contains("stalled")
                        && r.output.contains("model-retry or auth retry")
                        && r.output.contains("kind=model-retry"),
                    "parent result must name the model-retry stall, got: {}",
                    r.output
                );
                output_must_not_tell_login(&r.output);
            }
            other => panic!("Expected Result, got {other:?}"),
        }
    }

    #[test]
    fn stream_resumed_after_deadline_is_not_a_stall() {
        let snap = running_snapshot("sub-stream");
        let mut retry = auth_retry_state();
        retry.phase = Some("stream_resumed".to_string());
        match super::super::format_subagent_snapshot_with_retry(
            &snap,
            elapsed_deadline(),
            Some(&retry),
        ) {
            TaskOutputOutput::Result(r) => {
                assert!(
                    !r.stalled,
                    "stream_resumed after a wait deadline is ordinary progress"
                );
                assert!(r.output.contains("retry_state"));
                assert!(
                    !r.output.contains("stalled"),
                    "live stream output must not name a stall: {}",
                    r.output
                );
                output_must_not_tell_login(&r.output);
            }
            other => panic!("Expected Result, got {other:?}"),
        }
    }

    #[test]
    fn wait_result_reason_does_not_tell_login() {
        let snap = running_snapshot("sub-reason");
        let retry = ChildRetryState {
            attempt: Some(1),
            max_retries: Some(3),
            kind: Some("auth".to_string()),
            reason: Some("Run /login to re-authenticate, then resend".to_string()),
            phase: Some("retrying".to_string()),
        };
        match super::super::format_subagent_snapshot_with_retry(
            &snap,
            elapsed_deadline(),
            Some(&retry),
        ) {
            TaskOutputOutput::Result(r) => {
                assert!(r.stalled);
                output_must_not_tell_login(&r.output);
                assert!(
                    r.output.contains("retry_state reason="),
                    "sanitized reason must still appear: {}",
                    r.output
                );
            }
            other => panic!("Expected Result, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn stalled_subagent_is_reported_to_parent_after_deadline() {
        let backend = FakeRetryChildBackend {
            snapshot: running_snapshot("sub-stall"),
            retry: Some(auth_retry_state()),
            block_delay: Duration::from_millis(40),
        };
        let result = xai_tool_runtime::Tool::run(
            &TaskOutputTool,
            test_ctx(resources_with_fake_child(backend).into_shared()),
            TaskOutputToolInput {
                task_ids: vec!["sub-stall".into()],
                timeout_ms: Some(40),
            },
        )
        .await
        .unwrap();
        match result {
            TaskOutputOutput::Result(r) => {
                assert_eq!(r.status, "running");
                assert!(
                    r.stalled,
                    "deadline plus auth retry_state must report stall"
                );
                assert!(
                    r.output.contains("stalled")
                        && r.output.contains("model-retry or auth retry")
                        && r.output.contains("wait deadline"),
                    "parent result must name the stall, got: {}",
                    r.output
                );
                let retry = r
                    .retry_state
                    .as_ref()
                    .expect("retry_state must be on the wait result");
                assert_eq!(retry.attempt, Some(1));
                assert_eq!(retry.max_retries, Some(3));
                assert_eq!(retry.kind.as_deref(), Some("auth"));
                assert_eq!(retry.phase.as_deref(), Some("retrying"));
                assert!(r.output.contains("attempt=1 of 3"), "{}", r.output);
                assert!(r.output.contains("phase=retrying"), "{}", r.output);
                assert!(!r.is_terminal(), "a stalled child is still running");
                output_must_not_tell_login(&r.output);
            }
            other => panic!("Expected Result, got {other:?}"),
        }

        let mut healthy = make_snapshot("check-remote", false, None);
        healthy.command = "just check-remote".to_string();
        let healthy_resources = resources_with_terminal(Some(healthy));
        let healthy_result = xai_tool_runtime::Tool::run(
            &TaskOutputTool,
            test_ctx(healthy_resources.into_shared()),
            TaskOutputToolInput {
                task_ids: vec!["check-remote".into()],
                timeout_ms: Some(40),
            },
        )
        .await
        .unwrap();
        match healthy_result {
            TaskOutputOutput::Result(r) => {
                assert_eq!(r.status, "running");
                assert!(
                    !r.stalled,
                    "a healthy just check-remote wait must not be a stall"
                );
                assert!(r.retry_state.is_none());
                assert!(
                    !r.output.contains("stalled"),
                    "healthy deadline output must not name a stall: {}",
                    r.output
                );
                assert!(
                    r.output.contains("still working") || r.output.contains("Waited"),
                    "healthy deadline must keep the normal still-running result: {}",
                    r.output
                );
                output_must_not_tell_login(&r.output);
            }
            other => panic!("Expected Result, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn get_command_or_subagent_output_surfaces_child_retry_state() {
        let backend = FakeRetryChildBackend {
            snapshot: running_snapshot("sub-retry"),
            retry: Some(auth_retry_state()),
            block_delay: Duration::from_millis(0),
        };
        let result = xai_tool_runtime::Tool::run(
            &TaskOutputTool,
            test_ctx(resources_with_fake_child(backend).into_shared()),
            TaskOutputToolInput {
                task_ids: vec!["sub-retry".into()],
                timeout_ms: None,
            },
        )
        .await
        .unwrap();
        match result {
            TaskOutputOutput::Result(r) => {
                assert_eq!(r.status, "running");
                assert!(
                    !r.stalled,
                    "a snapshot must surface retry_state without marking a wait-deadline stall"
                );
                let retry = r
                    .retry_state
                    .as_ref()
                    .expect("get_command_or_subagent_output must surface child retry_state");
                assert_eq!(retry.attempt, Some(1));
                assert_eq!(retry.max_retries, Some(3));
                assert_eq!(retry.kind.as_deref(), Some("auth"));
                assert_eq!(retry.phase.as_deref(), Some("retrying"));
                assert!(r.output.contains("retry_state"), "{}", r.output);
                assert!(r.output.contains("attempt=1 of 3"), "{}", r.output);
                assert!(r.output.contains("kind=auth"), "{}", r.output);
                assert!(r.output.contains("phase=retrying"), "{}", r.output);
                output_must_not_tell_login(&r.output);
            }
            other => panic!("Expected Result, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn wait_reads_retry_state_from_snapshot_when_backend_has_none() {
        let mut snapshot = running_snapshot("sub-snap");
        snapshot.retry_state = Some(auth_retry_state());
        let backend = FakeRetryChildBackend {
            snapshot,
            retry: None,
            block_delay: Duration::from_millis(40),
        };
        let result = xai_tool_runtime::Tool::run(
            &TaskOutputTool,
            test_ctx(resources_with_fake_child(backend).into_shared()),
            TaskOutputToolInput {
                task_ids: vec!["sub-snap".into()],
                timeout_ms: Some(40),
            },
        )
        .await
        .unwrap();
        match result {
            TaskOutputOutput::Result(r) => {
                assert!(
                    r.stalled,
                    "deadline plus snapshot retry_state must report stall"
                );
                let retry = r
                    .retry_state
                    .as_ref()
                    .expect("snapshot retry_state must reach the wait result");
                assert_eq!(retry.kind.as_deref(), Some("auth"));
                output_must_not_tell_login(&r.output);
            }
            other => panic!("Expected Result, got {other:?}"),
        }
    }
}
