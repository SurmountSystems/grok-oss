//! B1 look: last three turns, goal, plan, pending approval. No leader.sock. No live.json.
//! Stream A: look.ok / subagents.ok descendant and background-command rows.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use tempfile::TempDir;
use xai_grok_shell::session_bus::frames::MAX_MESSAGE_BYTES;
use xai_grok_shell::session_bus::listen::{
    BgCommandRow, BindRequest, DescendantRow, SessionLayer, SessionListener, SubagentsSnapshot,
    bind_session_socket, grok_oss_dir, normalize_look_state, send_look, socket_path,
};
use xai_grok_shell::session_bus::methods::{LookRequest, SessionLookState, TurnSummary, look};

fn chmod_0700(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
}

fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
    BindRequest {
        xdg_runtime_dir: xdg,
        session_id,
        layer: SessionLayer::L1,
    }
}

fn unique_session(label: &str) -> String {
    format!(
        "{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}

fn bind_l1(session_id: &str) -> (TempDir, SessionListener) {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let listener = bind_session_socket(l1_bind(xdg.path(), session_id)).expect("bind L1");
    (xdg, listener)
}

fn four_turns_look_state() -> SessionLookState {
    SessionLookState {
        turns: vec![
            TurnSummary {
                id: "turn-a".into(),
                summary: "first".into(),
            },
            TurnSummary {
                id: "turn-b".into(),
                summary: "second".into(),
            },
            TurnSummary {
                id: "turn-c".into(),
                summary: "third".into(),
            },
            TurnSummary {
                id: "turn-d".into(),
                summary: "fourth".into(),
            },
        ],
        goal: Some("ship the session bus".into()),
        plan: Some("bind the L1 socket then look".into()),
        pending_approval: Some("tool-permission-1".into()),
        todos: vec!["write B1 red tests".into()],
        dirty_files: vec!["src/foo.rs".into()],
        ..SessionLookState::default()
    }
}

fn children_running_look(parent: &str) -> SessionLookState {
    SessionLookState {
        state: "children_running".into(),
        dirty_files: vec!["src/foo.rs".into()],
        descendants: vec![
            DescendantRow {
                id: "l2-child".into(),
                layer: "L2".into(),
                parent: parent.into(),
                state: "tool_running".into(),
                tool: "run_terminal_command".into(),
                elapsed_secs: 570,
            },
            DescendantRow {
                id: "l3-child".into(),
                layer: "L3".into(),
                parent: "l2-child".into(),
                state: "thinking".into(),
                tool: String::new(),
                elapsed_secs: 12,
            },
        ],
        bg_commands: vec![BgCommandRow {
            owner: "l2-child".into(),
            command: "just check-remote".into(),
            elapsed_secs: 570,
        }],
        ..SessionLookState::default()
    }
}

fn complete_toon_payload(buf: &[u8]) -> Option<String> {
    let prefix: [u8; 4] = buf.get(..4)?.try_into().ok()?;
    let len = u32::from_be_bytes(prefix) as usize;
    if len > MAX_MESSAGE_BYTES {
        return None;
    }
    let bytes = buf.get(4..4 + len)?;
    String::from_utf8(bytes.to_vec()).ok()
}

fn read_kind_ok_payload(xdg: &Path, session_id: &str, kind: &str) -> String {
    let path = socket_path(xdg, session_id);
    let mut stream = UnixStream::connect(&path).expect("connect session bus");
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let payload = format!("v: 1\nkind: {kind}\n");
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload.as_bytes());
    stream.write_all(&frame).expect("write kind");
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    let mut tmp = [0u8; 512];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                let Some(chunk) = tmp.get(..n) else {
                    break;
                };
                buf.extend_from_slice(chunk);
                if let Some(text) = complete_toon_payload(&buf) {
                    return text;
                }
                if buf.len() > MAX_MESSAGE_BYTES.saturating_add(4) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    complete_toon_payload(&buf).expect("complete TOON reply")
}

fn toon_fields(payload: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    for raw in payload.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            fields.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    fields
}

fn parse_u64_field(fields: &BTreeMap<String, String>, key: &str) -> u64 {
    fields
        .get(key)
        .unwrap_or_else(|| panic!("{key} must be present"))
        .parse::<u64>()
        .unwrap_or_else(|_| panic!("{key} must be whole seconds (u64)"))
}

#[test]
fn bus_works_with_no_leader_sock_and_leaves_no_live_json() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let leader_sock = grok_home.path().join("leader.sock");
    let live_json = grok_home.path().join("eyes").join("live.json");
    assert!(
        !leader_sock.exists(),
        "fixture must not start with leader.sock"
    );
    assert!(!live_json.exists(), "fixture must not start with live.json");
    let mut listener = bind_session_socket(l1_bind(xdg.path(), "sess-noleader")).expect("bind L1");
    listener.set_look_state(four_turns_look_state());
    let snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-noleader",
    })
    .expect("look must work with no leader.sock");
    assert_eq!(snap.turns.len(), 3);
    assert!(
        !leader_sock.exists(),
        "bus look must not create leader.sock"
    );
    assert!(
        !live_json.exists(),
        "bus look must not write $GROK_HOME/eyes/live.json"
    );
    drop(listener);
}

