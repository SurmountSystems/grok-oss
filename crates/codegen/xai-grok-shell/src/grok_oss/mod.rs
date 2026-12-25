//! Uniquely grok-oss durable SQLite store (`$GROK_HOME/grok_oss.db`).
//!
//! Not an upstream session database. Session trees stay directory + jsonl.
//! Token Economy ledger tables are schema v1. Prompt-task drafts, templates,
//! and prompt-as-task rows are additive schema v2. Prompt-task exec metrics
//! (tokens, honest wall, model, estimates, Token Economy cost ticks) are
//! additive schema v3. Explicit plan-review choices (Approve, Comment, Revise,
//! Exit) are additive schema v4. ACP session UUID ↔ grok-oss session ULID
//! pairs are additive schema v5. Live session plan documents (Isolated
//! Preview body, dock_open, comments) are additive schema v6. Official
//! serving-path fingerprints (Chat Completions `system_fingerprint` and
//! `GET /v1/language-models` id, fingerprint, version, created) are
//! additive schema v7. Per-job estimate versus actual (`job_cost`) is
//! additive schema v8. Nullable `session_plans.github_issue` and
//! `session_plans.github_pr` are additive schema v9. Later Surmount-only
//! durable state can keep adding tables via additive migrations.
//!
//! Open is multiproc-safe (busy timeout via journal helper) and **fail-open**
//! for callers that treat open/write errors as non-fatal.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::Connection;
use xai_sqlite_journal::JournalMode;

mod plan_choice;
mod prompt_exec;
mod prompt_task_metrics;
mod prompt_tasks;
pub(crate) mod serving_fingerprint;
mod session_ids;
pub(crate) mod session_plans;
pub use plan_choice::{
    PlanRecordedChoice, PlanRecordedChoiceRow, SECONDARY_PLAN_IDENTITY, SESSION_PLAN_IDENTITY,
};
pub use prompt_exec::{
    HonestWorkClock, LivePromptTask, PromptExecEstimate, PromptExecMetrics, PromptExecRecord,
    tokens_per_dollar,
};
pub use prompt_tasks::{
    PromptTask, PromptTaskDraft, PromptTemplate, STORED_PROMPT_SUGGEST_MIN_CHARS, StoredPromptKind,
    StoredPromptSuggestion, accept_stored_prompt_suggestion, suggest_most_complete_stored_prompt,
};
pub use serving_fingerprint::{
    SOURCE_COMPLETION, SOURCE_LANGUAGE_MODELS, ServingMetadataSnapshot,
    lookup_serving_snapshot_fail_open, record_completion_system_fingerprint_fail_open,
};
pub use session_ids::{SessionIdPair, ensure_session_ids_fail_open};
pub use session_plans::prefer_sql_plan_body_fail_open;

/// Current schema version stamped in `meta`.
pub const SCHEMA_VERSION: i64 = 9;

/// Default filename under `$GROK_HOME`.
pub const GROK_OSS_DB_FILE: &str = "grok_oss.db";

/// Default path: `$GROK_HOME/grok_oss.db`.
pub fn default_database_path() -> PathBuf {
    xai_grok_config::grok_home().join(GROK_OSS_DB_FILE)
}

/// Open (or create) the uniquely grok-oss store at `path`.
///
/// Creates parent dirs, applies NFS-safe journal mode, runs additive migrations.
/// Does **not** store secrets.
pub fn open_at(path: &Path) -> Result<GrokOssStore> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create dir for grok_oss.db: {}", parent.display()))?;
    }
    let journal_mode = JournalMode::for_db_path(path);
    let effective = journal_mode.effective_db_path(path);
    let conn = journal_mode
        .open(&effective)
        .with_context(|| format!("open grok_oss.db: {}", effective.display()))?;
    let store = GrokOssStore {
        conn,
        path: effective,
    };
    store.migrate()?;
    Ok(store)
}

/// Open at default `$GROK_HOME/grok_oss.db`.
pub fn open_default() -> Result<GrokOssStore> {
    open_at(&default_database_path())
}

/// Open at path from Token Economy config (override or default).
pub fn open_from_token_economy_config(
    cfg: &crate::token_economy::config::TokenEconomyConfig,
) -> Result<GrokOssStore> {
    let path = crate::token_economy::config::resolve_grok_oss_database_path(cfg);
    open_at(&path)
}

/// Fail-open open: `None` on any error (logs at debug).
pub fn try_open_at(path: &Path) -> Option<GrokOssStore> {
    match open_at(path) {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::debug!(error = %e, path = %path.display(), "grok_oss.db open failed (fail-open)");
            None
        }
    }
}

