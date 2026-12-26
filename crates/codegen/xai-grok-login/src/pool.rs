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

/// CredentialsStore URL for a pool slot's pairing label: "<env>|<email>", local only (#329).
/// It ties the slot's secret items to one environment (test or prod) and one email.
pub fn pool_pairing_url(user_id: &str) -> String {
    format!("supergrok-pool:{user_id}#pairing")
}

/// The pairing label for email in this build's environment (#329). Emails are compared
/// trimmed and case-insensitive, the same rule as same-email replace (#327).
fn pool_pairing_label(email: &str) -> String {
    format!(
        "{}|{}",
        crate::credentials_store::pool_env_label(),
        email.trim().to_ascii_lowercase()
    )
}

/// One pool row (no secrets).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PoolSlot {
    pub email: String,
    pub user_id: String,
    /// Failover order. Unbounded: the pool has no cap (#326).
    pub order: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<Timestamp>,
    /// How this slot signed in, recorded by `grok-oss login --pool` so a
    /// refresh uses this slot's own identity provider and principal, never
    /// another login's. Slots stored before this field have None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<PoolSignIn>,
    /// A failed token refresh is not retried before this time (backoff, so a
    /// slot that needs a new sign-in is not hit on every poll).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_blocked_until: Option<Timestamp>,
    /// Short reason name for the block ("rejected", "network", ...). No secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_blocked_reason: Option<String>,
    /// Optional per-account plan name from the pool file. Refresh must not
    /// overwrite it; email replacement copies it onto the new slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_label: Option<String>,
}

/// Non-secret sign-in details for one pool slot (no tokens).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PoolSignIn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc_issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl PoolSignIn {
    /// Sign-in details from a completed login. None when it carries none.
    pub fn from_auth(auth: &GrokAuth) -> Option<Self> {
        let sign_in = Self {
            oidc_issuer: non_empty(auth.oidc_issuer.as_deref()),
            oidc_client_id: non_empty(auth.oidc_client_id.as_deref()),
            principal_type: non_empty(auth.principal_type.as_deref()),
            principal_id: non_empty(auth.principal_id.as_deref()),
            team_id: non_empty(auth.team_id.as_deref()),
        };
        (sign_in != Self::default()).then_some(sign_in)
    }

    /// True when a refresh can run: issuer and client id are both known.
    pub fn can_refresh(&self) -> bool {
        self.oidc_issuer.is_some() && self.oidc_client_id.is_some()
    }

    /// Issuer and client id read from the slot's own access token claims
    /// (`iss`, and `azp` or `client_id`). Local decode only, no network and no
    /// signature check: the result is used only to pick where to send this
    /// slot's own refresh token. Principal fields come from the same claims
    /// when present (old team slots recover their team principal). Returns None
    /// when the token is not a JWT or lacks either claim.
    pub fn from_token_claims(token: &str) -> Option<Self> {
        let claims = Self::decode_claims(token)?;
        let claim = |name: &str| non_empty(claims.get(name).and_then(|v| v.as_str()));
        let principal = Self::principal_from_token_claims(token).unwrap_or_default();
        let sign_in = Self {
            oidc_issuer: claim("iss"),
            oidc_client_id: claim("azp").or_else(|| claim("client_id")),
            ..principal
        };
        sign_in.can_refresh().then_some(sign_in)
    }

    /// Only the principal fields (`principal_type`, `principal_id`, `team_id`)
    /// from the access token claims, the same claims the login peeks at. Local
    /// decode, no network, no signature check. None when the token carries
    /// no principal.
    pub fn principal_from_token_claims(token: &str) -> Option<Self> {
        let claims = Self::decode_claims(token)?;
        let claim = |name: &str| non_empty(claims.get(name).and_then(|v| v.as_str()));
        let principal = Self {
            oidc_issuer: None,
            oidc_client_id: None,
            principal_type: claim("principal_type").or_else(|| claim("principalType")),
            principal_id: claim("principal_id").or_else(|| claim("principalId")),
            team_id: claim("team_id"),
        };
        (principal != Self::default()).then_some(principal)
    }

    fn decode_claims(token: &str) -> Option<serde_json::Value> {
        use base64::Engine;
        let payload_b64 = token.trim().split('.').nth(1)?;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload_b64.trim_end_matches('='))
            .ok()?;
        serde_json::from_slice(&payload).ok()
    }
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
    /// Order of the slot the last pooled turn started on (#322 rotation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_turn_order: Option<u32>,
    /// Order of the slot the current pooled turn starts on. Set once per turn by
    /// [SuperGrokPool::begin_turn]; every config rebuild inside that turn starts there (#322).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_start_order: Option<u32>,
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
    /// A slot's stored pairing label names another environment or email (#329). The message
    /// never carries the email.
    #[error("pool slot pairing does not match its {what}; sign in to that slot again")]
    PairingMismatch { what: &'static str },
}

#[cfg(test)]
static MOCK_KEYRING_POOL_HOME: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) struct MockKeyringPoolGuard;

#[cfg(test)]
impl Drop for MockKeyringPoolGuard {
    fn drop(&mut self) {
        *MOCK_KEYRING_POOL_HOME.lock().unwrap() = None;
    }
}

#[cfg(test)]
pub(crate) fn use_mock_keyring_for_pool_tests(home: &Path) -> MockKeyringPoolGuard {
    *MOCK_KEYRING_POOL_HOME.lock().unwrap() = Some(home.to_path_buf());
    MockKeyringPoolGuard
}

impl SuperGrokPool {
    /// Open the pool under `grok_home`. Tests use the file-only credentials store.
    pub fn open(grok_home: impl AsRef<Path>) -> Self {
        let grok_home = grok_home.as_ref().to_path_buf();
        let store = {
            #[cfg(test)]
            {
                if MOCK_KEYRING_POOL_HOME.lock().unwrap().as_deref() == Some(grok_home.as_path())
                    && crate::credentials_store::test_hooks::mock_primary_active()
                {
                    CredentialsStore::at_path_prefer_keyring(
                        grok_home.join("provider_credentials.json"),
                    )
                } else {
                    CredentialsStore::at_path(grok_home.join("provider_credentials.json"))
                }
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

    /// Check a slot's stored pairing label against this environment and the row's email (#329).
    /// A slot with no label yet (stored before #329) passes and is labeled on its next write.
    fn check_pairing(&self, user_id: &str, email: &str) -> Result<(), PoolError> {
        let Some((_, label)) = self.store.read(&pool_pairing_url(user_id))? else {
            return Ok(());
        };
        let (env, paired_email) = label.split_once('|').unwrap_or((label.as_str(), ""));
        if env.trim() != crate::credentials_store::pool_env_label() {
            return Err(PoolError::PairingMismatch {
                what: "environment",
            });
        }
        if !same_pool_email(paired_email, email) {
            return Err(PoolError::PairingMismatch { what: "email" });
        }
        Ok(())
    }

    /// Label a slot's secret items with this environment and its email (#329).
    fn write_pairing(&self, user_id: &str, email: &str) -> Result<(), PoolError> {
        self.store.write(
            &pool_pairing_url(user_id),
            "pairing",
            &pool_pairing_label(email),
        )?;
        Ok(())
    }

    /// Drop this process's cached secrets for one slot. Another process (the
    /// pool leader) may have written newer tokens to Secret Service.
    pub(crate) fn invalidate_slot_secrets(&self, user_id: &str) {
        if self.store.uses_file_backend() {
            return;
        }
        for url in [
            pool_secret_url(user_id),
            pool_refresh_url(user_id),
            pool_pairing_url(user_id),
        ] {
            self.store.invalidate_cached_secret(&url);
        }
    }

    /// Every token write rewrites the shared pool file atomically. When that
    /// file changed, another process may have stored new tokens.
    fn sync_secret_cache_with_pool_file(&self) {
        if self.store.uses_file_backend() {
            return;
        }
        #[derive(Clone, PartialEq, Eq)]
        struct Stamp {
            modified: Option<std::time::SystemTime>,
            len: u64,
            #[cfg(unix)]
            unix: (u64, u64, i64, i64),
        }
        static SEEN: std::sync::LazyLock<
            std::sync::Mutex<std::collections::HashMap<PathBuf, Stamp>>,
        > = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

        let path = self.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            return;
        };
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let stamp = Stamp {
            modified: meta.modified().ok(),
            len: meta.len(),
            #[cfg(unix)]
            unix: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        };
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.get(&path) == Some(&stamp) {
            return;
        }
        let Ok(file) = self.read_file() else {
            return;
        };
        for slot in &file.slots {
            self.invalidate_slot_secrets(&slot.user_id);
        }
        seen.insert(path, stamp);
    }

    pub(crate) fn read_secrets(
        &self,
        user_id: &str,
    ) -> Result<(String, Option<String>), PoolError> {
        self.sync_secret_cache_with_pool_file();
        if let Some(row) = self
            .read_file()?
            .slots
            .into_iter()
            .find(|slot| slot.user_id == user_id)
        {
            self.check_pairing(user_id, &row.email)?;
        }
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

    /// Add a SuperGrok account. The pool has no cap on accounts (#326). A listed email is refused.
    /// An account whose user id or email (trimmed, case-insensitive, the same rule as the refused
    /// list) is already stored replaces that slot in place and keeps its order (#327).
    /// The replace is crash-safe: the new secrets and pool row are written first, then the old
    /// row is removed, then the old secret items are deleted. A crash between the steps leaves at
    /// least one working login, and [Self::load_slots] collapses a leftover duplicate.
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
        let matches: Vec<usize> = file
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.user_id == user_id || same_pool_email(&slot.email, &email))
            .map(|(index, _)| index)
            .collect();
        // Re-adding the same account (same user id, no other row for its email) refreshes that
        // row in place. Its secret items keep their names and are overwritten.
        if let [index] = matches[..]
            && let Some(existing) = file.slots.get_mut(index)
            && existing.user_id == user_id
        {
            existing.email = email;
            existing.sign_in = PoolSignIn::from_auth(auth);
            existing.refresh_blocked_until = None;
            existing.refresh_blocked_reason = None;
            let slot = existing.clone();
            self.write_secrets(user_id, &auth.key, auth.refresh_token.as_deref())?;
            self.write_pairing(user_id, &slot.email)?;
            self.write_file(&file)?;
            return Ok(slot);
        }
        let (order, plan_label) = match matches.first().copied() {
            Some(index) => {
                let existing = file
                    .slots
                    .get(index)
                    .expect("slot index came from this pool file");
                (existing.order, existing.plan_label.clone())
            }
            None => (next_free_order(&file.slots), None),
        };
        let slot = PoolSlot {
            email,
            user_id: user_id.to_owned(),
            order,
            reset_time: None,
            sign_in: PoolSignIn::from_auth(auth),
            refresh_blocked_until: None,
            refresh_blocked_reason: None,
            plan_label,
        };
        // Step 1 and 2: the new secrets, then the new row (appended, so it is the newest).
        self.write_secrets(user_id, &auth.key, auth.refresh_token.as_deref())?;
        self.write_pairing(user_id, &slot.email)?;
        file.slots.push(slot.clone());
        self.write_file(&file)?;
        if matches.is_empty() {
            return Ok(slot);
        }
        #[cfg(test)]
        if replace_crash_injected() {
            return Err(PoolError::Io(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "injected crash between writing the new slot and removing the old one",
            )));
        }
        // Step 3: drop the replaced rows.
        let replaced: Vec<PoolSlot> = matches
            .iter()
            .map(|&index| {
                file.slots
                    .get(index)
                    .expect("slot index came from this pool file")
                    .clone()
            })
            .collect();
        for &index in matches.iter().rev() {
            file.slots.remove(index);
        }
        self.write_file(&file)?;
        // Step 4: delete the replaced rows' secret items, unless a kept row still uses them.
        self.delete_orphan_secrets(&file, &replaced);
        Ok(slot)
    }

