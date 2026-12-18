//! Unit tests for [`super::manager::AuthManager`].
//! Extracted from `manager.rs` so the implementation reads top-to-bottom; wired in via `#[path = "manager_tests.rs"] mod tests;` in manager.rs.
use super::*;
use crate::error::RefreshTokenError;
use jiff::{SignedDuration, Timestamp};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;
fn make_auth(expires_at: Option<Timestamp>, create_time: Timestamp) -> GrokAuth {
    GrokAuth {
        auth_mode: AuthMode::External,
        create_time,
        user_id: String::new(),
        expires_at,
        ..GrokAuth::test_default()
    }
}

/// Persist means the store has the credential and a later load restores it.
/// Persist does not mean the raw `auth.json` bytes keep the token after a successful store write.
fn assert_session_persisted_and_omitted_from_file(
    auth_path: &std::path::Path,
    scope: &str,
    key: &str,
    refresh: Option<&str>,
) {
    let raw = std::fs::read_to_string(auth_path).unwrap();
    assert!(
        !raw.is_empty(),
        "auth.json stays a parseable AuthStore after a successful store write"
    );
    let on_disk: AuthStore =
        serde_json::from_str(&raw).expect("auth.json must be valid JSON after a successful write");
    assert!(
        on_disk.contains_key(scope),
        "the account entry remains in auth.json"
    );
    assert!(
        key.is_empty() || !raw.contains(key),
        "after a successful store write, auth.json must omit the session key"
    );
    if let Some(refresh_token) = refresh {
        assert!(
            refresh_token.is_empty() || !raw.contains(refresh_token),
            "after a successful store write, auth.json must omit the refresh token"
        );
    }
    let store = crate::credentials_store::CredentialsStore::at_path(
        auth_path.with_file_name("provider_credentials.json"),
    );
    if !key.is_empty() {
        let read = store
            .read(&format!("supergrok-session:{scope}"))
            .expect("credentials store readable");
        let Some((username, secret)) = read else {
            panic!("session key missing from credentials store");
        };
        assert_eq!(username, "key", "credentials username");
        assert_eq!(secret, key, "the store has the session key");
    }
    if let Some(refresh_token) = refresh {
        let read = store
            .read(&format!("supergrok-session:{scope}#refresh_token"))
            .expect("credentials store readable");
        let Some((username, secret)) = read else {
            panic!("refresh token missing from credentials store");
        };
        assert_eq!(username, "refresh_token", "credentials username");
        assert_eq!(secret, refresh_token, "the store has the refresh token");
    }
    let loaded = read_auth_json(auth_path).expect("a later load restores the credential");
    let session = loaded.get(scope).expect("account entry remains");
    assert_eq!(
        session.key.as_str(),
        key,
        "a later load restores the session key"
    );
    assert_eq!(
        session.refresh_token.as_deref(),
        refresh,
        "a later load restores the refresh token"
    );
}
/// The one-read classification must match what split `current()` /
/// `is_expired()` reads report for a stable credential, and `Valid` must
/// carry the token so callers never re-read.
#[test]
fn cached_token_state_truth_table() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = AuthManager::new(dir.path(), GrokComConfig::default());
    assert!(
        matches!(mgr.cached_token_state(), CachedTokenState::Missing),
        "no credential must classify Missing"
    );
    mgr.hot_swap(GrokAuth {
        key: "expired".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert!(
        matches!(mgr.cached_token_state(), CachedTokenState::Expired),
        "an expired credential must classify Expired"
    );
    mgr.hot_swap(GrokAuth {
        key: "live".into(),
        auth_mode: AuthMode::Oidc,
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let state = mgr.cached_token_state();
    assert!(
        matches!(&state, CachedTokenState::Valid(auth) if auth.key == "live"),
        "a live credential must classify Valid and carry the token, got {state:?}"
    );
}
#[test]
fn expired_within_5min_buffer() {
    let auth = make_auth(
        Some(Timestamp::now() + SignedDuration::from_mins(4)),
        Timestamp::now(),
    );
    assert!(is_expired(&auth));
}
#[test]
fn fallback_ttl_when_no_expires_at() {
    let old =
        Timestamp::now() - SignedDuration::from_secs(30 * 86_400) + SignedDuration::from_mins(4);
    let auth = make_auth(None, old);
    assert!(is_expired(&auth));
    let recent = Timestamp::now() - SignedDuration::from_secs(29 * 86_400);
    let auth = make_auth(None, recent);
    assert!(!is_expired(&auth));
}
#[tokio::test]
async fn refresh_path_lock_acquire_attaches_the_heartbeat() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let outcome = mgr
        .acquire_refresh_lock_or_adopt(RefreshReason::PreRequest)
        .await
        .expect("uncontended refresh-lock acquire");
    let super::refresh_chain::LockOutcome::Held(guard) = outcome else {
        panic!("an empty auth dir has no sibling token to adopt");
    };
    assert!(
        guard.heartbeat.is_some(),
        "the refresh-path hold must carry the heartbeat that placates old binaries"
    );
}
#[cfg(unix)]
#[tokio::test]
async fn lock_loss_revalidation_adopts_the_sibling_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let guard = mgr
        .try_lock_auth_file_async(REFRESH_LOCK_TIMEOUT, lock::Heartbeat::Attach)
        .await
        .into_guard()
        .expect("initial acquire");
    let lock_path = dir.path().join("auth.json.lock");
    std::fs::remove_file(&lock_path).unwrap();
    std::fs::write(&lock_path, b"").unwrap();
    let fresh_disk = GrokAuth {
        key: "fresh-key-from-sibling".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("new-rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, fresh_disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let outcome = mgr
        .revalidate_lock_or_reacquire(guard, RefreshReason::PreRequest)
        .await
        .expect("lock-loss revalidation must re-acquire on the live inode");
    let super::refresh_chain::LockOutcome::Adopted(adopted) = outcome else {
        panic!("a sibling token persisted during lock loss must be adopted");
    };
    assert_eq!(adopted.key, "fresh-key-from-sibling");
}
#[test]
fn has_usable_disk_token_reads_disk_independent_of_memory() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    assert!(!mgr.has_usable_disk_token());
    let valid = make_auth(
        Some(Timestamp::now() + SignedDuration::from_hours(1)),
        Timestamp::now(),
    );
    mgr.persist_and_swap(valid);
    mgr.clear_in_memory();
    assert!(mgr.current().is_none(), "in-memory cleared");
    assert!(
        mgr.has_usable_disk_token(),
        "a valid token on disk is usable even when in-memory is empty"
    );
    let expired = make_auth(
        Some(Timestamp::now() - SignedDuration::from_hours(1)),
        Timestamp::now(),
    );
    mgr.persist_and_swap(expired);
    mgr.clear_in_memory();
    assert!(
        !mgr.has_usable_disk_token(),
        "an expired token on disk is not usable"
    );
}
#[test]
fn has_usable_token_covers_memory_and_disk() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    assert!(!mgr.has_usable_token(), "nothing in memory or on disk");
    mgr.hot_swap(make_auth(
        Some(Timestamp::now() + SignedDuration::from_hours(1)),
        Timestamp::now(),
    ));
    assert!(!mgr.has_usable_disk_token(), "disk still empty");
    assert!(mgr.has_usable_token(), "valid in-memory token is usable");
    mgr.persist_and_swap(make_auth(
        Some(Timestamp::now() + SignedDuration::from_hours(1)),
        Timestamp::now(),
    ));
    mgr.hot_swap(make_auth(
        Some(Timestamp::now() - SignedDuration::from_hours(1)),
        Timestamp::now(),
    ));
    assert!(mgr.current().is_none(), "in-memory token is expired");
    assert!(mgr.has_usable_token(), "fresh disk token keeps it usable");
    mgr.persist_and_swap(make_auth(
        Some(Timestamp::now() - SignedDuration::from_hours(1)),
        Timestamp::now(),
    ));
    assert!(
        !mgr.has_usable_token(),
        "expired in memory and on disk is not usable"
    );
}
#[test]
fn auth_scope_uses_oauth2_when_present() {
    let cfg = GrokComConfig::default();
    assert_eq!(
        cfg.auth_scope(),
        format!(
            "{}::{}",
            crate::config::XAI_OAUTH2_ISSUER,
            obfstr::obfstr!("b1a00492-073a-47ea-816f-4c329264a828"),
        )
    );
}
#[test]
fn legacy_scope_fallback_reads_old_auth_json() {
    let dir = tempfile::tempdir().unwrap();
    let auth_path = dir.path().join("auth.json");
    let legacy_auth = make_auth(
        Some(Timestamp::now() + SignedDuration::from_hours(1)),
        Timestamp::now(),
    );
    let mut store = AuthStore::new();
    store.insert(LEGACY_SCOPE.to_string(), legacy_auth);
    write_auth_json(&auth_path, &store).unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let current = mgr.current();
    assert!(current.is_some(), "should fall back to legacy scope key");
    assert_eq!(current.unwrap().key, "test-key");
}
#[test]
fn new_scope_takes_precedence_over_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let auth_path = dir.path().join("auth.json");
    let legacy_auth = GrokAuth {
        key: "legacy-key".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let new_auth = GrokAuth {
        key: "new-key".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mut store = AuthStore::new();
    store.insert(LEGACY_SCOPE.to_string(), legacy_auth);
    store.insert(scope, new_auth);
    write_auth_json(&auth_path, &store).unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let current = mgr.current().expect("should find auth");
    assert_eq!(current.key, "new-key", "new scope should take precedence");
}
/// A token inside the 5-minute early-invalidation buffer must be invisible to `current()` (returns None) but visible to `expired_auth()`.
/// That lets callers attempt a silent refresh.
#[test]
fn near_expiry_token_invisible_to_current_visible_to_expired_auth() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let near_expiry = GrokAuth {
        key: "near-expiry-key".into(),
        user_id: "user-1".into(),
        email: Some("user@test.com".into()),
        refresh_token: Some("rt-valid".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(3)),
        oidc_issuer: Some("https://idp.example.com".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(near_expiry);
    assert!(
        mgr.current().is_none(),
        "current() should return None for token within 5-min buffer"
    );
    assert!(
        mgr.is_expired(),
        "is_expired() should be true for token within 5-min buffer"
    );
    let expired = mgr.expired_auth();
    assert!(
        expired.is_some(),
        "expired_auth() should return the near-expiry token"
    );
    assert_eq!(expired.as_ref().unwrap().key, "near-expiry-key");
    assert_eq!(
        expired.as_ref().unwrap().refresh_token.as_deref(),
        Some("rt-valid"),
        "refresh_token must be preserved for silent refresh"
    );
}
#[tokio::test]
async fn update_preserves_other_scope_entries() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
    let external = GrokAuth {
        key: "external-key".into(),
        auth_mode: AuthMode::External,
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    {
        let mut map = AuthStore::new();
        map.insert("other-scope".into(), external);
        write_auth_json(&dir.path().join("auth.json"), &map).unwrap();
    }
    let new_auth = GrokAuth {
        key: "oidc-token".into(),
        auth_mode: AuthMode::Oidc,
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.update(new_auth).await.unwrap();
    let store = read_auth_json(&dir.path().join("auth.json")).unwrap();
    assert!(store.contains_key("other-scope"));
    assert!(store.contains_key(&cfg.auth_scope()));
}
/// Regression: when auth.json contains corrupt JSON, update() must not clobber the file with a single-entry map.
/// Instead it should update in-memory only and leave the file untouched.
#[tokio::test]
async fn update_recovers_from_corrupt_auth_json_by_backing_up_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let auth_path = dir.path().join("auth.json");
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
    let bad_content = b"NOT VALID JSON {{{";
    std::fs::write(&auth_path, bad_content).unwrap();
    let new_auth = GrokAuth {
        key: "fresh-token".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("fresh-rt".into()),
        user_id: "fresh-user".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let result = mgr.update(new_auth).await;
    assert!(
        result.is_ok(),
        "update must succeed and persist after corrupt recovery: {result:?}"
    );
    let current = mgr.current();
    assert_eq!(
        current.as_ref().map(|a| a.key.as_str()),
        Some("fresh-token")
    );
    assert_session_persisted_and_omitted_from_file(
        &auth_path,
        &cfg.auth_scope(),
        "fresh-token",
        Some("fresh-rt"),
    );
    let mut backup_found = None;
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("auth.json.corrupt.") {
            backup_found = Some(entry.path());
            break;
        }
    }
    let backup_path = backup_found.expect("a .corrupt.* backup file must have been created");
    let backup_content = std::fs::read_to_string(&backup_path).unwrap();
    assert!(
        backup_content.contains("NOT VALID JSON"),
        "backup must contain the original corrupt content, got: {backup_content}"
    );
}
/// Regression test: update() must preserve team fields from the OIDC flow when the proxy `/user` response does not include them.
#[tokio::test]
async fn update_preserves_team_fields_when_proxy_omits_them() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg).with_proxy_base_url("http://127.0.0.1:1"));
    let team_auth = GrokAuth {
        key: "team-token".into(),
        auth_mode: AuthMode::Oidc,
        principal_type: Some("Team".into()),
        principal_id: Some("team-xyz".into()),
        team_id: Some("team-xyz".into()),
        team_name: None,
        team_role: None,
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let saved = mgr.update(team_auth).await.unwrap();
    assert_eq!(
        saved.principal_type.as_deref(),
        Some("Team"),
        "principal_type must survive proxy fallback"
    );
    assert_eq!(
        saved.principal_id.as_deref(),
        Some("team-xyz"),
        "principal_id must survive proxy fallback"
    );
    assert_eq!(
        saved.team_id.as_deref(),
        Some("team-xyz"),
        "team_id must survive proxy fallback"
    );
    let store = read_auth_json(&dir.path().join("auth.json")).unwrap();
    let on_disk = store.values().next().unwrap();
    assert_eq!(on_disk.principal_type.as_deref(), Some("Team"));
    assert_eq!(on_disk.team_id.as_deref(), Some("team-xyz"));
}
/// A team token is stored under the base scope and under `{base}::team::{team_id}`.
#[tokio::test]
async fn update_stores_team_token_under_base_and_multi_slot() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let base_scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg).with_proxy_base_url("http://127.0.0.1:1"));
    let team_auth = GrokAuth {
        key: "team-token".into(),
        auth_mode: AuthMode::Oidc,
        principal_type: Some("Team".into()),
        principal_id: Some("team-abc".into()),
        team_id: Some("team-abc".into()),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.update(team_auth).await.unwrap();
    let store = read_auth_json(&dir.path().join("auth.json")).unwrap();
    assert!(
        store.contains_key(&base_scope),
        "team token must be stored under base scope '{}', found keys: {:?}",
        base_scope,
        store.keys().collect::<Vec<_>>()
    );
    assert_eq!(store.get(&base_scope).unwrap().key, "team-token");
    let multi = format!("{base_scope}::team::team-abc");
    assert!(
        store.contains_key(&multi),
        "team multi-slot missing, keys: {:?}",
        store.keys().collect::<Vec<_>>()
    );
    assert_eq!(store.get(&multi).unwrap().key, "team-token");
}

