//! Bind the live L1 session-bus socket and publish title, look, transcript, and owns.
//!
//! `LiveMeta` title is in-process. A second `grok-oss bus` process lists
//! sockets under `$XDG_RUNTIME_DIR/grok-oss` and fills titles from disk.
//! CLI `look` reads `look.ok` from listener-held `SessionLookState`.
//! CLI `transcript` / `owns` read listener-held turns and write-paths.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use crate::acp::tracker::TurnActivity;
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{
    AcceptedBus, BindError, BindRequest, PendingSocketAct, PendingSocketExpect, SessionLayer,
    SessionListener, SessionLookState, TranscriptTurn, TurnSummary, bind_session_socket,
    bus_prompt_text, set_session_act_armed, set_session_connected_identity,
    set_session_screen_viewport, set_stored_tui_ocr_encoder, set_stored_tui_png_encoder,
    update_session_connected_label,
};
use xai_grok_shell::session_bus::look_contract::clip_last_line;
#[cfg(not(test))]
use xai_grok_shell::session_bus::maybe_flush_outbox;
use xai_grok_shell::session_bus::{
    BgCommandRow, ClientIdentityCache, ConsiderLookChange, DescendantRow, EmitSessionEnd,
    IDENTITY_CACHE_MIN_INTERVAL, SubagentsSnapshot, consider_look_change, descendant_layer,
    emit_session_end, occupancy_path_is_nested, should_skip_ingest,
};
use xai_grok_tools::implementations::editor_infra::format_soft_assignment_reminder;

use super::agent::{BgTaskState, BgTaskStatus};
use super::agent_view::AgentView;
use super::app_view::AppView;
use super::subagent::SubagentInfo;

#[derive(Clone)]
struct IngestSessionCtx {
    is_child: bool,
    occupancy: Option<PathBuf>,
    turn_id: Option<String>,
    session_title: Option<String>,
    plan_path: Option<String>,
    state: String,
    prev_state: String,
    pending_approval: Option<String>,
}

thread_local! {
    static LISTENERS: RefCell<HashMap<String, SessionListener>> = RefCell::new(HashMap::new());
    static PREV_LOOK: RefCell<HashMap<String, SessionLookState>> = RefCell::new(HashMap::new());
    static LAST_LOOK_ACTIVITY: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static INGEST_CTX: RefCell<HashMap<String, IngestSessionCtx>> = RefCell::new(HashMap::new());
    static IDENTITY_CACHES: RefCell<HashMap<String, ClientIdentityCache>> =
        RefCell::new(HashMap::new());
    static BUS_ACT_SESSION: RefCell<Option<String>> = const { RefCell::new(None) };
    static BUS_ACT_CHILD: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn identity_cache_interval() -> Duration {
    if cfg!(test) {
        Duration::ZERO
    } else {
        IDENTITY_CACHE_MIN_INTERVAL
    }
}

pub(crate) fn publish_live_sessions(app: &AppView) {
    let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
        return;
    };
    LISTENERS.with(|cell| {
        let mut map = cell.borrow_mut();
        for agent in app.agents.values() {
            let Some(id) = agent.session.session_id.as_ref() else {
                continue;
            };
            let id = id.to_string();
            if !map.contains_key(&id) {
                match bind_session_socket(BindRequest {
                    xdg_runtime_dir: &xdg,
                    session_id: &id,
                    layer: SessionLayer::L1,
                }) {
                    Ok(listener) => {
                        map.insert(id.clone(), listener);
                        ensure_stored_tui_png_encoder();
                        // One-shot `/rebuild` restore.
                        if agent.bus_arm.is_armed()
                            && agent.bus_arm.connected_session() == Some(id.as_str())
                            && let (Some(client_id), Some(display)) = (
                                agent.bus_arm.connected_client_id(),
                                agent.bus_arm.connected_client(),
                            )
                        {
                            let _ = set_session_connected_identity(&id, client_id, display);
                        }
                    }
                    Err(err) => {
                        if matches!(&err, BindError::LiveSocketLockHeld { .. }) {
                            break;
                        }
                        tracing::warn!(error = %err, session_id = %id, "session-bus bind failed");
                        continue;
                    }
                }
            }
            let title = agent
                .display_name
                .as_deref()
                .or(agent.generated_session_title.as_deref())
                .map(str::trim)
                .filter(|t| !t.is_empty());
            let next_look = look_state_from_agent(agent);
            if let Some(listener) = map.get_mut(&id) {
                if let Some(title) = title {
                    listener.set_title(title);
                }
                listener.set_look_state(next_look.clone());
                listener.set_transcript_turns(transcript_turns_from_agent(agent));
                publish_write_paths(listener, agent);
            }
            ingest_look_if_changed(agent, &next_look);
        }
        // A session replaced inside this process (a new session in the same
        // agent view, or a closed agent) must not keep its socket: dropping
        // the listener closes it and unlinks the socket file (#301).
        let current: std::collections::HashSet<String> = app
            .agents
            .values()
            .filter_map(|agent| agent.session.session_id.as_ref().map(|id| id.to_string()))
            .collect();
        let replaced: Vec<String> = map
            .keys()
            .filter(|id| !current.contains(id.as_str()))
            .cloned()
            .collect();
        for id in &replaced {
            map.remove(id);
            PREV_LOOK.with(|prev| {
                prev.borrow_mut().remove(id);
            });
            LAST_LOOK_ACTIVITY.with(|prev| {
                prev.borrow_mut().remove(id);
            });
            INGEST_CTX.with(|ctx| {
                ctx.borrow_mut().remove(id);
            });
            IDENTITY_CACHES.with(|caches| {
                caches.borrow_mut().remove(id);
            });
            forget_session_screen_cache(id);
        }
    });
}

/// True when this TUI process holds at least one session-bus listener.
#[must_use]
pub(crate) fn has_bound_listeners() -> bool {
    LISTENERS.with(|cell| !cell.borrow().is_empty())
}

fn last_presented_map() -> &'static Mutex<HashMap<String, Arc<ratatui::buffer::Buffer>>> {
    static LAST_PRESENTED: OnceLock<Mutex<HashMap<String, Arc<ratatui::buffer::Buffer>>>> =
        OnceLock::new();
    LAST_PRESENTED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn last_presented_refresh_map() -> &'static Mutex<HashSet<String>> {
    static LAST_PRESENTED_REFRESH: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    LAST_PRESENTED_REFRESH.get_or_init(|| Mutex::new(HashSet::new()))
}

#[derive(Clone, PartialEq, Eq)]
struct LastPresentedEpoch {
    turn_running: bool,
    prompt_id: Option<String>,
}

fn last_presented_epoch_map() -> &'static Mutex<HashMap<String, LastPresentedEpoch>> {
    static LAST_PRESENTED_EPOCH: OnceLock<Mutex<HashMap<String, LastPresentedEpoch>>> =
        OnceLock::new();
    LAST_PRESENTED_EPOCH.get_or_init(|| Mutex::new(HashMap::new()))
}

fn last_presented_epoch(session_id: &str) -> Option<LastPresentedEpoch> {
    last_presented_epoch_map()
        .lock()
        .ok()
        .and_then(|map| map.get(session_id).cloned())
}

fn record_last_presented_epoch(session_id: &str, agent: &AgentView) {
    if session_id.is_empty() {
        return;
    }
    if let Ok(mut map) = last_presented_epoch_map().lock() {
        map.insert(
            session_id.to_owned(),
            LastPresentedEpoch {
                turn_running: agent.session.state.is_turn_running(),
                prompt_id: agent.session.current_prompt_id.clone(),
            },
        );
    }
}

fn forget_last_presented_epoch(session_id: &str) {
    if let Ok(mut map) = last_presented_epoch_map().lock() {
        map.remove(session_id);
    }
}

/// Isolated Preview leftover must not auto-request the extra last-presented
/// store. Exclusive covering still requests it on its own path.
fn leftover_isolated_preview_skips_submit_last_presented_refresh(agent: &AgentView) -> bool {
    if agent.exclusive_covering_is_open() {
        return false;
    }
    agent.isolated_preview_shows_secondary_plan
        || agent.docked_soft_plan_identity().is_some()
        || agent.is_plan_viewer()
}

/// Generic bus type --submit starts a turn after a Welcome / idle paint.
/// Arm one extra last-presented store so the bus screen is not that paint.
/// Silent-thinking ticks after the first thinking viewport stay blocked.
fn maybe_arm_last_presented_refresh_after_generic_submit(app: &AppView) {
    for agent in app.agents.values() {
        if leftover_isolated_preview_skips_submit_last_presented_refresh(agent) {
            continue;
        }
        if !agent.session.state.is_turn_running() {
            continue;
        }
        let Some(id) = agent.session.session_id.as_ref() else {
            continue;
        };
        let id = id.to_string();
        if id.is_empty() || last_presented_missing(&id) || last_presented_refresh_pending(&id) {
            continue;
        }
        let already_for_this_turn = last_presented_epoch(&id).is_some_and(|epoch| {
            epoch.turn_running && epoch.prompt_id == agent.session.current_prompt_id
        });
        if already_for_this_turn {
            continue;
        }
        request_last_presented_refresh(&id);
    }
}

/// Exclusive `/plan` Enter while TurnRunning, exclusive covering /
/// `plan_ready` park, and generic bus type --submit each request one extra
/// last-presented store so `bus screen` is not leftover Isolated Preview or
/// the Welcome paint. Isolated Preview leftover does not request this extra
/// store.
pub(crate) fn request_last_presented_refresh(session_id: &str) {
    if session_id.is_empty() {
        return;
    }
    if let Ok(mut set) = last_presented_refresh_map().lock() {
        set.insert(session_id.to_owned());
    }
}

fn last_presented_refresh_pending(session_id: &str) -> bool {
    if session_id.is_empty() {
        return false;
    }
    last_presented_refresh_map()
        .lock()
        .ok()
        .is_some_and(|set| set.contains(session_id))
}

fn take_last_presented_refresh(session_id: &str) {
    if session_id.is_empty() {
        return;
    }
    if let Ok(mut set) = last_presented_refresh_map().lock() {
        set.remove(session_id);
    }
}

fn any_live_session_last_presented_refresh(app: &AppView) -> bool {
    let Ok(set) = last_presented_refresh_map().lock() else {
        return false;
    };
    app.agents.values().any(|agent| {
        agent.session.session_id.as_ref().is_some_and(|id| {
            let id = id.to_string();
            !id.is_empty() && set.contains(&id)
        })
    })
}

/// On-demand PNG from the stored presented Buffer. Paint never calls this.
fn encode_stored_presented_png(
    session_id: &str,
    _viewport: &xai_grok_shell::session_bus::screen::ScreenViewport,
) -> Option<Vec<u8>> {
    let stored = last_presented_map().lock().ok()?.get(session_id).cloned()?;
    xai_grok_pager_render::tui_screenshot::encode_ratatui_buffer_as_png(stored.as_ref()).ok()
}

fn encode_stored_presented_ocr(
    session_id: &str,
    _viewport: &xai_grok_shell::session_bus::screen::ScreenViewport,
) -> Option<String> {
    let stored = last_presented_map().lock().ok()?.get(session_id).cloned()?;
    xai_grok_pager_render::tui_screenshot::ocr_ratatui_buffer_in_memory(stored.as_ref()).ok()
}

fn ensure_stored_tui_png_encoder() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        set_stored_tui_png_encoder(encode_stored_presented_png);
        set_stored_tui_ocr_encoder(encode_stored_presented_ocr);
    });
}

fn forget_session_screen_cache(session_id: &str) {
    if let Ok(mut presented) = last_presented_map().lock() {
        presented.remove(session_id);
    }
    take_last_presented_refresh(session_id);
    forget_last_presented_epoch(session_id);
    #[cfg(test)]
    {
        let mut work = eager_screen_work_counts()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        work.png.remove(session_id);
        work.ocr.remove(session_id);
    }
}

#[cfg(test)]
struct EagerScreenWorkCounts {
    png: HashMap<String, u64>,
    ocr: HashMap<String, u64>,
}

#[cfg(test)]
fn eager_screen_work_counts() -> &'static Mutex<EagerScreenWorkCounts> {
    static COUNTS: OnceLock<Mutex<EagerScreenWorkCounts>> = OnceLock::new();
    COUNTS.get_or_init(|| {
        Mutex::new(EagerScreenWorkCounts {
            png: HashMap::new(),
            ocr: HashMap::new(),
        })
    })
}

#[cfg(test)]
pub(crate) fn test_eager_png_encode_count(session_id: &str) -> u64 {
    eager_screen_work_counts()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .png
        .get(session_id)
        .copied()
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) fn test_eager_ocr_run_count(session_id: &str) -> u64 {
    eager_screen_work_counts()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ocr
        .get(session_id)
        .copied()
        .unwrap_or(0)
}

/// Paint never starts `bus-screen-encode`. Idle is immediate.
#[cfg(test)]
pub(crate) fn test_wait_screen_encode_idle(_timeout: Duration) -> bool {
    true
}

fn store_last_presented_buffer(session_id: &str, buffer: Arc<ratatui::buffer::Buffer>) {
    if session_id.is_empty() {
        return;
    }
    if let Ok(mut map) = last_presented_map().lock() {
        map.insert(session_id.to_owned(), buffer);
    }
}

/// Store a clone of the last presented TUI grid for `bus screen`.
///
/// Does not drain acts. Does not grab Wayland/X11.
/// Stores the lightweight Buffer and text rows only. PNG and OCR encode
/// when a client requests a screenshot / `--ocr`, not on this thread.
pub(crate) fn publish_last_presented_buffer(session_id: &str, buffer: &ratatui::buffer::Buffer) {
    if session_id.is_empty() {
        return;
    }
    ensure_stored_tui_png_encoder();
    store_last_presented_buffer(session_id, Arc::new(buffer.clone()));
    set_session_screen_viewport(
        session_id,
        super::bus_screen::viewport_from_buffer_inner(buffer, false, false),
    );
}

/// Last presented grid for `session_id`, if this TUI has painted one.
#[must_use]
pub(crate) fn last_presented_buffer_for(session_id: &str) -> Option<ratatui::buffer::Buffer> {
    last_presented_map()
        .lock()
        .ok()?
        .get(session_id)
        .map(|buffer| buffer.as_ref().clone())
}

fn last_presented_missing(session_id: &str) -> bool {
    if session_id.is_empty() {
        return true;
    }
    last_presented_map()
        .lock()
        .ok()
        .is_none_or(|map| !map.contains_key(session_id))
}

fn any_live_session_missing_last_presented(app: &AppView) -> bool {
    let Ok(map) = last_presented_map().lock() else {
        return true;
    };
    app.agents.values().any(|agent| {
        agent.session.session_id.as_ref().is_some_and(|id| {
            let id = id.to_string();
            !id.is_empty() && !map.contains_key(&id)
        })
    })
}

fn any_live_turn_running(app: &AppView) -> bool {
    app.agents
        .values()
        .any(|agent| agent.session.state.is_turn_running())
}

/// True when this event loop must not clone or store the last presented grid.
///
/// G8 midstream `GROK_SCROLL_LOG` finalize shares this loop with the 80ms
/// gap tick. A streaming turn paints before any wheel event, so
/// `has_active_stream` is still false. PTY cells have no session-bus
/// listener (`XDG_RUNTIME_DIR` unset), so encode-in-flight never arms.
///
/// Stream and a running turn are not hard skips when no live session has a
/// stored grid yet: ordinary `bus screen` is `no_presented` until one
/// snapshot is published. One clone; later paints stay blocked.
/// Exclusive `/plan` Enter while TurnRunning (GitHub #381), exclusive
/// covering / `plan_ready` park (GitHub #379), and generic bus type --submit
/// each request one extra store so `bus screen` is not leftover Isolated
/// Preview or the Welcome paint. Later paints stay blocked. Isolated Preview
/// leftover does not request that extra store.
/// Paint stores the lightweight Buffer only. PNG/OCR wait for `--png` / `--ocr`.
pub(crate) fn last_presented_store_blocked(app: &AppView) -> bool {
    if !has_bound_listeners() {
        return true;
    }
    let g8_busy = app.scroll_state.has_active_stream() || any_live_turn_running(app);
    if !g8_busy {
        return false;
    }
    maybe_arm_last_presented_refresh_after_generic_submit(app);
    if any_live_session_last_presented_refresh(app) {
        return false;
    }
    !any_live_session_missing_last_presented(app)
}

