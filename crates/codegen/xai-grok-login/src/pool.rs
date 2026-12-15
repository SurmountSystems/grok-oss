//! SuperGrok account pool for grok-oss failover.
//!
//! Details live in `$GROK_HOME/supergrok_pool.json` (email, user id, order, reset time).
//! Secrets live in Secret Service items `supergrok-pool:{user_id}` and
//! `supergrok-pool:{user_id}#refresh_token`. Pool accounts are not written to `auth.json`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use xai_grok_auth::bearer_suffix;

use crate::credentials_store::CredentialsStore;
use crate::model::{GrokAuth, email_is_refused, stored_account_email};

/// Cap on stored pool accounts.
pub const POOL_CAP: usize = 4;

/// Filename under `$GROK_HOME`.
pub const POOL_FILE_NAME: &str = "supergrok_pool.json";

/// Default wait when a caller observes a rate limit without a reset time.
pub const DEFAULT_LIMIT_WAIT: Duration = Duration::from_secs(60);

/// CredentialsStore URL for a pool session secret.
pub fn pool_secret_url(user_id: &str) -> String {
    format!("supergrok-pool:{user_id}")
}

/// CredentialsStore URL for a pool refresh token.
pub fn pool_refresh_url(user_id: &str) -> String {
    format!("supergrok-pool:{user_id}#refresh_token")
}

/// One pool row (no secrets).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PoolSlot {
    pub email: String,
    pub user_id: String,
    pub order: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<Timestamp>,
}

/// Pool account with secrets loaded for grok-oss use.
#[derive(Clone)]
pub struct LoadedPoolAccount {
    pub slot: PoolSlot,
    pub key: String,
    pub refresh_token: Option<String>,
}

impl std::fmt::Debug for LoadedPoolAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedPoolAccount")
            .field("slot", &self.slot)
            .field("key", &bearer_suffix(&self.key))
            .field(
                "refresh_token",
                &self.refresh_token.as_deref().map(bearer_suffix),
            )
            .finish()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PoolFile {
    #[serde(default)]
    slots: Vec<PoolSlot>,
}

/// SuperGrok pool stored under a grok home directory.
#[derive(Debug, Clone)]
pub struct SuperGrokPool {
    grok_home: PathBuf,
    store: CredentialsStore,
}

/// Pool add / load / failover errors. Messages are safe to show (no secrets).
#[derive(Debug, thiserror::Error)]
pub enum PoolError {
    #[error("the SuperGrok pool already has 4 accounts")]
    Full,
    #[error("this sign-in address is refused for grok-oss")]
    Refused,
    #[error("every pool account is rate-limited. Earliest reset: {earliest_reset}")]
    AllLimited { earliest_reset: Timestamp },
    #[error("pool account has no email")]
    MissingEmail,
    #[error("pool account has no user id")]
    MissingUserId,
    #[error("no pool accounts")]
    NoAccounts,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Store(#[from] crate::credentials_store::CredentialsStoreError),
}

impl SuperGrokPool {
    /// Open the pool under `grok_home`. Tests use the file-only credentials store.
    pub fn open(grok_home: impl AsRef<Path>) -> Self {
        let grok_home = grok_home.as_ref().to_path_buf();
        let store = {
            #[cfg(test)]
            {
                CredentialsStore::at_path(grok_home.join("provider_credentials.json"))
            }
            #[cfg(not(test))]
            {
                CredentialsStore::at_grok_home(&grok_home)
            }
        };
        Self { grok_home, store }
    }

    pub fn path(&self) -> PathBuf {
        self.grok_home.join(POOL_FILE_NAME)
    }

    pub fn auth_json_path(&self) -> PathBuf {
        self.grok_home.join("auth.json")
    }

    fn read_file(&self) -> Result<PoolFile, PoolError> {
        let path = self.path();
        if !path.exists() {
            return Ok(PoolFile::default());
        }
        let raw = std::fs::read_to_string(&path)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(PoolFile::default());
        }
        Ok(serde_json::from_str(trimmed)?)
    }

    fn write_file(&self, file: &PoolFile) -> Result<(), PoolError> {
        if let Some(parent) = self.path().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(file)?;
        xai_grok_config::fs_atomic::write_user_file_atomically(&self.path(), &json, Some(0o600))?;
        Ok(())
    }