/// Reauth `clear()` drops only the active base; multi-slots stay so a second
/// SuperGrok OIDC login can add Business without wiping personal (or reverse).
#[tokio::test]
async fn reauth_clear_keeps_supergrok_multi_slots() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let base_scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg).with_proxy_base_url("http://127.0.0.1:1"));

    mgr.update(GrokAuth {
        key: "personal-token".into(),
        auth_mode: AuthMode::Oidc,
        user_id: "u-p".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    })
    .await
    .unwrap();
    mgr.update(GrokAuth {
        key: "team-token".into(),
        auth_mode: AuthMode::Oidc,
        user_id: "u-t".into(),
        principal_type: Some("Team".into()),
        principal_id: Some("team-abc".into()),
        team_id: Some("team-abc".into()),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    })
    .await
    .unwrap();

    // Simulate reauth prelude: clear active base only.
    mgr.clear().unwrap();

    let store = read_auth_json(&dir.path().join("auth.json")).unwrap();
    assert!(
        !store.contains_key(&base_scope),
        "active base cleared for reauth"
    );
    assert_eq!(
        store
            .get(&format!("{base_scope}::personal"))
            .map(|a| a.key.as_str()),
        Some("personal-token"),
        "personal multi-slot must survive reauth clear"
    );
    assert_eq!(
        store
            .get(&format!("{base_scope}::team::team-abc"))
            .map(|a| a.key.as_str()),
        Some("team-token"),
        "Business multi-slot must survive reauth clear"
    );
}
/// A later personal SuperGrok login replaces the active base and writes `{base}::personal`.
/// The earlier team multi-slot stays, so both principals remain.
#[tokio::test]
async fn team_login_then_personal_keeps_both_principals() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let base_scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg).with_proxy_base_url("http://127.0.0.1:1"));
    let team_auth = GrokAuth {
        key: "team-token".into(),
        auth_mode: AuthMode::Oidc,
        principal_type: Some("Team".into()),
        principal_id: Some("team-abc".into()),
        team_id: Some("team-abc".into()),
        user_id: "user-team".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.update(team_auth).await.unwrap();
    let personal_auth = GrokAuth {
        key: "personal-token".into(),
        auth_mode: AuthMode::Oidc,
        principal_type: None,
        principal_id: None,
        team_id: None,
        user_id: "user-personal".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.update(personal_auth).await.unwrap();
    let store = read_auth_json(&dir.path().join("auth.json")).unwrap();
    assert_eq!(
        store.get(&base_scope).map(|a| a.key.as_str()),
        Some("personal-token"),
        "active base is last login"
    );
    let personal_slot = format!("{base_scope}::personal");
    let team_slot = format!("{base_scope}::team::team-abc");
    assert_eq!(
        store.get(&personal_slot).map(|a| a.key.as_str()),
        Some("personal-token"),
        "personal multi-slot"
    );
    assert_eq!(
        store.get(&team_slot).map(|a| a.key.as_str()),
        Some("team-token"),
        "Business multi-slot must survive second SuperGrok login; keys={:?}",
        store.keys().collect::<Vec<_>>()
    );
}
/// Regression test: clear() must only remove the current scope, not the legacy scope.
/// Previously, logging in with OAuth would also delete the legacy `https://accounts.x.ai/sign-in` entry from auth.json.
#[test]
fn clear_does_not_remove_legacy_scope() {
    let dir = tempfile::tempdir().unwrap();
    let auth_path = dir.path().join("auth.json");
    let legacy_auth = GrokAuth {
        key: "legacy-key".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let oauth_auth = GrokAuth {
        key: "oauth-key".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mut store = AuthStore::new();
    store.insert(LEGACY_SCOPE.to_string(), legacy_auth);
    store.insert(scope, oauth_auth);
    write_auth_json(&auth_path, &store).unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.clear().unwrap();
    let on_disk = read_auth_json(&auth_path).unwrap();
    assert!(
        on_disk.contains_key(LEGACY_SCOPE),
        "legacy scope should be preserved after clear()"
    );
    assert!(
        !on_disk.contains_key(&mgr.scope),
        "current scope should be removed after clear()"
    );
}
#[test]
fn is_data_collection_disabled_matrix() {
    let cases: &[(&[&str], bool, bool)] = &[
        (&["BLOCKED_REASON_NO_LOGS"], false, true),
        (&["BLOCKED_REASON_NO_LOGS_MODERATED"], false, true),
        (&[], true, true),
        (&["BLOCKED_REASON_NO_LOGS"], true, true),
        (&[], false, false),
        (
            &["BLOCKED_REASON_BILLING", "BLOCKED_REASON_SUSPENDED"],
            false,
            false,
        ),
        (&["BLOCKED_REASON_BILLING"], true, true),
        (
            &["BLOCKED_REASON_BILLING", "BLOCKED_REASON_NO_LOGS"],
            false,
            true,
        ),
    ];
    for (reasons, opt_out, expected) in cases {
        let auth = GrokAuth {
            team_blocked_reasons: reasons.iter().map(|s| (*s).into()).collect(),
            coding_data_retention_opt_out: *opt_out,
            ..GrokAuth::test_default()
        };
        assert_eq!(
            auth.is_data_collection_disabled(),
            *expected,
            "reasons={reasons:?} opt_out={opt_out} expected={expected}",
        );
    }
}
/// Fail directions of the two `AuthManager` collection predicates.
/// `is_data_collection_disabled` fails open on missing credentials, the legacy behavior the telemetry and sync gates share.
/// `allows_data_collection` fails closed: nothing may leave the machine while privacy state is unknown, e.g. after a mid-session `/logout`.
#[test]
fn manager_collection_predicates_fail_directions() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    assert!(!mgr.is_data_collection_disabled());
    assert!(
        !mgr.allows_data_collection(),
        "missing credential must fail closed for collection"
    );
    mgr.hot_swap(GrokAuth::test_default());
    assert!(!mgr.is_data_collection_disabled());
    assert!(mgr.allows_data_collection());
    mgr.hot_swap(GrokAuth {
        coding_data_retention_opt_out: true,
        ..GrokAuth::test_default()
    });
    assert!(mgr.is_data_collection_disabled());
    assert!(!mgr.allows_data_collection());
    mgr.hot_swap(GrokAuth::test_default());
    assert!(mgr.allows_data_collection(), "precondition");
    mgr.clear_in_memory();
    assert!(
        !mgr.allows_data_collection(),
        "cleared credentials must close the collection gate"
    );
}
#[test]
fn token_suffix_matrix() {
    let cases: &[(&str, &str)] = &[
        ("abcdefghijklmnop", "efghijklmnop"),
        ("short", "short"),
        ("", ""),
        ("123456789012", "123456789012"),
    ];
    for (input, expected) in cases {
        assert_eq!(bearer_suffix(input), *expected, "input={input:?}");
    }
}
#[test]
fn hot_swap_updates_in_memory_without_disk() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    assert!(mgr.current().is_none());
    let auth = GrokAuth {
        key: "swapped".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.hot_swap(auth);
    assert_eq!(mgr.current().unwrap().key, "swapped");
    assert!(mgr.read_disk_auth().is_none());
}
#[test]
fn try_use_disk_token_accepts_valid_disk_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let valid_disk = GrokAuth {
        key: "valid-disk".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let result = mgr.try_use_disk_token(Some(&valid_disk), RefreshReason::PreRequest);
    assert_eq!(result.unwrap().key, "valid-disk");
    assert_eq!(mgr.current().unwrap().key, "valid-disk");
}
#[test]
fn try_use_disk_token_rejects_expired_disk_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let expired_disk = make_auth(
        Some(Timestamp::now() - SignedDuration::from_hours(1)),
        Timestamp::now(),
    );
    assert_eq!(
        mgr.try_use_disk_token(Some(&expired_disk), RefreshReason::PreRequest)
            .err(),
        Some(DiskTokenDecline::Expired)
    );
}
#[test]
fn try_use_disk_token_rejects_same_key_on_server_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let auth = GrokAuth {
        key: "same-key".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.hot_swap(auth.clone());
    assert_eq!(
        mgr.try_use_disk_token(Some(&auth), RefreshReason::ServerRejected)
            .err(),
        Some(DiskTokenDecline::SameKeyAsRejected)
    );
}
#[test]
fn try_use_disk_token_accepts_different_key_on_server_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let mem_auth = GrokAuth {
        key: "old-key".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.hot_swap(mem_auth);
    let disk_auth = GrokAuth {
        key: "new-key".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let result = mgr.try_use_disk_token(Some(&disk_auth), RefreshReason::ServerRejected);
    assert_eq!(result.unwrap().key, "new-key");
}
/// Disk lagging memory (`update()` kept a mint after a failed disk write) is not a sibling rotation.
/// A valid disk token minted BEFORE the live in-memory one must not clobber it.
/// On ServerRejected that would restore the very bearer the caller is rejecting.
#[test]
fn try_use_disk_token_skips_disk_token_older_than_memory_mint() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let fresh_mint = GrokAuth {
        key: "fresh-mint".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.hot_swap(fresh_mint);
    let lagging_disk = GrokAuth {
        key: "stale-disk".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_mins(30)),
            Timestamp::now() - SignedDuration::from_hours(1),
        )
    };
    for reason in [RefreshReason::PreRequest, RefreshReason::ServerRejected] {
        assert_eq!(
            mgr.try_use_disk_token(Some(&lagging_disk), reason).err(),
            Some(DiskTokenDecline::LaggingMemoryMint),
            "an older disk token must not clobber the in-memory mint ({reason:?})"
        );
        assert_eq!(mgr.current().unwrap().key, "fresh-mint");
    }
}
/// The lagging-mint guard must hold when the in-memory bearer sits inside the early-invalidation buffer. That is the exact state that routes a refresh into the adopt paths.
/// `current()` hides a buffered bearer, so a `current()`-gated guard was skipped in precisely that window. A lagging disk token could then clobber the newest local mint.
#[test]
fn try_use_disk_token_lagging_guard_holds_for_buffered_in_memory_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let buffered_mint = GrokAuth {
        key: "buffered-mint".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_mins(2)),
            Timestamp::now(),
        )
    };
    mgr.hot_swap(buffered_mint);
    assert!(mgr.current().is_none(), "bearer is inside the buffer");
    let lagging_disk = GrokAuth {
        key: "stale-disk".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_mins(30)),
            Timestamp::now() - SignedDuration::from_hours(1),
        )
    };
    for reason in [RefreshReason::PreRequest, RefreshReason::ServerRejected] {
        assert_eq!(
            mgr.try_use_disk_token(Some(&lagging_disk), reason).err(),
            Some(DiskTokenDecline::LaggingMemoryMint),
            "a buffered bearer is still the newest mint ({reason:?})"
        );
        assert_eq!(mgr.current_or_expired().unwrap().key, "buffered-mint");
    }
}
/// `pick_up_sibling_token` routes through the shared enforcement point.
/// It refuses a lagging disk token instead of replacing a newer in-memory mint.
/// Previously it checked only expiry and key and wrote state directly.
#[test]
fn pick_up_sibling_token_refuses_lagging_disk_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let fresh_mint = GrokAuth {
        key: "fresh-mint".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.hot_swap(fresh_mint);
    let lagging_disk = GrokAuth {
        key: "stale-disk".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_mins(30)),
            Timestamp::now() - SignedDuration::from_hours(1),
        )
    };
    let mut store = AuthStore::new();
    store.insert(scope, lagging_disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    assert!(
        !mgr.pick_up_sibling_token(),
        "a lagging disk token is not an adoption"
    );
    assert_eq!(mgr.current().unwrap().key, "fresh-mint");
}
/// An expired in-memory token while another process has already refreshed on disk.
/// The manager should pick up the valid disk token via try_use_disk_token instead of attempting its own refresh.
#[tokio::test]
async fn disk_refresh_wins_over_expired_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let expired = GrokAuth {
        key: "expired-key".into(),
        refresh_token: Some("old-rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired);
    assert!(mgr.is_expired());
    assert!(mgr.current().is_none());
    let fresh_disk = GrokAuth {
        key: "fresh-key-from-sibling".into(),
        refresh_token: Some("new-rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, fresh_disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let _lock = mgr
        .try_lock_auth_file_async(StdDuration::from_secs(1), lock::Heartbeat::Skip)
        .await
        .into_guard();
    assert!(_lock.is_some());
    let disk_auth = mgr.read_disk_auth();
    assert!(disk_auth.is_some());
    assert!(!is_expired(disk_auth.as_ref().unwrap()));
    let result = mgr.try_use_disk_token(disk_auth.as_ref(), RefreshReason::PreRequest);
    assert_eq!(result.unwrap().key, "fresh-key-from-sibling");
    assert_eq!(mgr.current().unwrap().key, "fresh-key-from-sibling");
}
struct CountingRefresher {
    call_count: Arc<AtomicU32>,
    delay: StdDuration,
}
#[async_trait::async_trait]
impl TokenRefresher for CountingRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        let fresh = GrokAuth {
            key: "fresh-token".into(),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            refresh_token: Some("rt-new".into()),
            ..GrokAuth::test_default()
        };
        crate::refresh::RefreshOutcome::Success(Box::new(fresh))
    }
}
struct FailingRefresher {
    call_count: Arc<AtomicU32>,
}
#[async_trait::async_trait]
impl TokenRefresher for FailingRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        crate::refresh::RefreshOutcome::permanent(
            crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
            None,
        )
    }
}
/// Record a permanent failure scoped to the auth manager's current (or expired) credential key, mirroring what `refresh_chain` does in production.
fn record_permanent_failure(
    auth_manager: &AuthManager,
    reason: crate::error::RefreshTokenFailedReason,
) {
    let key = auth_manager
        .current()
        .or_else(|| auth_manager.expired_auth())
        .map(|a| a.key)
        .unwrap_or_default();
    auth_manager.record_permanent_failure(key, reason.into());
}
/// A process whose sibling already rotated the token must adopt it BEFORE contending the file lock.
/// With the file lock held elsewhere for the whole call, `refresh_chain` still returns the sibling token promptly, with no IdP call.
#[tokio::test]
async fn refresh_chain_adopts_sibling_pre_lock_without_file_lock() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.hot_swap(GrokAuth {
        key: "expired-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("old-rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let fresh_disk = GrokAuth {
        key: "fresh-key-from-sibling".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("new-rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, fresh_disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let calls = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: calls.clone(),
        delay: StdDuration::ZERO,
    }));
    let _held = mgr
        .try_lock_auth_file_async(REFRESH_LOCK_TIMEOUT, lock::Heartbeat::Attach)
        .await
        .into_guard()
        .expect("uncontended first acquisition");
    let adopted = tokio::time::timeout(
        StdDuration::from_secs(2),
        mgr.refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        ),
    )
    .await
    .expect("pre-lock adoption must not wait on the held file lock")
    .expect("adoption returns the sibling token");
    assert_eq!(adopted.key, "fresh-key-from-sibling");
    assert_eq!(mgr.current().unwrap().key, "fresh-key-from-sibling");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "a pure adoption must not reach the IdP"
    );
}
/// ServerRejected with the disk token identical to the rejected one must NOT adopt pre-lock.
/// The caller needs a genuinely new credential, so it falls through to a locked mint.
#[tokio::test]
async fn refresh_chain_server_rejected_same_key_skips_pre_lock_adopt() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let rejected = GrokAuth {
        key: "rejected-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-live".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(rejected.clone());
    let mut store = AuthStore::new();
    store.insert(scope, rejected);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let calls = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: calls.clone(),
        delay: StdDuration::ZERO,
    }));
    let minted = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect("locked mint");
    assert_eq!(minted.key, "fresh-token");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "a same-key disk token must mint under the file lock"
    );
}
/// A sibling token inside the expiry buffer is not adoptable: the pre-lock check declines and the chain mints under the file lock.
/// Adoption can then never hand back a token the next request would immediately re-refresh.
#[tokio::test]
async fn refresh_chain_pre_lock_adopt_ignores_expired_disk_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.hot_swap(GrokAuth {
        key: "expired-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("old-rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let buffered_disk = GrokAuth {
        key: "buffered-sibling-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-buffered".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(3)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, buffered_disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let calls = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: calls.clone(),
        delay: StdDuration::ZERO,
    }));
    let minted = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect("locked mint");
    assert_eq!(minted.key, "fresh-token");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "a buffered-expired disk token must not be adopted"
    );
}
/// Disk lagging memory must not be "adopted" pre-lock.
/// Here a live mint sits in memory and an older still-valid token sits on disk (`update()`'s disk write failed).
/// `refresh_chain` returns the in-memory mint untouched instead of hot-swapping the older bearer back in.
#[tokio::test]
async fn refresh_chain_pre_lock_adopt_skips_disk_token_older_than_memory() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let lagging_disk = GrokAuth {
        key: "stale-disk-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(30)),
        create_time: Timestamp::now() - SignedDuration::from_hours(1),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, lagging_disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    mgr.hot_swap(GrokAuth {
        key: "fresh-mint-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-new".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let calls = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: calls.clone(),
        delay: StdDuration::ZERO,
    }));
    let auth = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect("in-memory mint is returned");
    assert_eq!(auth.key, "fresh-mint-key");
    assert_eq!(mgr.current().unwrap().key, "fresh-mint-key");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "neither adoption nor a mint may replace the fresher in-memory token"
    );
}
/// Same lagging-disk guard on the only path that reaches it with a live mint.
/// With a valid in-memory token `PreRequest` short-circuits at the recheck, so only `ServerRejected` carries a live mint into `AdoptBeforeLock`.
/// A different-key disk token minted well before the rejected one must not be adopted; the chain mints under the file lock instead.
#[tokio::test]
async fn refresh_chain_server_rejected_skips_lagging_disk_token_pre_lock() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let lagging_disk = GrokAuth {
        key: "stale-disk-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(30)),
        create_time: Timestamp::now() - SignedDuration::from_mins(10),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, lagging_disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    mgr.hot_swap(GrokAuth {
        key: "rejected-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-live".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let calls = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: calls.clone(),
        delay: StdDuration::ZERO,
    }));
    let minted = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect("locked mint");
    assert_eq!(minted.key, "fresh-token");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "a lagging disk token must not be adopted in place of the rejected mint"
    );
}
/// The bounded wrapper returns a transient error at the deadline WITHOUT dropping the mint.
/// The spawned chain finishes afterwards, hot-swaps the minted token, and persists it to disk.
/// The rotated refresh token is never abandoned and siblings can adopt it.
#[tokio::test]
async fn refresh_chain_bounded_times_out_without_dropping_mint() {
    /// Signals just before returning `Success`, so the test can await the mint's completion instead of polling on a scheduler-dependent clock.
    struct SlowSignallingRefresher {
        call_count: Arc<AtomicU32>,
        returning: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl TokenRefresher for SlowSignallingRefresher {
        async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
            self.call_count.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(StdDuration::from_secs(5)).await;
            let fresh = GrokAuth {
                key: "fresh-token".into(),
                expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
                refresh_token: Some("rt-new".into()),
                ..GrokAuth::test_default()
            };
            self.returning.notify_one();
            crate::refresh::RefreshOutcome::Success(Box::new(fresh))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "expired-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("old-rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let calls = Arc::new(AtomicU32::new(0));
    let returning = Arc::new(tokio::sync::Notify::new());
    mgr.set_refresher(Arc::new(SlowSignallingRefresher {
        call_count: calls.clone(),
        returning: returning.clone(),
    }));
    let started = Instant::now();
    let result = mgr
        .refresh_chain_bounded(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            StdDuration::from_millis(250),
        )
        .await;
    let err = result.expect_err("the deadline elapses before the slow mint");
    assert!(err.is_transient(), "the deadline maps to a retryable error");
    assert!(
        err.to_string().contains("bounded refresh deadline elapsed"),
        "timeout arm, not a refresh failure: {err}"
    );
    assert!(
        started.elapsed() < StdDuration::from_secs(5),
        "the caller returns at ~budget, not the refresher's sleep"
    );
    tokio::time::timeout(StdDuration::from_secs(30), returning.notified())
        .await
        .expect("the spawned refresh_chain must run the refresher to completion");
    let deadline = Instant::now() + StdDuration::from_secs(5);
    while mgr.current().map(|a| a.key).as_deref() != Some("fresh-token") {
        assert!(
            Instant::now() < deadline,
            "mint must be hot-swapped after the refresher returns"
        );
        tokio::time::sleep(StdDuration::from_millis(25)).await;
    }
    assert_eq!(
        mgr.read_disk_auth().map(|a| a.key).as_deref(),
        Some("fresh-token"),
        "mint must be persisted for sibling adoption, not only hot-swapped"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "exactly one IdP call: bounded return must not re-mint"
    );
}
/// With `inner == None` but a dead refresh token on disk, the refresher still exchanges that disk RT.
/// The verdict must be keyed on the credential actually tried (the disk RT).
/// Repeated reactive refreshes then short-circuit on it instead of hammering the IdP.
#[tokio::test]
async fn storm_cap_engages_with_empty_inner_and_dead_disk_refresh_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let dead = GrokAuth {
        key: "disk-dead".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-dead".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = read_auth_json(&dir.path().join("auth.json")).unwrap_or_default();
    store.insert(scope, dead);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    assert!(mgr.current_or_expired().is_none(), "inner must be empty");
    let calls = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(FailingRefresher {
        call_count: calls.clone(),
    }));
    for _ in 0..5 {
        let _ = mgr
            .refresh_chain(
                TokenType::OidcSession,
                RefreshReason::ServerRejected,
                RefreshUrgency::UserFacing,
            )
            .await;
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "storm cap must hold the IdP to one call even with empty inner + dead disk RT",
    );
}
/// Record/check consistency: in-mem and disk are DIFFERENT stale credentials. The refresher reports the disk key as `tried_key`; `ClientRejected` retains credentials, so the verdict stays scoped to disk.
/// Swapping the in-mem bearer must not re-open the IdP (a verdict mis-keyed to the in-mem bearer would read absent after the swap).
/// The `tried_key == None` fallback (external-binary flow) is covered by `storm_cap_engages_with_empty_inner_and_dead_disk_refresh_token`.
#[tokio::test]
async fn verdict_not_keyed_on_in_mem_bearer() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.hot_swap(GrokAuth {
        key: "mem-stale".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-mem".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let disk = GrokAuth {
        key: "disk-stale".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-disk".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = read_auth_json(&dir.path().join("auth.json")).unwrap_or_default();
    store.insert(scope, disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let calls = Arc::new(AtomicU32::new(0));
    struct TriedKeyClientRejected {
        tried_key: String,
        call_count: Arc<AtomicU32>,
    }
    #[async_trait::async_trait]
    impl TokenRefresher for TriedKeyClientRejected {
        async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
            self.call_count.fetch_add(1, Ordering::SeqCst);
            crate::refresh::RefreshOutcome::permanent(
                crate::error::RefreshTokenFailedReason::ClientRejected,
                Some(self.tried_key.clone()),
            )
        }
    }
    mgr.set_refresher(Arc::new(TriedKeyClientRejected {
        tried_key: "disk-stale".into(),
        call_count: calls.clone(),
    }));
    let _ = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "first call hits the IdP once"
    );
    assert!(
        mgr.read_disk_auth().is_some(),
        "ClientRejected must retain the disk credential the verdict is keyed on",
    );
    mgr.hot_swap(GrokAuth {
        key: "mem-stale-2".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-mem-2".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let _ = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "verdict keyed on the tried disk credential must survive an in-mem swap",
    );
}
/// A refresh that obtains a fresh token but cannot write it to disk must return `Transient` AND still swap the in-memory bearer to the fresh token.
/// That is the "always update in-memory even if the disk write failed" invariant; without it a disk hiccup strands the session.
/// The write is failed deterministically (root-safe) via the path-scoped `WRITE_FAULT_PATH` injection in `storage.rs`. The auth.json read (file absent) and the file lock still succeed.
#[tokio::test]
async fn refresh_persist_failure_is_transient_but_swaps_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "stale".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    struct FaultGuard;
    impl Drop for FaultGuard {
        fn drop(&mut self) {
            *crate::storage::WRITE_FAULT_PATH
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
    let _fault = FaultGuard;
    *crate::storage::WRITE_FAULT_PATH
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(dir.path().join("auth.json"));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::ZERO,
    }));
    let err = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect_err("persist failure must surface an error");
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Transient(_))),
        "persist failure must be transient (retryable), got {err:?}",
    );
    assert_eq!(
        mgr.current().map(|a| a.key),
        Some("fresh-token".to_string()),
        "in-memory bearer must hold the fresh token despite the failed disk write",
    );
}
#[tokio::test]
async fn auth_concurrent_refresh_deduplicates() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let expired = GrokAuth {
        key: "expired-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(50),
    }));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let m = mgr.clone();
        handles.push(tokio::spawn(async move { m.auth().await }));
    }
    let mut results = Vec::new();
    for h in handles {
        results.push(h.await.unwrap());
    }
    for r in &results {
        assert_eq!(
            r.as_ref().unwrap().key,
            "fresh-token",
            "all tasks must get the fresh token"
        );
    }
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "refresher must be called exactly once despite 4 concurrent callers"
    );
}
/// Concurrent 401 reauth on one manager shares a single refresh and must not deadlock.
/// Callers serialize on `refresh_lock`; the leader records the rotated bearer before releasing, so `RefreshStep::Recheck` short-circuits every follower on `ServerRejected`.
/// The join bound is well below the auth.json file lock waits (`AUTH_LOCK_TIMEOUT`, `REFRESH_LOCK_TIMEOUT`) so a hang is an in-process deadlock, not a slow file lock.
#[tokio::test]
async fn concurrent_reauth_shares_one_refresh_without_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let expired = GrokAuth {
        key: "expired-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        create_time: Timestamp::now() - SignedDuration::from_hours(2),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired);
    let call_count = Arc::new(AtomicU32::new(0));
    // The delay lets every caller pass the pre-lock Recheck and queue on `refresh_lock` before the leader records the rotated bearer.
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(100),
    }));
    let rejected = mgr.current_or_expired();
    let mut handles = Vec::new();
    for _ in 0..4 {
        let m = mgr.clone();
        let rejected = rejected.clone();
        handles.push(tokio::spawn(async move {
            m.unauthorized_recovery(rejected, crate::recovery::RecoverySource::Turn)
                .next()
                .await
        }));
    }
    let results = tokio::time::timeout(StdDuration::from_secs(5), async {
        let mut results = Vec::new();
        for h in handles {
            results.push(h.await.unwrap());
        }
        results
    })
    .await
    .expect("concurrent reauth must finish without deadlock");
    for r in &results {
        assert_eq!(
            r.as_ref().unwrap().key,
            "fresh-token",
            "all reauth callers must get the fresh token"
        );
    }
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "concurrent reauth must share one refresh despite 4 callers"
    );
}
#[tokio::test]
async fn auth_permanent_failure_stops_retries() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let expired = GrokAuth {
        key: "expired-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(FailingRefresher {
        call_count: call_count.clone(),
    }));
    let err1 = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err1, AuthError::Refresh(RefreshTokenError::Permanent(_))),
        "first call should return PermanentFailure, got: {err1:?}"
    );
    let err2 = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err2, AuthError::Refresh(RefreshTokenError::Permanent(_))),
        "second call should return PermanentFailure, got: {err2:?}"
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "refresher must be called exactly once"
    );
    let valid = GrokAuth {
        key: "new-valid-key".into(),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(valid);
    assert_eq!(mgr.auth().await.unwrap().key, "new-valid-key");
}
/// auth() re-reads disk via pick_up_sibling_token and returns the sibling-written token when the in-memory token is stale.
#[tokio::test]
async fn auth_legacy_session_picks_up_sibling_disk_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.hot_swap(GrokAuth {
        key: "stale-oidc".into(),
        auth_mode: AuthMode::Oidc,
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let fresh = GrokAuth {
        key: "fresh-from-sibling".into(),
        auth_mode: AuthMode::Oidc,
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, fresh);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let auth = mgr.auth().await.expect("should pick up sibling token");
    assert_eq!(auth.key, "fresh-from-sibling");
}
/// refresh_chain returns TransientFailure when the refresher reports one.
#[tokio::test]
async fn refresh_chain_surfaces_transient_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "expired".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    struct TransientRefresher;
    #[async_trait::async_trait]
    impl TokenRefresher for TransientRefresher {
        async fn refresh(&self, _: RefreshReason) -> crate::refresh::RefreshOutcome {
            crate::refresh::RefreshOutcome::TransientFailure {
                message: "idp timeout".into(),
                suspected_consumed_rt: None,
            }
        }
    }
    mgr.set_refresher(Arc::new(TransientRefresher));
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Transient(_))),
        "TransientFailure should surface as a transient refresh error, got {err:?}"
    );
}
/// Regression: `current()` and `auth()` must agree on whether an expired API key is usable.
/// Pre-fix, `current()` filtered with `!is_token_expired()` (returning None) while the `auth()` `TokenType::ApiKey` branch cloned the stale entry.
/// The UI saw "logged out" while downstream consumers (trace upload, MCP, embeddings) sent the stale key and hit 401.
#[tokio::test]
async fn auth_returns_expired_api_key_consistently_with_current() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let expired_key = GrokAuth {
        key: "stale-api-key".into(),
        auth_mode: AuthMode::ApiKey,
        create_time: Timestamp::now() - SignedDuration::from_secs(60 * 86_400),
        expires_at: None,
        refresh_token: None,
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired_key);
    assert!(
        mgr.current().is_none(),
        "current() must hide the expired api_key (matches UI/login state)"
    );
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::TokenExpiredNoRefresh),
        "auth() must report TokenExpiredNoRefresh for expired api_key, got: {err:?}",
    );
    assert!(
        mgr.get_valid_token().await.is_err(),
        "get_valid_token() must error rather than return the stale key"
    );
    let fresh_key = GrokAuth {
        key: "fresh-api-key".into(),
        auth_mode: AuthMode::ApiKey,
        create_time: Timestamp::now(),
        expires_at: None,
        refresh_token: None,
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(fresh_key);
    assert_eq!(
        mgr.current().map(|a| a.key).as_deref(),
        Some("fresh-api-key")
    );
    assert_eq!(
        mgr.get_valid_token().await.ok().as_deref(),
        Some("fresh-api-key")
    );
}
/// Regression: after a permanent refresh failure (e.g. `invalid_grant`), the proactive refresh task must back off. Pre-fix, an expired token with a cached PermanentFailure looped: `sleep_dur=0`, `auth()`, error, repeat.
/// Verified by observing the loop's iteration counter directly. A 300ms window tolerates at most a few iterations (one initial failure-recording pass, then back-off). Pre-fix the counter would have been in the thousands.
#[tokio::test]
async fn proactive_refresh_backs_off_on_permanent_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let expired = GrokAuth {
        key: "expired".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(FailingRefresher {
        call_count: call_count.clone(),
    }));
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    tokio::time::sleep(PROACTIVE_MIN_SLEEP + StdDuration::from_millis(500)).await;
    let iterations = mgr.proactive_iteration_count();
    let after_failure = call_count.load(Ordering::SeqCst);
    assert!(
        iterations <= 5,
        "proactive refresh busy-looped after permanent failure: \
         {iterations} iterations (refresher calls: {after_failure})",
    );
    assert!(
        after_failure <= 1,
        "refresher must be invoked at most once before the permanent \
         failure is recorded, got {after_failure} calls"
    );
    assert!(
        mgr.current_or_expired().is_none(),
        "permanent refresh failure must clear credentials",
    );
    assert!(
        mgr.manual_auth_last_emit().is_none(),
        "the proactive background loop must not emit a manual_auth event",
    );
    cancel.cancel();
}
struct TransientRefresher {
    call_count: Arc<AtomicU32>,
}
#[async_trait::async_trait]
impl TokenRefresher for TransientRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        crate::refresh::RefreshOutcome::transient("authority unreachable")
    }
}
/// Regression: a transient refresh failure on a token that is still wire-valid must back the proactive loop off.
/// `auth()` serves the cached token on that path (grace), so pre-fix the loop read it as a success, reset its failure counter, and re-ran the refresher every `PROACTIVE_MIN_SLEEP`.
/// That spent a refresher's strike budget (e.g. `ExternalBinaryRefresher`) within seconds of the first blip.
#[tokio::test]
async fn proactive_refresh_backs_off_when_grace_serves_the_cached_token() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let soft_expired = GrokAuth {
        key: "soft-expired".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(soft_expired);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(TransientRefresher {
        call_count: call_count.clone(),
    }));
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    tokio::time::sleep(PROACTIVE_MIN_SLEEP + StdDuration::from_millis(2500)).await;
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "a grace-served token must count as a failed renewal and back off, not retry every second",
    );
    assert_eq!(
        mgr.current_wire_valid().map(|a| a.key).as_deref(),
        Some("soft-expired"),
        "the wire-valid token stays served while the loop backs off",
    );
    cancel.cancel();
}
/// Refresher that always mints a token whose whole lifetime sits inside the early-invalidation buffer.
struct ShortLivedRefresher {
    call_count: Arc<AtomicU32>,
}
#[async_trait::async_trait]
impl TokenRefresher for ShortLivedRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        let n = self.call_count.fetch_add(1, Ordering::SeqCst) + 1;
        crate::refresh::RefreshOutcome::Success(Box::new(GrokAuth {
            key: format!("short-lived-{n}"),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt".into()),
            expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
            ..GrokAuth::test_default()
        }))
    }
}
/// A successful refresh into a token that is still inside the buffer is progress, not a failed renewal.
/// The loop must judge by the credential changing, not by `is_token_expired()`, or an authority minting short-lived tokens would be driven into the failure backoff on every success.
#[tokio::test]
async fn proactive_refresh_counts_a_short_lived_renewal_as_progress() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "short-lived-0".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(ShortLivedRefresher {
        call_count: call_count.clone(),
    }));
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    tokio::time::sleep(PROACTIVE_MIN_SLEEP + StdDuration::from_millis(2500)).await;
    assert!(
        call_count.load(Ordering::SeqCst) >= 2,
        "a renewal into a short-lived token must not trigger the failure backoff (calls={})",
        call_count.load(Ordering::SeqCst)
    );
    assert_ne!(
        mgr.current_wire_valid().map(|a| a.key).as_deref(),
        Some("short-lived-0"),
        "the renewed credential is installed",
    );
    cancel.cancel();
}
/// Refresher that re-issues the same opaque bearer with a later expiry on every run.
struct ReissuingRefresher {
    call_count: Arc<AtomicU32>,
}
#[async_trait::async_trait]
impl TokenRefresher for ReissuingRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        crate::refresh::RefreshOutcome::Success(Box::new(GrokAuth {
            key: "same-opaque-bearer".into(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt".into()),
            expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
            ..GrokAuth::test_default()
        }))
    }
}
/// An authority may answer a refresh with the same opaque bearer and a later `expires_at`.
/// That is a new issuance and therefore progress; judging by the key alone would drive every such success into the failure backoff.
#[tokio::test]
async fn proactive_refresh_counts_a_reissued_bearer_as_progress() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "same-opaque-bearer".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(ReissuingRefresher {
        call_count: call_count.clone(),
    }));
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    tokio::time::sleep(PROACTIVE_MIN_SLEEP + StdDuration::from_millis(2500)).await;
    assert!(
        call_count.load(Ordering::SeqCst) >= 2,
        "a re-issued bearer with a later expiry is progress, not a failed renewal (calls={})",
        call_count.load(Ordering::SeqCst)
    );
    cancel.cancel();
}
/// Regression: `start_proactive_refresh` must be idempotent. Without the guard a second call on the same `Arc<AuthManager>` would `tokio::spawn` two background tasks racing on the same in-memory state.
/// `proactive_iteration_count` is vacuous here: the ApiKey fixture (`expires_at: None`) makes every task sleep for `BACKOFF_INTERVAL` immediately.
/// `proactive_start_count()` is bumped inside the `compare_exchange` success branch, so it reads exactly 1 when the guard fires and N otherwise.
#[tokio::test]
async fn start_proactive_refresh_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let stale_api_key = GrokAuth {
        key: "stale-api-key".into(),
        auth_mode: AuthMode::ApiKey,
        create_time: Timestamp::now() - SignedDuration::from_secs(60 * 86_400),
        expires_at: None,
        refresh_token: None,
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(stale_api_key);
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    mgr.start_proactive_refresh(cancel.clone());
    mgr.start_proactive_refresh(cancel.clone());
    assert_eq!(
        mgr.proactive_start_count(),
        1,
        "start_proactive_refresh idempotency guard failed; expected exactly \
         1 spawn after 3 calls",
    );
    cancel.cancel();
}
/// Proactive path: a near-expiry OIDC token makes the background task fire refresh_chain(PreRequest), and the consumer sees the fresh token.
#[tokio::test]
async fn proactive_refresh_and_consumer_see_fresh_token_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "soon-to-expire".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-original".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_secs(2)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    tokio::time::sleep(PROACTIVE_MIN_SLEEP + StdDuration::from_millis(1000)).await;
    assert!(call_count.load(Ordering::SeqCst) >= 1);
    assert_eq!(mgr.get_valid_token().await.unwrap(), "fresh-token");
    cancel.cancel();
}
/// Reactive path: an expired OIDC token goes through try_recover_unauthorized, refresh_chain(ServerRejected), and the refresher.
/// The consumer sees the fresh token.
#[tokio::test]
async fn reactive_401_recovery_produces_fresh_token_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "expired-bearer".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-valid".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_mins(10)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    assert!(
        mgr.try_recover_unauthorized(crate::recovery::RecoverySource::Background)
            .await
    );
    assert_eq!(call_count.load(Ordering::SeqCst), 1);
    assert_eq!(mgr.get_valid_token().await.unwrap(), "fresh-token");
}
/// A different refresh token on disk with an expired access token: demote to transient so a sibling's still-usable RT is not wiped by permanent clear.
#[tokio::test]
async fn refresh_chain_demotes_when_disk_rt_differs_even_if_at_expired() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let stale = GrokAuth {
        key: "stale-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(stale);
    let sibling = GrokAuth {
        key: "sibling-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-new".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_mins(30)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, sibling.clone());
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    struct FailingRefresher;
    #[async_trait::async_trait]
    impl crate::refresh::TokenRefresher for FailingRefresher {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            crate::refresh::RefreshOutcome::permanent(
                crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
                None,
            )
        }
    }
    mgr.set_refresher(Arc::new(FailingRefresher));
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Transient(_))),
        "disk RT mismatch must demote even when sibling AT is expired, got: {err:?}",
    );
    assert_eq!(
        mgr.read_disk_auth().and_then(|a| a.refresh_token),
        Some("rt-new".into()),
        "sibling RT on disk must not be wiped when AT is only expired",
    );
    assert!(
        mgr.permanent_failure().is_none(),
        "demotion must not record a sticky permanent verdict",
    );
}
/// Regression test for the multi-process logout incident. This is the shape `OidcRefresher` actually emits in production: `tried_key` *and* `tried_refresh_token` are both `Some`.
/// The pre-existing demotion tests all built the outcome with `tried_key = None` (the external-binary shape). They passed while the OIDC path was gated behind `tried_key.is_none()` and could never demote.
/// Scenario: a sibling rotated the RT while our token exchange was in flight, so the IdP rejected the RT we spent. That is a lost race, not a revoked session: it must demote to transient and leave the sibling's credential on disk untouched.
#[tokio::test]
async fn refresh_chain_demotes_when_attributed_tried_rt_differs_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let tried = GrokAuth {
        key: "tried-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-spent".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(tried.clone());
    let sibling = GrokAuth {
        key: "sibling-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-successor".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_mins(30)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, sibling);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    struct AttributedRejection(GrokAuth);
    #[async_trait::async_trait]
    impl TokenRefresher for AttributedRejection {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            crate::refresh::RefreshOutcome::permanent_for(
                crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
                &self.0,
            )
        }
    }
    mgr.set_refresher(Arc::new(AttributedRejection(tried)));
    let err = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Transient(_))),
        "a rejected RT that disk has already rotated past is a lost race, \
         not a revoked session; must demote to transient, got: {err:?}",
    );
    assert_eq!(
        mgr.read_disk_auth().and_then(|a| a.refresh_token),
        Some("rt-successor".into()),
        "the sibling's successor RT must survive our rejection",
    );
    assert!(
        mgr.permanent_failure().is_none(),
        "demotion must not record a sticky verdict that locks out every \
         sibling process until the user re-runs `grok login`",
    );
}
/// The demotion must *not* fire when disk still holds the very RT that was just rejected.
/// Nobody rotated, the session really is dead, and holding on to a known-revoked credential would loop forever.
#[tokio::test]
async fn refresh_chain_still_discards_when_attributed_tried_rt_matches_disk() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let tried = GrokAuth {
        key: "only-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-revoked".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(tried.clone());
    let mut store = AuthStore::new();
    store.insert(scope, tried.clone());
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    struct AttributedRejection(GrokAuth);
    #[async_trait::async_trait]
    impl TokenRefresher for AttributedRejection {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            crate::refresh::RefreshOutcome::permanent_for(
                crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
                &self.0,
            )
        }
    }
    mgr.set_refresher(Arc::new(AttributedRejection(tried)));
    let err = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Permanent(_))),
        "an un-rotated rejected RT is a genuinely dead session, got: {err:?}",
    );
    assert!(
        mgr.permanent_failure().is_some(),
        "a genuine revocation must still record a verdict",
    );
}
/// Disk-first invalid_grant must not wipe an untried in-memory successor RT (memory ahead of disk after a failed persist of a successful rotation).
#[tokio::test]
async fn permanent_rtr_clears_only_the_tried_side_when_rts_diverge() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.hot_swap(GrokAuth {
        key: "mem-successor".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-new".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    });
    let disk = GrokAuth {
        key: "disk-predecessor".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, disk);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let calls = Arc::new(AtomicU32::new(0));
    struct TriedDiskRtr(Arc<AtomicU32>);
    #[async_trait::async_trait]
    impl TokenRefresher for TriedDiskRtr {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            crate::refresh::RefreshOutcome::permanent(
                crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
                Some("disk-predecessor".into()),
            )
        }
    }
    mgr.set_refresher(Arc::new(TriedDiskRtr(calls.clone())));
    let err = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Permanent(_))),
        "must surface permanent for the tried disk RT, got: {err:?}",
    );
    assert!(
        mgr.read_disk_auth().is_none(),
        "rejected disk predecessor must be cleared",
    );
    assert_eq!(
        mgr.current_or_expired().and_then(|a| a.refresh_token),
        Some("rt-new".into()),
        "untried in-memory successor RT must not be wiped",
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
/// A permanent verdict that retains credentials (ClientRejected) still graces an AT inside the expiry buffer but valid on the wire.
#[tokio::test]
async fn client_rejected_graces_soft_expired_access_token() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "buffered-at".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_secs(30)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    });
    struct AlwaysClientRejected;
    #[async_trait::async_trait]
    impl TokenRefresher for AlwaysClientRejected {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            crate::refresh::RefreshOutcome::permanent(
                crate::error::RefreshTokenFailedReason::ClientRejected,
                Some("buffered-at".into()),
            )
        }
    }
    mgr.set_refresher(Arc::new(AlwaysClientRejected));
    let auth = mgr
        .auth()
        .await
        .expect("retain-path permanent must grace wire-valid AT");
    assert_eq!(auth.key, "buffered-at");
    assert!(
        mgr.current_or_expired().is_some(),
        "ClientRejected must retain credentials",
    );
}
/// Escalated permanent `Other` retains the AT and RT (only RefreshTokenRejected discards).
#[tokio::test]
async fn permanent_other_retains_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let session = GrokAuth {
        key: "live-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-still-valid".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(session.clone());
    let mut store = AuthStore::new();
    store.insert(GrokComConfig::default().auth_scope(), session);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    struct OtherPermanent;
    #[async_trait::async_trait]
    impl crate::refresh::TokenRefresher for OtherPermanent {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            crate::refresh::RefreshOutcome::permanent(
                crate::error::RefreshTokenFailedReason::Other,
                Some("live-key".into()),
            )
        }
    }
    mgr.set_refresher(Arc::new(OtherPermanent));
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Permanent(_))),
        "escalated Other must still surface permanent, got: {err:?}",
    );
    assert!(
        mgr.read_disk_auth().is_some(),
        "Other must not clear disk credentials",
    );
    assert_eq!(
        mgr.current_or_expired().and_then(|a| a.refresh_token),
        Some("rt-still-valid".into()),
        "Other must retain in-memory RT",
    );
}
/// Sticky permanent must not block a different credential key (sibling RT).
#[tokio::test]
async fn sticky_permanent_allows_refresh_when_attempted_key_differs() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.hot_swap(GrokAuth {
        key: "dead-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-dead".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    assert!(mgr.permanent_failure().is_some());
    let sibling = GrokAuth {
        key: "sibling-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-sibling".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_mins(30)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, sibling.clone());
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    mgr.with_inner_write(|inner| *inner = Some(sibling));
    assert!(
        mgr.permanent_failure().is_none(),
        "sticky verdict must not apply to a different credential key",
    );
    let calls = Arc::new(AtomicU32::new(0));
    struct CountingOk(Arc<AtomicU32>);
    #[async_trait::async_trait]
    impl crate::refresh::TokenRefresher for CountingOk {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            crate::refresh::RefreshOutcome::Success(Box::new(GrokAuth {
                key: "fresh-from-sibling-rt".into(),
                auth_mode: AuthMode::Oidc,
                refresh_token: Some("rt-sibling".into()),
                expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
                ..GrokAuth::test_default()
            }))
        }
    }
    mgr.set_refresher(Arc::new(CountingOk(calls.clone())));
    let auth = mgr
        .auth()
        .await
        .expect("sibling key must reach refresh_chain");
    assert_eq!(auth.key, "fresh-from-sibling-rt");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
/// Different disk RT with valid AT: adopt the sibling's token directly.
#[tokio::test]
async fn refresh_chain_demotes_to_transient_when_disk_rt_differs_and_at_valid() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let stale = GrokAuth {
        key: "stale-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(stale);
    let sibling = GrokAuth {
        key: "sibling-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-new".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-1".into()),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, sibling);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let calls = Arc::new(AtomicU32::new(0));
    struct CountingFailRefresher(Arc<AtomicU32>);
    #[async_trait::async_trait]
    impl crate::refresh::TokenRefresher for CountingFailRefresher {
        async fn refresh(
            &self,
            _reason: crate::manager::RefreshReason,
        ) -> crate::refresh::RefreshOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            crate::refresh::RefreshOutcome::permanent(
                crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
                None,
            )
        }
    }
    mgr.set_refresher(Arc::new(CountingFailRefresher(calls.clone())));
    let result = mgr.auth().await;
    assert!(
        result.is_ok(),
        "should adopt valid sibling token: {result:?}"
    );
    assert_eq!(result.unwrap().key, "sibling-key");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "refresher must not be called when disk has a valid token"
    );
}
/// Regression: after `clear()` the verdict must *read as absent*.
/// Nothing drops it explicitly; it is scoped to the cleared credential and reads through as `None` once that credential is gone.
/// Subsequent `auth()` then reports the more useful `NotLoggedIn` rather than the stale `invalid_grant` from the just-cleared session.
#[tokio::test]
async fn permanent_failure_reads_absent_after_clear_so_auth_reports_not_logged_in() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let session = GrokAuth {
        key: "broken-session".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-revoked".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(session);
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    assert!(mgr.permanent_failure().is_some());
    mgr.clear().unwrap();
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::NotLoggedIn),
        "auth() after clear() must report NotLoggedIn, got: {err:?}",
    );
    assert!(
        mgr.permanent_failure().is_none(),
        "the credential-scoped verdict must read as absent after clear()",
    );
    let session = GrokAuth {
        key: "broken-2".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-2".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(session);
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    mgr.clear_in_memory();
    // clear_in_memory drops the credential but keeps a sticky permanent
    // verdict so a just-revoked RT is not re-tried until login.
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::Refresh(RefreshTokenError::Permanent(_)) | AuthError::NotLoggedIn
        ),
        "auth() after clear_in_memory must not re-hit a dead RT, got: {err:?}",
    );
}
/// `PERMANENT_FAILURE_TTL` means "5 *real* minutes", not "5 awake minutes". A recoverable permanent failure cached just before a system suspend must expire while the machine sleeps.
/// The monotonic clock pauses across suspend, so expiry is judged on both clocks (see `ScopedRefreshFailure::recorded_at`).
/// This simulates the suspend by rewinding only the wall-clock arm and asserts the failure no longer short-circuits `auth()` on wake.
#[tokio::test]
async fn permanent_failure_expires_on_wall_clock_across_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "tok".into(),
        ..GrokAuth::test_default()
    });
    record_permanent_failure(&mgr, crate::error::RefreshTokenFailedReason::Other);
    assert!(
        mgr.permanent_failure().is_some(),
        "freshly recorded failure must be live on both clocks",
    );
    mgr.force_permanent_failure_wall_aged_out();
    assert!(
        mgr.permanent_failure().is_none(),
        "a slept-through TTL must expire the cached permanent failure on wake",
    );
    assert!(
        !mgr.has_permanent_failure(),
        "has_permanent_failure must agree with permanent_failure()",
    );
}
/// When a user has an OIDC session (auth.json) AND a model with api_key in config.toml, the OIDC token must still be refreshable.
/// auth() checks TokenType (from AuthManager), not the global auth_method_id.
#[tokio::test]
async fn oidc_refresh_not_blocked_by_model_api_key() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let expired_oidc = GrokAuth {
        key: "expired-session-token".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("valid-rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired_oidc);
    assert_eq!(mgr.token_type(), TokenType::OidcSession);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(10),
    }));
    let result = mgr.auth().await;
    assert!(result.is_ok(), "auth() should succeed via OIDC refresh");
    assert_eq!(result.unwrap().key, "fresh-token");
    assert_eq!(call_count.load(Ordering::SeqCst), 1);
}
/// A cached permanent failure backs off (at least BACKOFF_INTERVAL, plus jitter).
#[test]
fn compute_proactive_sleep_permanent_failure_returns_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let oidc = GrokAuth {
        key: "x".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(oidc);
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    let sleep = compute_proactive_sleep(&mgr);
    assert!(
        sleep >= BACKOFF_INTERVAL && sleep < BACKOFF_INTERVAL + StdDuration::from_secs(60),
        "expected backoff + jitter, got {sleep:?}"
    );
}
/// Non-refreshable types (LegacySession, ApiKey, None) get BACKOFF_INTERVAL even when expires_at is past.
#[test]
fn compute_proactive_sleep_non_refreshable_returns_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    mgr.hot_swap(GrokAuth {
        key: "legacy".into(),
        auth_mode: AuthMode::WebLogin,
        create_time: Timestamp::now() - SignedDuration::from_hours(2),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert_eq!(mgr.token_type(), TokenType::LegacySession);
    assert_eq!(compute_proactive_sleep(&mgr), BACKOFF_INTERVAL);
    mgr.hot_swap(GrokAuth {
        key: "api".into(),
        auth_mode: AuthMode::ApiKey,
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert_eq!(mgr.token_type(), TokenType::ApiKey);
    assert_eq!(compute_proactive_sleep(&mgr), BACKOFF_INTERVAL);
    mgr.clear_in_memory();
    assert_eq!(mgr.token_type(), TokenType::None);
    assert_eq!(compute_proactive_sleep(&mgr), BACKOFF_INTERVAL);
}
/// A raised sleep gate returns BACKOFF_INTERVAL even for a refreshable token past its expiry.
/// Without this gate `refresh_chain` defers every attempt while the proactive loop spins at `sleep_dur=0` (the busy-loop).
#[test]
fn compute_proactive_sleep_sleep_gated_returns_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    mgr.hot_swap(GrokAuth {
        key: "oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert_eq!(
        compute_proactive_sleep(&mgr),
        PROACTIVE_MIN_SLEEP,
        "precondition: ungated expired refreshable token yields the floor sleep"
    );
    mgr.set_system_sleep_imminent(true);
    assert_eq!(
        compute_proactive_sleep(&mgr),
        BACKOFF_INTERVAL,
        "sleep gate must back the proactive loop off instead of busy-looping"
    );
}
/// Dark wake returns BACKOFF_INTERVAL while a wire-valid token can still be served.
/// `refresh_chain` defers that case, so the loop must back off rather than spin at `sleep_dur=0` against the deferral.
/// Once nothing usable can be served the deferral stops and so does the backoff; both arms are asserted below.
#[test]
fn compute_proactive_sleep_dark_wake_returns_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    mgr.hot_swap(GrokAuth {
        key: "oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    });
    assert_eq!(
        compute_proactive_sleep(&mgr),
        PROACTIVE_MIN_SLEEP,
        "precondition: renewal due outside dark wake yields the floor sleep"
    );
    mgr.set_dark_wake_for_test(true);
    assert_eq!(
        compute_proactive_sleep(&mgr),
        BACKOFF_INTERVAL,
        "dark wake must back the proactive loop off instead of busy-looping"
    );
    mgr.hot_swap(GrokAuth {
        key: "oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert_eq!(
        compute_proactive_sleep(&mgr),
        PROACTIVE_MIN_SLEEP,
        "dark wake must not delay recovery when no usable token can be served"
    );
}
/// With no refresher configured the sleep is BACKOFF_INTERVAL even for refreshable types.
/// This is the startup-race guard.
#[test]
fn compute_proactive_sleep_no_refresher_returns_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert!(mgr.refresher.read().is_none());
    assert_eq!(compute_proactive_sleep(&mgr), BACKOFF_INTERVAL);
}
/// A refreshable type with no `expires_at` gets BACKOFF_INTERVAL (the "external binary that doesn't return expiry" case).
#[test]
fn compute_proactive_sleep_refreshable_no_expiry_returns_backoff() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    mgr.hot_swap(GrokAuth {
        key: "external".into(),
        auth_mode: AuthMode::External,
        expires_at: None,
        ..GrokAuth::test_default()
    });
    assert_eq!(mgr.token_type(), TokenType::ExternalBinary);
    assert_eq!(compute_proactive_sleep(&mgr), BACKOFF_INTERVAL);
}
/// A refreshable type with `Some(past)` and gates passing gets the floor sleep.
/// It refreshes on the next pass; the floor keeps the adopt/skip fast paths from spinning.
/// This is the "happy path" the gates don't block.
#[test]
fn compute_proactive_sleep_refreshable_past_expiry_returns_floor() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    mgr.hot_swap(GrokAuth {
        key: "oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert_eq!(mgr.token_type(), TokenType::OidcSession);
    assert_eq!(compute_proactive_sleep(&mgr), PROACTIVE_MIN_SLEEP);
}
/// A refreshable type with `Some(future)` and gates passing sleeps roughly `expires_at - buffer` (positive, at most the delta).
/// A 1-hour horizon and a sane-range assert absorb executor scheduling jitter rather than pinning an exact value.
#[test]
fn compute_proactive_sleep_refreshable_future_expiry_returns_delta() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    let expires_at = Timestamp::now() + SignedDuration::from_hours(1);
    mgr.hot_swap(GrokAuth {
        key: "oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(expires_at),
        ..GrokAuth::test_default()
    });
    let dur = compute_proactive_sleep(&mgr);
    assert!(
        dur >= StdDuration::from_secs(51 * 60) && dur <= StdDuration::from_secs(59 * 60),
        "expected ~55min, got {dur:?}",
    );
}
/// The `permanent_failure` cache auto-expires after `PERMANENT_FAILURE_TTL`.
/// A misclassified transient IdP error (e.g. `invalid_client` during an OAuth client rotation) then doesn't permanently log the user out.
#[tokio::test]
async fn permanent_failure_expires_after_ttl() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "tok".into(),
        ..GrokAuth::test_default()
    });
    record_permanent_failure(&mgr, crate::error::RefreshTokenFailedReason::ClientRejected);
    assert!(
        mgr.permanent_failure().is_some(),
        "freshly recorded failure should be sticky"
    );
    mgr.force_permanent_failure_aged_out();
    assert!(
        mgr.permanent_failure().is_none(),
        "aged-out recoverable failure should auto-expire so a retry can succeed"
    );
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    mgr.force_permanent_failure_aged_out();
    assert!(
        mgr.permanent_failure().is_some(),
        "RefreshTokenRejected must stay sticky past the TTL",
    );
}
/// The sticky verdict is exempt from BOTH TTL clocks: the monotonic arm (awake time) AND the wall arm (real time across a suspend).
/// A revoked refresh token never self-heals with time: re-pinging the IdP with it can only fail again. No amount of aging on either clock may expire the verdict.
/// Only a credential change heals it, the scoped read-through pinned by the `hot_swap` phase below. The sticky/non-sticky split and the wall-clock arm landed separately, so this test pins their intersection.
#[tokio::test]
async fn sticky_verdict_survives_both_clocks_but_not_a_credential_change() {
    if std::time::Instant::now()
        .checked_sub(PERMANENT_FAILURE_TTL + StdDuration::from_secs(1))
        .is_none()
    {
        eprintln!(
            "skipping sticky_verdict_survives_both_clocks: host uptime < PERMANENT_FAILURE_TTL"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "dead".into(),
        ..GrokAuth::test_default()
    });
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    mgr.force_permanent_failure_aged_out();
    mgr.force_permanent_failure_wall_aged_out();
    match mgr.permanent_failure() {
        Some(AuthError::Refresh(RefreshTokenError::Permanent(e))) => {
            assert_eq!(
                e.reason,
                crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
                "the surviving verdict must carry the sticky reason",
            )
        }
        other => {
            panic!("sticky verdict must survive both clocks aging out, got {other:?}")
        }
    }
    mgr.hot_swap(GrokAuth {
        key: "fresh".into(),
        ..GrokAuth::test_default()
    });
    assert!(
        mgr.permanent_failure().is_none(),
        "stickiness must not outlive the credential it is scoped to",
    );
}
/// The verdict is scoped to the credential that produced it.
/// Swapping in a different credential makes it read through as absent, with no explicit clear.
#[tokio::test]
async fn permanent_failure_is_scoped_to_its_credential() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "dead".into(),
        ..GrokAuth::test_default()
    });
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    assert!(mgr.permanent_failure().is_some());
    mgr.hot_swap(GrokAuth {
        key: "fresh".into(),
        ..GrokAuth::test_default()
    });
    assert!(
        mgr.permanent_failure().is_none(),
        "verdict must not apply to a different credential",
    );
}
/// The verdict is about the *refresh* token.
/// `auth()` must serve a buffer-expired but wire-valid access token despite a permanent verdict on that credential, without consulting the refresher.
/// Once the same credential passes real expiry, the bypass no longer applies and the permanent error surfaces.
#[tokio::test]
async fn auth_serves_wire_valid_token_despite_permanent_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "wire-valid".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-dead".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(1)),
        ..GrokAuth::test_default()
    });
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    assert!(
        mgr.permanent_failure().is_some(),
        "verdict must scope to the live credential",
    );
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::ZERO,
    }));
    let served = mgr
        .auth()
        .await
        .expect("a wire-valid token must be served despite the verdict");
    assert_eq!(
        served.key, "wire-valid",
        "auth() must return the cached wire-valid bearer",
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        0,
        "the verdict must gate the refresher; serving the cached token is free",
    );
    mgr.hot_swap(GrokAuth {
        key: "wire-valid".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-dead".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_mins(1)),
        ..GrokAuth::test_default()
    });
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Permanent(_))),
        "past real expiry the verdict must surface, got: {err:?}",
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        0,
        "the cached verdict must keep short-circuiting the refresher",
    );
}
/// The send horizon at its edges, on the verdict arm.
/// Just outside the horizon the cached bearer is still served (it will survive the send); just inside it is withheld.
#[tokio::test]
async fn auth_verdict_arm_serves_just_outside_and_withholds_just_inside_the_send_horizon() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::ZERO,
    }));
    let install = |expires_in: SignedDuration| {
        mgr.hot_swap(GrokAuth {
            key: "edge".into(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt-dead".into()),
            expires_at: Some(Timestamp::now() + expires_in),
            ..GrokAuth::test_default()
        });
        record_permanent_failure(
            &mgr,
            crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
        );
    };
    install(SignedDuration::from_secs(SEND_HORIZON_SECS + 2));
    assert_eq!(
        mgr.auth().await.map(|a| a.key).ok().as_deref(),
        Some("edge"),
        "just outside the horizon the bearer survives the send and is served",
    );
    install(SignedDuration::from_secs(SEND_HORIZON_SECS - 2));
    assert!(
        matches!(
            mgr.auth().await,
            Err(AuthError::Refresh(RefreshTokenError::Permanent(_)))
        ),
        "just inside the horizon the bearer is withheld",
    );
}
/// The grace arm (refresh failed transiently, cached bearer still wire-valid) honors the same horizon as the verdict arm.
/// Outside it the cached bearer is served so an authority blip stays invisible; inside it `auth()` reports the failure instead of handing out a token the sampler would strip.
#[tokio::test]
async fn auth_grace_arm_honors_the_send_horizon() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(TransientRefresher {
        call_count: call_count.clone(),
    }));
    mgr.hot_swap(GrokAuth {
        key: "grace-outside".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_secs(SEND_HORIZON_SECS + 2)),
        ..GrokAuth::test_default()
    });
    assert_eq!(
        mgr.auth().await.map(|a| a.key).ok().as_deref(),
        Some("grace-outside"),
        "outside the horizon a transient refresh failure is graced",
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "the refresher was consulted"
    );
    mgr.hot_swap(GrokAuth {
        key: "grace-inside".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_secs(SEND_HORIZON_SECS - 2)),
        ..GrokAuth::test_default()
    });
    assert!(
        matches!(
            mgr.auth().await,
            Err(AuthError::Refresh(RefreshTokenError::Transient(_)))
        ),
        "inside the horizon the transient failure surfaces instead of the dying bearer",
    );
    assert_eq!(call_count.load(Ordering::SeqCst), 2);
    assert_eq!(
        mgr.current_wire_valid().map(|a| a.key).as_deref(),
        Some("grace-inside"),
        "the sync wire-valid view is untouched",
    );
}
/// A verdict-blocked token with less than `SEND_HORIZON_SECS` left is not served: the sampler's send-time resolver would strip it and the request would leave with no credential at all.
/// `auth()` must instead report the failure so the pre-flight (and any later last-resort recovery) gets its chance while there is still time.
#[tokio::test]
async fn auth_withholds_verdict_blocked_token_inside_the_send_horizon() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "about-to-expire".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-dead".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_secs(2)),
        ..GrokAuth::test_default()
    });
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::ZERO,
    }));
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Permanent(_))),
        "a token about to hard-expire must not be served past the verdict, got: {err:?}",
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        0,
        "the verdict still gates the refresher",
    );
    assert_eq!(
        mgr.current_wire_valid().map(|a| a.key).as_deref(),
        Some("about-to-expire"),
    );
}
/// Refresh-failure grace: the in-memory token is in the 5-min early-invalidation buffer AND `refresh_chain` fails.
/// `auth()` returns the cached token if it's still within its real `expires_at`.
/// The user doesn't see a chat-turn failure for an IdP blip during the buffer window.
#[tokio::test]
async fn auth_returns_cached_token_when_refresh_fails_within_real_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg).with_proxy_base_url("http://127.0.0.1:1"));
    let in_buffer = GrokAuth {
        key: "still-valid-by-idp".into(),
        auth_mode: AuthMode::Oidc,
        create_time: Timestamp::now() - SignedDuration::from_mins(55),
        user_id: "user-42".into(),
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(1)),
        oidc_issuer: Some("http://127.0.0.1:1".into()),
        oidc_client_id: Some("client".into()),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(in_buffer);
    let result = mgr.auth().await.expect("grace should return cached token");
    assert_eq!(
        result.key, "still-valid-by-idp",
        "auth() must return the cached token when refresh fails within real expiry"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_writes_disk_before_user_enrichment() {
    let release = Arc::new(tokio::sync::Notify::new());
    let release_for_handler = Arc::clone(&release);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route(
        "/user",
        axum::routing::get(move || {
            let r = Arc::clone(&release_for_handler);
            async move {
                r.notified().await;
                axum::Json(serde_json::json!({
                    "userId": "enriched-user-id",
                    "email": "enriched@example.com",
                    "teamId": "enriched-team",
                }))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(
        AuthManager::new(dir.path(), cfg).with_proxy_base_url(&format!("http://127.0.0.1:{port}")),
    );
    let new_auth = GrokAuth {
        key: "rotated-key".into(),
        refresh_token: Some("rotated-rt".into()),
        user_id: String::new(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let returned = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        mgr.update(new_auth.clone()),
    )
    .await
    .expect("update() must not block on /user")
    .expect("update() must succeed");
    assert_eq!(returned.key, "rotated-key");
    let on_disk_before = read_auth_json(&dir.path().join("auth.json")).unwrap();
    let entry_before = on_disk_before.values().next().expect("entry written");
    assert_eq!(
        entry_before.key, "rotated-key",
        "rotated key must be on disk before /user lands"
    );
    assert_eq!(
        entry_before.refresh_token.as_deref(),
        Some("rotated-rt"),
        "rotated refresh_token must be on disk before /user lands"
    );
    assert_eq!(
        entry_before.team_id, None,
        "enrichment must not have landed yet"
    );
    release.notify_one();
    let auth_path = dir.path().join("auth.json");
    let mut enriched = None;
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let store = read_auth_json(&auth_path).unwrap();
        let entry = store.values().next().unwrap().clone();
        if entry.team_id.is_some() {
            enriched = Some(entry);
            break;
        }
    }
    let enriched = enriched.expect("enrichment must land within 5s");
    assert_eq!(enriched.key, "rotated-key", "tokens preserved");
    assert_eq!(
        enriched.refresh_token.as_deref(),
        Some("rotated-rt"),
        "refresh_token preserved"
    );
    assert_eq!(enriched.team_id.as_deref(), Some("enriched-team"));
    assert_eq!(enriched.user_id, "enriched-user-id");
    server.abort();
}
/// Regression: back-to-back `update()` calls with different `refresh_token`s must converge to the LATEST token on disk.
/// Both spawned enrichment tasks read-modify-write disk concurrently; the spawn-task file lock is what keeps them ordered.
/// Without it an interleaved enrichment write can resurrect the older `refresh_token`, re-opening the `invalid_grant` race.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enrichment_task_preserves_interleaved_token_rotation() {
    let release = Arc::new(tokio::sync::Notify::new());
    let hits = Arc::new(AtomicU32::new(0));
    let release_for_handler = Arc::clone(&release);
    let hits_for_handler = Arc::clone(&hits);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route(
        "/user",
        axum::routing::get(move || {
            let r = Arc::clone(&release_for_handler);
            let h = Arc::clone(&hits_for_handler);
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                r.notified().await;
                axum::Json(serde_json::json!({
                    "userId": "stable-user",
                    "email": "user@corp.com",
                    "teamId": "team-alpha",
                }))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(
        AuthManager::new(dir.path(), cfg).with_proxy_base_url(&format!("http://127.0.0.1:{port}")),
    );
    let auth_v1 = GrokAuth {
        key: "key-v1".into(),
        refresh_token: Some("rt-v1".into()),
        user_id: "stable-user".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let auth_v2 = GrokAuth {
        key: "key-v2".into(),
        refresh_token: Some("rt-v2".into()),
        user_id: "stable-user".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.update(auth_v1).await.unwrap();
    mgr.update(auth_v2).await.unwrap();
    let mut seen = 0;
    for _ in 0..50 {
        seen = hits.load(Ordering::SeqCst);
        if seen >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        seen, 2,
        "both enrichment /user calls must be in flight before release, got {seen}"
    );
    release.notify_waiters();
    let auth_path = dir.path().join("auth.json");
    let mut final_state = None;
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let store = read_auth_json(&auth_path).unwrap();
        let entry = store.values().next().unwrap().clone();
        if entry.refresh_token.as_deref() == Some("rt-v2") && entry.team_id.is_some() {
            final_state = Some(entry);
            break;
        }
    }
    let Some(final_state) = final_state else {
        let store = read_auth_json(&auth_path).unwrap();
        let entry = store.values().next().cloned();
        panic!(
            "v2 + enrichment must land within 5s; disk key={:?} refresh={:?} team={:?} hits={}",
            entry.as_ref().map(|e| e.key.as_str()),
            entry.as_ref().and_then(|e| e.refresh_token.as_deref()),
            entry.as_ref().and_then(|e| e.team_id.as_deref()),
            hits.load(Ordering::SeqCst),
        );
    };
    assert_eq!(
        final_state.refresh_token.as_deref(),
        Some("rt-v2"),
        "v2 refresh_token must survive v1's stale enrichment write"
    );
    assert_eq!(
        final_state.key, "key-v2",
        "v2 access token must survive v1's stale enrichment write"
    );
    assert_eq!(final_state.team_id.as_deref(), Some("team-alpha"));
    assert_eq!(final_state.user_id, "stable-user");
    server.abort();
}
/// Regression for the user-switch abort path: disk's `user_id` changes during an in-flight `/user` call.
/// That happens when a different user signs in via a sibling process.
/// The spawned enrichment must abort cleanly rather than overlay a previous user's team/org/profile fields onto the new user's entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enrichment_aborts_when_disk_user_changes_mid_flight() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route(
        "/user",
        axum::routing::get(|| async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            axum::Json(serde_json::json!({
                "userId": "fetched-user",
                "email": "fetched@corp.com",
                "teamId": "fetched-team",
            }))
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(
        AuthManager::new(dir.path(), cfg.clone())
            .with_proxy_base_url(&format!("http://127.0.0.1:{port}")),
    );
    let initial = GrokAuth {
        key: "initial-key".into(),
        refresh_token: Some("initial-rt".into()),
        user_id: "fetched-user".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    mgr.update(initial).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let intruder = GrokAuth {
        key: "intruder-key".into(),
        refresh_token: Some("intruder-rt".into()),
        user_id: "intruder-user".into(),
        team_id: Some("intruder-team".into()),
        email: Some("intruder@corp.com".into()),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let mut store = AuthStore::new();
    store.insert(scope.clone(), intruder);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let auth_path = dir.path().join("auth.json");
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let store = read_auth_json(&auth_path).unwrap();
        let entry = store.get(&scope).expect("entry exists");
        assert_eq!(
            entry.user_id, "intruder-user",
            "intruder's user_id must survive aborted enrichment"
        );
        assert_eq!(
            entry.refresh_token.as_deref(),
            Some("intruder-rt"),
            "intruder's refresh_token must survive aborted enrichment"
        );
        assert_eq!(
            entry.key, "intruder-key",
            "intruder's access token must survive aborted enrichment"
        );
        assert_eq!(
            entry.team_id.as_deref(),
            Some("intruder-team"),
            "intruder's team must NOT be overwritten with fetched-team"
        );
        assert_eq!(
            entry.email.as_deref(),
            Some("intruder@corp.com"),
            "intruder's email must NOT be overwritten with fetched@corp.com"
        );
    }
    server.abort();
}
/// Regression: on initial Team-principal login the OIDC flow stamps `auth.user_id = team_id` as a placeholder. Telemetry can then distinguish teams immediately (see `extract_user_info` in `oidc.rs`).
/// The `/user` enrichment returns the *real* user_id and must overlay it onto disk; that is the entire point for Team logins.
/// Comparing `disk.user_id` against `user_info.user_id` treated this legitimate placeholder swap as a concurrent user-switch. That wiped the email, team_name, and org fields. The guard instead compares against the user_id we *wrote* (`auth.user_id`). That matches disk on bootstrap and only diverges when a sibling actually stomped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enrichment_overlays_team_login_placeholder_user_id() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route(
        "/user",
        axum::routing::get(|| async {
            axum::Json(serde_json::json!({
                "userId": "real-user-id",
                "email": "user@corp.com",
                "firstName": "Real",
                "lastName": "User",
                "principalType": "Team",
                "principalId": "team-xyz",
                "teamId": "team-xyz",
                "teamName": "Some Team",
                "teamRole": "MEMBER",
                "organizationId": "org-abc",
                "organizationName": "Some Org",
                "organizationRole": "ORGANIZATION_ROLE_MEMBER",
            }))
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(
        AuthManager::new(dir.path(), cfg).with_proxy_base_url(&format!("http://127.0.0.1:{port}")),
    );
    let team_login = GrokAuth {
        key: "team-key".into(),
        refresh_token: Some("team-rt".into()),
        user_id: "team-xyz".into(),
        email: None,
        first_name: None,
        last_name: None,
        principal_type: Some("Team".into()),
        principal_id: Some("team-xyz".into()),
        team_id: Some("team-xyz".into()),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let mut changes = mgr.login_changes();
    let before = changes.snapshot().generation;
    mgr.update(team_login).await.unwrap();
    assert_eq!(
        before + 1,
        changes.snapshot().generation,
        "the update itself is one login change"
    );
    let auth_path = dir.path().join("auth.json");
    let mut enriched = None;
    for _ in 0..50 {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if mgr.current().is_some_and(|live| live.email.is_some()) {
            let store = read_auth_json(&auth_path).expect("auth.json readable");
            enriched = Some(store.values().next().expect("entry exists").clone());
            break;
        }
    }
    let enriched = enriched.expect("enrichment must overlay onto Team login");
    assert!(
        !changes.has_changed(),
        "the overlay rewrites user_id without changing the login"
    );
    assert_eq!(
        enriched.user_id, "real-user-id",
        "team_id placeholder must be replaced by real user_id from /user"
    );
    assert_eq!(enriched.email.as_deref(), Some("user@corp.com"));
    assert_eq!(enriched.first_name.as_deref(), Some("Real"));
    assert_eq!(enriched.last_name.as_deref(), Some("User"));
    assert_eq!(enriched.team_name.as_deref(), Some("Some Team"));
    assert_eq!(enriched.team_role.as_deref(), Some("MEMBER"));
    assert_eq!(enriched.organization_id.as_deref(), Some("org-abc"));
    assert_eq!(enriched.organization_name.as_deref(), Some("Some Org"));
    assert_eq!(
        enriched.organization_role.as_deref(),
        Some("ORGANIZATION_ROLE_MEMBER")
    );
    assert_eq!(enriched.key, "team-key");
    assert_eq!(enriched.refresh_token.as_deref(), Some("team-rt"));
    assert_eq!(enriched.principal_type.as_deref(), Some("Team"));
    assert_eq!(enriched.team_id.as_deref(), Some("team-xyz"));
    server.abort();
}
/// `apply_user_info_enrichment` must NEVER touch the token and provenance fields: `key`, `refresh_token`, `expires_at`, `oidc_issuer`, `oidc_client_id`, `auth_mode`, `create_time`, `has_grok_code_access`.
/// The `&mut GrokAuth` signature enforces this at the type level (you cannot construct a fresh auth from a `UserInfo`; there's no `From` impl).
/// A unit test pins the exact list so a contributor adding a token-like field to both `GrokAuth` and `UserInfo` is forced to look here.
#[test]
fn apply_user_info_enrichment_preserves_token_fields() {
    let mut disk = GrokAuth {
        key: "ROT_KEY".into(),
        refresh_token: Some("ROT_RT".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        oidc_issuer: Some("https://issuer.example".into()),
        oidc_client_id: Some("client-xyz".into()),
        auth_mode: AuthMode::Oidc,
        create_time: Timestamp::now() - SignedDuration::from_mins(10),
        has_grok_code_access: Some(true),
        user_id: "old-user".into(),
        email: Some("old@corp.com".into()),
        team_id: Some("old-team".into()),
        ..GrokAuth::test_default()
    };
    let snapshot = disk.clone();
    let user_info = UserInfo {
        user_id: "new-user".into(),
        email: Some("new@corp.com".into()),
        first_name: Some("New".into()),
        last_name: Some("User".into()),
        profile_image_asset_id: None,
        principal_type: None,
        principal_id: None,
        team_id: Some("new-team".into()),
        team_name: Some("New Team".into()),
        team_role: None,
        organization_id: None,
        organization_name: None,
        organization_role: None,
        user_blocked_reason: None,
        team_blocked_reasons: None,
        coding_data_retention_opt_out: None,
        can_administer_team: None,
        subscription_tier: None,
    };
    apply_user_info_enrichment(&mut disk, user_info);
    assert_eq!(disk.key, snapshot.key);
    assert_eq!(disk.refresh_token, snapshot.refresh_token);
    assert_eq!(disk.expires_at, snapshot.expires_at);
    assert_eq!(disk.oidc_issuer, snapshot.oidc_issuer);
    assert_eq!(disk.oidc_client_id, snapshot.oidc_client_id);
    assert_eq!(disk.auth_mode, snapshot.auth_mode);
    assert_eq!(disk.create_time, snapshot.create_time);
    assert_eq!(disk.has_grok_code_access, snapshot.has_grok_code_access);
    assert_eq!(disk.user_id, "new-user");
    assert_eq!(disk.email.as_deref(), Some("new@corp.com"));
    assert_eq!(disk.team_id.as_deref(), Some("new-team"));
    assert_eq!(disk.team_name.as_deref(), Some("New Team"));
    assert_eq!(disk.first_name.as_deref(), Some("New"));
}
#[test]
fn apply_user_info_enrichment_overwrites_can_administer_team() {
    for (on_disk, from_server) in [
        (Some(true), Some(false)),
        (Some(false), Some(true)),
        (Some(true), None),
        (None, Some(false)),
    ] {
        let mut disk = GrokAuth {
            can_administer_team: on_disk,
            ..GrokAuth::test_default()
        };
        let user_info: UserInfo = serde_json::from_value(serde_json::json!({
            "userId": "u",
            "canAdministerTeam": from_server,
        }))
        .unwrap();
        apply_user_info_enrichment(&mut disk, user_info);
        assert_eq!(
            from_server, disk.can_administer_team,
            "{on_disk:?} -> {from_server:?}"
        );
    }
}
/// Regression: async provider calls must drive `auth()` so tool requests get refreshed tokens.
#[tokio::test]
#[serial_test::serial]
async fn current_api_key_async_drives_refresh_chain() {
    use xai_grok_test_support::EnvGuard;
    use xai_grok_tools::types::ApiKeyProvider;
    let _xai = EnvGuard::unset("XAI_API_KEY");
    let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _auth_path = EnvGuard::unset("GROK_AUTH_PATH");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "expired-oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    let provider = crate::side_call_bearer::SharedAuthKeyProvider(mgr.clone());
    assert_eq!(provider.current_api_key().as_deref(), Some("expired-oidc"));
    let key = provider.current_api_key_async().await;
    assert_eq!(key.as_deref(), Some("fresh-token"));
    assert_eq!(call_count.load(Ordering::SeqCst), 1);
}
/// Regression: empty or corrupt auth.json must be recoverable on login.
/// Previously the guard in `update()` would skip the disk write on any non-NotFound error, leaving a working in-memory session but a broken file.
#[tokio::test]
async fn update_recovers_from_empty_auth_json() {
    let dir = tempfile::tempdir().unwrap();
    let auth_path = dir.path().join("auth.json");
    let cfg = GrokComConfig::default();
    std::fs::write(&auth_path, b"").unwrap();
    assert_eq!(std::fs::metadata(&auth_path).unwrap().len(), 0);
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
    let new_auth = GrokAuth {
        key: "recovered-token".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("recovered-rt".into()),
        user_id: "recovered-user".into(),
        email: Some("user@example.com".into()),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let result = mgr.update(new_auth.clone()).await;
    assert!(
        result.is_ok(),
        "update must succeed and write to disk: {result:?}"
    );
    let current = mgr.current();
    assert_eq!(
        current.as_ref().map(|a| a.key.as_str()),
        Some("recovered-token")
    );
    assert_session_persisted_and_omitted_from_file(
        &auth_path,
        &cfg.auth_scope(),
        "recovered-token",
        Some("recovered-rt"),
    );
}
/// Same as above, but for whitespace-only content.
#[tokio::test]
async fn update_recovers_from_whitespace_only_auth_json() {
    let dir = tempfile::tempdir().unwrap();
    let auth_path = dir.path().join("auth.json");
    let cfg = GrokComConfig::default();
    std::fs::write(&auth_path, b"  \n\t  ").unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
    let new_auth = GrokAuth {
        key: "ws-token".into(),
        auth_mode: AuthMode::Oidc,
        user_id: "ws-user".into(),
        ..make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        )
    };
    let result = mgr.update(new_auth).await;
    assert!(
        result.is_ok(),
        "update must succeed for whitespace-only file: {result:?}"
    );
    assert_session_persisted_and_omitted_from_file(&auth_path, &cfg.auth_scope(), "ws-token", None);
}
/// The demotion, and therefore whether a dozen processes keep their credentials, rests entirely on this comparison.
/// Pin its three cases directly rather than only through the refresh chain.
#[test]
fn refresh_token_superseded_needs_a_successor_on_disk() {
    assert!(
        AuthManager::refresh_token_superseded(Some("rt-successor"), "rt-spent"),
        "a different RT on disk is a sibling's successor: demote"
    );
    assert!(
        !AuthManager::refresh_token_superseded(Some("rt-spent"), "rt-spent"),
        "disk still holding the RT the IdP just rejected is a real revocation"
    );
    assert!(
        !AuthManager::refresh_token_superseded(None, "rt-spent"),
        "no RT on disk means there is no successor to fall back to, so the \
         rejection must be honored rather than demoted into a retry loop"
    );
}
/// An expired disk AT with a different RT is still treated as a sibling RT (may still be refreshable; must not be wiped by permanent clear).
#[tokio::test]
async fn sibling_different_rt_with_expired_at_is_still_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
    let original = GrokAuth {
        key: "original-at".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-original".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(original);
    let successor = GrokAuth {
        key: "successor-at".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-successor".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_mins(30)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(cfg.auth_scope(), successor);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let disk_rt = mgr.read_disk_auth().and_then(|a| a.refresh_token);
    assert!(
        mgr.sibling_has_different_refresh_token(disk_rt.as_deref()),
        "different disk RT must demote even when the sibling AT is expired"
    );
}
/// Valid disk AT with different RT is a live sibling.
#[tokio::test]
async fn sibling_different_rt_with_valid_at_is_treated_as_live() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
    let original = GrokAuth {
        key: "original-at".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-original".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(original);
    let sibling = GrokAuth {
        key: "sibling-at".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-sibling".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(cfg.auth_scope(), sibling);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let disk_rt = mgr.read_disk_auth().and_then(|a| a.refresh_token);
    assert!(
        mgr.sibling_has_different_refresh_token(disk_rt.as_deref()),
        "valid disk token with different RT must be treated as live sibling"
    );
}
/// Regression: refresh_chain(ServerRejected) must bypass the "double-check" early return when the in-memory token is still valid (not expired).
/// Without this, a JWT that is time-valid but missing a subscription claim (post-purchase) is returned as-is and the IdP is never contacted.
#[tokio::test]
async fn refresh_chain_server_rejected_bypasses_valid_token_double_check() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let valid_but_rejected = GrokAuth {
        key: "pre-subscription-jwt".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-original".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(valid_but_rejected);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    assert_eq!(mgr.current().unwrap().key, "pre-subscription-jwt");
    let result = mgr
        .refresh_chain(
            crate::token_type::TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await;
    assert_eq!(
        result.unwrap().key,
        "fresh-token",
        "refresh_chain(ServerRejected) must contact the IdP even with a valid token"
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "refresher must be called exactly once"
    );
    assert_eq!(
        mgr.current().unwrap().key,
        "fresh-token",
        "in-memory token must be updated to the refreshed one"
    );
}
/// Two tasks both get 401 and call refresh_chain(ServerRejected) concurrently.
/// The second caller must return the already-refreshed token without contacting the IdP again.
/// This prevents the double-refresh race where the second caller sends a rotated refresh token and gets invalid_grant.
#[tokio::test]
async fn refresh_chain_server_rejected_concurrent_skips_redundant_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let rejected = GrokAuth {
        key: "rejected-jwt".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(rejected);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(50),
    }));
    let mgr1 = mgr.clone();
    let mgr2 = mgr.clone();
    let (r1, r2) = tokio::join!(
        mgr1.refresh_chain(
            crate::token_type::TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        ),
        mgr2.refresh_chain(
            crate::token_type::TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        ),
    );
    assert_eq!(r1.unwrap().key, "fresh-token");
    assert_eq!(r2.unwrap().key, "fresh-token");
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "refresher must be called exactly once; second caller should \
         return the already-refreshed token via the double-check guard"
    );
}
/// Counterpart: refresh_chain(PreRequest) with a valid token must short-circuit and NOT call the refresher.
#[tokio::test]
async fn refresh_chain_pre_request_short_circuits_on_valid_token() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let valid = GrokAuth {
        key: "still-good".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(valid);
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    let result = mgr
        .refresh_chain(
            crate::token_type::TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await;
    assert_eq!(result.unwrap().key, "still-good");
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        0,
        "PreRequest must NOT call refresher when token is valid"
    );
}
/// Axum `/user` stub serving `body`; rejects requests missing `Bearer {token}`.
async fn spawn_user_stub(token: &'static str, body: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route(
        "/user",
        axum::routing::get(move |headers: axum::http::HeaderMap| async move {
            let authz = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if authz != format!("Bearer {token}") {
                return Err(axum::http::StatusCode::UNAUTHORIZED);
            }
            Ok(([("content-type", "application/json")], body))
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://127.0.0.1:{port}")
}
#[tokio::test]
async fn enrich_auth_inline_populates_zdr_flags() {
    let body = r#"{"userId":"u-1","teamBlockedReasons":["BLOCKED_REASON_NO_LOGS"],"codingDataRetentionOptOut":true}"#;
    let base = spawn_user_stub("tok", body).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = AuthManager::new(dir.path(), GrokComConfig::default()).with_proxy_base_url(&base);
    let mut auth = GrokAuth {
        key: "tok".into(),
        ..GrokAuth::test_default()
    };
    assert!(!auth.is_data_collection_disabled(), "precondition");
    mgr.enrich_auth_inline(&mut auth).await;
    assert!(auth.is_zdr_team(), "team_blocked_reasons must be merged");
    assert!(auth.coding_data_retention_opt_out);
    assert_eq!(auth.user_id, "u-1");
}
#[tokio::test]
async fn enrich_auth_inline_keeps_fields_absent_from_response() {
    let body = r#"{"userId":"u-1","teamBlockedReasons":["BLOCKED_REASON_NO_LOGS_MODERATED"]}"#;
    let base = spawn_user_stub("tok", body).await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = AuthManager::new(dir.path(), GrokComConfig::default()).with_proxy_base_url(&base);
    let mut auth = GrokAuth {
        key: "tok".into(),
        principal_type: Some("Team".into()),
        principal_id: Some("team-1".into()),
        ..GrokAuth::test_default()
    };
    mgr.enrich_auth_inline(&mut auth).await;
    assert_eq!(auth.user_id, "u-1");
    assert_eq!(auth.principal_type.as_deref(), Some("Team"));
    assert_eq!(auth.principal_id.as_deref(), Some("team-1"));
    assert!(auth.is_zdr_team());
    assert!(
        !auth.coding_data_retention_opt_out,
        "absent field stays unchanged"
    );
}
#[tokio::test]
async fn enrich_auth_inline_unreachable_server_leaves_auth_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mgr = AuthManager::new(dir.path(), GrokComConfig::default())
        .with_proxy_base_url(&format!("http://127.0.0.1:{port}"));
    let mut auth = GrokAuth {
        key: "tok".into(),
        ..GrokAuth::test_default()
    };
    let before = auth.clone();
    mgr.enrich_auth_inline(&mut auth).await;
    assert_eq!(auth.user_id, before.user_id);
    assert!(!auth.is_data_collection_disabled());
}
/// `jsonwebtoken` needs a process-level CryptoProvider; tests that encode JWTs can't rely on another test having installed it first.
fn ensure_crypto_provider() {
    let _ = jsonwebtoken::crypto::aws_lc::DEFAULT_PROVIDER.install_default();
}
/// A signed (HS256) access token carrying a `Team` principal, matching the shape `peek_access_token_principal` extracts in production.
fn team_jwt(principal_id: &str) -> String {
    ensure_crypto_provider();
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &serde_json::json!({
            "sub": "user-1",
            "principal_type": "Team",
            "principal_id": principal_id,
            "exp": 9999999999u64,
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"test-secret").expect("HS256 test secret"),
    )
    .unwrap()
}
/// An access token carrying `principal_id` but NO `principal_type`.
fn principal_id_only_jwt(principal_id: &str) -> String {
    ensure_crypto_provider();
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &serde_json::json!({
            "sub": "user-1",
            "principal_id": principal_id,
            "exp": 9999999999u64,
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"test-secret").expect("HS256 test secret"),
    )
    .unwrap()
}
fn pinned_cfg(team: &str) -> GrokComConfig {
    GrokComConfig {
        force_login_team_uuid: Some(crate::config::ForceLoginTeam::Single(team.to_string())),
        ..GrokComConfig::default()
    }
}
/// A valid, non-expired OIDC session whose access token carries `principal_id`.
fn oidc_session_for_team(principal_id: &str) -> GrokAuth {
    GrokAuth {
        key: team_jwt(principal_id),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        oidc_issuer: Some(crate::config::XAI_OAUTH2_ISSUER.to_string()),
        oidc_client_id: Some("client".into()),
        ..GrokAuth::test_default()
    }
}
/// The repro: a wrong-team session persisted to disk (e.g. logged in before the pin was deployed).
/// It must be cleared at construction, not silently loaded.
#[test]
fn new_clears_wrong_team_token_loaded_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = pinned_cfg("team-good");
    let scope = cfg.auth_scope();
    let mut store = AuthStore::new();
    store.insert(scope, oidc_session_for_team("team-wrong"));
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    assert!(mgr.current().is_none(), "wrong-team token must be hidden");
    assert!(
        mgr.current_or_expired().is_none(),
        "wrong-team token must be cleared from memory, not just hidden"
    );
    assert!(
        !dir.path().join("auth.json").exists(),
        "wrong-team auth.json must be cleared so the next launch re-logs in"
    );
    assert_eq!(
        LoginSnapshot {
            login: Login::SignedOut,
            generation: 0
        },
        mgr.login_changes().snapshot(),
        "a wrong-team login is never published"
    );
}
/// A matching-team session on disk is loaded normally (no false positive).
#[test]
fn new_keeps_matching_team_token_loaded_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = pinned_cfg("team-good");
    let scope = cfg.auth_scope();
    let tok = oidc_session_for_team("team-good");
    let mut store = AuthStore::new();
    store.insert(scope, tok.clone());
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    assert_eq!(mgr.current().map(|a| a.key), Some(tok.key));
    assert!(dir.path().join("auth.json").exists());
    assert_eq!(
        LoginSnapshot {
            login: Login::Account("user-1".into()),
            generation: 0
        },
        mgr.login_changes().snapshot(),
        "the login loaded from disk is the first snapshot"
    );
}
/// `auth()` (the wire-bound chokepoint used by pager / MCP / `try_ensure_fresh_auth`) rejects and clears a wrong-team cached token.
#[tokio::test]
async fn auth_rejects_and_clears_wrong_team_cached_token() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), pinned_cfg("team-good")));
    mgr.hot_swap(oidc_session_for_team("team-wrong"));
    assert!(mgr.current().is_none(), "sync read must hide the token");
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::PinnedTeamMismatch { .. }),
        "auth() must surface the policy violation, got {err:?}"
    );
    assert!(
        mgr.current_or_expired().is_none(),
        "auth() must clear the violating session"
    );
}
/// A matching-team cached token flows through `auth()` unchanged.
#[tokio::test]
async fn auth_accepts_matching_team_cached_token() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), pinned_cfg("team-good")));
    let tok = oidc_session_for_team("team-good");
    mgr.hot_swap(tok.clone());
    assert_eq!(mgr.current().map(|a| a.key.clone()), Some(tok.key.clone()));
    assert_eq!(mgr.auth().await.unwrap().key, tok.key);
}
/// No pin configured: any team is accepted (the enforcement is opt-in and must not affect default deployments).
#[tokio::test]
async fn no_pin_accepts_any_team_cached_token() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let tok = oidc_session_for_team("team-anything");
    mgr.hot_swap(tok.clone());
    assert_eq!(mgr.current().map(|a| a.key.clone()), Some(tok.key.clone()));
    assert_eq!(mgr.auth().await.unwrap().key, tok.key);
}
/// A token that silently refreshes into a wrong-team principal is rejected by `auth()`.
/// The wrapper gates refresh results, not just the cached fast path.
#[tokio::test]
async fn auth_rejects_token_refreshed_into_wrong_team() {
    struct WrongTeamRefresher {
        jwt: String,
    }
    #[async_trait::async_trait]
    impl TokenRefresher for WrongTeamRefresher {
        async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
            crate::refresh::RefreshOutcome::Success(Box::new(GrokAuth {
                key: self.jwt.clone(),
                auth_mode: AuthMode::Oidc,
                refresh_token: Some("rt-new".into()),
                expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
                ..GrokAuth::test_default()
            }))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), pinned_cfg("team-good")));
    mgr.hot_swap(GrokAuth {
        expires_at: Some(Timestamp::now() - SignedDuration::from_mins(10)),
        ..oidc_session_for_team("team-good")
    });
    mgr.set_refresher(Arc::new(WrongTeamRefresher {
        jwt: team_jwt("team-wrong"),
    }));
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::PinnedTeamMismatch { .. }),
        "refreshed wrong-team token must be rejected, got {err:?}"
    );
}
/// A sibling-written wrong-team token picked up by `force_reload_from_disk` (relay reconnect) is cleared, not just hidden.
#[test]
fn force_reload_clears_wrong_team_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = pinned_cfg("team-good");
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let mut store = AuthStore::new();
    store.insert(scope, oidc_session_for_team("team-wrong"));
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    mgr.force_reload_from_disk();
    assert!(
        mgr.current_or_expired().is_none(),
        "reloaded wrong-team token must be cleared, not just hidden"
    );
    assert!(
        !dir.path().join("auth.json").exists(),
        "force_reload must clear auth.json on a pin violation"
    );
    assert_eq!(
        0,
        mgr.login_changes().snapshot().generation,
        "a wrong-team login is never published"
    );
}
/// A real incident in miniature: a live in-memory OIDC session (RT present, no permanent_failure) while `auth.json` transiently reads as missing.
/// E.g. the first read right after wake-from-sleep resolves the path to `ENOENT`. The refresh token may exist nowhere else, so the reload must RETAIN it, not discard it.
/// The discard previously cascaded: 401, reactive refresh, suspend straddle, invalid_grant.
#[test]
fn force_reload_retains_live_rt_on_transient_file_missing() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let session = GrokAuth {
        key: "live-session".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("live-rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(session);
    assert!(mgr.permanent_failure().is_none());
    assert!(mgr.read_disk_auth().is_none());
    mgr.force_reload_from_disk_with(RELOAD_RETRY_TRIES, StdDuration::ZERO);
    let retained = mgr.current_or_expired();
    assert!(
        retained.is_some(),
        "a live RT must NOT be discarded on a transient FileMissing",
    );
    let retained = retained.unwrap();
    assert_eq!(retained.key, "live-session");
    assert_eq!(retained.refresh_token.as_deref(), Some("live-rt"));
}
/// Contrast with the retain case: once a `permanent_failure` is cached the RT is known-dead.
/// A persistent FileMissing must drop it (and clear the permanent_failure with it) so the next request reports `NotLoggedIn`.
#[tokio::test]
async fn force_reload_drops_rt_when_permanent_failure_set() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let session = GrokAuth {
        key: "broken".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-revoked".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(session);
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    assert!(mgr.permanent_failure().is_some());
    mgr.force_reload_from_disk_with(RELOAD_RETRY_TRIES, StdDuration::ZERO);
    assert!(
        mgr.current_or_expired().is_none(),
        "a known-dead RT (permanent_failure set) must be dropped",
    );
    assert!(
        mgr.permanent_failure().is_none(),
        "dropping creds must clear the cached permanent_failure",
    );
    assert!(matches!(
        mgr.auth().await.unwrap_err(),
        AuthError::NotLoggedIn
    ));
}
/// A readable `auth.json` that lacks our scope is the trustworthy "logged out / scope removed" signal (distinct from a missing file).
/// The in-memory credentials are dropped even though an RT is present.
#[test]
fn force_reload_drops_creds_on_entry_missing() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let session = GrokAuth {
        key: "live-session".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("live-rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(session);
    let mut store = AuthStore::new();
    store.insert(
        "https://example.invalid::nobody".to_string(),
        make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        ),
    );
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    mgr.force_reload_from_disk_with(RELOAD_RETRY_TRIES, StdDuration::ZERO);
    assert!(
        mgr.current_or_expired().is_none(),
        "scope absent on a readable auth.json is a real logout -> drop",
    );
}
/// When disk holds a fresh token for our scope, the reload adopts it on the first read (no retry); the healthy path is unchanged.
#[test]
fn force_reload_adopts_fresh_disk_token() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    let expired = GrokAuth {
        key: "stale".into(),
        refresh_token: Some("old-rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(expired);
    let fresh = GrokAuth {
        key: "fresh-from-disk".into(),
        refresh_token: Some("new-rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let mut store = AuthStore::new();
    store.insert(scope, fresh);
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    mgr.force_reload_from_disk_with(RELOAD_RETRY_TRIES, StdDuration::ZERO);
    assert_eq!(mgr.current().unwrap().key, "fresh-from-disk");
}
/// A token carrying `principal_id` without `principal_type` is matched on the id alone: the pinned team is accepted, not falsely rejected.
#[tokio::test]
async fn pin_matches_principal_id_without_principal_type() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), pinned_cfg("team-good")));
    mgr.hot_swap(GrokAuth {
        key: principal_id_only_jwt("team-good"),
        auth_mode: AuthMode::Oidc,
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert!(
        mgr.current().is_some(),
        "matching team id must be accepted even without principal_type"
    );
    assert!(mgr.auth().await.is_ok());
}
/// A cached `AuthMode::ApiKey` session is rejected under the kill switch (here implied by a team pin), and honored when it's off.
#[tokio::test]
async fn cached_api_key_session_rejected_when_api_key_auth_disabled() {
    let api_key_session = || GrokAuth {
        key: "xai-cached-key".into(),
        auth_mode: AuthMode::ApiKey,
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    };
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), pinned_cfg("team-good")));
    mgr.hot_swap(api_key_session());
    assert!(
        mgr.current().is_none(),
        "cached api-key session must be hidden under the kill switch"
    );
    assert!(
        matches!(mgr.auth().await, Err(AuthError::ApiKeyAuthDisabled)),
        "auth() must reject a cached api-key session under the kill switch"
    );
    assert_eq!(
        0,
        mgr.login_changes().snapshot().generation,
        "a hidden api-key session is never published"
    );
    let dir2 = tempfile::tempdir().unwrap();
    let mgr2 = Arc::new(AuthManager::new(dir2.path(), GrokComConfig::default()));
    mgr2.hot_swap(api_key_session());
    assert_eq!(
        mgr2.current().map(|a| a.key),
        Some("xai-cached-key".to_string()),
        "api-key session must work normally when the switch is off"
    );
    assert_eq!(
        LoginSnapshot {
            login: Login::Opaque,
            generation: 1
        },
        mgr2.login_changes().snapshot(),
        "an honored api-key session is the login"
    );
}
#[tokio::test]
async fn shared_api_key_provider_resolves_live_bearer() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let auth = GrokAuth {
        key: "shared-provider-token".into(),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        create_time: Timestamp::now(),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(auth);
    let provider = crate::shared_api_key_provider(mgr.clone());
    assert_eq!(
        provider.current_api_key(),
        Some("shared-provider-token".to_string()),
        "shared_api_key_provider must expose the live bearer to out-of-crate consumers"
    );
    assert_eq!(
        provider.current_api_key_async().await,
        Some("shared-provider-token".to_string()),
        "async accessor must resolve the current bearer for a fresh token"
    );
    let rotated = GrokAuth {
        key: "rotated-token".into(),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        create_time: Timestamp::now(),
        ..GrokAuth::test_default()
    };
    mgr.hot_swap(rotated);
    assert_eq!(
        provider.current_api_key(),
        Some("rotated-token".to_string()),
        "provider must follow the manager's refresh chain rather than snapshot at startup"
    );
}
/// With no OAuth session, voice/tools fall back to env or the auth.json `xai::api_key`.
#[tokio::test]
#[serial_test::serial]
async fn shared_api_key_provider_static_fallthrough() {
    use xai_grok_test_support::EnvGuard;
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let provider = crate::shared_api_key_provider(mgr.clone());
    {
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        let _key = EnvGuard::set("XAI_API_KEY", "env-only-key");
        assert_eq!(
            provider.current_api_key_async().await.as_deref(),
            Some("env-only-key")
        );
    }
    {
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        let _auth_path = EnvGuard::unset("GROK_AUTH_PATH");
        crate::store_api_key(dir.path(), "disk-api-key").unwrap();
        assert_eq!(
            provider.current_api_key_async().await.as_deref(),
            Some("disk-api-key")
        );
    }
    {
        let _key = EnvGuard::set("XAI_API_KEY", "env-should-lose");
        mgr.hot_swap(GrokAuth {
            key: "session-bearer".into(),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            create_time: Timestamp::now(),
            ..GrokAuth::test_default()
        });
        assert_eq!(
            provider.current_api_key_async().await.as_deref(),
            Some("session-bearer")
        );
    }
}
#[tokio::test]
#[serial_test::serial]
async fn shared_api_key_provider_kill_switch_blocks_static() {
    use xai_grok_test_support::EnvGuard;
    let _key = EnvGuard::set("XAI_API_KEY", "blocked");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(
        dir.path(),
        GrokComConfig {
            disable_api_key_auth: Some(true),
            ..GrokComConfig::default()
        },
    ));
    assert_eq!(
        crate::shared_api_key_provider(mgr)
            .current_api_key_async()
            .await,
        None
    );
}
#[tokio::test]
#[serial_test::serial]
async fn shared_api_key_provider_oidc_preferred_blocks_static() {
    use xai_grok_test_support::EnvGuard;
    let _key = EnvGuard::set("XAI_API_KEY", "should-not-use");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(
        dir.path(),
        GrokComConfig {
            preferred_method: Some(crate::PreferredAuthMethod::Oidc),
            ..GrokComConfig::default()
        },
    ));
    assert_eq!(
        crate::shared_api_key_provider(mgr)
            .current_api_key_async()
            .await,
        None
    );
}
/// preferred_method=api_key: leftover session must not beat static API key.
#[tokio::test]
#[serial_test::serial]
async fn shared_api_key_provider_api_key_preferred_skips_session() {
    use xai_grok_test_support::EnvGuard;
    let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _key = EnvGuard::set("XAI_API_KEY", "static-preferred");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(
        dir.path(),
        GrokComConfig {
            preferred_method: Some(crate::PreferredAuthMethod::ApiKey),
            ..GrokComConfig::default()
        },
    ));
    mgr.hot_swap(GrokAuth {
        key: "leftover-oidc".into(),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        create_time: Timestamp::now(),
        ..GrokAuth::test_default()
    });
    assert_eq!(
        crate::shared_api_key_provider(mgr)
            .current_api_key_async()
            .await
            .as_deref(),
        Some("static-preferred")
    );
}
/// Expired OAuth must not block static fallthrough on the sync path.
#[tokio::test]
#[serial_test::serial]
async fn shared_api_key_provider_sync_falls_through_when_session_expired() {
    use xai_grok_test_support::EnvGuard;
    let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _key = EnvGuard::set("XAI_API_KEY", "static-after-expiry");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "expired-oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    let provider = crate::shared_api_key_provider(mgr);
    assert_eq!(
        provider.current_api_key().as_deref(),
        Some("static-after-expiry"),
        "sync path must not return a dead session token over a live static key"
    );
    assert_eq!(
        provider.current_api_key_async().await.as_deref(),
        Some("static-after-expiry")
    );
}
/// A session inside the early-invalidation buffer is still wire-valid and must beat a static key on the sync path.
#[tokio::test]
#[serial_test::serial]
async fn shared_api_key_provider_sync_buffered_session_beats_static() {
    use xai_grok_test_support::EnvGuard;
    use xai_grok_tools::types::ApiKeyProvider;
    let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _key = EnvGuard::set("XAI_API_KEY", "leftover-static");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "buffered-oidc".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    });
    let provider = crate::side_call_bearer::SharedAuthKeyProvider(mgr);
    assert_eq!(provider.current_api_key().as_deref(), Some("buffered-oidc"));
}
/// Auth.json create, rewrite (including same-length, caught by the inode in the memo stamp), and logout must all invalidate the disk static-key memo.
#[tokio::test]
#[serial_test::serial]
async fn shared_api_key_provider_disk_memo_follows_rewrites() {
    use xai_grok_test_support::EnvGuard;
    let _xai = EnvGuard::unset("XAI_API_KEY");
    let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _auth_path = EnvGuard::unset("GROK_AUTH_PATH");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let provider = crate::shared_api_key_provider(mgr);
    assert_eq!(provider.current_api_key_async().await, None);
    for key in ["first-key", "fresh-key", "second-key-rotated"] {
        crate::store_api_key(dir.path(), key).unwrap();
        assert_eq!(provider.current_api_key_async().await.as_deref(), Some(key));
    }
    crate::clear_api_key(dir.path()).unwrap();
    assert_eq!(provider.current_api_key_async().await, None);
}
#[tokio::test]
#[serial_test::serial]
async fn process_key_precedence() {
    use xai_grok_test_support::EnvGuard;
    let _xai = EnvGuard::unset("XAI_API_KEY");
    let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
    let _auth_path = EnvGuard::unset("GROK_AUTH_PATH");
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let provider = crate::shared_api_key_provider(mgr.clone());
    assert_eq!(provider.current_api_key_async().await, None);
    crate::store_api_key(dir.path(), "disk").unwrap();
    assert_eq!(
        provider.current_api_key_async().await.as_deref(),
        Some("disk")
    );
    mgr.set_process_static_api_key(Some("  process  ".into()));
    assert_eq!(
        provider.current_api_key_async().await.as_deref(),
        Some("process")
    );
    {
        let _key = EnvGuard::set("XAI_API_KEY", "env");
        assert_eq!(
            provider.current_api_key_async().await.as_deref(),
            Some("env")
        );
    }
    mgr.set_process_static_api_key(None);
    assert_eq!(
        provider.current_api_key_async().await.as_deref(),
        Some("disk")
    );
    let dir_blocked = tempfile::tempdir().unwrap();
    let blocked = Arc::new(AuthManager::new(
        dir_blocked.path(),
        GrokComConfig {
            disable_api_key_auth: Some(true),
            ..GrokComConfig::default()
        },
    ));
    blocked.set_process_static_api_key(Some("ignored".into()));
    assert_eq!(
        crate::shared_api_key_provider(blocked)
            .current_api_key_async()
            .await,
        None
    );
}
fn expired_oidc() -> GrokAuth {
    GrokAuth {
        key: "expired-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    }
}
/// Signals when it has started, then blocks until released.
struct BlockingRefresher {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    call_count: Arc<AtomicU32>,
}
#[async_trait::async_trait]
impl TokenRefresher for BlockingRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        self.started.notify_one();
        self.release.notified().await;
        crate::refresh::RefreshOutcome::Success(Box::new(GrokAuth {
            key: "fresh-token".into(),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            refresh_token: Some("rt-new".into()),
            ..GrokAuth::test_default()
        }))
    }
}
#[tokio::test]
async fn sleep_gate_defers_refresh_without_calling_idp() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(expired_oidc());
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    mgr.set_system_sleep_imminent(true);
    let err = mgr.auth().await.unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Transient(_))),
        "gated refresh must return a transient refresh error, got {err:?}"
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        0,
        "the IdP refresher must NOT be called while the sleep gate is raised"
    );
}
/// A sleep-deferred refresh must not poison auth state. It maps to no `manual_auth` reason: a lid close must never count as a forced re-login in the KPI.
/// It records no permanent-failure verdict, even after more deferred attempts than the refresher-level escalation budget tolerates. The transient-blip budget lives in the refresher, which a deferral never reaches.
/// Coverage depth: the gate is raised before the chain starts, so this drives the `DeferForPowerState` deferral. The second gate check just before the IdP call returns the identical transient error and touches the same state.
#[tokio::test]
async fn sleep_deferred_refresh_is_transient_no_kpi_no_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(expired_oidc());
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    mgr.set_system_sleep_imminent(true);
    for _ in 0..4 {
        let err = mgr.auth().await.unwrap_err();
        assert!(
            matches!(err, AuthError::Refresh(RefreshTokenError::Transient(_))),
            "a sleep-deferred refresh must be transient, got {err:?}"
        );
        assert_eq!(
            crate::recovery::manual_auth_reason(&err),
            None,
            "a lid-close deferral must never map to a manual_auth KPI reason",
        );
    }
    assert!(
        mgr.permanent_failure().is_none(),
        "deferrals must not record a permanent-failure verdict",
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        0,
        "the refresher must never run while the gate is raised",
    );
    let mut rec = mgr.unauthorized_recovery(
        mgr.current_or_expired(),
        crate::recovery::RecoverySource::Turn,
    );
    let err = rec.next().await.unwrap_err();
    assert!(
        matches!(err, AuthError::Refresh(RefreshTokenError::Transient(_))),
        "deferred recovery must surface the transient deferral, got {err:?}"
    );
    assert!(
        mgr.manual_auth_last_emit().is_none(),
        "a sleep-deferred recovery must not emit the manual_auth event",
    );
}
/// Dark wake defers a refresh only while a *wire-valid* token can still be served; then the deferral costs nothing but latency.
#[tokio::test]
async fn dark_wake_defers_refresh_while_a_live_token_can_be_served() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "live-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    mgr.set_dark_wake_for_test(true);
    let err = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            AuthError::Refresh(crate::error::RefreshTokenError::Transient(_))
        ),
        "dark-wake refresh must return a transient refresh error, got {err:?}"
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        0,
        "with a live token to serve, the refresh token must not be sent into a \
         possible re-sleep"
    );
}
/// The inverse, and the one field logs caught: with **no** usable token, a dark-wake deferral guarantees the caller 401s instead of merely delaying it.
/// A machine doing background work with the lid shut (leader mode with subagents) accumulated hundreds of 401s across hours of continuous dark wake.
/// Every recovery refresh was deferred; refresh must proceed in that state.
#[tokio::test]
async fn dark_wake_does_not_defer_when_no_usable_token() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(expired_oidc());
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    mgr.set_dark_wake_for_test(true);
    assert_eq!(
        mgr.auth().await.unwrap().key,
        "fresh-token",
        "an expired credential in dark wake must still be refreshed"
    );
    assert_eq!(call_count.load(Ordering::SeqCst), 1);
}
/// A 401 recovery is never deferred for dark wake: the server already rejected what we hold, so deferring can only prolong the failure.
#[tokio::test]
async fn dark_wake_does_not_defer_server_rejected_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "rejected-but-unexpired".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    mgr.set_dark_wake_for_test(true);
    assert_eq!(
        mgr.refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing
        )
        .await
        .unwrap()
        .key,
        "fresh-token",
        "ServerRejected recovery must reach the IdP even in dark wake"
    );
    assert_eq!(call_count.load(Ordering::SeqCst), 1);
}
/// A machine stuck reporting a *continuous* dark wake (e.g. an interactive Mac with no display) must not defer refresh forever.
/// Once the deferral budget (`DARK_WAKE_DEFER_MAX`) is exhausted, one refresh is forced through.
/// Without this bound the user reaches the same logged-out state the dark-wake guard was added to prevent.
#[tokio::test]
async fn dark_wake_defer_forces_refresh_after_max() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "live-key".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-old".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_mins(2)),
        ..GrokAuth::test_default()
    });
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    mgr.set_dark_wake_for_test(true);
    let back = super::sleep_gate::DARK_WAKE_DEFER_MAX + StdDuration::from_secs(5);
    let (Some(mono), Some(wall)) = (
        Instant::now().checked_sub(back),
        std::time::SystemTime::now().checked_sub(back),
    ) else {
        return;
    };
    *mgr.dark_wake_defer_since.write() =
        Some(xai_grok_shell_base::util::dual_clock::DualClock { mono, wall });
    assert_eq!(
        mgr.auth().await.unwrap().key,
        "fresh-token",
        "an exhausted dark-wake deferral budget must force the refresh through"
    );
    assert_eq!(
        call_count.load(Ordering::SeqCst),
        1,
        "the IdP refresher must be invoked once the dark-wake defer budget is exhausted"
    );
    assert!(
        mgr.dark_wake_defer_since.read().is_none(),
        "forcing a refresh through must reset the defer budget"
    );
}
/// A `DidWake` (`SYSTEM_HAS_POWERED_ON`) event must not reset the dark-wake defer budget while the system is *still* in a dark wake. macOS can deliver powered-on events for dark wakes.
/// Resetting then would stop the budget from ever exhausting, so the forced refresh would never run. Only a genuine full wake clears it.
#[test]
fn dark_wake_defer_budget_survives_powered_on_during_dark_wake() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_dark_wake_for_test(true);
    assert!(
        mgr.should_defer_for_dark_wake(),
        "a fresh dark wake should defer and start the budget"
    );
    assert!(mgr.dark_wake_defer_since.read().is_some());
    mgr.set_system_sleep_imminent(false);
    assert!(
        mgr.dark_wake_defer_since.read().is_some(),
        "a powered-on event during a dark wake must not reset the defer budget"
    );
    mgr.set_dark_wake_for_test(false);
    mgr.set_system_sleep_imminent(false);
    assert!(
        mgr.dark_wake_defer_since.read().is_none(),
        "a full wake must clear the defer budget"
    );
}
/// The `power_listener_started` guard in `is_dark_wake` must short-circuit to `false` when no OS power listener was started (headless / server).
/// Those processes never treat the OS power state as a dark wake; this exercises the guard directly (no dark-wake override installed).
#[test]
#[serial_test::serial(force_dark_wake_env)]
fn is_dark_wake_false_when_power_listener_not_started() {
    let _unset = xai_grok_test_support::EnvGuard::unset("GROK_AUTH_FORCE_DARK_WAKE");
    let dir = tempfile::tempdir().unwrap();
    let mgr = AuthManager::new(dir.path(), GrokComConfig::default());
    assert!(
        !mgr.is_dark_wake(),
        "is_dark_wake must be false when the power listener was never started"
    );
}
/// `GROK_AUTH_FORCE_DARK_WAKE` forces the dark-wake answer for manual and integration testing.
/// It is read BEFORE the `power_listener_started` check: a headless run never starts the listener.
/// The override exists precisely so such a run can drive the dark-wake paths against a real binary.
#[test]
#[serial_test::serial(force_dark_wake_env)]
fn is_dark_wake_env_override_forces_both_states() {
    use xai_grok_test_support::EnvGuard;
    let dir = tempfile::tempdir().unwrap();
    let mgr = AuthManager::new(dir.path(), GrokComConfig::default());
    {
        let _g = EnvGuard::set("GROK_AUTH_FORCE_DARK_WAKE", "1");
        assert!(
            mgr.is_dark_wake(),
            "=1 must force dark wake even without a power listener"
        );
    }
    {
        let _g = EnvGuard::set("GROK_AUTH_FORCE_DARK_WAKE", "0");
        assert!(!mgr.is_dark_wake(), "=0 must force full wake");
    }
    {
        let _g = EnvGuard::set("GROK_AUTH_FORCE_DARK_WAKE", "yes");
        assert!(!mgr.is_dark_wake(), "non-1/0 values must not force a state");
    }
}
#[tokio::test]
async fn sleep_gate_cleared_on_wake_allows_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(expired_oidc());
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: call_count.clone(),
        delay: StdDuration::from_millis(0),
    }));
    mgr.set_system_sleep_imminent(true);
    mgr.set_system_sleep_imminent(false);
    let auth = mgr.auth().await.expect("refresh should succeed after wake");
    assert_eq!(auth.key, "fresh-token");
    assert_eq!(call_count.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn sleep_gate_auto_expires_after_max() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_system_sleep_imminent(true);
    assert!(mgr.is_sleep_gated(), "freshly-raised gate must be active");
    let back = super::sleep_gate::SLEEP_GATE_MAX + StdDuration::from_secs(5);
    let (Some(mono), Some(wall)) = (
        Instant::now().checked_sub(back),
        std::time::SystemTime::now().checked_sub(back),
    ) else {
        return;
    };
    *mgr.sleep_gate.raised_at.write() =
        Some(xai_grok_shell_base::util::dual_clock::DualClock { mono, wall });
    assert!(
        !mgr.is_sleep_gated(),
        "a gate older than SLEEP_GATE_MAX must auto-expire"
    );
    assert!(
        mgr.sleep_gate.raised_at.read().is_none(),
        "auto-expiry must also lower the gate so a stale state can't linger"
    );
}
/// Regression test for the dual-clock backstop. A gate that straddled a real system sleep must auto-expire even though the monotonic clock is still fresh. The wall clock advanced past the bound during sleep.
/// Before the wall-clock arm this gate stayed shut and an expired token reached the server, the 401 this fix targets.
#[tokio::test]
async fn sleep_gate_auto_expires_when_wall_clock_passes_during_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_system_sleep_imminent(true);
    assert!(mgr.is_sleep_gated(), "freshly-raised gate must be active");
    let back = super::sleep_gate::SLEEP_GATE_MAX + StdDuration::from_secs(5);
    let Some(wall) = std::time::SystemTime::now().checked_sub(back) else {
        return;
    };
    *mgr.sleep_gate.raised_at.write() = Some(xai_grok_shell_base::util::dual_clock::DualClock {
        mono: Instant::now(),
        wall,
    });
    assert!(
        !mgr.is_sleep_gated(),
        "a gate whose wall-clock age exceeds SLEEP_GATE_MAX must auto-expire \
         even though the monotonic clock is still fresh"
    );
    assert!(
        mgr.sleep_gate.raised_at.read().is_none(),
        "auto-expiry must also lower the gate so a stale state can't linger"
    );
}
#[tokio::test]
async fn sleep_gate_lets_in_flight_refresh_complete() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(expired_oidc());
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let call_count = Arc::new(AtomicU32::new(0));
    mgr.set_refresher(Arc::new(BlockingRefresher {
        started: started.clone(),
        release: release.clone(),
        call_count: call_count.clone(),
    }));
    let m = mgr.clone();
    let handle = tokio::spawn(async move { m.auth().await });
    started.notified().await;
    assert_eq!(
        mgr.refresh_in_flight.load(Ordering::SeqCst),
        1,
        "refresh must be counted as in flight while the IdP call is pending"
    );
    let sleeper = mgr.clone();
    let ack = std::thread::spawn(move || {
        let start = Instant::now();
        sleeper.set_system_sleep_imminent(true);
        start.elapsed()
    });
    release.notify_one();
    let auth = tokio::time::timeout(StdDuration::from_secs(5), handle)
        .await
        .expect("auth() must return")
        .unwrap()
        .expect("in-flight refresh must complete, not abort");
    let ack_waited = ack.join().expect("ack thread panicked");
    assert_eq!(auth.key, "fresh-token");
    assert_eq!(call_count.load(Ordering::SeqCst), 1);
    assert!(mgr.is_sleep_gated(), "WillSleep must raise the sleep gate");
    assert!(
        ack_waited < super::sleep_gate::SLEEP_ACK_MAX_WAIT,
        "the sleep-ack hold must release when the refresh drains, not wait out \
         SLEEP_ACK_MAX_WAIT; waited {ack_waited:?}"
    );
    assert_eq!(
        mgr.refresh_in_flight.load(Ordering::SeqCst),
        0,
        "in-flight counter must be balanced after completion"
    );
}
/// With nothing in flight, the sleep-ack hold must return promptly so the OS suspend is never delayed unnecessarily.
#[test]
fn sleep_ack_hold_returns_immediately_when_nothing_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let start = Instant::now();
    mgr.test_hold_sleep_ack(StdDuration::from_secs(5));
    let waited = start.elapsed();
    assert!(
        waited < StdDuration::from_millis(250),
        "no in-flight refresh must not delay the suspend; waited {waited:?}"
    );
}
/// The sleep-ack hold must unblock as soon as the in-flight refresh drains, well before the bound; this is the straddle the fix prevents.
#[test]
fn sleep_ack_hold_releases_when_in_flight_refresh_drains() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.test_enter_refresh_in_flight();
    let releaser = mgr.clone();
    let drain = std::thread::spawn(move || {
        std::thread::sleep(StdDuration::from_millis(120));
        releaser.test_exit_refresh_in_flight();
    });
    let start = Instant::now();
    mgr.test_hold_sleep_ack(StdDuration::from_secs(5));
    let waited = start.elapsed();
    drain.join().unwrap();
    assert!(
        waited >= StdDuration::from_millis(100),
        "must hold the ack until the refresh drains; waited only {waited:?}"
    );
    assert!(
        waited < StdDuration::from_secs(2),
        "must release shortly after the drain, not near the bound; waited {waited:?}"
    );
    assert_eq!(mgr.refresh_in_flight.load(Ordering::SeqCst), 0);
}
/// A refresh that never drains must not pin the machine awake.
/// The hold is bounded and returns at the deadline, leaving the refresh running (never aborted) for the existing straddle telemetry to catch.
#[test]
fn sleep_ack_hold_times_out_when_refresh_never_drains() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.test_enter_refresh_in_flight();
    let start = Instant::now();
    mgr.test_hold_sleep_ack(StdDuration::from_millis(150));
    let waited = start.elapsed();
    assert!(
        waited >= StdDuration::from_millis(140),
        "must wait out the bound; waited only {waited:?}"
    );
    assert!(
        waited < StdDuration::from_secs(1),
        "must not exceed the bound by much; waited {waited:?}"
    );
    assert_eq!(
        mgr.refresh_in_flight.load(Ordering::SeqCst),
        1,
        "the refresh is left running, not aborted, when the hold times out"
    );
}
#[test]
fn manual_auth_reason_maps_terminal_and_skips_non_forcing() {
    use crate::error::RefreshTokenFailedReason as Reason;
    use crate::recovery::manual_auth_reason;
    use xai_grok_telemetry::events::ManualAuthReason as R;
    let permanent = |reason: Reason| manual_auth_reason(&AuthError::permanent(reason));
    assert_eq!(
        permanent(Reason::RefreshTokenRejected),
        Some(R::RefreshTokenRejected)
    );
    assert_eq!(
        manual_auth_reason(&AuthError::ServerRejectedNoRecovery),
        Some(R::NoRefreshAuthority)
    );
    assert_eq!(
        manual_auth_reason(&AuthError::RecoveryExhausted),
        Some(R::RecoveryExhausted)
    );
    assert_eq!(
        manual_auth_reason(&AuthError::TokenExpiredNoRefresh),
        Some(R::TokenExpiredNoRefresh)
    );
    assert_eq!(
        manual_auth_reason(&AuthError::PinnedTeamMismatch {
            message: String::new()
        }),
        Some(R::WrongTeam)
    );
    assert_eq!(
        permanent(Reason::ProviderInteractiveRequired),
        Some(R::ProviderInteractiveRequired)
    );
    assert_eq!(permanent(Reason::ClientRejected), None);
    assert_eq!(permanent(Reason::Other), None);
    assert_eq!(manual_auth_reason(&AuthError::transient("x")), None);
    assert_eq!(manual_auth_reason(&AuthError::NotLoggedIn), None);
    assert_eq!(manual_auth_reason(&AuthError::ApiKeyAuthDisabled), None);
}
/// Truth table for `relay_should_cancel`. The relay gives up on any terminal auth failure, including `ApiKeyAuthDisabled` (deliberately outside the `manual_auth` KPI's scope).
/// It keeps reconnecting through transient blips, absent credentials, and the self-healing permanent reasons. Those age out via the TTL, so cancelling on them would orphan a session that recovers minutes later.
#[test]
fn relay_should_cancel_gives_up_only_on_terminal_failures() {
    use crate::error::RefreshTokenFailedReason as Reason;
    use crate::recovery::relay_should_cancel;
    assert!(relay_should_cancel(&AuthError::permanent(
        Reason::RefreshTokenRejected
    )));
    assert!(relay_should_cancel(&AuthError::ServerRejectedNoRecovery));
    assert!(relay_should_cancel(&AuthError::RecoveryExhausted));
    assert!(relay_should_cancel(&AuthError::TokenExpiredNoRefresh));
    assert!(relay_should_cancel(&AuthError::PinnedTeamMismatch {
        message: String::new()
    }));
    assert!(relay_should_cancel(&AuthError::ApiKeyAuthDisabled));
    assert!(!relay_should_cancel(&AuthError::transient("network blip")));
    assert!(!relay_should_cancel(&AuthError::permanent(
        Reason::ClientRejected
    )));
    assert!(!relay_should_cancel(&AuthError::permanent(Reason::Other)));
    assert!(!relay_should_cancel(&AuthError::NotLoggedIn));
    assert!(!relay_should_cancel(&AuthError::permanent(
        Reason::ProviderInteractiveRequired
    )));
}
#[tokio::test]
async fn manual_auth_capture_attributes_and_recorder_debounces() {
    use crate::recovery::{ManualAuthTracker, RejectedAuth};
    use xai_grok_telemetry::events::{AuthTokenKind, ManualAuthSurface};
    let auth = GrokAuth {
        key: "dead-token".into(),
        user_id: "user-1".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        ..GrokAuth::test_default()
    };
    let snap = RejectedAuth::capture(Some(&auth));
    assert_eq!(snap.principal_for_test(), Some("user-1"));
    assert_eq!(snap.token_kind_for_test(), AuthTokenKind::OidcSession);
    let rec = ManualAuthTracker::default();
    let last = || rec.last_token_for_test();
    rec.record(
        &snap,
        &AuthError::RecoveryExhausted,
        ManualAuthSurface::Turn,
    );
    let id = last();
    assert!(id.is_some());
    rec.record(
        &snap,
        &AuthError::PinnedTeamMismatch {
            message: String::new(),
        },
        ManualAuthSurface::Turn,
    );
    assert_eq!(last(), id);
    let rearmed = GrokAuth {
        key: "another-token".into(),
        ..auth.clone()
    };
    let fresh = RejectedAuth::capture(Some(&rearmed));
    rec.record(
        &fresh,
        &AuthError::RecoveryExhausted,
        ManualAuthSurface::Turn,
    );
    assert!(last().is_some() && last() != id);
    let healing = ManualAuthTracker::default();
    healing.record(
        &snap,
        &AuthError::permanent(crate::error::RefreshTokenFailedReason::ClientRejected),
        ManualAuthSurface::Turn,
    );
    assert!(healing.last_token_for_test().is_none());
}
/// End-to-end: `next()` emits only for a user-facing, in-scope terminal failure.
/// A credential with no refresh authority terminates with `ServerRejectedNoRecovery` without a refresher.
#[tokio::test]
async fn manual_auth_emits_only_for_user_facing_source() {
    use crate::recovery::RecoverySource;
    fn mgr_with(dir: &std::path::Path, key: &str, mode: AuthMode) -> Arc<AuthManager> {
        let mgr = Arc::new(AuthManager::new(dir, GrokComConfig::default()));
        let mut auth = make_auth(
            Some(Timestamp::now() + SignedDuration::from_hours(1)),
            Timestamp::now(),
        );
        auth.user_id = "u1".into();
        auth.key = key.into();
        auth.auth_mode = mode;
        auth.refresh_token = None;
        mgr.hot_swap(auth);
        mgr
    }
    let d1 = tempfile::tempdir().unwrap();
    let turn = mgr_with(d1.path(), "sess-turn", AuthMode::Oidc);
    let err = turn
        .unauthorized_recovery(turn.current_or_expired(), RecoverySource::Turn)
        .next()
        .await
        .unwrap_err();
    assert!(matches!(err, AuthError::ServerRejectedNoRecovery));
    use xai_grok_telemetry::events::{
        AuthTokenKind, ManualAuth, ManualAuthReason, ManualAuthSurface,
    };
    assert_eq!(
        turn.manual_auth_last_emit(),
        Some(ManualAuth {
            reason: ManualAuthReason::NoRefreshAuthority,
            trigger: ManualAuthSurface::Turn,
            token_kind: AuthTokenKind::LegacySession,
            principal: Some("u1".to_string()),
        }),
    );
    let d2 = tempfile::tempdir().unwrap();
    let bg = mgr_with(d2.path(), "sess-bg", AuthMode::Oidc);
    let _ = bg
        .unauthorized_recovery(bg.current_or_expired(), RecoverySource::Background)
        .next()
        .await;
    assert!(bg.manual_auth_last_token().is_none());
    let d3 = tempfile::tempdir().unwrap();
    let api = mgr_with(d3.path(), "api-key", AuthMode::ApiKey);
    let _ = api
        .unauthorized_recovery(api.current_or_expired(), RecoverySource::Turn)
        .next()
        .await;
    assert!(api.manual_auth_last_token().is_none());
}
/// A refreshable credential with no sticky verdict must NOT demand a manual `/login`.
/// This is the authority the sampler consults before painting the pager's re-auth banner, and the post-wake network gap must classify as self-healing.
#[tokio::test]
async fn requires_manual_reauth_false_for_refreshable_credential() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "expired-at".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-live".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    mgr.set_refresher(Arc::new(FailingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
    }));
    assert!(
        !mgr.requires_manual_reauth(),
        "expired AT with a live RT and no verdict must be self-healing"
    );
    record_permanent_failure(&mgr, crate::error::RefreshTokenFailedReason::Other);
    assert!(
        !mgr.requires_manual_reauth(),
        "a recoverable Other verdict must not demand /login"
    );
}
/// A sticky `RefreshTokenRejected` verdict (IdP revoked the RT) is fixable only by `/login`; likewise a manager with no refresh authority at all.
#[tokio::test]
async fn requires_manual_reauth_true_for_sticky_verdict_and_no_refresher() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.hot_swap(GrokAuth {
        key: "expired-at".into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt-dead".into()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    assert!(
        mgr.requires_manual_reauth(),
        "no refresh authority must demand /login"
    );
    mgr.set_refresher(Arc::new(FailingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
    }));
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    assert!(
        mgr.requires_manual_reauth(),
        "a sticky RefreshTokenRejected verdict must demand /login"
    );
}
/// Treating a failed provider run as self-healing is what let an expired credential in and then 401'd every turn.
/// The verdict still ages out, so a later launch gets to retry the provider.
#[tokio::test]
async fn requires_manual_reauth_true_after_external_provider_refresh_failed() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), external_provider_config()));
    mgr.hot_swap(GrokAuth {
        key: "expired-external".into(),
        auth_mode: AuthMode::External,
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    });
    mgr.set_refresher(Arc::new(FailingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
    }));
    assert!(
        !mgr.requires_manual_reauth(),
        "before any attempt the provider may still mint silently"
    );
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::ProviderInteractiveRequired,
    );
    assert!(
        mgr.requires_manual_reauth(),
        "a failed headless provider run leaves only the interactive flow"
    );
    mgr.force_permanent_failure_aged_out();
    assert!(
        !mgr.requires_manual_reauth(),
        "the verdict is non-sticky: past its TTL the provider gets another chance"
    );
}
/// Config for a deployment that mints sessions with an external binary.
fn external_provider_config() -> GrokComConfig {
    GrokComConfig {
        auth_provider_command: Some("acme-auth".to_owned()),
        ..GrokComConfig::default()
    }
}
/// The proactive loop's failure backoff: zero before any failure (the schedule is purely expiry-driven).
/// It grows with consecutive failures and is capped so a long outage still retries at the regular cadence.
/// It guards against the zero-delay spin that burned the OIDC escalation budget while post-wake Wi-Fi was still associating.
#[test]
fn proactive_failure_backoff_shape() {
    assert_eq!(
        crate::manager::proactive_failure_backoff(0),
        std::time::Duration::ZERO,
        "no failures → no extra delay"
    );
    let b1 = crate::manager::proactive_failure_backoff(1);
    assert!(
        b1 >= std::time::Duration::from_secs(5) && b1 < std::time::Duration::from_secs(9),
        "first failure backs off ~5s (plus jitter), got {b1:?}"
    );
    let b3 = crate::manager::proactive_failure_backoff(3);
    assert!(
        b3 >= std::time::Duration::from_secs(20) && b3 < std::time::Duration::from_secs(24),
        "third failure backs off ~20s (plus jitter), got {b3:?}"
    );
    let huge = crate::manager::proactive_failure_backoff(u32::MAX);
    assert!(
        huge <= BACKOFF_INTERVAL + std::time::Duration::from_secs(3),
        "backoff must cap at BACKOFF_INTERVAL (+jitter), got {huge:?}"
    );
}
/// Spawned `/user` enrichment and `hydrate_can_administer_team` have their own tests.
#[test]
fn hot_swap_publishes_a_new_bearer_and_not_a_profile_rewrite() {
    let (_dir, mgr) = watched_manager();
    let mut subscriber = Subscriber::new(&mgr);
    assert_eq!(
        LoginSnapshot {
            login: Login::SignedOut,
            generation: 0
        },
        subscriber.last,
        "fresh manager"
    );
    mgr.hot_swap(login_with_key("k1"));
    subscriber.published("login", Login::Opaque);
    mgr.hot_swap(GrokAuth {
        user_id: "test-user-as-known-to-the-proxy".into(),
        email: Some("a@example.com".into()),
        first_name: Some("A".into()),
        team_id: Some("team".into()),
        ..login_with_key("k1")
    });
    subscriber.unchanged("enrichment rewrite");
    mgr.hot_swap(login_with_key("k2"));
    subscriber.published("bearer rotation", Login::Opaque);
    mgr.hot_swap(expired_oidc());
    subscriber.published("expired login", Login::Opaque);
}
#[tokio::test]
async fn save_and_update_publish_a_new_bearer_and_not_the_same_login() {
    let (_dir, mgr) = watched_manager();
    let mut subscriber = Subscriber::new(&mgr);
    mgr.save_without_enrichment(login_with_key("k3"))
        .await
        .expect("save k3");
    subscriber.published("save_without_enrichment: new bearer", Login::Opaque);
    mgr.save_without_enrichment(login_with_key("k3"))
        .await
        .expect("save k3 again");
    subscriber.unchanged("save_without_enrichment: same login");
    mgr.update(login_with_key("k4"))
        .await
        .expect("update to k4");
    subscriber.published("update: new bearer", Login::Opaque);
}
#[test]
fn clear_in_memory_publishes_the_sign_out_once() {
    let (_dir, mgr) = watched_manager();
    mgr.hot_swap(login_with_key("k1"));
    let mut subscriber = Subscriber::new(&mgr);
    mgr.clear_in_memory();
    subscriber.published("clear_in_memory", Login::SignedOut);
    mgr.clear_in_memory();
    subscriber.unchanged("clear_in_memory: already signed out");
}
#[tokio::test]
async fn clear_publishes_the_sign_out() {
    let (_dir, mgr) = watched_manager();
    mgr.save_without_enrichment(login_with_key("k1"))
        .await
        .expect("save k1");
    let mut subscriber = Subscriber::new(&mgr);
    mgr.clear().expect("clear");
    subscriber.published("clear", Login::SignedOut);
}
#[tokio::test]
async fn force_reload_publishes_the_disk_login_once_and_the_scope_removal() {
    let (_dir, mgr) = watched_manager();
    mgr.save_without_enrichment(login_with_key("k4"))
        .await
        .expect("save k4");
    mgr.clear_in_memory();
    let mut subscriber = Subscriber::new(&mgr);
    mgr.force_reload_from_disk();
    subscriber.published("disk login adopted", Login::Opaque);
    mgr.force_reload_from_disk();
    subscriber.unchanged("same disk login");
    let mut store = read_auth_json(mgr.auth_json_path()).expect("auth.json readable");
    store.remove(&ActiveAuthBackend::default().scope_key(&GrokComConfig::default()));
    store.insert("other-scope".into(), login_with_key("other"));
    write_auth_json(mgr.auth_json_path(), &store).expect("auth.json writable");
    mgr.force_reload_from_disk();
    subscriber.published("scope absent", Login::SignedOut);
}
#[tokio::test]
async fn force_reload_keeps_the_login_through_a_disk_anomaly() {
    let (_dir, mgr) = watched_manager();
    mgr.save_without_enrichment(login_with_key("k5"))
        .await
        .expect("save k5");
    std::fs::remove_file(mgr.auth_json_path()).expect("auth.json removable");
    let mut subscriber = Subscriber::new(&mgr);
    mgr.force_reload_from_disk_with(1, StdDuration::ZERO);
    subscriber.unchanged("disk anomaly retains");
}
#[tokio::test]
async fn refresh_chain_publishes_the_minted_bearer() {
    let (_dir, mgr) = watched_manager();
    mgr.hot_swap(expired_oidc());
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::ZERO,
    }));
    let mut subscriber = Subscriber::new(&mgr);
    mgr.refresh_chain(
        TokenType::OidcSession,
        RefreshReason::PreRequest,
        RefreshUrgency::UserFacing,
    )
    .await
    .expect("the refresher mints a bearer");
    subscriber.published("minted bearer", Login::Opaque);
}
#[tokio::test]
async fn refresh_chain_publishes_the_sign_out_when_the_refresh_token_is_rejected() {
    let (_dir, mgr) = watched_manager();
    mgr.hot_swap(expired_oidc());
    mgr.set_refresher(Arc::new(FailingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
    }));
    let mut subscriber = Subscriber::new(&mgr);
    let rejected = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await;
    assert!(
        matches!(
            rejected,
            Err(AuthError::Refresh(RefreshTokenError::Permanent(_)))
        ),
        "{rejected:?}"
    );
    subscriber.published("refresh token rejected", Login::SignedOut);
}
/// Writers racing on `hot_swap` take their generation under the `inner` guard and publish after releasing it.
/// A subscriber therefore sees generations climb, one per write, and the last snapshot names the login in memory.
#[tokio::test]
async fn racing_writers_publish_generations_in_write_order() {
    const WRITERS: u64 = 16;
    const WRITES_PER_WRITER: u64 = 2000;
    let dir = tempfile::tempdir().expect("temp dir");
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    let mut changes = mgr.login_changes();
    let mut last = changes.snapshot();
    assert_eq!(0, last.generation);
    let writers: Vec<_> = (0..WRITERS)
        .map(|writer| {
            let mgr = Arc::clone(&mgr);
            std::thread::spawn(move || {
                for i in 0..WRITES_PER_WRITER {
                    let bearer =
                        crate::jwt::build_test_jwt(&format!(r#"{{"sub":"w{writer}-{i}"}}"#));
                    mgr.hot_swap(login_with_key(&bearer));
                }
            })
        })
        .collect();
    let total = WRITERS * WRITES_PER_WRITER;
    while last.generation < total {
        tokio::time::timeout(StdDuration::from_secs(30), changes.changed())
            .await
            .expect("the final generation is published")
            .expect("manager alive");
        let next = changes.snapshot();
        assert!(
            next.generation > last.generation,
            "{next:?} published after {last:?}"
        );
        last = next;
    }
    for writer in writers {
        writer.join().expect("writer thread");
    }
    assert_eq!(total, last.generation);
    let in_memory = mgr.current().expect("the last write is in memory");
    let subject = crate::parse_jwt_subject(&in_memory.key).expect("test bearer carries a sub");
    assert_eq!(Login::Account(subject), last.login);
}
/// A logged-in OIDC account with bearer `key`.
fn login_with_key(key: &str) -> GrokAuth {
    GrokAuth {
        key: key.into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some("rt".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        ..GrokAuth::test_default()
    }
}
/// A manager on an empty temp dir whose `/user` enrichment fails fast.
fn watched_manager() -> (tempfile::TempDir, Arc<AuthManager>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mgr = AuthManager::new(dir.path(), GrokComConfig::default())
        .with_proxy_base_url("http://127.0.0.1:1");
    (dir, Arc::new(mgr))
}
/// One subscriber to `login_changes()` and the last snapshot it saw. Subscribe after setup, so only the writes that follow are asserted.
struct Subscriber {
    changes: LoginChanges,
    last: LoginSnapshot,
}
impl Subscriber {
    fn new(mgr: &AuthManager) -> Self {
        let mut changes = mgr.login_changes();
        let last = changes.snapshot();
        Subscriber { changes, last }
    }
    /// The last write published `login` as the next generation.
    fn published(&mut self, label: &str, login: Login) {
        assert!(self.changes.has_changed(), "{label}: subscriber wake");
        let expected = LoginSnapshot {
            login,
            generation: self.last.generation + 1,
        };
        assert_eq!(expected, self.changes.snapshot(), "{label}");
        self.last = expected;
    }
    /// The last write published nothing.
    fn unchanged(&mut self, label: &str) {
        assert!(!self.changes.has_changed(), "{label}: subscriber wake");
        assert_eq!(self.last, self.changes.snapshot(), "{label}");
    }
}

// ---------------------------------------------------------------------------
// #325: a session that holds a valid login writes it back when storage loses it.
// Contracts (tests are contracts; do not weaken):
// - A held, wire-valid, refreshable login whose stored entry (auth.json scope entry or its
//   keyring item) is missing is written back on the second consecutive check, under the
//   auth file lock, to both the credential store and auth.json.
// - The first miss is a grace check: nothing is written, so a deliberate logout's
//   AuthCleared (which drops the in-memory login) always wins.
// - A deliberate logout recorded by another session is never written back; the holder
//   drops its in-memory login instead.
// - A sibling login that appears in storage is adopted, never overwritten.
// - Expired, refresh-token-less and permanently failed logins are never written back.
// - The proactive loop wakes at least every STORED_LOGIN_CHECK_INTERVAL while a login is held.
// All of these run on a temp grok home with the file credential store (#315 isolation):
// never the OS keyring, never ~/.grok.
// ---------------------------------------------------------------------------

fn write_back_held_session(key: &str, refresh: &str) -> GrokAuth {
    GrokAuth {
        key: key.into(),
        auth_mode: AuthMode::Oidc,
        refresh_token: Some(refresh.into()),
        user_id: "write-back-user".into(),
        email: Some("write-back@example.com".into()),
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
        create_time: Timestamp::now(),
        ..GrokAuth::test_default()
    }
}

/// A manager on a temp grok home whose login is stored and held, with a refresher attached.
async fn write_back_fixture(
    key: &str,
    refresh: &str,
) -> (
    tempfile::TempDir,
    Arc<AuthManager>,
    String,
    std::path::PathBuf,
) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let scope = cfg.auth_scope();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    mgr.save_without_enrichment(write_back_held_session(key, refresh))
        .await
        .unwrap();
    let auth_path = dir.path().join("auth.json");
    assert_session_persisted_and_omitted_from_file(&auth_path, &scope, key, Some(refresh));
    (dir, mgr, scope, auth_path)
}

/// What another session's clear does to disk: the base scope entry goes, other entries stay.
fn remove_stored_entry(auth_path: &std::path::Path, scope: &str) {
    let mut map = read_auth_json(auth_path).unwrap();
    assert!(map.remove(scope).is_some(), "fixture entry must exist");
    assert!(!map.is_empty(), "other entries keep auth.json readable");
    write_auth_json(auth_path, &map).unwrap();
}

fn test_session_store(auth_path: &std::path::Path) -> crate::credentials_store::CredentialsStore {
    crate::credentials_store::CredentialsStore::at_path(
        auth_path.with_file_name("provider_credentials.json"),
    )
}

/// Contract (#325): an auth.json scope entry removed under a running session that still holds
/// a valid login is written back on the second check, to auth.json and the credential store,
/// with the same key and refresh token.
#[tokio::test]
async fn in_memory_login_is_written_back_when_stored_entry_is_missing() {
    let (_dir, mgr, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    remove_stored_entry(&auth_path, &scope);
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::MissingGrace,
        "the first miss is only a grace check"
    );
    assert!(
        lookup_auth(&read_auth_json(&auth_path).unwrap(), &scope).is_none(),
        "nothing is written during the grace check"
    );
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::WrittenBack,
        "the second consecutive miss writes the held login back"
    );
    assert_session_persisted_and_omitted_from_file(&auth_path, &scope, "held-key", Some("held-rt"));
    assert_eq!(mgr.current().map(|a| a.key), Some("held-key".to_string()));
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::Present,
        "once written back the login reads as stored"
    );
}

