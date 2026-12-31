//! Live L1 look for `grok-oss eyes` over the session bus.
//!
//! When an L1 session-bus socket exists, look/expect/score read that bus
//! snapshot. Screen calls the bus screen client. They do not load
//! `eyes/live.json` as the live L1 source. Type, key, touch, and scroll call
//! `act::*` when `[bus] allow_act` is true. They fail closed with `act_disabled`
//! when `allow_act` is false. When no L1 socket exists, screen fails with
//! `error: no_session` and does not start a PTY. Other verbs use a labeled PTY
//! simulation at `eyes/session.json`. Look does not call the model.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::session::{EyesError, EyesSession, apply};
use crate::app::cli::EyesCommand;
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{SessionLayer, send_screen_request};
use xai_grok_shell::session_bus::methods::{
    BusListContext, LookRequest, SessionLookState, bus_sessions, look as bus_look,
};
use xai_grok_shell::session_bus::screen::{ScreenRequest, encode_screen_ok_toon};

/// Session kind for a live-leader look (`eyes-live-leader`).
pub(super) const LIVE_KIND: &str = "eyes-live-leader";

static ACT_ORIGIN_SEQ: AtomicU64 = AtomicU64::new(0);

/// Counts whether look started a second grok-oss or opened a PTY.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct SpawnProbe {
    pub grok_oss_spawns: u32,
    pub pty_opens: u32,
}

pub(super) fn run_in(grok_home: &Path, command: &EyesCommand) -> Result<(), EyesError> {
    let mut probe = SpawnProbe::default();
    run_in_with_probe(grok_home, command, &mut probe)
}

pub(super) fn run_in_with_probe(
    grok_home: &Path,
    command: &EyesCommand,
    probe: &mut SpawnProbe,
) -> Result<(), EyesError> {
    if let EyesCommand::Screen { ansi, png, ocr } = command {
        let Some(session_id) = first_l1_session_id(grok_home)? else {
            return Err(EyesError::new("error: no_session"));
        };
        let result = run_bus_screen(&session_id, *ansi, png.as_deref(), *ocr);
        probe.grok_oss_spawns = probe
            .grok_oss_spawns
            .saturating_add(super::session::take_grok_oss_spawns());
        return result;
    }
    if let Some((session_id, state)) = live_l1_bus_snapshot(grok_home)? {
        return run_bus_client(grok_home, &session_id, state, command, probe);
    }
    let session_path = super::session::pty_session_path(grok_home);
    if !session_path.is_file() {
        probe.pty_opens = probe.pty_opens.saturating_add(1);
    }
    super::session::run_at(&session_path, command)?;
    probe.grok_oss_spawns = probe
        .grok_oss_spawns
        .saturating_add(super::session::take_grok_oss_spawns());
    Ok(())
}

fn xdg_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Live L1 look via the session-bus client. Sockets without look state are skipped.
/// This does not key on `leader.sock`.
fn live_l1_bus_snapshot(grok_home: &Path) -> Result<Option<(String, SessionLookState)>, EyesError> {
    let Some(xdg) = xdg_runtime_dir() else {
        return Ok(None);
    };
    let rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: &xdg,
        grok_home,
    })
    .map_err(|err| EyesError::new(format!("eyes bus sessions: {err}")))?;
    for row in rows {
        if let Ok(state) = bus_look(LookRequest {
            xdg_runtime_dir: &xdg,
            grok_home,
            session_id: &row.id,
        }) {
            return Ok(Some((row.id, state)));
        }
    }
    Ok(None)
}

/// First live session-bus socket. Screen does not require look state.
fn first_l1_session_id(grok_home: &Path) -> Result<Option<String>, EyesError> {
    let Some(xdg) = xdg_runtime_dir() else {
        return Ok(None);
    };
    let rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: &xdg,
        grok_home,
    })
    .map_err(|err| EyesError::new(format!("eyes bus sessions: {err}")))?;
    Ok(rows.into_iter().next().map(|row| row.id))
}

/// Read-only `screen` over the session bus. Does not start a PTY.
fn run_bus_screen(
    session_id: &str,
    ansi: bool,
    png: Option<&Path>,
    ocr: bool,
) -> Result<(), EyesError> {
    let Some(xdg) = xdg_runtime_dir() else {
        return Err(EyesError::new("error: no_session"));
    };
    let request = ScreenRequest {
        ansi,
        png: png.map(Path::to_path_buf),
        subagent: None,
        ocr,
    };
    match send_screen_request(&xdg, session_id, &request) {
        Ok(reply) => {
            super::emit_eyes_output(&encode_screen_ok_toon(&reply));
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            Err(EyesError::new(format!("error: {err}")))
        }
        Err(_) => Err(EyesError::new("error: no_session")),
    }
}

