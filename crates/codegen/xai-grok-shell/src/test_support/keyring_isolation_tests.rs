//! The shell unit-test process never uses the OS keyring (issue #315).
//!
//! With the keyring backend, SuperGrok session secrets are keyed by account
//! name only, so tests with their own `GROK_HOME` still share one secret, and
//! fixture tokens land in the operator's keyring.

use xai_grok_login::model::{AuthStore, upsert_supergrok_session};
use xai_grok_login::storage::{read_auth_json, write_auth_json};
use xai_grok_login::{AuthMode, GrokAuth};

#[test]
fn shell_unit_tests_keep_session_secrets_in_each_test_home_not_the_os_keyring() {
    // Checked first, so a red run never writes to the OS keyring.
    assert_eq!(
        std::env::var(crate::auth::credentials_store::FORCE_FILE_ENV).as_deref(),
        Ok("1"),
        "the shell test process must force the file credential store; the OS keyring shares \
         session secrets by account name across tests and processes"
    );

    let account = "https://auth.example.com::keyring-isolation";
    let session = |key: &str| GrokAuth {
        key: key.into(),
        auth_mode: AuthMode::Oidc,
        user_id: "u-keyring-isolation".into(),
        refresh_token: Some(format!("rt-{key}")),
        ..GrokAuth::test_default()
    };
    let home_a = tempfile::tempdir().expect("home a");
    let home_b = tempfile::tempdir().expect("home b");
    for (home, key) in [(&home_a, "tok-home-a"), (&home_b, "tok-home-b")] {
        let mut map = AuthStore::new();
        upsert_supergrok_session(&mut map, account, session(key));
        write_auth_json(&home.path().join("auth.json"), &map).expect("write session");
    }
    let read_key = |home: &tempfile::TempDir| {
        read_auth_json(&home.path().join("auth.json"))
            .expect("read session")
            .get(account)
            .map(|auth| auth.key.clone())
    };
    assert_eq!(
        read_key(&home_a).as_deref(),
        Some("tok-home-a"),
        "home a reads back its own session token, not one another test wrote"
    );
    assert_eq!(
        read_key(&home_b).as_deref(),
        Some("tok-home-b"),
        "home b reads back its own session token"
    );
}