#[test]
fn grok_oss_bus_look_returns_last_three_turns_goal_plan_and_pending_approval() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mut listener = bind_session_socket(l1_bind(xdg.path(), "sess-look")).expect("bind L1");
    listener.set_look_state(four_turns_look_state());
    let snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-look",
    })
    .expect("look");
    let turn_ids: Vec<&str> = snap.turns.iter().map(|turn| turn.id.as_str()).collect();
    assert_eq!(
        turn_ids,
        ["turn-b", "turn-c", "turn-d"],
        "look must return the last 3 turns, not the full session"
    );
    assert_eq!(snap.goal.as_deref(), Some("ship the session bus"));
    assert_eq!(snap.plan.as_deref(), Some("bind the L1 socket then look"));
    assert_eq!(snap.pending_approval.as_deref(), Some("tool-permission-1"));
    assert_eq!(snap.todos, ["write B1 red tests"]);
    assert_eq!(snap.dirty_files, ["src/foo.rs"]);
    drop(listener);
}

#[test]
fn look_ok_round_trips_children_running_and_descendant_rows() {
    assert_eq!(normalize_look_state("thinking"), "thinking");
    assert_eq!(normalize_look_state("tool_running"), "tool_running");
    assert_eq!(normalize_look_state("plan_ready"), "plan_ready");
    assert_eq!(
        normalize_look_state("children_running"),
        "children_running",
        "children_running must not be mapped to idle"
    );
    assert_eq!(normalize_look_state("idle"), "idle");
    assert_eq!(normalize_look_state("unknown"), "idle");
    assert_eq!(
        normalize_look_state(" children_running "),
        "children_running"
    );

    let session_id = unique_session("look-sa");
    let (xdg, mut listener) = bind_l1(&session_id);
    let expected = children_running_look(&session_id);
    listener.set_look_state(expected.clone());

    let got = send_look(xdg.path(), &session_id).expect("look.ok round-trip");
    assert_eq!(
        got.state, "children_running",
        "look.ok must round-trip state: children_running and must not rewrite it to idle"
    );
    assert_ne!(got.state, "idle");
    assert_eq!(got.descendants, expected.descendants);

    let payload = read_kind_ok_payload(xdg.path(), &session_id, "look");
    let dn_at = payload.find("dn:").expect("dn / dirty* in look.ok");
    let sa_at = payload
        .find("sa_n:")
        .expect("sa_n after dn / dirty* in look.ok");
    assert!(sa_at > dn_at, "sa_* fields come after dn / dirty*");
    let fields = toon_fields(&payload);
    assert_eq!(fields.get("kind").map(String::as_str), Some("look.ok"));
    assert_eq!(
        fields.get("state").map(String::as_str),
        Some("children_running")
    );
    assert_eq!(fields.get("sa_n").map(String::as_str), Some("2"));
    assert_eq!(fields.get("sa_id0").map(String::as_str), Some("l2-child"));
    assert_eq!(fields.get("sa_layer0").map(String::as_str), Some("L2"));
    assert_eq!(
        fields.get("sa_parent0").map(String::as_str),
        Some(session_id.as_str())
    );
    assert_eq!(
        fields.get("sa_state0").map(String::as_str),
        Some("tool_running")
    );
    assert_eq!(
        fields.get("sa_tool0").map(String::as_str),
        Some("run_terminal_command")
    );
    assert_eq!(parse_u64_field(&fields, "sa_elapsed0"), 570);
    assert_eq!(fields.get("sa_id1").map(String::as_str), Some("l3-child"));
    assert_eq!(fields.get("sa_layer1").map(String::as_str), Some("L3"));
    drop(listener);
}

#[test]
fn look_ok_round_trips_background_command_rows() {
    let session_id = unique_session("look-bg");
    let (xdg, mut listener) = bind_l1(&session_id);
    let expected = children_running_look(&session_id);
    listener.set_look_state(expected.clone());

    let got = send_look(xdg.path(), &session_id).expect("look.ok bg round-trip");
    assert_eq!(got.bg_commands, expected.bg_commands);

    let payload = read_kind_ok_payload(xdg.path(), &session_id, "look");
    let sa_at = payload.find("sa_n:").expect("sa_n in look.ok");
    let bg_at = payload.find("bg_n:").expect("bg_n after sa_* in look.ok");
    assert!(bg_at > sa_at, "bg_* fields come after sa_*");
    let fields = toon_fields(&payload);
    assert_eq!(fields.get("bg_n").map(String::as_str), Some("1"));
    assert_eq!(
        fields.get("bg_owner0").map(String::as_str),
        Some("l2-child")
    );
    assert_eq!(
        fields.get("bg_command0").map(String::as_str),
        Some("just check-remote")
    );
    assert_eq!(parse_u64_field(&fields, "bg_elapsed0"), 570);
    drop(listener);
}