    /// Delete the secret items of removed rows whose user id no kept row uses.
    fn delete_orphan_secrets(&self, kept: &PoolFile, removed: &[PoolSlot]) {
        for slot in removed {
            if kept.slots.iter().any(|row| row.user_id == slot.user_id) {
                continue;
            }
            for url in [
                pool_secret_url(&slot.user_id),
                pool_refresh_url(&slot.user_id),
                pool_pairing_url(&slot.user_id),
            ] {
                if let Err(e) = self.store.delete(&url) {
                    tracing::warn!(error = %e, "pool: could not delete a replaced slot's secret item");
                }
            }
        }
    }

    /// Collapse rows that share an email (trimmed, case-insensitive) to the newest one, the
    /// last in the file, and delete the dropped rows' secret items (#327). Writes only when a
    /// duplicate exists, which only a crash mid-replace leaves behind.
    fn collapse_same_email_rows(&self) -> Result<PoolFile, PoolError> {
        let mut file = self.read_file()?;
        let mut removed = Vec::new();
        let mut index = 0;
        while index < file.slots.len() {
            let email = file
                .slots
                .get(index)
                .expect("slot index is inside this pool file")
                .email
                .clone();
            let newer_exists = !email.trim().is_empty()
                && file
                    .slots
                    .get(index + 1..)
                    .expect("slot tail is inside this pool file")
                    .iter()
                    .any(|later| same_pool_email(&later.email, &email));
            if newer_exists {
                removed.push(file.slots.remove(index));
            } else {
                index += 1;
            }
        }
        if !removed.is_empty() {
            self.write_file(&file)?;
            self.delete_orphan_secrets(&file, &removed);
        }
        Ok(file)
    }

    /// Every stored slot, including refused emails. Does not rewrite disk, except to collapse a
    /// same-email duplicate left by a crash mid-replace (newest row wins, #327).
    pub fn load_slots(&self) -> Result<Vec<PoolSlot>, PoolError> {
        let mut slots = self.collapse_same_email_rows()?.slots;
        slots.sort_by_key(|slot| slot.order);
        Ok(slots)
    }

