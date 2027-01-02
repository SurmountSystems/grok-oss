//! `grok-oss bus sessions` / `look` / `transcript` / `cancel` / `owns` / `subscribe` / `events_since` / `bus_wait` / same live L1 ids as `grok-oss running`.

use super::act::{self, ActAccepted, ActRequest};
use super::config::load_bus_config;
use super::listen::{self, SessionLayer, grok_oss_dir, last_three_look_turns, live_meta};
use super::look_contract::{DescendantRow, SubagentsSnapshot, normalize_look_state};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

pub use super::act::{interject, queue};

pub use super::act::{ActAccepted as CancelAccepted, cancel as send_cancel_act};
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
    /// Client name from the live session's accepted connect. Empty until a
    /// second process can query the session over its `.sock`.
    pub connected_client: Option<String>,
    /// Crate version plus git short hash. Empty until B1c records at startup.
    pub binary_version: String,
    /// RFC 3339 build time. Empty until B1c records at startup.
    pub binary_built_at: String,
}

/// One on-screen control `bus controls` reports. Ids match dock buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusControl {
    pub id: String,
    pub label: String,
    pub area: String,
    pub enabled: bool,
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

impl LookError {
    /// Wire `error:` code. A shown plan is not `no_session`.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoSession { .. } => "no_session",
            Self::NoLookState { .. } => "no_look_state",
            Self::Io(_) => "io",
        }
    }
}

/// Inputs for `bus cancel`. `--child` is the nested session id; omit it to stop L1.
#[derive(Debug, Clone, Copy)]
pub struct CancelRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
    pub session_id: &'a str,
    pub client: &'a str,
    pub origin_id: &'a str,
    pub child: Option<&'a str>,
}

/// Cancel failures. Missing `[bus] allow_act` is `not_armed`.
#[derive(Debug, thiserror::Error)]
pub enum CancelError {
    #[error("bus act is not armed")]
    NotArmed,
    #[error(transparent)]
    Act(#[from] act::ActError),
}

impl CancelError {
    /// Wire `error:` code. Cancel without `[bus] allow_act` is `not_armed`.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotArmed => "not_armed",
            Self::Act(err) => match err {
                act::ActError::ActDisabled | act::ActError::Readonly => "not_armed",
                other => other.code(),
            },
        }
    }
}

