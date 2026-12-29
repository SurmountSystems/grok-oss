//! B1 look: last three turns, goal, plan, pending approval. No leader.sock. No live.json.
//! Stream A: look.ok / subagents.ok descendant and background-command rows.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use tempfile::TempDir;
use xai_grok_shell::session_bus::frames::{MAX_MESSAGE_BYTES, encode_act_error_frame};
use xai_grok_shell::session_bus::listen::{
    BgCommandRow, BindRequest, DescendantRow, SessionLayer, SessionListener, SubagentsSnapshot,
    bind_session_socket, encode_look_ok_payload, grok_oss_dir, look_state_from_ok_frame,
    normalize_look_state, send_look, socket_path,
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
                ..TurnSummary::default()
            },
            TurnSummary {
                id: "turn-b".into(),
                summary: "second".into(),
                ..TurnSummary::default()
            },
            TurnSummary {
                id: "turn-c".into(),
                summary: "third".into(),
                ..TurnSummary::default()
            },
            TurnSummary {
                id: "turn-d".into(),
                summary: "fourth".into(),
                ..TurnSummary::default()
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
                ..DescendantRow::default()
            },
            DescendantRow {
                id: "l3-child".into(),
                layer: "L3".into(),
                parent: "l2-child".into(),
                state: "thinking".into(),
                tool: String::new(),
                elapsed_secs: 12,
                ..DescendantRow::default()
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

fn length_prefixed_payload(payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut frame = Vec::with_capacity(4 + bytes.len());
    frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    frame.extend_from_slice(bytes);
    frame
}

#[test]
fn look_skips_a_prompt_that_is_only_a_system_reminder() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mut listener =
        bind_session_socket(l1_bind(xdg.path(), "sess-look-skip-rem")).expect("bind");
    listener.set_look_state(SessionLookState {
        turns: vec![
            TurnSummary {
                id: "t0".into(),
                summary: "oldest real".into(),
                ..TurnSummary::default()
            },
            TurnSummary {
                id: "trem".into(),
                summary: "<system-reminder>\nonly a reminder\n</system-reminder>".into(),
                ..TurnSummary::default()
            },
            TurnSummary {
                id: "t1".into(),
                summary: "keep-1".into(),
                ..TurnSummary::default()
            },
            TurnSummary {
                id: "t2".into(),
                summary: "keep-2".into(),
                ..TurnSummary::default()
            },
            TurnSummary {
                id: "t3".into(),
                summary: "keep-3".into(),
                ..TurnSummary::default()
            },
        ],
        ..SessionLookState::default()
    });
    let snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-look-skip-rem",
    })
    .expect("look");
    let ids: Vec<&str> = snap.turns.iter().map(|turn| turn.id.as_str()).collect();
    assert_eq!(
        ids,
        ["t1", "t2", "t3"],
        "look must skip a prompt that is only a system-reminder and still return the last three real turns"
    );
    assert!(
        snap.turns
            .iter()
            .all(|turn| !turn.summary.contains("<system-reminder>")),
        "look summaries must not contain system-reminder text"
    );
    drop(listener);
}

#[test]
fn look_keeps_real_text_from_a_mixed_prompt() {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let mixed =
        "operator bytes\n<system-reminder>\nnudge\n</system-reminder>\nkeep <withheld:SECRET>";
    let mut listener = bind_session_socket(l1_bind(xdg.path(), "sess-look-mixed")).expect("bind");
    listener.set_look_state(SessionLookState {
        turns: vec![TurnSummary {
            id: "tmix".into(),
            summary: mixed.into(),
            ..TurnSummary::default()
        }],
        ..SessionLookState::default()
    });
    let snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id: "sess-look-mixed",
    })
    .expect("look");
    assert_eq!(snap.turns.len(), 1);
    assert_eq!(
        snap.turns[0].summary, "operator bytes\n\nkeep <withheld:SECRET>",
        "mixed prompt must keep remaining operator text byte-for-byte"
    );
    assert!(
        !snap.turns[0].summary.contains("<system-reminder>"),
        "stripped look summary must not keep the reminder tags"
    );
    assert!(
        snap.turns[0].summary.contains("<withheld:SECRET>"),
        "<withheld:CLASS> must stay intact"
    );
    drop(listener);
}