    fn write_secrets(
        &self,
        user_id: &str,
        key: &str,
        refresh_token: Option<&str>,
    ) -> Result<(), PoolError> {
        self.store.write(&pool_secret_url(user_id), "key", key)?;
        let refresh_url = pool_refresh_url(user_id);
        if let Some(refresh) = refresh_token {
            self.store.write(&refresh_url, "refresh_token", refresh)?;
        } else {
            let _ = self.store.delete(&refresh_url);
        }
        Ok(())
    }

    fn read_secrets(&self, user_id: &str) -> Result<(String, Option<String>), PoolError> {
        let key = self
            .store
            .read(&pool_secret_url(user_id))?
            .map(|(_, secret)| secret)
            .unwrap_or_default();
        let refresh = self
            .store
            .read(&pool_refresh_url(user_id))?
            .map(|(_, secret)| secret);
        Ok((key, refresh))
    }

    /// Add a SuperGrok account. A fifth distinct account is refused. A listed email is refused.
    /// Re-adding the same `user_id` refreshes that slot and does not consume a new slot.
    pub fn add_account(&self, auth: &GrokAuth, refused: &[String]) -> Result<PoolSlot, PoolError> {
        let email = stored_account_email(auth).ok_or(PoolError::MissingEmail)?;
        if email_is_refused(&email, refused) {
            return Err(PoolError::Refused);
        }
        let user_id = auth.user_id.trim();
        if user_id.is_empty() {
            return Err(PoolError::MissingUserId);
        }
        let mut file = self.read_file()?;
        if let Some(existing) = file.slots.iter_mut().find(|slot| slot.user_id == user_id) {
            existing.email = email;
            let slot = existing.clone();
            self.write_secrets(user_id, &auth.key, auth.refresh_token.as_deref())?;
            self.write_file(&file)?;
            return Ok(slot);
        }
        if file.slots.len() >= POOL_CAP {
            return Err(PoolError::Full);
        }
        let used: std::collections::BTreeSet<u8> =
            file.slots.iter().map(|slot| slot.order).collect();
        let order = (0u8..POOL_CAP as u8)
            .find(|n| !used.contains(n))
            .ok_or(PoolError::Full)?;
        let slot = PoolSlot {
            email,
            user_id: user_id.to_owned(),
            order,
            reset_time: None,
        };
        self.write_secrets(user_id, &auth.key, auth.refresh_token.as_deref())?;
        file.slots.push(slot.clone());
        self.write_file(&file)?;
        Ok(slot)
    }

    /// Every stored slot, including refused emails. Does not rewrite disk.
    pub fn load_slots(&self) -> Result<Vec<PoolSlot>, PoolError> {
        let mut slots = self.read_file()?.slots;
        slots.sort_by_key(|slot| slot.order);
        Ok(slots)
    }

    /// Slots for grok-oss use: skip listed emails. Does not delete or rewrite stored rows.
    pub fn load_for_use(&self, refused: &[String]) -> Result<Vec<LoadedPoolAccount>, PoolError> {
        let mut out = Vec::new();
        for slot in self.load_slots()? {
            if email_is_refused(&slot.email, refused) {
                continue;
            }
            let (key, refresh_token) = self.read_secrets(&slot.user_id)?;
            out.push(LoadedPoolAccount {
                slot,
                key,
                refresh_token,
            });
        }
        Ok(out)
    }

    /// Write secrets for one `user_id` only.
    pub fn refresh_account(
        &self,
        user_id: &str,
        key: &str,
        refresh_token: Option<&str>,
    ) -> Result<(), PoolError> {
        let user_id = user_id.trim();
        if user_id.is_empty() {
            return Err(PoolError::MissingUserId);
        }
        let file = self.read_file()?;
        if !file.slots.iter().any(|slot| slot.user_id == user_id) {
            return Err(PoolError::NoAccounts);
        }
        self.write_secrets(user_id, key, refresh_token)
    }

    /// Remember a limited account until `reset_time`.
    pub fn observe_limited(&self, user_id: &str, reset_time: Timestamp) -> Result<(), PoolError> {
        let mut file = self.read_file()?;
        let mut found = false;
        for slot in &mut file.slots {
            if slot.user_id == user_id {
                slot.reset_time = Some(reset_time);
                found = true;
                break;
            }
        }
        if !found {
            return Err(PoolError::NoAccounts);
        }
        self.write_file(&file)
    }