/// List failures.
#[derive(Debug, thiserror::Error)]
pub enum BusListError {
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Last three turns, goal, plan, and pending approval for a live L1.
/// Does not write `leader.sock` or `eyes/live.json`.
///
/// Bound look state survives `unregister_live` until the listener drops, so a
/// shown plan is not `no_session`. Pool line is the shared snapshot, no network.
pub fn look(request: LookRequest<'_>) -> Result<SessionLookState, LookError> {
    if let Some(state) = listen::bound_look_state(request.session_id) {
        return Ok(finish_look(state, request.grok_home));
    }
    match listen::send_look(request.xdg_runtime_dir, request.session_id) {
        Ok(state) => Ok(finish_look(state, request.grok_home)),
        Err(err)
            if err.kind() == io::ErrorKind::NotFound
                || err.kind() == io::ErrorKind::ConnectionRefused =>
        {
            look_from_live_meta(request.session_id, request.grok_home)
        }
        Err(err) => {
            if let Some(state) = listen::bound_look_state(request.session_id) {
                return Ok(finish_look(state, request.grok_home));
            }
            Err(LookError::Io(err))
        }
    }
}

fn finish_look(mut state: SessionLookState, grok_home: &Path) -> SessionLookState {
    state.turns = last_three_look_turns(&state.turns);
    listen::attach_pool_limits_from_snapshot(&mut state, grok_home);
    overlay_soft_plan_look(&mut state);
    state
}

/// Pager `plan_ready` while L2/L3 work is live is Isolated Preview, not exclusive `/plan`.
/// Isolated Preview drafting copy with no descendants is L1 mid-turn, not exclusive park.
fn overlay_soft_plan_look(state: &mut SessionLookState) {
    if normalize_look_state(&state.state) != "plan_ready" {
        return;
    }
    if plan_approval_is_pending(state) {
        return;
    }
    if descendants_are_active(&state.descendants) {
        state.state = "children_running".into();
        return;
    }
    if isolated_preview_drafting_copy(state) {
        state.state = "thinking".into();
    }
}

fn isolated_preview_drafting_copy(state: &SessionLookState) -> bool {
    state.plan.as_deref().is_some_and(|body| {
        body.contains("L1 is researching and drafting this plan. Work starts only after Approve.")
    })
}

fn plan_approval_is_pending(state: &SessionLookState) -> bool {
    state
        .pending_approval
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
}

fn descendants_are_active(rows: &[DescendantRow]) -> bool {
    rows.iter().any(descendant_is_active)
}

fn descendant_is_active(row: &DescendantRow) -> bool {
    if row.layer != "L2" && row.layer != "L3" {
        return false;
    }
    matches!(
        normalize_look_state(&row.state),
        "thinking" | "tool_running" | "children_running"
    )
}

fn look_from_live_meta(session_id: &str, grok_home: &Path) -> Result<SessionLookState, LookError> {
    let Some(meta) = listen::bound_live_meta(session_id).or_else(|| live_meta(session_id)) else {
        return Err(LookError::NoSession {
            session_id: session_id.to_owned(),
        });
    };
    let Some(state) = meta.look_state else {
        return Err(LookError::NoLookState {
            session_id: session_id.to_owned(),
        });
    };
    Ok(finish_look(state, grok_home))
}

/// Controls that must agree with visible dock buttons.
///
/// Empty while a `plan_ready` dock is shown is a fail. Isolated Preview is not
/// exclusive `/plan`. `look` overlays Isolated Preview with descendants to
/// `children_running`, and Isolated Preview drafting with n: 0 to `thinking`.
pub fn controls(request: LookRequest<'_>) -> Result<Vec<BusControl>, LookError> {
    let state = look(request)?;
    Ok(controls_from_look(&state))
}

fn controls_from_look(state: &SessionLookState) -> Vec<BusControl> {
    if normalize_look_state(&state.state) != "plan_ready" {
        return Vec::new();
    }
    vec![
        bus_control("plan.approve", "Approve", "plan"),
        bus_control("plan.revise", "Revise", "plan"),
        bus_control("plan.comment", "Comment", "plan"),
        bus_control("plan.exit", "Exit", "plan"),
    ]
}

fn bus_control(id: &str, label: &str, area: &str) -> BusControl {
    BusControl {
        id: id.to_owned(),
        label: label.to_owned(),
        area: area.to_owned(),
        enabled: true,
    }
}

/// Stop the L1 turn in one call, or kill a nested agent when `child` is set.
/// Text on the cancel act is the child id, or empty for L1. Needs `[bus] allow_act`.
pub fn cancel(request: CancelRequest<'_>) -> Result<ActAccepted, CancelError> {
    let cfg = load_bus_config(request.grok_home);
    if cfg.readonly || !cfg.allow_act {
        return Err(CancelError::NotArmed);
    }
    let text = request.child.unwrap_or("");
    Ok(act::cancel(ActRequest {
        xdg_runtime_dir: request.xdg_runtime_dir,
        grok_home: request.grok_home,
        xdg_state_home: request.grok_home,
        session_id: request.session_id,
        client: request.client,
        origin_id: request.origin_id,
        text,
        target_layer: SessionLayer::L1,
    })?)
}

/// Session plan path and body.
///
/// Walks `$GROK_HOME/sessions/<encoded-cwd>/<session_id>/` as today.
/// Prefers a `plan_inventory` row with `dock_open` whose path is a file:
/// newest mtime wins; equal mtime prefers a descriptive Isolated Preview
/// identity over `plan-<ULID>.md` over `plan.md`.
/// If none of those files exist, [`crate::session::plan_file::resolve_session_plan_file`]:
/// `plan_mode.json` `plan_file` basename when that path is a file; else the
/// newest mtime among existing `plan.md` and `plan-<26 Crockford chars>.md`;
/// else `plan.md` with an empty body. Does not mint a ULID. Does not create
/// a file. If the chosen path is a file and read fails, the command fails.
/// Empty body is allowed when no plan file exists.
pub fn plan(request: LookRequest<'_>) -> (PathBuf, String) {
    let path = newest_open_inventory_plan(request)
        .unwrap_or_else(|| session_plan_file_path(request.grok_home, request.session_id));
    let body = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) if !path.is_file() => String::new(),
        Err(err) => panic!("failed to read session plan file {}: {err}", path.display()),
    };
    (path, body)
}

