//! Nested spawn bind-loss: L2 that cannot continue reports blocked to L1.
//!
//! GitHub issue 293 names the live bind-loss. This file names the contract.
//! Do not close that issue from these tests.

use super::{
    SpawnParentResultKind, bind_installed_toolset, bind_installed_toolset_is_caller_reactor_only,
    live_dispatch_nested_l2_tool, nested_l2_workspace_is_bound, parent_result_for_spawn_error,
    spawn_subagent_from_nested_l2,
};
use agent_client_protocol::v1::schema as acp;
use std::sync::Arc;
use xai_grok_tools::types::output::{ToolOutput as ToolsToolOutput, ToolRunResult};
use xai_tool_types::TaskOutputOutput;

fn wait_tool_status(result: &ToolRunResult) -> Option<&str> {
    match &result.output {
        ToolsToolOutput::TaskOutput(TaskOutputOutput::Result(inner)) => Some(inner.status.as_str()),
        _ => None,
    }
}

/// A real spawn call: the bind tests below used to pass a placeholder
/// prompt, which hid GitHub issue 307. They now pass the arguments a model
/// would send.
fn real_spawn_args() -> serde_json::Value {
    serde_json::json!({
        "prompt": "You are L3-example-bind. Run the named test against example-host fixtures and report.",
        "description": "L3 example bind check",
        "subagent_type": "explore",
    })
}

fn wait_tool_output(result: &ToolRunResult) -> Option<&str> {
    match &result.output {
        ToolsToolOutput::TaskOutput(TaskOutputOutput::Result(inner)) => Some(inner.output.as_str()),
        _ => None,
    }
}