#[test]
fn look_frame_round_trips_with_and_without_started_at() {
    let with_time = SessionLookState {
        turns: vec![TurnSummary {
            id: "t-time".into(),
            summary: "has-time".into(),
            started_at: Some("2026-01-02T03:04:05Z".into()),
        }],
        ..SessionLookState::default()
    };
    let payload = encode_look_ok_payload(Some(&with_time));
    assert!(
        payload.contains("started_at0: 2026-01-02T03:04:05Z"),
        "present started_at must ride the look.ok frame"
    );
    let decoded = look_state_from_ok_frame(&length_prefixed_payload(&payload)).expect("decode");
    assert_eq!(
        decoded.turns[0].started_at.as_deref(),
        Some("2026-01-02T03:04:05Z")
    );

    let without_time = SessionLookState {
        turns: vec![TurnSummary {
            id: "t-none".into(),
            summary: "no-time".into(),
            started_at: None,
        }],
        ..SessionLookState::default()
    };
    let payload = encode_look_ok_payload(Some(&without_time));
    assert!(
        !payload.contains("started_at0:"),
        "unknown started_at must be omitted from the frame"
    );
    let decoded = look_state_from_ok_frame(&length_prefixed_payload(&payload)).expect("decode");
    assert_eq!(decoded.turns[0].started_at, None);
}

#[test]
fn look_frame_round_trips_multiline_summary_with_enc_header() {
    let state = SessionLookState {
        turns: vec![TurnSummary {
            id: "t-ml".into(),
            summary: "line1\nline2".into(),
            ..TurnSummary::default()
        }],
        ..SessionLookState::default()
    };
    let payload = encode_look_ok_payload(Some(&state));
    assert!(
        payload.contains("enc: esc1"),
        "a newline in summary{{i}} must set enc: esc1"
    );
    assert!(
        payload.contains("line1\\nline2"),
        "look.ok must wire-escape newlines in summary{{i}}"
    );
    let decoded = look_state_from_ok_frame(&length_prefixed_payload(&payload)).expect("decode");
    assert_eq!(decoded.turns[0].summary, "line1\nline2");
}

#[test]
fn old_look_frame_without_enc_header_decodes_as_before() {
    let payload = "v: 1\nkind: look.ok\nstate: idle\nn: 1\nid0: old\nsummary0: one line\n";
    assert!(
        !payload.contains("enc:"),
        "old look.ok fixture has no enc header"
    );
    let decoded = look_state_from_ok_frame(&length_prefixed_payload(payload)).expect("decode");
    assert_eq!(decoded.turns[0].id, "old");
    assert_eq!(decoded.turns[0].summary, "one line");
    assert_eq!(decoded.turns[0].started_at, None);

    let literal_slash_n = "v: 1\nkind: look.ok\nstate: idle\nn: 1\nid0: t1\nsummary0: a\\nb\n";
    let decoded =
        look_state_from_ok_frame(&length_prefixed_payload(literal_slash_n)).expect("decode");
    assert_eq!(
        decoded.turns[0].summary, "a\\nb",
        "a typed literal backslash-n in a frame without enc: esc1 is never unescaped"
    );
}

fn huge_look_state() -> SessionLookState {
    let blob = "x".repeat(2048);
    let turns = (0..5)
        .map(|i| TurnSummary {
            id: format!("turn-{i}"),
            summary: format!("{blob}-{i}"),
            ..TurnSummary::default()
        })
        .collect();
    let todos = (0..40)
        .map(|i| format!("todo-{i}-{blob}"))
        .collect::<Vec<_>>();
    let dirty_files = (0..40)
        .map(|i| format!("dirty-{i}-{blob}"))
        .collect::<Vec<_>>();
    let descendants = (0..20)
        .map(|i| DescendantRow {
            id: format!("sa-{i}"),
            layer: "L2".into(),
            parent: "l1".into(),
            state: "thinking".into(),
            tool: blob.clone(),
            elapsed_secs: i as u64,
            last_line: blob.clone(),
            ..DescendantRow::default()
        })
        .collect();
    let bg_commands = (0..20)
        .map(|i| BgCommandRow {
            owner: format!("owner-{i}"),
            command: blob.clone(),
            elapsed_secs: i as u64,
        })
        .collect();
    SessionLookState {
        turns,
        goal: Some(blob.clone()),
        plan: Some(blob.clone()),
        pending_approval: Some(blob),
        todos,
        dirty_files,
        descendants,
        bg_commands,
        ..SessionLookState::default()
    }
}

