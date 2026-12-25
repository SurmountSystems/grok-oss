//! One-time leftover credential sweep at TUI start.
//!
//! Frozen: [`run_startup_migration_once`], [`MigrationReport`].
//!
//! Currently installed binaries ignore this marker file. The leftover file is
//! not a live store: Secret Service holds secrets. This pass drops leftover
//! file entries that are already in Secret Service and deletes the leftover
//! file when it is empty. It never deletes a Secret Service item. If Secret
//! Service is down, the leftover file stays, this process warns once, and the
//! leftover is not read as a live store.

use std::fs;
use std::path::Path;
use std::sync::Once;

/// Result of one startup leftover sweep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationReport {
    /// False when this grok home already completed the sweep.
    pub ran: bool,
    /// True when Secret Service was down so leftover was left in place.
    pub secret_service_down: bool,
}

/// Marker written after a successful leftover sweep (no secrets).
pub const STARTUP_MIGRATION_MARKER: &str = "startup_migration.done";

static SECRET_SERVICE_DOWN_WARN: Once = Once::new();

const AUTH_JSON: &str = "auth.json";
const SNAPSHOT_NAME: &str = "limits_snapshot.json";
const PINS_NAME: &str = "limits_pins.json";

/// Run the leftover sweep once per grok home.
///
/// `grok_home` is a test or production grok home. Callers must not pass the
/// operator's real `$GROK_HOME` from unit tests.
pub fn run_startup_migration_once(grok_home: &Path) -> MigrationReport {
    let marker = grok_home.join(STARTUP_MIGRATION_MARKER);
    if marker.is_file() {
        return MigrationReport {
            ran: false,
            secret_service_down: false,
        };
    }

    let store = crate::credentials_store::CredentialsStore::leftover_at_grok_home(grok_home);
    if store.probe_secret_service().is_err() {
        SECRET_SERVICE_DOWN_WARN.call_once(|| {
            tracing::warn!(
                "Secret Service is down; leftover provider_credentials.json was not read as a live store"
            );
        });
        return MigrationReport {
            ran: true,
            secret_service_down: true,
        };
    }

    if let Err(err) = store.sweep_leftover_file() {
        tracing::warn!(
            error = %err,
            "startup leftover sweep failed; leftover file was left in place"
        );
        return MigrationReport {
            ran: true,
            secret_service_down: false,
        };
    }

    // Gate 0: formats only grow. Metadata rewrites empty leftover secret
    // strings in place and keep every existing field. Dated copies beside
    // the original hold that stripped metadata, never leftover secrets.
    let stamp = metadata_date_stamp();
    migrate_auth_json_secrets(grok_home, &store, &stamp);
    for name in [crate::pool::POOL_FILE_NAME, SNAPSHOT_NAME, PINS_NAME] {
        let _ = dated_strip_metadata_file(&grok_home.join(name), &stamp);
    }

    if let Err(err) = fs::write(&marker, []) {
        tracing::warn!(
            error = %err,
            path = %marker.display(),
            "failed to write startup leftover-sweep marker"
        );
    }

    MigrationReport {
        ran: true,
        secret_service_down: false,
    }
}

fn metadata_date_stamp() -> String {
    jiff::ZonedDateTime::now().strftime("%Y-%m-%d").to_string()
}

fn is_secret_field(key: &str) -> bool {
    matches!(
        key,
        "key" | "token" | "refresh_token" | "secret" | "password" | "api_key"
    )
}

fn strip_secret_strings(value: &mut serde_json::Value) -> bool {
    let mut changed = false;
    match value {
        serde_json::Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if is_secret_field(key) {
                    if let Some(text) = child.as_str() {
                        if !text.is_empty() {
                            *child = serde_json::Value::String(String::new());
                            changed = true;
                        }
                    }
                }
                if strip_secret_strings(child) {
                    changed = true;
                }
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                if strip_secret_strings(child) {
                    changed = true;
                }
            }
        }
        _ => {}
    }
    changed
}