/// An L2 whose nested spawn cannot continue must end and send a blocked
/// wait-tool result to L1. Live bind-loss is: the session was bound, then
/// `session not found`. Spawn-time unbound is not enough.
#[tokio::test]
async fn l2_that_cannot_continue_sends_blocked_result_to_l1() {
    assert_eq!(
        parent_result_for_spawn_error("call bind_local_session() first").kind,
        SpawnParentResultKind::Blocked,
        "bind-first stays blocked"
    );
    assert_eq!(
        parent_result_for_spawn_error("workspace session not found: l2-lost").kind,
        SpawnParentResultKind::Blocked,
        "workspace session not found after a live bind must be blocked, not failed"
    );
    assert_eq!(
        parent_result_for_spawn_error("session not found: l2-lost").kind,
        SpawnParentResultKind::Blocked,
        "session not found after a live bind must be blocked, not failed"
    );
    assert_eq!(
        parent_result_for_spawn_error("recorded_spawn: test backend recorded the spawn").kind,
        SpawnParentResultKind::Failed,
        "other spawn errors stay failed"
    );

    let ops = xai_grok_workspace::WorkspaceOps::for_test();
    let sid = acp::SessionId::new("l2-live-bind-loss");
    let cwd = std::env::temp_dir();
    let toolset = Arc::new(xai_grok_tools::registry::types::FinalizedToolset::empty_for_test());
    let hunk = xai_hunk_tracker::HunkTrackerHandle::noop();
    let bound = bind_installed_toolset(&ops, &sid, &cwd, &hunk, &toolset);
    assert!(
        bound.is_some(),
        "live bind-loss starts from a bound nested L2"
    );
    assert!(
        nested_l2_workspace_is_bound(&ops, sid.0.as_ref()),
        "the L2 was bound before bind-loss"
    );
    ops.end_local_session(sid.0.as_ref());
    assert!(
        !nested_l2_workspace_is_bound(&ops, sid.0.as_ref()),
        "after bind-loss the workspace session is gone"
    );

    let spawn =
        live_dispatch_nested_l2_tool(&ops, sid.0.as_ref(), "spawn_subagent", real_spawn_args())
            .await
            .expect(
                "live bind-loss spawn must return a wait-tool result on the live dispatch path",
            );
    assert_eq!(
        wait_tool_status(&spawn),
        Some("blocked"),
        "live spawn_subagent after bind-loss is a blocked wait-tool result, got {spawn:?}"
    );
    assert!(
        wait_tool_output(&spawn).is_some_and(|m| m.contains("session not found")),
        "blocked spawn result keeps the session-not-found error text, got {spawn:?}"
    );
    assert!(
        !nested_l2_workspace_is_bound(&ops, sid.0.as_ref()),
        "L2 session must end so L1 does not sit with a live idle child"
    );

    let wait = live_dispatch_nested_l2_tool(
        &ops,
        sid.0.as_ref(),
        "get_command_or_subagent_output",
        serde_json::json!({ "task_ids": ["l2-live-bind-loss"] }),
    )
    .await
    .expect("L1 wait-tool finish must return blocked on live bind-loss, not hang");
    assert_eq!(
        wait_tool_status(&wait),
        Some("blocked"),
        "L1 get_command_or_subagent_output is blocked, got {wait:?}"
    );
    assert!(
        wait_tool_output(&wait).is_some_and(|m| m.contains("session not found")),
        "wait-tool blocked result must keep the session-not-found error text, got {wait:?}"
    );

    let fail =
        spawn_subagent_from_nested_l2(&ops, sid.0.as_ref(), real_spawn_args(), Default::default())
            .await
            .expect_err("live bind-loss nested spawn still ends the L2 on the workspace path");
    assert!(
        fail.spawn_dispatched,
        "bind-loss must dispatch spawn_subagent, not skip call_tool"
    );
    assert!(
        fail.l2_session_ended,
        "L2 session must end so L1 does not sit with a live idle child"
    );
    assert_eq!(fail.parent.kind, SpawnParentResultKind::Blocked);
    assert!(
        fail.wait_tool.message.contains("session not found"),
        "workspace path bind-loss keeps session-not-found text, got {:?}",
        fail.wait_tool.message
    );

    let ops_unbound = xai_grok_workspace::WorkspaceOps::for_test();
    let l2 = "l2-unbound";
    assert!(
        !nested_l2_workspace_is_bound(&ops_unbound, l2),
        "this L2 has no workspace bind"
    );

    let spawn = live_dispatch_nested_l2_tool(&ops_unbound, l2, "spawn_subagent", real_spawn_args())
        .await
        .expect("bind-first spawn must return a wait-tool result on the live dispatch path");
    assert_eq!(
        wait_tool_status(&spawn),
        Some("blocked"),
        "live spawn_subagent bind-first is a blocked wait-tool result, got {spawn:?}"
    );
    assert!(
        wait_tool_output(&spawn).is_some_and(|m| m.contains("call bind_local_session() first")),
        "blocked spawn result keeps the bind-first error text, got {spawn:?}"
    );
    assert!(
        !nested_l2_workspace_is_bound(&ops_unbound, l2),
        "L2 session must end so L1 does not sit with a live idle child"
    );

    let wait = live_dispatch_nested_l2_tool(
        &ops_unbound,
        l2,
        "get_command_or_subagent_output",
        serde_json::json!({ "task_ids": ["l2-unbound"] }),
    )
    .await
    .expect("L1 wait-tool finish must return blocked on bind-first, not hang");
    assert_eq!(
        wait_tool_status(&wait),
        Some("blocked"),
        "L1 get_command_or_subagent_output is blocked, got {wait:?}"
    );
    assert!(
        wait_tool_output(&wait).is_some_and(|m| m.contains("call bind_local_session() first")),
        "wait-tool blocked result must keep the bind-first error text, got {wait:?}"
    );

    let fail =
        spawn_subagent_from_nested_l2(&ops_unbound, l2, real_spawn_args(), Default::default())
            .await
            .expect_err("unbound nested spawn still ends the L2 on the workspace path");
    assert!(
        fail.spawn_dispatched,
        "bind-first must dispatch spawn_subagent, not skip call_tool"
    );
    assert!(
        fail.l2_session_ended,
        "L2 session must end so L1 does not sit with a live idle child"
    );
}