/// Publish the same presented grid under every live L1 session id.
///
/// Stores the Buffer after paint. Rows (no OCR/PNG) are written on this
/// thread so ordinary `bus screen` is not `no_presented` or a stale splash.
/// PNG/OCR encode on demand when a client requests a screenshot / `--ocr`,
/// never because a listener is bound. Callers must not evaluate
/// `last_presented_buffer()` until this is false.
pub(crate) fn publish_last_presented_from_app(app: &AppView, buffer: &ratatui::buffer::Buffer) {
    if last_presented_store_blocked(app) {
        return;
    }
    ensure_stored_tui_png_encoder();
    let g8_busy = app.scroll_state.has_active_stream() || any_live_turn_running(app);
    let mut stored: Option<Arc<ratatui::buffer::Buffer>> = None;
    for agent in app.agents.values() {
        let Some(id) = agent.session.session_id.as_ref() else {
            continue;
        };
        let id = id.to_string();
        if id.is_empty() {
            continue;
        }
        let missing = last_presented_missing(&id);
        let refresh = last_presented_refresh_pending(&id);
        if g8_busy && !missing && !refresh {
            continue;
        }
        let stored = stored.get_or_insert_with(|| Arc::new(buffer.clone()));
        store_last_presented_buffer(&id, Arc::clone(stored));
        record_last_presented_epoch(&id, agent);
        set_session_screen_viewport(
            &id,
            super::bus_screen::viewport_from_buffer_inner(stored.as_ref(), false, false),
        );
        if refresh {
            take_last_presented_refresh(&id);
        }
    }
}

enum PendingBus {
    Connect {
        session_id: String,
        client: String,
        client_label: Option<String>,
        client_identity_file: Option<String>,
    },
    Act {
        session_id: String,
        act: PendingSocketAct,
    },
    Expect {
        session_id: String,
        pending: PendingSocketExpect,
    },
    Screen {
        session_id: String,
        pending: xai_grok_shell::session_bus::listen::PendingSocketScreen,
    },
    /// CLI look or Stream D already replied. Pulse the chip.
    Read { session_id: String },
}

/// Drain queued connect, expect, look/Stream D, and typed-act frames. Connect arms that session for that client.
/// Type from a second process goes over the same socket; BusArm on this TUI replies.
/// Expect is a read: fail unless the latest look contains every string.
/// CLI look and Stream D already replied; they stamp chip activity here.
/// Disconnect is not an `AcceptedBus` variant; after the drain, a painted chip
/// is cleared when LiveMeta has no connected client (`apply_bus_disconnect`).
pub(crate) fn poll_connects(app: &mut AppView) -> bool {
    let pending: Vec<PendingBus> = LISTENERS.with(|cell| {
        let map = cell.borrow();
        let mut out = Vec::new();
        for (id, listener) in map.iter() {
            while let Some(accepted) = listener.try_accept_bus() {
                match accepted {
                    AcceptedBus::Connect {
                        client,
                        client_label,
                        client_identity_file,
                    } => out.push(PendingBus::Connect {
                        session_id: id.clone(),
                        client,
                        client_label,
                        client_identity_file,
                    }),
                    AcceptedBus::Act(act) => out.push(PendingBus::Act {
                        session_id: id.clone(),
                        act,
                    }),
                    AcceptedBus::Expect(pending) => out.push(PendingBus::Expect {
                        session_id: id.clone(),
                        pending,
                    }),
                    AcceptedBus::Screen(pending) => out.push(PendingBus::Screen {
                        session_id: id.clone(),
                        pending,
                    }),
                    AcceptedBus::Read => out.push(PendingBus::Read {
                        session_id: id.clone(),
                    }),
                }
            }
        }
        out
    });
    let mut painted = false;
    if !pending.is_empty() {
        let grok_home = xai_grok_config::grok_home();
        let allow_act = load_bus_config(&grok_home).allow_act;
        let mut acts = Vec::new();
        let mut screens = Vec::new();
        for item in pending {
            match item {
                PendingBus::Connect {
                    session_id,
                    client,
                    client_label,
                    client_identity_file,
                } => {
                    tracing::info!(
                        session_id = %session_id,
                        client = %client,
                        "session bus accepted connect of named client"
                    );
                    let display = client_label
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .unwrap_or(client.as_str());
                    let identity_file = client_identity_file
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(PathBuf::from);
                    let _ = set_session_act_armed(&session_id, true);
                    let _ = set_session_connected_identity(&session_id, &client, display);
                    for agent in app.agents.values_mut() {
                        let Some(id) = agent.session.session_id.as_ref() else {
                            continue;
                        };
                        if id.to_string() != session_id {
                            continue;
                        }
                        if agent
                            .bus_arm
                            .connect_identity(
                                &session_id,
                                &client,
                                display,
                                identity_file.clone(),
                                allow_act,
                            )
                            .is_ok()
                        {
                            painted = true;
                        }
                    }
                }
                PendingBus::Act { session_id, act } => acts.push((session_id, act)),
                PendingBus::Expect {
                    session_id,
                    pending,
                } => {
                    handle_socket_expect(app, &session_id, pending);
                    note_armed_activity(app, &session_id);
                }
                PendingBus::Screen {
                    session_id,
                    pending,
                } => {
                    screens.push((session_id, pending));
                }
                PendingBus::Read { session_id } => {
                    note_armed_activity(app, &session_id);
                }
            }
        }
        for (session_id, act) in acts {
            if apply_act_client_label(app, &session_id, &act) {
                painted = true;
            }
            handle_socket_act(app, &session_id, act);
        }
        for (session_id, pending) in screens {
            handle_socket_screen(app, &session_id, pending);
            note_armed_activity(app, &session_id);
        }
    }
    let disconnected = apply_accepted_disconnects(app);
    let pulsing = app
        .agents
        .values_mut()
        .any(|agent| agent.bus_arm.take_pulse_poll_pending());
    let identity_painted = refresh_connected_identity_labels(app);
    painted || disconnected || pulsing || identity_painted
}

fn handle_socket_screen(
    app: &AppView,
    session_id: &str,
    pending: xai_grok_shell::session_bus::listen::PendingSocketScreen,
) {
    let Some(agent) = app.agents.values().find(|agent| {
        agent
            .session
            .session_id
            .as_ref()
            .is_some_and(|id| id.to_string() == session_id)
    }) else {
        let _ = pending.reply_error("no_session");
        return;
    };
    let req = pending.request().clone();
    let Some(child_id) = req.subagent.as_deref() else {
        let _ = pending.reply_error("invalid_subagent");
        return;
    };
    let area = last_presented_buffer_for(session_id)
        .map(|buf| buf.area)
        .unwrap_or_else(|| ratatui::layout::Rect::new(0, 0, 120, 50));
    let buf = match super::agent_view::subagent_screen::render_subagent_offscreen(
        agent, child_id, area,
    ) {
        Ok(buf) => buf,
        Err(err) => {
            let _ = pending.reply_error(err.wire_code());
            return;
        }
    };
    let viewport = super::bus_screen::viewport_from_buffer_inner(&buf, req.png.is_some(), req.ocr);
    match xai_grok_shell::session_bus::screen::screen_snapshot(&agent.session.cwd, &req, &viewport)
    {
        Ok(mut reply) => {
            reply.subagent = Some(child_id.to_owned());
            if req.ocr && reply.ocr.is_none() {
                if let Ok(text) =
                    xai_grok_pager_render::tui_screenshot::ocr_ratatui_buffer_in_memory(&buf)
                {
                    reply.ocr = Some(text);
                }
            }
            let _ = pending.reply_ok(&reply);
        }
        Err(err) => {
            let _ = pending.reply_error(err.code());
        }
    }
}

fn apply_act_client_label(app: &mut AppView, session_id: &str, act: &PendingSocketAct) -> bool {
    let Some(label) = act.client_label().map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let mut painted = false;
    for agent in app.agents.values_mut() {
        let Some(id) = agent.session.session_id.as_ref() else {
            continue;
        };
        if id.to_string() != session_id {
            continue;
        }
        if agent.bus_arm.connected_client_id() != Some(act.client()) {
            continue;
        }
        agent.bus_arm.set_connected_display(label);
        painted = true;
    }
    let _ = update_session_connected_label(session_id, act.client(), label);
    painted
}

fn refresh_connected_identity_labels(app: &mut AppView) -> bool {
    let mut painted = false;
    IDENTITY_CACHES.with(|cell| {
        let mut caches = cell.borrow_mut();
        for agent in app.agents.values_mut() {
            let Some(session) = agent.session.session_id.as_ref() else {
                continue;
            };
            let session_id = session.to_string();
            let Some(path) = agent.bus_arm.identity_file().map(Path::to_path_buf) else {
                continue;
            };
            let Some(client_id) = agent.bus_arm.connected_client_id().map(str::to_owned) else {
                continue;
            };
            let cache = caches
                .entry(session_id.clone())
                .or_insert_with(|| ClientIdentityCache::new(identity_cache_interval()));
            if let Some(display) = cache.refresh(&path) {
                agent.bus_arm.set_connected_display(&display);
                let _ = update_session_connected_label(&session_id, &client_id, &display);
                painted = true;
            }
        }
        caches.retain(|id, _| {
            app.agents.values().any(|agent| {
                agent
                    .session
                    .session_id
                    .as_ref()
                    .is_some_and(|session| session.to_string() == *id)
                    && agent.bus_arm.identity_file().is_some()
            })
        });
    });
    painted
}

/// Stamp `last_activity_at` on the armed session so the modem-light pulses.
fn note_armed_activity(app: &mut AppView, session_id: &str) {
    for agent in app.agents.values_mut() {
        let Some(id) = agent.session.session_id.as_ref() else {
            continue;
        };
        if id.to_string() != session_id {
            continue;
        }
        if agent.bus_arm.is_armed() {
            agent.bus_arm.note_activity();
        }
    }
}

fn handle_socket_expect(app: &AppView, session_id: &str, pending: PendingSocketExpect) {
    let needles = pending.needles();
    let haystack = look_haystack(app, session_id).unwrap_or_default();
    if !needles.is_empty()
        && needles
            .iter()
            .all(|needle| haystack.contains(needle.as_str()))
    {
        let _ = pending.reply_ok();
    } else {
        let _ = pending.reply_error("expect_miss");
    }
}

/// Latest look text for `bus expect`: titles, last-turn summary, last three
/// allowed user turns, goal, plan, pending, and searchable non-user-prompt
/// scrollback (agent messages). Connect arms that session for that client. Expect is a read.
pub(crate) fn look_haystack(app: &AppView, session_id: &str) -> Option<String> {
    bus_look_haystack(app, session_id, None)
}

/// Live transcript for `bus transcript` with an L1 session id.
pub(crate) fn live_transcript_texts(app: &AppView, session_id: &str) -> Option<Vec<String>> {
    bus_transcript_texts(app, session_id, None)
}

/// Look body from the live TUI. Last three allowed user turns, goal, plan,
/// pending approval, plus agent-message searchable text. `<withheld:CLASS>`
/// markers stay intact. Older user turns stay out of the last-three window.
pub(crate) fn look_haystack_from_agent(agent: &AgentView) -> String {
    let mut hay = String::new();
    for value in [
        agent.display_name.as_deref(),
        agent.generated_session_title.as_deref(),
        agent.last_turn_summary.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        hay.push_str(value);
        hay.push('\n');
    }
    let state = look_state_from_agent(agent);
    for turn in &state.turns {
        hay.push_str(&turn.summary);
        hay.push('\n');
    }
    if let Some(goal) = state.goal.as_ref() {
        hay.push_str(goal);
        hay.push('\n');
    }
    if let Some(plan) = state.plan.as_ref() {
        hay.push_str(plan);
        hay.push('\n');
    }
    if let Some(pending) = state.pending_approval.as_ref() {
        hay.push_str(pending);
        hay.push('\n');
    }
    append_non_user_prompt_searchable(agent, &mut hay);
    hay
}

/// Agent messages and other non-user-prompt blocks. Last-three user turns
/// stay the only UserPrompt text in the haystack. The goldfish e2e needle
/// `MOCKRESPONSE` lives in the assistant body, not in the user prompt.
fn append_non_user_prompt_searchable(agent: &AgentView, hay: &mut String) {
    use crate::scrollback::block::RenderBlock;
    for (_, entry) in agent.scrollback.iter_entries() {
        if matches!(entry.block, RenderBlock::UserPrompt(_)) {
            continue;
        }
        if let Some(text) = entry.block.searchable_text() {
            hay.push_str(&text);
            hay.push('\n');
        }
        if let Some(text) = entry.block.copy_text(true) {
            hay.push_str(&text);
            hay.push('\n');
        }
    }
}

fn agent_session_id(agent: &AgentView) -> String {
    agent
        .session
        .session_id
        .as_ref()
        .map(|id| id.to_string())
        .unwrap_or_default()
}

fn child_view<'a>(agent: &'a AgentView, id: &str) -> Option<&'a AgentView> {
    agent.subagent_views.get(id).map(|boxed| boxed.as_ref())
}

fn view_is_live_running(view: &AgentView) -> bool {
    view.session.state.is_turn_running() || view.session.has_running_bg_tasks()
}

/// Occupancy-restore rows stay out unless that child view is running a turn or a background shell.
/// Replayed host-exit from meta.json may finish the lifecycle while occupancy still
/// stored `finished: false`. Align with `live_subagent_list` (`bus subagents` n).
fn include_descendant(info: &SubagentInfo, view: Option<&AgentView>) -> bool {
    if !info.is_running() {
        return false;
    }
    if info.from_occupancy_restore {
        return view.is_some_and(view_is_live_running);
    }
    true
}

fn descendant_tool(view: Option<&AgentView>) -> String {
    match view.and_then(|v| v.session.turn_activity()) {
        Some(TurnActivity::ToolRunning { title, .. }) => title,
        _ => String::new(),
    }
}

fn descendant_has_running_tool(view: Option<&AgentView>) -> bool {
    matches!(
        view.and_then(|v| v.session.turn_activity()),
        Some(TurnActivity::ToolRunning { .. } | TurnActivity::WritingToolCall(_))
    )
}

fn descendant_row_state(view: Option<&AgentView>, has_running_nested: bool) -> String {
    if descendant_has_running_tool(view) {
        return "tool_running".into();
    }
    if has_running_nested || view.is_some_and(|v| v.session.has_running_bg_tasks()) {
        return "children_running".into();
    }
    if view.is_some_and(|v| v.session.state.is_turn_running()) {
        return "thinking".into();
    }
    "idle".into()
}

fn view_has_running_nested(view: &AgentView) -> bool {
    for (id, info) in &view.subagent_sessions {
        let nested = view.subagent_views.get(id).map(|boxed| boxed.as_ref());
        if !include_descendant(info, nested) {
            continue;
        }
        if nested.is_some_and(view_is_live_running) || nested.is_some_and(view_has_running_nested) {
            return true;
        }
    }
    false
}

fn included_has_running_nested(
    parent_id: &str,
    l1_id: &str,
    included: &[(&SubagentInfo, Option<&AgentView>)],
) -> bool {
    included.iter().any(|(info, view)| {
        let parent = info.attempt.parent_session_id.as_deref().unwrap_or(l1_id);
        if parent != parent_id {
            return false;
        }
        view.is_some_and(view_is_live_running)
            || view.is_some_and(view_has_running_nested)
            || included_has_running_nested(info.child_session_id.as_ref(), l1_id, included)
    })
}

fn sort_descendants_parent_before_child(rows: Vec<(Instant, DescendantRow)>) -> Vec<DescendantRow> {
    let mut l2s: Vec<(Instant, DescendantRow)> = rows
        .iter()
        .filter(|(_, row)| row.layer != "L3")
        .cloned()
        .collect();
    l2s.sort_by_key(|(started, _)| *started);
    let mut emitted_l3 = HashSet::new();
    let mut out = Vec::with_capacity(rows.len());
    for (_, l2) in &l2s {
        let l2_id = l2.id.clone();
        out.push(l2.clone());
        let mut kids: Vec<(Instant, DescendantRow)> = rows
            .iter()
            .filter(|(_, row)| row.layer == "L3" && row.parent == l2_id)
            .cloned()
            .collect();
        kids.sort_by_key(|(started, _)| *started);
        for (_, kid) in kids {
            emitted_l3.insert(kid.id.clone());
            out.push(kid);
        }
    }
    let mut leftovers: Vec<(Instant, DescendantRow)> = rows
        .into_iter()
        .filter(|(_, row)| row.layer == "L3" && !emitted_l3.contains(&row.id))
        .collect();
    leftovers.sort_by_key(|(started, _)| *started);
    out.extend(leftovers.into_iter().map(|(_, row)| row));
    out
}

fn push_running_bg<'a>(
    out: &mut Vec<(usize, SystemTime, BgCommandRow)>,
    owner: &str,
    rank: usize,
    tasks: impl IntoIterator<Item = &'a BgTaskState>,
) {
    for task in tasks {
        if task.status != BgTaskStatus::Running {
            continue;
        }
        out.push((
            rank,
            task.start_time,
            BgCommandRow {
                owner: owner.to_string(),
                command: task
                    .description
                    .clone()
                    .unwrap_or_else(|| task.command.clone()),
                elapsed_secs: task.elapsed().as_secs(),
            },
        ));
    }
}

