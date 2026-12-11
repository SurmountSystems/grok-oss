//! Bind the live L1 session-bus socket and publish title, look, transcript, and owns.
//!
//! `LiveMeta` title is in-process. A second `grok-oss bus` process lists
//! sockets under `$XDG_RUNTIME_DIR/grok-oss` and fills titles from disk.
//! CLI `look` reads `look.ok` from listener-held `SessionLookState`.
//! CLI `transcript` / `owns` read listener-held turns and write-paths.

use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::listen::{
    AcceptedBus, BindRequest, PendingSocketAct, PendingSocketExpect, SessionLayer, SessionListener,
    SessionLookState, TranscriptTurn, TurnSummary, bind_session_socket, set_session_act_armed,
};
use xai_grok_tools::implementations::editor_infra::format_soft_assignment_reminder;

use super::agent_view::AgentView;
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
            if let Some(listener) = map.get_mut(&id) {
                if let Some(title) = title {
                    listener.set_title(title);
                }
                listener.set_look_state(look_state_from_agent(agent));
                listener.set_transcript_turns(transcript_turns_from_agent(agent));
                publish_write_paths(listener, agent);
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
/// Disconnect is not an `AcceptedBus` variant; after the drain, a painted chip
/// is cleared when LiveMeta has no connected client (`apply_bus_disconnect`).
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
    let mut painted = false;
    if !pending.is_empty() {
        let grok_home = xai_grok_config::grok_home();
        let allow_act = load_bus_config(&grok_home).allow_act;
        let mut acts = Vec::new();
        for item in pending {
            match item {
                PendingBus::Connect { session_id, client } => {
                    tracing::info!(
                        session_id = %session_id,
                        client = %client,
                        "session bus accepted connect of named client"
                    );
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
    }
    let disconnected = apply_accepted_disconnects(app);
    painted || disconnected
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
/// scrollback (agent messages). Connecting is the arm. Expect is a read.
fn look_haystack(app: &AppView, session_id: &str) -> Option<String> {
    let agent = app.agents.values().find(|agent| {
        agent
            .session
            .session_id
            .as_ref()
            .is_some_and(|id| id.to_string() == session_id)
    })?;
    Some(look_haystack_from_agent(agent))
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

/// Same last-three-turns, goal, plan, and pending sources as
/// `look_haystack_from_agent`. Display name, generated title, and last-turn
/// summary stay on the expect haystack and on `set_title`.
fn look_state_from_agent(agent: &AgentView) -> SessionLookState {
    use crate::scrollback::block::RenderBlock;
    let mut allowed_turns = Vec::new();
    for (id, entry) in agent.scrollback.iter_entries() {
        if matches!(entry.block, RenderBlock::UserPrompt(_)) {
            let summary = entry
                .block
                .copy_text(true)
                .or_else(|| entry.block.searchable_text())
                .unwrap_or_default();
            allowed_turns.push(TurnSummary {
                id: id.value().to_string(),
                summary,
            });
        }
    }
    let start = allowed_turns.len().saturating_sub(3);
    if start > 0 {
        allowed_turns.drain(..start);
    }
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
        ..SessionLookState::default()
    }
}

/// All allowed UserPrompt turns, not look's last three. `<withheld:CLASS>` stays intact.
fn transcript_turns_from_agent(agent: &AgentView) -> Vec<TranscriptTurn> {
    use crate::scrollback::block::RenderBlock;
    agent
        .scrollback
        .iter_entries()
        .filter_map(|(id, entry)| {
            if !matches!(&entry.block, RenderBlock::UserPrompt(_)) {
                return None;
            }
            let text = entry
                .block
                .copy_text(true)
                .or_else(|| entry.block.searchable_text())?;
            Some(TranscriptTurn {
                id: id.value().to_string(),
                text,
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
/// Connecting is the arm.
pub(crate) fn unknown_socket_method_code() -> &'static str {
    "unknown_method"
}

/// Clear the connected-bus chip. Connecting is the arm; disconnect drops it.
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
    let payload = b"v: 1\nkind: query\n";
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

    if !matches!(method.as_str(), "type" | "key" | "touch" | "scroll") {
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
            let _ = pending.reply_error(unknown_socket_method_code());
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
            "unknown methods must not report not_armed; connecting is the arm"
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
        assert_eq!(
            agent.bus_arm.status_chip().as_deref(),
            Some("bus: connected e2e")
        );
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