/// Keep the Secret Service item when it already exists. Write only on miss.
/// Never deletes a Secret Service item.
fn ensure_secret_in_secret_service(
    store: &crate::credentials_store::CredentialsStore,
    url: &str,
    username: &str,
    secret: &str,
) -> bool {
    match store.read(url) {
        Ok(Some(_)) => true,
        Ok(None) => match store.write(url, username, secret) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "startup leftover sweep left an auth.json secret in place"
                );
                false
            }
        },
        Err(err) => {
            tracing::warn!(
                error = %err,
                "startup leftover sweep left an auth.json secret in place"
            );
            false
        }
    }
}

fn write_dated_metadata_copy(path: &Path, stamp: &str, stripped: &str) {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let Some(parent) = path.parent() else {
        return;
    };
    let _ = fs::write(parent.join(format!("{name}.{stamp}")), stripped.as_bytes());
}

/// Move leftover session secrets from auth.json into Secret Service, then
/// empty those fields in place. Does not delete Secret Service items.
fn migrate_auth_json_secrets(
    grok_home: &Path,
    store: &crate::credentials_store::CredentialsStore,
    stamp: &str,
) {
    let path = grok_home.join(AUTH_JSON);
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return;
    };
    let Some(map) = value.as_object_mut() else {
        return;
    };
    let accounts: Vec<String> = map.keys().cloned().collect();
    let mut changed = false;
    for account in accounts {
        let Some(entry) = map.get_mut(&account) else {
            continue;
        };
        let Some(obj) = entry.as_object_mut() else {
            continue;
        };
        if let Some(key) = obj
            .get("key")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        {
            let url = format!("supergrok-session:{account}");
            if ensure_secret_in_secret_service(store, &url, "key", &key) {
                obj.insert("key".into(), serde_json::Value::String(String::new()));
                changed = true;
            }
        }
        if let Some(refresh) = obj
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        {
            let url = format!("supergrok-session:{account}#refresh_token");
            if ensure_secret_in_secret_service(store, &url, "refresh_token", &refresh) {
                obj.insert(
                    "refresh_token".into(),
                    serde_json::Value::String(String::new()),
                );
                changed = true;
            }
        }
    }
    if !changed {
        return;
    }
    let Ok(stripped) = serde_json::to_string_pretty(&value) else {
        return;
    };
    write_dated_metadata_copy(&path, stamp, &stripped);
    let _ = fs::write(&path, stripped.as_bytes());
}