    /// Slots for grok-oss use: skip listed emails. Does not delete or rewrite stored rows,
    /// except to drop a rejected block whose stored access token was issued after the block.
    pub fn load_for_use(&self, refused: &[String]) -> Result<Vec<LoadedPoolAccount>, PoolError> {
        let mut out = Vec::new();
        for slot in self.load_slots()? {
            if email_is_refused(&slot.email, refused) {
                continue;
            }
            let slot = self.clear_stale_rejected_block(&slot)?;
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
        let Some(row) = file.slots.iter().find(|slot| slot.user_id == user_id) else {
            return Err(PoolError::NoAccounts);
        };
        self.check_pairing(user_id, &row.email)?;
        self.write_secrets(user_id, key, refresh_token)?;
        self.write_pairing(user_id, &row.email)?;
        // New tokens end any refresh backoff.
        self.clear_refresh_block(user_id)
    }

    /// Do not retry this slot's token refresh before `until` (backoff after a
    /// failed refresh). `reason` is a short name, never a secret.
    pub fn set_refresh_block(
        &self,
        user_id: &str,
        until: Timestamp,
        reason: &str,
    ) -> Result<(), PoolError> {
        self.update_slot(user_id, |slot| {
            slot.refresh_blocked_until = Some(until);
            slot.refresh_blocked_reason = Some(reason.to_owned());
        })
    }

    /// Clear a slot's refresh backoff.
    pub fn clear_refresh_block(&self, user_id: &str) -> Result<(), PoolError> {
        self.update_slot(user_id, |slot| {
            slot.refresh_blocked_until = None;
            slot.refresh_blocked_reason = None;
        })
    }

    fn update_slot(
        &self,
        user_id: &str,
        change: impl FnOnce(&mut PoolSlot),
    ) -> Result<(), PoolError> {
        let mut file = self.read_file()?;
        let Some(slot) = file.slots.iter_mut().find(|slot| slot.user_id == user_id) else {
            return Err(PoolError::NoAccounts);
        };
        change(slot);
        self.write_file(&file)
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

/// Pool identity is the email, trimmed and case-insensitive (#327), the same rule as
/// [email_is_refused]. Empty emails never match.
fn same_pool_email(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// The lowest order no slot uses. There is no upper bound (#326).
fn next_free_order(slots: &[PoolSlot]) -> u32 {
    let used: std::collections::BTreeSet<u32> = slots.iter().map(|slot| slot.order).collect();
    let mut order = 0;
    while used.contains(&order) {
        order += 1;
    }
    order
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

    /// Contract changed by Hunter on Dec 17, 2026 (#326): the pool has no cap. This was
    /// pool_stores_four_accounts_and_refuses_a_fifth; a fifth account is now stored like the
    /// first four, with the same storage checks.
    #[test]
    fn pool_stores_a_fifth_account_like_the_first_four() {
        const ACCOUNTS: usize = 5;
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        for n in 0..ACCOUNTS {
            let email = format!("user{n}@example.com");
            let user_id = format!("user-{n}");
            let key = format!("tok-{n}");
            pool.add_account(&fixture_auth(&email, &user_id, &key), &[])
                .unwrap_or_else(|e| panic!("account {n} must store: {e}"));
        }
        let loaded = pool.load_for_use(&[]).unwrap();
        assert_eq!(loaded.len(), ACCOUNTS);
        let slots = pool.load_slots().unwrap();
        assert_eq!(slots.len(), ACCOUNTS);
        for n in 0..ACCOUNTS {
            let slot = slots
                .iter()
                .find(|slot| slot.order == n as u32)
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

    /// Grok OSS: a pool login records that slot's own issuer, client id and
    /// team principal (no tokens) so a later refresh never borrows another
    /// login's details.
    #[test]
    fn pool_login_records_that_slots_sign_in_details() {
        let dir = tempfile::tempdir().expect("temp home");
        let pool = SuperGrokPool::open(dir.path());
        let auth = GrokAuth {
            key: "pool-team-access".into(),
            user_id: "pool-team-user".into(),
            email: Some("team-slot@example.com".into()),
            refresh_token: Some("pool-team-refresh".into()),
            oidc_issuer: Some("https://auth.example.com".into()),
            oidc_client_id: Some("example-client".into()),
            principal_type: Some("Team".into()),
            principal_id: Some("team-example-1".into()),
            team_id: Some("team-example-1".into()),
            ..Default::default()
        };
        pool.add_account(&auth, &[]).expect("add pool account");
        let slots = pool.load_slots().expect("slots");
        assert_eq!(
            slots[0].sign_in,
            Some(PoolSignIn {
                oidc_issuer: Some("https://auth.example.com".into()),
                oidc_client_id: Some("example-client".into()),
                principal_type: Some("Team".into()),
                principal_id: Some("team-example-1".into()),
                team_id: Some("team-example-1".into()),
            })
        );
        let on_disk = std::fs::read_to_string(pool.path()).expect("pool file");
        assert!(
            !on_disk.contains("pool-team-access"),
            "no access token in the pool file"
        );
        assert!(
            !on_disk.contains("pool-team-refresh"),
            "no refresh token in the pool file"
        );
    }

    /// Grok OSS: a slot stored before sign-in details were recorded loads
    /// with None, and its issuer and client id can come from its own token
    /// claims (local decode, no network).
    #[test]
    fn old_pool_slot_takes_issuer_and_client_from_its_token_claims() {
        use base64::Engine;
        let old: PoolSlot = serde_json::from_str(
            r#"{"email":"old-slot@example.com","user_id":"old-user","order":0}"#,
        )
        .expect("old pool row parses");
        assert_eq!(old.sign_in, None);
        let enc = |v: serde_json::Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
        };
        let token = format!(
            "{}.{}.sig",
            enc(serde_json::json!({"alg": "none"})),
            enc(
                serde_json::json!({"iss": "https://auth.example.com", "azp": "example-client", "sub": "old-user"})
            )
        );
        let from_claims = PoolSignIn::from_token_claims(&token).expect("claims");
        assert_eq!(
            from_claims.oidc_issuer.as_deref(),
            Some("https://auth.example.com")
        );
        assert_eq!(
            from_claims.oidc_client_id.as_deref(),
            Some("example-client")
        );
        assert_eq!(from_claims.principal_type, None);
        assert_eq!(PoolSignIn::from_token_claims("not-a-jwt"), None);
        let no_client = format!(
            "{}.{}.sig",
            enc(serde_json::json!({"alg": "none"})),
            enc(serde_json::json!({"iss": "https://auth.example.com"}))
        );
        assert_eq!(PoolSignIn::from_token_claims(&no_client), None);
    }

    /// Grok OSS: a slot stored before sign-in details were recorded, whose
    /// access token carries the principal claims, recovers its team principal
    /// from those claims (local decode), so a team-scoped old slot refreshes
    /// without a new `login --pool`.
    #[test]
    fn old_pool_slot_takes_team_principal_from_its_token_claims() {
        use base64::Engine;
        let enc = |v: serde_json::Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
        };
        let token = format!(
            "{}.{}.sig",
            enc(serde_json::json!({"alg": "none"})),
            enc(serde_json::json!({
                "iss": "https://auth.example.com",
                "azp": "example-client",
                "principal_type": "Team",
                "principal_id": "team-example-old",
                "team_id": "team-example-old"
            }))
        );
        let from_claims = PoolSignIn::from_token_claims(&token).expect("claims");
        assert_eq!(from_claims.principal_type.as_deref(), Some("Team"));
        assert_eq!(
            from_claims.principal_id.as_deref(),
            Some("team-example-old")
        );
        assert_eq!(from_claims.team_id.as_deref(), Some("team-example-old"));
        let camel = format!(
            "{}.{}.sig",
            enc(serde_json::json!({"alg": "none"})),
            enc(serde_json::json!({
                "iss": "https://auth.example.com",
                "azp": "example-client",
                "principalType": "Team",
                "principalId": "team-example-camel"
            }))
        );
        let from_camel = PoolSignIn::from_token_claims(&camel).expect("camel claims");
        assert_eq!(
            from_camel.principal_id.as_deref(),
            Some("team-example-camel")
        );
    }

    /// Grok OSS: a refresh backoff is stored per slot, survives a reopen of
    /// the store, and new tokens or a new sign-in clear it.
    #[test]
    fn refresh_block_is_stored_per_slot_and_cleared_by_new_tokens() {
        let home = tempfile::TempDir::new().expect("temp home");
        let pool = SuperGrokPool::open(home.path());
        let auth_for = |user: &str| GrokAuth {
            key: format!("{user}-access"),
            user_id: user.to_owned(),
            email: Some(format!("{user}@example.com")),
            refresh_token: Some(format!("{user}-refresh")),
            ..Default::default()
        };
        pool.add_account(&auth_for("block-user-1"), &[])
            .expect("add 1");
        pool.add_account(&auth_for("block-user-2"), &[])
            .expect("add 2");
        let until = Timestamp::now() + SignedDuration::from_hours(1);
        pool.set_refresh_block("block-user-1", until, "rejected")
            .expect("block");
        let slots = SuperGrokPool::open(home.path())
            .load_slots()
            .expect("slots");
        assert_eq!(slots[0].refresh_blocked_until, Some(until));
        assert_eq!(slots[0].refresh_blocked_reason.as_deref(), Some("rejected"));
        assert_eq!(slots[1].refresh_blocked_until, None, "other slot untouched");
        pool.refresh_account("block-user-1", "fresh-access", Some("fresh-refresh"))
            .expect("refresh");
        assert_eq!(
            pool.load_slots().expect("slots")[0].refresh_blocked_until,
            None
        );
        pool.set_refresh_block("block-user-2", until, "network")
            .expect("block 2");
        pool.add_account(&auth_for("block-user-2"), &[])
            .expect("relogin");
        assert_eq!(
            pool.load_slots().expect("slots")[1].refresh_blocked_until,
            None
        );
        assert!(matches!(
            pool.set_refresh_block("nobody", until, "x"),
            Err(PoolError::NoAccounts)
        ));
    }
}

// Fault injection for the same-email replace (#327): a test can make add_account stop right
// after the new slot is written and before the old one is removed, as a crash would.
#[cfg(test)]
thread_local! {
    static CRASH_AFTER_NEW_SLOT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
pub(crate) struct ReplaceCrashGuard;
#[cfg(test)]
impl Drop for ReplaceCrashGuard {
    fn drop(&mut self) {
        CRASH_AFTER_NEW_SLOT.with(|crash| crash.set(false));
    }
}
#[cfg(test)]
pub(crate) fn crash_pool_replace_after_new_slot_for_test() -> ReplaceCrashGuard {
    CRASH_AFTER_NEW_SLOT.with(|crash| crash.set(true));
    ReplaceCrashGuard
}
#[cfg(test)]
fn replace_crash_injected() -> bool {
    CRASH_AFTER_NEW_SLOT.with(|crash| crash.get())
}

/// Auth and pool contracts for the SuperGrok pool (#326, #327). Tests are contracts: do not
/// weaken them. Every test runs on a temp grok home with the file credential store (#315
/// isolation), never the OS keyring or ~/.grok. Fixtures use example.com.
#[cfg(test)]
mod pool_contract_tests {
    use super::*;
    use crate::model::AuthMode;

    fn account(email: &str, user_id: &str, key: &str) -> GrokAuth {
        GrokAuth {
            key: key.into(),
            auth_mode: AuthMode::Oidc,
            user_id: user_id.into(),
            email: Some(email.into()),
            refresh_token: Some(format!("{key}-refresh")),
            ..GrokAuth::test_default()
        }
    }

    fn has_secret(pool: &SuperGrokPool, url: &str) -> bool {
        pool.store.read(url).unwrap().is_some()
    }

    fn credential_file(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("provider_credentials.json")).unwrap_or_default()
    }

    fn set_plan_label_on_disk(pool: &SuperGrokPool, user_id: &str, label: &str) {
        let path = pool.path();
        let raw = std::fs::read_to_string(&path).unwrap();
        let mut file: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let slots = file
            .get_mut("slots")
            .and_then(|v| v.as_array_mut())
            .expect("slots");
        for slot in slots {
            if slot.get("user_id").and_then(|v| v.as_str()) == Some(user_id) {
                slot.as_object_mut()
                    .expect("slot object")
                    .insert("plan_label".into(), serde_json::Value::String(label.into()));
            }
        }
        std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
    }

    fn plan_label_on_disk(pool: &SuperGrokPool, user_id: &str) -> Option<String> {
        let raw = std::fs::read_to_string(pool.path()).unwrap();
        let file: serde_json::Value = serde_json::from_str(&raw).unwrap();
        file.get("slots")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .find(|slot| slot.get("user_id").and_then(|v| v.as_str()) == Some(user_id))
            .and_then(|slot| {
                slot.get("plan_label")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
            })
    }

    /// Configured `plan_label` survives in-place refresh and same-email rewrite.
    #[test]
    fn pool_slot_rewrite_keeps_configured_plan_label() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&account("user1@example.com", "user-1", "tok-1"), &[])
            .unwrap();
        set_plan_label_on_disk(&pool, "user-1", "Cursor Ultra");
        assert_eq!(
            plan_label_on_disk(&pool, "user-1").as_deref(),
            Some("Cursor Ultra")
        );

        pool.add_account(&account("user1@example.com", "user-1", "tok-1b"), &[])
            .unwrap();
        assert_eq!(
            plan_label_on_disk(&pool, "user-1").as_deref(),
            Some("Cursor Ultra"),
            "in-place refresh must keep plan_label"
        );

        pool.add_account(&account("user1@example.com", "user-1b", "tok-1c"), &[])
            .unwrap();
        assert_eq!(
            plan_label_on_disk(&pool, "user-1b").as_deref(),
            Some("Cursor Ultra"),
            "email replacement must copy plan_label"
        );
        assert_eq!(plan_label_on_disk(&pool, "user-1"), None);

        pool.add_account(&account("user2@example.com", "user-2", "tok-2"), &[])
            .unwrap();
        assert_eq!(plan_label_on_disk(&pool, "user-2"), None);
    }

    /// Contract (#326): the pool has no cap. Far more slots than the old cap of 4, and more than
    /// a u8 order could number, are all stored with distinct orders, loaded with their secrets,
    /// and reachable by failover.
    #[test]
    fn pool_accepts_more_slots_than_any_former_cap() {
        const SLOTS: usize = 300;
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        for n in 0..SLOTS {
            pool.add_account(
                &account(
                    &format!("user{n}@example.com"),
                    &format!("user-{n}"),
                    &format!("tok-{n}"),
                ),
                &[],
            )
            .unwrap_or_else(|e| panic!("account {n} must store: {e}"));
        }
        let slots = pool.load_slots().unwrap();
        assert_eq!(slots.len(), SLOTS);
        let orders: std::collections::BTreeSet<String> =
            slots.iter().map(|slot| slot.order.to_string()).collect();
        assert_eq!(orders.len(), SLOTS, "every slot keeps its own order");
        let loaded = pool.load_for_use(&[]).unwrap();
        assert_eq!(loaded.len(), SLOTS);
        for (n, account) in loaded.iter().enumerate() {
            assert_eq!(account.slot.email, format!("user{n}@example.com"));
            assert_eq!(account.key, format!("tok-{n}"));
        }
        let last = format!("user-{}", SLOTS - 1);
        let picked = pool
            .pick_failover(&[], Timestamp::now(), |user_id| {
                if user_id == last {
                    Duration::ZERO
                } else {
                    Duration::from_secs(60)
                }
            })
            .expect("the last slot is reachable");
        assert_eq!(picked.slot.user_id, last);
    }

    /// Contract (#326): adding one more account never fails for want of room, and every stored
    /// account is usable in pooled mode.
    #[test]
    fn pool_has_no_slot_cap() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        for n in 0..40 {
            let stored = pool.add_account(
                &account(
                    &format!("peer{n}@example.com"),
                    &format!("peer-{n}"),
                    &format!("key-{n}"),
                ),
                &[],
            );
            assert!(stored.is_ok(), "account {n} must be accepted: {stored:?}");
        }
        let usable = pooled_mode(dir.path(), &[]).expect("pooled mode is on");
        assert_eq!(usable.len(), 40);
    }

    /// Contract (#327): an account whose email is already in the pool replaces that slot in
    /// place: no duplicate, the old slot's order is kept, and the newest credentials win.
    #[test]
    fn adding_same_email_replaces_old_pool_slot() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let old = pool
            .add_account(&account("a@example.com", "a-old", "a-old-key"), &[])
            .unwrap();
        pool.add_account(&account("b@example.com", "b-id", "b-key"), &[])
            .unwrap();
        pool.add_account(&account("a@example.com", "a-new", "a-new-key"), &[])
            .unwrap();
        let slots = pool.load_slots().unwrap();
        assert_eq!(
            slots.len(),
            2,
            "no duplicate slot for the same email: {slots:?}"
        );
        let a = slots
            .iter()
            .find(|slot| slot.email == "a@example.com")
            .unwrap();
        assert_eq!(a.user_id, "a-new", "the newest account wins");
        assert_eq!(a.order, old.order, "replaced in place");
        let loaded = pool.load_for_use(&[]).unwrap();
        let a = loaded
            .iter()
            .find(|account| account.slot.email == "a@example.com")
            .unwrap();
        assert_eq!(a.key, "a-new-key");
        assert_eq!(a.refresh_token.as_deref(), Some("a-new-key-refresh"));
    }