fn run_bus_client(
    grok_home: &Path,
    session_id: &str,
    state: SessionLookState,
    command: &EyesCommand,
    probe: &mut SpawnProbe,
) -> Result<(), EyesError> {
    let result = match command {
        EyesCommand::Look | EyesCommand::Expect { .. } | EyesCommand::Score => {
            run_bus_look(state, command)
        }
        EyesCommand::Screen { ansi, png, ocr } => {
            run_bus_screen(session_id, *ansi, png.as_deref(), *ocr)
        }
        EyesCommand::Type { text } => run_bus_act(grok_home, session_id, "type", &text.join(" ")),
        EyesCommand::Key { key } => run_bus_act(grok_home, session_id, "key", key),
        EyesCommand::Touch { label } => run_bus_act(grok_home, session_id, "touch", label),
        EyesCommand::Scroll { lines } => {
            run_bus_act(grok_home, session_id, "scroll", &lines.to_string())
        }
    };
    probe.grok_oss_spawns = probe
        .grok_oss_spawns
        .saturating_add(super::session::take_grok_oss_spawns());
    result
}

fn fail_closed_act(grok_home: &Path) -> Result<(), EyesError> {
    if !load_bus_config(grok_home).allow_act {
        return Err(EyesError::new("act_disabled"));
    }
    Ok(())
}

fn run_bus_act(
    grok_home: &Path,
    session_id: &str,
    method: &str,
    text: &str,
) -> Result<(), EyesError> {
    fail_closed_act(grok_home)?;
    let xdg = xdg_runtime_dir().ok_or_else(|| EyesError::new("XDG_RUNTIME_DIR is not set"))?;
    let state_home = xdg_state_home().ok_or_else(|| EyesError::new("XDG_STATE_HOME is not set"))?;
    let client = bus_client_name();
    let origin_id = next_act_origin(method);
    let request = ActRequest {
        xdg_runtime_dir: &xdg,
        grok_home,
        xdg_state_home: &state_home,
        session_id,
        client: &client,
        origin_id: &origin_id,
        text,
        target_layer: SessionLayer::L1,
    };
    let accepted = match method {
        "type" => act::type_text(request),
        "key" => act::key(request),
        "touch" => act::touch(request),
        "scroll" => act::scroll(request),
        _ => return Err(EyesError::new("eyes act over the session bus is not wired")),
    };
    accepted
        .map(|_| ())
        .map_err(|err| EyesError::new(err.to_string()))
}

fn xdg_state_home() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn bus_client_name() -> String {
    std::env::var("GROK_BUS_CLIENT")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "eyes".to_string())
}

fn next_act_origin(method: &str) -> String {
    let seq = ACT_ORIGIN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("eyes-{method}-{}-{seq}", std::process::id())
}

fn run_bus_look(state: SessionLookState, command: &EyesCommand) -> Result<(), EyesError> {
    let mut session = eyes_session_from_bus(state)?;
    let printed = apply(&mut session, command)?;
    super::emit_eyes_output(&printed);
    Ok(())
}

/// Map session-bus look (goal/plan/todos) to composer/plan/queue. Transcript stays empty.
fn eyes_session_from_bus(state: SessionLookState) -> Result<EyesSession, EyesError> {
    let queue = state.todos;
    let prompt_was_queued = !queue.is_empty();
    let plan: Vec<String> = state.plan.into_iter().collect();
    let value = serde_json::json!({
        "kind": LIVE_KIND,
        "pty_name": "live-leader",
        "status": "Idle",
        "ready": true,
        "composer": state.goal.unwrap_or_default(),
        "focus": "composer",
        "caret": true,
        "queue": queue,
        "prompt_was_queued": prompt_was_queued,
        "transcript": [],
        "transcript_origin": 0,
        "plan": plan,
        "plan_origin": 0,
        "controls": [
            {"id": "plan-revise", "label": "revise"},
            {"id": "plan-comment", "label": "comment"},
            {"id": "plan-exit", "label": "exit"}
        ],
        "last_touch": null
    });
    serde_json::from_value(value).map_err(|error| {
        EyesError::new(format!(
            "eyes bus look could not map onto a session: {error}"
        ))
    })
}