#[test]
fn subagents_ok_encodes_the_same_descendant_rows_as_look() {
    let session_id = unique_session("subagents-same");
    let (xdg, mut listener) = bind_l1(&session_id);
    listener.set_look_state(children_running_look(&session_id));

    let look_fields = toon_fields(&read_kind_ok_payload(xdg.path(), &session_id, "look"));
    let sub_payload = read_kind_ok_payload(xdg.path(), &session_id, "subagents");
    let sub_fields = toon_fields(&sub_payload);
    assert_eq!(sub_fields.get("v").map(String::as_str), Some("1"));
    assert_eq!(
        sub_fields.get("kind").map(String::as_str),
        Some("subagents.ok")
    );
    assert_eq!(sub_fields.get("n"), look_fields.get("sa_n"));
    let n: usize = look_fields
        .get("sa_n")
        .expect("sa_n")
        .parse()
        .expect("sa_n usize");
    for i in 0..n {
        assert_eq!(
            sub_fields.get(&format!("id{i}")),
            look_fields.get(&format!("sa_id{i}")),
            "subagents.ok id{i} must match look.ok sa_id{i} order"
        );
        assert_eq!(
            sub_fields.get(&format!("layer{i}")),
            look_fields.get(&format!("sa_layer{i}"))
        );
        assert_eq!(
            sub_fields.get(&format!("parent{i}")),
            look_fields.get(&format!("sa_parent{i}"))
        );
        assert_eq!(
            sub_fields.get(&format!("state{i}")),
            look_fields.get(&format!("sa_state{i}"))
        );
        assert_eq!(
            sub_fields.get(&format!("tool{i}")),
            look_fields.get(&format!("sa_tool{i}"))
        );
        assert_eq!(
            sub_fields.get(&format!("elapsed{i}")),
            look_fields.get(&format!("sa_elapsed{i}"))
        );
    }
    assert_eq!(sub_fields.get("layer0").map(String::as_str), Some("L2"));
    assert_eq!(
        sub_fields.get("state0").map(String::as_str),
        Some("tool_running")
    );
    assert_eq!(parse_u64_field(&sub_fields, "elapsed0"), 570);
    assert_eq!(sub_fields.get("bg_n"), look_fields.get("bg_n"));
    let bg_n: usize = look_fields
        .get("bg_n")
        .expect("bg_n")
        .parse()
        .expect("bg_n usize");
    for i in 0..bg_n {
        assert_eq!(
            sub_fields.get(&format!("bg_owner{i}")),
            look_fields.get(&format!("bg_owner{i}")),
            "subagents.ok bg_owner{i} must match look.ok bg_owner{i} order"
        );
        assert_eq!(
            sub_fields.get(&format!("bg_command{i}")),
            look_fields.get(&format!("bg_command{i}"))
        );
        assert_eq!(
            sub_fields.get(&format!("bg_elapsed{i}")),
            look_fields.get(&format!("bg_elapsed{i}"))
        );
    }
    assert_eq!(parse_u64_field(&sub_fields, "bg_elapsed0"), 570);
    drop(listener);
}

#[test]
fn subagents_over_socket_reads_id_layer_parent_state_tool_elapsed() {
    let session_id = unique_session("subagents-read");
    let (xdg, mut listener) = bind_l1(&session_id);
    let expected = children_running_look(&session_id);
    listener.set_look_state(expected.clone());

    let payload = read_kind_ok_payload(xdg.path(), &session_id, "subagents");
    let fields = toon_fields(&payload);
    let first = expected.descendants.first().expect("L2 row");
    assert_eq!(
        fields.get("id0").map(String::as_str),
        Some(first.id.as_str())
    );
    assert_eq!(
        fields.get("layer0").map(String::as_str),
        Some(first.layer.as_str())
    );
    assert_eq!(
        fields.get("parent0").map(String::as_str),
        Some(first.parent.as_str())
    );
    assert_eq!(
        fields.get("state0").map(String::as_str),
        Some(first.state.as_str())
    );
    assert_eq!(
        fields.get("tool0").map(String::as_str),
        Some(first.tool.as_str())
    );
    assert_eq!(parse_u64_field(&fields, "elapsed0"), first.elapsed_secs);

    let snap = SubagentsSnapshot {
        descendants: expected.descendants.clone(),
        bg_commands: expected.bg_commands.clone(),
    };
    assert_eq!(
        fields.get("n").and_then(|value| value.parse().ok()),
        Some(snap.descendants.len())
    );
    assert_eq!(
        fields.get("bg_n").and_then(|value| value.parse().ok()),
        Some(snap.bg_commands.len())
    );
    drop(listener);
}