    /// Observe a limit using a wait duration (default 60s when `wait` is zero).
    pub fn observe_limited_wait(&self, user_id: &str, wait: Duration) -> Result<(), PoolError> {
        let wait = if wait.is_zero() {
            DEFAULT_LIMIT_WAIT
        } else {
            wait
        };
        let secs = i64::try_from(wait.as_secs()).unwrap_or(i64::MAX);
        let reset_time = Timestamp::now() + SignedDuration::from_secs(secs);
        self.observe_limited(user_id, reset_time)
    }

    fn slot_is_limited(
        slot: &PoolSlot,
        now: Timestamp,
        remaining: &impl Fn(&str) -> Duration,
    ) -> bool {
        remaining(&slot.user_id) > Duration::ZERO
            || slot.reset_time.is_some_and(|reset| reset > now)
    }

    /// First unused pool account in stored order. Skips refused emails and currently limited accounts.
    /// When every remaining pool account is limited, names the earliest reset.
    pub fn pick_failover(
        &self,
        refused: &[String],
        now: Timestamp,
        remaining: impl Fn(&str) -> Duration,
    ) -> Result<LoadedPoolAccount, PoolError> {
        let usable = self.load_for_use(refused)?;
        if usable.is_empty() {
            return Err(PoolError::NoAccounts);
        }
        let mut earliest_reset: Option<Timestamp> = None;
        for loaded in usable {
            if Self::slot_is_limited(&loaded.slot, now, &remaining) {
                if let Some(reset) = loaded.slot.reset_time {
                    earliest_reset = Some(match earliest_reset {
                        Some(current) if current <= reset => current,
                        _ => reset,
                    });
                } else {
                    let wait = remaining(&loaded.slot.user_id);
                    let secs = i64::try_from(wait.as_secs()).unwrap_or(0);
                    let implied = now + SignedDuration::from_secs(secs);
                    earliest_reset = Some(match earliest_reset {
                        Some(current) if current <= implied => current,
                        _ => implied,
                    });
                }
                continue;
            }
            return Ok(loaded);
        }
        Err(PoolError::AllLimited {
            earliest_reset: earliest_reset.unwrap_or(now),
        })
    }
}