/// Contract (#325): the auth.json entry is still there but its credential-store (keyring)
/// items are gone. The held login's key and refresh token are stored again.
#[tokio::test]
async fn in_memory_login_is_written_back_when_keyring_item_is_missing() {
    let (_dir, mgr, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    let store = test_session_store(&auth_path);
    store.delete(&format!("supergrok-session:{scope}")).unwrap();
    store
        .delete(&format!("supergrok-session:{scope}#refresh_token"))
        .unwrap();
    assert!(
        read_auth_json(&auth_path).unwrap().contains_key(&scope),
        "only the keyring items are missing"
    );
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::MissingGrace
    );
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::WrittenBack
    );
    assert_session_persisted_and_omitted_from_file(&auth_path, &scope, "held-key", Some("held-rt"));
}

/// Contract (#325): the first miss writes nothing, so an AuthCleared that lands between two
/// checks (the config watcher's reaction to a deliberate logout) drops the in-memory login and
/// no write-back ever happens.
#[tokio::test]
async fn write_back_waits_one_grace_check_so_a_logout_event_wins() {
    let (_dir, mgr, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    remove_stored_entry(&auth_path, &scope);
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::MissingGrace
    );
    // What the agent does on ConfigUpdate::AuthCleared.
    mgr.clear_in_memory();
    for _ in 0..3 {
        assert_eq!(
            mgr.write_back_if_stored_login_missing().await,
            StoredLoginCheck::NoLogin
        );
    }
    assert!(lookup_auth(&read_auth_json(&auth_path).unwrap(), &scope).is_none());
    assert!(mgr.current_or_expired().is_none());
}

