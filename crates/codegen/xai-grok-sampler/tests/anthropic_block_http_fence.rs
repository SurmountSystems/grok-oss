//! HTTP-boundary fence: a `claude-*` slug must not reach sampler send.

use std::sync::Arc;

#[cfg(feature = "google")]
use xai_grok_sampler::ApiBackend;
use xai_grok_sampler::{SamplerConfig, SamplingClient};
use xai_grok_sampling_types::{ContentPart, ConversationItem, ConversationRequest, UserItem};
use xai_grok_test_support::MockInferenceServer;

fn claude_config(base_url: &str) -> SamplerConfig {
    SamplerConfig {
        api_key: Some("test-key".to_string()),
        base_url: base_url.to_string(),
        model: "claude-sonnet-4-5".to_string(),
        max_retries: Some(0),
        ..SamplerConfig::default()
    }
}

fn user_request(text: &str) -> ConversationRequest {
    ConversationRequest {
        items: vec![ConversationItem::User(UserItem {
            content: vec![ContentPart::Text {
                text: Arc::<str>::from(text),
            }],
            ..Default::default()
        })],
        ..Default::default()
    }
}

fn assert_explicit_block(err: &xai_grok_sampling_types::SamplingError) {
    let display = err.to_string();
    let lower = display.to_ascii_lowercase();
    assert!(
        lower.contains("anthropic") || lower.contains("claude"),
        "blocked Claude must explicit-error, got: {display}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_claude_slug_is_rejected_before_sampler_http() {
    let server = MockInferenceServer::start().await.expect("start mock");
    let hits_before = server.request_count();
    let cfg = claude_config(&server.url());
    let result = match SamplingClient::new(cfg) {
        Err(err) => Err(err),
        Ok(client) => client
            .conversation_stream(user_request("do not send this prompt or code"))
            .await
            .map(|_| ()),
    };
    assert_eq!(
        server.request_count(),
        hits_before,
        "sampler issued HTTP for a claude-* slug"
    );
    let err = result.expect_err("claude-* slug must be rejected before sampler HTTP");
    assert_explicit_block(&err);
}

#[cfg(feature = "google")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_claude_slug_on_opencode_acp_does_not_issue_http() {
    let server = MockInferenceServer::start().await.expect("start mock");
    let hits_before = server.request_count();
    let mut cfg = claude_config(&server.url());
    cfg.api_backend = ApiBackend::OpenCodeAcp;
    let result = match SamplingClient::new(cfg) {
        Err(err) => Err(err),
        Ok(client) => client
            .conversation_collect(user_request("do not send this prompt or code"))
            .await
            .map(|_| ()),
    };
    assert_eq!(
        server.request_count(),
        hits_before,
        "OpenCodeAcp Claude slug must not hop to xAI HTTP"
    );
    let err = result.expect_err("OpenCodeAcp Claude slug must explicit-error");
    assert_explicit_block(&err);
}