    /// Contract (#327): replacing a slot removes the old slot's secret items. Nothing of the old
    /// account is left in the credential store.
    #[test]
    fn replaced_pool_slot_leaves_no_orphan_keyring_item() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&account("a@example.com", "a-old", "a-old-key"), &[])
            .unwrap();
        pool.add_account(&account("a@example.com", "a-new", "a-new-key"), &[])
            .unwrap();
        assert!(!has_secret(&pool, &pool_secret_url("a-old")));
        assert!(!has_secret(&pool, &pool_refresh_url("a-old")));
        assert!(has_secret(&pool, &pool_secret_url("a-new")));
        assert!(has_secret(&pool, &pool_refresh_url("a-new")));
        let raw = credential_file(dir.path());
        assert!(
            !raw.contains("a-old"),
            "no orphan item for the old account: {raw}"
        );
    }

    /// Contract (#327): different emails are different identities and each keeps its own slot
    /// and secrets.
    #[test]
    fn different_emails_each_keep_their_own_slot() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        for (email, user_id) in [
            ("a@example.com", "a-id"),
            ("b@example.com", "b-id"),
            ("c@example.com", "c-id"),
        ] {
            pool.add_account(&account(email, user_id, &format!("{user_id}-key")), &[])
                .unwrap();
        }
        let loaded = pool.load_for_use(&[]).unwrap();
        assert_eq!(loaded.len(), 3);
        for account in &loaded {
            assert_eq!(account.key, format!("{}-key", account.slot.user_id));
        }
    }

    /// Contract (#327): emails compare trimmed and case-insensitive, the same rule as the refused
    /// list (email_is_refused). Two spellings of one address are one slot.
    #[test]
    fn email_match_ignores_case_and_surrounding_whitespace() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(
            &account("Operator@Example.com", "op-old", "op-old-key"),
            &[],
        )
        .unwrap();
        pool.add_account(
            &account(" operator@example.com ", "op-new", "op-new-key"),
            &[],
        )
        .unwrap();
        let slots = pool.load_slots().unwrap();
        assert_eq!(slots.len(), 1, "one address, one slot: {slots:?}");
        assert_eq!(slots[0].user_id, "op-new");
        assert!(!has_secret(&pool, &pool_secret_url("op-old")));
    }

    /// Contract (#327): the replace writes the new slot (pool row and secrets) before it removes
    /// the old one. A crash between the two steps leaves at least one working login, never zero.
    #[test]
    fn replace_writes_new_slot_before_removing_old_so_a_crash_leaves_one_login() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&account("a@example.com", "a-old", "a-old-key"), &[])
            .unwrap();
        {
            let _crash = crash_pool_replace_after_new_slot_for_test();
            let crashed = pool.add_account(&account("a@example.com", "a-new", "a-new-key"), &[]);
            assert!(
                crashed.is_err(),
                "the injected crash stops the replace midway"
            );
        }
        let rows = pool.read_file().unwrap().slots;
        assert!(
            rows.iter().any(|slot| slot.user_id == "a-new"),
            "the new row is written first: {rows:?}"
        );
        assert!(has_secret(&pool, &pool_secret_url("a-new")));
        assert!(has_secret(&pool, &pool_refresh_url("a-new")));
        let working = rows
            .iter()
            .filter(|slot| has_secret(&pool, &pool_secret_url(&slot.user_id)))
            .count();
        assert!(working >= 1, "a crash leaves at least one working login");
    }

    /// Contract (#327): a same-email duplicate left by a crash is collapsed on the next load,
    /// keeping the newest row, and the older row's secrets are deleted.
    #[test]
    fn leftover_duplicate_after_crash_is_collapsed_to_newest_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(&account("a@example.com", "a-old", "a-old-key"), &[])
            .unwrap();
        pool.add_account(&account("b@example.com", "b-id", "b-key"), &[])
            .unwrap();
        // The state a crash between "write new" and "remove old" leaves: both rows, both secrets.
        let mut file = pool.read_file().unwrap();
        let mut newer = file.slots[0].clone();
        newer.user_id = "a-new".into();
        newer.email = "A@example.com".into();
        file.slots.push(newer);
        pool.write_file(&file).unwrap();
        pool.write_secrets("a-new", "a-new-key", Some("a-new-key-refresh"))
            .unwrap();
        let slots = SuperGrokPool::open(dir.path()).load_slots().unwrap();
        assert_eq!(slots.len(), 2, "the duplicate collapses: {slots:?}");
        assert!(slots.iter().any(|slot| slot.user_id == "a-new"));
        assert!(!slots.iter().any(|slot| slot.user_id == "a-old"));
        let on_disk = pool.read_file().unwrap().slots;
        assert_eq!(on_disk.len(), 2, "the collapse is written to disk");
        assert!(!has_secret(&pool, &pool_secret_url("a-old")));
        assert!(!has_secret(&pool, &pool_refresh_url("a-old")));
        let loaded = pool.load_for_use(&[]).unwrap();
        let a = loaded.iter().find(|a| a.slot.user_id == "a-new").unwrap();
        assert_eq!(a.key, "a-new-key");
    }

    /// Contract (#327, main session): re-login with the same email overwrites the same auth.json
    /// slot and the same credential items in place. No extra slot, no orphan item.
    #[tokio::test]
    async fn main_session_relogin_with_same_email_replaces_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = crate::AuthManager::new(dir.path(), crate::GrokComConfig::default());
        mgr.save_without_enrichment(account("main@example.com", "main-id", "main-old-key"))
            .await
            .unwrap();
        let before: Vec<String> = crate::read_auth_json(&dir.path().join("auth.json"))
            .unwrap()
            .keys()
            .cloned()
            .collect();
        mgr.save_without_enrichment(account("main@example.com", "main-id", "main-new-key"))
            .await
            .unwrap();
        let after = crate::read_auth_json(&dir.path().join("auth.json")).unwrap();
        assert_eq!(
            after.keys().cloned().collect::<Vec<_>>(),
            before,
            "same slots"
        );
        assert!(after.values().all(|auth| auth.key == "main-new-key"));
        let raw = credential_file(dir.path());
        assert!(
            !raw.contains("main-old-key"),
            "the old secret is overwritten"
        );
        assert_eq!(
            mgr.current().map(|a| a.key),
            Some("main-new-key".to_string())
        );
    }
}

// ---------------------------------------------------------------------------
// Proactive pool refresh (#328) and turn rotation (#322).
// ---------------------------------------------------------------------------
/// Fraction of an access token's lifetime after which a pool slot is refreshed (#328).
/// Hunter's rule (Dec 17, 2026): about 80%, not 300 s before expiry, so a failed refresh
/// still has about a fifth of the lifetime (about 72 min of a 6 h token) to retry.
pub const POOL_REFRESH_AT_FRACTION: f64 = 0.8;
/// Per-slot jitter: a slot refreshes up to this fraction of its lifetime before the 80% point,
/// so slots never all refresh at once.
const POOL_REFRESH_JITTER_FRACTION: f64 = 0.05;
/// Wait after a failed refresh when the server gave no Retry-After.
const POOL_REFRESH_FAILED_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// A rejected refresh token stays blocked this long; only a new sign-in fixes it, and
/// re-adding the account clears the block.
const POOL_REFRESH_REJECTED_BLOCK: Duration = Duration::from_secs(6 * 60 * 60);
/// What a pool slot refresh against the identity provider returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolRefreshResult {
    Refreshed {
        key: String,
        refresh_token: Option<String>,
    },
    /// The refresh token was rejected (invalid_grant). Only a new sign-in fixes it.
    Rejected,
    /// Any other failure. retry_after carries a server Retry-After when given; reason is a short
    /// name for logs and backoff (never a secret).
    Failed {
        retry_after: Option<Duration>,
        reason: Option<&'static str>,
    },
}
/// Calls the identity provider for one pool slot.
#[async_trait::async_trait]
pub trait PoolSlotRefresher: Send + Sync {
    async fn refresh(&self, slot: &PoolSlot, refresh_token: Option<&str>) -> PoolRefreshResult;
}
/// What one proactive pass did for one slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotRefreshOutcome {
    /// Not yet at its refresh point (or its token carries no iat/exp to schedule by).
    NotDue,
    Refreshed,
    /// Another process refreshed it while this one waited; its result is used.
    AdoptedSibling,
    /// Another process holds the auth file lock; it is refreshing.
    LockBusy,
    /// Inside the backoff after a failed refresh.
    BackedOff,
    /// The refresh failed; the slot stays usable until its token expires and is retried.
    FailedStillValid,
    /// The refresh token was rejected; the slot needs a new sign-in.
    Dead,
}
/// Issue and expiry time from a pool access token's claims (iat, exp). Local decode only, no
/// signature check; used only to schedule the refresh.
pub fn pool_token_lifetime(token: &str) -> Option<(Timestamp, Timestamp)> {
    let claims = PoolSignIn::decode_claims(token)?;
    let issued = Timestamp::from_second(claims.get("iat")?.as_i64()?).ok()?;
    let expires = Timestamp::from_second(claims.get("exp")?.as_i64()?).ok()?;
    (expires > issued).then_some((issued, expires))
}
/// Stable value in [0, 1) per slot, so each slot keeps its own jitter across processes.
fn slot_jitter_unit(user_id: &str) -> f64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in user_id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash % 10_000) as f64 / 10_000.0
}
/// When a slot is due for its proactive refresh: about 80% of its lifetime, minus per-slot
/// jitter of up to 5% of the lifetime (#328).
pub fn pool_slot_refresh_due_at(user_id: &str, issued: Timestamp, expires: Timestamp) -> Timestamp {
    let lifetime = (expires - issued).as_secs_f64();
    let fraction =
        POOL_REFRESH_AT_FRACTION - POOL_REFRESH_JITTER_FRACTION * slot_jitter_unit(user_id);
    issued + SignedDuration::from_secs_f64(lifetime * fraction)
}
/// When the rejected block on `slot` was stored. `refresh_blocked_until` minus
/// [`POOL_REFRESH_REJECTED_BLOCK`]. None when the slot is not rejected or has
/// no until time.
fn rejected_block_started_at(slot: &PoolSlot) -> Option<Timestamp> {
    if slot.refresh_blocked_reason.as_deref() != Some("rejected") {
        return None;
    }
    let until = slot.refresh_blocked_until?;
    Some(until - SignedDuration::from_secs(POOL_REFRESH_REJECTED_BLOCK.as_secs() as i64))
}