fn newest_open_inventory_plan(request: LookRequest<'_>) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, u8, String, PathBuf)> = None;
    for entry in plan_inventory(request) {
        if !entry.dock_open || !entry.path.is_file() {
            continue;
        }
        let Ok(mtime) = std::fs::metadata(&entry.path).and_then(|m| m.modified()) else {
            continue;
        };
        let rank = crate::session::plan_file::plan_basename_rank(&entry.identity);
        let candidate = (mtime, rank, entry.identity, entry.path);
        if best.as_ref().is_none_or(|cur| candidate > *cur) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, _, path)| path)
}

/// One `session_plans` row for a looked-up session. `github_issue` and
/// `github_pr` stay `None` until recorded. This does not call `gh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanInventoryEntry {
    pub identity: String,
    pub path: std::path::PathBuf,
    pub dock_open: bool,
    pub github_issue: Option<String>,
    pub github_pr: Option<String>,
}

/// List `session_plans` rows for the looked-up session, including
/// `github_issue` and `github_pr` (`None` until recorded). Does not call
/// `gh`. Does not invent issue numbers. Missing `grok_oss.db` returns an
/// empty list. `dock_open` is true only when the inventory path is a file.
pub fn plan_inventory(req: LookRequest<'_>) -> Vec<PlanInventoryEntry> {
    let db = req.grok_home.join(crate::grok_oss::GROK_OSS_DB_FILE);
    if !db.is_file() {
        return Vec::new();
    }
    let Some(store) = crate::grok_oss::try_open_at(&db) else {
        return Vec::new();
    };
    let Ok(rows) = store.list_session_plans(req.session_id) else {
        return Vec::new();
    };
    let session_dir = session_dir_for(req.grok_home, req.session_id);
    rows.into_iter()
        .map(|row| {
            let path = session_dir.join(&row.plan_identity);
            let dock_open = row.dock_open && path.is_file();
            PlanInventoryEntry {
                identity: row.plan_identity,
                path,
                dock_open,
                github_issue: row.github_issue,
                github_pr: row.github_pr,
            }
        })
        .collect()
}

fn session_dir_for(grok_home: &Path, session_id: &str) -> PathBuf {
    let sessions = grok_home.join("sessions");
    if let Ok(outer) = std::fs::read_dir(&sessions) {
        for cwd_dir in outer.flatten() {
            let dir = cwd_dir.path().join(session_id);
            if dir.is_dir() {
                return dir;
            }
        }
    }
    sessions.join(session_id)
}

fn session_plan_file_path(grok_home: &Path, session_id: &str) -> PathBuf {
    let dir = session_dir_for(grok_home, session_id);
    if dir.is_dir() {
        return plan_file_in_session_dir(&dir);
    }
    dir.join("plan.md")
}

fn plan_file_in_session_dir(dir: &Path) -> PathBuf {
    crate::session::plan_file::resolve_session_plan_file(dir)
}

/// Live-socket score. A second process queries the session over its `.sock`.
pub fn score(request: LookRequest<'_>) -> Result<i64, LookError> {
    let _ = request.grok_home;
    match listen::score_over_socket(request.xdg_runtime_dir, request.session_id) {
        Ok(score) => Ok(score),
        Err(err)
            if err.kind() == io::ErrorKind::NotFound
                || err.kind() == io::ErrorKind::ConnectionRefused =>
        {
            if live_meta(request.session_id).is_some() {
                Ok(0)
            } else {
                Err(LookError::NoSession {
                    session_id: request.session_id.to_owned(),
                })
            }
        }
        Err(err) => Err(LookError::Io(err)),
    }
}