/// Nested L2 keeps the workspace binding it needs to spawn. Bind-loss was
/// not traced live in this pass; the test still names the contract.
/// Follow-up: GitHub issue 293 (do not close from this land).
#[tokio::test]
async fn nested_l2_keeps_its_workspace_binding_for_spawn() {
    assert!(
        bind_installed_toolset_is_caller_reactor_only(),
        "bind_installed_toolset must not start a process-wide Tokio runtime; a Tokio test supplies the caller reactor"
    );
    let ops = xai_grok_workspace::WorkspaceOps::for_test();
    let sid = acp::SessionId::new("l2-nested-keep-bind");
    let cwd = std::env::temp_dir();
    let toolset = Arc::new(xai_grok_tools::registry::types::FinalizedToolset::empty_for_test());
    let hunk = xai_hunk_tracker::HunkTrackerHandle::noop();
    let bound = bind_installed_toolset(&ops, &sid, &cwd, &hunk, &toolset);
    assert!(
        bound.is_some(),
        "nested L2 bind_installed_toolset must take a local binding"
    );
    assert!(
        nested_l2_workspace_is_bound(&ops, sid.0.as_ref()),
        "a nested L2 that still has its workspace bind must be allowed to spawn"
    );

    let dispatched =
        live_dispatch_nested_l2_tool(&ops, sid.0.as_ref(), "spawn_subagent", real_spawn_args())
            .await;
    assert!(
        nested_l2_workspace_is_bound(&ops, sid.0.as_ref()),
        "keep-bind must still have the workspace session after spawn dispatch"
    );
    match dispatched {
        Ok(_) => {}
        Err(err) => {
            let detail = err.to_string();
            assert!(
                !detail.contains("bind_local_session() first"),
                "keep-bind must dispatch spawn_subagent through the existing bind, got {detail}"
            );
            assert!(
                detail.contains("spawn_subagent"),
                "keep-bind spawn must actually dispatch spawn_subagent, got {detail}"
            );
        }
    }

    let helper =
        spawn_subagent_from_nested_l2(&ops, sid.0.as_ref(), real_spawn_args(), Default::default())
            .await;
    assert!(
        nested_l2_workspace_is_bound(&ops, sid.0.as_ref()),
        "helper spawn through the bind must not drop the workspace session"
    );
    match helper {
        Ok(ok) => {
            assert!(
                ok.spawn_dispatched,
                "keep-bind must dispatch spawn_subagent, not return Ok without spawn"
            );
        }
        Err(fail) => {
            assert!(
                fail.spawn_dispatched,
                "keep-bind must dispatch spawn_subagent, not skip call_tool"
            );
            assert!(
                !fail
                    .wait_tool
                    .message
                    .contains("bind_local_session() first"),
                "keep-bind error is not bind-first, got {:?}",
                fail.wait_tool.message
            );
        }
    }
}

/// Records every spawn request the task tool hands the backend, then refuses
/// so no child session starts.
#[derive(Default)]
struct RecordingSpawnBackend {
    requests: std::sync::Mutex<
        Vec<xai_grok_tools::implementations::grok_build::task::types::SubagentRequest>,
    >,
}

