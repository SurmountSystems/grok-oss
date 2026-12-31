//! Shared `$GROK_HOME/limits_snapshot.json` document schema, constants,
//! secret-leak check, staleness check, and atomic file I/O.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Snapshot JSON under `$GROK_HOME`.
pub const SNAPSHOT_FILE_NAME: &str = "limits_snapshot.json";

/// Exclusive file lock file under `$GROK_HOME` (not the JSON itself).
pub const LOCK_FILE_NAME: &str = "limits_snapshot.lock";

/// Alias of [`LOCK_FILE_NAME`] for callers that want the snapshot-prefixed name.
pub const SNAPSHOT_LOCK_FILE_NAME: &str = LOCK_FILE_NAME;

/// Shared snapshot freshness window for HonorTtl automatic/background checks (1 hour).
pub const SNAPSHOT_TTL_SECS: u64 = 3600;

/// [`SNAPSHOT_TTL_SECS`] as a [`Duration`].
pub const SNAPSHOT_TTL: Duration = Duration::from_secs(SNAPSHOT_TTL_SECS);

/// Document schema version (integer; bump when fields change meaning).
pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// Poll outcome class stored on disk (never a secret).
pub const POLL_OUTCOME_OK: &str = "ok";
/// Auth-class credits poll fail. Not a rejected refresh grant.
pub const POLL_OUTCOME_AUTH: &str = "auth";
/// The identity provider rejected the refresh grant (`invalid_grant` / `invalid_client`).
pub const POLL_OUTCOME_REAUTH: &str = "reauth";
/// Transport / timeout class.
pub const POLL_OUTCOME_NETWORK: &str = "network";
/// Other non-auth fail.
pub const POLL_OUTCOME_OTHER: &str = "other";
/// Never polled / unknown.
pub const POLL_OUTCOME_NEVER: &str = "never";

/// Whether a snapshot collect should bust a fresh snapshot when this process is leader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitsSnapshotMode {
    HonorTtl,
    ForceRefresh,
    LoginImmediateIncludedPeriodLimitsRefresh,
}

/// How this process obtained the snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitsSnapshotRole {
    LeaderFetched,
    FollowerRead,
    UncoordinatedFetch,
}

/// One SuperGrok principal's meters in the shared snapshot (no tokens).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LimitsSnapshotIdentity {
    pub identity_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dollar_credits_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grok_build_usage_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_unified_billing_user: Option<bool>,
    /// `ok` / `auth` / `reauth` / `network` / `other` / `never`.
    #[serde(default)]
    pub poll_outcome: String,
}

/// One pool account row on the shared snapshot (no tokens).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PoolSnapshotAccount {
    #[serde(default)]
    pub user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    #[serde(default)]
    pub period: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_reset: Option<String>,
    #[serde(default)]
    pub poll_outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<String>,
}

/// Optional console team prepaid / postpaid / series meters (no management key).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct LimitsSnapshotManagement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepaid_cents: Option<i64>,
    #[serde(default)]
    pub billing_credits_card: xai_grok_sampling_types::BillingCreditsCard,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_credits_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_period_total_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_oauth_class_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_api_class_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_other_class_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_default_credits_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_default_credits_issued_cents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_billing_cycle_year: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postpaid_billing_cycle_month: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_day_window: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_oauth_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_api_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_other_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_series_limit_reached: Option<bool>,
}

/// On-disk snapshot. Never includes JWTs or API keys.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LimitsSnapshotDocument {
    pub schema_version: u32,
    pub fetched_at_unix_ms: u64,
    #[serde(default)]
    pub identities: Vec<LimitsSnapshotIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub management: Option<LimitsSnapshotManagement>,
    /// Pool printout rows. `#[serde(default)]` so old snapshots still parse.
    #[serde(default)]
    pub pool_accounts: Vec<PoolSnapshotAccount>,
}

impl LimitsSnapshotDocument {
    /// Empty document stamped at `fetched_at_unix_ms`.
    pub fn empty(fetched_at_unix_ms: u64) -> Self {
        Self {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            fetched_at_unix_ms,
            identities: Vec::new(),
            management: None,
            pool_accounts: Vec::new(),
        }
    }
}

/// In-memory printout normalization: ok rows that omitted `usage_pct` are 0% used.
pub fn copy_matching_unified_included_percent(doc: &mut LimitsSnapshotDocument) {
    for row in &mut doc.identities {
        if row.poll_outcome == POLL_OUTCOME_OK && row.usage_pct.is_none() {
            row.usage_pct = Some(0.0);
        }
    }
}