/// Contract (#325): a deliberate logout run in another session (perform_logout records it
/// before removing the entry) is never undone by a session that still holds the login. That
/// session drops its in-memory login instead, even if no AuthCleared ever reached it.
#[tokio::test]
async fn deliberate_logout_in_another_session_is_never_written_back() {
    let (dir, holder, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    assert_eq!(
        holder.write_back_if_stored_login_missing().await,
        StoredLoginCheck::Present
    );
    let other = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    assert!(
        other.current().is_some(),
        "the other session loads the same login"
    );
    crate::flow::perform_logout(&other, None, || {}).unwrap();
    assert!(lookup_auth(&read_auth_json(&auth_path).unwrap(), &scope).is_none());
    for _ in 0..3 {
        let outcome = holder.write_back_if_stored_login_missing().await;
        assert!(
            matches!(
                outcome,
                StoredLoginCheck::LoggedOut | StoredLoginCheck::NoLogin
            ),
            "a recorded logout must win, got {outcome:?}"
        );
    }
    assert!(lookup_auth(&read_auth_json(&auth_path).unwrap(), &scope).is_none());
    assert!(
        holder.current_or_expired().is_none(),
        "the holder follows the deliberate logout"
    );
}

/// Contract (#325): a fresh login after a recorded logout is a normal stored login again, and
/// losing it later is written back as usual.
#[tokio::test]
async fn login_after_a_recorded_logout_is_written_back_again() {
    let (dir, holder, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    let other = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    crate::flow::perform_logout(&other, None, || {}).unwrap();
    holder.clear_in_memory();
    tokio::time::sleep(StdDuration::from_millis(1100)).await;
    holder
        .save_without_enrichment(write_back_held_session("relogin-key", "relogin-rt"))
        .await
        .unwrap();
    assert_eq!(
        holder.write_back_if_stored_login_missing().await,
        StoredLoginCheck::Present
    );
    remove_stored_entry(&auth_path, &scope);
    assert_eq!(
        holder.write_back_if_stored_login_missing().await,
        StoredLoginCheck::MissingGrace
    );
    assert_eq!(
        holder.write_back_if_stored_login_missing().await,
        StoredLoginCheck::WrittenBack
    );
    assert_session_persisted_and_omitted_from_file(
        &auth_path,
        &scope,
        "relogin-key",
        Some("relogin-rt"),
    );
}

/// Contract (#325): a sibling session's login that appears in storage between the checks is
/// adopted. It is never overwritten by the older held login.
#[tokio::test]
async fn write_back_adopts_a_sibling_login_that_appears_under_the_file_lock() {
    let (dir, mgr, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    remove_stored_entry(&auth_path, &scope);
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::MissingGrace
    );
    let sibling = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    sibling
        .save_without_enrichment(write_back_held_session("sibling-key", "sibling-rt"))
        .await
        .unwrap();
    assert_eq!(
        mgr.write_back_if_stored_login_missing().await,
        StoredLoginCheck::AdoptedSibling
    );
    assert_session_persisted_and_omitted_from_file(
        &auth_path,
        &scope,
        "sibling-key",
        Some("sibling-rt"),
    );
    assert_eq!(
        mgr.current().map(|a| a.key),
        Some("sibling-key".to_string())
    );
}

/// Contract (#325): only a login worth keeping is written back. Expired, refresh-token-less
/// and permanently failed logins never are.
#[tokio::test]
async fn write_back_skips_expired_and_permanently_failed_logins() {
    let (_dir, mgr, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    remove_stored_entry(&auth_path, &scope);
    let expired = GrokAuth {
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        ..write_back_held_session("expired-key", "expired-rt")
    };
    let no_refresh = GrokAuth {
        refresh_token: None,
        ..write_back_held_session("no-rt-key", "unused")
    };
    for held in [expired, no_refresh] {
        mgr.hot_swap(held);
        for _ in 0..3 {
            assert_eq!(
                mgr.write_back_if_stored_login_missing().await,
                StoredLoginCheck::NoLogin
            );
        }
    }
    mgr.hot_swap(write_back_held_session("held-key", "held-rt"));
    record_permanent_failure(
        &mgr,
        crate::error::RefreshTokenFailedReason::RefreshTokenRejected,
    );
    for _ in 0..3 {
        assert_eq!(
            mgr.write_back_if_stored_login_missing().await,
            StoredLoginCheck::NoLogin
        );
    }
    assert!(lookup_auth(&read_auth_json(&auth_path).unwrap(), &scope).is_none());
}

/// Contract (#325): while a login is held the proactive loop wakes at least every
/// STORED_LOGIN_CHECK_INTERVAL (300 s) to check storage, instead of sleeping until the next
/// refresh (up to about 6 hours). The refresh schedule itself (compute_proactive_sleep) is unchanged.
#[test]
fn proactive_wake_interval_is_capped_while_a_login_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = Arc::new(AuthManager::new(dir.path(), GrokComConfig::default()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    mgr.hot_swap(GrokAuth {
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(6)),
        ..write_back_held_session("held-key", "held-rt")
    });
    let due = compute_proactive_sleep(&mgr);
    assert!(
        due > STORED_LOGIN_CHECK_INTERVAL,
        "refresh is hours away: {due:?}"
    );
    assert_eq!(STORED_LOGIN_CHECK_INTERVAL, StdDuration::from_secs(300));
    assert_eq!(
        proactive_wake_interval(&mgr, due),
        STORED_LOGIN_CHECK_INTERVAL
    );
    let soon = StdDuration::from_secs(10);
    assert_eq!(
        proactive_wake_interval(&mgr, soon),
        soon,
        "an earlier refresh still wins"
    );
    mgr.clear_in_memory();
    assert_eq!(
        proactive_wake_interval(&mgr, due),
        due,
        "with no login held there is nothing to check"
    );
}

/// Contract (#325), end to end through the real proactive loop: an entry removed while the
/// loop sleeps toward a refresh hours away is back within two check intervals.
#[tokio::test(start_paused = true)]
async fn proactive_loop_writes_back_a_missing_entry_within_two_checks() {
    let (_dir, mgr, scope, auth_path) = write_back_fixture("held-key", "held-rt").await;
    mgr.hot_swap(GrokAuth {
        expires_at: Some(Timestamp::now() + SignedDuration::from_hours(6)),
        ..write_back_held_session("held-key", "held-rt")
    });
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    tokio::task::yield_now().await;
    remove_stored_entry(&auth_path, &scope);
    let mut written_back = false;
    for _ in 0..(2 * 300 + 30) {
        tokio::time::sleep(StdDuration::from_secs(1)).await;
        if lookup_auth(&read_auth_json(&auth_path).unwrap(), &scope).is_some() {
            written_back = true;
            break;
        }
    }
    cancel.cancel();
    assert!(
        written_back,
        "the loop must write the held login back within two checks"
    );
    assert_session_persisted_and_omitted_from_file(&auth_path, &scope, "held-key", Some("held-rt"));
}

/// Contract (Dec 17, 2026: L1 started with no login for its scope and never picked up the
/// login a sibling session wrote at 8:57 AM): a session holding no login adopts one a sibling
/// writes to storage, through its own proactive loop, within one check interval. It does not
/// wait for a config-watcher event or a user turn.
#[tokio::test(start_paused = true)]
async fn session_without_a_login_adopts_one_a_sibling_writes_to_storage() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
    mgr.set_refresher(Arc::new(CountingRefresher {
        call_count: Arc::new(AtomicU32::new(0)),
        delay: StdDuration::from_millis(0),
    }));
    assert!(
        mgr.current_or_expired().is_none(),
        "the session starts with no login"
    );
    let cancel = CancellationToken::new();
    mgr.start_proactive_refresh(cancel.clone());
    tokio::task::yield_now().await;
    let sibling = Arc::new(AuthManager::new(dir.path(), cfg));
    sibling
        .save_without_enrichment(GrokAuth {
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(6)),
            ..write_back_held_session("sibling-key", "sibling-rt")
        })
        .await
        .unwrap();
    let mut adopted = false;
    for _ in 0..(crate::manager::STORED_LOGIN_CHECK_INTERVAL.as_secs() + 60) {
        tokio::time::sleep(StdDuration::from_secs(1)).await;
        if mgr.current().is_some_and(|auth| auth.key == "sibling-key") {
            adopted = true;
            break;
        }
    }
    cancel.cancel();
    assert!(
        adopted,
        "a session with no login must adopt the sibling's stored login"
    );
    assert_eq!(
        mgr.current().and_then(|auth| auth.refresh_token).as_deref(),
        Some("sibling-rt")
    );
}

// ---- #330: every auth server call goes through the auth leader ----

/// One session and the counter for auth-server calls that session would make.
type LeaderSession = (Arc<AuthManager>, Arc<AtomicU32>);

/// One temp home, one stored login, and N sessions on it, each with its own counting refresher.
/// Each refresher counts the calls that would reach the auth server from that session.
fn leader_fixture(n: usize, expired: bool) -> (tempfile::TempDir, Vec<LeaderSession>) {
    let dir = tempfile::tempdir().unwrap();
    let cfg = GrokComConfig::default();
    let expires_at = if expired {
        Timestamp::now() - SignedDuration::from_mins(5)
    } else {
        Timestamp::now() + SignedDuration::from_hours(1)
    };
    let mut store = AuthStore::new();
    store.insert(
        cfg.auth_scope(),
        GrokAuth {
            key: "old-key".into(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some("rt-1".into()),
            expires_at: Some(expires_at),
            ..GrokAuth::test_default()
        },
    );
    write_auth_json(&dir.path().join("auth.json"), &store).unwrap();
    let sessions = (0..n)
        .map(|_| {
            let mgr = Arc::new(AuthManager::new(dir.path(), cfg.clone()));
            let calls = Arc::new(AtomicU32::new(0));
            mgr.set_refresher(Arc::new(CountingRefresher {
                call_count: calls.clone(),
                delay: StdDuration::from_millis(50),
            }));
            (mgr, calls)
        })
        .collect();
    (dir, sessions)
}

fn total_calls(sessions: &[LeaderSession]) -> u32 {
    sessions.iter().map(|(_, c)| c.load(Ordering::SeqCst)).sum()
}

fn leader_count(sessions: &[LeaderSession]) -> usize {
    sessions.iter().filter(|(m, _)| m.is_auth_leader()).count()
}

async fn refresh_all(
    sessions: &[LeaderSession],
    reason: RefreshReason,
) -> Vec<Result<GrokAuth, AuthError>> {
    let handles: Vec<_> = sessions
        .iter()
        .map(|(m, _)| {
            let m = m.clone();
            tokio::spawn(async move {
                m.refresh_chain(TokenType::OidcSession, reason, RefreshUrgency::UserFacing)
                    .await
            })
        })
        .collect();
    let mut results = Vec::new();
    for handle in handles {
        results.push(handle.await.expect("refresh task"));
    }
    results
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_leader_calls_the_auth_server() {
    let (_dir, sessions) = leader_fixture(3, true);
    assert!(sessions[0].0.try_become_auth_leader());
    assert!(
        !sessions[1].0.try_become_auth_leader(),
        "one leader per login"
    );
    let auth = sessions[1]
        .0
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect("the follower gets the leader's refreshed login");
    assert_eq!(auth.key, "fresh-token");
    assert_eq!(
        sessions[0].1.load(Ordering::SeqCst),
        1,
        "the leader refreshed"
    );
    assert_eq!(
        sessions[1].1.load(Ordering::SeqCst),
        0,
        "a follower never calls the auth server"
    );
    assert_eq!(sessions[2].1.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn n_sessions_cause_one_refresh_per_token_not_n() {
    let (_dir, sessions) = leader_fixture(5, false);
    assert!(sessions[0].0.try_become_auth_leader());
    for r in refresh_all(&sessions[1..], RefreshReason::ServerRejected).await {
        assert_eq!(r.expect("every follower gets a login").key, "fresh-token");
    }
    assert_eq!(total_calls(&sessions), 1, "one refresh for one token");
    assert_eq!(
        sessions[0].1.load(Ordering::SeqCst),
        1,
        "and the leader made it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn follower_on_401_asks_leader_instead_of_refreshing() {
    let (_dir, sessions) = leader_fixture(2, false);
    assert!(sessions[0].0.try_become_auth_leader());
    // The follower's request got a 401 on the shared key.
    let auth = sessions[1]
        .0
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect("the follower gets a new login from the leader");
    assert_eq!(auth.key, "fresh-token");
    assert_eq!(
        sessions[1].1.load(Ordering::SeqCst),
        0,
        "no refresh from the follower"
    );
    assert_eq!(sessions[0].1.load(Ordering::SeqCst), 1);
    // Asking again with the new login does not refresh it again.
    let late = sessions[1]
        .0
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap();
    assert_eq!(late.key, "fresh-token");
    assert_eq!(total_calls(&sessions), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leader_handover_does_not_stampede_auth_server() {
    let (_dir, mut sessions) = leader_fixture(5, false);
    assert!(sessions[0].0.try_become_auth_leader());
    // The leader session ends.
    let (old_leader, old_calls) = sessions.remove(0);
    // Process exit releases the leader file lock; a dropped Arc alone may outlive the session in spawned tasks.
    old_leader.resign_auth_leader();
    drop(old_leader);
    for r in refresh_all(&sessions, RefreshReason::ServerRejected).await {
        assert_eq!(r.expect("every session gets a login").key, "fresh-token");
    }
    assert_eq!(old_calls.load(Ordering::SeqCst), 0);
    assert_eq!(total_calls(&sessions), 1, "one refresh after the handover");
    assert_eq!(leader_count(&sessions), 1, "exactly one new leader");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_expiry_across_sessions_makes_one_request() {
    let (_dir, sessions) = leader_fixture(5, true);
    for r in refresh_all(&sessions, RefreshReason::PreRequest).await {
        assert_eq!(r.expect("every session gets a login").key, "fresh-token");
    }
    assert_eq!(total_calls(&sessions), 1, "one request for one expiry");
    assert_eq!(
        leader_count(&sessions),
        1,
        "the one request came from the leader"
    );
    let leader = sessions.iter().find(|(m, _)| m.is_auth_leader()).unwrap();
    assert_eq!(leader.1.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_leader_takes_over_within_one_refresh_window_without_double_refresh() {
    let (_dir, mut sessions) = leader_fixture(4, true);
    assert!(sessions[0].0.try_become_auth_leader());
    sessions[0]
        .0
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap();
    assert_eq!(sessions[0].1.load(Ordering::SeqCst), 1);
    let (old_leader, _) = sessions.remove(0);
    old_leader.resign_auth_leader();
    drop(old_leader);
    for (m, calls) in &sessions {
        m.pick_up_sibling_token();
        assert_eq!(m.current().unwrap().key, "fresh-token");
        m.set_refresher(Arc::new(KeyedRefresher {
            call_count: calls.clone(),
            key: "second-token",
        }));
    }
    // The next refresh, a 401 on the new key, is answered in the same call: one session takes over and refreshes once.
    let started = std::time::Instant::now();
    let results = refresh_all(&sessions, RefreshReason::ServerRejected).await;
    assert!(
        started.elapsed() < StdDuration::from_secs(10),
        "takeover is prompt"
    );
    for r in results {
        assert_eq!(
            r.expect("no session is left without a login").key,
            "second-token"
        );
    }
    assert_eq!(total_calls(&sessions), 1, "no double refresh on takeover");
    assert_eq!(leader_count(&sessions), 1);
}

/// A counting refresher that mints a login with the given key.
struct KeyedRefresher {
    call_count: Arc<AtomicU32>,
    key: &'static str,
}
#[async_trait::async_trait]
impl TokenRefresher for KeyedRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        self.call_count.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(StdDuration::from_millis(50)).await;
        crate::refresh::RefreshOutcome::Success(Box::new(GrokAuth {
            key: self.key.into(),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some(format!("rt-{}", self.key)),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            ..GrokAuth::test_default()
        }))
    }
}

/// A refresher that rotates the refresh token on every call and records the refresh token it would send.
/// It reads the token the way the real refresher does: from the session's held login.
struct RotatingRefresher {
    mgr: std::sync::Weak<AuthManager>,
    sent: Arc<parking_lot::Mutex<Vec<String>>>,
}
#[async_trait::async_trait]
impl TokenRefresher for RotatingRefresher {
    async fn refresh(&self, _reason: RefreshReason) -> crate::refresh::RefreshOutcome {
        let mgr = self.mgr.upgrade().unwrap();
        let rt = mgr
            .current_or_expired()
            .and_then(|a| a.refresh_token)
            .unwrap_or_default();
        let n = {
            let mut sent = self.sent.lock();
            sent.push(rt);
            sent.len() + 1
        };
        crate::refresh::RefreshOutcome::Success(Box::new(GrokAuth {
            key: format!("key-{n}"),
            auth_mode: AuthMode::Oidc,
            refresh_token: Some(format!("rt-{n}")),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            ..GrokAuth::test_default()
        }))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rotated_refresh_token_is_persisted_before_use_and_old_one_never_reused() {
    let (dir, sessions) = leader_fixture(1, true);
    let (mgr, _) = &sessions[0];
    let sent = Arc::new(parking_lot::Mutex::new(Vec::new()));
    mgr.set_refresher(Arc::new(RotatingRefresher {
        mgr: Arc::downgrade(mgr),
        sent: sent.clone(),
    }));
    let auth_path = dir.path().join("auth.json");
    let scope = GrokComConfig::default().auth_scope();
    let stored_rt = || {
        crate::storage::read_auth_json_fresh(&auth_path)
            .ok()
            .and_then(|m| lookup_auth(&m, &scope))
            .and_then(|a| a.refresh_token)
    };
    let first = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::PreRequest,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap();
    assert_eq!(first.key, "key-2");
    assert_eq!(
        stored_rt().as_deref(),
        Some("rt-2"),
        "the rotated token is stored before the login is used"
    );

    // The store breaks: the refresh that minted a login it could not store fails instead of handing it out,
    // the session keeps the rotated login in memory (existing contract: a disk hiccup does not strand it),
    // and the spent token is never sent again, even though the stale store still holds it.
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&auth_path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unstored = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await;
    std::fs::set_permissions(&auth_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        unstored.is_err(),
        "a login whose rotated token was not stored is not handed out"
    );
    assert_eq!(
        mgr.current_or_expired()
            .and_then(|a| a.refresh_token)
            .as_deref(),
        Some("rt-3"),
        "the rotated refresh token replaces the spent one in memory"
    );
    assert_eq!(
        stored_rt().as_deref(),
        Some("rt-2"),
        "the store still holds the spent token"
    );
    // The next 401 must not adopt the stored login with its spent token; it refreshes with the rotated one.
    let next = mgr
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await
        .unwrap();
    assert_eq!(next.key, "key-4");
    let sent = sent.lock().clone();
    assert_eq!(
        sent,
        vec!["rt-1".to_string(), "rt-2".into(), "rt-3".into()],
        "each refresh token is sent once"
    );
    assert_eq!(stored_rt().as_deref(), Some("rt-4"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn follower_gets_rejected_when_the_leader_gets_invalid_grant() {
    let (_dir, sessions) = leader_fixture(2, false);
    for (m, calls) in &sessions {
        m.set_refresher(Arc::new(FailingRefresher {
            call_count: calls.clone(),
        }));
    }
    assert!(sessions[0].0.try_become_auth_leader());
    let err = sessions[1]
        .0
        .refresh_chain(
            TokenType::OidcSession,
            RefreshReason::ServerRejected,
            RefreshUrgency::UserFacing,
        )
        .await
        .expect_err("a dead refresh token gives no login");
    assert!(
        matches!(
            &err,
            AuthError::Refresh(RefreshTokenError::Permanent(e))
                if e.reason == crate::error::RefreshTokenFailedReason::RefreshTokenRejected
        ),
        "the follower sees the leader's invalid_grant, got {err:?}"
    );
    assert_eq!(
        sessions[0].1.load(Ordering::SeqCst),
        1,
        "the leader asked once"
    );
    assert_eq!(
        sessions[1].1.load(Ordering::SeqCst),
        0,
        "the follower never asked"
    );
    assert!(
        sessions[1].0.current_or_expired().is_none(),
        "the follower drops the dead login the same way the leader does"
    );
}