/// A slot whose refresh token was rejected; it needs a new sign-in.
/// Callers that can see stored secrets must clear a stale rejected block first
/// when the stored access token was issued after the block was set.
pub fn slot_is_dead(slot: &PoolSlot) -> bool {
    slot.refresh_blocked_reason.as_deref() == Some("rejected")
}
impl SuperGrokPool {
    /// Drop a rejected block when the stored access token was issued after the
    /// block was set. Block start is `refresh_blocked_until` minus
    /// [`POOL_REFRESH_REJECTED_BLOCK`]. Returns the slot as stored after any
    /// clear. `slot_is_dead` still takes only the slot.
    pub fn clear_stale_rejected_block(&self, slot: &PoolSlot) -> Result<PoolSlot, PoolError> {
        let Some(start) = rejected_block_started_at(slot) else {
            return Ok(slot.clone());
        };
        let (key, _) = self.read_secrets(&slot.user_id)?;
        let Some((issued, _)) = pool_token_lifetime(&key) else {
            return Ok(slot.clone());
        };
        if issued <= start {
            return Ok(slot.clone());
        }
        self.clear_refresh_block(&slot.user_id)?;
        let mut cleared = slot.clone();
        cleared.refresh_blocked_until = None;
        cleared.refresh_blocked_reason = None;
        Ok(cleared)
    }

    /// Refresh every slot that is due, whether or not a session uses it (#328). Each slot is
    /// refreshed under the auth file lock, so one process makes the request and the others
    /// adopt what it persisted.
    pub async fn refresh_due_slots(
        &self,
        now: Timestamp,
        refresher: &dyn PoolSlotRefresher,
    ) -> Result<Vec<(String, SlotRefreshOutcome)>, PoolError> {
        self.refresh_slots(now, refresher, true).await
    }

    /// Refresh every live slot token (not Dead, not BackedOff), even when the
    /// access token is not yet at its 80% due point. The limits leader hourly
    /// pass uses this. Dead and BackedOff stay skipped. Principal fields on
    /// the slot are not rewritten.
    pub async fn refresh_live_slots(
        &self,
        now: Timestamp,
        refresher: &dyn PoolSlotRefresher,
    ) -> Result<Vec<(String, SlotRefreshOutcome)>, PoolError> {
        self.refresh_slots(now, refresher, false).await
    }

    async fn refresh_slots(
        &self,
        now: Timestamp,
        refresher: &dyn PoolSlotRefresher,
        only_if_due: bool,
    ) -> Result<Vec<(String, SlotRefreshOutcome)>, PoolError> {
        let mut outcomes = Vec::new();
        for slot in self.load_slots()? {
            let outcome = self
                .refresh_one_slot(&slot.user_id, now, refresher, only_if_due)
                .await?;
            outcomes.push((slot.user_id, outcome));
        }
        Ok(outcomes)
    }

    async fn refresh_one_slot(
        &self,
        user_id: &str,
        now: Timestamp,
        refresher: &dyn PoolSlotRefresher,
        only_if_due: bool,
    ) -> Result<SlotRefreshOutcome, PoolError> {
        let Some(slot) = self
            .load_slots()?
            .into_iter()
            .find(|s| s.user_id == user_id)
        else {
            return Ok(SlotRefreshOutcome::NotDue);
        };
        let slot = self.clear_stale_rejected_block(&slot)?;
        if slot_is_dead(&slot) {
            return Ok(SlotRefreshOutcome::Dead);
        }
        if slot.refresh_blocked_until.is_some_and(|until| until > now) {
            return Ok(SlotRefreshOutcome::BackedOff);
        }
        let (key, _) = self.read_secrets(user_id)?;
        let lifetime = pool_token_lifetime(&key);
        if only_if_due {
            let Some((issued, expires)) = lifetime else {
                return Ok(SlotRefreshOutcome::NotDue);
            };
            if now < pool_slot_refresh_due_at(user_id, issued, expires) {
                return Ok(SlotRefreshOutcome::NotDue);
            }
        }
        let Some(_lock) =
            crate::manager::lock::try_lock_auth_file_nonblocking(&self.auth_json_path())
        else {
            return Ok(SlotRefreshOutcome::LockBusy);
        };
        // Re-read stored secrets immediately before the exchange: a sibling or a
        // new sign-in may have written tokens while this process waited.
        let (exchange_key, exchange_rt) = self.read_secrets(user_id)?;
        if exchange_key != key {
            return Ok(SlotRefreshOutcome::AdoptedSibling);
        }
        match refresher.refresh(&slot, exchange_rt.as_deref()).await {
            PoolRefreshResult::Refreshed { key, refresh_token } => {
                // The new refresh token is written before the access token that uses it.
                self.refresh_account(user_id, &key, refresh_token.as_deref())?;
                xai_grok_telemetry::unified_log::info(
                    "pool slot refreshed before expiry",
                    None,
                    Some(serde_json::json!({ "order": slot.order })),
                );
                Ok(SlotRefreshOutcome::Refreshed)
            }
            PoolRefreshResult::Rejected => {
                let (after_key, after_rt) = self.read_secrets(user_id)?;
                if after_key != exchange_key || after_rt != exchange_rt {
                    // Newer stored tokens (a sign-in during this exchange). Keep them.
                    return Ok(SlotRefreshOutcome::AdoptedSibling);
                }
                let until =
                    now + SignedDuration::from_secs(POOL_REFRESH_REJECTED_BLOCK.as_secs() as i64);
                self.set_refresh_block(user_id, until, "rejected")?;
                xai_grok_telemetry::unified_log::warn(
                    "pool slot refresh token rejected; slot needs a new sign-in",
                    None,
                    Some(serde_json::json!({ "order": slot.order })),
                );
                Ok(SlotRefreshOutcome::Dead)
            }
            PoolRefreshResult::Failed { retry_after, .. } => {
                let jitter = Duration::from_secs((slot_jitter_unit(user_id) * 60.0) as u64);
                let wait = retry_after.unwrap_or(POOL_REFRESH_FAILED_BACKOFF + jitter);
                let until = now + SignedDuration::from_secs(wait.as_secs() as i64);
                self.set_refresh_block(user_id, until, "failed")?;
                let expires_at = lifetime
                    .map(|(_, expires)| expires.to_string())
                    .unwrap_or_else(|| "unknown".into());
                xai_grok_telemetry::unified_log::warn(
                    "pool slot refresh failed; token still valid, retrying",
                    None,
                    Some(serde_json::json!({
                        "order": slot.order,
                        "expires_at": expires_at,
                        "retry_after_secs": wait.as_secs(),
                    })),
                );
                Ok(SlotRefreshOutcome::FailedStillValid)
            }
        }
    }