/// Live-socket nested-agent list. A second process queries the session over its `.sock`.
pub fn subagents(request: LookRequest<'_>) -> Result<SubagentsSnapshot, LookError> {
    let _ = request.grok_home;
    match listen::subagents_over_socket(request.xdg_runtime_dir, request.session_id) {
        Ok(snapshot) => Ok(snapshot),
        Err(err)
            if err.kind() == io::ErrorKind::NotFound
                || err.kind() == io::ErrorKind::ConnectionRefused =>
        {
            if live_meta(request.session_id).is_some() {
                Ok(SubagentsSnapshot::default())
            } else {
                Err(LookError::NoSession {
                    session_id: request.session_id.to_owned(),
                })
            }
        }
        Err(err) => Err(LookError::Io(err)),
    }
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
        let fields = listen::query_session_over_socket(xdg_runtime_dir, stem).ok();
        let meta = fields.is_none().then(|| listen::live_meta(stem)).flatten();
        rows.push(BusSessionRow {
            id: stem.to_owned(),
            title: fields
                .as_ref()
                .and_then(|f| f.title.clone())
                .or_else(|| meta.as_ref().and_then(|m| m.title.clone())),
            act_armed: fields
                .as_ref()
                .map(|f| f.act_armed)
                .or_else(|| meta.as_ref().map(|m| m.act_armed))
                .unwrap_or(false),
            connected_client: fields
                .as_ref()
                .and_then(|f| f.connected_client.clone())
                .or_else(|| meta.as_ref().and_then(|m| m.connected_client.clone())),
            binary_version: fields
                .as_ref()
                .map(|f| f.binary_version.clone())
                .or_else(|| meta.as_ref().map(|m| m.binary_version.clone()))
                .unwrap_or_default(),
            binary_built_at: fields
                .as_ref()
                .map(|f| f.binary_built_at.clone())
                .or_else(|| meta.as_ref().map(|m| m.binary_built_at.clone()))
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

#[cfg(all(test, unix))]
mod wave1_live_socket_tests {
    use super::*;
    use crate::session_bus::listen::{
        BindRequest, SessionLayer, SessionLookState, TranscriptTurn, TurnSummary,
        bind_session_socket, set_session_act_armed, set_session_connected_client,
        transcript_over_socket, unregister_live,
    };
    use std::path::PathBuf;

    /// sun_path is 108 bytes. Pin under `/tmp` with prefix `e` so a long
    /// `$TMPDIR` plus `.sock.<pid>.tmp` cannot overflow bind.
    fn unique_xdg() -> PathBuf {
        let dir = match tempfile::Builder::new().prefix("e").tempdir_in("/tmp") {
            Ok(dir) => dir,
            Err(_) => tempfile::Builder::new()
                .prefix("e")
                .tempdir()
                .expect("short xdg"),
        };
        dir.keep()
    }

    /// Short labels only. `unique_xdg` already unique-izes the runtime dir.
    /// pid + nanos in the session id overflowed Unix `SUN_LEN` on
    /// `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`.
    fn unique_session(label: &str) -> String {
        label.to_string()
    }

    fn bind_live(
        xdg: &std::path::Path,
        session_id: &str,
    ) -> crate::session_bus::listen::SessionListener {
        bind_session_socket(BindRequest {
            xdg_runtime_dir: xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind")
    }

    /// A second process listing sockets has no process-local `live_map`.
    /// `socket_rows` still reads `live_meta` (methods.rs) so these fields
    /// are empty after `unregister_live`.
    #[test]
    fn bus_sessions_reads_live_fields_from_session_socket_not_process_local_map() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        std::fs::create_dir_all(&grok_home).expect("home");
        let session_id = unique_session("wave1-sessions");
        let mut listener = bind_live(&xdg, &session_id);
        listener.set_title("Goldfish");
        listener.set_binary_identity("1.0.45 (deadbeef)", "2026-12-11T00:00:00Z");
        set_session_act_armed(&session_id, true).expect("armed");
        set_session_connected_client(&session_id, "e2e").expect("client");
        unregister_live(&session_id);

        let rows = bus_sessions(&BusListContext {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
        })
        .expect("list");
        let row = rows
            .iter()
            .find(|row| row.id == session_id)
            .expect("socket row");
        assert_eq!(
            row.title.as_deref(),
            Some("Goldfish"),
            "title must come from the live session over its .sock, not process-local live_map"
        );
        assert!(
            row.act_armed,
            "act_armed must come from the live session over its .sock"
        );
        assert_eq!(
            row.connected_client.as_deref(),
            Some("e2e"),
            "connected_client must come from the live session over its .sock"
        );
        assert_eq!(row.binary_version, "1.0.45 (deadbeef)");
        assert_eq!(row.binary_built_at, "2026-12-11T00:00:00Z");
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn look_over_socket_returns_session_look_state_after_live_map_is_empty() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        std::fs::create_dir_all(&grok_home).expect("home");
        let session_id = unique_session("wave1-look");
        let mut listener = bind_live(&xdg, &session_id);
        listener.set_look_state(SessionLookState {
            turns: vec![
                TurnSummary {
                    id: "t0".into(),
                    summary: "oldest-must-drop".into(),
                    started_at: None,
                },
                TurnSummary {
                    id: "t1".into(),
                    summary: "keep-1".into(),
                    started_at: None,
                },
                TurnSummary {
                    id: "t2".into(),
                    summary: "keep-2".into(),
                    started_at: None,
                },
                TurnSummary {
                    id: "t3".into(),
                    summary: "keep-3 <withheld:SECRET>".into(),
                    started_at: None,
                },
            ],
            goal: Some("wave1-goal".into()),
            plan: Some("wave1-plan".into()),
            pending_approval: Some("pending-wave1".into()),
            state: "idle".into(),
            ..SessionLookState::default()
        });
        unregister_live(&session_id);

        let state = look(LookRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
            session_id: &session_id,
        })
        .expect("look over the live socket");
        assert_eq!(state.goal.as_deref(), Some("wave1-goal"));
        assert_eq!(state.plan.as_deref(), Some("wave1-plan"));
        assert_eq!(state.pending_approval.as_deref(), Some("pending-wave1"));
        assert!(
            state
                .turns
                .iter()
                .any(|turn| turn.summary.contains("<withheld:SECRET>")),
            "<withheld:CLASS> must stay intact on the live-socket look body"
        );
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn transcript_over_socket_survives_empty_process_local_map() {
        let xdg = unique_xdg();
        let session_id = unique_session("wave1-transcript");
        let mut listener = bind_live(&xdg, &session_id);
        listener.set_transcript_turns(vec![
            TranscriptTurn {
                id: "t1".into(),
                text: "one".into(),
                started_at: None,
            },
            TranscriptTurn {
                id: "t2".into(),
                text: "keep-1 <withheld:SECRET>".into(),
                started_at: None,
            },
        ]);
        unregister_live(&session_id);

        let turns = transcript_over_socket(&xdg, &session_id, Some("t1"))
            .expect("transcript over the live socket");
        assert_eq!(turns.len(), 1);
        let turn = turns.first().expect("one remaining turn");
        assert_eq!(turn.id, "t2");
        assert_eq!(turn.text, "keep-1 <withheld:SECRET>");
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn resolve_over_socket_finds_titled_session_after_live_map_is_empty() {
        use crate::session_bus::resolve::{ResolveSession, resolve_name};

        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        std::fs::create_dir_all(&grok_home).expect("home");
        let session_id = unique_session("sess-resolve");
        let mut listener = bind_live(&xdg, &session_id);
        listener.set_title("Goldfish");
        unregister_live(&session_id);
        let rows = bus_sessions(&BusListContext {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
        })
        .expect("sessions");
        let sessions: Vec<ResolveSession> = rows
            .iter()
            .map(|row| ResolveSession {
                session_id: row.id.clone(),
                registry_title: row.title.clone(),
                generated_title: None,
                session_summary: None,
                cwd: String::new(),
            })
            .collect();
        let hit = resolve_name("Goldfish", &sessions)
            .expect("resolve must read the live title over the socket after live_map is empty");
        assert_eq!(hit.session_id, session_id);
    }

    #[test]
    fn score_over_socket_survives_empty_process_local_map() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        std::fs::create_dir_all(&grok_home).expect("home");
        let session_id = unique_session("sess-score");
        let _listener = bind_live(&xdg, &session_id);
        unregister_live(&session_id);
        score(LookRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
            session_id: &session_id,
        })
        .expect("score must query the live session over its socket");
    }

    #[test]
    fn subagents_over_socket_survives_empty_process_local_map() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        std::fs::create_dir_all(&grok_home).expect("home");
        let session_id = unique_session("sess-subagents");
        let _listener = bind_live(&xdg, &session_id);
        unregister_live(&session_id);
        subagents(LookRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
            session_id: &session_id,
        })
        .expect("subagents must query the live session over its socket");
    }

    #[test]
    fn owns_over_socket_survives_empty_process_local_map() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        std::fs::create_dir_all(&grok_home).expect("home");
        let session_id = unique_session("wave1-owns");
        let mut listener = bind_live(&xdg, &session_id);
        listener.set_write_paths(SessionLayer::L1, &["src/foo.rs"]);
        unregister_live(&session_id);

        let layer = owns(OwnsRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
            session_id: &session_id,
            path: std::path::Path::new("src/foo.rs"),
        })
        .expect("owns over the live socket");
        assert_eq!(
            layer,
            SessionLayer::L1,
            "live session still owns the path over its .sock"
        );
        drop(listener);
        let _ = std::fs::remove_dir_all(&xdg);
    }
}

