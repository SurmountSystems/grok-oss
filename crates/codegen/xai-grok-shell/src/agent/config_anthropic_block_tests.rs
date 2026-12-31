use super::{
    Config, resolve_credentials, resolve_model_list, resolve_subagent_model_id_for_send,
    sampling_config_for_send,
};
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
fn subagent_cannot_inherit_or_request_claude() {
    let err = resolve_subagent_model_id_for_send(Some("claude-sonnet"), "grok-4.7")
        .expect_err("a subagent must not request Claude");
    assert_explicit_block(err);

    let err = resolve_subagent_model_id_for_send(None, "claude-opus")
        .expect_err("a subagent must not inherit a Claude parent model");
    assert_explicit_block(err);

    let err = resolve_subagent_model_id_for_send(Some("anthropic/claude-opus-4"), "grok-4.7")
        .expect_err("a subagent must not request an anthropic/ Claude slug");
    assert_explicit_block(err);

    let selected = resolve_subagent_model_id_for_send(Some("grok-4.7"), "grok-4.7")
        .expect("a grok subagent pin must still send");
    assert_eq!(selected, "grok-4.7");

    let inherited = resolve_subagent_model_id_for_send(None, "grok-4.7")
        .expect("inheriting a grok parent must still send");
    assert_eq!(inherited, "grok-4.7");

    let raw_config: toml::Value = toml::from_str(
        r#"
            [subagents.models]
            explore = "claude-sonnet"

            [model.inherits]
            model = "claude-sonnet"
            "#,
    )
    .unwrap();
    let mut cfg = Config::new_from_toml_cfg(&raw_config).expect("config should parse");
    cfg.resolve_subagents(None, &raw_config);
    let pin = cfg
        .subagent_model_overrides
        .get("explore")
        .map(String::as_str);
    let err = resolve_subagent_model_id_for_send(pin, "grok-4.7")
        .expect_err("[subagents.models] Claude pin must not send a turn");
    assert_explicit_block(err);

    let resolved = resolve_model_list(&cfg, None);
    let model = resolved
        .get("inherits")
        .expect("saved Claude row still parses");
    sampling_config_for_send(
        model,
        resolve_credentials(model, None),
        None,
        None,
        None,
        None,
    )
    .expect_err("saved Claude catalog row must not send a turn");
}
