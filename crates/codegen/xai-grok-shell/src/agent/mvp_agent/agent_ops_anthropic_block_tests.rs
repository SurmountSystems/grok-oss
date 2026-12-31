//! Live SEND path for Anthropic/Claude. Catalog inherit-bytes inspect still
//! uses `sampling_config_for_model`. This test fails if live SEND still builds
//! through that inspect helper.

use crate::agent::config::{
    Config, EndpointsConfig, ModelEntry, resolve_credentials, resolve_model_list,
    sampling_config_for_model,
};
use crate::agent::mvp_agent::MvpAgent;
use crate::sampling::ApiBackend;
use agent_client_protocol::v1::schema as acp;
use xai_acp_lib::AcpAgentGatewaySender as GatewaySender;
use xai_grok_login::{AuthManager, GrokComConfig};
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

fn panic_payload_text(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "non-string panic payload".to_string())
}

/// `prepare_sampling_config_for_model` / `resolve_sampling_config_for_model` are
/// live SEND. They must panic with [`ANTHROPIC_BLOCKED_REASON`]. Returning a
/// Claude `SamplingConfig` means they still call `sampling_config_for_model`.
fn assert_live_send_name_rejects_claude<T>(result: std::thread::Result<T>, what: &str) {
    match result {
        Ok(_) => panic!(
            "{what} is live SEND and still returned a sampling config; \
             it must not use sampling_config_for_model"
        ),
        Err(payload) => {
            let text = panic_payload_text(payload);
            assert!(
                text.contains(ANTHROPIC_BLOCKED_REASON),
                "{what} panic must be ANTHROPIC_BLOCKED_REASON, got {text}"
            );
        }
    }
}

fn build_minimal_agent_for_tests() -> MvpAgent {
    let temp_dir = tempfile::tempdir().unwrap();
    let auth_manager =
        std::sync::Arc::new(AuthManager::new(temp_dir.path(), GrokComConfig::default()));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let gateway = GatewaySender::new(tx);
    let cfg = crate::agent::config::Config::default();
    MvpAgent::new(gateway, &cfg, auth_manager, None, None).expect("valid test config")
}

#[tokio::test(flavor = "current_thread")]
async fn saved_config_claude_model_cannot_send_a_turn() {
    let agent = build_minimal_agent_for_tests();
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
        let err = agent
            .prepare_sampling_config_for_send(model, None)
            .expect_err("live SEND prepare must not build a Claude Messages config");
        assert_explicit_block(err);
        assert_live_send_name_rejects_claude(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                agent.prepare_sampling_config_for_model(model, None)
            })),
            "prepare_sampling_config_for_model",
        );

        agent.models_manager.insert_test_entry(key, model.clone());
        let err = agent
            .resolve_sampling_config_for_send(&acp::SessionModeId::new(key), None)
            .expect_err("live SEND resolve must not send a saved Claude catalog row");
        assert_explicit_block(err);
        assert_live_send_name_rejects_claude(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                agent.resolve_sampling_config_for_model(&acp::SessionModeId::new(key), None)
            })),
            "resolve_sampling_config_for_model",
        );
    }

    let err = agent
        .resolve_sampling_config_for_send(&acp::SessionModeId::new("claude-opus-4"), None)
        .expect_err("catalog-miss Claude must not become Chat Completions");
    assert_explicit_block(err);
    assert_live_send_name_rejects_claude(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            agent.resolve_sampling_config_for_model(&acp::SessionModeId::new("claude-opus-4"), None)
        })),
        "resolve_sampling_config_for_model catalog-miss Claude",
    );

    #[cfg(feature = "anthropic")]
    {
        let mut messages_only = ModelEntry::fallback("custom-router", &EndpointsConfig::default());
        messages_only.info.api_backend = ApiBackend::Messages;
        let err = agent
            .prepare_sampling_config_for_send(&messages_only, None)
            .expect_err("api_backend=messages must not send a turn");
        assert_explicit_block(err);
        assert_live_send_name_rejects_claude(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                agent.prepare_sampling_config_for_model(&messages_only, None)
            })),
            "prepare_sampling_config_for_model api_backend=messages",
        );
    }

    let grok = ModelEntry::fallback("grok-4.7", &EndpointsConfig::default());
    agent
        .prepare_sampling_config_for_send(&grok, None)
        .expect("grok-4.7 must still send");

    let seeded = agent
        .resolve_sampling_config_for_send(&acp::SessionModeId::new("test-model"), None)
        .expect("seeded non-Claude catalog miss must still send Chat Completions");
    assert_eq!(seeded.model, "test-model");
    assert_eq!(seeded.api_backend, ApiBackend::ChatCompletions);
}
