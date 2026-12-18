//! Session-bus audit log: path, load, connect, disconnect, ACT rows.
//!
//! Product path is `$XDG_STATE_HOME/grok-oss/bus-audit.jsonl`. Directory
//! mode is 0700 and file mode is 0600. Rows are JSONL appends.

use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// One JSONL audit row. `origin_id` is absent for connect and disconnect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub method: String,
    pub client: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_id: Option<String>,
    pub time: String,
}

/// Audit log load / record failures.
#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    #[error("bus audit log has no records")]
    Empty,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// `$XDG_STATE_HOME/grok-oss/bus-audit.jsonl`. Does not create the file.
#[must_use]
pub fn bus_audit_log_path(xdg_state_home: &Path) -> PathBuf {
    xdg_state_home.join("grok-oss").join("bus-audit.jsonl")
}

fn rfc3339_now() -> String {
    jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn chmod(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

fn ensure_audit_dir(xdg_state_home: &Path) -> io::Result<PathBuf> {
    let dir = xdg_state_home.join("grok-oss");
    std::fs::create_dir_all(&dir)?;
    chmod(&dir, 0o700)?;
    Ok(bus_audit_log_path(xdg_state_home))
}

fn append_record(xdg_state_home: &Path, record: AuditRecord) -> Result<(), AuditError> {
    let path = ensure_audit_dir(xdg_state_home)?;
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    chmod(&path, 0o600)?;
    let mut line = serde_json::to_string(&record).map_err(io::Error::other)?;
    line.push('\n');
    file.write_all(line.as_bytes())?;
    file.flush()?;
    Ok(())
}

/// Load JSONL rows from `$XDG_STATE_HOME/grok-oss/bus-audit.jsonl`.
pub fn load_audit_records(xdg_state_home: &Path) -> Result<Vec<AuditRecord>, AuditError> {
    let path = bus_audit_log_path(xdg_state_home);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Err(AuditError::Empty),
        Err(err) => return Err(err.into()),
    };
    let mut records = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(record) = serde_json::from_str::<AuditRecord>(line) {
            records.push(record);
        }
    }
    if records.is_empty() {
        return Err(AuditError::Empty);
    }
    Ok(records)
}

/// Record a connect. Creates the log file when it does not exist.
pub fn record_connect(
    xdg_state_home: &Path,
    client: &str,
    session_id: &str,
) -> Result<(), AuditError> {
    let _ = session_id;
    append_record(
        xdg_state_home,
        AuditRecord {
            method: "connect".to_owned(),
            client: client.to_owned(),
            origin_id: None,
            time: rfc3339_now(),
        },
    )
}

/// Record a disconnect. Appends; does not truncate prior rows.
pub fn record_disconnect(
    xdg_state_home: &Path,
    client: &str,
    session_id: &str,
) -> Result<(), AuditError> {
    let _ = session_id;
    append_record(
        xdg_state_home,
        AuditRecord {
            method: "disconnect".to_owned(),
            client: client.to_owned(),
            origin_id: None,
            time: rfc3339_now(),
        },
    )
}

/// Append one ACT row with client, origin id, and RFC 3339 time.
pub(crate) fn record_act(
    xdg_state_home: &Path,
    method: &str,
    client: &str,
    origin_id: &str,
) -> Result<(), AuditError> {
    append_record(
        xdg_state_home,
        AuditRecord {
            method: method.to_owned(),
            client: client.to_owned(),
            origin_id: Some(origin_id.to_owned()),
            time: rfc3339_now(),
        },
    )
}