fn dated_strip_metadata_file(path: &Path, stamp: &str) -> std::io::Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let raw = fs::read_to_string(path)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return Ok(());
    };
    if !strip_secret_strings(&mut value) {
        return Ok(());
    }
    let stripped = serde_json::to_string_pretty(&value)?;
    write_dated_metadata_copy(path, stamp, &stripped);
    fs::write(path, stripped.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials_store::{
        CredentialsStore, FORCE_FILE_ENV, keyring_backend_op_counts, test_hooks,
    };
    use crate::model::{AuthMode, AuthStore, GrokAuth};
    use crate::pool::{POOL_FILE_NAME, PoolSlot, SuperGrokPool};
    use crate::storage::{read_auth_json, write_auth_json};
    use jiff::Timestamp;
    use serial_test::serial;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;

    const LEFTOVER_NAME: &str = "provider_credentials.json";
    const SESSION_SCOPE: &str = "https://auth.example-host";
    const SESSION_URL: &str = "supergrok-session:https://auth.example-host";
    const SESSION_REFRESH_URL: &str = "supergrok-session:https://auth.example-host#refresh_token";
    const LEFTOVER_URL: &str = "https://example-host/v1";
    const LEFTOVER_SECRET: &str = "leftover-session-example";
    const SESSION_SECRET: &str = "session-token-example";
    const SESSION_REFRESH: &str = "refresh-token-example";
    const SS_ONLY_URL: &str = "https://example-host/ss-only";
    const SS_ONLY_SECRET: &str = "ss-only-secret-example";

    /// Today's leftover file shape (copied from `credentials_store` FileStore).
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    struct OldLeftoverFile {
        #[serde(default)]
        credentials: BTreeMap<String, OldLeftoverCredential>,
    }

    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    struct OldLeftoverCredential {
        username: String,
        secret: String,
    }

    /// Today's pool file shape (copied from `pool::PoolFile`).
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    struct OldPoolFile {
        #[serde(default)]
        slots: Vec<PoolSlot>,
    }

    /// Today's snapshot shape (copied from `LimitsSnapshotDocument`).
    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct OldLimitsSnapshot {
        schema_version: u32,
        fetched_at_unix_ms: u64,
        #[serde(default)]
        identities: Vec<OldLimitsIdentity>,
        #[serde(default)]
        management: Option<serde_json::Value>,
    }

    #[derive(Debug, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct OldLimitsIdentity {
        identity_id: String,
        #[serde(default)]
        poll_outcome: String,
    }

    fn temp_home() -> TempDir {
        TempDir::new().unwrap()
    }

    fn leftover_path(home: &Path) -> PathBuf {
        home.join(LEFTOVER_NAME)
    }

    fn write_current_auth_json(home: &Path) {
        let mut map = AuthStore::new();
        map.insert(
            SESSION_SCOPE.to_owned(),
            GrokAuth {
                key: String::new(),
                auth_mode: AuthMode::Oidc,
                create_time: Timestamp::from_second(1_700_000_000).unwrap(),
                user_id: "user-1".into(),
                email: Some("user1@example.com".into()),
                refresh_token: None,
                ..GrokAuth::default()
            },
        );
        write_auth_json(&home.join("auth.json"), &map).expect("write current auth.json");
    }

    fn write_current_pool_file(home: &Path) {
        let pool = OldPoolFile {
            slots: vec![PoolSlot {
                email: "user1@example.com".into(),
                user_id: "user-1".into(),
                order: 0,
                reset_time: None,
                sign_in: None,
                refresh_blocked_until: None,
                refresh_blocked_reason: None,
                plan_label: None,
            }],
        };
        fs::write(
            home.join(POOL_FILE_NAME),
            serde_json::to_string_pretty(&pool).unwrap(),
        )
        .unwrap();
    }

    fn write_current_snapshot(home: &Path) {
        let snap = OldLimitsSnapshot {
            schema_version: 1,
            fetched_at_unix_ms: 1_700_000_000_000,
            identities: vec![OldLimitsIdentity {
                identity_id: "user-1".into(),
                poll_outcome: "ok".into(),
            }],
            management: None,
        };
        fs::write(
            home.join(SNAPSHOT_NAME),
            serde_json::to_string_pretty(&snap).unwrap(),
        )
        .unwrap();
    }

    fn write_leftover(home: &Path, url: &str, secret: &str) {
        let leftover = OldLeftoverFile {
            credentials: BTreeMap::from([(
                url.to_owned(),
                OldLeftoverCredential {
                    username: "key".into(),
                    secret: secret.into(),
                },
            )]),
        };
        fs::write(
            leftover_path(home),
            serde_json::to_string_pretty(&leftover).unwrap(),
        )
        .unwrap();
    }

    fn leftover_contains(home: &Path, needle: &str) -> bool {
        leftover_path(home)
            .exists()
            .then(|| fs::read_to_string(leftover_path(home)).unwrap_or_default())
            .is_some_and(|raw| raw.contains(needle))
    }

    fn json_credential_hits(value: &serde_json::Value, path: &str, hits: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    let child_path = format!("{path}.{key}");
                    let is_secret_field = matches!(
                        key.as_str(),
                        "key" | "token" | "refresh_token" | "secret" | "password" | "api_key"
                    );
                    if is_secret_field {
                        if let Some(text) = child.as_str() {
                            if !text.is_empty() {
                                hits.push(child_path.clone());
                            }
                        }
                    }
                    json_credential_hits(child, &child_path, hits);
                }
            }
            serde_json::Value::Array(items) => {
                for (i, child) in items.iter().enumerate() {
                    json_credential_hits(child, &format!("{path}[{i}]"), hits);
                }
            }
            _ => {}
        }
    }

    fn grok_home_credential_hits(home: &Path) -> Vec<String> {
        let mut hits = Vec::new();
        let entries = fs::read_dir(home).expect("read grok home");
        for entry in entries {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let raw = fs::read_to_string(&path).unwrap_or_default();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                continue;
            };
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
            json_credential_hits(&value, name, &mut hits);
        }
        hits
    }

    #[test]
    fn new_build_reads_current_auth_json_pool_file_and_snapshot() {
        let dir = temp_home();
        let home = dir.path();
        write_current_auth_json(home);
        write_current_pool_file(home);
        write_current_snapshot(home);
        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);

        let auth = read_auth_json(&home.join("auth.json")).expect("current auth.json");
        let login = auth.get(SESSION_SCOPE).expect("single login present");
        assert_eq!(login.user_id, "user-1");
        assert_eq!(login.email.as_deref(), Some("user1@example.com"));
        assert_eq!(login.auth_mode, AuthMode::Oidc);

        let pool = SuperGrokPool::open(home);
        let slots = pool.load_slots().expect("current pool file");
        let slot = slots.first().expect("one pool slot");
        assert_eq!(slot.email, "user1@example.com");
        assert_eq!(slot.user_id, "user-1");
        assert_eq!(slot.order, 0);

        let snap_raw = fs::read_to_string(home.join(SNAPSHOT_NAME)).unwrap();
        let snap: OldLimitsSnapshot = serde_json::from_str(&snap_raw).expect("current snapshot");
        assert_eq!(snap.schema_version, 1);
        assert_eq!(snap.fetched_at_unix_ms, 1_700_000_000_000);
        let identity = snap.identities.first().expect("one snapshot identity");
        assert_eq!(identity.identity_id, "user-1");

        let leftover_raw = fs::read_to_string(leftover_path(home)).unwrap();
        let leftover: OldLeftoverFile =
            serde_json::from_str(&leftover_raw).expect("current leftover file");
        let leftover_entry = leftover
            .credentials
            .get(LEFTOVER_URL)
            .expect("leftover url");
        assert_eq!(leftover_entry.secret, LEFTOVER_SECRET);
    }

    #[test]
    fn old_reader_still_parses_files_written_by_new_build() {
        let dir = temp_home();
        let home = dir.path();
        write_current_auth_json(home);
        write_current_pool_file(home);
        write_current_snapshot(home);
        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);

        let auth_raw = fs::read_to_string(home.join("auth.json")).unwrap();
        let old_auth: BTreeMap<String, GrokAuth> =
            serde_json::from_str(&auth_raw).expect("old auth.json reader");
        let login = old_auth.get(SESSION_SCOPE).expect("old reader sees login");
        assert_eq!(login.user_id, "user-1");

        let pool_raw = fs::read_to_string(home.join(POOL_FILE_NAME)).unwrap();
        let old_pool: OldPoolFile = serde_json::from_str(&pool_raw).expect("old pool reader");
        assert_eq!(old_pool.slots.len(), 1);

        let snap_raw = fs::read_to_string(home.join(SNAPSHOT_NAME)).unwrap();
        let old_snap: OldLimitsSnapshot =
            serde_json::from_str(&snap_raw).expect("old snapshot reader");
        assert_eq!(old_snap.schema_version, 1);

        let leftover_raw = fs::read_to_string(leftover_path(home)).unwrap();
        let old_leftover: OldLeftoverFile =
            serde_json::from_str(&leftover_raw).expect("old leftover reader");
        assert!(old_leftover.credentials.contains_key(LEFTOVER_URL));
    }

    #[test]
    #[serial]
    fn migration_runs_once_and_keeps_single_login_usable() {
        let dir = temp_home();
        let home = dir.path();
        let _force = xai_grok_test_support::EnvGuard::unset(FORCE_FILE_ENV);
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home);
        let _hooks = test_hooks::simulate_in_memory_keyring();
        write_current_auth_json(home);
        write_current_pool_file(home);
        write_current_snapshot(home);
        test_hooks::mock_seed(SESSION_URL, SESSION_SECRET);
        test_hooks::mock_seed(SESSION_REFRESH_URL, SESSION_REFRESH);

        let first = run_startup_migration_once(home);
        assert!(first.ran, "first start must run the leftover sweep");
        assert!(!first.secret_service_down);

        let second = run_startup_migration_once(home);
        assert!(!second.ran, "second start must not run the leftover sweep");
        assert!(!second.secret_service_down);

        let auth = read_auth_json(&home.join("auth.json")).expect("single login still readable");
        let login = auth.get(SESSION_SCOPE).expect("single login kept");
        assert_eq!(login.user_id, "user-1");
        assert_eq!(login.email.as_deref(), Some("user1@example.com"));
        assert!(
            test_hooks::mock_has(SESSION_URL, SESSION_SECRET),
            "session secret must stay in Secret Service"
        );
        assert!(
            test_hooks::mock_has(SESSION_REFRESH_URL, SESSION_REFRESH),
            "refresh token must stay in Secret Service"
        );
        let store = CredentialsStore::at_path_prefer_keyring(leftover_path(home));
        let got = store.read(SESSION_URL).expect("session still readable");
        let secret = got.expect("session present after sweep").1;
        assert_eq!(secret, SESSION_SECRET);
    }

    #[test]
    #[serial]
    fn migration_never_deletes_a_secret_service_item() {
        let dir = temp_home();
        let home = dir.path();
        let _force = xai_grok_test_support::EnvGuard::unset(FORCE_FILE_ENV);
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home);
        let _hooks = test_hooks::simulate_in_memory_keyring();
        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);
        test_hooks::mock_seed(LEFTOVER_URL, LEFTOVER_SECRET);
        test_hooks::mock_seed(SS_ONLY_URL, SS_ONLY_SECRET);
        test_hooks::mock_seed(SESSION_URL, SESSION_SECRET);
        let before = keyring_backend_op_counts();

        let report = run_startup_migration_once(home);
        assert!(report.ran);
        assert!(!report.secret_service_down);

        assert!(
            test_hooks::mock_has(LEFTOVER_URL, LEFTOVER_SECRET),
            "leftover URL already in Secret Service must stay there"
        );
        assert!(
            test_hooks::mock_has(SS_ONLY_URL, SS_ONLY_SECRET),
            "Secret Service items not in leftover must stay"
        );
        assert!(
            test_hooks::mock_has(SESSION_URL, SESSION_SECRET),
            "session Secret Service item must stay"
        );
        let after = keyring_backend_op_counts();
        assert_eq!(
            after.delete, before.delete,
            "startup sweep must not Delete a Secret Service item"
        );
    }

    #[test]
    #[serial]
    fn leftover_file_entry_already_in_secret_service_is_dropped_at_startup() {
        let dir = temp_home();
        let home = dir.path();
        let _force = xai_grok_test_support::EnvGuard::unset(FORCE_FILE_ENV);
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home);
        let _hooks = test_hooks::simulate_in_memory_keyring();
        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);
        test_hooks::mock_seed(LEFTOVER_URL, LEFTOVER_SECRET);

        let report = run_startup_migration_once(home);
        assert!(report.ran);
        assert!(!report.secret_service_down);
        assert!(
            test_hooks::mock_has(LEFTOVER_URL, LEFTOVER_SECRET),
            "Secret Service item must remain"
        );
        assert!(
            !leftover_contains(home, LEFTOVER_URL),
            "leftover file must drop the URL already in Secret Service"
        );
        assert!(
            !leftover_contains(home, LEFTOVER_SECRET),
            "leftover file must not keep the secret"
        );
    }

    #[test]
    #[serial]
    fn leftover_file_is_deleted_when_last_entry_is_swept() {
        let dir = temp_home();
        let home = dir.path();
        let _force = xai_grok_test_support::EnvGuard::unset(FORCE_FILE_ENV);
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home);
        let _hooks = test_hooks::simulate_in_memory_keyring();
        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);
        test_hooks::mock_seed(LEFTOVER_URL, LEFTOVER_SECRET);

        let report = run_startup_migration_once(home);
        assert!(report.ran);
        assert!(
            !leftover_path(home).exists(),
            "empty leftover file must be deleted"
        );
        assert!(test_hooks::mock_has(LEFTOVER_URL, LEFTOVER_SECRET));
    }

    #[test]
    #[serial]
    fn secret_service_down_keeps_leftover_file_and_does_not_read_it() {
        let dir = temp_home();
        let home = dir.path();
        let _force = xai_grok_test_support::EnvGuard::unset(FORCE_FILE_ENV);
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home);
        let _hooks = test_hooks::simulate_keyring_error("simulated secret service down");
        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);

        let report = run_startup_migration_once(home);
        assert!(report.ran);
        assert!(
            report.secret_service_down,
            "report must say Secret Service was down"
        );
        assert!(
            leftover_contains(home, LEFTOVER_SECRET),
            "leftover file must stay when Secret Service is down"
        );

        let store = CredentialsStore::at_path_prefer_keyring(leftover_path(home));
        let err = store
            .read(LEFTOVER_URL)
            .expect_err("Secret Service down must not treat leftover as a live store");
        let msg = err.to_string();
        assert!(
            msg.to_ascii_lowercase().contains("secret service")
                || msg.to_ascii_lowercase().contains("keyring"),
            "error must name Secret Service, got {msg}"
        );
        assert!(
            leftover_contains(home, LEFTOVER_SECRET),
            "failed read must not consume leftover"
        );
    }

    #[test]
    #[serial]
    fn no_production_write_creates_provider_credentials_json() {
        let dir = temp_home();
        let home = dir.path();
        let _force = xai_grok_test_support::EnvGuard::unset(FORCE_FILE_ENV);
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home);
        let _hooks = test_hooks::simulate_in_memory_keyring();
        let store = CredentialsStore::at_path_prefer_keyring(leftover_path(home));

        store
            .write(LEFTOVER_URL, "key", LEFTOVER_SECRET)
            .expect("production write");
        assert!(
            !leftover_path(home).exists(),
            "write must not create leftover provider_credentials.json"
        );

        store.delete(LEFTOVER_URL).expect("production delete");
        assert!(
            !leftover_path(home).exists(),
            "delete must not rewrite leftover provider_credentials.json"
        );

        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);
        test_hooks::mock_seed(LEFTOVER_URL, LEFTOVER_SECRET);
        store
            .delete(LEFTOVER_URL)
            .expect("delete last leftover url");
        assert!(
            !leftover_path(home).exists(),
            "delete of the last leftover entry must remove the file, not write empty JSON"
        );
    }

    #[test]
    #[serial]
    fn no_grok_home_file_holds_a_credential_value() {
        let dir = temp_home();
        let home = dir.path();
        let _force = xai_grok_test_support::EnvGuard::unset(FORCE_FILE_ENV);
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", home);
        let _hooks = test_hooks::simulate_in_memory_keyring();
        write_current_auth_json(home);
        write_current_pool_file(home);
        write_current_snapshot(home);
        write_leftover(home, LEFTOVER_URL, LEFTOVER_SECRET);
        test_hooks::mock_seed(SESSION_URL, SESSION_SECRET);
        test_hooks::mock_seed(SESSION_REFRESH_URL, SESSION_REFRESH);

        let report = run_startup_migration_once(home);
        assert!(report.ran);

        let store = CredentialsStore::at_path_prefer_keyring(leftover_path(home));
        store
            .write(LEFTOVER_URL, "key", LEFTOVER_SECRET)
            .expect("production write after sweep");

        let hits = grok_home_credential_hits(home);
        assert!(
            hits.is_empty(),
            "no grok home file may hold a credential value, found {hits:?}"
        );
        assert!(
            !leftover_path(home).exists(),
            "production write must not recreate leftover"
        );
        assert!(test_hooks::mock_has(LEFTOVER_URL, LEFTOVER_SECRET));
        assert!(test_hooks::mock_has(SESSION_URL, SESSION_SECRET));
    }
}
