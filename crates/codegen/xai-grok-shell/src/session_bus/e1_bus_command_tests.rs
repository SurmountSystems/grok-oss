//! E1 named tests: cancel, look timing, transcript --child, long_thinking, MCP reads.

use super::config::load_bus_config;
use super::events::{BusEvent, EventsSinceRequest, RaiseEventRequest, events_since, raise_event};
use super::frames::{encode_act_frame, encode_act_ok_frame, is_act_ok_frame};
use super::listen::{
    AcceptedBus, BindRequest, SessionLayer, SessionListener, SessionLookState, TranscriptTurn,
    bind_session_socket, unregister_live,
};
use super::look_contract::DescendantRow;
use super::mcp_serve::{McpServeRequest, start_stdio};
use super::methods::{
    CancelRequest, LookRequest, TranscriptRequest, cancel, look, subagents, transcript,
};
use super::output::{OutputFormat, RenderOptions, Verbosity, render_reply};
use crate::auth::pool_usage::pool_usage_look_line;
use crate::session_bus::limits_reply;
use serde_json::json;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn unique_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir e1 fixture");
    dir
}

fn bind_l1(session_id: &str) -> (PathBuf, PathBuf, SessionListener) {
    let xdg = unique_dir("e1-xdg");
    let grok_home = unique_dir("e1-home");
    let listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: &xdg,
        session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1");
    (xdg, grok_home, listener)
}

fn look_req<'a>(xdg: &'a Path, grok_home: &'a Path, session_id: &'a str) -> LookRequest<'a> {
    LookRequest {
        xdg_runtime_dir: xdg,
        grok_home,
        session_id,
    }
}

fn send_bytes(path: &Path, bytes: &[u8]) {
    let mut stream = UnixStream::connect(path).expect("connect L1 sock");
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    stream.write_all(bytes).expect("write frame");
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut tmp = [0u8; 512];
    let _ = stream.read(&mut tmp);
}

