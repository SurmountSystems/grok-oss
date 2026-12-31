//! Native OpenCode ACP permission contract (GitHub #373).
//!
//! Approve runs the bridged path. Deny does not execute. The permission
//! callback is consulted. Mock ACP over stdio JSON-RPC. No live OpenCode.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use futures_util::StreamExt;

use super::{
    BridgedToolCall, BridgedToolResult, DEFAULT_OPENCODE_MODEL, OpenCodeAcpClient,
    OpenCodeAcpConfig, OpenCodeAcpError, PermissionDecision, PermissionRequest,
};
use crate::events::SamplingEvent;
use crate::types::RequestId;

const MOCK_AGENT: &str = r#"#!/usr/bin/env bash
set -u
scenario="${1:-allow}"
emit() {
  printf '%s\n' "$1" | dd of=/proc/self/fd/1 bs=1 status=none 2>/dev/null || printf '%s\n' "$1"
}
json_id() {
  local n s
  n=$(printf '%s' "$1" | sed -n 's/.*"id"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' | head -n 1)
  if [[ -n "${n}" ]]; then
    printf '%s' "${n}"
    return
  fi
  s=$(printf '%s' "$1" | sed -n 's/.*"id"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
  if [[ -n "${s}" ]]; then
    printf '"%s"' "${s}"
    return
  fi
  printf '1'
}
prompt_id=""
while IFS= read -r line || [[ -n "${line}" ]]; do
  if [[ "${line}" == *'"method":"initialize"'* || "${line}" == *'"method": "initialize"'* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{},\"agentInfo\":{\"name\":\"opencode\",\"version\":\"0.0.0\"},\"authMethods\":[]}}"
  elif [[ "${line}" == *session/new* || "${line}" == *session/load* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{\"sessionId\":\"sess-mock-1\"}}"
  elif [[ "${line}" == *session/set_model* || "${line}" == *session/set_mode* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{}}"
  elif [[ "${line}" == *session/prompt* ]]; then
    prompt_id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"call-perm-1\",\"title\":\"Read README.md\",\"kind\":\"read\",\"status\":\"pending\",\"rawInput\":{\"path\":\"README.md\"}}}}"
    emit "{\"jsonrpc\":\"2.0\",\"id\":9101,\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"sess-mock-1\",\"toolCall\":{\"toolCallId\":\"call-perm-1\",\"title\":\"Read README.md\",\"kind\":\"read\",\"status\":\"pending\",\"rawInput\":{\"path\":\"README.md\"}},\"options\":[{\"optionId\":\"allow-once\",\"name\":\"Allow once\",\"kind\":\"allow_once\"},{\"optionId\":\"reject-once\",\"name\":\"Reject\",\"kind\":\"reject_once\"}]}}"
  elif [[ "${line}" == *'"id":9101'* || "${line}" == *'"id": 9101'* ]]; then
    if [[ "${scenario}" == allow && ( "${line}" == *allow-once* || "${line}" == *'"allow":true'* ) ]]; then
      emit "{\"jsonrpc\":\"2.0\",\"id\":9102,\"method\":\"fs/read_text_file\",\"params\":{\"sessionId\":\"sess-mock-1\",\"path\":\"README.md\"}}"
    else
      emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"denied\"}}}}"
      emit "{\"jsonrpc\":\"2.0\",\"id\":${prompt_id},\"result\":{\"stopReason\":\"end_turn\"}}"
    fi
  elif [[ "${line}" == *'"id":9102'* || "${line}" == *'"id": 9102'* ]]; then
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"call-perm-1\",\"title\":\"Read README.md\",\"kind\":\"read\",\"status\":\"completed\"}}}"
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"approved\"}}}}"
    emit "{\"jsonrpc\":\"2.0\",\"id\":${prompt_id},\"result\":{\"stopReason\":\"end_turn\"}}"
  fi
done
"#;

fn write_mock_agent() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir for mock ACP agent");
    let path = dir.path().join("mock-opencode-acp");
    std::fs::write(&path, MOCK_AGENT).expect("write mock ACP agent");
    let mut perms = std::fs::metadata(&path)
        .expect("mock agent metadata")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&path, perms).expect("chmod mock ACP agent");
    (dir, path)
}

fn config(command: PathBuf, scenario: &str) -> OpenCodeAcpConfig {
    OpenCodeAcpConfig {
        command,
        args: vec![scenario.into()],
        model: DEFAULT_OPENCODE_MODEL.to_string(),
        cwd: std::env::temp_dir(),
        env: vec![("OPENCODE_ACP_MOCK_SCENARIO".into(), scenario.into())],
    }
}

async fn drain_turn(client: &mut OpenCodeAcpClient, rid: &str) {
    let mut stream = client
        .prompt(RequestId::from(rid), "need a file")
        .await
        .expect("session/prompt against the mock agent");
    while let Some(ev) = stream.next().await {
        if matches!(
            ev,
            SamplingEvent::Completed { .. } | SamplingEvent::Failed { .. }
        ) {
            break;
        }
    }
}

/// Approve runs the bridged path. Deny does not execute. Callback is consulted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_acp_permission_approval_and_denial() {
    tokio::time::timeout(Duration::from_secs(25), async {
        let (_dir, command) = write_mock_agent();

        let allow_consulted = Arc::new(AtomicBool::new(false));
        let allow_executes = Arc::new(AtomicU32::new(0));
        let allow_flag = Arc::clone(&allow_consulted);
        let allow_count = Arc::clone(&allow_executes);
        let mut allow_client = OpenCodeAcpClient::spawn(config(command.clone(), "allow"))
            .await
            .expect("allow mock should spawn")
            .with_permission_callback(Arc::new(move |_req: &PermissionRequest| {
                allow_flag.store(true, Ordering::SeqCst);
                PermissionDecision::Allow
            }))
            .with_tool_bridge(Arc::new(move |call: BridgedToolCall| {
                allow_count.fetch_add(1, Ordering::SeqCst);
                Ok::<_, OpenCodeAcpError>(BridgedToolResult {
                    id: call.id,
                    output: "ok".to_string(),
                })
            }));
        drain_turn(&mut allow_client, "opencode-acp-perm-allow").await;
        assert!(
            allow_consulted.load(Ordering::SeqCst),
            "approve path must consult the permission callback"
        );
        assert_eq!(
            allow_executes.load(Ordering::SeqCst),
            1,
            "approve must run the bridged execute path once"
        );

        let deny_consulted = Arc::new(AtomicBool::new(false));
        let deny_executes = Arc::new(AtomicU32::new(0));
        let deny_flag = Arc::clone(&deny_consulted);
        let deny_count = Arc::clone(&deny_executes);
        let mut deny_client = OpenCodeAcpClient::spawn(config(command, "deny"))
            .await
            .expect("deny mock should spawn")
            .with_permission_callback(Arc::new(move |_req: &PermissionRequest| {
                deny_flag.store(true, Ordering::SeqCst);
                PermissionDecision::Deny
            }))
            .with_tool_bridge(Arc::new(move |call: BridgedToolCall| {
                deny_count.fetch_add(1, Ordering::SeqCst);
                panic!(
                    "deny must not execute the bridged tool, got call {}",
                    call.id
                );
            }));
        drain_turn(&mut deny_client, "opencode-acp-perm-deny").await;
        assert!(
            deny_consulted.load(Ordering::SeqCst),
            "deny path must consult the permission callback"
        );
        assert_eq!(
            deny_executes.load(Ordering::SeqCst),
            0,
            "deny must not execute the bridged tool"
        );
    })
    .await
    .expect("opencode_acp_permission_approval_and_denial timed out");
}
