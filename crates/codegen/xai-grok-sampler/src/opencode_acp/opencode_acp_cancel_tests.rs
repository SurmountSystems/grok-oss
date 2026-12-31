//! Native OpenCode ACP cancel and child-reap contract (GitHub #373).
//!
//! Cancel stops the turn. The OpenCode ACP child must be reaped, not left as a
//! zombie. Mock ACP over stdio JSON-RPC. No live OpenCode. No credentials.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures_util::StreamExt;

use super::{DEFAULT_OPENCODE_MODEL, OpenCodeAcpClient, OpenCodeAcpConfig};
use crate::events::{SamplingChannel, SamplingEvent};
use crate::types::RequestId;

const MOCK_AGENT: &str = r#"#!/usr/bin/env bash
set -u
trap 'exit 0' TERM INT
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
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"agent_thought_chunk\",\"content\":{\"type\":\"text\",\"text\":\"working\"}}}}"
    while IFS= read -r line || [[ -n "${line}" ]]; do
      if [[ "${line}" == *session/cancel* ]]; then
        emit "{\"jsonrpc\":\"2.0\",\"id\":${prompt_id},\"result\":{\"stopReason\":\"cancelled\"}}"
        exit 0
      fi
    done
    exit 0
  elif [[ "${line}" == *session/cancel* ]]; then
    if [[ -n "${prompt_id}" ]]; then
      emit "{\"jsonrpc\":\"2.0\",\"id\":${prompt_id},\"result\":{\"stopReason\":\"cancelled\"}}"
    fi
    exit 0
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

fn child_fully_reaped(pid: u32) -> bool {
    !std::path::Path::new(&format!("/proc/{pid}")).exists()
}

fn child_is_zombie(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    matches!(stat.split_whitespace().nth(2), Some("Z"))
}

/// Cancel stops the in-flight turn and reaps the OpenCode ACP child.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_acp_cancellation_and_child_cleanup() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let (_dir, command) = write_mock_agent();
        let mut client = OpenCodeAcpClient::spawn(OpenCodeAcpConfig {
            command,
            args: vec!["cancel".into()],
            model: DEFAULT_OPENCODE_MODEL.to_string(),
            cwd: std::env::temp_dir(),
            env: Vec::new(),
        })
        .await
        .expect("mock OpenCode ACP agent should spawn over stdio");

        let pid = client
            .child_pid()
            .expect("spawned ACP child must expose a pid");
        assert!(
            !child_fully_reaped(pid),
            "child {pid} must be alive before cancel"
        );

        let mut stream = client
            .prompt(RequestId::from("opencode-acp-cancel"), "think for a while")
            .await
            .expect("session/prompt against the mock agent");

        let mut text_after_cancel = Vec::new();
        let mut terminal = false;

        let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("first thinking delta should arrive")
            .expect("stream ended before thinking");
        let saw_thinking = match first {
            SamplingEvent::ChannelToken {
                channel: SamplingChannel::Reasoning,
                text,
                ..
            } if text.contains("working") => true,
            other => {
                if let SamplingEvent::ChannelToken {
                    channel: SamplingChannel::Reasoning,
                    ..
                } = &other
                {
                    true
                } else {
                    panic!("expected reasoning delta before cancel, got {other:?}");
                }
            }
        };

        client
            .cancel()
            .await
            .expect("session/cancel must be sent to the child");

        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(400), stream.next()).await {
                Ok(Some(SamplingEvent::Completed { .. }))
                | Ok(Some(SamplingEvent::Failed { .. }))
                | Ok(None) => {
                    terminal = true;
                    break;
                }
                Ok(Some(SamplingEvent::ChannelToken {
                    channel: SamplingChannel::Text,
                    text,
                    ..
                })) if !text.is_empty() => {
                    text_after_cancel.push(text);
                }
                Ok(Some(_)) => {}
                Err(_) => {
                    if child_fully_reaped(pid) {
                        terminal = true;
                        break;
                    }
                }
            }
        }

        assert!(
            saw_thinking,
            "cancel test must observe thinking before cancel"
        );
        assert!(
            text_after_cancel.is_empty(),
            "cancel must stop the turn; later text was {text_after_cancel:?}"
        );
        assert!(
            terminal,
            "cancel must end the prompt stream (Completed, Failed, or closed)"
        );

        let reap_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < reap_deadline && !child_fully_reaped(pid) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            !child_is_zombie(pid),
            "child {pid} must not remain a zombie; waitpid/reap it"
        );
        assert!(
            child_fully_reaped(pid),
            "child {pid} must be reaped after cancel"
        );
    })
    .await
    .expect("opencode_acp_cancellation_and_child_cleanup timed out");
}
