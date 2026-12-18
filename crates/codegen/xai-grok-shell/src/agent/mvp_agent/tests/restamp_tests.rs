//! Coordinator refresh must restamp running nested/resident samplers.
//! Interactive login already calls `restamp_resident_samplers_after_login`.
//! Silent/coordinator refresh did not. Fake TokenRefresher only. No live IdP.

use super::make_test_handle;
use agent_client_protocol::v1::schema as acp;
use jiff::{SignedDuration, Timestamp};
use std::sync::Arc;
use xai_grok_login::refresh::{RefreshOutcome, TokenRefresher};
use xai_grok_login::{AuthMode, GrokAuth, SilentRefresh};

/// Spawn-time inherit JWT frozen on the nested sampler. Distinct from the refreshed bearer.
const SPAWN_BEARER: &str = "spawn-nested-jwt";
/// Bearer the fake coordinator refresh returns. Distinct from the spawn JWT.
const REFRESHED_BEARER: &str = "coordinator-refreshed-jwt";

struct FakeCoordinatorRefresher;

#[async_trait::async_trait]
impl TokenRefresher for FakeCoordinatorRefresher {
    async fn refresh(&self, _reason: xai_grok_login::manager::RefreshReason) -> RefreshOutcome {
        RefreshOutcome::success(GrokAuth {
            key: REFRESHED_BEARER.into(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt-refreshed".into()),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            ..GrokAuth::test_default()
        })
    }
}

/// Agent plus a grok home that stays on disk through `silent_refresh`.
/// `build_minimal_agent_for_tests` drops its TempDir on return, so the parent of
/// `auth.json.lock` is gone and the file lock waits `LOCK_TIMEOUT_WAIT` then fails
/// instead of `SilentRefresh::Renewed`.
fn agent_with_live_grok_home() -> (super::MvpAgent, tempfile::TempDir) {
    use crate::agent::config::Config as AgentConfig;
    use xai_acp_lib::AcpAgentGatewaySender as GatewaySender;
    use xai_grok_login::{AuthManager, GrokComConfig};

    let grok_home = tempfile::tempdir().expect("live grok home");
    // Parent of the login auth file lock (`auth.json.lock`) is this directory.
    std::fs::create_dir_all(grok_home.path()).expect("grok home lock parent");
    let auth_manager =
        std::sync::Arc::new(AuthManager::new(grok_home.path(), GrokComConfig::default()));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let gateway = GatewaySender::new(tx);
    let cfg = AgentConfig::default();
    let agent =
        super::MvpAgent::new(gateway, &cfg, auth_manager, None, None).expect("valid test config");
    (agent, grok_home)
}

/// When the coordinator refreshes the token, running nested/resident samplers
/// get `set_api_key` with the new bearer. This is not the interactive login path.
#[tokio::test(flavor = "current_thread")]
async fn running_nested_agents_are_restamped_when_coordinator_refreshes_token() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (agent, _grok_home) = agent_with_live_grok_home();
            agent
                .auth_manager
                .set_refresher(Arc::new(FakeCoordinatorRefresher));
            agent.auth_manager.hot_swap(GrokAuth {
                key: SPAWN_BEARER.into(),
                auth_mode: AuthMode::Oidc,
                refresh_token: Some("rt-live".into()),
                expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
                ..GrokAuth::test_default()
            });

            let sid = acp::SessionId::new("nested-running");
            let mut session = make_test_handle("test-model", false, None);
            session.info.id = sid.clone();
            session
                .sampler_handle
                .set_api_key(Some(SPAWN_BEARER.to_string()));
            let probe = session.sampler_handle.clone();
            agent.insert_resident(&sid, session);

            assert!(
                probe.live_api_key().as_deref() == Some(SPAWN_BEARER),
                "nested sampler starts on the spawn bearer before coordinator refresh"
            );

            agent.start_coordinator_refresh_restamp_watcher();

            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                Arc::clone(&agent.auth_manager).silent_refresh(),
            )
            .await
            .expect("fake coordinator refresh finished");
            assert!(
                matches!(outcome, SilentRefresh::Renewed(_)),
                "fake coordinator refresh must renew without interactive login"
            );

            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    if probe.live_api_key().as_deref() == Some(REFRESHED_BEARER) {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect(
                "running nested sampler must receive set_api_key with the coordinator-refreshed bearer",
            );

            assert!(
                probe.live_api_key().as_deref() != Some(SPAWN_BEARER),
                "running nested sampler must not keep the frozen spawn bearer after coordinator refresh"
            );
        })
        .await;
}