fn look_live_from_agent(agent: &AgentView) -> SubagentsSnapshot {
    let l1_id = agent_session_id(agent);
    let included: Vec<(&SubagentInfo, Option<&AgentView>)> = agent
        .subagent_sessions
        .values()
        .filter_map(|info| {
            let id = info.child_session_id.as_ref();
            let view =
                child_view(agent, id).or_else(|| child_view(agent, info.subagent_id.as_ref()));
            include_descendant(info, view).then_some((info, view))
        })
        .collect();

    let pending: Vec<(Instant, DescendantRow)> = included
        .iter()
        .map(|(info, view)| {
            let has_running_nested =
                included_has_running_nested(info.child_session_id.as_ref(), &l1_id, &included)
                    || view.is_some_and(view_has_running_nested);
            let row = DescendantRow {
                id: info.child_session_id.to_string(),
                layer: descendant_layer(info.attempt.depth).to_string(),
                parent: info
                    .attempt
                    .parent_session_id
                    .as_deref()
                    .unwrap_or(l1_id.as_str())
                    .to_string(),
                state: descendant_row_state(*view, has_running_nested),
                tool: descendant_tool(*view),
                elapsed_secs: info.attempt.started_at.elapsed().as_secs(),
                state_secs: view
                    .and_then(|v| v.activity_started_at)
                    .map(|at| at.elapsed().as_secs())
                    .unwrap_or(0),
                secs_since_tool_call: (descendant_has_running_tool(*view)
                    || !info.attempt.tools_used.is_empty()
                    || info
                        .attempt
                        .tool_call_count
                        .or(info.attempt.tool_calls)
                        .is_some_and(|n| n > 0))
                .then(|| {
                    view.and_then(|v| v.activity_started_at)
                        .unwrap_or(info.attempt.last_progress_at)
                        .elapsed()
                        .as_secs()
                }),
                last_line: clip_last_line(info.attempt.activity_label.as_deref().unwrap_or("")),
            };
            (info.attempt.started_at, row)
        })
        .collect();
    let descendants = sort_descendants_parent_before_child(pending);

    let mut owner_rank: HashMap<String, usize> = HashMap::new();
    owner_rank.insert(l1_id.clone(), 0);
    for (i, row) in descendants.iter().enumerate() {
        owner_rank.insert(row.id.clone(), i + 1);
    }

    let mut bg_pending = Vec::new();
    push_running_bg(&mut bg_pending, &l1_id, 0, agent.session.bg_tasks.values());
    for row in &descendants {
        let Some(view) = child_view(agent, &row.id) else {
            continue;
        };
        let rank = owner_rank.get(&row.id).copied().unwrap_or(usize::MAX);
        push_running_bg(
            &mut bg_pending,
            &row.id,
            rank,
            view.session.bg_tasks.values(),
        );
    }
    bg_pending.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let bg_commands = bg_pending.into_iter().map(|(_, _, row)| row).collect();

    SubagentsSnapshot {
        descendants,
        bg_commands,
    }
}

fn l1_look_state_token(agent: &AgentView, live: &SubagentsSnapshot) -> String {
    // Exclusive `/plan` park is Plan ready first, even if a nested L2 is
    // still running. Isolated Preview without exclusive park must not beat
    // L1 turn_running / thinking / tool_running (GitHub #377). After
    // Approve/Exit, Isolated Preview can stay mounted; TUI already leaves
    // chrome unarmed (`should_arm_plan_decision_chrome`,
    // `plan_loop_status_label`). Isolated Preview is not exclusive `/plan`.
    if agent.look_reports_plan_ready() {
        return "plan_ready".into();
    }
    match agent.session.turn_activity() {
        Some(TurnActivity::ToolRunning { .. } | TurnActivity::WritingToolCall(_)) => {
            return "tool_running".into();
        }
        _ if agent.session.state.is_turn_running() => return "thinking".into(),
        _ => {}
    }
    if !live.descendants.is_empty() || !live.bg_commands.is_empty() {
        return "children_running".into();
    }
    "idle".into()
}

/// ISO 8601 UTC from a real scrollback `created_at`. None when the entry has no time.
fn started_at_iso8601_utc(entry: &crate::scrollback::entry::ScrollbackEntry) -> Option<String> {
    entry
        .created_at
        .as_ref()
        .map(|zoned| zoned.timestamp().strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// UserPrompt text after reminder strip, plus a real scrollback time if present.
fn user_prompt_bus_text(
    entry: &crate::scrollback::entry::ScrollbackEntry,
) -> Option<(String, Option<String>)> {
    use crate::scrollback::block::RenderBlock;
    if !matches!(entry.block, RenderBlock::UserPrompt(_)) {
        return None;
    }
    let raw = entry
        .block
        .copy_text(true)
        .or_else(|| entry.block.searchable_text())?;
    let text = bus_prompt_text(&raw)?;
    Some((text, started_at_iso8601_utc(entry)))
}

/// Same last-three-turns, goal, plan, and pending sources as
/// `look_haystack_from_agent`. Display name, generated title, and last-turn
/// summary stay on the expect haystack and on `set_title`. Nested rows and
/// running background shells come from in-memory `subagent_sessions`,
/// `subagent_views`, and `bg_tasks`.
fn look_state_from_agent(agent: &AgentView) -> SessionLookState {
    let mut allowed_turns = Vec::new();
    for (id, entry) in agent.scrollback.iter_entries() {
        let Some((summary, started_at)) = user_prompt_bus_text(entry) else {
            continue;
        };
        allowed_turns.push(TurnSummary {
            id: id.value().to_string(),
            summary,
            started_at,
        });
    }
    let start = allowed_turns.len().saturating_sub(3);
    if start > 0 {
        allowed_turns.drain(..start);
    }
    let live = look_live_from_agent(agent);
    let state = l1_look_state_token(agent, &live);
    let state_secs = look_state_secs(agent, &state);
    SessionLookState {
        turns: allowed_turns,
        goal: agent.goal_state.as_ref().map(|goal| goal.objective.clone()),
        plan: agent
            .plan_approval_view
            .as_ref()
            .and_then(|plan| plan.plan_content.clone()),
        pending_approval: agent
            .permission_queue
            .front()
            .map(|pending| pending.title.clone()),
        state,
        state_secs,
        descendants: live.descendants,
        bg_commands: live.bg_commands,
        ..SessionLookState::default()
    }
}

/// Seconds on the current look activity. Prefer `activity_started_at`; fall
/// back to `turn_started_at` when thinking left the activity clock unset.
/// Do not use leftover Isolated Preview present time.
fn look_state_secs(agent: &AgentView, state: &str) -> u64 {
    match state {
        "thinking" | "tool_running" | "children_running" => agent
            .activity_started_at
            .or(agent.turn_started_at)
            .map(|at| at.elapsed().as_secs())
            .unwrap_or(0),
        _ => 0,
    }
}

/// Stamp `activity_started_at` for the current bus look state. Fill when
/// unset; reset only when the look activity token changes.
pub(crate) fn stamp_look_activity_clocks(app: &mut AppView) {
    for agent in app.agents.values_mut() {
        stamp_agent_look_activity_clock(agent);
    }
}

fn stamp_agent_look_activity_clock(agent: &mut AgentView) {
    let state = look_activity_state(agent);
    let needs_clock = matches!(
        state.as_str(),
        "thinking" | "tool_running" | "children_running"
    );
    let id = agent_session_id(agent);
    if id.is_empty() {
        return;
    }
    let prev = LAST_LOOK_ACTIVITY.with(|map| map.borrow().get(&id).cloned());
    if prev.as_deref() != Some(state.as_str()) {
        LAST_LOOK_ACTIVITY.with(|map| {
            map.borrow_mut().insert(id, state.clone());
        });
        if needs_clock && prev.is_some() {
            agent.activity_started_at = Some(Instant::now());
            return;
        }
    }
    if needs_clock && agent.activity_started_at.is_none() {
        agent.activity_started_at = agent.turn_started_at.or_else(|| Some(Instant::now()));
    }
}

fn look_activity_state(agent: &AgentView) -> String {
    l1_look_state_token(agent, &look_live_from_agent(agent))
}

/// All allowed UserPrompt turns, not look's last three. `<withheld:CLASS>` stays intact.
fn transcript_turns_from_agent(agent: &AgentView) -> Vec<TranscriptTurn> {
    agent
        .scrollback
        .iter_entries()
        .filter_map(|(id, entry)| {
            let (text, started_at) = user_prompt_bus_text(entry)?;
            Some(TranscriptTurn {
                id: id.value().to_string(),
                text,
                started_at,
            })
        })
        .collect()
}

/// Spawn-time assignment from the live lock table, not look `dirty_files`.
fn publish_write_paths(listener: &mut SessionListener, agent: &AgentView) {
    let (l1, l2, l3) = write_paths_by_layer(agent);
    let l1_refs: Vec<&str> = l1.iter().map(String::as_str).collect();
    let l2_refs: Vec<&str> = l2.iter().map(String::as_str).collect();
    let l3_refs: Vec<&str> = l3.iter().map(String::as_str).collect();
    listener.set_write_paths(SessionLayer::L1, &l1_refs);
    listener.set_write_paths(SessionLayer::L2, &l2_refs);
    listener.set_write_paths(SessionLayer::L3, &l3_refs);
}

fn write_paths_by_layer(agent: &AgentView) -> (Vec<String>, Vec<String>, Vec<String>) {
    let Some(note) = format_soft_assignment_reminder(None) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let mut l1 = Vec::new();
    let mut l2 = Vec::new();
    let mut l3 = Vec::new();
    for line in note.lines() {
        let Some(rest) = line.strip_prefix("L2 ") else {
            continue;
        };
        let Some((holder, rest)) = rest.split_once(" is assigned these paths: ") else {
            continue;
        };
        if !holder_belongs_to_agent(agent, holder) {
            continue;
        }
        let listed = rest
            .rsplit_once(". Share is allowed")
            .map(|(listed, _)| listed)
            .unwrap_or(rest)
            .trim();
        let dest = match layer_for_holder(agent, holder) {
            SessionLayer::L1 => &mut l1,
            SessionLayer::L2 => &mut l2,
            SessionLayer::L3 => &mut l3,
        };
        for path in listed.split(", ") {
            let path = path.trim();
            if !path.is_empty() {
                dest.push(path.to_owned());
            }
        }
    }
    (l1, l2, l3)
}

fn holder_belongs_to_agent(agent: &AgentView, holder: &str) -> bool {
    if agent
        .session
        .session_id
        .as_ref()
        .is_some_and(|id| id.to_string() == holder)
    {
        return true;
    }
    agent
        .subagent_sessions
        .values()
        .any(|info| info.subagent_id.as_ref() == holder || info.child_session_id.as_ref() == holder)
}

fn layer_for_holder(agent: &AgentView, holder: &str) -> SessionLayer {
    for info in agent.subagent_sessions.values() {
        if info.subagent_id.as_ref() == holder || info.child_session_id.as_ref() == holder {
            return if info.attempt.depth.is_some_and(|d| d >= 2) {
                SessionLayer::L3
            } else {
                SessionLayer::L2
            };
        }
    }
    SessionLayer::L1
}

/// Unknown live-socket methods must report `unknown_method`, not `not_armed`.
/// Connect arms that session for that client.
pub(crate) fn unknown_socket_method_code() -> &'static str {
    "unknown_method"
}

/// Composer `/new`, `/fork`, and `/resume` over `type` or key Enter.
pub(crate) const SLASH_BLOCKED_OVER_BUS: &str = "slash_blocked_over_bus";

fn bus_slash_blocked(text: &str) -> bool {
    matches!(
        text.split_whitespace().next(),
        Some("/new" | "/fork" | "/resume")
    )
}

fn composer_text_for_session(app: &AppView, session_id: &str) -> String {
    app.agents
        .values()
        .find(|agent| {
            agent
                .session
                .session_id
                .as_ref()
                .is_some_and(|id| id.to_string() == session_id)
        })
        .map(|agent| agent.prompt.text().to_string())
        .unwrap_or_default()
}

/// Clear the connected-bus chip. Connect arms that session for that client; disconnect drops it.
pub(crate) fn apply_bus_disconnect(agent: &mut AgentView) {
    agent.bus_arm.disconnect();
}

/// Disconnect is accepted in-process (serve thread or `try_accept_bus`) and
/// is not an `AcceptedBus` variant. When LiveMeta has no connected client and
/// the chip is still painted, clear the chip.
fn apply_accepted_disconnects(app: &mut AppView) -> bool {
    #[cfg(not(unix))]
    {
        let _ = app;
        false
    }
    #[cfg(unix)]
    {
        let sockets: HashMap<String, PathBuf> = LISTENERS.with(|cell| {
            cell.borrow()
                .iter()
                .map(|(id, listener)| (id.clone(), listener.socket_path().to_path_buf()))
                .collect()
        });
        if sockets.is_empty() {
            return false;
        }
        let mut cleared = false;
        for agent in app.agents.values_mut() {
            if agent.bus_arm.connected_client().is_none() {
                continue;
            }
            let Some(id) = agent.session.session_id.as_ref().map(|s| s.to_string()) else {
                continue;
            };
            let Some(path) = sockets.get(&id) else {
                continue;
            };
            if query_ok_has_connected_client(path) == Some(false) {
                apply_bus_disconnect(agent);
                cleared = true;
            }
        }
        cleared
    }
}

/// `Some(true)` while `query.ok` still names a client. `Some(false)` after a
/// disconnect frame cleared LiveMeta. `None` if this tick could not read
/// `query.ok` (leave the chip).
#[cfg(unix)]
fn query_ok_has_connected_client(socket_path: &Path) -> Option<bool> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let mut stream = UnixStream::connect(socket_path).ok()?;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(20)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
    // TUI disconnect-detect. Not a bus-client Stream D query. Tagged so listen
    // replies query.ok but does not surface AcceptedBus::Read (no chip pulse).
    let payload = b"v: 1\nkind: query\ntui_disconnect_detect: true\n";
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload);
    stream.write_all(&frame).ok()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    let mut tmp = [0u8; 512];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                let chunk = tmp.get(..n)?;
                buf.extend_from_slice(chunk);
                if query_ok_connected_client(&buf).is_some() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    query_ok_connected_client(&buf)
}

fn query_ok_connected_client(buf: &[u8]) -> Option<bool> {
    let payload = complete_query_ok_payload(buf)?;
    let text = std::str::from_utf8(payload).ok()?;
    if !text.contains("kind: query.ok") {
        return None;
    }
    Some(text.lines().any(|line| {
        line.strip_prefix("connected_client:")
            .is_some_and(|value| !value.trim().is_empty())
    }))
}

/// Wait for the length-prefixed payload. A split read that only has
/// `kind: query.ok` is not a disconnect.
fn complete_query_ok_payload(buf: &[u8]) -> Option<&[u8]> {
    let header: [u8; 4] = buf.get(..4)?.try_into().ok()?;
    let len = u32::from_be_bytes(header) as usize;
    buf.get(4..4 + len)
}

pub(crate) fn handle_socket_act(app: &AppView, session_id: &str, pending: PendingSocketAct) {
    // `$GROK_HOME` at reply time, then the process cache, like the drain.
    let grok_home = std::env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(xai_grok_config::grok_home);
    let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
        let _ = pending.reply_error("io");
        return;
    };
    let state_home = xdg_state_home();
    let method = pending.method().to_owned();
    let client = pending.client().to_owned();
    let origin_id = pending.origin_id().to_owned();
    let text = pending.text().to_owned();

    if !matches!(
        method.as_str(),
        "type" | "key" | "touch" | "scroll" | "interject" | "queue" | "quit" | "cancel"
    ) {
        let _ = pending.reply_error(unknown_socket_method_code());
        return;
    }

    let arm_result = app.agents.values().find_map(|agent| {
        let id = agent.session.session_id.as_ref()?;
        if id.to_string() != session_id {
            return None;
        }
        Some(agent.bus_arm.refuse_act_for_client(&client))
    });
    match arm_result {
        None => {
            let _ = pending.reply_error("not_armed");
            return;
        }
        Some(Err(err)) => {
            let _ = pending.reply_error(err.code());
            return;
        }
        Some(Ok(())) => {}
    }

    // Issue #314: typed text must not land in a plan line comment. Refuse
    // while the plan review screen has the plan focused, so `--submit` never
    // presses Enter after it.
    if method == "type"
        && app.agents.values().any(|agent| {
            agent
                .session
                .session_id
                .as_ref()
                .is_some_and(|id| id.to_string() == session_id)
                && super::bus_adapter::plan_review_holds_focus(agent)
        })
    {
        let _ = pending.reply_error(super::bus_adapter::PLAN_REVIEW_OPEN);
        return;
    }

    // Issue #320: refuse Enter submit when the session's sign-in has expired
    // (ReAuthRequired) so bus type --submit reports auth_expired instead
    // of io or a silent drop. Plain bus type without --submit still succeeds.
    if method == "key"
        && text.eq_ignore_ascii_case("enter")
        && app.agents.values().any(|agent| {
            agent
                .session
                .session_id
                .as_ref()
                .is_some_and(|id| id.to_string() == session_id)
                && super::bus_adapter::auth_expired_blocks_submit(agent)
        })
    {
        let _ = pending.reply_error(super::bus_adapter::AUTH_EXPIRED);
        return;
    }

    let composer = composer_text_for_session(app, session_id);
    if method == "type" {
        let mut combined = composer.clone();
        combined.push_str(&text);
        if bus_slash_blocked(&combined) {
            let _ = pending.reply_error(SLASH_BLOCKED_OVER_BUS);
            return;
        }
    }
    if method == "key" && text.eq_ignore_ascii_case("enter") && bus_slash_blocked(&composer) {
        let _ = pending.reply_error(SLASH_BLOCKED_OVER_BUS);
        return;
    }

    // Named-child cancel: empty text is `is_empty()`, not trim. Unknown, finished,
    // or another parent's child replies not_found before enqueue.
    if method == "cancel" && !text.is_empty() {
        let live = app.agents.values().any(|agent| {
            agent
                .session
                .session_id
                .as_ref()
                .is_some_and(|id| id.to_string() == session_id)
                && agent
                    .subagent_sessions
                    .values()
                    .any(|info| info.child_session_id.as_ref() == text && !info.finished)
        });
        if !live {
            let _ = pending.reply_error("not_found");
            return;
        }
    }

    let request = ActRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        xdg_state_home: &state_home,
        session_id,
        client: &client,
        origin_id: &origin_id,
        text: &text,
        target_layer: SessionLayer::L1,
    };
    let result = match method.as_str() {
        "type" => act::type_text(request),
        "key" => act::key(request),
        "touch" => act::touch(request),
        "scroll" => act::scroll(request),
        "interject" => act::interject(request),
        "queue" => act::queue(request),
        "quit" => act::quit(request),
        "cancel" => act::cancel(request),
        _ => {
            let _ = pending.reply_error(unknown_socket_method_code());
            return;
        }
    };
    match result {
        Ok(accepted) => {
            let _ = pending.reply_ok_with_status(accepted.effect.as_str(), accepted.applied);
        }
        Err(err) => {
            let _ = pending.reply_error(err.code());
        }
    }
}