    /// Healthy slots (not dead, not rate-limited, not refused) in the order the next turn tries
    /// them (#322). When the limits snapshot knows every healthy slot's usage, the slot with the
    /// most remaining limit comes first; otherwise, and among ties, turns go round-robin,
    /// starting after the slot the last turn started on. Failover walks the rest in order.
    pub fn rotation_order(
        &self,
        refused: &[String],
        now: Timestamp,
        remaining: impl Fn(&str) -> Duration,
        used_pct: &std::collections::HashMap<String, f64>,
    ) -> Result<Vec<LoadedPoolAccount>, PoolError> {
        let last_turn = self.read_file()?.last_turn_order;
        let mut healthy: Vec<LoadedPoolAccount> = self
            .load_for_use(refused)?
            .into_iter()
            .filter(|a| !slot_is_dead(&a.slot) && !Self::slot_is_limited(&a.slot, now, &remaining))
            .collect();
        if let Some(last) = last_turn {
            let start = healthy
                .iter()
                .position(|a| a.slot.order > last)
                .unwrap_or(0);
            healthy.rotate_left(start);
        }
        if !healthy.is_empty()
            && healthy
                .iter()
                .all(|a| used_pct.contains_key(&a.slot.user_id))
        {
            healthy.sort_by(|a, b| {
                used_pct[&a.slot.user_id]
                    .partial_cmp(&used_pct[&b.slot.user_id])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
        Ok(healthy)
    }

    /// Record that a turn started on used_user_id, so the next turn starts on the next slot.
    pub fn advance_rotation(&self, used_user_id: &str) -> Result<(), PoolError> {
        let mut file = self.read_file()?;
        if let Some(order) = file
            .slots
            .iter()
            .find(|s| s.user_id == used_user_id)
            .map(|s| s.order)
        {
            file.last_turn_order = Some(order);
            self.write_file(&file)?;
        }
        Ok(())
    }
}

impl SuperGrokPool {
    /// Start a new pooled turn (#322): move the turn start to the slot after the one the last
    /// turn started on, wrapping. Call once per turn, before the turn's config is built.
    pub fn begin_turn(&self) -> Result<(), PoolError> {
        let mut file = self.read_file()?;
        let mut orders: Vec<u32> = file.slots.iter().map(|slot| slot.order).collect();
        orders.sort_unstable();
        let Some(&first) = orders.first() else {
            return Ok(());
        };
        let next = match file.turn_start_order {
            Some(current) => orders
                .iter()
                .copied()
                .find(|order| *order > current)
                .unwrap_or(first),
            None => first,
        };
        file.turn_start_order = Some(next);
        self.write_file(&file)
    }

    /// Rotate accounts (in pool order) so the first is the slot the current turn starts on.
    /// With no turn begun the order is unchanged.
    pub fn rotate_to_turn_start(&self, accounts: &mut [LoadedPoolAccount]) {
        let Ok(file) = self.read_file() else {
            return;
        };
        if let Some(start) = file.turn_start_order {
            let at = accounts
                .iter()
                .position(|a| a.slot.order >= start)
                .unwrap_or(0);
            accounts.rotate_left(at);
        }
    }
}

/// Auth and pool contracts for proactive pool refresh (#328), rotation (#322) and the
/// login/pool split. Mock clock (now is a parameter), mock identity provider, temp dirs and
/// the file credential store only. Fixtures use example.com.
#[cfg(test)]
mod pool_refresh_and_rotation_contract_tests {
    use super::*;
    use crate::flow::{add_current_login_to_pool, save_completed_login_as_pool};
    use crate::model::{AuthMode, AuthStore, upsert_supergrok_session};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const LIFETIME_SECS: i64 = 6 * 3600;

    fn jwt(issued: Timestamp, expires: Timestamp, nonce: &str) -> String {
        use base64::Engine;
        let b64 = |v: serde_json::Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
        };
        format!(
            "{}.{}.sig-{nonce}",
            b64(serde_json::json!({"alg": "none"})),
            b64(
                serde_json::json!({"iat": issued.as_second(), "exp": expires.as_second(), "n": nonce})
            )
        )
    }

    fn seed(pool: &SuperGrokPool, n: usize, issued: Timestamp) {
        for i in 0..n {
            let key = jwt(
                issued,
                issued + SignedDuration::from_secs(LIFETIME_SECS),
                &format!("s{i}-0"),
            );
            pool.add_account(
                &GrokAuth {
                    key,
                    auth_mode: AuthMode::Oidc,
                    user_id: format!("slot-{i}"),
                    email: Some(format!("slot{i}@example.com")),
                    refresh_token: Some(format!("rt-{i}-0")),
                    ..GrokAuth::test_default()
                },
                &[],
            )
            .unwrap();
        }
    }

    /// Mock identity provider: counts requests per slot, mints tokens on the mock clock.
    struct MockIdp {
        now: Mutex<Timestamp>,
        calls: Mutex<HashMap<String, usize>>,
        total: AtomicUsize,
        reject: Vec<String>,
        fail: Vec<String>,
        delay: Duration,
        received: Mutex<Vec<(String, Option<String>)>>,
    }
    impl MockIdp {
        fn new(now: Timestamp) -> Self {
            Self {
                now: Mutex::new(now),
                calls: Mutex::default(),
                total: AtomicUsize::new(0),
                reject: vec![],
                fail: vec![],
                delay: Duration::ZERO,
                received: Mutex::default(),
            }
        }
        fn set_now(&self, now: Timestamp) {
            *self.now.lock().unwrap() = now;
        }
        fn calls(&self, user_id: &str) -> usize {
            self.calls
                .lock()
                .unwrap()
                .get(user_id)
                .copied()
                .unwrap_or(0)
        }
    }
    #[async_trait::async_trait]
    impl PoolSlotRefresher for MockIdp {
        async fn refresh(&self, slot: &PoolSlot, refresh_token: Option<&str>) -> PoolRefreshResult {
            self.total.fetch_add(1, Ordering::SeqCst);
            self.received
                .lock()
                .unwrap()
                .push((slot.user_id.clone(), refresh_token.map(str::to_owned)));
            let n = {
                let mut calls = self.calls.lock().unwrap();
                let n = calls.entry(slot.user_id.clone()).or_default();
                *n += 1;
                *n
            };
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            if self.reject.contains(&slot.user_id) {
                return PoolRefreshResult::Rejected;
            }
            if self.fail.contains(&slot.user_id) {
                return PoolRefreshResult::Failed {
                    retry_after: None,
                    reason: None,
                };
            }
            assert!(
                refresh_token.is_some(),
                "a refresh always sends the slot's own refresh token"
            );
            let now = *self.now.lock().unwrap();
            PoolRefreshResult::Refreshed {
                key: jwt(
                    now,
                    now + SignedDuration::from_secs(LIFETIME_SECS),
                    &format!("{}-{n}", slot.user_id),
                ),
                refresh_token: Some(format!("rt-{}-{n}", slot.user_id)),
            }
        }
    }

    fn stored_expiry(pool: &SuperGrokPool, user_id: &str) -> Timestamp {
        let (key, _) = pool.read_secrets(user_id).unwrap();
        pool_token_lifetime(&key)
            .expect("pool token has iat and exp")
            .1
    }

    /// Contract (#328): driven every 5 minutes on a mock clock for two token lifetimes, every
    /// slot is refreshed before its access token expires, at about 80% of its lifetime.
    #[tokio::test]
    async fn every_pool_slot_is_refreshed_before_its_access_token_expires() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let t0 = Timestamp::now();
        seed(&pool, 4, t0);
        let idp = MockIdp::new(t0);
        let mut now = t0;
        while now < t0 + SignedDuration::from_secs(2 * LIFETIME_SECS) {
            idp.set_now(now);
            pool.refresh_due_slots(now, &idp).await.unwrap();
            for i in 0..4 {
                let user = format!("slot-{i}");
                assert!(stored_expiry(&pool, &user) > now, "{user} expired at {now}");
            }
            now += SignedDuration::from_secs(300);
        }
        for i in 0..4 {
            assert!(
                idp.calls(&format!("slot-{i}")) >= 2,
                "each slot refreshed every lifetime"
            );
        }
    }

    /// Contract (#328): a slot no session uses is still refreshed when due.
    #[tokio::test]
    async fn idle_pool_slot_is_refreshed_without_any_session_using_it() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let t0 = Timestamp::now();
        seed(&pool, 1, t0);
        let idp = MockIdp::new(t0);
        let due = t0 + SignedDuration::from_secs(LIFETIME_SECS * 85 / 100);
        idp.set_now(due);
        let outcomes = pool.refresh_due_slots(due, &idp).await.unwrap();
        assert_eq!(
            outcomes,
            vec![("slot-0".to_string(), SlotRefreshOutcome::Refreshed)]
        );
        assert!(stored_expiry(&pool, "slot-0") > t0 + SignedDuration::from_secs(LIFETIME_SECS));
    }

    /// Contract (#328): the refresh point is about 80% of the lifetime, with per-slot jitter,
    /// never past it and never earlier than 70%.
    #[test]
    fn refresh_is_due_at_about_80_percent_of_lifetime_with_jitter() {
        let t0 = Timestamp::now();
        let exp = t0 + SignedDuration::from_secs(LIFETIME_SECS);
        let dues: Vec<Timestamp> = (0..16)
            .map(|i| pool_slot_refresh_due_at(&format!("slot-{i}"), t0, exp))
            .collect();
        for due in &dues {
            let frac = (*due - t0).as_secs_f64() / LIFETIME_SECS as f64;
            assert!(
                (0.70..=POOL_REFRESH_AT_FRACTION).contains(&frac),
                "due at {frac}"
            );
        }
        let distinct: std::collections::BTreeSet<i64> =
            dues.iter().map(|d| d.as_second()).collect();
        assert!(
            distinct.len() > 8,
            "slots are staggered, not refreshed at once"
        );
    }