/// Fail-open open using Token Economy config.
pub fn try_open_from_token_economy_config(
    cfg: &crate::token_economy::config::TokenEconomyConfig,
) -> Option<GrokOssStore> {
    let path = crate::token_economy::config::resolve_grok_oss_database_path(cfg);
    try_open_at(&path)
}

/// Live connection to `grok_oss.db`.
pub struct GrokOssStore {
    conn: Connection,
    path: PathBuf,
}

impl GrokOssStore {
    /// Absolute path actually opened (may be per-host sibling on network FS).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Borrow the connection (ledger / future features).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Mutable connection for writes.
    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Schema version in `meta`, or 0 if missing.
    pub fn schema_version(&self) -> Result<i64> {
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional_context()?;
        Ok(v.and_then(|s| s.parse().ok()).unwrap_or(0))
    }

    fn migrate(&self) -> Result<()> {
        self.conn
            .execute_batch(
                r#"
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#,
            )
            .context("create meta")?;

        let version = self.schema_version().unwrap_or(0);
        if version < 1 {
            self.conn
                .execute_batch(SCHEMA_V1)
                .context("apply schema v1")?;
        }
        if version < 2 {
            self.conn
                .execute_batch(SCHEMA_V2)
                .context("apply schema v2")?;
        }
        if version < 3 {
            self.conn
                .execute_batch(SCHEMA_V3)
                .context("apply schema v3")?;
        }
        if version < 4 {
            self.conn
                .execute_batch(SCHEMA_V4)
                .context("apply schema v4")?;
        }
        if version < 5 {
            self.conn
                .execute_batch(SCHEMA_V5)
                .context("apply schema v5")?;
        }
        if version < 6 {
            session_plans::apply_schema_v6(self)?;
        }
        if version < 7 {
            serving_fingerprint::apply_schema_v7(self)?;
        }
        if version < 8 {
            apply_schema_v8(self)?;
        }
        if version < 9 {
            session_plans::apply_schema_v9(self)?;
        }
        if version < SCHEMA_VERSION {
            self.conn
                .execute(
                    "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [SCHEMA_VERSION.to_string()],
                )
                .context("stamp schema_version")?;
        }
        Ok(())
    }
}