/// Unix milliseconds (0 if the clock is before the epoch).
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// True when the snapshot is missing a usable timestamp or older than TTL.
pub fn snapshot_is_stale(doc: &LimitsSnapshotDocument, now_unix_ms: u64) -> bool {
    if doc.fetched_at_unix_ms == 0 {
        return true;
    }
    now_unix_ms.saturating_sub(doc.fetched_at_unix_ms) >= SNAPSHOT_TTL.as_millis() as u64
}

/// Paths used by the hub under `grok_home`.
pub fn snapshot_paths(grok_home: impl AsRef<Path>) -> (PathBuf, PathBuf) {
    let home = grok_home.as_ref();
    (home.join(SNAPSHOT_FILE_NAME), home.join(LOCK_FILE_NAME))
}

/// Whether shared snapshot coordination is disabled for this process.
pub fn shared_limits_snapshot_disabled() -> bool {
    grok_rate_limit::shared_rate_limits_disabled()
}

/// True when JSON looks like it stored a token, key, or a forbidden substring.
pub fn snapshot_json_contains_secrets(json: &str, extra_forbidden: &[&str]) -> bool {
    let lower = json.to_ascii_lowercase();
    if lower.contains("access_token")
        || lower.contains("accesstoken")
        || lower.contains("authorization")
        || lower.contains("\"jwt\"")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("bearer ")
    {
        return true;
    }
    extra_forbidden
        .iter()
        .any(|s| !s.is_empty() && json.contains(*s))
}

/// Write `doc` to `limits_snapshot.json` under `grok_home` (no file lock).
pub fn write_limits_snapshot_file(
    grok_home: impl AsRef<Path>,
    doc: &LimitsSnapshotDocument,
) -> io::Result<()> {
    let home = grok_home.as_ref();
    fs::create_dir_all(home)?;
    let (snap_path, _) = snapshot_paths(home);
    write_snapshot_atomic(&snap_path, doc)
}

/// Read the snapshot file when it parses; `None` if missing or corrupt.
pub fn read_limits_snapshot_file(grok_home: impl AsRef<Path>) -> Option<LimitsSnapshotDocument> {
    let (snap_path, _) = snapshot_paths(grok_home);
    read_snapshot_at(&snap_path)
}

/// Atomically serialize and rename `doc` to `path`.
pub fn write_snapshot_atomic(path: &Path, doc: &LimitsSnapshotDocument) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(doc)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(&data)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Parse a [`LimitsSnapshotDocument`] from `path`, returning `None` if missing or invalid.
pub fn read_snapshot_at(path: &Path) -> Option<LimitsSnapshotDocument> {
    let mut file = File::open(path).ok()?;
    let mut buf = String::new();
    file.read_to_string(&mut buf).ok()?;
    if buf.trim().is_empty() {
        return None;
    }
    serde_json::from_str(buf.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn snapshot_round_trip_and_staleness() {
        let dir = TempDir::new().expect("tempdir");
        let mut doc = LimitsSnapshotDocument::empty(1_000);
        doc.identities.push(LimitsSnapshotIdentity {
            identity_id: "user-1".into(),
            usage_pct: None,
            period_end: None,
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            dollar_credits_cents: Some(500),
            grok_build_usage_pct: None,
            is_unified_billing_user: None,
            poll_outcome: POLL_OUTCOME_OK.into(),
        });
        copy_matching_unified_included_percent(&mut doc);
        assert_eq!(doc.identities[0].usage_pct, Some(0.0));

        write_limits_snapshot_file(dir.path(), &doc).expect("write");
        let loaded = read_limits_snapshot_file(dir.path()).expect("read");
        assert_eq!(loaded, doc);
        assert!(!snapshot_is_stale(&loaded, 1_000 + 10));
        assert!(snapshot_is_stale(
            &loaded,
            1_000 + SNAPSHOT_TTL.as_millis() as u64
        ));
    }

    #[test]
    fn secret_guard_flags_token_fields() {
        assert!(snapshot_json_contains_secrets(
            r#"{"access_token":"abc"}"#,
            &[]
        ));
        assert!(snapshot_json_contains_secrets(
            r#"{"note":"my-secret"}"#,
            &["my-secret"]
        ));
        assert!(!snapshot_json_contains_secrets(
            r#"{"usagePct":42.0}"#,
            &["my-secret"]
        ));
    }
}
