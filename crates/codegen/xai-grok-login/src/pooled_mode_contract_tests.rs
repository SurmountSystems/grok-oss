//! Named pooled-mode contracts. SuperGrok is a paid product.

use std::path::Path;

use crate::GrokAuth;
use crate::model::{AuthMode, AuthStore, upsert_supergrok_session};
use crate::pool::{POOL_FILE_NAME, SuperGrokPool, pooled_mode};

fn fixture_auth(email: &str, user_id: &str, key: &str) -> GrokAuth {
    GrokAuth {
        key: key.into(),
        auth_mode: AuthMode::Oidc,
        user_id: user_id.into(),
        email: Some(email.into()),
        refresh_token: Some(format!("{key}-refresh")),
        ..GrokAuth::test_default()
    }
}

fn write_single_login(home: &Path, email: &str, user_id: &str, key: &str) {
    let mut map = AuthStore::new();
    upsert_supergrok_session(
        &mut map,
        "https://auth.example.com",
        fixture_auth(email, user_id, key),
    );
    let raw = serde_json::to_string_pretty(&map).expect("auth.json");
    std::fs::write(home.join("auth.json"), raw).expect("write auth.json");
}

fn read_auth_bytes(home: &Path) -> Vec<u8> {
    std::fs::read(home.join("auth.json")).expect("read auth.json")
}

#[test]
fn pooled_mode_is_on_when_pool_has_a_usable_account() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let pool = SuperGrokPool::open(home);
    pool.add_account(
        &fixture_auth("pool-a@example.com", "pool-user-a", "tok-a"),
        &[],
    )
    .expect("store usable pool account");
    let loaded = pooled_mode(home, &[]).expect("pooled mode on");
    assert!(
        !loaded.is_empty(),
        "a usable pool account turns pooled mode on"
    );
    assert!(
        loaded.iter().any(|a| a.slot.user_id == "pool-user-a"),
        "loaded pool includes the usable account"
    );
    assert_eq!(
        loaded.first().map(|a| a.key.as_str()),
        Some("tok-a"),
        "usable pool secret is the stored session key"
    );
}

#[test]
fn pooled_mode_has_no_primary_account() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write_single_login(home, "solo@example.com", "solo-user", "tok-solo");
    let pool = SuperGrokPool::open(home);
    pool.add_account(
        &fixture_auth("pool-a@example.com", "pool-user-a", "tok-a"),
        &[],
    )
    .expect("first pool account");
    pool.add_account(
        &fixture_auth("pool-b@example.com", "pool-user-b", "tok-b"),
        &[],
    )
    .expect("second pool account");
    let loaded = pooled_mode(home, &[]).expect("pooled mode on");
    assert_eq!(loaded.len(), 2, "two usable pool accounts load together");
    assert!(
        loaded.iter().all(|a| a.slot.user_id != "solo-user"),
        "pooled mode has no main account; single-login is not a primary"
    );
    let ids: Vec<&str> = loaded.iter().map(|a| a.slot.user_id.as_str()).collect();
    assert_eq!(ids, ["pool-user-a", "pool-user-b"]);
}

#[test]
fn single_login_mode_unchanged_without_pool() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write_single_login(home, "solo@example.com", "solo-user", "tok-solo");
    assert!(
        pooled_mode(home, &[]).is_none(),
        "no pool means single-login (None)"
    );
    assert!(
        !home.join(POOL_FILE_NAME).exists(),
        "single-login must not create a pool file"
    );
    let on_disk = crate::storage::read_auth_json_or_empty(&home.join("auth.json")).unwrap();
    let found = on_disk.values().any(|auth| auth.user_id == "solo-user");
    assert!(found, "single login still loads from auth.json");
}

#[test]
fn single_login_kept_on_disk_in_pooled_mode() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write_single_login(home, "solo@example.com", "solo-user", "tok-solo");
    let before = read_auth_bytes(home);
    let pool = SuperGrokPool::open(home);
    pool.add_account(
        &fixture_auth("pool-a@example.com", "pool-user-a", "tok-a"),
        &[],
    )
    .expect("store pool account");
    let loaded = pooled_mode(home, &[]).expect("pooled mode on");
    assert!(
        loaded.iter().any(|a| a.slot.user_id == "pool-user-a"),
        "pool account is live"
    );
    let after = read_auth_bytes(home);
    assert_eq!(
        before, after,
        "pooled mode must keep the single login on disk"
    );
}