/// Read a look reply even when the length prefix is over `MAX_MESSAGE_BYTES`.
fn read_raw_look_reply(xdg: &Path, session_id: &str) -> Vec<u8> {
    let path = socket_path(xdg, session_id);
    let mut stream = UnixStream::connect(&path).expect("connect session bus");
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let payload = "v: 1\nkind: look\n";
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload.as_bytes());
    stream.write_all(&frame).expect("write look");
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                let Some(chunk) = tmp.get(..n) else {
                    break;
                };
                buf.extend_from_slice(chunk);
                if buf.len() >= 4 {
                    let prefix: [u8; 4] = buf[..4].try_into().expect("length prefix");
                    let len = u32::from_be_bytes(prefix) as usize;
                    if buf.len() >= 4 + len {
                        break;
                    }
                }
                if buf.len() > MAX_MESSAGE_BYTES.saturating_mul(4) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    buf
}

fn look_kind_and_payload_len(buf: &[u8]) -> (String, usize) {
    let prefix: [u8; 4] = buf
        .get(..4)
        .and_then(|bytes| bytes.try_into().ok())
        .expect("length prefix");
    let len = u32::from_be_bytes(prefix) as usize;
    let bytes = buf.get(4..4 + len).expect("payload bytes");
    let text = std::str::from_utf8(bytes).expect("utf8 look payload");
    let mut kind = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some((key, value)) = line.split_once(':') {
            if key.trim() == "kind" {
                kind = Some(value.trim().to_owned());
                break;
            }
        }
    }
    (kind.expect("kind field"), len)
}

#[test]
fn look_ok_reply_stays_within_max_message_bytes_when_session_state_is_huge() {
    let session_id = unique_session("look-huge");
    let (xdg, mut listener) = bind_l1(&session_id);
    let huge = huge_look_state();
    let unbounded = encode_look_ok_payload(Some(&huge));
    assert!(
        unbounded.len() > MAX_MESSAGE_BYTES,
        "fixture must exceed the look.ok cap before fitting; got {}",
        unbounded.len()
    );
    listener.set_look_state(huge);

    let raw = read_raw_look_reply(xdg.path(), &session_id);
    let (kind, payload_len) = look_kind_and_payload_len(&raw);
    assert_eq!(
        kind, "look.ok",
        "huge session look must still reply look.ok"
    );
    assert!(
        payload_len <= MAX_MESSAGE_BYTES,
        "look.ok payload {payload_len} must be <= {MAX_MESSAGE_BYTES}"
    );
    let payload = std::str::from_utf8(&raw[4..4 + payload_len]).expect("utf8 look.ok");
    let fields = toon_fields(payload);
    assert_eq!(
        fields.get("truncated").map(String::as_str),
        Some("true"),
        "fitted look.ok must set truncated: true"
    );
    let decoded = look_state_from_ok_frame(&raw).expect("decode fitted look.ok");
    assert!(decoded.truncated, "decoded look.ok must set truncated");
    let n = field_count(&fields, "n");
    let tn = field_count(&fields, "tn");
    let dn = field_count(&fields, "dn");
    let sa_n = field_count(&fields, "sa_n");
    let bg_n = field_count(&fields, "bg_n");
    assert_eq!(decoded.turns.len(), n, "n must match remaining turns");
    assert_eq!(decoded.todos.len(), tn, "tn must match remaining todos");
    assert_eq!(
        decoded.dirty_files.len(),
        dn,
        "dn must match remaining dirty files"
    );
    assert_eq!(
        decoded.descendants.len(),
        sa_n,
        "sa_n must match remaining descendants"
    );
    assert_eq!(
        decoded.bg_commands.len(),
        bg_n,
        "bg_n must match remaining bg_commands"
    );
    drop(listener);
}

fn field_count(fields: &std::collections::BTreeMap<String, String>, key: &str) -> usize {
    fields
        .get(key)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

#[test]
fn send_look_returns_file_too_large_when_the_live_reply_exceeds_max_message_bytes() {
    let session_id = unique_session("look-big");
    let xdg = TempDir::new().expect("xdg runtime dir");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let path = socket_path(xdg.path(), &session_id);
    let listener = UnixListener::bind(&path).expect("bind look-too-large socket");
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept look");
        let mut tmp = [0u8; 512];
        let _ = stream.read(&mut tmp);
        let frame = encode_act_error_frame("look_too_large");
        stream.write_all(&frame).expect("write look_too_large");
    });
    let err = send_look(xdg.path(), &session_id).expect_err("over-cap look must fail");
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::FileTooLarge,
        "send_look must map look_too_large to FileTooLarge, got {:?}",
        err.kind()
    );
    assert!(
        err.to_string().contains("look_too_large"),
        "send_look error must name look_too_large, got {err}"
    );
    handle.join().expect("look-too-large acceptor");
}
