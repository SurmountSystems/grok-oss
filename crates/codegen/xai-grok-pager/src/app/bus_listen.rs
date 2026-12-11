//! Bind the live L1 session-bus socket and publish the session title.
//!
//! `LiveMeta` title is in-process. A second `grok-oss bus` process lists
//! sockets under `$XDG_RUNTIME_DIR/grok-oss` and fills titles from disk.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{
    AcceptedBus, BindRequest, PendingSocketAct, PendingSocketExpect, SessionLayer, SessionListener,
    bind_session_socket, set_session_act_armed,
};

use super::app_view::AppView;

thread_local! {
    static LISTENERS: RefCell<HashMap<String, SessionListener>> = RefCell::new(HashMap::new());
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
                    }
                    Err(err) => {
                        tracing::warn!(
                            error = %err,
                            session_id = %id,
                            "session-bus bind failed"
                        );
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
            if let Some(title) = title {
                if let Some(listener) = map.get_mut(&id) {
                    listener.set_title(title);
                }
            }
        }
    });
}

/// True when this TUI process holds at least one session-bus listener.
#[must_use]
pub(crate) fn has_bound_listeners() -> bool {
    LISTENERS.with(|cell| !cell.borrow().is_empty())
}

enum PendingBus {
    Connect {
        session_id: String,
        client: String,
    },
    Act {
        session_id: String,
        act: PendingSocketAct,
    },
    Expect {
        session_id: String,
        pending: PendingSocketExpect,
    },
}

/// Drain queued connect, expect, and typed-act frames. Connecting is the arm.
/// Type from a second process goes over the same socket; BusArm on this TUI replies.
/// Expect is a read: fail unless the latest look contains every string.
pub(crate) fn poll_connects(app: &mut AppView) -> bool {
    let pending: Vec<PendingBus> = LISTENERS.with(|cell| {
        let map = cell.borrow();
        let mut out = Vec::new();
        for (id, listener) in map.iter() {
            while let Some(accepted) = listener.try_accept_bus() {
                match accepted {
                    AcceptedBus::Connect { client } => out.push(PendingBus::Connect {
                        session_id: id.clone(),
                        client,
                    }),
                    AcceptedBus::Act(act) => out.push(PendingBus::Act {
                        session_id: id.clone(),
                        act,
                    }),
                    AcceptedBus::Expect(pending) => out.push(PendingBus::Expect {
                        session_id: id.clone(),
                        pending,
                    }),
                }
            }
        }
        out
    });
    if pending.is_empty() {
        return false;
    }
    let grok_home = xai_grok_config::grok_home();
    let allow_act = load_bus_config(&grok_home).allow_act;
    let mut painted = false;
    let mut acts = Vec::new();
    for item in pending {
        match item {
            PendingBus::Connect { session_id, client } => {
                let _ = set_session_act_armed(&session_id, true);
                for agent in app.agents.values_mut() {
                    let Some(id) = agent.session.session_id.as_ref() else {
                        continue;
                    };
                    if id.to_string() != session_id {
                        continue;
                    }
                    if agent
                        .bus_arm
                        .connect(&session_id, &client, allow_act)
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
            } => handle_socket_expect(app, &session_id, pending),
        }
    }
    for (session_id, act) in acts {
        handle_socket_act(app, &session_id, act);
    }
    painted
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

/// Latest look text for `bus expect`: titles, last-turn summary, and searchable scrollback.
fn look_haystack(app: &AppView, session_id: &str) -> Option<String> {
    let agent = app.agents.values().find(|agent| {
        agent
            .session
            .session_id
            .as_ref()
            .is_some_and(|id| id.to_string() == session_id)
    })?;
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
    for (_, entry) in agent.scrollback.iter_entries() {
        if let Some(text) = entry.block.searchable_text() {
            hay.push_str(&text);
            hay.push('\n');
        }
        if let Some(text) = entry.block.copy_text(true) {
            hay.push_str(&text);
            hay.push('\n');
        }
    }
    Some(hay)
}

fn handle_socket_act(app: &AppView, session_id: &str, pending: PendingSocketAct) {
    let grok_home = xai_grok_config::grok_home();
    let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
        let _ = pending.reply_error("io");
        return;
    };
    let state_home = xdg_state_home();
    let method = pending.method().to_owned();
    let client = pending.client().to_owned();
    let origin_id = pending.origin_id().to_owned();
    let text = pending.text().to_owned();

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
        _ => {
            let _ = pending.reply_error("not_armed");
            return;
        }
    };
    match result {
        Ok(_) => {
            let _ = pending.reply_ok();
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
}