fn xdg_state_home() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into());
    PathBuf::from(home).join(".local").join("state")
}

pub(crate) fn unbind_live_session(session_id: &str) {
    LISTENERS.with(|cell| {
        cell.borrow_mut().remove(session_id);
    });
    PREV_LOOK.with(|cell| {
        cell.borrow_mut().remove(session_id);
    });
    LAST_LOOK_ACTIVITY.with(|cell| {
        cell.borrow_mut().remove(session_id);
    });
    INGEST_CTX.with(|cell| {
        cell.borrow_mut().remove(session_id);
    });
    forget_session_screen_cache(session_id);
}

fn occupancy_path_for_agent(agent: &AgentView) -> Option<PathBuf> {
    let cwd = agent.session.cwd.as_path();
    if occupancy_path_is_nested(cwd) {
        return Some(cwd.to_path_buf());
    }
    let sid = agent.session.session_id.as_ref()?.to_string();
    let link = agent.child_link()?;
    Some(
        xai_grok_shell::util::grok_home::sessions_cwd_dir(&cwd.to_string_lossy())
            .join(link.parent_session_id().to_string())
            .join("subagents")
            .join(sid),
    )
}

fn skip_ingest_agent(agent: &AgentView) -> bool {
    should_skip_ingest(
        agent.child_link().is_some(),
        occupancy_path_for_agent(agent).as_deref(),
    )
}

fn ingest_session_title(agent: &AgentView) -> Option<String> {
    agent
        .display_name
        .as_deref()
        .or(agent.generated_session_title.as_deref())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

fn ingest_plan_path(agent: &AgentView) -> Option<PathBuf> {
    let sid = agent.session.session_id.as_ref()?.to_string();
    let session_dir =
        xai_grok_shell::util::grok_home::sessions_cwd_dir(&agent.session.cwd.to_string_lossy())
            .join(sid);
    Some(xai_grok_shell::session::plan_file::resolve_session_plan_file(&session_dir))
}

fn remember_ingest_ctx(agent: &AgentView, next: &SessionLookState) {
    let Some(id) = agent.session.session_id.as_ref() else {
        return;
    };
    let id = id.to_string();
    let prev_state = PREV_LOOK.with(|cell| {
        cell.borrow()
            .get(&id)
            .map(|look| look.state.clone())
            .unwrap_or_default()
    });
    INGEST_CTX.with(|cell| {
        cell.borrow_mut().insert(
            id,
            IngestSessionCtx {
                is_child: agent.child_link().is_some(),
                occupancy: occupancy_path_for_agent(agent),
                turn_id: agent.session.ingest_turn_id().map(str::to_owned),
                session_title: ingest_session_title(agent),
                plan_path: ingest_plan_path(agent).map(|p| p.to_string_lossy().into_owned()),
                state: next.state.clone(),
                prev_state,
                pending_approval: next.pending_approval.clone(),
            },
        );
    });
}

fn ingest_look_if_changed(agent: &AgentView, next: &SessionLookState) {
    remember_ingest_ctx(agent, next);
    if skip_ingest_agent(agent) {
        return;
    }
    let Some(session_id) = agent.session.session_id.as_ref() else {
        return;
    };
    let session_id = session_id.to_string();
    let previous = PREV_LOOK.with(|cell| cell.borrow().get(&session_id).cloned());
    if previous.as_ref() == Some(next) {
        return;
    }
    let grok_home = xai_grok_config::grok_home();
    let occupancy = occupancy_path_for_agent(agent);
    let session_title = ingest_session_title(agent);
    let plan_path = ingest_plan_path(agent);
    let plan_path_s = plan_path.as_ref().map(|p| p.to_string_lossy().into_owned());
    consider_look_change(ConsiderLookChange {
        grok_home: &grok_home,
        session_id: &session_id,
        session_title: session_title.as_deref(),
        turn_id: agent.session.ingest_turn_id(),
        is_child: agent.child_link().is_some(),
        occupancy_path: occupancy.as_deref(),
        previous: previous.as_ref(),
        next,
        plan_path: plan_path_s.as_deref(),
    });
    #[cfg(not(test))]
    maybe_flush_outbox(&grok_home);
    PREV_LOOK.with(|cell| {
        cell.borrow_mut().insert(session_id, next.clone());
    });
}

/// Queue look ingest for every live agent. Does not bind sockets or require `XDG_RUNTIME_DIR`.
pub(crate) fn publish_ingest_looks(app: &AppView) {
    for agent in app.agents.values() {
        ingest_look_if_changed(agent, &look_state_from_agent(agent));
    }
}

/// Queue `session_end` for one session id. Skips `AgentRole::Child` and `/subagents/` occupancy.
/// When `live` is set, look ingest and `session_end` use that agent; otherwise `INGEST_CTX`.
pub(crate) fn emit_ingest_session_end(session_id: &str, live: Option<&AgentView>) {
    if let Some(agent) = live {
        if agent.session.session_id.is_none() {
            return;
        }
        if skip_ingest_agent(agent) {
            return;
        }
        let look = look_state_from_agent(agent);
        let prev = PREV_LOOK.with(|cell| cell.borrow().get(session_id).cloned());
        ingest_look_if_changed(agent, &look);
        let grok_home = xai_grok_config::grok_home();
        let occupancy = occupancy_path_for_agent(agent);
        let session_title = ingest_session_title(agent);
        let plan_path = ingest_plan_path(agent);
        let plan_path_s = plan_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        let prev_state = prev
            .as_ref()
            .map(|p| p.state.as_str())
            .unwrap_or(look.state.as_str());
        emit_session_end(EmitSessionEnd {
            grok_home: &grok_home,
            session_id,
            session_title: session_title.as_deref(),
            turn_id: agent.session.ingest_turn_id(),
            is_child: agent.child_link().is_some(),
            occupancy_path: occupancy.as_deref(),
            state: look.state.as_str(),
            prev_state,
            plan_path: plan_path_s.as_deref(),
            pending_approval: look.pending_approval.as_deref(),
        });
        #[cfg(not(test))]
        maybe_flush_outbox(&grok_home);
        return;
    }
    let ctx = INGEST_CTX.with(|cell| cell.borrow().get(session_id).cloned());
    let is_child = ctx.as_ref().is_some_and(|c| c.is_child);
    let occupancy = ctx.as_ref().and_then(|c| c.occupancy.clone());
    if should_skip_ingest(is_child, occupancy.as_deref()) {
        return;
    }
    let grok_home = xai_grok_config::grok_home();
    emit_session_end(EmitSessionEnd {
        grok_home: &grok_home,
        session_id,
        session_title: ctx.as_ref().and_then(|c| c.session_title.as_deref()),
        turn_id: ctx.as_ref().and_then(|c| c.turn_id.as_deref()),
        is_child,
        occupancy_path: occupancy.as_deref(),
        state: ctx.as_ref().map(|c| c.state.as_str()).unwrap_or(""),
        prev_state: ctx.as_ref().map(|c| c.prev_state.as_str()).unwrap_or(""),
        plan_path: ctx.as_ref().and_then(|c| c.plan_path.as_deref()),
        pending_approval: ctx.as_ref().and_then(|c| c.pending_approval.as_deref()),
    });
    #[cfg(not(test))]
    maybe_flush_outbox(&grok_home);
}

/// Queue `session_end` for every non-child live agent on TUI/process exit.
pub(crate) fn emit_ingest_session_ends(app: &AppView) {
    for agent in app.agents.values() {
        let Some(id) = agent.session.session_id.as_ref() else {
            continue;
        };
        emit_ingest_session_end(&id.to_string(), Some(agent));
    }
}

#[cfg(test)]
pub(crate) fn apply_effects_for_ingest_tests(
    app: &mut AppView,
    effects: Vec<super::actions::Effect>,
) {
    use super::actions::TaskResult;
    use super::effects::{self, RestoreProgressMsg};
    use tokio::task::JoinSet;

    let flags = super::event_loop::session_flags_for_effects(app, &effects);
    let mut tasks = JoinSet::<TaskResult>::new();
    let (progress_tx, _progress_rx) = tokio::sync::mpsc::unbounded_channel::<RestoreProgressMsg>();
    for effect in effects {
        let _ = effects::execute(
            effect,
            &mut tasks,
            &app.acp_tx,
            &app.cwd,
            app,
            &flags,
            &progress_tx,
        );
    }
}

fn agent_for_bus_session<'a>(app: &'a AppView, session_id: &str) -> Option<&'a AgentView> {
    app.agents.values().find(|agent| {
        agent
            .session
            .session_id
            .as_ref()
            .is_some_and(|id| id.to_string() == session_id)
    })
}

fn agent_for_bus_session_mut<'a>(
    app: &'a mut AppView,
    session_id: &str,
) -> Option<&'a mut AgentView> {
    app.agents.values_mut().find(|agent| {
        agent
            .session
            .session_id
            .as_ref()
            .is_some_and(|id| id.to_string() == session_id)
    })
}

/// Bus look/transcript source. `child` is the explicit nested option. Without
/// it, the L1 session is the source even when an L2 overlay is open.
fn bus_read_view<'a>(agent: &'a AgentView, child: Option<&str>) -> &'a AgentView {
    if let Some(child) = child {
        return child_view(agent, child).unwrap_or(agent);
    }
    agent
}

pub(crate) fn with_bus_act_target<R>(
    session_id: &str,
    child: Option<&str>,
    f: impl FnOnce() -> R,
) -> R {
    BUS_ACT_SESSION.with(|cell| *cell.borrow_mut() = Some(session_id.to_owned()));
    BUS_ACT_CHILD.with(|cell| *cell.borrow_mut() = child.map(str::to_owned));
    let out = f();
    BUS_ACT_SESSION.with(|cell| *cell.borrow_mut() = None);
    BUS_ACT_CHILD.with(|cell| *cell.borrow_mut() = None);
    out
}

/// Explicit bus target: `--child` wins, else the L1 session id on the act.
pub(crate) fn bus_act_explicit_session() -> Option<String> {
    if let Some(child) = BUS_ACT_CHILD.with(|cell| cell.borrow().clone()) {
        return Some(child);
    }
    BUS_ACT_SESSION.with(|cell| cell.borrow().clone())
}

/// Bus interject with an L1 session id. Child targeting is the explicit `child`
/// option, not overlay_operator_clarify.
pub(crate) fn apply_bus_interject(
    app: &mut AppView,
    session_id: &str,
    text: &str,
    child: Option<&str>,
) -> Vec<crate::app::actions::Effect> {
    with_bus_act_target(session_id, child, || {
        crate::app::dispatch::dispatch(
            crate::app::actions::Action::Interject {
                text: text.to_string(),
                images: vec![],
            },
            app,
        )
    })
}

pub(crate) fn bus_look_haystack(
    app: &AppView,
    session_id: &str,
    child: Option<&str>,
) -> Option<String> {
    let agent = agent_for_bus_session(app, session_id)?;
    Some(look_haystack_from_agent(bus_read_view(agent, child)))
}

pub(crate) fn bus_transcript_texts(
    app: &AppView,
    session_id: &str,
    child: Option<&str>,
) -> Option<Vec<String>> {
    let agent = agent_for_bus_session(app, session_id)?;
    Some(
        transcript_turns_from_agent(bus_read_view(agent, child))
            .into_iter()
            .map(|turn| turn.text)
            .collect(),
    )
}

/// Bus Escape with the L1 session id leaves the L2 overlay. The nested turn
/// keeps running.
pub(crate) fn apply_bus_escape(app: &mut AppView, session_id: &str) {
    let Some(agent) = agent_for_bus_session_mut(app, session_id) else {
        return;
    };
    if agent.active_subagent.is_some() {
        agent.close_subagent_fullscreen();
    }
}

#[cfg(test)]
mod wave1_look_disconnect_tests {
    use super::{
        apply_bus_disconnect, look_haystack_from_agent, look_state_from_agent,
        query_ok_connected_client, transcript_turns_from_agent, unknown_socket_method_code,
    };
    use crate::app::agent::GoalDisplayState;
    use crate::app::agent_view::test_fixtures::{
        make_agent, make_followup_permission_state, make_plan_approval_view_state,
    };
    use crate::scrollback::block::RenderBlock;
    use agent_client_protocol::v1::schema as acp;

    #[test]
    fn option_env_binary_built_at_is_none_in_xai_grok_pager() {
        assert!(
            option_env!("BINARY_BUILT_AT").is_none(),
            "xai-grok-pager must not stamp BINARY_BUILT_AT; pager-bin build.rs does"
        );
    }

    #[test]
    fn unknown_socket_method_is_unknown_method_not_not_armed() {
        assert_eq!(
            unknown_socket_method_code(),
            "unknown_method",
            "unknown methods must not report not_armed; Connect arms that session for that client"
        );
    }

    #[test]
    fn apply_bus_disconnect_clears_the_arm_chip() {
        let mut agent = make_agent();
        agent.session.session_id = Some(acp::SessionId::new("sess-e2e-1"));
        agent
            .bus_arm
            .connect("sess-e2e-1", "e2e", true)
            .expect("connect");
        assert_eq!(agent.bus_arm.status_chip().as_deref(), Some("◉ e2e"));
        apply_bus_disconnect(&mut agent);
        assert_eq!(
            agent.bus_arm.status_chip(),
            None,
            "Disconnect must call agent.bus_arm.disconnect so the chip clears"
        );
    }

