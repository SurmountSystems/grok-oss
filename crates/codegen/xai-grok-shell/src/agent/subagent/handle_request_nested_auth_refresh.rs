//! Nested session-token spawn stamps the shared AuthManager, not spawn-time api_key.

use std::sync::Arc;

use xai_grok_login::{AuthManager, AuthMode, GrokAuth, GrokComConfig, XAI_OAUTH2_ISSUER};
use xai_grok_sampler::SamplerConfig;

fn test_auth_manager() -> (tempfile::TempDir, Arc<AuthManager>) {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    (dir, mgr)
}

fn live_oidc(key: &str) -> GrokAuth {
    GrokAuth {
        key: key.into(),
        auth_mode: AuthMode::Oidc,
        create_time: jiff::Timestamp::now(),
        user_id: "user-1".into(),
        email: Some("test@example.com".into()),
        expires_at: Some(jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1)),
        oidc_issuer: Some(XAI_OAUTH2_ISSUER.to_string()),
        ..Default::default()
    }
}

#[test]
fn nested_session_token_spawn_stamps_live_auth_manager_not_spawn_time_api_key() {
    let (_dir, mgr) = test_auth_manager();
    mgr.hot_swap(live_oidc("live-jwt"));
    let mut sampling = SamplerConfig {
        api_key: Some("spawn-time-jwt".into()),
        ..Default::default()
    };
    super::bind_nested_session_to_live_auth_manager(&mut sampling, &mgr, true);
    assert_eq!(
        sampling.api_key, None,
        "session-token nested must not freeze spawn-time api_key"
    );
    let resolver = sampling
        .bearer_resolver
        .as_ref()
        .expect("live AuthManager resolver");
    assert_eq!(resolver.current_bearer().as_deref(), Some("live-jwt"));

    mgr.hot_swap(live_oidc("refreshed-jwt"));
    assert_eq!(
        resolver.current_bearer().as_deref(),
        Some("refreshed-jwt"),
        "nested send must follow AuthManager after refresh, not spawn-time api_key"
    );
}

#[test]
fn nested_byok_keeps_model_api_key() {
    let (_dir, mgr) = test_auth_manager();
    let mut sampling = SamplerConfig {
        api_key: Some("byok-key".into()),
        ..Default::default()
    };
    super::bind_nested_session_to_live_auth_manager(&mut sampling, &mgr, false);
    assert_eq!(sampling.api_key.as_deref(), Some("byok-key"));
}
