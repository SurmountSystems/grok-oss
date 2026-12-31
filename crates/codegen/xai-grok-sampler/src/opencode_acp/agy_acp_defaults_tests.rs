//! Production ACP is `agy acp` + Gemini Neon. Claude/Anthropic is an explicit
//! reject, not a silent xAI hop. GitHub #373, fail-closed Anthropic block.

use std::path::PathBuf;
use std::time::Duration;

use super::{
    DEFAULT_OPENCODE_MODEL, OPENCODE_BACKEND, OpenCodeAcpClient, OpenCodeAcpConfig, XAI_BACKEND,
    XAI_HOST,
};

fn names_xai(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("no silent fallback") || lower.contains("permanently blocked") {
        return false;
    }
    lower.contains(XAI_HOST)
        || lower.contains("api.x.ai")
        || lower.contains("grok-3")
        || lower.contains("grok-4")
        || lower.contains(XAI_BACKEND)
}

fn blocked_command() -> PathBuf {
    PathBuf::from("/nonexistent-agy-acp-must-not-spawn")
}

fn config_with_model(model: &str) -> OpenCodeAcpConfig {
    OpenCodeAcpConfig {
        command: blocked_command(),
        args: vec!["acp".into()],
        model: model.to_string(),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
    }
}

fn assert_explicit_claude_reject(err: &super::OpenCodeAcpError, model: &str) {
    let msg = err.message();
    let lower = msg.to_ascii_lowercase();
    assert!(
        lower.contains("claude")
            || lower.contains("anthropic")
            || lower.contains("blocked")
            || lower.contains("refused"),
        "requesting {model} must be an explicit reject, got {msg}"
    );
    assert!(
        !names_xai(msg),
        "reject must not silent-switch to xAI for {model}: {msg}"
    );
}

async fn spawn_must_reject(model: &str, why: &str) -> super::OpenCodeAcpError {
    match OpenCodeAcpClient::spawn(config_with_model(model)).await {
        Ok(_) => panic!("{why}"),
        Err(err) => err,
    }
}

/// Default ACP spawn/config is `agy acp` with `gemini-4-neon-*`. Claude is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agy_acp_defaults_to_gemini_neon_and_refuses_claude() {
    tokio::time::timeout(Duration::from_secs(20), async {
        assert_eq!(
            OPENCODE_BACKEND, "agy",
            "production ACP backend name is agy, not retired OpenCode"
        );
        assert!(
            DEFAULT_OPENCODE_MODEL.contains("gemini-4-neon-"),
            "default ACP model must match gemini-4-neon-*, got {DEFAULT_OPENCODE_MODEL}"
        );
        assert!(
            !DEFAULT_OPENCODE_MODEL
                .to_ascii_lowercase()
                .contains("claude")
                && !DEFAULT_OPENCODE_MODEL
                    .to_ascii_lowercase()
                    .contains("anthropic")
                && !names_xai(DEFAULT_OPENCODE_MODEL),
            "default must stay Gemini Neon, not Claude or xAI: {DEFAULT_OPENCODE_MODEL}"
        );

        let production = OpenCodeAcpConfig::default();
        assert_eq!(
            production.command,
            PathBuf::from("agy"),
            "production spawn command is agy, got {:?}",
            production.command
        );
        assert_eq!(
            production.args,
            vec!["acp".to_string()],
            "production spawn args are `acp` stdio, got {:?}",
            production.args
        );
        assert!(
            production.model.contains("gemini-4-neon-"),
            "production default model must match gemini-4-neon-*, got {}",
            production.model
        );
        assert_eq!(
            production.model, DEFAULT_OPENCODE_MODEL,
            "Default config must use the public Gemini Neon constant"
        );
        assert!(
            xai_grok_sampling_types::is_blocked_anthropic_messages_backend(Some("messages")),
            "Anthropic Messages backend stays blocked; agy ACP must not hop onto it"
        );

        let claude_err = spawn_must_reject(
            "claude-sonnet-4",
            "Claude on agy ACP must be an explicit reject before spawn",
        )
        .await;
        assert_explicit_claude_reject(&claude_err, "claude-sonnet-4");

        let anthropic_err = spawn_must_reject(
            "anthropic/claude-opus-4",
            "Anthropic Claude slug must be an explicit reject before spawn",
        )
        .await;
        assert_explicit_claude_reject(&anthropic_err, "anthropic/claude-opus-4");

        let messages_claude_err = spawn_must_reject(
            "claude-3-5-haiku",
            "messages-backend Claude must be an explicit reject, not a provider hop",
        )
        .await;
        assert_explicit_claude_reject(&messages_claude_err, "claude-3-5-haiku");
    })
    .await
    .expect("agy_acp_defaults_to_gemini_neon_and_refuses_claude timed out");
}