/// Token Economy tables (schema version 1). Additive only.
pub(crate) const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS local_usage_event (
  event_ulid TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  work_ulid TEXT,
  timestamp_utc TEXT NOT NULL,
  turn_type TEXT NOT NULL,
  agent_kind TEXT NOT NULL,
  model_id TEXT,
  input_tokens INTEGER,
  output_tokens INTEGER,
  cached_tokens INTEGER,
  reasoning_tokens INTEGER,
  total_tokens INTEGER,
  cost_usd_ticks INTEGER,
  cost_missing INTEGER NOT NULL,
  incomplete INTEGER NOT NULL,
  sampling_identity TEXT,
  ingested_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_local_usage_session ON local_usage_event(session_id);
CREATE INDEX IF NOT EXISTS idx_local_usage_ts ON local_usage_event(timestamp_utc);

CREATE TABLE IF NOT EXISTS remote_meter_sample (
  id INTEGER PRIMARY KEY,
  source TEXT NOT NULL,
  sampled_at TEXT NOT NULL,
  window_start TEXT,
  window_end TEXT,
  payload_json TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_remote_meter_source_ts ON remote_meter_sample(source, sampled_at);

CREATE TABLE IF NOT EXISTS reconciliation_run (
  id INTEGER PRIMARY KEY,
  ran_at TEXT NOT NULL,
  window_start TEXT NOT NULL,
  window_end TEXT NOT NULL,
  local_cost_usd_ticks INTEGER,
  local_events INTEGER NOT NULL,
  local_cost_missing_events INTEGER NOT NULL,
  remote_api_class_usd_cents INTEGER,
  remote_oauth_class_usd_cents INTEGER,
  notes TEXT
);
"#;

/// Prompt-task drafts, templates, and prompt-as-task rows (schema version 2).
/// Additive only. Does not rewrite Token Economy tables.
pub(crate) const SCHEMA_V2: &str = r#"
CREATE TABLE IF NOT EXISTS prompt_task_drafts (
  id TEXT PRIMARY KEY,
  text TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS prompt_templates (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  body TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS prompt_tasks (
  id TEXT PRIMARY KEY,
  body TEXT NOT NULL,
  status TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  draft_id TEXT,
  template_id TEXT
);
"#;

/// Prompt-task exec metrics (schema version 3). Additive only.
/// Cost uses Token Economy `cost_usd_ticks` (same ticks as `/spend`).
pub(crate) const SCHEMA_V3: &str = r#"
CREATE TABLE IF NOT EXISTS prompt_exec_metrics (
  id TEXT PRIMARY KEY,
  prompt_task_id TEXT NOT NULL,
  tokens_in INTEGER NOT NULL,
  tokens_out INTEGER NOT NULL,
  model TEXT NOT NULL,
  reasoning_effort TEXT,
  wall_ms INTEGER NOT NULL,
  estimated_tokens_in INTEGER,
  estimated_tokens_out INTEGER,
  estimated_wall_ms INTEGER,
  cost_usd_ticks INTEGER,
  cost_missing INTEGER NOT NULL,
  first_reasoning_token_ms INTEGER,
  tool_call_ms INTEGER,
  thinking_ms INTEGER,
  prefix_cost_hint_ticks INTEGER,
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_prompt_exec_metrics_task
  ON prompt_exec_metrics(prompt_task_id);
"#;

/// Explicit plan-review choices (schema version 4). Additive only.
pub(crate) const SCHEMA_V4: &str = r#"
CREATE TABLE IF NOT EXISTS plan_recorded_choice (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  plan_identity TEXT NOT NULL,
  choice TEXT NOT NULL,
  chosen_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_plan_recorded_choice_session_plan
  ON plan_recorded_choice(session_id, plan_identity, chosen_at);
"#;

/// ACP session UUID ↔ grok-oss session ULID map (schema version 5). Additive only.
/// Not `{session_dir}/work_ulid`. Wire session id stays UUID.
pub(crate) const SCHEMA_V5: &str = r#"
CREATE TABLE IF NOT EXISTS session_id_map (
  session_uuid TEXT NOT NULL UNIQUE,
  session_ulid TEXT NOT NULL UNIQUE,
  created_at TEXT NOT NULL,
  PRIMARY KEY (session_uuid)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_session_id_map_uuid
  ON session_id_map(session_uuid);
CREATE UNIQUE INDEX IF NOT EXISTS idx_session_id_map_ulid
  ON session_id_map(session_ulid);
"#;

/// Per-job estimate versus actual (schema version 8). Additive only.
/// Actuals are filled by `finish_job_cost` from `model_call_cost_for_sessions`.
pub(crate) const SCHEMA_V8: &str = r#"
CREATE TABLE IF NOT EXISTS job_cost (
  job_ulid TEXT PRIMARY KEY,
  job_kind TEXT NOT NULL,
  session_ids_json TEXT NOT NULL,
  estimate_input INTEGER,
  estimate_output INTEGER,
  estimate_wall_ms INTEGER,
  estimate_nested_tokens INTEGER,
  actual_input_plus_output INTEGER,
  actual_input INTEGER,
  actual_output INTEGER,
  actual_cached INTEGER,
  actual_reasoning INTEGER,
  missing_event_ulids_json TEXT,
  started_at TEXT NOT NULL,
  finished_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_job_cost_kind ON job_cost(job_kind);
"#;

/// Apply additive v8 `job_cost` without dropping prior tables.
pub(crate) fn apply_schema_v8(store: &GrokOssStore) -> Result<()> {
    store
        .connection()
        .execute_batch(SCHEMA_V8)
        .context("apply schema v8 job_cost")?;
    Ok(())
}

/// Helper: query_row optional without pulling rusqlite OptionalExtension everywhere.
trait OptionalContext<T> {
    fn optional_context(self) -> Result<Option<T>>;
}

impl<T> OptionalContext<T> for rusqlite::Result<T> {
    fn optional_context(self) -> Result<Option<T>> {
        match self {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn open_creates_schema_and_version() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("grok_oss.db");
        let store = open_at(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        // Tables exist
        let n: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='local_usage_event'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        let n2: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='remote_meter_sample'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n2, 1);
        for name in [
            "prompt_tasks",
            "prompt_task_drafts",
            "prompt_templates",
            "prompt_exec_metrics",
            "plan_recorded_choice",
            "session_id_map",
            "session_plans",
            "completion_system_fingerprint",
            "language_model_serving",
            "serving_fingerprint_flip",
            "job_cost",
        ] {
            let n: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(
                n, 1,
                "fresh open must apply v2/v3/v4/v5/v6/v7/v8 table {name}"
            );
        }
        assert_eq!(SCHEMA_VERSION, 9, "github columns are additive schema v9");
    }

    #[test]
    fn reopen_is_idempotent() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("grok_oss.db");
        {
            let s = open_at(&path).unwrap();
            assert_eq!(s.schema_version().unwrap(), SCHEMA_VERSION);
        }
        let s2 = open_at(&path).unwrap();
        assert_eq!(s2.schema_version().unwrap(), SCHEMA_VERSION);
        for name in [
            "prompt_tasks",
            "prompt_task_drafts",
            "prompt_templates",
            "prompt_exec_metrics",
            "plan_recorded_choice",
            "session_id_map",
            "session_plans",
            "completion_system_fingerprint",
            "language_model_serving",
            "serving_fingerprint_flip",
            "job_cost",
        ] {
            let n: i64 = s2
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "expected table {name} after reopen");
        }
    }

    #[test]
    fn migrate_v1_file_to_v2_adds_prompt_task_tables() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("grok_oss.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#,
            )
            .unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '1')",
                [],
            )
            .unwrap();
        }
        let store = open_at(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        for name in [
            "prompt_tasks",
            "prompt_task_drafts",
            "prompt_templates",
            "prompt_exec_metrics",
        ] {
            let n: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "expected table {name} after v1-to-v2 migrate");
        }
        let n: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='local_usage_event'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "v1 tables must stay");
    }

    #[test]
    fn migrate_v2_file_to_v3_adds_prompt_exec_tables() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("grok_oss.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#,
            )
            .unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '2')",
                [],
            )
            .unwrap();
        }
        let store = open_at(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let n: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='prompt_exec_metrics'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "expected prompt_exec_metrics after v2-to-v3 migrate");
        for name in ["prompt_tasks", "local_usage_event"] {
            let n: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "prior tables must stay ({name})");
        }
        let store2 = open_at(&path).unwrap();
        assert_eq!(store2.schema_version().unwrap(), SCHEMA_VERSION);
        let n2: i64 = store2
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='prompt_exec_metrics'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n2, 1, "v3 migrate must be idempotent on reopen");
    }

    #[test]
    fn migrate_v4_file_to_v5_adds_session_id_map() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("grok_oss.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#,
            )
            .unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.execute_batch(SCHEMA_V3).unwrap();
            conn.execute_batch(SCHEMA_V4).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '4')",
                [],
            )
            .unwrap();
        }
        let store = open_at(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let n: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='session_id_map'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "expected session_id_map after v4-to-v5 migrate");
        for name in [
            "local_usage_event",
            "prompt_tasks",
            "prompt_exec_metrics",
            "plan_recorded_choice",
        ] {
            let n: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "v1–v4 tables must stay ({name})");
        }
        let store2 = open_at(&path).unwrap();
        assert_eq!(store2.schema_version().unwrap(), SCHEMA_VERSION);
        let n2: i64 = store2
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='session_id_map'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n2, 1, "v5 migrate must be idempotent on reopen");
    }

    #[test]
    fn path_override_honored() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("custom.db");
        let store = open_at(&path).unwrap();
        assert!(
            store.path().ends_with("custom.db")
                || store.path().to_string_lossy().contains("custom")
        );
        assert!(
            store.path().exists()
                || JournalMode::for_db_path(&path)
                    .effective_db_path(&path)
                    .exists()
        );
    }

    #[test]
    fn migrate_v7_file_to_v8_adds_job_cost() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("grok_oss.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#,
            )
            .unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute_batch(SCHEMA_V2).unwrap();
            conn.execute_batch(SCHEMA_V3).unwrap();
            conn.execute_batch(SCHEMA_V4).unwrap();
            conn.execute_batch(SCHEMA_V5).unwrap();
            conn.execute_batch(session_plans::SCHEMA_V6).unwrap();
            conn.execute_batch(serving_fingerprint::SCHEMA_V7).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '7')",
                [],
            )
            .unwrap();
        }
        let store = open_at(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let n: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='job_cost'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "expected job_cost after v7-to-v8 migrate");
        for name in [
            "local_usage_event",
            "session_plans",
            "completion_system_fingerprint",
        ] {
            let n: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "prior tables must stay ({name})");
        }
        let store2 = open_at(&path).unwrap();
        assert_eq!(store2.schema_version().unwrap(), SCHEMA_VERSION);
        let n2: i64 = store2
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='job_cost'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n2, 1, "v8 migrate must be idempotent on reopen");
    }

    #[test]
    fn no_secret_columns_in_schema() {
        // Guard: schema SQL must not mention secret-like columns.
        let lower = format!(
            "{SCHEMA_V1}\n{SCHEMA_V2}\n{SCHEMA_V3}\n{SCHEMA_V4}\n{SCHEMA_V5}\n{}\n{}\n{SCHEMA_V8}\n{}",
            session_plans::SCHEMA_V6,
            serving_fingerprint::SCHEMA_V7,
            session_plans::SCHEMA_V9,
        )
        .to_ascii_lowercase();
        for banned in [
            "api_key",
            "jwt",
            "password",
            "bearer",
            "management_key",
            "secret",
        ] {
            assert!(
                !lower.contains(banned),
                "schema must not store secrets ({banned})"
            );
        }
    }
}
