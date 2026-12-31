//! Native OpenCode ACP rate-limit and model-unavailable contract (GitHub #373).
//!
//! Errors are explicit. Provider stays OpenCode/Gemini. Never a silent switch
//! to xAI. Mock ACP over stdio JSON-RPC. No live OpenCode. No credentials.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use futures_util::StreamExt;

use super::{
    DEFAULT_OPENCODE_MODEL, OPENCODE_BACKEND, OpenCodeAcpClient, OpenCodeAcpConfig,
    OpenCodeAcpError, OpenCodeLimitKind, XAI_BACKEND, XAI_HOST, classify_opencode_limit,
};
use crate::events::{SamplingErrorKind, SamplingEvent};
use crate::types::RequestId;

const MOCK_AGENT: &str = r#"#!/usr/bin/env bash
set -u
scenario="${1:-rate_limit}"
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
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{},\"agentInfo\":{\"name\":\"opencode\",\"version\":\"0.0.0\"},\"authMethods\":[]}}"
  elif [[ "${line}" == *session/new* || "${line}" == *session/load* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{\"sessionId\":\"sess-mock-1\"}}"
  elif [[ "${line}" == *session/set_model* || "${line}" == *session/set_mode* ]]; then
    id=$(json_id "${line}")
    emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"result\":{}}"
  elif [[ "${line}" == *session/prompt* ]]; then
    id=$(json_id "${line}")
    if [[ "${scenario}" == unavailable ]]; then
      emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"error\":{\"code\":-32004,\"message\":\"Model google-ai-plan/gemini-4-neon is unavailable\"}}"
    else
      emit "{\"jsonrpc\":\"2.0\",\"id\":${id},\"error\":{\"code\":-32029,\"message\":\"Rate limit exceeded\",\"data\":{\"retryAfter\":30}}}"
    fi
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
        env: Vec::new(),
    }
}

fn names_xai(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains(XAI_BACKEND)
        || lower.contains(XAI_HOST)
        || lower.contains("api.x.ai")
        || lower.contains("grok-3")
        || lower.contains("grok-4")
}

fn assert_stayed_on_opencode_gemini(client: &OpenCodeAcpClient, detail: &str) {
    let provider = client.provider_id();
    let model = client.selected_model();
    assert!(
        provider.eq_ignore_ascii_case(OPENCODE_BACKEND)
            || provider.to_ascii_lowercase().contains("gemini")
            || provider.to_ascii_lowercase().contains("google"),
        "provider must stay OpenCode/Gemini after {detail}, got {provider}"
    );
    assert!(
        !provider.to_ascii_lowercase().contains(XAI_BACKEND)
            && !provider.to_ascii_lowercase().contains("x.ai"),
        "provider must never become xAI after {detail}, got {provider}"
    );
    assert!(
        model.contains("gemini") || model.contains("google-ai-plan"),
        "selected model must stay Gemini after {detail}, got {model}"
    );
    assert!(!names_xai(model), "model must not switch to xAI: {model}");
}

struct LimitOutcome {
    message: String,
    kind: Option<SamplingErrorKind>,
}

async fn drive_limit_turn(command: PathBuf, scenario: &str) -> (OpenCodeAcpClient, LimitOutcome) {
    let mut client = OpenCodeAcpClient::spawn(config(command, scenario))
        .await
        .expect("mock OpenCode ACP agent should spawn over stdio");
    let prompt = client.prompt(RequestId::from("opencode-acp-limits"), "ping");
    match prompt.await {
        Err(err) => {
            let message = err.to_string();
            let kind = match err.kind {
                super::OpenCodeAcpErrorKind::RateLimited => Some(SamplingErrorKind::RateLimited),
                super::OpenCodeAcpErrorKind::ModelUnavailable => Some(SamplingErrorKind::Api),
                _ => None,
            };
            let _err: OpenCodeAcpError = err;
            (client, LimitOutcome { message, kind })
        }
        Ok(mut stream) => {
            let mut message = String::new();
            let mut kind = None;
            let mut completed_ok = false;
            while let Some(ev) = stream.next().await {
                match ev {
                    SamplingEvent::Failed { error, .. } => {
                        kind = Some(error.kind);
                        message = error.message.clone();
                    }
                    SamplingEvent::Completed { .. } => {
                        completed_ok = true;
                    }
                    SamplingEvent::Retrying { reason, .. } if names_xai(&reason) => {
                        panic!("retry must not silently switch to xAI, reason was {reason}");
                    }
                    _ => {}
                }
            }
            assert!(
                !completed_ok,
                "{scenario} must not complete as a successful xAI/OpenAI turn"
            );
            assert!(
                !message.is_empty(),
                "{scenario} must surface an explicit Failed event"
            );
            (client, LimitOutcome { message, kind })
        }
    }
}

/// Rate-limit and model-unavailable stay on OpenCode/Gemini. Never silent xAI hop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_acp_reports_rate_limit_and_unavailable_without_silent_provider_switch() {
    tokio::time::timeout(Duration::from_secs(25), async {
        let (_dir, command) = write_mock_agent();

        assert_eq!(
            classify_opencode_limit(Some(429), "Rate limit exceeded", Some(30)),
            Some(OpenCodeLimitKind::RateLimited {
                retry_after_secs: Some(30)
            })
        );
        assert_eq!(
            classify_opencode_limit(
                Some(404),
                "Model google-ai-plan/gemini-4-neon is unavailable",
                None
            ),
            Some(OpenCodeLimitKind::ModelUnavailable)
        );

        let (rate_client, rate) = drive_limit_turn(command.clone(), "rate_limit").await;
        assert_stayed_on_opencode_gemini(&rate_client, "rate limit");
        assert_eq!(
            rate.kind,
            Some(SamplingErrorKind::RateLimited),
            "rate limit must be explicit, got kind {:?}, message {}",
            rate.kind,
            rate.message
        );
        assert!(
            rate.message.to_ascii_lowercase().contains("rate"),
            "rate limit message must be explicit: {}",
            rate.message
        );
        assert!(
            !names_xai(&rate.message),
            "rate limit must not mention xAI: {}",
            rate.message
        );

        let (unavail_client, unavail) = drive_limit_turn(command, "unavailable").await;
        assert_stayed_on_opencode_gemini(&unavail_client, "model unavailable");
        assert!(
            unavail.message.to_ascii_lowercase().contains("unavailable")
                || unavail.message.to_ascii_lowercase().contains("not found"),
            "unavailable must be explicit: {}",
            unavail.message
        );
        assert!(
            !names_xai(&unavail.message),
            "unavailable must not mention xAI: {}",
            unavail.message
        );
        assert_ne!(
            unavail.kind,
            Some(SamplingErrorKind::RateLimited),
            "unavailable must not be reported as a rate limit"
        );
    })
    .await
    .expect(
        "opencode_acp_reports_rate_limit_and_unavailable_without_silent_provider_switch timed out",
    );
}