    #[test]
    fn look_haystack_includes_last_three_turns_goal_plan_pending_and_withheld() {
        let mut agent = make_agent();
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("older-wave1-turn"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-1"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-2"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-3 <withheld:SECRET>"));
        let mut goal = GoalDisplayState::test_stub();
        goal.objective = "wave1-goal-needle".into();
        agent.goal_state = Some(goal);
        let mut plan = make_plan_approval_view_state();
        plan.plan_content = Some("wave1-plan-needle".into());
        agent.plan_approval_view = Some(plan);
        let mut pending = make_followup_permission_state();
        pending.title = "pending-wave1-needle".into();
        agent.permission_queue.push_back(pending);
        agent.last_turn_summary = Some("keep-3 <withheld:SECRET>".into());

        let hay = look_haystack_from_agent(&agent);
        assert!(
            hay.contains("keep-1") && hay.contains("keep-2") && hay.contains("keep-3"),
            "look haystack must include the last three allowed turns"
        );
        assert!(
            !hay.contains("older-wave1-turn"),
            "look haystack must not include turns before the last three"
        );
        assert!(
            hay.contains("wave1-goal-needle"),
            "look haystack must include the live goal"
        );
        assert!(
            hay.contains("wave1-plan-needle"),
            "look haystack must include the live plan"
        );
        assert!(
            hay.contains("pending-wave1-needle"),
            "look haystack must include pending approval"
        );
        assert!(
            hay.contains("<withheld:SECRET>"),
            "<withheld:CLASS> must stay intact"
        );
    }

    #[test]
    fn look_haystack_includes_agent_message_searchable_text() {
        let mut agent = make_agent();
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("older-wave1-turn"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-1"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-2"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("e2e probe turn"));
        agent
            .scrollback
            .push_block(RenderBlock::agent_message("SCROLL_TOP\nMOCKRESPONSE"));
        let hay = look_haystack_from_agent(&agent);
        assert!(
            hay.contains("MOCKRESPONSE"),
            "expect haystack must include the assistant mock response, got {hay:?}"
        );
        assert!(
            hay.contains("e2e probe turn"),
            "expect haystack must still include the last user prompt, got {hay:?}"
        );
        assert!(
            !hay.contains("older-wave1-turn"),
            "older user turns stay out of the last-three window, got {hay:?}"
        );
    }

    #[test]
    fn look_state_from_agent_copies_haystack_turns_goal_plan_pending() {
        let mut agent = make_agent();
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("older-wave1-turn"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-1"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-2"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-3 <withheld:SECRET>"));
        let mut goal = GoalDisplayState::test_stub();
        goal.objective = "wave1-goal-needle".into();
        agent.goal_state = Some(goal);
        let mut plan = make_plan_approval_view_state();
        plan.plan_content = Some("wave1-plan-needle".into());
        agent.plan_approval_view = Some(plan);
        let mut pending = make_followup_permission_state();
        pending.title = "pending-wave1-needle".into();
        agent.permission_queue.push_back(pending);

        let state = look_state_from_agent(&agent);
        let summaries: Vec<&str> = state
            .turns
            .iter()
            .map(|turn| turn.summary.as_str())
            .collect();
        assert_eq!(
            summaries,
            vec!["keep-1", "keep-2", "keep-3 <withheld:SECRET>"]
        );
        assert_eq!(state.goal.as_deref(), Some("wave1-goal-needle"));
        assert_eq!(state.plan.as_deref(), Some("wave1-plan-needle"));
        assert_eq!(
            state.pending_approval.as_deref(),
            Some("pending-wave1-needle")
        );
        assert_eq!(state.state, "plan_ready");
        assert!(
            state
                .turns
                .iter()
                .any(|turn| turn.summary.contains("<withheld:SECRET>")),
            "<withheld:CLASS> must stay intact in look.ok turns"
        );
    }

    #[test]
    fn transcript_turns_include_all_allowed_turns_and_withheld() {
        let mut agent = make_agent();
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("older-wave1-turn"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-1"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-2"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("keep-3 <withheld:SECRET>"));

        let turns = transcript_turns_from_agent(&agent);
        let texts: Vec<&str> = turns.iter().map(|turn| turn.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "older-wave1-turn",
                "keep-1",
                "keep-2",
                "keep-3 <withheld:SECRET>"
            ]
        );
        assert!(
            texts.iter().any(|text| text.contains("<withheld:SECRET>")),
            "<withheld:CLASS> must stay intact in transcript turns"
        );
    }

    fn stamp_created_at(
        agent: &mut crate::app::agent_view::AgentView,
        id: crate::scrollback::entry::EntryId,
        created_at: Option<jiff::ZonedDateTime>,
    ) {
        if let Some(entry) = agent.scrollback.get_by_id_mut(id) {
            entry.created_at = created_at;
        }
    }

    #[test]
    fn look_and_transcript_started_at_is_iso8601_utc_or_none() {
        const STAMP: &str = "2026-12-13T00:00:00Z";
        let created = jiff::civil::date(2026, 12, 13)
            .at(0, 0, 0, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .expect("2026-12-13T00:00:00Z");
        let mut agent = make_agent();
        let stamped = agent
            .scrollback
            .push_block(RenderBlock::user_prompt("stamped-turn"));
        let missing = agent
            .scrollback
            .push_block(RenderBlock::user_prompt("missing-time-turn"));
        stamp_created_at(&mut agent, stamped, Some(created));
        stamp_created_at(&mut agent, missing, None);

        let state = look_state_from_agent(&agent);
        let look: Vec<(&str, Option<&str>)> = state
            .turns
            .iter()
            .map(|turn| (turn.summary.as_str(), turn.started_at.as_deref()))
            .collect();
        assert_eq!(
            look,
            vec![("stamped-turn", Some(STAMP)), ("missing-time-turn", None),]
        );

        let transcript = transcript_turns_from_agent(&agent);
        let turns: Vec<(&str, Option<&str>)> = transcript
            .iter()
            .map(|turn| (turn.text.as_str(), turn.started_at.as_deref()))
            .collect();
        assert_eq!(
            turns,
            vec![("stamped-turn", Some(STAMP)), ("missing-time-turn", None),]
        );
    }

    #[test]
    fn reminder_only_user_prompt_is_skipped_and_mixed_keeps_operator_bytes() {
        let mut agent = make_agent();
        agent.scrollback.push_block(RenderBlock::user_prompt(
            "<system-reminder>rules</system-reminder>",
        ));
        agent.scrollback.push_block(RenderBlock::user_prompt(
            "keep this <system-reminder>rules</system-reminder> <withheld:SECRET>",
        ));

        let state = look_state_from_agent(&agent);
        let look: Vec<&str> = state
            .turns
            .iter()
            .map(|turn| turn.summary.as_str())
            .collect();
        assert_eq!(look.len(), 1);
        let look_text = look.first().copied().unwrap_or("");
        assert!(
            !look_text.contains("<system-reminder>"),
            "reminder blocks must be stripped"
        );
        assert!(
            look_text.contains("keep this"),
            "remaining operator bytes stay"
        );
        assert!(
            look_text.contains("<withheld:SECRET>"),
            "<withheld:CLASS> must stay intact"
        );

        let texts: Vec<String> = transcript_turns_from_agent(&agent)
            .into_iter()
            .map(|turn| turn.text)
            .collect();
        assert_eq!(texts.len(), 1);
        let text = texts.first().map(String::as_str).unwrap_or("");
        assert!(text.contains("keep this"));
        assert!(text.contains("<withheld:SECRET>"));
        assert!(!text.contains("<system-reminder>"));
    }

    #[test]
    fn query_ok_without_connected_client_means_disconnect_was_accepted() {
        let payload = b"v: 1\nkind: query.ok\nact_armed: false\n";
        let mut buf = (payload.len() as u32).to_be_bytes().to_vec();
        buf.extend_from_slice(payload);
        assert_eq!(query_ok_connected_client(&buf), Some(false));
    }

    #[test]
    fn query_ok_with_connected_client_means_chip_stays() {
        let payload = b"v: 1\nkind: query.ok\nact_armed: true\nconnected_client: e2e\n";
        let mut buf = (payload.len() as u32).to_be_bytes().to_vec();
        buf.extend_from_slice(payload);
        assert_eq!(query_ok_connected_client(&buf), Some(true));
    }

    #[test]
    fn query_ok_incomplete_frame_does_not_mean_disconnect() {
        let payload = b"v: 1\nkind: query.ok\nact_armed: true\nconnected_client: e2e\n";
        let mut buf = (payload.len() as u32).to_be_bytes().to_vec();
        buf.extend_from_slice(payload.get(..21).expect("kind: query.ok prefix"));
        assert_eq!(query_ok_connected_client(&buf), None);
    }
}

/// Stream B look state: descendants and background shell commands from in-memory AgentView.
/// Frozen types live in look_contract (Stream A). These tests call look_activity_state
/// and look_state_from_agent; they must fail until those fill children_running, descendants,
/// and bg_commands. No disk reads on that path.
#[cfg(test)]
mod look_children_running_tests {
    use super::{look_activity_state, look_state_from_agent};
    use crate::acp::tracker::TurnActivity;
    use crate::app::agent::{AgentState, BgTaskState, BgTaskStatus};
    use crate::app::agent_test_fixtures::running_bg_task;
    use crate::app::agent_view::AgentView;
    use crate::app::agent_view::test_fixtures::{make_agent, make_plan_approval_view_state};
    use crate::app::subagent::{SubagentAttemptInfo, SubagentInfo, SubagentLifecycleState};
    use agent_client_protocol::v1::schema as acp;
    use std::sync::Arc;
    use std::time::{Duration, Instant, SystemTime};
    use xai_grok_shell::session_bus::{
        BgCommandRow, DescendantRow, descendant_layer, normalize_look_state,
    };

    const L1: &str = "l1-look";

    fn instant_ago(secs: u64) -> Instant {
        Instant::now()
            .checked_sub(Duration::from_secs(secs))
            .expect("instant")
    }

    fn system_ago(secs: u64) -> SystemTime {
        SystemTime::now()
            .checked_sub(Duration::from_secs(secs))
            .expect("system time")
    }

    fn elapsed_near(actual: u64, started: Instant) {
        let expected = started.elapsed().as_secs();
        assert!(
            actual.abs_diff(expected) <= 2,
            "elapsed_secs {actual} is not within 2s of {expected}"
        );
    }

    fn bg_elapsed_near(actual: u64, started: SystemTime) {
        let expected = SystemTime::now()
            .duration_since(started)
            .unwrap_or(Duration::ZERO)
            .as_secs();
        assert!(
            actual.abs_diff(expected) <= 2,
            "bg elapsed_secs {actual} is not within 2s of {expected}"
        );
    }

    fn idle_agent(session_id: &str) -> AgentView {
        let mut agent = make_agent();
        agent.session.session_id = Some(acp::SessionId::new(session_id));
        agent
    }

    fn thinking_agent(session_id: &str) -> AgentView {
        let mut agent = idle_agent(session_id);
        agent.session.state = AgentState::TurnRunning;
        agent
    }

    fn tool_agent(session_id: &str, title: &str) -> AgentView {
        let mut agent = thinking_agent(session_id);
        agent
            .session
            .set_compaction_activity(Some(TurnActivity::ToolRunning {
                title: title.to_string(),
                description: None,
            }));
        agent
    }

    fn nested_info(
        child: &str,
        parent: Option<&str>,
        depth: Option<u32>,
        started_at: Instant,
    ) -> SubagentInfo {
        SubagentInfo {
            subagent_id: Arc::from(format!("sa-{child}")),
            child_session_id: Arc::from(child),
            description: Arc::from(child),
            subagent_type: Arc::from("general-purpose"),
            finished: false,
            status: None,
            from_occupancy_restore: false,
            attempt: SubagentAttemptInfo {
                lifecycle: SubagentLifecycleState::running_legacy_for_test(),
                persona: None,
                role: None,
                model: None,
                context_source: None,
                resumed_from: None,
                capability_mode: None,
                workflow_run_id: None,
                context_normalized: false,
                parent_prompt_id: None,
                parent_session_id: parent.map(Arc::from),
                depth,
                tokens_past: 0,
                started_at,
                last_progress_at: started_at,
                status: None,
                error: None,
                duration_ms: None,
                tool_calls: None,
                turns: None,
                turn_count: None,
                tool_call_count: None,
                tokens_used: None,
                context_window_tokens: None,
                context_usage_pct: None,
                tools_used: Vec::new(),
                error_count: None,
                activity_label: None,
                is_background: false,
                pending_kill: false,
                kill_requested_at: None,
                scrollback_entry_id: None,
                terminal_entry_id: None,
            },
            completed_attempt_tokens: 0,
            sealed_attempt_tokens: Default::default(),
            prompt: None,
            child_cwd: None,
            worktree_path: None,
            transcript: Default::default(),
        }
    }

    fn attach(parent: &mut AgentView, info: SubagentInfo, child: AgentView) {
        let id = info.child_session_id.to_string();
        parent.subagent_sessions.insert(id.clone(), info);
        parent.insert_test_child(id, Box::new(child));
    }

    fn bg_task(
        task_id: &str,
        command: &str,
        description: Option<&str>,
        start: SystemTime,
        status: BgTaskStatus,
    ) -> BgTaskState {
        let mut task = running_bg_task(task_id, false);
        task.command = command.to_string();
        task.description = description.map(str::to_string);
        task.start_time = start;
        task.status = status;
        task
    }

    fn assert_l1_state(agent: &AgentView, expected: &str) {
        assert_eq!(
            look_activity_state(agent),
            expected,
            "look_activity_state must be {expected}"
        );
        let look = look_state_from_agent(agent);
        assert_eq!(
            look.state, expected,
            "look_state_from_agent.state must be {expected}"
        );
        assert_eq!(normalize_look_state(&look.state), expected);
    }

    /// Unfinished idle L2 keeps L1 at children_running. parent_session_id None falls back to L1.
    #[test]
    fn look_state_is_children_running_when_a_nested_l2_is_running() {
        let started = instant_ago(12);
        let mut l1 = idle_agent(L1);
        attach(
            &mut l1,
            nested_info("l2-idle", None, Some(1), started),
            idle_agent("l2-idle"),
        );

        assert_l1_state(&l1, "children_running");
        let look = look_state_from_agent(&l1);
        assert_eq!(look.descendants.len(), 1);
        assert_eq!(
            look.descendants[0],
            DescendantRow {
                id: "l2-idle".into(),
                layer: descendant_layer(Some(1)).into(),
                parent: L1.into(),
                state: "idle".into(),
                tool: String::new(),
                elapsed_secs: look.descendants[0].elapsed_secs,
                ..DescendantRow::default()
            }
        );
        elapsed_near(look.descendants[0].elapsed_secs, started);
        assert!(look.bg_commands.is_empty());
    }

    /// L2 between turns with a running L3 is children_running on the L2 row and on L1.
    #[test]
    fn look_state_is_children_running_when_a_nested_l2_waits_on_a_running_l3() {
        let l2_started = instant_ago(20);
        let l3_started = instant_ago(8);
        let l3_info = nested_info("l3-run", Some("l2-wait"), Some(2), l3_started);
        let mut l2 = idle_agent("l2-wait");
        attach(&mut l2, l3_info.clone(), thinking_agent("l3-run"));

        let mut l1 = idle_agent(L1);
        attach(
            &mut l1,
            nested_info("l2-wait", Some(L1), Some(1), l2_started),
            l2,
        );
        attach(&mut l1, l3_info, thinking_agent("l3-run"));

        assert_l1_state(&l1, "children_running");
        let look = look_state_from_agent(&l1);
        let ids: Vec<&str> = look.descendants.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec!["l2-wait", "l3-run"]);
        assert_eq!(look.descendants[0].layer, "L2");
        assert_eq!(look.descendants[0].state, "children_running");
        assert_eq!(look.descendants[0].parent, L1);
        assert_eq!(look.descendants[1].layer, descendant_layer(Some(2)));
        assert_eq!(look.descendants[1].state, "thinking");
        assert_eq!(look.descendants[1].parent, "l2-wait");
        assert_eq!(look.descendants[1].tool, "");
        elapsed_near(look.descendants[0].elapsed_secs, l2_started);
        elapsed_near(look.descendants[1].elapsed_secs, l3_started);
    }

    /// A running L1 background shell is children_running when the L1 turn is otherwise idle.
    #[test]
    fn look_state_is_children_running_when_a_background_shell_is_running() {
        let start = system_ago(9);
        let mut l1 = idle_agent(L1);
        l1.session.bg_tasks.insert(
            "bg-1".into(),
            bg_task(
                "bg-1",
                "sleep 99",
                Some("wait for compile"),
                start,
                BgTaskStatus::Running,
            ),
        );

        assert_l1_state(&l1, "children_running");
        let look = look_state_from_agent(&l1);
        assert!(look.descendants.is_empty());
        assert_eq!(look.bg_commands.len(), 1);
        assert_eq!(
            look.bg_commands[0],
            BgCommandRow {
                owner: L1.into(),
                command: "wait for compile".into(),
                elapsed_secs: look.bg_commands[0].elapsed_secs,
            }
        );
        bg_elapsed_near(look.bg_commands[0].elapsed_secs, start);
    }

    /// plan_ready stays first when a nested L2 is still unfinished.
    #[test]
    fn look_state_stays_plan_ready_when_a_nested_l2_is_running() {
        let mut l1 = idle_agent(L1);
        l1.plan_approval_view = Some(make_plan_approval_view_state());
        attach(
            &mut l1,
            nested_info("l2-plan", Some(L1), Some(1), instant_ago(5)),
            idle_agent("l2-plan"),
        );

        assert_l1_state(&l1, "plan_ready");
        assert_ne!(look_activity_state(&l1), "children_running");
        let look = look_state_from_agent(&l1);
        assert_eq!(look.descendants.len(), 1);
        assert_eq!(look.descendants[0].id, "l2-plan");
        assert_eq!(look.descendants[0].state, "idle");
    }

    fn mount_plan_preview(agent: &mut AgentView) {
        let mut viewer =
            crate::views::file_search::line_viewer::LineViewerState::open_markdown_content(
                "plan.md",
                "# Plan\n\nDo the thing\n".to_owned(),
                None,
            )
            .expect("plan preview");
        viewer.kind = crate::views::file_search::line_viewer::LineViewerKind::PlanPreview;
        agent.line_viewer = Some(viewer);
        assert!(
            agent.is_plan_viewer(),
            "Isolated Preview must be mounted for this contract"
        );
    }

    /// After Approve/Exit (`plan_decision_resolved` true), a parked plan view
    /// can still be mounted. Look must not report `plan_ready`. TUI chrome
    /// already stays unarmed (`should_arm_plan_decision_chrome`).
    #[test]
    fn look_does_not_report_plan_ready_when_plan_decision_resolved_and_plan_view_is_mounted() {
        let mut l1 = idle_agent(L1);
        l1.plan_approval_view = Some(make_plan_approval_view_state());
        l1.plan_decision_resolved = true;

        assert!(l1.plan_approval_view.is_some());
        assert!(
            !l1.should_arm_plan_decision_chrome(),
            "TUI must not arm Plan ready after a resolved decision"
        );
        assert_ne!(
            l1.plan_loop_status_label(),
            Some(crate::views::plan_approval_view::PLAN_READY_STATUS),
            "TUI status must not paint Plan ready after a resolved decision"
        );
        assert_ne!(
            look_activity_state(&l1),
            "plan_ready",
            "look must not report plan_ready after a resolved decision with the plan view still mounted"
        );
        assert_eq!(look_state_from_agent(&l1).state, "idle");
    }

    /// Isolated Preview after Approve/Exit (`/view-plan`,
    /// `show_active_resolved_plan_file_if_hidden`) stays mounted with
    /// `plan_decision_resolved` true. Look must not report `plan_ready`.
    #[test]
    fn look_does_not_report_plan_ready_when_plan_decision_resolved_and_plan_preview_is_mounted() {
        let mut l1 = idle_agent(L1);
        l1.plan_decision_resolved = true;
        mount_plan_preview(&mut l1);

        assert!(l1.plan_approval_view.is_none());
        assert!(
            !l1.should_arm_plan_decision_chrome(),
            "TUI must not arm Plan ready for Isolated Preview after a resolved decision"
        );
        assert_ne!(
            l1.plan_loop_status_label(),
            Some(crate::views::plan_approval_view::PLAN_READY_STATUS),
            "TUI status must not paint Plan ready for Isolated Preview after a resolved decision"
        );
        assert_ne!(
            look_activity_state(&l1),
            "plan_ready",
            "look must not report plan_ready after a resolved decision with Isolated Preview still mounted"
        );
        assert_eq!(look_state_from_agent(&l1).state, "idle");
    }

    /// finished == true descendants are skipped. L1 is idle.
    #[test]
    fn look_state_is_idle_when_nested_agents_are_finished() {
        let mut info = nested_info("l2-done", Some(L1), Some(1), instant_ago(15));
        info.finished = true;
        info.status = Some(Arc::from("completed"));
        let mut l1 = idle_agent(L1);
        attach(&mut l1, info, thinking_agent("l2-done"));

        assert_l1_state(&l1, "idle");
        let look = look_state_from_agent(&l1);
        assert!(
            look.descendants.is_empty(),
            "finished descendants must be skipped: {:?}",
            look.descendants
        );
        assert!(look.bg_commands.is_empty());
    }

    /// After Ghost, replayed host-exit from meta.json finishes the row
    /// (`finished: true` on disk, Idle, not TurnRunning). Occupancy snapshots
    /// still store `finished: false`; host-exit may land as lifecycle finished.
    /// `bus subagents` n is 0. `bus look` must not stay `children_running`.
    #[test]
    fn look_state_is_not_children_running_when_bus_subagents_n_is_zero_after_replayed_rows_finished()
     {
        let started = instant_ago(15);
        let mut info = nested_info("l2-replay-done", Some(L1), Some(1), started);
        info.finished = false;
        info.status = Some(Arc::from("completed"));
        info.attempt.status = Some(Arc::from("completed"));
        info.attempt.duration_ms = Some(4321);
        info.set_finished_for_test(true);
        let child = idle_agent("l2-replay-done");
        assert!(
            !child.session.state.is_turn_running(),
            "replayed host-exit child must be Idle, not TurnRunning"
        );
        assert!(
            info.finished || info.is_finished(),
            "replayed meta.json host-exit must finish the row"
        );
        let mut l1 = idle_agent(L1);
        attach(&mut l1, info, child);

        assert!(
            crate::app::subagent::live_subagent_list(l1.subagent_sessions.values()).is_empty(),
            "bus subagents n must be 0 after replayed rows finished"
        );
        let look = look_state_from_agent(&l1);
        assert_ne!(
            look.state, "children_running",
            "bus look must not report children_running when bus subagents n is 0 after replayed rows finished; got {}",
            look.state
        );
        assert_eq!(look.state, "idle");
        assert!(
            look.descendants.is_empty(),
            "finished replayed descendants must be skipped: {:?}",
            look.descendants
        );
        assert!(look.bg_commands.is_empty());
    }

    /// Occupancy-restore rows do not keep L1 at children_running unless that child is actually running.
    #[test]
    fn look_state_is_idle_when_only_an_occupancy_restore_row_remains() {
        let mut info = nested_info("l2-occ", Some(L1), Some(1), instant_ago(40));
        info.from_occupancy_restore = true;
        let mut l1 = idle_agent(L1);
        attach(&mut l1, info, idle_agent("l2-occ"));

        assert_l1_state(&l1, "idle");
        let look = look_state_from_agent(&l1);
        assert!(
            look.descendants.is_empty(),
            "idle occupancy-restore rows must be skipped: {:?}",
            look.descendants
        );
        assert!(look.bg_commands.is_empty());
    }

    /// Descendant rows come from in-memory subagent_sessions and subagent_views. Parent-before-child sort.
    /// Occupancy-restore is kept when that child's view has a running turn or a running background shell.
    #[test]
    fn look_state_from_agent_fills_descendant_rows_from_subagent_sessions() {
        assert_eq!(descendant_layer(None), "L2");
        assert_eq!(descendant_layer(Some(0)), "L2");
        assert_eq!(descendant_layer(Some(1)), "L2");
        assert_eq!(descendant_layer(Some(2)), "L3");
        assert_eq!(descendant_layer(Some(3)), "L3");

        let t_l2_older = instant_ago(50);
        let t_l3_older = instant_ago(40);
        let t_finished = instant_ago(35);
        let t_l2_newer = instant_ago(30);
        let t_l3_newer = instant_ago(20);
        let t_occ_turn = instant_ago(15);
        let t_occ_bg = instant_ago(10);
        let t_occ_idle = instant_ago(5);

        let l3_older_info = nested_info("l3-older", Some("l2-older"), Some(2), t_l3_older);
        let mut l2_older = idle_agent("l2-older");
        attach(
            &mut l2_older,
            l3_older_info.clone(),
            thinking_agent("l3-older"),
        );

        let l3_newer_info = nested_info("l3-newer", Some("l2-newer"), Some(2), t_l3_newer);
        let mut l2_newer = idle_agent("l2-newer");
        attach(
            &mut l2_newer,
            l3_newer_info.clone(),
            tool_agent("l3-newer", "search_replace"),
        );

        let mut finished = nested_info("l2-finished", Some(L1), Some(1), t_finished);
        finished.finished = true;

        let mut occ_turn = nested_info("l2-occ-turn", Some(L1), Some(1), t_occ_turn);
        occ_turn.from_occupancy_restore = true;
        let mut occ_bg = nested_info("l2-occ-bg", Some(L1), Some(1), t_occ_bg);
        occ_bg.from_occupancy_restore = true;
        let mut occ_idle = nested_info("l2-occ-idle", Some(L1), Some(1), t_occ_idle);
        occ_idle.from_occupancy_restore = true;

        let mut occ_bg_view = idle_agent("l2-occ-bg");
        occ_bg_view.session.bg_tasks.insert(
            "occ-bg".into(),
            bg_task(
                "occ-bg",
                "sleep 3",
                None,
                system_ago(3),
                BgTaskStatus::Running,
            ),
        );

        let mut l1 = idle_agent(L1);
        attach(
            &mut l1,
            nested_info("l2-older", Some(L1), Some(1), t_l2_older),
            l2_older,
        );
        attach(&mut l1, l3_older_info, thinking_agent("l3-older"));
        attach(&mut l1, finished, thinking_agent("l2-finished"));
        attach(
            &mut l1,
            nested_info("l2-newer", Some(L1), Some(1), t_l2_newer),
            l2_newer,
        );
        attach(
            &mut l1,
            l3_newer_info,
            tool_agent("l3-newer", "search_replace"),
        );
        attach(&mut l1, occ_turn, thinking_agent("l2-occ-turn"));
        attach(&mut l1, occ_bg, occ_bg_view);
        attach(&mut l1, occ_idle, idle_agent("l2-occ-idle"));

        assert_l1_state(&l1, "children_running");
        let look = look_state_from_agent(&l1);
        let ids: Vec<&str> = look.descendants.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "l2-older",
                "l3-older",
                "l2-newer",
                "l3-newer",
                "l2-occ-turn",
                "l2-occ-bg",
            ],
            "parent-before-child: each L2 then that L2's L3s in started_at order; skip finished and idle occupancy-restore"
        );
        assert_eq!(look.descendants[0].layer, "L2");
        assert_eq!(look.descendants[0].parent, L1);
        assert_eq!(look.descendants[0].state, "children_running");
        assert_eq!(look.descendants[0].tool, "");
        elapsed_near(look.descendants[0].elapsed_secs, t_l2_older);

