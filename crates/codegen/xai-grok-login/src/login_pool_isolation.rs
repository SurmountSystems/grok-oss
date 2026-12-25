//! Login `--pool` writes only the pool file and SuperGrok-pool secret items.
//! It must not run the single-login save path, apply post-login config, or
//! touch `auth.json`, even when the account is already the single login.
//! `pool add-current-login` copies that single login into the pool as a peer
//! and leaves `auth.json` unchanged.
//!
//! Fixtures: `user1@example.com` through `user4@example.com`. Temp grok homes only.

use crate::GrokAuth;
use crate::flow::{add_current_login_to_pool_for_test, login_with_pool_flag_for_test};
use crate::model::{AuthMode, AuthStore, upsert_supergrok_session};
use crate::pool::{POOL_FILE_NAME, SuperGrokPool};
use serial_test::serial;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

const USER1: &str = "user1@example.com";
const USER2: &str = "user2@example.com";
const USER3: &str = "user3@example.com";
const USER4: &str = "user4@example.com";

fn auth_json_path(grok_home: &Path) -> std::path::PathBuf {
    grok_home.join("auth.json")
}

fn pool_file_path(grok_home: &Path) -> std::path::PathBuf {
    grok_home.join(POOL_FILE_NAME)
}

fn pool_secrets_path(grok_home: &Path) -> std::path::PathBuf {
    grok_home.join("provider_credentials.json")
}

fn fixture_auth(email: &str, user_id: &str) -> GrokAuth {
    GrokAuth {
        key: format!("{user_id}-key"),
        auth_mode: AuthMode::Oidc,
        user_id: user_id.to_owned(),
        email: Some(email.to_owned()),
        refresh_token: Some(format!("{user_id}-refresh")),
        ..GrokAuth::test_default()
    }
}

fn write_single_login_auth(grok_home: &Path, email: &str, user_id: &str) {
    fs::create_dir_all(grok_home).expect("temp grok home");
    let mut map = AuthStore::new();
    upsert_supergrok_session(&mut map, "https://auth.x.ai", fixture_auth(email, user_id));
    fs::write(
        auth_json_path(grok_home),
        serde_json::to_string_pretty(&map).expect("serialize auth.json"),
    )
    .expect("seed auth.json");
}

fn auth_mtime_and_bytes(grok_home: &Path) -> (SystemTime, Vec<u8>) {
    let path = auth_json_path(grok_home);
    let meta = fs::metadata(&path).expect("auth.json exists");
    let mtime = meta.modified().expect("auth.json mtime");
    let bytes = fs::read(&path).expect("read auth.json");
    (mtime, bytes)
}

#[tokio::test]
#[serial]
async fn login_pool_writes_only_pool_file_and_pool_secrets() {
    let dir = tempfile::tempdir().expect("temp grok home");
    let grok_home = dir.path();
    let report = login_with_pool_flag_for_test(grok_home, USER1, "user-1")
        .await
        .expect("login --pool");
    assert!(
        report.wrote_pool_file,
        "login --pool must write the pool file"
    );
    assert!(
        report.wrote_pool_secrets,
        "login --pool must write SuperGrok-pool secret items"
    );
    assert!(
        !report.ran_single_login_save,
        "login --pool must not run the single-login save path"
    );
    assert!(
        !report.applied_post_login_config,
        "login --pool must not apply post-login config"
    );
    assert!(
        !auth_json_path(grok_home).exists(),
        "login --pool must not create auth.json"
    );
    assert!(
        pool_file_path(grok_home).is_file(),
        "login --pool must write the pool file under the grok home"
    );
    assert!(
        pool_secrets_path(grok_home).is_file(),
        "login --pool must write SuperGrok-pool secret items under the grok home"
    );
    let loaded = SuperGrokPool::open(grok_home)
        .load_for_use(&[])
        .expect("load pool after login --pool");
    assert_eq!(
        loaded.first().map(|account| account.slot.email.as_str()),
        Some(USER1),
        "login --pool must store user1@example.com as a pool peer"
    );
}

#[tokio::test]
#[serial]
async fn login_pool_of_current_login_account_leaves_auth_json_unchanged() {
    let dir = tempfile::tempdir().expect("temp grok home");
    let grok_home = dir.path();
    write_single_login_auth(grok_home, USER2, "user-2");
    let (mtime_before, bytes_before) = auth_mtime_and_bytes(grok_home);
    std::thread::sleep(std::time::Duration::from_millis(50));
    login_with_pool_flag_for_test(grok_home, USER2, "user-2")
        .await
        .expect("login --pool of current single-login account");
    let (mtime_after, bytes_after) = auth_mtime_and_bytes(grok_home);
    assert_eq!(
        bytes_before, bytes_after,
        "login --pool must not change auth.json bytes even when that account is the single login"
    );
    assert_eq!(
        mtime_before, mtime_after,
        "login --pool must not touch auth.json mtime even when that account is the single login"
    );
    assert!(
        pool_file_path(grok_home).is_file(),
        "login --pool still writes the pool file"
    );
}

#[test]
#[serial]
fn pool_add_current_login_copies_without_touching_auth_json() {
    let dir = tempfile::tempdir().expect("temp grok home");
    let grok_home = dir.path();
    write_single_login_auth(grok_home, USER3, "user-3");
    let (mtime_before, bytes_before) = auth_mtime_and_bytes(grok_home);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let report = add_current_login_to_pool_for_test(grok_home).expect("pool add-current-login");
    assert!(
        report.copied_current_login_as_peer,
        "pool add-current-login must copy the single login into the pool as a peer"
    );
    let (mtime_after, bytes_after) = auth_mtime_and_bytes(grok_home);
    assert_eq!(
        bytes_before, bytes_after,
        "pool add-current-login must not change auth.json bytes"
    );
    assert_eq!(
        mtime_before, mtime_after,
        "pool add-current-login must not touch auth.json mtime"
    );
    assert!(
        pool_file_path(grok_home).is_file(),
        "pool add-current-login must write the pool file"
    );
    let loaded = SuperGrokPool::open(grok_home)
        .load_for_use(&[])
        .expect("load pool after add-current-login");
    assert_eq!(
        loaded.first().map(|account| account.slot.email.as_str()),
        Some(USER3),
        "pool add-current-login must copy user3@example.com as a pool peer"
    );
    assert_ne!(
        loaded.first().map(|account| account.slot.email.as_str()),
        Some(USER4),
        "pool add-current-login must not invent user4@example.com"
    );
}
