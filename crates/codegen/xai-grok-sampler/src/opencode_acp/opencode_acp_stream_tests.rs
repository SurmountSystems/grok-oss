//! Native OpenCode ACP stream contract (GitHub #373).
//!
//! Deltas must become [`SamplingEvent::ChannelToken`] as each `session/update`
//! arrives, not only when `session/prompt` returns. Mock ACP over stdio JSON-RPC.
//! No live OpenCode. No credentials.
//!
//! Expected product API (L3-stdio / L3-stream-tools):
//! `OpenCodeAcpClient::spawn`, `prompt`, `DEFAULT_OPENCODE_MODEL`.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use futures_util::StreamExt;

use super::{DEFAULT_OPENCODE_MODEL, OpenCodeAcpClient, OpenCodeAcpConfig};
use crate::events::{SamplingChannel, SamplingEvent};
use crate::types::RequestId;

const MOCK_AGENT: &str = r#"#!/usr/bin/env bash
set -u
scenario="${1:-stream}"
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
while IFS= read -r line || [[ -n "${line}" ]]; do
  if [[ "${line}" == *'"method":"initialize"'* || "${line}" == *'"method": "initialize"'* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{\"loadSession\":false,\"promptCapabilities\":{\"image\":false,\"audio\":false,\"embeddedContext\":false}},\"agentInfo\":{\"name\":\"opencode\",\"version\":\"0.0.0\"},\"authMethods\":[]}}"
  elif [[ "${line}" == *session/new* || "${line}" == *session/load* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{\"sessionId\":\"sess-mock-1\"}}"
  elif [[ "${line}" == *session/set_model* || "${line}" == *session/set_mode* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{}}"
  elif [[ "${line}" == *session/prompt* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"agent_thought_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Hmm\"}}}}"
    sleep 0.5
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"Hel\"}}}}"
    sleep 0.5
    emit "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"sess-mock-1\",\"update\":{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"lo\"}}}}"
    sleep 0.5
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{\"stopReason\":\"end_turn\"}}"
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

fn spawn_config(command: PathBuf) -> OpenCodeAcpConfig {
    OpenCodeAcpConfig {
        command,
        args: vec!["stream".into()],
        model: DEFAULT_OPENCODE_MODEL.to_string(),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
    }
}

fn nth_token<'a>(tokens: &[&'a str], i: usize) -> &'a str {
    match tokens.get(i) {
        Some(t) => t,
        None => panic!(
            "expected text delta {i}, got {} deltas: {tokens:?}",
            tokens.len()
        ),
    }
}

/// Thinking and text must be emitted as they arrive, not buffered until `session/prompt` returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_acp_streams_text_and_thinking_deltas() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let (_dir, command) = write_mock_agent();
        let mut client = OpenCodeAcpClient::spawn(spawn_config(command))
            .await
            .expect("mock OpenCode ACP agent should spawn over stdio");
        let rid = RequestId::from("opencode-acp-stream");
        let mut stream = client
            .prompt(rid, "stream please")
            .await
            .expect("session/prompt against the mock agent");

        let t0 = Instant::now();
        let mut t_think: Option<Duration> = None;
        let mut t_hel: Option<Duration> = None;
        let mut t_lo: Option<Duration> = None;
        let mut t_done: Option<Duration> = None;
        let mut text_tokens: Vec<String> = Vec::new();
        let mut thinking_tokens: Vec<String> = Vec::new();

        while let Some(ev) = stream.next().await {
            let elapsed = t0.elapsed();
            match ev {
                SamplingEvent::ChannelToken {
                    channel: SamplingChannel::Reasoning,
                    text,
                    ..
                } => {
                    thinking_tokens.push(text.clone());
                    if text.contains("Hmm") && t_think.is_none() {
                        t_think = Some(elapsed);
                    }
                    assert!(
                        t_done.is_none(),
                        "thinking delta arrived after the turn ended; client buffered until session/prompt returned"
                    );
                }
                SamplingEvent::ChannelToken {
                    channel: SamplingChannel::Text,
                    text,
                    ..
                } => {
                    text_tokens.push(text.clone());
                    if text == "Hel" && t_hel.is_none() {
                        t_hel = Some(elapsed);
                    }
                    if text == "lo" && t_lo.is_none() {
                        t_lo = Some(elapsed);
                    }
                    if text == "Hello" {
                        panic!(
                            "client coalesced text into one Hello at the end; deltas must be Hel then lo as they arrive"
                        );
                    }
                    assert!(
                        t_done.is_none(),
                        "text delta arrived after the turn ended; client buffered until session/prompt returned"
                    );
                }
                SamplingEvent::Completed { .. } => {
                    t_done = Some(elapsed);
                    break;
                }
                SamplingEvent::Failed { error, .. } => {
                    panic!("stream contract must not fail: {error:?}");
                }
                _ => {}
            }
        }

        let t_think = t_think.expect("expected a reasoning ChannelToken for Hmm before the turn ended");
        let t_hel = t_hel.expect("expected a text ChannelToken for Hel before the turn ended");
        let t_lo = t_lo.expect("expected a text ChannelToken for lo before the turn ended");
        let t_done = t_done.expect("expected Completed after the mock session/prompt result");

        assert!(
            t_hel >= t_think + Duration::from_millis(200),
            "Hel arrived {t_hel:?} after start, thinking at {t_think:?}; Hel must not share the thinking burst (mock sleeps 500ms)"
        );
        assert!(
            t_lo >= t_hel + Duration::from_millis(200),
            "lo arrived {t_lo:?} after start, Hel at {t_hel:?}; text deltas must not be coalesced"
        );
        assert!(
            t_done >= t_lo + Duration::from_millis(200),
            "Completed at {t_done:?} too close to last text at {t_lo:?}; prompt RPC result is after the last delta"
        );

        let text_refs: Vec<&str> = text_tokens.iter().map(String::as_str).collect();
        assert_eq!(nth_token(&text_refs, 0), "Hel");
        assert_eq!(nth_token(&text_refs, 1), "lo");
        assert!(
            thinking_tokens.iter().any(|t| t.contains("Hmm")),
            "thinking tokens were {thinking_tokens:?}"
        );
    })
    .await
    .expect("opencode_acp_streams_text_and_thinking_deltas timed out");
}