    /// Contract (#328): two processes racing on one due slot make one identity provider
    /// request; the other adopts the persisted result.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_one_process_refreshes_a_slot_and_siblings_adopt_it() {
        let dir = tempfile::tempdir().unwrap();
        let t0 = Timestamp::now();
        seed(&SuperGrokPool::open(dir.path()), 1, t0);
        let due = t0 + SignedDuration::from_secs(LIFETIME_SECS * 85 / 100);
        let mut idp = MockIdp::new(due);
        idp.delay = Duration::from_millis(300);
        let idp = std::sync::Arc::new(idp);
        let (a, b) = (
            SuperGrokPool::open(dir.path()),
            SuperGrokPool::open(dir.path()),
        );
        let (ia, ib) = (idp.clone(), idp.clone());
        let ta = tokio::spawn(async move { a.refresh_due_slots(due, ia.as_ref()).await.unwrap() });
        let tb = tokio::spawn(async move { b.refresh_due_slots(due, ib.as_ref()).await.unwrap() });
        let (ra, rb) = (ta.await.unwrap(), tb.await.unwrap());
        assert_eq!(
            idp.total.load(Ordering::SeqCst),
            1,
            "one request for one slot: {ra:?} {rb:?}"
        );
        let again = SuperGrokPool::open(dir.path())
            .refresh_due_slots(due, idp.as_ref())
            .await
            .unwrap();
        assert_eq!(
            again[0].1,
            SlotRefreshOutcome::NotDue,
            "the sibling sees the fresh token"
        );
        assert_eq!(idp.total.load(Ordering::SeqCst), 1);
    }

    /// Contract (#328): a failed refresh backs off, keeps the slot usable until its token
    /// expires, and retries after the backoff.
    #[tokio::test]
    async fn failed_refresh_backs_off_and_keeps_slot_until_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let t0 = Timestamp::now();
        seed(&pool, 1, t0);
        let mut idp = MockIdp::new(t0);
        idp.fail = vec!["slot-0".into()];
        let due = t0 + SignedDuration::from_secs(LIFETIME_SECS * 85 / 100);
        let first = pool.refresh_due_slots(due, &idp).await.unwrap();
        assert_eq!(first[0].1, SlotRefreshOutcome::FailedStillValid);
        let soon = pool
            .refresh_due_slots(due + SignedDuration::from_secs(1), &idp)
            .await
            .unwrap();
        assert_eq!(soon[0].1, SlotRefreshOutcome::BackedOff);
        assert_eq!(idp.calls("slot-0"), 1, "no retry inside the backoff");
        assert_eq!(
            pool.load_for_use(&[]).unwrap().len(),
            1,
            "the slot stays usable"
        );
        assert!(!slot_is_dead(&pool.load_slots().unwrap()[0]));
        let later = due + SignedDuration::from_secs(20 * 60);
        pool.refresh_due_slots(later, &idp).await.unwrap();
        assert_eq!(idp.calls("slot-0"), 2, "retried after the backoff");
    }

    /// Contract (#328): a failed refresh leaves a visible warning on the slot's status while the
    /// token is still valid (the status the limits and accounts views read), not a silent retry.
    #[tokio::test]
    async fn failed_refresh_warns_while_token_still_valid() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let t0 = Timestamp::now();
        seed(&pool, 1, t0);
        let mut idp = MockIdp::new(t0);
        idp.fail = vec!["slot-0".into()];
        let due = t0 + SignedDuration::from_secs(LIFETIME_SECS * 85 / 100);
        pool.refresh_due_slots(due, &idp).await.unwrap();
        let slot = &pool.load_slots().unwrap()[0];
        assert_eq!(slot.refresh_blocked_reason.as_deref(), Some("failed"));
        assert!(slot.refresh_blocked_until.is_some_and(|until| until > due));
        assert!(
            stored_expiry(&pool, "slot-0") > due,
            "the warning comes while the token is valid"
        );
    }

    /// Contract (#328): a rejected refresh token (invalid_grant) marks only that slot dead.
    #[tokio::test]
    async fn rejected_refresh_token_marks_only_that_slot_dead() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let t0 = Timestamp::now();
        seed(&pool, 3, t0);
        let due = t0 + SignedDuration::from_secs(LIFETIME_SECS * 85 / 100);
        let mut idp = MockIdp::new(due);
        idp.reject = vec!["slot-1".into()];
        let outcomes: HashMap<String, SlotRefreshOutcome> = pool
            .refresh_due_slots(due, &idp)
            .await
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(outcomes["slot-1"], SlotRefreshOutcome::Dead);
        assert_eq!(outcomes["slot-0"], SlotRefreshOutcome::Refreshed);
        assert_eq!(outcomes["slot-2"], SlotRefreshOutcome::Refreshed);
        let slots = pool.load_slots().unwrap();
        let dead: Vec<&str> = slots
            .iter()
            .filter(|s| slot_is_dead(s))
            .map(|s| s.user_id.as_str())
            .collect();
        assert_eq!(dead, vec!["slot-1"]);
        let order = pool
            .rotation_order(&[], due, |_| Duration::ZERO, &HashMap::new())
            .unwrap();
        assert!(
            order.iter().all(|a| a.slot.user_id != "slot-1"),
            "a dead slot is skipped"
        );
    }

    fn sign_in_auth(email: &str, user_id: &str, issued: Timestamp, nonce: &str) -> GrokAuth {
        GrokAuth {
            key: jwt(
                issued,
                issued + SignedDuration::from_secs(LIFETIME_SECS),
                nonce,
            ),
            auth_mode: AuthMode::Oidc,
            user_id: user_id.to_owned(),
            email: Some(email.to_owned()),
            refresh_token: Some(format!("rt-{nonce}")),
            ..GrokAuth::test_default()
        }
    }

    fn slot_named(pool: &SuperGrokPool, user_id: &str) -> PoolSlot {
        pool.load_slots()
            .unwrap()
            .into_iter()
            .find(|slot| slot.user_id == user_id)
            .expect("slot is stored")
    }

    fn write_single_login(home: &std::path::Path, auth: &GrokAuth) {
        let mut map = AuthStore::new();
        upsert_supergrok_session(&mut map, "https://auth.x.ai", auth.clone());
        std::fs::write(
            home.join("auth.json"),
            serde_json::to_string_pretty(&map).expect("serialize auth.json"),
        )
        .expect("seed auth.json");
    }

    /// A rejected slot that is signed in again is not dead. `login --pool`,
    /// `pool add-current-login`, and `add_account` each clear the block. A
    /// Rejected reply that used an older refresh token must not store
    /// `rejected` after those newer tokens are stored.
    #[tokio::test]
    async fn pool_slot_rejected_then_signed_in_again_is_not_dead_and_late_rejection_does_not_block_it()
     {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let pool = SuperGrokPool::open(home);
        let t0 = Timestamp::now();
        seed(&pool, 1, t0);
        let due = t0 + SignedDuration::from_secs(LIFETIME_SECS * 85 / 100);
        let mut idp = MockIdp::new(due);
        idp.reject = vec!["slot-0".into()];
        pool.refresh_due_slots(due, &idp).await.unwrap();
        assert!(
            slot_is_dead(&slot_named(&pool, "slot-0")),
            "the first rejection marks the slot dead"
        );

        pool.add_account(
            &sign_in_auth("slot0@example.com", "slot-0", due, "add-account"),
            &[],
        )
        .unwrap();
        assert!(
            !slot_is_dead(&slot_named(&pool, "slot-0")),
            "add_account must clear the rejected block"
        );

        pool.set_refresh_block(
            "slot-0",
            due + SignedDuration::from_secs(POOL_REFRESH_REJECTED_BLOCK.as_secs() as i64),
            "rejected",
        )
        .unwrap();
        save_completed_login_as_pool(
            home,
            &sign_in_auth("slot0@example.com", "slot-0", due, "login-pool"),
            &[],
        )
        .unwrap();
        assert!(
            !slot_is_dead(&slot_named(&pool, "slot-0")),
            "login --pool must clear the rejected block for the same account"
        );

        pool.set_refresh_block(
            "slot-0",
            due + SignedDuration::from_secs(POOL_REFRESH_REJECTED_BLOCK.as_secs() as i64),
            "rejected",
        )
        .unwrap();
        let copied = sign_in_auth("slot0@example.com", "slot-0", due, "add-current");
        write_single_login(home, &copied);
        add_current_login_to_pool(home, &[]).unwrap();
        assert!(
            !slot_is_dead(&slot_named(&pool, "slot-0")),
            "pool add-current-login must clear the rejected block for the same account"
        );
        assert_eq!(
            pool.read_secrets("slot-0").unwrap().1.as_deref(),
            Some("rt-add-current")
        );

        // Tokens that are still due, so the pass starts an exchange of this
        // refresh token; the sign-in during the delay replaces it.
        pool.add_account(
            &sign_in_auth("slot0@example.com", "slot-0", t0, "due-again"),
            &[],
        )
        .unwrap();

        let mut late = MockIdp::new(due);
        late.reject = vec!["slot-0".into()];
        late.delay = Duration::from_millis(400);
        let late = std::sync::Arc::new(late);
        let racing = SuperGrokPool::open(home);
        let racing_idp = late.clone();
        let handle = tokio::spawn(async move {
            racing
                .refresh_due_slots(due, racing_idp.as_ref())
                .await
                .unwrap()
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let signed_in_again = sign_in_auth(
            "slot0@example.com",
            "slot-0",
            due + SignedDuration::from_secs(1),
            "after-late",
        );
        pool.add_account(&signed_in_again, &[]).unwrap();
        let outcomes = handle.await.unwrap();
        assert_eq!(
            pool.read_secrets("slot-0").unwrap().1.as_deref(),
            Some("rt-after-late"),
            "newer stored tokens stay after a late Rejected reply"
        );
        assert!(
            !slot_is_dead(&slot_named(&pool, "slot-0")),
            "a late Rejected reply must not mark the signed-in slot dead"
        );
        assert!(
            slot_named(&pool, "slot-0").refresh_blocked_reason.is_none(),
            "a late Rejected reply must not store a rejected block after a new sign-in"
        );
        assert_ne!(
            outcomes[0].1,
            SlotRefreshOutcome::Dead,
            "the pass must not report Dead after the stored refresh token changed: {outcomes:?}"
        );
    }

    /// Fake refresher for the limits-leader proactive pass: every due slot that
    /// a session is not using is refreshed with the refresh token stored at
    /// exchange time, including a slot whose rejected block is older than its
    /// stored access token.
    struct RecordingRefresher {
        now: Timestamp,
        received: Mutex<Vec<(String, Option<String>)>>,
    }
    #[async_trait::async_trait]
    impl PoolSlotRefresher for RecordingRefresher {
        async fn refresh(&self, slot: &PoolSlot, refresh_token: Option<&str>) -> PoolRefreshResult {
            self.received
                .lock()
                .unwrap()
                .push((slot.user_id.clone(), refresh_token.map(str::to_owned)));
            PoolRefreshResult::Refreshed {
                key: jwt(
                    self.now,
                    self.now + SignedDuration::from_secs(LIFETIME_SECS),
                    &format!("{}-out", slot.user_id),
                ),
                refresh_token: Some(format!("rt-{}-out", slot.user_id)),
            }
        }
    }

    #[tokio::test]
    async fn limits_leader_proactive_pass_refreshes_every_non_live_due_slot_with_fresh_stored_token()
     {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let t0 = Timestamp::now();
        seed(&pool, 3, t0);
        let issued = t0 + SignedDuration::from_secs(1);
        for i in 1..=2 {
            let user = format!("slot-{i}");
            pool.refresh_account(
                &user,
                &jwt(
                    issued,
                    issued + SignedDuration::from_secs(LIFETIME_SECS),
                    &format!("s{i}-fresh"),
                ),
                Some(&format!("rt-{i}-fresh")),
            )
            .unwrap();
            pool.set_refresh_block(
                &user,
                t0 + SignedDuration::from_secs(POOL_REFRESH_REJECTED_BLOCK.as_secs() as i64),
                "rejected",
            )
            .unwrap();
            assert!(
                slot_is_dead(&slot_named(&pool, &user)),
                "{user} still has a rejected block so slot_is_dead is true until the pass"
            );
        }
        let due = issued + SignedDuration::from_secs(LIFETIME_SECS * 85 / 100);
        let refresher = RecordingRefresher {
            now: due,
            received: Mutex::default(),
        };
        let outcomes: HashMap<String, SlotRefreshOutcome> = pool
            .refresh_due_slots(due, &refresher)
            .await
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(
            outcomes["slot-0"],
            SlotRefreshOutcome::Refreshed,
            "the live due slot is still refreshed"
        );
        assert_eq!(
            outcomes["slot-1"],
            SlotRefreshOutcome::Refreshed,
            "a non-live due slot with a newer stored token is refreshed, not skipped as Dead"
        );
        assert_eq!(
            outcomes["slot-2"],
            SlotRefreshOutcome::Refreshed,
            "every non-live due slot is refreshed"
        );
        let received = refresher.received.lock().unwrap().clone();
        assert!(
            received
                .iter()
                .any(|(user, token)| user == "slot-1" && token.as_deref() == Some("rt-1-fresh")),
            "slot-1 must exchange the stored refresh token, got {received:?}"
        );
        assert!(
            received
                .iter()
                .any(|(user, token)| user == "slot-2" && token.as_deref() == Some("rt-2-fresh")),
            "slot-2 must exchange the stored refresh token, got {received:?}"
        );
        assert!(!slot_is_dead(&slot_named(&pool, "slot-1")));
        assert!(!slot_is_dead(&slot_named(&pool, "slot-2")));
    }

    fn first_picks(pool: &SuperGrokPool, turns: usize, now: Timestamp) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for _ in 0..turns {
            let order = pool
                .rotation_order(&[], now, |_| Duration::ZERO, &HashMap::new())
                .unwrap();
            let first = order[0].slot.user_id.clone();
            pool.advance_rotation(&first).unwrap();
            *counts.entry(first).or_insert(0) += 1;
        }
        counts
    }

    /// Contract (#322): consecutive turns start on consecutive slots, not always on slot 1.
    #[test]
    fn turns_rotate_across_pool_slots_instead_of_starting_on_slot_one() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let now = Timestamp::now();
        seed(&pool, 4, now);
        let mut starts = Vec::new();
        for _ in 0..4 {
            let first = pool
                .rotation_order(&[], now, |_| Duration::ZERO, &HashMap::new())
                .unwrap()[0]
                .slot
                .user_id
                .clone();
            pool.advance_rotation(&first).unwrap();
            starts.push(first);
        }
        assert_eq!(starts, vec!["slot-0", "slot-1", "slot-2", "slot-3"]);
    }

    /// Contract (#322): over many turns each healthy slot starts the same number of turns.
    #[test]
    fn usage_is_spread_evenly_across_healthy_slots() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let now = Timestamp::now();
        seed(&pool, 4, now);
        let counts = first_picks(&pool, 400, now);
        assert_eq!(counts.len(), 4);
        assert!(counts.values().all(|&c| c == 100), "{counts:?}");
    }

    /// Contract (#322): even load holds for any pool size.
    #[test]
    fn load_stays_even_across_n_slots() {
        for n in [1usize, 2, 3, 5, 8, 13] {
            let dir = tempfile::tempdir().unwrap();
            let pool = SuperGrokPool::open(dir.path());
            let now = Timestamp::now();
            seed(&pool, n, now);
            let counts = first_picks(&pool, n * 20, now);
            assert_eq!(counts.len(), n, "n={n}: {counts:?}");
            assert!(counts.values().all(|&c| c == 20), "n={n}: {counts:?}");
        }
    }

    /// Contract (#322): rate-limited and dead slots are skipped in rotation.
    #[test]
    fn rate_limited_or_dead_slot_is_skipped_in_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let now = Timestamp::now();
        seed(&pool, 4, now);
        pool.observe_limited("slot-1", now + SignedDuration::from_secs(3600))
            .unwrap();
        pool.set_refresh_block(
            "slot-2",
            now + SignedDuration::from_secs(POOL_REFRESH_REJECTED_BLOCK.as_secs() as i64),
            "rejected",
        )
        .unwrap();
        let counts = first_picks(&pool, 10, now);
        assert_eq!(counts.get("slot-0"), Some(&5));
        assert_eq!(counts.get("slot-3"), Some(&5));
        assert!(
            !counts.contains_key("slot-1") && !counts.contains_key("slot-2"),
            "{counts:?}"
        );
    }

    /// Contract (#322): failover walks the rest of the rotation order, starting after the slot
    /// the turn started on.
    #[test]
    fn failover_moves_to_the_next_slot_in_rotation_order() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let now = Timestamp::now();
        seed(&pool, 4, now);
        pool.advance_rotation("slot-1").unwrap();
        let order: Vec<String> = pool
            .rotation_order(&[], now, |_| Duration::ZERO, &HashMap::new())
            .unwrap()
            .into_iter()
            .map(|a| a.slot.user_id)
            .collect();
        assert_eq!(order, vec!["slot-2", "slot-3", "slot-0", "slot-1"]);
    }

    /// Contract (#322): when the limits snapshot knows usage, the slot with the most remaining
    /// limit starts the turn.
    #[test]
    fn rotation_prefers_the_slot_with_the_most_remaining_limit_when_known() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let now = Timestamp::now();
        seed(&pool, 3, now);
        let used: HashMap<String, f64> = [("slot-0", 80.0), ("slot-1", 10.0), ("slot-2", 50.0)]
            .iter()
            .map(|(k, v)| (k.to_string(), *v))
            .collect();
        let order = pool
            .rotation_order(&[], now, |_| Duration::ZERO, &used)
            .unwrap();
        assert_eq!(order[0].slot.user_id, "slot-1");
    }

    /// Contract (login and pool are separate stores): a pool refresh never writes the login
    /// entry in auth.json, and a login save never writes a pool slot or pool secret item.
    #[tokio::test]
    async fn pool_and_login_writes_never_cross() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        let t0 = Timestamp::now();
        seed(&pool, 1, t0);
        let mgr = crate::AuthManager::new(dir.path(), crate::GrokComConfig::default());
        mgr.save_without_enrichment(GrokAuth {
            key: "login-key".into(),
            auth_mode: AuthMode::Oidc,
            user_id: "login-id".into(),
            email: Some("login@example.com".into()),
            refresh_token: Some("login-rt".into()),
            ..GrokAuth::test_default()
        })
        .await
        .unwrap();
        let auth_before = std::fs::read(dir.path().join("auth.json")).unwrap();
        let pool_before = std::fs::read(pool.path()).unwrap();
        pool.refresh_account("slot-0", "pool-new-key", Some("pool-new-rt"))
            .unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("auth.json")).unwrap(),
            auth_before,
            "pool refresh left auth.json alone"
        );
        assert_eq!(mgr.current().map(|a| a.key), Some("login-key".to_string()));
        let pool_after_refresh = std::fs::read(pool.path()).unwrap();
        mgr.save_without_enrichment(GrokAuth {
            key: "login-key-2".into(),
            auth_mode: AuthMode::Oidc,
            user_id: "login-id".into(),
            email: Some("login@example.com".into()),
            refresh_token: Some("login-rt-2".into()),
            ..GrokAuth::test_default()
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(pool.path()).unwrap(),
            pool_after_refresh,
            "login save left the pool file alone"
        );
        assert_eq!(pool.read_secrets("slot-0").unwrap().0, "pool-new-key");
        let _ = pool_before;
    }
}