fn accept_act(listener: &SessionListener) -> AcceptedBus {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(accepted) = listener.try_accept_bus() {
            return accepted;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("L1 socket did not accept a bus frame");
}

fn write_act_config(grok_home: &Path, allow_act: bool) {
    std::fs::write(
        grok_home.join("config.toml"),
        format!("[bus]\nallow_act = {allow_act}\nallow_approve = false\n"),
    )
    .expect("write bus config");
}

/// `bus cancel --child <id>` is the only nested-agent kill path: the cancel
/// act must arrive on the live L1 socket with that child session id.
#[test]
fn bus_cancel_kills_named_child_through_l1_socket() {
    let session_id = "e1-cancel-child";
    let child = "l2-child-sess";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    write_act_config(&grok_home, true);
    listener.set_act_armed(true);
    let sock = listener.socket_path().to_path_buf();
    let frame = encode_act_frame("cancel", "elephant", "cancel-child-1", child);
    let sender = std::thread::spawn(move || send_bytes(&sock, &frame));
    match accept_act(&listener) {
        AcceptedBus::Act(act) => {
            assert_eq!(
                act.method(),
                "cancel",
                "cancel --child must be a cancel act on the L1 socket"
            );
            assert_eq!(
                act.text(),
                child,
                "cancel --child must carry the nested session id, not the L1 id"
            );
            act.reply_ok().expect("cancel.ok");
        }
        other => panic!("expected AcceptedBus::Act cancel --child, got {other:?}"),
    }
    sender.join().expect("sender");
    cancel(CancelRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id,
        client: "elephant",
        origin_id: "cancel-child-2",
        child: Some(child),
    })
    .expect("cancel --child through methods");
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

/// Without `--child`, cancel stops the L1 turn in one call. No second press.
#[test]
fn bus_cancel_without_child_cancels_l1_turn() {
    let session_id = "e1-cancel-l1";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    write_act_config(&grok_home, true);
    listener.set_act_armed(true);
    let sock = listener.socket_path().to_path_buf();
    let frame = encode_act_frame("cancel", "elephant", "cancel-l1-1", "");
    let sender = std::thread::spawn(move || send_bytes(&sock, &frame));
    match accept_act(&listener) {
        AcceptedBus::Act(act) => {
            assert_eq!(act.method(), "cancel");
            assert!(
                act.text().is_empty(),
                "cancel without --child must target the L1 turn, got {:?}",
                act.text()
            );
            act.reply_ok().expect("cancel.ok");
        }
        other => panic!("expected AcceptedBus::Act cancel L1 turn, got {other:?}"),
    }
    sender.join().expect("sender");
    cancel(CancelRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id,
        client: "elephant",
        origin_id: "cancel-l1-2",
        child: None,
    })
    .expect("cancel L1 turn through methods");
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

/// Cancel is an act: `[bus] allow_act` must be on.
#[test]
fn bus_cancel_needs_allow_act() {
    let session_id = "e1-cancel-gated";
    let (xdg, grok_home, _listener) = bind_l1(session_id);
    write_act_config(&grok_home, false);
    let cfg = load_bus_config(&grok_home);
    assert!(!cfg.allow_act, "fixture must leave [bus] allow_act off");
    let err = cancel(CancelRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id,
        client: "elephant",
        origin_id: "cancel-gated-1",
        child: None,
    })
    .expect_err("cancel without allow_act must fail");
    assert_eq!(
        err.code(),
        "not_armed",
        "cancel without allow_act must be not_armed, got {}",
        err.code()
    );
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

#[test]
fn subagents_rows_show_state_secs_and_secs_since_tool_call() {
    let session_id = "e1-subagents-secs";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_look_state(SessionLookState {
        descendants: vec![DescendantRow {
            id: "l2-a".into(),
            layer: "L2".into(),
            parent: session_id.into(),
            state: "thinking".into(),
            tool: String::new(),
            elapsed_secs: 42,
            state_secs: 17,
            secs_since_tool_call: Some(9),
            last_line: "still thinking".into(),
        }],
        ..SessionLookState::default()
    });
    let snap = subagents(look_req(&xdg, &grok_home, session_id)).expect("subagents");
    assert_eq!(snap.descendants.len(), 1, "one nested row");
    assert_eq!(snap.descendants[0].state, "thinking");
    assert_eq!(
        snap.descendants[0].state_secs, 17,
        "subagents rows must show seconds in the current state"
    );
    assert_eq!(
        snap.descendants[0].secs_since_tool_call,
        Some(9),
        "subagents rows must show seconds since the last tool call"
    );
    let rendered = render_reply(
        "subagents",
        json!({
            "ok": true,
            "descendants": [{
                "id": "l2-a",
                "layer": "L2",
                "parent": session_id,
                "state": "thinking",
                "tool": "",
                "elapsed": 42,
                "state_secs": 17,
                "secs_since_tool_call": 9,
                "last_line": "still thinking",
            }],
            "bg_commands": []
        }),
        &RenderOptions {
            format: OutputFormat::Toon,
            verbosity: Verbosity::Normal,
            depth: 2,
        },
    );
    assert!(
        rendered.contains("state_secs"),
        "subagents TOON must include state_secs, got {rendered}"
    );
    assert!(
        rendered.contains("secs_since_tool_call"),
        "subagents TOON must include secs_since_tool_call, got {rendered}"
    );
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

/// `bus transcript --child <id>` reads that nested agent's turns, not the L1 dump.
#[test]
fn bus_transcript_child_reads_a_nested_agent() {
    let session_id = "e1-transcript-l1";
    let child = "e1-transcript-l2";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_transcript_turns(vec![
        TranscriptTurn {
            id: "l1-t1".into(),
            text: "parent turn".into(),
            ..TranscriptTurn::default()
        },
        TranscriptTurn {
            id: "l1-t2".into(),
            text: "parent later".into(),
            ..TranscriptTurn::default()
        },
    ]);
    listener.set_child_transcript_turns(
        child,
        vec![TranscriptTurn {
            id: "l2-t1".into(),
            text: "nested agent turn".into(),
            ..TranscriptTurn::default()
        }],
    );
    let slice = transcript(TranscriptRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id,
        since_turn_id: "",
        child: Some(child),
    })
    .expect("transcript --child");
    assert_eq!(
        slice.turns.len(),
        1,
        "child transcript is the nested agent, not the L1 dump, got {:?}",
        slice.turns
    );
    assert_eq!(slice.turns[0].id, "l2-t1");
    assert_eq!(slice.turns[0].text, "nested agent turn");
    let parent = transcript(TranscriptRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id,
        since_turn_id: "",
        child: None,
    })
    .expect("l1 transcript");
    assert!(
        parent.turns.iter().any(|t| t.id == "l1-t1"),
        "omitting --child still reads L1 turns, got {:?}",
        parent.turns
    );
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

#[test]
fn look_shows_pool_limits_line_from_shared_snapshot() {
    let session_id = "e1-look-pool";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    std::fs::write(
        grok_home.join("supergrok_pool.json"),
        r#"{"slots":[{"email":"pool@example.com","user_id":"u-pool-1","order":1}]}"#,
    )
    .expect("write shared snapshot pool fixture");
    listener.set_look_state(SessionLookState {
        state: "idle".into(),
        ..SessionLookState::default()
    });
    let report = limits_reply(&grok_home, false);
    let expected = pool_usage_look_line(&report);
    assert!(
        expected.is_some(),
        "shared snapshot fixture must produce a pool look line"
    );
    let state = look(look_req(&xdg, &grok_home, session_id)).expect("look");
    assert_eq!(
        state.pool_limits, expected,
        "look must print the shared pool_usage_look_line, not a second poll"
    );
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

#[test]
fn look_shows_state_secs_and_secs_since_tool_call() {
    let session_id = "e1-look-secs";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_look_state(SessionLookState {
        state: "thinking".into(),
        state_secs: 12,
        secs_since_tool_call: Some(8),
        ..SessionLookState::default()
    });
    let state = look(look_req(&xdg, &grok_home, session_id)).expect("look");
    assert_eq!(state.state, "thinking");
    assert_eq!(
        state.state_secs, 12,
        "look must carry L1 seconds in the current state"
    );
    assert_eq!(
        state.secs_since_tool_call,
        Some(8),
        "look must carry L1 seconds since the last tool call"
    );
    let rendered = render_reply(
        "look",
        json!({
            "ok": true,
            "state": "thinking",
            "n": 0,
            "state_secs": 12,
            "secs_since_tool_call": 8,
        }),
        &RenderOptions {
            format: OutputFormat::Toon,
            verbosity: Verbosity::Normal,
            depth: 0,
        },
    );
    assert!(
        rendered.contains("state_secs"),
        "look TOON must include state_secs, got {rendered}"
    );
    assert!(
        rendered.contains("secs_since_tool_call"),
        "look TOON must include secs_since_tool_call, got {rendered}"
    );
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

/// Thinking with no tool call past `long_thinking_secs` (default 600) raises
/// `long_thinking`. It must not cancel.
#[test]
fn long_thinking_event_after_threshold_without_tool_call() {
    let session_id = "e1-long-thinking";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_look_state(SessionLookState {
        state: "thinking".into(),
        state_secs: 601,
        secs_since_tool_call: None,
        ..SessionLookState::default()
    });
    let raised = super::events::consider_long_thinking(
        EventsSinceRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
            session_id,
            since_seq: 0,
        },
        600,
    );
    assert!(
        raised,
        "thinking past long_thinking_secs with no tool call must raise long_thinking"
    );
    let events = events_since(EventsSinceRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id,
        since_seq: 0,
    })
    .expect("events_since");
    assert!(
        events
            .iter()
            .any(|event: &BusEvent| event.kind == "long_thinking"),
        "expected a long_thinking event, got {events:?}"
    );
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

#[test]
fn long_thinking_never_cancels() {
    let session_id = "e1-long-thinking-no-cancel";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_look_state(SessionLookState {
        state: "thinking".into(),
        state_secs: 900,
        secs_since_tool_call: None,
        ..SessionLookState::default()
    });
    listener.set_act_armed(true);
    let _ = super::events::consider_long_thinking(
        EventsSinceRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
            session_id,
            since_seq: 0,
        },
        600,
    );
    let state = look(look_req(&xdg, &grok_home, session_id)).expect("look after long_thinking");
    assert_eq!(
        state.state, "thinking",
        "long_thinking must not cancel the turn"
    );
    let start = Instant::now();
    let mut saw_cancel = false;
    while start.elapsed() < Duration::from_millis(200) {
        if let Some(AcceptedBus::Act(act)) = listener.try_accept_bus() {
            if act.method() == "cancel" {
                saw_cancel = true;
            }
            let _ = act.reply_ok();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!saw_cancel, "long_thinking must never send a cancel act");
    let _ = raise_event(RaiseEventRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id,
        kind: "turn.start",
        turn_id: Some("still-running"),
        summary: "still running",
    });
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

/// A live L1 with a plan shown must still answer look. `no_session` is wrong.
#[test]
fn look_works_while_a_plan_is_shown() {
    let session_id = "e1-look-plan";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    let plan = format!("{}\n{}", "plan body line\n".repeat(8), "P".repeat(70_000));
    listener.set_look_state(SessionLookState {
        state: "plan_ready".into(),
        plan: Some(plan.clone()),
        ..SessionLookState::default()
    });
    unregister_live(session_id);
    match look(look_req(&xdg, &grok_home, session_id)) {
        Ok(state) => {
            assert_eq!(
                normalize_or_state(&state.state),
                "plan_ready",
                "look while a plan is shown must keep plan_ready, got {}",
                state.state
            );
            assert!(
                state
                    .plan
                    .as_ref()
                    .is_some_and(|p| p.contains("plan body line")),
                "look while a plan is shown must not drop the plan, got {:?}",
                state.plan.as_ref().map(|p| p.len())
            );
        }
        Err(err) => panic!(
            "look must not return {} while a plan is shown: {err}",
            err.code()
        ),
    }
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

fn normalize_or_state(state: &str) -> &str {
    super::look_contract::normalize_look_state(state)
}

#[test]
fn mcp_serve_bus_lists_queue_list_and_controls_read_tools() {
    let tools = start_stdio(McpServeRequest {
        xdg_runtime_dir: Path::new("/tmp"),
        grok_home: Path::new("/tmp"),
    })
    .expect("stdio mcp-serve")
    .list_tools();
    assert!(
        tools
            .iter()
            .any(|name| name == "queue_list" || name == "queue-list"),
        "mcp-serve bus must list queue_list as a read tool, got {tools:?}"
    );
    assert!(
        tools.iter().any(|name| name == "controls"),
        "mcp-serve bus must list controls as a read tool, got {tools:?}"
    );
}

// Silence unused import if encode_act_ok_frame is only used after product lands.
#[allow(dead_code)]
fn _ok_cancel_frame() -> Vec<u8> {
    let bytes = encode_act_ok_frame("cancel");
    assert!(is_act_ok_frame(&bytes, "cancel"));
    bytes
}
