//! Live nested-spawn path: inherit or request of Claude must not send.
//!
//! `resolve_subagent_model_id_for_send` is not enough. This file calls the
//! function `run_shell_child` uses, which must reject before
//! `sampling_config_for_model`.

use super::*;
use crate::test_support::lsp_runtime::ctx_with_toggle;
use std::collections::HashMap;
use xai_grok_agent::config::ModelOverride;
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
    assert!(
        !text.contains("sk-") && !text.contains("api_key"),
        "error must not leak secrets, got {text}"
    );
}

fn test_model_entry(model_id: &str) -> crate::agent::config::ModelEntry {
    crate::agent::config::ModelEntry {
        info: crate::agent::config::ModelInfo {
            model: model_id.to_string(),
            context_window: std::num::NonZeroU64::new(256_000).unwrap(),
            ..Default::default()
        },
        mtls_cert_dir: None,
        api_key: None,
        env_key: None,
        auth_provider: None,
        api_base_url: None,
    }
}

fn ctx_with_parent(parent_model: &str) -> SubagentSpawnContext {
    let mut ctx = ctx_with_toggle(HashMap::new());
    ctx.sampling_config.model = parent_model.to_string();
    ctx.model_id = acp::SessionModeId::new(parent_model);
    ctx
}

/// Named contract: nested live spawn cannot inherit or request Claude.
/// Fails if spawn still builds sampling config via `sampling_config_for_model`
/// without `resolve_subagent_model_id_for_send`, or if a Claude pin falls
/// through to the parent xAI model.
#[tokio::test]
async fn subagent_cannot_inherit_or_request_claude() {
    let mut grok_parent = ctx_with_parent("grok-4.7");
    grok_parent
        .available_models
        .insert("grok-4.7".to_string(), test_model_entry("grok-4.7"));
    grok_parent.available_models.insert(
        "claude-sonnet".to_string(),
        test_model_entry("claude-sonnet"),
    );

    assert_explicit_block(
        resolve_effective_model_config_for_send(
            Some("claude-sonnet"),
            "explore",
            &ModelOverride::Inherit,
            &grok_parent,
        )
        .await
        .expect_err("live spawn must not request a catalog Claude model"),
    );

    assert_explicit_block(
        resolve_effective_model_config_for_send(
            Some("anthropic/claude-opus-4"),
            "explore",
            &ModelOverride::Inherit,
            &grok_parent,
        )
        .await
        .expect_err("live spawn must not request a Claude slug even when it is not in the catalog"),
    );

    grok_parent
        .subagent_model_overrides
        .insert("explore".to_string(), "claude-sonnet".to_string());
    assert_explicit_block(
        resolve_effective_model_config_for_send(
            None,
            "explore",
            &ModelOverride::Inherit,
            &grok_parent,
        )
        .await
        .expect_err(
            "live spawn must not send a Claude [subagents.models] pin, and must not fall through to the parent xAI model",
        ),
    );
    grok_parent.subagent_model_overrides.clear();

    assert_explicit_block(
        resolve_effective_model_config_for_send(
            None,
            "explore",
            &ModelOverride::Override("claude-sonnet".to_string()),
            &grok_parent,
        )
        .await
        .expect_err("live spawn must not send an agent-definition Claude pin"),
    );

    let claude_parent = ctx_with_parent("claude-opus");
    assert_explicit_block(
        resolve_effective_model_config_for_send(
            None,
            "explore",
            &ModelOverride::Inherit,
            &claude_parent,
        )
        .await
        .expect_err("live spawn must not inherit a Claude parent model"),
    );

    let (config, model_id) = resolve_effective_model_config_for_send(
        Some("grok-4.7"),
        "explore",
        &ModelOverride::Inherit,
        &grok_parent,
    )
    .await
    .expect("a grok-4.7 request must still send");
    assert_eq!(config.model, "grok-4.7");
    assert_eq!(model_id.0.as_ref(), "grok-4.7");

    let (inherited, inherited_id) = resolve_effective_model_config_for_send(
        None,
        "explore",
        &ModelOverride::Inherit,
        &grok_parent,
    )
    .await
    .expect("inheriting a grok-4.7 parent must still send");
    assert_eq!(inherited.model, "grok-4.7");
    assert_eq!(inherited_id.0.as_ref(), "grok-4.7");
}
