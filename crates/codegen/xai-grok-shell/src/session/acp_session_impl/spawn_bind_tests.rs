//! Nested spawn bind-loss: L2 that cannot continue reports blocked to L1.
//!
//! GitHub issue 293 names the live bind-loss. This file names the contract.
//! Do not close that issue from these tests.

use super::{
    bind_installed_toolset, bind_installed_toolset_is_caller_reactor_only,
    live_dispatch_nested_l2_tool, nested_l2_workspace_is_bound, spawn_subagent_from_nested_l2,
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

fn wait_tool_output(result: &ToolRunResult) -> Option<&str> {
    match &result.output {
        ToolsToolOutput::TaskOutput(TaskOutputOutput::Result(inner)) => Some(inner.output.as_str()),
        _ => None,
    }
}

/// An L2 whose nested spawn fails with "call bind_local_session() first"
/// must end and send a blocked wait-tool result to L1. A mapper that only
/// this test calls is not that wire.
#[tokio::test]
async fn l2_that_cannot_continue_sends_blocked_result_to_l1() {
    let ops = xai_grok_workspace::WorkspaceOps::for_test();
    let l2 = "l2-unbound";
    assert!(
        !nested_l2_workspace_is_bound(&ops, l2),
        "this L2 has no workspace bind"
    );

    let spawn = live_dispatch_nested_l2_tool(
        &ops,
        l2,
        "spawn_subagent",
        serde_json::json!({ "prompt": "nested spawn" }),
    )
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
        !nested_l2_workspace_is_bound(&ops, l2),
        "L2 session must end so L1 does not sit with a live idle child"
    );

    let wait = live_dispatch_nested_l2_tool(
        &ops,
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

    let fail = spawn_subagent_from_nested_l2(&ops, l2)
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

    let dispatched = live_dispatch_nested_l2_tool(
        &ops,
        sid.0.as_ref(),
        "spawn_subagent",
        serde_json::json!({ "prompt": "nested spawn" }),
    )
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

    let helper = spawn_subagent_from_nested_l2(&ops, sid.0.as_ref()).await;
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
