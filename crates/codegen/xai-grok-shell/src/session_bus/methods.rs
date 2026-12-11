//! `grok-oss bus sessions` / `look` / `transcript` / `owns` / `subscribe` / `events_since` / `bus_wait` / same live L1 ids as `grok-oss running`.

use super::listen::{self, grok_oss_dir, live_meta};
use std::collections::HashSet;
use std::io;
use std::path::Path;

pub use super::events::{
    BusEvent, BusWaitError, BusWaitRequest, EVENT_RING_SIZE, EventRecvError, EventSubscribeError,
    EventSubscription, EventsSinceError, EventsSinceRequest, RaiseEventError, RaiseEventRequest,
    SubscribeRequest, bus_wait, events_since, raise_event, subscribe,
};
pub use super::listen::{SessionLookState, TranscriptTurn, TurnSummary};
pub use super::owns::{OwnsError, OwnsRequest, owns};
pub use super::transcript::{TranscriptError, TranscriptRequest, TranscriptSlice, transcript};

/// Inputs for `look`. Does not create `leader.sock` or `eyes/live.json`.
#[derive(Debug, Clone, Copy)]
pub struct LookRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
}

/// Inputs for listing live L1s.
#[derive(Debug, Clone, Copy)]
pub struct BusListContext<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
}

/// One row from `grok-oss bus sessions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusSessionRow {
    pub id: String,
    pub title: Option<String>,
    pub act_armed: bool,
    /// Crate version plus git short hash. Empty until B1c records at startup.
    pub binary_version: String,
    /// RFC 3339 build time. Empty until B1c records at startup.
    pub binary_built_at: String,
}

/// Look failures.
#[derive(Debug, thiserror::Error)]
pub enum LookError {
    #[error("no live session bus for {session_id}")]
    NoSession { session_id: String },
    #[error("no look state for {session_id}")]
    NoLookState { session_id: String },
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// List failures.
#[derive(Debug, thiserror::Error)]
pub enum BusListError {
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Last three turns, goal, plan, and pending approval for a live L1.
/// Does not write `leader.sock` or `eyes/live.json`.
pub fn look(request: LookRequest<'_>) -> Result<SessionLookState, LookError> {
    let _ = request.grok_home;
    let Some(meta) = live_meta(request.session_id) else {
        return Err(LookError::NoSession {
            session_id: request.session_id.to_owned(),
        });
    };
    let Some(mut state) = meta.look_state else {
        return Err(LookError::NoLookState {
            session_id: request.session_id.to_owned(),
        });
    };
    let skip = state.turns.len().saturating_sub(3);
    if skip > 0 {
        state.turns.drain(..skip);
    }
    Ok(state)
}

/// Live L1 sockets under `$XDG_RUNTIME_DIR/grok-oss/*.sock`, with title and act_armed.
pub fn bus_sessions(ctx: &BusListContext<'_>) -> Result<Vec<BusSessionRow>, BusListError> {
    let _ = ctx.grok_home;
    Ok(socket_rows(ctx.xdg_runtime_dir)?)
}

/// Same live L1 ids as `grok-oss bus sessions`, dropping dead-pid registry rows.
pub fn grok_oss_running_sessions(
    ctx: &BusListContext<'_>,
) -> Result<Vec<BusSessionRow>, BusListError> {
    let mut rows = socket_rows(ctx.xdg_runtime_dir)?;
    let registry = ctx.grok_home.join("active_sessions.json");
    if registry.is_file() {
        let text = std::fs::read_to_string(&registry)?;
        let live_ids = live_registry_ids(&text);
        rows.retain(|row| live_ids.contains(&row.id));
    }
    Ok(rows)
}

fn socket_rows(xdg_runtime_dir: &Path) -> io::Result<Vec<BusSessionRow>> {
    let dir = grok_oss_dir(xdg_runtime_dir);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        let is_sock = path.extension().is_some_and(|ext| ext == "sock");
        if !is_sock {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.contains('.') {
            continue;
        }
        let meta = listen::live_meta(stem);
        rows.push(BusSessionRow {
            id: stem.to_owned(),
            title: meta.as_ref().and_then(|m| m.title.clone()),
            act_armed: meta.as_ref().is_some_and(|m| m.act_armed),
            binary_version: meta
                .as_ref()
                .map(|m| m.binary_version.clone())
                .unwrap_or_default(),
            binary_built_at: meta
                .as_ref()
                .map(|m| m.binary_built_at.clone())
                .unwrap_or_default(),
        });
    }
    Ok(rows)
}

fn live_registry_ids(text: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return ids;
    };
    // `active_sessions.json` is a top-level array (same shape as running_sessions).
    // An object with a "sessions" key is still accepted.
    let Some(sessions) = registry_session_array(&value) else {
        return ids;
    };
    for item in sessions {
        let id = item
            .get("id")
            .or_else(|| item.get("session_id"))
            .and_then(|v| v.as_str());
        let Some(id) = id else {
            continue;
        };
        let pid = item.get("pid").and_then(json_u32);
        let Some(pid) = pid else {
            continue;
        };
        if pid_is_alive(pid) {
            ids.insert(id.to_owned());
        }
    }
    ids
}

fn registry_session_array(value: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
    match value {
        serde_json::Value::Array(items) => Some(items),
        serde_json::Value::Object(_) => value.get("sessions").and_then(|v| v.as_array()),
        _ => None,
    }
}

fn json_u32(value: &serde_json::Value) -> Option<u32> {
    match value {
        serde_json::Value::Number(n) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .or_else(|| n.as_i64().and_then(|v| u32::try_from(v).ok())),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Pid liveness without `kill(-1, 0)`. u32::MAX is not a live pid.
fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        std::path::PathBuf::from(format!("/proc/{pid}")).exists()
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // SAFETY: pid is in (0, i32::MAX]; signal 0 is an existence check.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc == 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}