        assert_eq!(look.descendants[1].layer, "L3");
        assert_eq!(look.descendants[1].parent, "l2-older");
        assert_eq!(look.descendants[1].state, "thinking");
        elapsed_near(look.descendants[1].elapsed_secs, t_l3_older);

        assert_eq!(look.descendants[2].layer, "L2");
        assert_eq!(look.descendants[2].parent, L1);
        assert_eq!(look.descendants[2].state, "children_running");

        assert_eq!(look.descendants[3].layer, "L3");
        assert_eq!(look.descendants[3].parent, "l2-newer");
        assert_eq!(look.descendants[3].state, "tool_running");
        assert_eq!(look.descendants[3].tool, "search_replace");
        elapsed_near(look.descendants[3].elapsed_secs, t_l3_newer);

        assert_eq!(look.descendants[4].id, "l2-occ-turn");
        assert_eq!(look.descendants[4].layer, "L2");
        assert_eq!(look.descendants[4].state, "thinking");
        elapsed_near(look.descendants[4].elapsed_secs, t_occ_turn);

        assert_eq!(look.descendants[5].id, "l2-occ-bg");
        assert_eq!(look.descendants[5].layer, "L2");
        assert_eq!(look.descendants[5].state, "children_running");
        elapsed_near(look.descendants[5].elapsed_secs, t_occ_bg);

        assert!(
            look.descendants.iter().all(|row| row.id != "l2-finished"),
            "finished descendants must not appear"
        );
        assert!(
            look.descendants.iter().all(|row| row.id != "l2-occ-idle"),
            "idle occupancy-restore descendants must not appear"
        );
    }

    /// Only Running bg tasks. command is description if Some, else command. L1 first, then descendant-row order.
    #[test]
    fn look_state_from_agent_lists_running_background_shell_commands() {
        let l2b_started = instant_ago(40);
        let l3b_started = instant_ago(30);
        let l2a_started = instant_ago(20);
        let l3a_started = instant_ago(10);

        let l1_old = system_ago(25);
        let l1_new = system_ago(18);
        let l2b_bg = system_ago(12);
        let l2a_bg = system_ago(8);
        let l3a_bg = system_ago(4);

        let l3b_info = nested_info("l3-b", Some("l2-b"), Some(2), l3b_started);
        let mut l2b = idle_agent("l2-b");
        l2b.session.bg_tasks.insert(
            "l2b-run".into(),
            bg_task("l2b-run", "rg older", None, l2b_bg, BgTaskStatus::Running),
        );
        l2b.session.bg_tasks.insert(
            "l2b-fail".into(),
            bg_task(
                "l2b-fail",
                "should-omit",
                None,
                system_ago(11),
                BgTaskStatus::Failed,
            ),
        );
        attach(&mut l2b, l3b_info.clone(), idle_agent("l3-b"));

        let l3a_info = nested_info("l3-a", Some("l2-a"), Some(2), l3a_started);
        let mut l3a = idle_agent("l3-a");
        l3a.session.bg_tasks.insert(
            "l3a-run".into(),
            bg_task(
                "l3a-run",
                "cargo test",
                Some("named tests"),
                l3a_bg,
                BgTaskStatus::Running,
            ),
        );
        let mut l2a = idle_agent("l2-a");
        l2a.session.bg_tasks.insert(
            "l2a-run".into(),
            bg_task("l2a-run", "rg newer", None, l2a_bg, BgTaskStatus::Running),
        );
        attach(&mut l2a, l3a_info.clone(), l3a);

        let mut l1 = idle_agent(L1);
        l1.session.bg_tasks.insert(
            "l1-done".into(),
            bg_task(
                "l1-done",
                "echo done",
                None,
                system_ago(40),
                BgTaskStatus::Done,
            ),
        );
        l1.session.bg_tasks.insert(
            "l1-old".into(),
            bg_task("l1-old", "sleep 30", None, l1_old, BgTaskStatus::Running),
        );
        l1.session.bg_tasks.insert(
            "l1-new".into(),
            bg_task(
                "l1-new",
                "sleep 99",
                Some("wait for compile"),
                l1_new,
                BgTaskStatus::Running,
            ),
        );
        attach(
            &mut l1,
            nested_info("l2-b", Some(L1), Some(1), l2b_started),
            l2b,
        );
        attach(&mut l1, l3b_info, idle_agent("l3-b"));
        attach(
            &mut l1,
            nested_info("l2-a", Some(L1), Some(1), l2a_started),
            l2a,
        );
        let mut l3a_on_l1 = idle_agent("l3-a");
        l3a_on_l1.session.bg_tasks.insert(
            "l3a-run".into(),
            bg_task(
                "l3a-run",
                "cargo test",
                Some("named tests"),
                l3a_bg,
                BgTaskStatus::Running,
            ),
        );
        attach(&mut l1, l3a_info, l3a_on_l1);

        assert_l1_state(&l1, "children_running");
        let look = look_state_from_agent(&l1);
        let desc_ids: Vec<&str> = look.descendants.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(desc_ids, vec!["l2-b", "l3-b", "l2-a", "l3-a"]);

        let owners: Vec<&str> = look
            .bg_commands
            .iter()
            .map(|row| row.owner.as_str())
            .collect();
        assert_eq!(
            owners,
            vec![L1, L1, "l2-b", "l2-a", "l3-a"],
            "bg_commands: L1 first, then descendant-row order, then start_time within an owner"
        );
        let commands: Vec<&str> = look
            .bg_commands
            .iter()
            .map(|row| row.command.as_str())
            .collect();
        assert_eq!(
            commands,
            vec![
                "sleep 30",
                "wait for compile",
                "rg older",
                "rg newer",
                "named tests",
            ]
        );
        assert!(
            look.bg_commands
                .iter()
                .all(|row| row.command != "should-omit" && row.command != "echo done"),
            "only BgTaskStatus::Running rows: {:?}",
            look.bg_commands
        );
        bg_elapsed_near(look.bg_commands[0].elapsed_secs, l1_old);
        bg_elapsed_near(look.bg_commands[1].elapsed_secs, l1_new);
        bg_elapsed_near(look.bg_commands[2].elapsed_secs, l2b_bg);
        bg_elapsed_near(look.bg_commands[3].elapsed_secs, l2a_bg);
        bg_elapsed_near(look.bg_commands[4].elapsed_secs, l3a_bg);
    }

    /// HB-14: `bus look` `state_secs` must tick while L1 is thinking.
    /// Injected Instant. No wall sleep. Must not stay 0 while mid-turn.
    #[test]
    fn look_state_secs_ticks_while_thinking() {
        let started = instant_ago(7);
        let mut agent = thinking_agent(L1);
        agent.turn_started_at = Some(started);
        // Product currently leaves activity_started_at unset on thinking.
        agent.activity_started_at = None;
        let look = look_state_from_agent(&agent);
        assert_eq!(look.state, "thinking");
        assert!(
            look.state_secs > 0,
            "state_secs must not stay 0 while thinking; got {}",
            look.state_secs
        );
        elapsed_near(look.state_secs, started);
    }

    /// HB-14: `state_secs` ticks in `tool_running` from the current look state clock.
    #[test]
    fn look_state_secs_ticks_while_tool_running() {
        let started = instant_ago(11);
        let mut agent = tool_agent(L1, "read");
        agent.turn_started_at = Some(started);
        agent.activity_started_at = Some(started);
        let look = look_state_from_agent(&agent);
        assert_eq!(look.state, "tool_running");
        assert!(
            look.state_secs > 0,
            "state_secs must not stay 0 while tool_running; got {}",
            look.state_secs
        );
        elapsed_near(look.state_secs, started);
    }

    /// HB-14: `state_secs` ticks in `children_running` from the current look state.
    #[test]
    fn look_state_secs_ticks_while_children_running() {
        let started = instant_ago(9);
        let mut l1 = idle_agent(L1);
        l1.activity_started_at = Some(started);
        attach(
            &mut l1,
            nested_info("l2-idle", None, Some(1), started),
            idle_agent("l2-idle"),
        );
        let look = look_state_from_agent(&l1);
        assert_eq!(look.state, "children_running");
        assert!(
            look.state_secs > 0,
            "state_secs must not stay 0 while children_running; got {}",
            look.state_secs
        );
        elapsed_near(look.state_secs, started);
    }

    /// Isolated Preview leftover is leftover. Track the current thinking clock,
    /// not a leftover Isolated Preview present clock.
    #[test]
    fn look_state_secs_tracks_current_thinking_not_leftover_isolated_preview_present_clock() {
        let leftover_present = instant_ago(90);
        let thinking = instant_ago(5);
        let mut agent = thinking_agent(L1);
        agent.plan_decision_resolved = true;
        mount_plan_preview(&mut agent);
        agent.activity_started_at = Some(thinking);
        agent.turn_started_at = Some(thinking);
        let _ = leftover_present;
        let look = look_state_from_agent(&agent);
        assert_eq!(
            look.state, "thinking",
            "Isolated Preview leftover is leftover; Isolated Preview is not exclusive /plan"
        );
        assert!(
            look.state_secs > 0,
            "state_secs must not stay 0 while thinking under leftover Isolated Preview; got {}",
            look.state_secs
        );
        elapsed_near(look.state_secs, thinking);
        assert!(
            look.state_secs.abs_diff(90) > 2,
            "state_secs must track current thinking, not leftover Isolated Preview present clock; got {}",
            look.state_secs
        );
    }
}

