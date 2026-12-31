use super::fallback_model_entry_for_apply;
use crate::agent::config::{Config, reject_blocked_model_entry_for_send, resolve_model_list};
use crate::sampling::ApiBackend;
use xai_grok_sampling_types::{ANTHROPIC_BLOCKED_REASON, AnthropicBlockedError};

fn assert_explicit_block(err: AnthropicBlockedError) {
    assert_eq!(err.reason, ANTHROPIC_BLOCKED_REASON);
    let text = err.to_string();
    assert_eq!(text, ANTHROPIC_BLOCKED_REASON);
    assert!(
        text.contains("Anthropic") && text.contains("Claude"),
        "error must name Anthropic and Claude, got {text}"
    );
    assert!(
        text.to_ascii_lowercase().contains("permanently blocked"),
        "error must say permanently blocked, got {text}"
    );
}

#[test]
fn resumed_session_claude_model_cannot_send_a_turn() {
    let err = fallback_model_entry_for_apply("claude-opus-4-5")
        .expect_err("a resumed Claude slug must not send a turn");
    assert_explicit_block(err);

    let err = fallback_model_entry_for_apply("claude-sonnet")
        .expect_err("a resumed inherit-bytes Claude slug must not send a turn");
    assert_explicit_block(err);

    let raw_config: toml::Value = toml::from_str(
        r#"
            [model_providers.messages-gateway]
            base_url = "https://gateway.example/v1"
            api_backend = "messages"
            max_request_bytes = 20000000

            [model.inherits]
            model = "claude-sonnet"
            model_provider = "messages-gateway"
            "#,
    )
    .unwrap();
    let cfg = Config::new_from_toml_cfg(&raw_config).expect("config should parse");
    let resolved = resolve_model_list(&cfg, None);
    let entry = resolved
        .get("inherits")
        .expect("resumed catalog Claude row must still parse");
    let err = reject_blocked_model_entry_for_send(Some("inherits"), entry)
        .expect_err("a resumed catalog Claude entry must not send a turn");
    assert_explicit_block(err);

    fallback_model_entry_for_apply("test-model")
        .expect("seeded non-Claude resume slugs must still apply");
}

#[test]
fn retry_and_fallback_cannot_select_claude() {
    let err = fallback_model_entry_for_apply("claude-sonnet")
        .expect_err("retry/fallback must not select Claude");
    assert_explicit_block(err);

    let err = fallback_model_entry_for_apply("anthropic/claude-opus-4")
        .expect_err("retry/fallback must not select an anthropic/ Claude slug");
    assert_explicit_block(err);

    let seeded = fallback_model_entry_for_apply("test-model")
        .expect("seeded test-model must still take Chat Completions");
    assert_eq!(seeded.info.model, "test-model");
    assert_eq!(seeded.info.api_backend, ApiBackend::ChatCompletions);

    let grok = fallback_model_entry_for_apply("grok-4.7")
        .expect("grok-4.7 must still apply when the catalog omits it");
    assert_eq!(grok.info.model, "grok-4.7");
}
