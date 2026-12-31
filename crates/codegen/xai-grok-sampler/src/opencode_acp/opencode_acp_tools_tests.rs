//! Native OpenCode ACP tool-bridge contract (GitHub #373).
//!
//! One execute per ACP tool call id. A second execute of the same id fails this
//! test. Mock ACP over stdio JSON-RPC. No live OpenCode. No credentials.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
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
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"call-1\",\"title\":\"Read README.md\",\"kind\":\"read\",\"status\":\"pending\",\"rawInput\":{\"path\":\"README.md\"}}}}"
    emit "{\"jsonrpc\":\"2.0\",\"id\":9001,\"method\":\"session/request_permission\",\"params\":{\"sessionId\":\"sess-mock-1\",\"toolCall\":{\"toolCallId\":\"call-1\",\"title\":\"Read README.md\",\"kind\":\"read\",\"status\":\"pending\",\"rawInput\":{\"path\":\"README.md\"}},\"options\":[{\"optionId\":\"allow-once\",\"name\":\"Allow once\",\"kind\":\"allow_once\"},{\"optionId\":\"reject-once\",\"name\":\"Reject\",\"kind\":\"reject_once\"}]}}"
  elif [[ "${line}" == *'"id":9001'* || "${line}" == *'"id": 9001'* ]]; then
    if [[ "${line}" == *allow-once* || "${line}" == *'"outcome":"selected"'* || "${line}" == *'"outcome": "selected"'* ]]; then
      emit "{\"jsonrpc\":\"2.0\",\"id\":9002,\"method\":\"fs/read_text_file\",\"params\":{\"sessionId\":\"sess-mock-1\",\"path\":\"README.md\"}}"
    else
      emit "{\"jsonrpc\":\"2.0\",\"id\":${prompt_id},\"result\":{\"stopReason\":\"end_turn\"}}"
    fi
  elif [[ "${line}" == *'"id":9002'* || "${line}" == *'"id": 9002'* ]]; then
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"call-1\",\"title\":\"Read README.md\",\"kind\":\"read\",\"status\":\"completed\",\"rawInput\":{\"path\":\"README.md\"}}}}"
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"bridged\"}}}}"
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

/// Bridge tool_call + result once. A second execute of call-1 fails this test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_acp_bridges_tool_calls_and_results() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let (_dir, command) = write_mock_agent();
        let execute_counts: Arc<Mutex<HashMap<String, u32>>> = Arc::new(Mutex::new(HashMap::new()));
        let counts_for_bridge = Arc::clone(&execute_counts);
        let counts_for_assert = Arc::clone(&execute_counts);

        let mut client = OpenCodeAcpClient::spawn(OpenCodeAcpConfig {
            command,
            args: vec!["tools".into()],
            model: DEFAULT_OPENCODE_MODEL.to_string(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
        })
        .await
        .expect("mock OpenCode ACP agent should spawn over stdio")
        .with_permission_callback(Arc::new(|_req: &PermissionRequest| {
            PermissionDecision::Allow
        }))
        .with_tool_bridge(Arc::new(move |call: BridgedToolCall| {
            let mut map = counts_for_bridge.lock().expect("tool execute counts mutex");
            let count = map.entry(call.id.clone()).or_insert(0);
            *count += 1;
            if *count > 1 {
                panic!("second execute of same call id fails the test");
            }
            Ok::<_, OpenCodeAcpError>(BridgedToolResult {
                id: call.id,
                output: "README contents".to_string(),
            })
        }));

        let mut stream = client
            .prompt(RequestId::from("opencode-acp-tools"), "read the readme")
            .await
            .expect("session/prompt against the mock agent");

        let mut saw_call = false;
        let mut saw_result = false;
        while let Some(ev) = stream.next().await {
            match ev {
                SamplingEvent::ToolCallDelta {
                    id: Some(id), name, ..
                } if id == "call-1" => {
                    saw_call = true;
                    if let Some(name) = name {
                        assert!(
                            name.to_ascii_lowercase().contains("read"),
                            "bridged tool name was {name}"
                        );
                    }
                }
                SamplingEvent::BackendToolCallStarted { call_id, .. } if call_id == "call-1" => {
                    saw_call = true;
                }
                SamplingEvent::BackendToolCallCompleted { call_id, .. } if call_id == "call-1" => {
                    saw_result = true;
                }
                SamplingEvent::Failed { error, .. } => {
                    panic!("tool bridge contract must not fail: {error:?}");
                }
                SamplingEvent::Completed { .. } => break,
                _ => {}
            }
        }

        let counts = counts_for_assert.lock().expect("tool execute counts mutex");
        let call_1 = counts.get("call-1").copied().unwrap_or(0);
        assert_eq!(
            call_1, 1,
            "bridged path must execute call-1 once, got {counts:?}"
        );
        assert!(
            saw_call,
            "expected ToolCallDelta or BackendToolCallStarted for call-1"
        );
        assert!(
            saw_result,
            "expected BackendToolCallCompleted for call-1 after the bridged result"
        );
    })
    .await
    .expect("opencode_acp_bridges_tool_calls_and_results timed out");
}