/// Injection API (quote for the implement report): there was no `AcceptedBus`
/// inject helper in these tests. The live path is `LISTENERS.insert` plus a
/// length-prefixed Unix socket write (`send_look` / Stream D TOON) and
/// `poll_connects`, same as the TUI drain.
#[cfg(test)]
mod look_stream_d_activity_tests {
    use super::{
        BindRequest, LISTENERS, SessionLayer, bind_session_socket, last_presented_store_blocked,
        poll_connects, publish_last_presented_from_app, query_ok_has_connected_client,
        unbind_live_session,
    };
    use crate::app::agent::{AgentId, AgentState};
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::app_view::AppView;
    use crate::app::app_view::tests::test_app;
    use agent_client_protocol::v1::schema as acp;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Style;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;
    use xai_grok_shell::session_bus::act_inbox::{self, PendingAct};
    use xai_grok_shell::session_bus::listen::{
        send_look, send_screen, set_session_connected_client,
    };

    /// Bind temp is `$XDG_RUNTIME_DIR/grok-oss/{id}.sock.{pid}.tmp`.
    /// Linux `sockaddr_un.sun_path` is 108 bytes. Pin under `/tmp` with prefix `e`.
    fn short_temp(expect: &'static str) -> TempDir {
        tempfile::Builder::new()
            .prefix("e")
            .tempdir_in("/tmp")
            .expect(expect)
    }

    fn unique_session_id(tag: &str) -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        format!("e{:.6}-{:x}", tag, N.fetch_add(1, Ordering::Relaxed))
    }

    struct ArmedListen {
        app: AppView,
        session_id: String,
        socket_path: PathBuf,
        agent_id: AgentId,
        xdg: TempDir,
    }

    impl Drop for ArmedListen {
        fn drop(&mut self) {
            unbind_live_session(&self.session_id);
        }
    }

    fn arm_listen(tag: &str) -> ArmedListen {
        let xdg = short_temp("xdg temp");
        let session_id = unique_session_id(tag);
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: xdg.path(),
            session_id: &session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind L1 bus socket");
        let socket_path = listener.socket_path().to_path_buf();
        set_session_connected_client(&session_id, "e2e").expect("LiveMeta connected_client");
        LISTENERS.with(|cell| {
            cell.borrow_mut().insert(session_id.clone(), listener);
        });
        let mut app = test_app();
        let mut agent = make_agent();
        agent.session.session_id = Some(acp::SessionId::new(session_id.clone()));
        let agent_id = agent.session.id;
        agent
            .bus_arm
            .connect(&session_id, "e2e", true)
            .expect("arm chip");
        agent.bus_arm.clear_last_activity();
        app.agents.insert(agent_id, agent);
        ArmedListen {
            app,
            session_id,
            socket_path,
            agent_id,
            xdg,
        }
    }

    fn last_activity(armed: &ArmedListen) -> Option<Instant> {
        armed
            .app
            .agents
            .get(&armed.agent_id)
            .and_then(|agent| agent.bus_arm.last_activity_instant())
    }

    fn poll_until_activity(armed: &mut ArmedListen) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            poll_connects(&mut armed.app);
            if last_activity(armed).is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn send_kind_frame(socket_path: &Path, kind: &str) {
        let payload = format!("v: 1\nkind: {kind}\n");
        let start = Instant::now();
        let mut last = None;
        while start.elapsed() < Duration::from_secs(2) {
            match UnixStream::connect(socket_path) {
                Ok(mut stream) => {
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
                    frame.extend_from_slice(payload.as_bytes());
                    if stream.write_all(&frame).is_err() {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    let _ = stream.shutdown(std::net::Shutdown::Write);
                    let mut buf = Vec::new();
                    let _ = stream.read_to_end(&mut buf);
                    let text = String::from_utf8_lossy(&buf);
                    if text.contains(&format!("kind: {kind}.ok")) {
                        return;
                    }
                    last = Some(format!("reply was {text:?}"));
                }
                Err(err) => last = Some(err.to_string()),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("send {kind} failed: {last:?}");
    }

    #[test]
    fn cli_look_on_armed_session_stamps_last_activity_at() {
        let mut armed = arm_listen("look");
        assert!(
            last_activity(&armed).is_none(),
            "fixture clears connect stamp so look is the activity"
        );
        let start = Instant::now();
        let mut look_ok = false;
        while start.elapsed() < Duration::from_secs(2) {
            if send_look(armed.xdg.path(), &armed.session_id).is_ok() {
                look_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(look_ok, "CLI look must receive look.ok");
        assert!(
            poll_until_activity(&mut armed),
            "CLI look on an armed session must stamp last_activity_at"
        );
        let now = Instant::now();
        let arm = armed.app.agents.get(&armed.agent_id).expect("armed agent");
        assert!(
            arm.bus_arm.last_activity_instant().is_some(),
            "CLI look must stamp last_activity_at"
        );
        assert!(
            arm.bus_arm.pulse_window_active(now),
            "CLI look must pulse the chip within 500 ms"
        );
    }

    #[test]
    fn cli_stream_d_reads_on_armed_session_stamp_last_activity_at() {
        for kind in ["query", "score", "subagents", "transcript", "owns"] {
            let mut armed = arm_listen(kind);
            assert!(
                last_activity(&armed).is_none(),
                "fixture clears connect stamp so {kind} is the activity"
            );
            send_kind_frame(&armed.socket_path, kind);
            assert!(
                poll_until_activity(&mut armed),
                "Stream D {kind} from a bus client must stamp last_activity_at"
            );
            let now = Instant::now();
            let arm = armed.app.agents.get(&armed.agent_id).expect("armed agent");
            assert!(
                arm.bus_arm.last_activity_instant().is_some(),
                "Stream D {kind} must stamp last_activity_at"
            );
            assert!(
                arm.bus_arm.pulse_window_active(now),
                "Stream D {kind} must pulse the chip within 500 ms"
            );
        }
    }

    #[test]
    fn tui_disconnect_detect_query_does_not_stamp_last_activity_at() {
        let mut armed = arm_listen("tui-query");
        assert!(
            last_activity(&armed).is_none(),
            "fixture clears connect stamp"
        );
        let start = Instant::now();
        let mut saw_connected = false;
        while start.elapsed() < Duration::from_secs(2) {
            if query_ok_has_connected_client(&armed.socket_path) == Some(true) {
                saw_connected = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            saw_connected,
            "TUI disconnect-detect query must receive query.ok with connected_client"
        );
        poll_connects(&mut armed.app);
        assert!(
            last_activity(&armed).is_none(),
            "TUI disconnect-detect query must not stamp last_activity_at"
        );
        std::thread::sleep(Duration::from_millis(20));
        poll_connects(&mut armed.app);
        assert!(
            last_activity(&armed).is_none(),
            "a later poll must not drain TUI disconnect-detect query as bus-client activity"
        );
    }

    fn poll_adapter_until_activity(armed: &mut ArmedListen) -> Option<bool> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            let redraw = crate::app::bus_adapter::poll(&mut armed.app);
            if last_activity(armed).is_some() {
                return Some(redraw);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn cli_look_on_armed_session_requests_redraw_from_poll() {
        let mut armed = arm_listen("look-redraw");
        assert!(
            last_activity(&armed).is_none(),
            "fixture clears connect stamp so look is the activity"
        );
        let start = Instant::now();
        let mut look_ok = false;
        while start.elapsed() < Duration::from_secs(2) {
            if send_look(armed.xdg.path(), &armed.session_id).is_ok() {
                look_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(look_ok, "CLI look must receive look.ok");
        let redraw = poll_adapter_until_activity(&mut armed)
            .expect("CLI look on an armed session must stamp last_activity_at");
        assert!(
            redraw,
            "a bus look on an armed session must make poll request a redraw"
        );
    }

    #[test]
    fn cli_stream_d_reads_on_armed_session_request_redraw_from_poll() {
        for kind in ["query", "score", "subagents", "transcript", "owns"] {
            let mut armed = arm_listen(&format!("stream-d-redraw-{kind}"));
            assert!(
                last_activity(&armed).is_none(),
                "fixture clears connect stamp so {kind} is the activity"
            );
            send_kind_frame(&armed.socket_path, kind);
            let redraw = poll_adapter_until_activity(&mut armed).unwrap_or_else(|| {
                panic!("{kind} on an armed session must stamp last_activity_at")
            });
            assert!(
                redraw,
                "Stream D {kind} on an armed session must make poll request a redraw"
            );
        }
    }

    fn bump_identity_mtime(path: &Path) {
        let current = std::fs::metadata(path)
            .ok()
            .and_then(|meta| meta.modified().ok());
        if let Ok(file) = std::fs::File::options().write(true).open(path) {
            if let Some(current) = current {
                let bumped = current + Duration::from_secs(2);
                if file.set_modified(bumped).is_ok() {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1100));
        let bytes = std::fs::read(path).expect("reread for mtime");
        std::fs::write(path, bytes).expect("rewrite for mtime");
    }

    fn status_label(listen: &ArmedListen) -> Option<String> {
        listen
            .app
            .agents
            .get(&listen.agent_id)
            .and_then(|agent| agent.bus_arm.status_chip())
    }

    fn bind_unconnected(tag: &str) -> (ArmedListen, tempfile::TempDir) {
        let grok_home = short_temp("grok home");
        std::fs::write(
            grok_home.path().join("config.toml"),
            "[bus]\nallow_act = true\n",
        )
        .expect("write bus config");
        let xdg = short_temp("xdg temp");
        let session_id = unique_session_id(tag);
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: xdg.path(),
            session_id: &session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind L1 bus socket");
        LISTENERS.with(|cell| {
            cell.borrow_mut().insert(session_id.clone(), listener);
        });
        let mut app = test_app();
        let mut agent = make_agent();
        agent.session.session_id = Some(acp::SessionId::new(session_id.clone()));
        let agent_id = agent.session.id;
        app.agents.insert(agent_id, agent);
        (
            ArmedListen {
                app,
                session_id,
                socket_path: PathBuf::new(),
                agent_id,
                xdg,
            },
            grok_home,
        )
    }

    #[test]
    fn connected_client_label_updates_live_on_rename_via_bus_frame() {
        let (mut listen, grok_home) = bind_unconnected("rename-frame");
        let _thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let _xdg_env = crate::test_util::EnvVarGuard::set("XDG_RUNTIME_DIR", listen.xdg.path());
        let _home_env = crate::test_util::EnvVarGuard::set("GROK_HOME", grok_home.path());
        xai_grok_shell::session_bus::listen::send_connect_identity(
            listen.xdg.path(),
            &listen.session_id,
            "fixture-bot",
            Some("Fixture Bot"),
            None,
        )
        .expect("connect identity");
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            poll_connects(&mut listen.app);
            if status_label(&listen).as_deref() == Some("◉ Fixture Bot") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            status_label(&listen).as_deref(),
            Some("◉ Fixture Bot"),
            "connect client_label is the status indicator"
        );
        listen
            .app
            .agents
            .get(&listen.agent_id)
            .expect("agent")
            .bus_arm
            .refuse_act_for_client("fixture-bot")
            .expect("auth stays on client id after labeled connect");
        let xdg_path = listen.xdg.path().to_path_buf();
        let session_id = listen.session_id.clone();
        let handle = std::thread::spawn(move || {
            xai_grok_shell::session_bus::listen::send_type_labeled(
                &xdg_path,
                &session_id,
                "type",
                "fixture-bot",
                Some("Fixture Bot Renamed"),
                "bus-type-label-1",
                "hello",
            )
        });
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            poll_connects(&mut listen.app);
            if status_label(&listen).as_deref() == Some("◉ Fixture Bot Renamed") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        handle
            .join()
            .expect("type thread")
            .expect("type labeled reply");
        assert_eq!(
            status_label(&listen).as_deref(),
            Some("◉ Fixture Bot Renamed"),
            "act client_label updates the status indicator live"
        );
        listen
            .app
            .agents
            .get(&listen.agent_id)
            .expect("agent")
            .bus_arm
            .refuse_act_for_client("fixture-bot")
            .expect("auth stays on client id after rename");
        assert!(
            listen
                .app
                .agents
                .get(&listen.agent_id)
                .expect("agent")
                .bus_arm
                .is_armed(),
            "rename keeps the connection"
        );
    }

    #[test]
    fn connected_client_label_updates_live_on_identity_file_mtime_change() {
        let (mut listen, grok_home) = bind_unconnected("ident-mtime");
        let identity_path = grok_home.path().join("bus_client.json");
        std::fs::write(
            &identity_path,
            r#"{"client_id":"fixture-bot","display_name":"Fixture Bot"}"#,
        )
        .expect("write identity json");
        let _thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let _xdg_env = crate::test_util::EnvVarGuard::set("XDG_RUNTIME_DIR", listen.xdg.path());
        let _home_env = crate::test_util::EnvVarGuard::set("GROK_HOME", grok_home.path());
        xai_grok_shell::session_bus::listen::send_connect_identity(
            listen.xdg.path(),
            &listen.session_id,
            "fixture-bot",
            Some("Fixture Bot"),
            Some(identity_path.to_str().expect("utf8 identity path")),
        )
        .expect("connect identity");
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            poll_connects(&mut listen.app);
            if status_label(&listen).as_deref() == Some("◉ Fixture Bot") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            status_label(&listen).as_deref(),
            Some("◉ Fixture Bot"),
            "connect uses the identity display name"
        );
        std::fs::write(
            &identity_path,
            r#"{"client_id":"fixture-bot","display_name":"Fixture Bot Renamed"}"#,
        )
        .expect("rewrite identity json");
        bump_identity_mtime(&identity_path);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            poll_connects(&mut listen.app);
            if status_label(&listen).as_deref() == Some("◉ Fixture Bot Renamed") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            status_label(&listen).as_deref(),
            Some("◉ Fixture Bot Renamed"),
            "identity file mtime change updates the status indicator"
        );
        listen
            .app
            .agents
            .get(&listen.agent_id)
            .expect("agent")
            .bus_arm
            .refuse_act_for_client("fixture-bot")
            .expect("auth stays on client id after identity rename");
        assert!(
            listen
                .app
                .agents
                .get(&listen.agent_id)
                .expect("agent")
                .bus_arm
                .is_armed(),
            "identity rename keeps the connection"
        );
    }

    #[test]
    fn bus_screen_serves_published_last_presented_rows_not_empty_default_viewport() {
        let armed = arm_listen("screen-pub");
        let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 24, 3));
        buffer.set_string(0, 0, "[↗]", ratatui::style::Style::default());
        buffer.set_string(0, 1, "Isolated Preview", ratatui::style::Style::default());
        super::publish_last_presented_buffer(&armed.session_id, &buffer);
        let reply =
            xai_grok_shell::session_bus::listen::send_screen(armed.xdg.path(), &armed.session_id)
                .expect("screen.ok from the published last-presented buffer");
        let joined = reply.rows.join("\n");
        assert!(
            !(reply.width == 0 && reply.height == 0 && joined.trim().is_empty()),
            "empty default viewport is not the served reply when a buffer was published; got {joined:?} {}x{}",
            reply.width,
            reply.height
        );
        assert!(
            joined.contains("Isolated Preview"),
            "rows must come from the published buffer, got {joined:?}"
        );
        assert_eq!(reply.width, 24);
        assert_eq!(reply.height, 3);
    }

    #[test]
    fn bus_screen_first_missing_viewport_publishes_while_turn_running() {
        let mut armed = arm_listen("screen-first-missing");
        armed
            .app
            .agents
            .get_mut(&armed.agent_id)
            .expect("agent")
            .session
            .state = crate::app::agent::AgentState::TurnRunning;
        assert!(
            !super::last_presented_store_blocked(&armed.app),
            "first-missing viewport must publish while a turn is running"
        );
        let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 24, 3));
        buffer.set_string(
            0,
            0,
            "L1_BUS_SCREEN_PROMPT",
            ratatui::style::Style::default(),
        );
        super::publish_last_presented_from_app(&armed.app, &buffer);
        let reply =
            xai_grok_shell::session_bus::listen::send_screen(armed.xdg.path(), &armed.session_id)
                .expect("ordinary bus screen must not be no_presented during a running turn");
        let joined = reply.rows.join("\n");
        assert!(
            joined.contains("L1_BUS_SCREEN_PROMPT"),
            "first-missing rows must be the presented grid, got {joined:?}"
        );
        assert!(
            super::last_presented_store_blocked(&armed.app),
            "later paints stay blocked while the turn is running after the first viewport"
        );
    }

    /// HB-14: `bus type --stdin --submit` of a non-`/plan` prompt (type then
    /// Enter) must unfreeze last-presented so `bus screen` is the thinking
    /// frame, not the pre-submit composer. Isolated Preview leftover stays
    /// leftover. Isolated Preview is not exclusive `/plan`.
    #[test]
    fn bus_type_submit_non_plan_refreshes_frozen_last_presented_to_thinking_frame() {
        const PROMPT: &str = "update the auth gate please";
        let mut armed = arm_listen("hb14-type-submit");
        let mut frozen = Buffer::empty(Rect::new(0, 0, 48, 4));
        frozen.set_string(0, 0, "FROZEN_PRE_SUBMIT_PAINT", Style::default());
        frozen.set_string(0, 1, PROMPT, Style::default());
        publish_last_presented_from_app(&armed.app, &frozen);
        let before =
            xai_grok_shell::session_bus::listen::send_screen(armed.xdg.path(), &armed.session_id)
                .expect("bus screen from frozen last-presented");
        let before_rows = before.rows.join("\n");
        assert!(
            before_rows.contains("FROZEN_PRE_SUBMIT_PAINT"),
            "pre-submit bus screen must be the frozen paint; got {before_rows:?}"
        );

        act_inbox::enqueue(
            &armed.session_id,
            PendingAct {
                method: "type".into(),
                text: PROMPT.into(),
                client: "e2e".into(),
                origin_id: format!("{}-type", armed.session_id),
            },
        );
        assert!(
            crate::app::bus_adapter::poll(&mut armed.app),
            "poll must drain type of a non-/plan prompt"
        );
        act_inbox::enqueue(
            &armed.session_id,
            PendingAct {
                method: "key".into(),
                text: "Enter".into(),
                client: "e2e".into(),
                origin_id: format!("{}-key", armed.session_id),
            },
        );
        assert!(
            crate::app::bus_adapter::poll(&mut armed.app),
            "poll must drain bus key Enter after type (type --stdin --submit)"
        );
        {
            let agent = armed
                .app
                .agents
                .get_mut(&armed.agent_id)
                .expect("agent after type --submit");
            if !agent.session.state.is_turn_running() {
                agent.session.state = AgentState::TurnRunning;
            }
        }
        assert!(
            !last_presented_store_blocked(&armed.app),
            "bus type --stdin --submit of a non-/plan prompt must request last_presented refresh so bus screen is not frozen on the pre-submit paint"
        );

        let mut live = Buffer::empty(Rect::new(0, 0, 48, 4));
        live.set_string(0, 0, "LIVE_THINKING_FRAME", Style::default());
        live.set_string(0, 1, PROMPT, Style::default());
        live.set_string(0, 2, "CLEARED_COMPOSER", Style::default());
        publish_last_presented_from_app(&armed.app, &live);
        let after = send_screen(armed.xdg.path(), &armed.session_id)
            .expect("bus screen after generic type --submit");
        let after_rows = after.rows.join("\n");
        assert!(
            after_rows.contains("LIVE_THINKING_FRAME"),
            "bus screen must refresh to the live thinking frame, got {after_rows:?}"
        );
        assert!(
            after_rows.contains("CLEARED_COMPOSER"),
            "bus screen must show the cleared composer after type --submit / key Enter, got {after_rows:?}"
        );
        assert!(
            !after_rows.contains("FROZEN_PRE_SUBMIT_PAINT"),
            "bus screen must not stay the pre-submit paint, got {after_rows:?}"
        );
    }

    #[test]
    fn bus_screen_png_from_published_buffer_matches_tui_screenshot_not_solid_gray() {
        let armed = arm_listen("screen-png");
        let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 24, 3));
        buffer.set_string(0, 0, "[↗]", ratatui::style::Style::default());
        buffer.set_string(0, 1, "Isolated Preview", ratatui::style::Style::default());
        super::publish_last_presented_buffer(&armed.session_id, &buffer);
        let path = PathBuf::from("/tmp").join(format!("e{:.6}.png", armed.session_id));
        let _ = std::fs::remove_file(&path);
        let request = xai_grok_shell::session_bus::screen::ScreenRequest {
            ansi: false,
            png: Some(path.clone()),
            subagent: None,
            ocr: false,
        };
        let reply = xai_grok_shell::session_bus::listen::send_screen_request(
            armed.xdg.path(),
            &armed.session_id,
            &request,
        )
        .expect("screen.ok with png from the published buffer");
        assert_eq!(reply.png.as_deref(), Some(path.as_path()));
        let written = std::fs::read(&path).expect("read written png");
        let _ = std::fs::remove_file(&path);
        assert!(
            written.starts_with(xai_grok_pager_render::tui_screenshot::PNG_MAGIC),
            "PNG_MAGIC must stay on the socket --png path"
        );
        let expected = xai_grok_pager_render::tui_screenshot::encode_ratatui_buffer_as_png(&buffer)
            .expect("encode published Buffer");
        assert_eq!(
            written, expected,
            "socket --png must write encode_ratatui_buffer_as_png of the published Buffer, not a solid gray dummy"
        );
    }
}