/// Usable SuperGrok pool accounts. `None` is single-login.
///
/// Pooled mode is on when at least one stored pool account is not a refused
/// email and has a secret. SuperGrok is a paid product.
pub fn pooled_mode(grok_home: &Path, refused: &[String]) -> Option<Vec<LoadedPoolAccount>> {
    let pool = SuperGrokPool::open(grok_home);
    let loaded = pool.load_for_use(refused).ok()?;
    let usable: Vec<LoadedPoolAccount> = loaded
        .into_iter()
        .filter(|account| !account.key.trim().is_empty())
        .collect();
    if usable.is_empty() {
        None
    } else {
        Some(usable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{persist_auth_into_store, persist_completed_login, refuse_completed_login};
    use crate::model::{
        AuthMode, AuthStore, SUPERGROK_PERSONAL_MULTI_SLOT, auth_store_for_grok_oss_use,
        email_is_refused, upsert_supergrok_session,
    };
    use crate::{AuthManager, GrokComConfig};
    use std::sync::Arc;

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

    #[test]
    fn pool_stores_four_accounts_and_refuses_a_fifth() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        for n in 0..POOL_CAP {
            let email = format!("user{n}@example.com");
            let user_id = format!("user-{n}");
            let key = format!("tok-{n}");
            pool.add_account(&fixture_auth(&email, &user_id, &key), &[])
                .unwrap_or_else(|e| panic!("account {n} must store: {e}"));
        }
        let fifth = fixture_auth("user4@example.com", "user-4", "tok-4");
        let err = pool
            .add_account(&fifth, &[])
            .expect_err("fifth account must be refused");
        assert!(
            matches!(err, PoolError::Full),
            "fifth account must be a clear pool-full error, got {err}"
        );
        let msg = err.to_string();
        assert!(
            msg.contains('4') && msg.to_ascii_lowercase().contains("account"),
            "full-pool message must be clear: {msg}"
        );
        let loaded = pool.load_for_use(&[]).unwrap();
        assert_eq!(loaded.len(), POOL_CAP);
        let slots = pool.load_slots().unwrap();
        assert_eq!(slots.len(), POOL_CAP);
        for n in 0..POOL_CAP {
            let slot = slots
                .iter()
                .find(|slot| slot.order == n as u8)
                .unwrap_or_else(|| panic!("missing order {n}"));
            assert_eq!(slot.email, format!("user{n}@example.com"));
            let (key, refresh) = pool.read_secrets(&slot.user_id).unwrap();
            assert_eq!(key, format!("tok-{n}"));
            assert_eq!(
                refresh.as_deref(),
                Some(format!("tok-{n}-refresh").as_str())
            );
        }
    }

    #[tokio::test]
    async fn pool_and_login_refuse_listed_email() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let listed = vec!["  User@example.com ".into()];
        let mut auth = fixture_auth("user@example.com", "listed-user", "tok-listed");
        auth.expires_at = Some(Timestamp::now() + SignedDuration::from_hours(1));
        let pool_err = pool
            .add_account(&auth, &listed)
            .expect_err("pool add must refuse a listed email");
        assert!(matches!(pool_err, PoolError::Refused));
        refuse_completed_login(&auth, &listed)
            .expect_err("ordinary login must refuse a listed email");

        let cfg = GrokComConfig::default();
        let scope = cfg.auth_scope();
        let mgr = Arc::new(AuthManager::new(dir.path(), cfg));
        persist_completed_login(&mgr, auth.clone(), &listed)
            .await
            .expect_err(
                "ordinary/OIDC persist must refuse a listed email before AuthManager::update",
            );
        assert!(
            mgr.current().is_none(),
            "refused persist must not reach AuthManager::update"
        );

        let auth_path = dir.path().join("auth.json");
        let store = crate::storage::read_auth_json_or_empty(&auth_path).unwrap();
        assert!(
            store
                .values()
                .all(|entry| stored_account_email(entry).as_deref() != Some("user@example.com")),
            "auth.json must not contain the refused listed account"
        );
        if auth_path.exists() {
            let raw = std::fs::read_to_string(&auth_path).unwrap_or_default();
            assert!(
                !raw.to_ascii_lowercase().contains("user@example.com"),
                "auth.json must not contain the refused listed email"
            );
        }

        let creds_path = dir.path().join("provider_credentials.json");
        if creds_path.exists() {
            let raw = std::fs::read_to_string(&creds_path).unwrap_or_default();
            assert!(
                !raw.to_ascii_lowercase().contains("user@example.com"),
                "test CredentialsStore must not contain the refused listed email"
            );
        }
        let creds = crate::credentials_store::CredentialsStore::at_path(creds_path);
        let personal = format!("{scope}::{SUPERGROK_PERSONAL_MULTI_SLOT}");
        for account in [scope.as_str(), personal.as_str()] {
            for url in [
                format!("supergrok-session:{account}"),
                format!("supergrok-session:{account}#refresh_token"),
            ] {
                match creds.read(&url) {
                    Ok(None) => {}
                    Ok(Some(_)) => panic!(
                        "test CredentialsStore must not hold a session secret for the refused login"
                    ),
                    Err(e) => panic!("CredentialsStore read failed: {e}"),
                }
            }
        }

        pool.add_account(&auth, &[])
            .expect("empty refused list must allow the same email");
        let mut map = AuthStore::new();
        persist_auth_into_store(
            &mut map,
            "https://auth.example.com",
            fixture_auth("ok@example.com", "ok-user", "tok-ok"),
            &listed,
        )
        .expect("an unlisted email must persist");
    }

    #[test]
    fn email_is_refused_empty_slice_refuses_nothing() {
        assert!(
            !email_is_refused("user@example.com", &[]),
            "empty slice must refuse nothing"
        );
        let missing: &[String] = &[];
        assert!(!email_is_refused("user@example.com", missing));
        let listed = vec!["  User@example.com ".into()];
        assert!(email_is_refused("user@example.com", &listed));
        assert!(email_is_refused("  USER@example.com  ", &listed));
        assert!(!email_is_refused("other@example.com", &listed));
        assert!(!email_is_refused("", &listed));
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&fixture_auth("user@example.com", "u-empty", "tok"), &[])
            .expect("empty refused list must store the account");
    }

    #[test]
    fn refused_email_skip_leaves_auth_json_entry_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let auth_path = pool.auth_json_path();
        let base = "https://auth.example.com";
        let mut map = AuthStore::new();
        upsert_supergrok_session(
            &mut map,
            base,
            fixture_auth("skip-me@example.com", "skip-user", "tok-skip"),
        );
        let raw = serde_json::to_string_pretty(&map).unwrap();
        std::fs::write(&auth_path, &raw).unwrap();
        let before = std::fs::read(&auth_path).unwrap();
        let on_disk: AuthStore = serde_json::from_slice(&before).unwrap();
        let refused = vec!["skip-me@example.com".into()];
        let skipped = auth_store_for_grok_oss_use(&on_disk, &refused);
        let personal = format!("{base}::{SUPERGROK_PERSONAL_MULTI_SLOT}");
        assert!(
            !skipped.contains_key(&personal),
            "grok-oss use must skip the listed personal slot"
        );
        assert!(
            on_disk.contains_key(&personal),
            "skip must not mutate the in-memory source map's meaning; source still holds the entry"
        );
        let after = std::fs::read(&auth_path).unwrap();
        assert_eq!(
            before, after,
            "skip must not delete, rewrite, or move the auth.json entry"
        );
    }

    #[test]
    fn pool_load_skips_listed_email() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&fixture_auth("keep@example.com", "keep", "tok-keep"), &[])
            .unwrap();
        pool.add_account(&fixture_auth("skip@example.com", "skip", "tok-skip"), &[])
            .unwrap();
        let refused = vec!["skip@example.com".into()];
        let loaded = pool.load_for_use(&refused).unwrap();
        assert_eq!(loaded.len(), 1);
        let keep = loaded.first().expect("kept account");
        assert_eq!(keep.slot.email, "keep@example.com");
        let slots = pool.load_slots().unwrap();
        assert_eq!(slots.len(), 2, "skip must not delete the stored pool row");
        let (skip_key, _) = pool.read_secrets("skip").unwrap();
        assert_eq!(
            skip_key, "tok-skip",
            "skip must not delete Secret Service items"
        );
    }

    #[test]
    fn pool_rotates_on_rate_limit() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&fixture_auth("one@example.com", "u0", "tok-0"), &[])
            .unwrap();
        pool.add_account(&fixture_auth("two@example.com", "u1", "tok-1"), &[])
            .unwrap();
        pool.observe_limited_wait("u0", Duration::from_secs(30))
            .unwrap();
        let picked = pool
            .pick_failover(&[], Timestamp::now(), |_| Duration::ZERO)
            .unwrap();
        assert_eq!(picked.slot.user_id, "u1");
    }

    #[test]
    fn pool_skips_limited_account_until_reset() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&fixture_auth("one@example.com", "u0", "tok-0"), &[])
            .unwrap();
        pool.add_account(&fixture_auth("two@example.com", "u1", "tok-1"), &[])
            .unwrap();
        pool.observe_limited_wait("u0", Duration::from_secs(3600))
            .unwrap();
        let now = Timestamp::now();
        let picked = pool.pick_failover(&[], now, |_| Duration::ZERO).unwrap();
        assert_eq!(
            picked.slot.user_id, "u1",
            "limited account must be skipped until reset"
        );
        let after_reset = now + SignedDuration::from_secs(3601);
        let picked = pool
            .pick_failover(&[], after_reset, |_| Duration::ZERO)
            .unwrap();
        assert_eq!(
            picked.slot.user_id, "u0",
            "after reset the first account must be eligible again"
        );
    }

    #[test]
    fn pool_all_accounts_limited_names_earliest_reset() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&fixture_auth("one@example.com", "u0", "tok-0"), &[])
            .unwrap();
        pool.add_account(&fixture_auth("two@example.com", "u1", "tok-1"), &[])
            .unwrap();
        let now = Timestamp::now();
        let later = now + SignedDuration::from_hours(2);
        let earlier = now + SignedDuration::from_hours(1);
        pool.observe_limited("u0", later).unwrap();
        pool.observe_limited("u1", earlier).unwrap();
        let err = pool
            .pick_failover(&[], now, |_| Duration::ZERO)
            .expect_err("all limited");
        match err {
            PoolError::AllLimited { earliest_reset } => {
                assert_eq!(earliest_reset, earlier);
            }
            other => panic!("expected AllLimited, got {other}"),
        }
        let msg = err.to_string();
        assert!(
            msg.to_ascii_lowercase().contains("limited") && msg.contains(&earlier.to_string()),
            "error must name the earliest reset: {msg}"
        );
    }

    #[test]
    fn pool_reads_old_auth_json_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let auth_path = pool.auth_json_path();
        let mut map = AuthStore::new();
        upsert_supergrok_session(
            &mut map,
            "https://auth.example.com",
            fixture_auth("old@example.com", "old-user", "old-tok"),
        );
        let raw = serde_json::to_string_pretty(&map).unwrap();
        assert!(
            !raw.contains("::pool::"),
            "old auth.json fixture must not already contain pool keys"
        );
        std::fs::write(&auth_path, &raw).unwrap();
        let before = std::fs::read(&auth_path).unwrap();
        let _ = pool.load_for_use(&[]).unwrap();
        let _ = pool.load_slots().unwrap();
        let after = std::fs::read(&auth_path).unwrap();
        assert_eq!(before, after, "pool load must not rewrite old auth.json");
    }

    #[test]
    fn pool_refresh_does_not_overwrite_another_account() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&fixture_auth("one@example.com", "u0", "tok-0"), &[])
            .unwrap();
        pool.add_account(&fixture_auth("two@example.com", "u1", "tok-1"), &[])
            .unwrap();
        pool.refresh_account("u0", "tok-0-new", Some("tok-0-refresh-new"))
            .unwrap();
        let (k0, r0) = pool.read_secrets("u0").unwrap();
        let (k1, r1) = pool.read_secrets("u1").unwrap();
        assert_eq!(k0, "tok-0-new");
        assert_eq!(r0.as_deref(), Some("tok-0-refresh-new"));
        assert_eq!(k1, "tok-1", "refresh of u0 must not overwrite u1");
        assert_eq!(r1.as_deref(), Some("tok-1-refresh"));
    }

    #[test]
    fn pool_is_not_in_auth_json() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&fixture_auth("one@example.com", "u0", "tok-0"), &[])
            .unwrap();
        pool.add_account(&fixture_auth("two@example.com", "u1", "tok-1"), &[])
            .unwrap();
        assert!(
            pool.path().exists(),
            "pool details must live in supergrok_pool.json"
        );
        let pool_json = std::fs::read_to_string(pool.path()).unwrap();
        assert!(pool_json.contains("one@example.com"));
        assert!(pool_json.contains("u0"));
        assert!(
            !pool_json.contains("tok-0"),
            "pool JSON must not hold session secrets"
        );
        let auth_path = pool.auth_json_path();
        if auth_path.exists() {
            let body = std::fs::read_to_string(&auth_path).unwrap();
            assert!(
                !body.contains("::pool::"),
                "auth.json must not grow {{base}}::pool:: keys"
            );
            assert!(
                !body.contains("supergrok-pool:"),
                "pool secrets must not land in auth.json"
            );
            assert!(
                !body.contains("tok-0") && !body.contains("tok-1"),
                "pool session tokens must not land in auth.json"
            );
        }
        let (k0, _) = pool.read_secrets("u0").unwrap();
        assert_eq!(k0, "tok-0");
        assert!(
            pool.store.read(&pool_secret_url("u0")).unwrap().is_some(),
            "secret must be stored under supergrok-pool:{{user_id}}"
        );
        assert!(
            pool.store.read(&pool_refresh_url("u0")).unwrap().is_some(),
            "refresh token must be stored under supergrok-pool:{{user_id}}#refresh_token"
        );
    }

    #[test]
    fn email_is_refused_trims_and_ignores_case() {
        let listed = vec!["  Ops@example.com ".into(), String::new()];
        assert!(email_is_refused("ops@example.com", &listed));
        assert!(email_is_refused("OPS@EXAMPLE.COM", &listed));
        assert!(!email_is_refused("user@example.com", &listed));
        assert!(!email_is_refused("ops@example.com", &[String::new()]));
    }
}