impl RecordingSpawnBackend {
    fn requests(
        &self,
    ) -> Vec<xai_grok_tools::implementations::grok_build::task::types::SubagentRequest> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

#[async_trait::async_trait]
impl xai_grok_tools::implementations::grok_build::task::backend::SubagentBackend
    for RecordingSpawnBackend
{
    async fn spawn(
        &self,
        request: xai_grok_tools::implementations::grok_build::task::types::SubagentRequest,
        _registered_tx: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> Result<
        xai_grok_tools::implementations::grok_build::task::types::SubagentResult,
        xai_tool_runtime::ToolError,
    > {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(request);
        Err(xai_tool_runtime::ToolError::custom(
            "recorded_spawn",
            "test backend recorded the spawn and started no child",
        ))
    }

    async fn query(
        &self,
        _id: &str,
        _block: bool,
        _timeout_ms: Option<u64>,
    ) -> Option<xai_grok_tools::implementations::grok_build::task::types::SubagentSnapshot> {
        None
    }

    async fn cancel(
        &self,
        _id: &str,
    ) -> xai_grok_tools::implementations::grok_build::task::types::SubagentCancelOutcome {
        xai_grok_tools::implementations::grok_build::task::types::SubagentCancelOutcome::NotFound
    }

    async fn validate_type(
        &self,
        _subagent_type: &str,
        _parent_session_id: &str,
    ) -> xai_grok_tools::implementations::grok_build::task::types::SubagentValidateTypeOutcome {
        xai_grok_tools::implementations::grok_build::task::types::SubagentValidateTypeOutcome::Ok
    }

    async fn describe_subagent_type(
        &self,
        _subagent_type: &str,
        _harness_agent_type: Option<&str>,
        _parent_session_id: &str,
    ) -> xai_grok_tools::implementations::grok_build::task::types::SubagentDescribeOutcome {
        xai_grok_tools::implementations::grok_build::task::types::SubagentDescribeOutcome::Unavailable
    }
}

/// GitHub issue 307. A spawn_subagent call on the live dispatch path must
/// hand the child the caller's own prompt, description and subagent_type,
/// not a placeholder. The bind tests above pass a placeholder themselves
/// and never look at what the child receives, so they could not see this.
#[tokio::test]
async fn a_nested_spawn_passes_the_callers_prompt_and_description_to_the_child() {
    use xai_grok_tools::implementations::grok_build::kill_task::KillTaskTool;
    use xai_grok_tools::implementations::grok_build::task::TaskTool;
    use xai_grok_tools::implementations::grok_build::task::backend::SubagentBackendResource;
    use xai_grok_tools::implementations::grok_build::task::types::{
        MaxSubagentDepth, SessionIdResource, SubagentDepthCounter,
    };
    use xai_grok_tools::implementations::grok_build::task_output::TaskOutputTool;
    use xai_grok_tools::registry::types::ToolConfig;

    let agent = crate::session::acp_session::support::test_agent_with_tools(vec![
        // Same model-facing names production advertises (xai-grok-agent config.rs task_tool_config).
        ToolConfig::for_tool::<TaskTool>()
            .with_name("spawn_subagent")
            .with_param_rename("run_in_background", "background"),
        ToolConfig::for_tool::<TaskOutputTool>().with_name("get_command_or_subagent_output"),
        ToolConfig::for_tool::<KillTaskTool>(),
    ])
    .await;
    let ops = xai_grok_workspace::WorkspaceOps::for_test();
    let l2 = acp::SessionId::new("l2-real-spawn-args");
    let toolset = agent.tool_bridge().toolset();
    let hunk = xai_hunk_tracker::HunkTrackerHandle::noop();
    assert!(
        bind_installed_toolset(&ops, &l2, &std::env::temp_dir(), &hunk, &toolset).is_some(),
        "the L2 test session must bind its toolset"
    );
    let backend = Arc::new(RecordingSpawnBackend::default());
    let bridge = agent.tool_bridge();
    bridge
        .update_resource(SubagentBackendResource(backend.clone()))
        .await;
    bridge.update_resource(SubagentDepthCounter(1)).await;
    bridge.update_resource(MaxSubagentDepth(2)).await;
    bridge
        .update_resource(SessionIdResource(l2.0.to_string()))
        .await;

    let prompt = "You are L3-example-tests. Write the named test first against example-host fixtures, run it red, then report.";
    let description = "L3 example contract tests";
    let dispatched = live_dispatch_nested_l2_tool(
        &ops,
        l2.0.as_ref(),
        "spawn_subagent",
        serde_json::json!({
            "prompt": prompt,
            "description": description,
            "subagent_type": "explore",
            "background": true,
        }),
    )
    .await;

    let seen = backend.requests();
    assert_eq!(
        seen.len(),
        1,
        "spawn_subagent must reach the backend exactly once, got {} requests; dispatch returned {dispatched:?}",
        seen.len()
    );
    let child = &seen[0];
    assert!(
        child.prompt.contains(prompt),
        "the child must receive the caller's prompt, got {:?}",
        child.prompt
    );
    assert!(
        !child.prompt.contains("nested spawn"),
        "the child prompt must not be the placeholder, got {:?}",
        child.prompt
    );
    assert_eq!(
        child.description, description,
        "the child must receive the caller's description"
    );
    assert_eq!(
        child.subagent_type, "explore",
        "the child must receive the caller's subagent_type"
    );
    assert!(
        child.run_in_background,
        "the caller's run_in_background must reach the child request"
    );
    assert_eq!(
        child.parent_session_id,
        l2.0.as_ref(),
        "the spawner is the L2 session"
    );
}

/// Structured Hierarchical Subagents (spec 0016): L3s never spawn and there
/// is no L4. Now that the live dispatch path forwards the caller's real
/// arguments (GitHub issue 307), an L3's spawn_subagent call on that path
/// must still be refused before it reaches the backend.
#[tokio::test]
async fn an_l3_spawn_on_the_live_dispatch_path_is_refused_there_is_no_l4() {
    use xai_grok_tools::implementations::grok_build::kill_task::KillTaskTool;
    use xai_grok_tools::implementations::grok_build::task::TaskTool;
    use xai_grok_tools::implementations::grok_build::task::backend::SubagentBackendResource;
    use xai_grok_tools::implementations::grok_build::task::types::{
        MaxSubagentDepth, SessionIdResource, SubagentDepthCounter,
    };
    use xai_grok_tools::implementations::grok_build::task_output::TaskOutputTool;
    use xai_grok_tools::registry::types::ToolConfig;

    let agent = crate::session::acp_session::support::test_agent_with_tools(vec![
        ToolConfig::for_tool::<TaskTool>()
            .with_name("spawn_subagent")
            .with_param_rename("run_in_background", "background"),
        ToolConfig::for_tool::<TaskOutputTool>().with_name("get_command_or_subagent_output"),
        ToolConfig::for_tool::<KillTaskTool>(),
    ])
    .await;
    let ops = xai_grok_workspace::WorkspaceOps::for_test();
    let l3 = acp::SessionId::new("l3-must-not-spawn");
    let toolset = agent.tool_bridge().toolset();
    let hunk = xai_hunk_tracker::HunkTrackerHandle::noop();
    assert!(
        bind_installed_toolset(&ops, &l3, &std::env::temp_dir(), &hunk, &toolset).is_some(),
        "the L3 test session must bind its toolset"
    );
    let backend = Arc::new(RecordingSpawnBackend::default());
    let bridge = agent.tool_bridge();
    bridge
        .update_resource(SubagentBackendResource(backend.clone()))
        .await;
    bridge.update_resource(SubagentDepthCounter(2)).await;
    bridge.update_resource(MaxSubagentDepth(2)).await;
    bridge
        .update_resource(SessionIdResource(l3.0.to_string()))
        .await;

    let dispatched =
        live_dispatch_nested_l2_tool(&ops, l3.0.as_ref(), "spawn_subagent", real_spawn_args())
            .await;

    assert!(
        backend.requests().is_empty(),
        "an L3 spawn must never reach the backend, got {:?}",
        backend.requests()
    );
    let err = dispatched.expect_err("an L3 spawn_subagent call must be refused");
    assert!(
        err.to_string().contains("depth limit exceeded"),
        "an L3 spawn is refused on depth (no L4), got {err}"
    );
}