#[cfg(test)]
mod ingest_wiring_tests {
    use super::{occupancy_path_for_agent, skip_ingest_agent};
    use crate::app::agent_view::ChildLink;
    use crate::app::agent_view::test_fixtures::make_agent;
    use agent_client_protocol::v1::schema as acp;
    use std::path::Path;
    use xai_grok_shell::session_bus::should_skip_ingest;

    #[test]
    fn look_publish_handler_calls_consider_look_change() {
        let src = include_str!("bus_listen.rs");
        let idx = src
            .find("fn publish_live_sessions")
            .expect("publish_live_sessions");
        let body = &src[idx..idx.saturating_add(2500)];
        assert!(
            body.contains("ingest_look_if_changed"),
            "look-state publish must call ingest_look_if_changed"
        );
        assert!(
            src.contains("consider_look_change("),
            "look ingest must call consider_look_change"
        );
        assert!(
            src.contains("maybe_flush_outbox("),
            "look ingest must flush the outbox"
        );
    }

    #[test]
    fn skip_ingest_skips_child_views() {
        let mut parent = make_agent();
        parent.session.session_id = Some(acp::SessionId::new("parent"));
        let mut child = make_agent();
        child.session.session_id = Some(acp::SessionId::new("child"));
        parent.insert_subagent_view(
            "child".into(),
            Box::new(child),
            ChildLink::unaddressable(acp::SessionId::new("parent")),
        );
        let child = parent.subagent_view("child").expect("inserted child view");
        assert!(
            skip_ingest_agent(child),
            "AgentRole::Child must skip ingest"
        );
        assert!(
            !skip_ingest_agent(&parent),
            "root views must not skip ingest"
        );
        let occupancy = occupancy_path_for_agent(child).expect("child occupancy");
        assert!(
            occupancy.to_string_lossy().contains("/subagents/"),
            "child occupancy must include /subagents/, got {occupancy:?}"
        );
    }

    #[test]
    fn skip_ingest_skips_occupancy_under_subagents() {
        let path = Path::new("/tmp/sessions/sid/subagents/child/nested_occupancy.json");
        assert!(
            should_skip_ingest(false, Some(path)),
            "occupancy path containing /subagents/ must skip ingest"
        );
        assert!(
            !should_skip_ingest(false, None),
            "root occupancy None must not skip"
        );
    }
}

#[cfg(test)]
mod session_replaced_tests {
    use super::{LISTENERS, publish_live_sessions, unbind_live_session};
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::app_view::tests::test_app;
    use agent_client_protocol::v1::schema as acp;
    use std::os::unix::net::UnixStream;
    use tempfile::TempDir;
    use xai_grok_test_support::EnvGuard;

    fn short_temp() -> TempDir {
        tempfile::Builder::new()
            .prefix("e")
            .tempdir_in("/tmp")
            .expect("short temp dir")
    }

    /// Grok OSS: #301. Starting a new session in the same process must close
    /// the old session's bus socket and unlink it, so `bus sessions` shows one
    /// live entry per process.
    #[test]
    #[serial_test::serial]
    fn starting_a_new_session_in_the_same_process_unbinds_the_old_bus_socket() {
        let xdg = short_temp();
        let _env = EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let old_id = "eold".to_string();
        let new_id = "enew".to_string();
        let mut app = test_app();
        let mut agent = make_agent();
        let agent_id = agent.session.id;
        agent.session.session_id = Some(acp::SessionId::new(old_id.clone()));
        app.agents.insert(agent_id, agent);

        publish_live_sessions(&app);
        let old_path = LISTENERS
            .with(|cell| {
                cell.borrow()
                    .get(&old_id)
                    .map(|l| l.socket_path().to_path_buf())
            })
            .expect("the first session is bound");
        assert!(old_path.exists(), "old socket exists while it is live");

        // The pager replaces the session inside the same agent view.
        if let Some(agent) = app.agents.get_mut(&agent_id) {
            agent.session.session_id = Some(acp::SessionId::new(new_id.clone()));
        }
        publish_live_sessions(&app);

        assert!(!old_path.exists(), "the old socket file is unlinked");
        assert!(
            UnixStream::connect(&old_path).is_err(),
            "a connect to the old socket fails"
        );
        let mut bound: Vec<String> = LISTENERS.with(|cell| cell.borrow().keys().cloned().collect());
        bound.sort();
        assert_eq!(bound, vec![new_id.clone()], "only the new session is bound");
        unbind_live_session(&new_id);
    }
}

#[cfg(test)]
mod publish_live_sessions_rearm_tests {
    use super::{publish_live_sessions, unbind_live_session};
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::app_view::tests::test_app;
    use agent_client_protocol::v1::schema as acp;
    use xai_grok_shell::session_bus::listen::set_session_act_armed;
    use xai_grok_shell::session_bus::methods::{BusListContext, bus_sessions};
    use xai_grok_test_support::EnvGuard;

    fn unique_session(tag: &str) -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        format!("e{:.6}-{:x}", tag, N.fetch_add(1, Ordering::Relaxed))
    }

    fn short_temp(expect: &'static str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("e")
            .tempdir_in("/tmp")
            .expect(expect)
    }

    /// After bind, LiveMeta can be cleared while `bus_arm` is still armed.
    /// A later `publish_live_sessions` frame must not restore `act_armed`.
    #[cfg(unix)]
    #[test]
    #[serial_test::serial]
    fn publish_live_sessions_after_live_meta_cleared_does_not_rearm() {
        let xdg = short_temp("xdg");
        let grok_home = short_temp("grok_home");
        let _xdg = EnvGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
        let session = unique_session("cleared");
        let mut app = test_app();
        let mut agent = make_agent();
        agent.session.session_id = Some(acp::SessionId::new(session.clone()));
        agent
            .bus_arm
            .connect_identity(&session, "e2e", "Elephant", None, true)
            .expect("connect");
        app.agents.insert(agent.session.id, agent);

        publish_live_sessions(&app);
        let ctx = BusListContext {
            xdg_runtime_dir: xdg.path(),
            grok_home: grok_home.path(),
        };
        let rows = bus_sessions(&ctx).expect("sessions after bind");
        let row = rows.iter().find(|row| row.id == session).expect("live row");
        assert!(
            row.act_armed,
            "first bind syncs restored bus_arm into LiveMeta"
        );

        set_session_act_armed(&session, false).expect("clear LiveMeta");
        let rows = bus_sessions(&ctx).expect("sessions after clear");
        let row = rows.iter().find(|row| row.id == session).expect("live row");
        assert!(!row.act_armed, "cleared LiveMeta.act_armed");
        assert!(
            row.connected_client.is_none(),
            "cleared LiveMeta.connected_client"
        );
        assert!(
            app.agents.values().any(|agent| {
                agent.bus_arm.is_armed()
                    && agent.bus_arm.connected_session() == Some(session.as_str())
            }),
            "bus_arm stays armed until apply_accepted_disconnects polls"
        );

        publish_live_sessions(&app);
        let rows = bus_sessions(&ctx).expect("sessions after second publish");
        let row = rows.iter().find(|row| row.id == session).expect("live row");
        assert!(
            !row.act_armed,
            "a later publish_live_sessions frame must not re-arm LiveMeta after it was cleared"
        );
        assert!(
            row.connected_client.is_none(),
            "a later publish_live_sessions frame must not restore connected_client"
        );
        unbind_live_session(&session);
    }
}

#[cfg(test)]
mod ingest_plan_path_resolve_tests {
    use super::ingest_plan_path;
    use crate::app::agent_view::test_agent_view;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    const JSON_ULID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    const NEWER_ULID: &str = "01M9RC9A7JSZTJMY5H34SN6RBA";

    fn set_mtime(path: &Path, newer: bool) {
        let now = SystemTime::now();
        let time = if newer {
            now + Duration::from_secs(2)
        } else {
            now - Duration::from_secs(120)
        };
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open for mtime")
            .set_modified(time)
            .expect("set mtime");
    }

    fn session_dir_for(cwd: &str, session_id: &str) -> PathBuf {
        xai_grok_shell::util::grok_home::sessions_cwd_dir(cwd).join(session_id)
    }

    fn short_temp() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("e")
            .tempdir_in("/tmp")
            .expect("home")
    }

    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn ingest_plan_path_reads_newer_ulid_when_older_plan_md_exists_without_plan_file() {
        let home = short_temp();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(home.path());
        let cwd = "/tmp/ingest-plan-mtime";
        let session_id = "ingest-plan-mtime";
        let session_dir = session_dir_for(cwd, session_id);
        fs::create_dir_all(&session_dir).expect("session dir");
        let plan_md = session_dir.join("plan.md");
        let ulid_path = session_dir.join(format!("plan-{NEWER_ULID}.md"));
        fs::write(&plan_md, "older plan.md\n").expect("plan.md");
        fs::write(&ulid_path, "newer ulid\n").expect("ulid");
        set_mtime(&plan_md, false);
        set_mtime(&ulid_path, true);
        let agent = test_agent_view(Some(session_id), PathBuf::from(cwd));
        assert_eq!(ingest_plan_path(&agent), Some(ulid_path));
    }

    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn ingest_plan_path_reads_ulid_named_in_plan_mode_json() {
        let home = short_temp();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(home.path());
        let cwd = "/tmp/ingest-plan-json";
        let session_id = "ingest-plan-json";
        let session_dir = session_dir_for(cwd, session_id);
        fs::create_dir_all(&session_dir).expect("session dir");
        let plan_md = session_dir.join("plan.md");
        let ulid_name = format!("plan-{JSON_ULID}.md");
        let ulid_path = session_dir.join(&ulid_name);
        fs::write(&ulid_path, "json named ulid\n").expect("ulid");
        fs::write(&plan_md, "newer plan.md must not beat json\n").expect("plan.md");
        set_mtime(&ulid_path, false);
        set_mtime(&plan_md, true);
        fs::write(
            session_dir.join("plan_mode.json"),
            format!(r#"{{"plan_file":"{ulid_name}"}}"#),
        )
        .expect("plan_mode.json");
        let agent = test_agent_view(Some(session_id), PathBuf::from(cwd));
        assert_eq!(ingest_plan_path(&agent), Some(ulid_path));
    }

    #[serial_test::serial(GROK_HOME)]
    #[test]
    fn ingest_plan_path_reads_plan_ulid_when_plan_md_is_missing() {
        let home = short_temp();
        let _guard = xai_dirs::set_thread_grok_home_for_tests(home.path());
        let cwd = "/tmp/ingest-plan-missing";
        let session_id = "ingest-plan-missing";
        let session_dir = session_dir_for(cwd, session_id);
        fs::create_dir_all(&session_dir).expect("session dir");
        let ulid_path = session_dir.join(format!("plan-{JSON_ULID}.md"));
        fs::write(&ulid_path, "only ulid\n").expect("ulid");
        assert!(!session_dir.join("plan.md").exists());
        let agent = test_agent_view(Some(session_id), PathBuf::from(cwd));
        assert_eq!(ingest_plan_path(&agent), Some(ulid_path));
    }
}

#[cfg(test)]
#[path = "bus_listen_quit_idle_tests.rs"]
mod bus_listen_quit_idle_tests;

#[cfg(test)]
#[path = "bus_listen_unregister_look_tests.rs"]
mod bus_listen_unregister_look_tests;

#[cfg(test)]
#[path = "bus_listen_eager_encode_tests.rs"]
mod bus_listen_eager_encode_tests;

#[cfg(all(test, unix))]
#[path = "bus_listen_live_lock_380_tests.rs"]
mod bus_listen_live_lock_380_tests;

#[cfg(test)]
#[path = "look_state_secs_silent_reasoning_idle.rs"]
mod look_state_secs_silent_reasoning_idle;

#[cfg(test)]
#[path = "bus_type_submit_last_presented_and_state_secs.rs"]
mod bus_type_submit_last_presented_and_state_secs;
