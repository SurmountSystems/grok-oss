use crate::agent::config::{
    Config, resolve_credentials, resolve_model_list, sampling_config_for_model,
    sampling_config_for_send,
};
use xai_grok_sampling_types::{ANTHROPIC_BLOCKED_REASON, AnthropicBlockedError};

/// Same TOML as `model_inherits_provider_max_request_bytes` inherit-bytes fixtures.
const INHERIT_BYTES_TOML: &str = r#"
            [model_providers.messages-gateway]
            base_url = "https://gateway.example/v1"
            api_backend = "messages"
            max_request_bytes = 20000000

            [model.inherits]
            model = "claude-sonnet"
            model_provider = "messages-gateway"

            [model.overrides]
            model = "claude-opus"
            model_provider = "messages-gateway"
            max_request_bytes = 10000000
            "#;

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
    assert!(
        !text.contains("sk-") && !text.contains("api_key"),
        "error must not leak secrets, got {text}"
    );
}

#[test]
fn saved_config_claude_model_cannot_send_a_turn() {
    let raw_config: toml::Value = toml::from_str(INHERIT_BYTES_TOML).unwrap();
    let cfg = Config::new_from_toml_cfg(&raw_config).expect("config should parse");
    let resolved = resolve_model_list(&cfg, None);
    assert!(
        resolved.contains_key("inherits") && resolved.contains_key("overrides"),
        "inherit-bytes fixtures must still resolve claude-sonnet / claude-opus catalog rows"
    );
    for key in ["inherits", "overrides"] {
        let model = resolved.get(key).expect("model should exist");
        let inspect = sampling_config_for_model(
            model,
            resolve_credentials(model, None),
            None,
            None,
            None,
            None,
        );
        assert!(
            inspect.max_request_bytes.is_some(),
            "inherit-bytes inspection via sampling_config_for_model must still work for {key}"
        );
        let err = sampling_config_for_send(
            model,
            resolve_credentials(model, None),
            None,
            None,
            None,
            None,
        )
        .expect_err("saved Claude config must not send a turn");
        assert_explicit_block(err);
    }

    let messages_only: toml::Value = toml::from_str(
        r#"
            [model.messages-only]
            model = "custom-router"
            api_backend = "messages"
            "#,
    )
    .unwrap();
    let cfg = Config::new_from_toml_cfg(&messages_only).expect("config should parse");
    let resolved = resolve_model_list(&cfg, None);
    let model = resolved
        .get("messages-only")
        .expect("messages-only model should exist");
    let err = sampling_config_for_send(
        model,
        resolve_credentials(model, None),
        None,
        None,
        None,
        None,
    )
    .expect_err("api_backend=messages must not send a turn");
    assert_explicit_block(err);

    let grok_ok: toml::Value = toml::from_str(
        r#"
            [model.ok]
            model = "grok-4.7"
            "#,
    )
    .unwrap();
    let cfg = Config::new_from_toml_cfg(&grok_ok).expect("config should parse");
    let resolved = resolve_model_list(&cfg, None);
    let model = resolved.get("ok").expect("grok model should exist");
    sampling_config_for_send(
        model,
        resolve_credentials(model, None),
        None,
        None,
        None,
        None,
    )
    .expect("grok-4.7 must still send");
}