/// Contract (#322, Dec 17, 2026): each new turn starts on the next pool slot, and every config
/// rebuild inside one turn starts on that same slot. Rebuilding mid-turn never moves the turn
/// to another slot (that broke a_pooled_session_turn_that_fails_over_writes_one_failover_line_to_unified_jsonl).
#[cfg(test)]
mod turn_start_contract_tests {
    use super::*;
    use crate::model::{AuthMode, GrokAuth};

    fn seed_three(pool: &SuperGrokPool) {
        for i in 0..3 {
            pool.add_account(
                &GrokAuth {
                    key: format!("turn-key-{i}"),
                    auth_mode: AuthMode::Oidc,
                    user_id: format!("turn-{i}"),
                    email: Some(format!("turn{i}@example.com")),
                    refresh_token: Some(format!("turn-rt-{i}")),
                    ..GrokAuth::test_default()
                },
                &[],
            )
            .unwrap();
        }
    }

    fn first_slot(pool: &SuperGrokPool) -> String {
        let mut accounts = pool.load_for_use(&[]).unwrap();
        pool.rotate_to_turn_start(&mut accounts);
        accounts[0].slot.user_id.clone()
    }

    #[test]
    fn each_new_turn_starts_on_the_next_slot_and_rebuilds_inside_a_turn_stay_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        seed_three(&pool);
        assert_eq!(first_slot(&pool), "turn-0", "before any turn, pool order");
        let mut starts = Vec::new();
        for _ in 0..4 {
            pool.begin_turn().unwrap();
            let start = first_slot(&pool);
            assert_eq!(
                first_slot(&pool),
                start,
                "a rebuild inside the turn keeps its slot"
            );
            starts.push(start);
        }
        assert_eq!(starts, vec!["turn-0", "turn-1", "turn-2", "turn-0"]);
    }
}

/// Contract (#329): every pool slot's secret items are paired with one environment (test or
/// prod) and one email. Every read and every refresh write checks the pairing and refuses a
/// mismatch with PoolError::PairingMismatch, so a test item or another account's secret is
/// never used for this slot. A fresh sign-in (add_account) writes the pairing.
#[cfg(test)]
mod pairing_contract_tests {
    use super::*;
    use crate::model::AuthMode;

    fn add(pool: &SuperGrokPool, user_id: &str, email: &str) {
        pool.add_account(
            &GrokAuth {
                key: format!("{user_id}-key"),
                auth_mode: AuthMode::Oidc,
                user_id: user_id.into(),
                email: Some(email.into()),
                refresh_token: Some(format!("{user_id}-rt")),
                ..GrokAuth::test_default()
            },
            &[],
        )
        .unwrap();
    }

    fn set_pairing(pool: &SuperGrokPool, user_id: &str, label: &str) {
        pool.store
            .write(&pool_pairing_url(user_id), "pairing", label)
            .unwrap();
    }

    fn mismatch(result: Result<impl std::fmt::Debug, PoolError>) -> &'static str {
        match result {
            Err(PoolError::PairingMismatch { what }) => what,
            other => panic!("expected PairingMismatch, got {other:?}"),
        }
    }

    #[test]
    fn pairing_of_env_and_email_is_checked_on_every_read_and_write() {
        let dir = tempfile::tempdir().unwrap();
        let pool = SuperGrokPool::open(dir.path());
        add(&pool, "pair-1", "pair@example.com");
        assert_eq!(
            pool.store
                .read(&pool_pairing_url("pair-1"))
                .unwrap()
                .map(|(_, label)| label),
            Some("test|pair@example.com".to_owned()),
            "a sign-in writes the pairing for this environment"
        );
        assert_eq!(pool.load_for_use(&[]).unwrap().len(), 1);

        set_pairing(&pool, "pair-1", "prod|pair@example.com");
        assert_eq!(mismatch(pool.load_for_use(&[])), "environment");
        assert_eq!(
            mismatch(pool.refresh_account("pair-1", "new-key", Some("new-rt"))),
            "environment"
        );

        set_pairing(&pool, "pair-1", "test|other@example.com");
        assert_eq!(mismatch(pool.load_for_use(&[])), "email");
        assert_eq!(
            mismatch(pool.refresh_account("pair-1", "new-key", Some("new-rt"))),
            "email"
        );
        assert_eq!(
            pool.read_secrets("pair-1").map(|(key, _)| key).ok(),
            None,
            "a mismatched slot's secret is never handed out"
        );

        set_pairing(&pool, "pair-1", "test| PAIR@Example.com ");
        pool.refresh_account("pair-1", "new-key", Some("new-rt"))
            .unwrap();
        assert_eq!(pool.load_for_use(&[]).unwrap()[0].key, "new-key");
    }
}