#[cfg(test)]
mod bus_plan_tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    const OLDER_ULID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    const NEWER_ULID: &str = "01M9RC9A7JSZTJMY5H34SN6RBA";

    struct PlanFixture {
        xdg: TempDir,
        grok_home: TempDir,
        session_id: String,
        session_dir: PathBuf,
    }

    fn is_crockford_ulid(text: &str) -> bool {
        crate::session::plan_file::is_crockford_ulid(text)
    }

    fn is_plan_ulid_basename(name: &str) -> bool {
        crate::session::plan_file::is_plan_ulid_basename(name)
    }

    fn plan_ulid_basenames(dir: &Path) -> Vec<String> {
        let mut names = Vec::new();
        for entry in fs::read_dir(dir).expect("session dir") {
            let name = entry.expect("entry").file_name();
            let name = name.to_string_lossy();
            if is_plan_ulid_basename(&name) {
                names.push(name.into_owned());
            }
        }
        names.sort();
        names
    }

    fn set_mtime(path: &Path, newer: bool) {
        let now = std::time::SystemTime::now();
        let time = if newer {
            now + std::time::Duration::from_secs(2)
        } else {
            now - std::time::Duration::from_secs(120)
        };
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open for mtime")
            .set_modified(time)
            .expect("set mtime");
    }

    fn write_plan_mode_json(dir: &Path, plan_file: &str) {
        fs::write(
            dir.join("plan_mode.json"),
            format!(r#"{{"plan_file":"{plan_file}"}}"#),
        )
        .expect("plan_mode.json");
    }

    fn short_temp(label: &'static str) -> TempDir {
        match tempfile::Builder::new().prefix("e").tempdir_in("/tmp") {
            Ok(dir) => dir,
            Err(_) => tempfile::Builder::new().prefix("e").tempdir().expect(label),
        }
    }

    /// Short labels only. `short_temp` already unique-izes the runtime dir.
    /// pid + nanos in the session id overflowed Unix `SUN_LEN` on
    /// `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`.
    fn unique_session(label: &str) -> String {
        label.to_string()
    }

    fn plan_fixture() -> PlanFixture {
        assert!(is_crockford_ulid(OLDER_ULID));
        assert!(is_crockford_ulid(NEWER_ULID));
        assert!(NEWER_ULID > OLDER_ULID, "ULID string order is time order");
        let xdg = short_temp("xdg");
        let grok_home = short_temp("grok home");
        let session_id = unique_session("bus-plan");
        let session_dir = grok_home
            .path()
            .join("sessions")
            .join("%2Ftmp%2Fworkspace")
            .join(&session_id);
        fs::create_dir_all(&session_dir).expect("session dir");
        PlanFixture {
            xdg,
            grok_home,
            session_id,
            session_dir,
        }
    }

    fn look_request(fx: &PlanFixture) -> LookRequest<'_> {
        LookRequest {
            xdg_runtime_dir: fx.xdg.path(),
            grok_home: fx.grok_home.path(),
            session_id: &fx.session_id,
        }
    }

    #[test]
    fn bus_plan_reads_newest_plan_ulid_file_when_plan_md_is_missing() {
        let fx = plan_fixture();
        let plan_md = fx.session_dir.join("plan.md");
        assert!(!plan_md.exists(), "fixture must not have a plan.md file");
        let older_path = fx.session_dir.join(format!("plan-{OLDER_ULID}.md"));
        let newer_path = fx.session_dir.join(format!("plan-{NEWER_ULID}.md"));
        fs::write(&older_path, "older ulid plan body\n").expect("older ulid plan");
        fs::write(&newer_path, "newest ulid plan body\n").expect("newer ulid plan");
        fs::write(
            fx.session_dir.join("plan-not-a-ulid.md"),
            "decoy must not win\n",
        )
        .expect("non-Crockford decoy");

        let (path, body) = plan(look_request(&fx));
        assert_eq!(
            path, newer_path,
            "plan() must read the maximum plan-<26 Crockford ULID chars>.md basename when plan.md is missing"
        );
        assert_eq!(body, "newest ulid plan body\n");
    }

    #[test]
    fn bus_plan_reads_plan_md_in_older_sessions() {
        let fx = plan_fixture();
        let plan_md = fx.session_dir.join("plan.md");
        let ulid_path = fx.session_dir.join(format!("plan-{NEWER_ULID}.md"));
        fs::write(&plan_md, "legacy plan.md body\n").expect("plan.md");
        fs::write(&ulid_path, "newer ulid plan body\n").expect("ulid plan");
        set_mtime(&plan_md, false);
        set_mtime(&ulid_path, true);

        let (path, body) = plan(look_request(&fx));
        assert_eq!(
            path, ulid_path,
            "when plan.md exists and a ULID plan file is newer, plan() must use the newest mtime"
        );
        assert_eq!(body, "newer ulid plan body\n");
    }

    #[test]
    fn bus_plan_reads_newer_ulid_when_older_plan_md_exists_without_plan_file() {
        let fx = plan_fixture();
        let plan_md = fx.session_dir.join("plan.md");
        let ulid_path = fx.session_dir.join(format!("plan-{NEWER_ULID}.md"));
        fs::write(&plan_md, "older plan.md body\n").expect("plan.md");
        fs::write(&ulid_path, "newer ulid plan body\n").expect("ulid plan");
        set_mtime(&plan_md, false);
        set_mtime(&ulid_path, true);
        assert!(
            !fx.session_dir.join("plan_mode.json").exists(),
            "fixture must not name a plan_file"
        );

        let (path, body) = plan(look_request(&fx));
        assert_eq!(
            path, ulid_path,
            "without plan_file in plan_mode.json, the newest mtime among plan.md and plan-<ulid>.md wins"
        );
        assert_eq!(body, "newer ulid plan body\n");
    }

    #[test]
    fn bus_plan_reads_ulid_named_in_plan_mode_json() {
        let fx = plan_fixture();
        let plan_md = fx.session_dir.join("plan.md");
        let ulid_name = format!("plan-{OLDER_ULID}.md");
        let ulid_path = fx.session_dir.join(&ulid_name);
        fs::write(&ulid_path, "json named ulid body\n").expect("ulid plan");
        fs::write(&plan_md, "newer plan.md must not beat json\n").expect("plan.md");
        set_mtime(&ulid_path, false);
        set_mtime(&plan_md, true);
        write_plan_mode_json(&fx.session_dir, &ulid_name);

        let (path, body) = plan(look_request(&fx));
        assert_eq!(
            path, ulid_path,
            "plan_mode.json plan_file basename must win even when plan.md is newer"
        );
        assert_eq!(body, "json named ulid body\n");
    }

    #[test]
    fn bus_plan_does_not_mint_a_ulid_when_the_session_dir_is_missing() {
        let xdg = short_temp("xdg");
        let grok_home = short_temp("grok home");
        let session_id = unique_session("bus-plan-missing");
        let sessions = grok_home.path().join("sessions");
        fs::create_dir_all(&sessions).expect("sessions");
        let session_dir = sessions.join(&session_id);
        assert!(
            !session_dir.exists(),
            "fixture must not create the session directory"
        );

        let (path, body) = plan(LookRequest {
            xdg_runtime_dir: xdg.path(),
            grok_home: grok_home.path(),
            session_id: &session_id,
        });

        assert_eq!(
            path,
            session_dir.join("plan.md"),
            "when the session directory is missing, the chosen path is plan.md"
        );
        assert!(
            body.is_empty(),
            "empty body is allowed when no plan file exists"
        );
        assert!(
            !session_dir.exists(),
            "plan() must not create the session directory or mint a ULID"
        );
    }

    #[test]
    fn bus_plan_does_not_mint_a_ulid() {
        let fx = plan_fixture();
        assert!(
            !fx.session_dir.join("plan.md").is_file(),
            "fixture has no plan file"
        );
        let before = plan_ulid_basenames(&fx.session_dir);
        assert!(before.is_empty(), "fixture must not start with a ULID plan");

        let (path, body) = plan(look_request(&fx));

        assert_eq!(
            path,
            fx.session_dir.join("plan.md"),
            "when no plan file exists, the chosen path is plan.md"
        );
        assert!(
            body.is_empty(),
            "empty body is allowed when no plan file exists"
        );
        let after = plan_ulid_basenames(&fx.session_dir);
        assert!(
            after.is_empty(),
            "plan() must not mint a ULID or create a new plan-<ulid>.md"
        );
    }

    /// Named contract: `plan_inventory` lists concurrent `session_plans`
    /// identities, including `github_issue` and `github_pr` (`None` until
    /// recorded). Does not call `gh`. Does not invent issue numbers.
    #[test]
    fn plan_inventory_lists_concurrent_identities_and_github_fields() {
        let fx = plan_fixture();
        let db = fx.grok_home.path().join(crate::grok_oss::GROK_OSS_DB_FILE);
        let store = crate::grok_oss::open_at(&db).expect("open grok_oss.db");
        store
            .upsert_session_plan(
                &fx.session_id,
                crate::grok_oss::SESSION_PLAN_IDENTITY,
                Some("primary"),
                "# Primary plan\n",
                false,
                "[]",
            )
            .expect("store primary identity");
        store
            .upsert_session_plan(
                &fx.session_id,
                crate::grok_oss::SECONDARY_PLAN_IDENTITY,
                Some("secondary"),
                "# Secondary Isolated Preview\n",
                true,
                "[]",
            )
            .expect("store secondary identity");
        drop(store);
        fs::write(
            fx.session_dir.join(crate::grok_oss::SESSION_PLAN_IDENTITY),
            "# Primary plan\n",
        )
        .expect("primary plan file");
        fs::write(
            fx.session_dir
                .join(crate::grok_oss::SECONDARY_PLAN_IDENTITY),
            "# Secondary Isolated Preview\n",
        )
        .expect("secondary Isolated Preview file");

        let entries = plan_inventory(look_request(&fx));
        let identities: Vec<&str> = entries.iter().map(|e| e.identity.as_str()).collect();
        assert!(
            identities.contains(&crate::grok_oss::SESSION_PLAN_IDENTITY)
                && identities.contains(&crate::grok_oss::SECONDARY_PLAN_IDENTITY),
            "plan_inventory must return both stored identities; got {identities:?}"
        );
        assert_eq!(
            entries.len(),
            2,
            "plan_inventory must list exactly the two stored identities; got {identities:?}"
        );
        for entry in &entries {
            let _issue: &Option<String> = &entry.github_issue;
            let _pr: &Option<String> = &entry.github_pr;
            assert!(
                entry.github_issue.is_none() && entry.github_pr.is_none(),
                "github_issue and github_pr stay None until recorded; got issue={:?} pr={:?}",
                entry.github_issue,
                entry.github_pr
            );
            assert!(
                entry.path.ends_with(&entry.identity),
                "path must be the session plan file for this identity; got {}",
                entry.path.display()
            );
        }
        let secondary = entries
            .iter()
            .find(|e| e.identity == crate::grok_oss::SECONDARY_PLAN_IDENTITY)
            .expect("secondary identity");
        assert!(
            secondary.dock_open,
            "secondary Isolated Preview dock_open must round-trip"
        );
    }

    /// Named contract: `plan` returns the newest `dock_open` descriptive
    /// soft plan, not a stale resolved `plan_mode.json` pin
    /// (`state` Inactive, `plan_decision_resolved` true).
    #[test]
    fn bus_plan_returns_newest_open_soft_plan_over_stale_resolved_plan_mode_pin() {
        let fx = plan_fixture();
        let old_name = format!("plan-{OLDER_ULID}.md");
        let new_name = format!("implement-three-updates-{NEWER_ULID}.md");
        let old_path = fx.session_dir.join(&old_name);
        let new_path = fx.session_dir.join(&new_name);
        fs::write(&old_path, "stale resolved plan body\n").expect("older resolved plan");
        fs::write(&new_path, "newest open soft plan body\n").expect("newer open soft plan");
        set_mtime(&old_path, false);
        set_mtime(&new_path, true);
        fs::write(
            fx.session_dir.join("plan_mode.json"),
            format!(
                r#"{{"state":"Inactive","was_previously_active":true,"reminder_count":0,"pending_exit_reminder":false,"awaiting_plan_approval":false,"plan_decision_resolved":true,"plan_file":"{old_name}"}}"#
            ),
        )
        .expect("stale resolved plan_mode.json");

        let db = fx.grok_home.path().join(crate::grok_oss::GROK_OSS_DB_FILE);
        let store = crate::grok_oss::open_at(&db).expect("open grok_oss.db");
        store
            .upsert_session_plan(
                &fx.session_id,
                &old_name,
                Some("stale resolved"),
                "stale resolved plan body\n",
                false,
                "[]",
            )
            .expect("store stale resolved identity");
        store
            .upsert_session_plan(
                &fx.session_id,
                &new_name,
                Some("implement three updates"),
                "newest open soft plan body\n",
                true,
                "[]",
            )
            .expect("store newer open soft identity");
        drop(store);

        let (path, body) = plan(look_request(&fx));
        assert_eq!(
            path, new_path,
            "plan() must return the newest dock_open descriptive soft plan over a stale Inactive resolved plan_mode.json pin"
        );
        assert_eq!(
            body, "newest open soft plan body\n",
            "plan() body must be the newest dock_open soft plan, not the stale resolved pin"
        );
    }
}

#[cfg(test)]
#[path = "soft_plan_look_controls_tests.rs"]
mod soft_plan_look_controls_tests;