#[test]
fn switching_back_to_single_login_loses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write_single_login(home, "solo@example.com", "solo-user", "tok-solo");
    let before = read_auth_bytes(home);
    let pool = SuperGrokPool::open(home);
    pool.add_account(
        &fixture_auth("pool-a@example.com", "pool-user-a", "tok-a"),
        &[],
    )
    .expect("store pool account");
    assert!(pooled_mode(home, &[]).is_some());
    std::fs::remove_file(pool.path()).expect("leave pooled mode");
    assert!(
        pooled_mode(home, &[]).is_none(),
        "empty pool is single-login again"
    );
    let after = read_auth_bytes(home);
    assert_eq!(
        before, after,
        "switching back to single-login must lose nothing"
    );
    let on_disk = crate::storage::read_auth_json_or_empty(&home.join("auth.json")).unwrap();
    assert!(on_disk.values().any(|auth| {
        auth.user_id == "solo-user"
            && auth.key == "tok-solo"
            && auth.email.as_deref() == Some("solo@example.com")
    }));
}

/// Pooled mode has no main account. use-personal must not rewrite auth.json
/// or the pool; the personal login stays on disk and is not a pool member.
#[test]
fn use_personal_in_pooled_mode_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write_single_login(home, "solo@example.com", "solo-user", "tok-solo");
    let pool = SuperGrokPool::open(home);
    pool.add_account(
        &fixture_auth("pool-a@example.com", "pool-user-a", "tok-a"),
        &[],
    )
    .expect("store pool account");

    let auth_before = read_auth_bytes(home);
    let pool_before = std::fs::read(pool.path()).expect("read pool.json");
    let creds_path = home.join("provider_credentials.json");
    let creds_before = std::fs::read(&creds_path).expect("read pool secrets");

    let loaded = pooled_mode(home, &[]).expect("pooled mode on");
    assert!(
        loaded.iter().any(|a| a.slot.user_id == "pool-user-a"),
        "pool account is live"
    );
    assert!(
        loaded.iter().all(|a| a.slot.user_id != "solo-user"),
        "pooled mode has no main account; use-personal has nothing to switch"
    );
    assert_eq!(
        loaded.first().map(|a| a.key.as_str()),
        Some("tok-a"),
        "usable pool secret is the stored session key"
    );

    let loaded_again = pooled_mode(home, &[]).expect("still pooled");
    assert_eq!(
        loaded_again
            .iter()
            .map(|a| a.slot.user_id.as_str())
            .collect::<Vec<_>>(),
        loaded
            .iter()
            .map(|a| a.slot.user_id.as_str())
            .collect::<Vec<_>>(),
        "a second pooled_mode read must not promote the personal login"
    );

    assert_eq!(
        read_auth_bytes(home),
        auth_before,
        "use-personal has no main account to switch; auth.json must stay byte-identical"
    );
    assert_eq!(
        std::fs::read(pool.path()).expect("read pool.json after"),
        pool_before,
        "pooled_mode must not rewrite pool.json"
    );
    assert_eq!(
        std::fs::read(&creds_path).expect("read pool secrets after"),
        creds_before,
        "pooled_mode must not rewrite pool secrets"
    );
}

/// F (Dec 17, 2026): the main login and the pool stay separate. Adding or refreshing a pool slot
/// never changes auth.json, and refreshing the main login never changes a pool slot.
#[tokio::test]
async fn login_and_pool_stay_separate() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    write_single_login(home, "solo@example.com", "solo-user", "tok-solo");
    let auth_before = read_auth_bytes(home);
    let pool = SuperGrokPool::open(home);
    pool.add_account(
        &fixture_auth("pool-a@example.com", "pool-user-a", "tok-a"),
        &[],
    )
    .expect("store pool account");
    pool.refresh_account("pool-user-a", "tok-a-2", Some("tok-a-2-refresh"))
        .expect("refresh pool slot");
    assert_eq!(
        read_auth_bytes(home),
        auth_before,
        "a pool add or refresh never changes the main login"
    );
    let pool_file_before = std::fs::read(home.join(POOL_FILE_NAME)).unwrap();
    let slot_before = pool.read_secrets("pool-user-a").unwrap();
    let manager = std::sync::Arc::new(crate::AuthManager::new(
        home,
        crate::GrokComConfig::default(),
    ));
    let mut main = fixture_auth("solo@example.com", "solo-user", "tok-solo-2");
    main.refresh_token = Some("tok-solo-2-refresh".into());
    manager.update(main).await.expect("store main login");
    assert_eq!(
        pool.read_secrets("pool-user-a").unwrap(),
        slot_before,
        "a main login refresh never changes a pool slot"
    );
    assert_eq!(
        std::fs::read(home.join(POOL_FILE_NAME)).unwrap(),
        pool_file_before
    );
}
