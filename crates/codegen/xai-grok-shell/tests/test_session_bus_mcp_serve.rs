//! B5 mcp-serve bus, stdio only.
//!
//! The product module is `xai_grok_shell::session_bus::mcp_serve`. These tests
//! name that module before it exists. Missing `mcp_serve` is the intended red.

#![cfg(unix)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BgCommandRow, BindRequest, DescendantRow, SessionLayer, SessionListener, SessionLookState,
    bind_session_socket, grok_oss_dir,
};
use xai_grok_shell::session_bus::mcp_serve::{
    McpServe, McpServeError, McpServeNetworkListener, McpServeRequest, McpServeTransport,
    start_stdio,
};

const LOOK_GOAL: &str = "MCP_SERVE_LOOK_GOAL_TOKEN";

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

fn live_l1(session_id: &str) -> (TempDir, TempDir, SessionListener) {
    let xdg = TempDir::new().expect("xdg runtime dir");
    let grok_home = TempDir::new().expect("grok home");
    let dir = grok_oss_dir(xdg.path());
    fs::create_dir_all(&dir).expect("mkdir grok-oss");
    chmod_0700(&dir);
    let listener = bind_session_socket(l1_bind(xdg.path(), session_id)).expect("bind L1");
    (xdg, grok_home, listener)
}

/// Socket inodes from `/proc/<pid>/fd` (`socket:[INODE]`).
fn socket_inodes_for_pid(pid: u32) -> BTreeSet<u64> {
    let mut inodes = BTreeSet::new();
    let fd_dir = format!("/proc/{pid}/fd");
    let Ok(entries) = fs::read_dir(&fd_dir) else {
        return inodes;
    };
    for entry in entries.flatten() {
        let Ok(target) = fs::read_link(entry.path()) else {
            continue;
        };
        let Some(text) = target.to_str() else {
            continue;
        };
        let Some(rest) = text.strip_prefix("socket:[") else {
            continue;
        };
        let Some(num) = rest.strip_suffix(']') else {
            continue;
        };
        if let Ok(inode) = num.parse::<u64>() {
            inodes.insert(inode);
        }
    }
    inodes
}

fn parse_tcp_listen_inodes(proc_net: &str) -> BTreeSet<u64> {
    let mut inodes = BTreeSet::new();
    for line in proc_net.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        if !cols[3].eq_ignore_ascii_case("0A") {
            continue;
        }
        if let Ok(inode) = cols[9].parse::<u64>() {
            if inode != 0 {
                inodes.insert(inode);
            }
        }
    }
    inodes
}

fn parse_unix_listen_inodes(proc_net: &str) -> BTreeSet<u64> {
    let mut inodes = BTreeSet::new();
    for line in proc_net.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 7 {
            continue;
        }
        let listening = u32::from_str_radix(cols[3], 16)
            .map(|flags| flags & 0x0001_0000 != 0)
            .unwrap_or(false);
        if !listening {
            continue;
        }
        if let Ok(inode) = cols[6].parse::<u64>() {
            if inode != 0 {
                inodes.insert(inode);
            }
        }
    }
    inodes
}

/// TCP LISTEN and Unix SO_ACCEPTCON inodes in `/proc/<pid>/fd`, not host-wide.
fn process_listen_socket_inodes(pid: u32) -> (BTreeSet<u64>, BTreeSet<u64>) {
    let owned = socket_inodes_for_pid(pid);
    let mut tcp = BTreeSet::new();
    for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = fs::read_to_string(path).unwrap_or_else(|_| panic!("read {path}"));
        for inode in parse_tcp_listen_inodes(&text) {
            if owned.contains(&inode) {
                tcp.insert(inode);
            }
        }
    }
    let unix_text = fs::read_to_string("/proc/net/unix").expect("read /proc/net/unix");
    let unix = parse_unix_listen_inodes(&unix_text)
        .into_iter()
        .filter(|inode| owned.contains(inode))
        .collect();
    (tcp, unix)
}

fn assert_tool_named(tools: &[String], name: &str) {
    assert!(
        tools.iter().any(|tool| tool == name),
        "mcp-serve bus must expose {name} as an MCP tool, got {tools:?}"
    );
}

fn toon_v1_value(text: &str) -> Option<&str> {
    for raw in text.lines() {
        let line = raw.trim();
        if let Some((key, value)) = line.split_once(':') {
            if key.trim() == "v" {
                return Some(value.trim());
            }
        }
    }
    None
}

#[test]
fn mcp_serve_bus_exposes_look_sessions_transcript_owns_as_tools() {
    let session_id = "sess-mcp-tools-look";
    let (xdg, grok_home, _listener) = live_l1(session_id);
    let serve = start_stdio(McpServeRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    })
    .expect("mcp-serve stdio over the session bus");
    let tools = serve.list_tools();
    assert_tool_named(&tools, "look");
    assert_tool_named(&tools, "sessions");
    assert_tool_named(&tools, "transcript");
    assert_tool_named(&tools, "owns");
    assert_tool_named(&tools, "subagents");
}

#[test]
fn mcp_serve_bus_exposes_events_since_and_bus_wait() {
    let session_id = "sess-mcp-tools-events";
    let (xdg, grok_home, _listener) = live_l1(session_id);
    let serve = start_stdio(McpServeRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    })
    .expect("mcp-serve stdio over the session bus");
    let tools = serve.list_tools();
    assert_tool_named(&tools, "events_since");
    assert_tool_named(&tools, "bus_wait");
}

#[test]
fn mcp_serve_bus_does_not_open_a_network_listener() {
    let session_id = "sess-mcp-stdio-only";
    let (xdg, grok_home, _listener) = live_l1(session_id);
    let pid = std::process::id();
    let (tcp_before, unix_before) = process_listen_socket_inodes(pid);
    let serve = start_stdio(McpServeRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    })
    .expect("mcp-serve stdio over the session bus");
    assert_eq!(
        serve.transport(),
        McpServeTransport::Stdio,
        "grok-oss mcp-serve bus is stdio only and must not open a network listener"
    );
    let listeners = serve.network_listeners();
    assert!(
        listeners.is_empty(),
        "mcp-serve bus must not bind a TCP listener or a Unix listener, got {listeners:?}"
    );
    assert!(
        !listeners
            .iter()
            .any(|listener| matches!(listener, McpServeNetworkListener::Tcp)),
        "mcp-serve bus must not bind a TcpListener, got {listeners:?}"
    );
    assert!(
        !listeners
            .iter()
            .any(|listener| matches!(listener, McpServeNetworkListener::Unix)),
        "mcp-serve bus must not bind a Unix listener, got {listeners:?}"
    );
    let (tcp_after, unix_after) = process_listen_socket_inodes(pid);
    assert_eq!(
        tcp_after, tcp_before,
        "mcp-serve bus must not bind a TCP listener; this process gained a TCP listen socket"
    );
    assert_eq!(
        unix_after, unix_before,
        "mcp-serve bus must not bind a Unix listener; this process gained a Unix listen socket"
    );
}

#[test]
fn mcp_tool_results_are_toon() {
    let session_id = "sess-mcp-look-toon";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(SessionLookState {
        goal: Some(LOOK_GOAL.into()),
        plan: Some("call look through stdio".into()),
        ..SessionLookState::default()
    });
    let serve = start_stdio(McpServeRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    })
    .expect("mcp-serve stdio over the session bus");
    let arguments = format!(r#"{{"session_id":"{session_id}"}}"#);
    let result = serve
        .call_tool("look", &arguments)
        .expect("an MCP client can call look through stdio");
    let trimmed = result.trim_start();
    assert!(
        !trimmed.starts_with('{') && !trimmed.starts_with('['),
        "MCP tool results must be TOON with v: 1, not JSON, got {result:?}"
    );
    match toon_v1_value(&result) {
        Some("1") => {}
        other => panic!("MCP tool results must be TOON with v: 1, got v={other:?} in {result:?}"),
    }
    assert!(
        result.contains(LOOK_GOAL),
        "look through stdio must return the live L1 look as TOON, got {result:?}"
    );
}

fn children_running_fixture(session_id: &str) -> SessionLookState {
    SessionLookState {
        state: "children_running".into(),
        descendants: vec![
            DescendantRow {
                id: "l2-a".into(),
                layer: "L2".into(),
                parent: session_id.into(),
                state: "tool_running".into(),
                tool: "bash".into(),
                elapsed_secs: 570,
            },
            DescendantRow {
                id: "l3-a".into(),
                layer: "L3".into(),
                parent: "l2-a".into(),
                state: "thinking".into(),
                tool: String::new(),
                elapsed_secs: 12,
            },
        ],
        bg_commands: vec![
            BgCommandRow {
                owner: session_id.into(),
                command: "sleep 600".into(),
                elapsed_secs: 570,
            },
            BgCommandRow {
                owner: "l2-a".into(),
                command: "cargo test".into(),
                elapsed_secs: 10,
            },
            BgCommandRow {
                owner: "l3-a".into(),
                command: "wait".into(),
                elapsed_secs: 5,
            },
        ],
        ..SessionLookState::default()
    }
}

fn start_stdio_serve(xdg: &TempDir, grok_home: &TempDir) -> McpServe {
    start_stdio(McpServeRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
    })
    .expect("mcp-serve stdio over the session bus")
}

fn assert_toon_v1_not_json(result: &str) {
    let trimmed = result.trim_start();
    assert!(
        !trimmed.starts_with('{') && !trimmed.starts_with('['),
        "MCP tool results must be TOON with v: 1, not JSON, got {result:?}"
    );
    match toon_v1_value(result) {
        Some("1") => {}
        other => panic!("MCP tool results must be TOON with v: 1, got v={other:?} in {result:?}"),
    }
}

fn assert_elapsed_whole_seconds(result: &str, seconds: u64) {
    let token = seconds.to_string();
    assert!(
        result.contains(&token),
        "elapsed must be whole seconds {token}, not a duration string, got {result:?}"
    );
    assert!(
        !result.contains(&format!("{seconds}s")),
        "elapsed must be whole seconds {token}, not a duration string, got {result:?}"
    );
}

fn assert_no_duration_elapsed(result: &str) {
    assert!(
        !result.contains("elapsed_secs"),
        "MCP/TOON field name is elapsed (whole seconds), not elapsed_secs, got {result:?}"
    );
    assert!(
        !result.contains("9m") && !result.contains("00:09:30") && !result.contains("PT570S"),
        "elapsed must be whole seconds, not a duration string, got {result:?}"
    );
}

fn assert_omits_descendant_and_bg_tables(result: &str) {
    for needle in ["descendants", "bg_commands", "l2-a", "l3-a"] {
        assert!(
            !result.contains(needle),
            "look depth 0 must omit descendants and bg_commands tables even when the snapshot has rows, got {result:?}"
        );
    }
}

fn assert_descendant_objects_not_id_strings(result: &str) {
    let tabular = result.contains("{id,layer,parent,state,tool,elapsed}");
    let expanded = ["id:", "layer:", "parent:", "state:", "tool:", "elapsed:"]
        .iter()
        .all(|key| result.contains(key));
    assert!(
        tabular || expanded,
        "descendant rows must be objects with id, layer, parent, state, tool, elapsed, not a string list of ids, got {result:?}"
    );
}

fn assert_bg_command_objects(result: &str) {
    let tabular = result.contains("{owner,command,elapsed}");
    let expanded = ["owner:", "command:", "elapsed:"]
        .iter()
        .all(|key| result.contains(key));
    assert!(
        tabular || expanded,
        "bg_commands must be objects with owner, command, elapsed, got {result:?}"
    );
}

fn assert_l2_descendant_row(result: &str, session_id: &str) {
    for needle in ["l2-a", "L2", session_id, "tool_running", "bash"] {
        assert!(
            result.contains(needle),
            "must include L2 descendant object fields, missing {needle:?} in {result:?}"
        );
    }
    assert_elapsed_whole_seconds(result, 570);
}

fn assert_l3_descendant_row(result: &str) {
    for needle in ["l3-a", "L3", "thinking"] {
        assert!(
            result.contains(needle),
            "must include L3 descendant object fields, missing {needle:?} in {result:?}"
        );
    }
    assert_elapsed_whole_seconds(result, 12);
}

fn assert_no_l3_rows(result: &str) {
    assert!(
        !result.contains("l3-a") && !result.contains("L3"),
        "depth 1 must omit L3 descendant and L3-owned bg_commands, got {result:?}"
    );
}

#[test]
fn mcp_serve_look_depth_matches_cli_rows() {
    let session_id = "sess-mcp-look-depth";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(children_running_fixture(session_id));
    let serve = start_stdio_serve(&xdg, &grok_home);
    let tools = serve.list_tools();
    assert_tool_named(&tools, "look");
    assert_tool_named(&tools, "subagents");
    assert_tool_named(&tools, "bus_wait");

    let omitted = format!(r#"{{"session_id":"{session_id}"}}"#);
    let depth0 = format!(r#"{{"session_id":"{session_id}","depth":0}}"#);
    let depth1 = format!(r#"{{"session_id":"{session_id}","depth":1}}"#);
    let depth2 = format!(r#"{{"session_id":"{session_id}","depth":2}}"#);

    let omitted_look = serve
        .call_tool("look", &omitted)
        .expect("look with omitted depth");
    assert_toon_v1_not_json(&omitted_look);
    assert_omits_descendant_and_bg_tables(&omitted_look);

    let depth0_look = serve.call_tool("look", &depth0).expect("look with depth 0");
    assert_toon_v1_not_json(&depth0_look);
    assert_omits_descendant_and_bg_tables(&depth0_look);

    let depth1_look = serve.call_tool("look", &depth1).expect("look with depth 1");
    assert_toon_v1_not_json(&depth1_look);
    assert!(
        depth1_look.contains("descendants"),
        "look depth 1 must include descendants objects, got {depth1_look:?}"
    );
    assert!(
        depth1_look.contains("bg_commands"),
        "look depth 1 must include bg_commands objects, got {depth1_look:?}"
    );
    assert_descendant_objects_not_id_strings(&depth1_look);
    assert_bg_command_objects(&depth1_look);
    assert_l2_descendant_row(&depth1_look, session_id);
    assert!(
        depth1_look.contains("sleep 600") && depth1_look.contains("cargo test"),
        "look depth 1 must include L1-owned and L2-owned bg_commands, got {depth1_look:?}"
    );
    assert_elapsed_whole_seconds(&depth1_look, 10);
    assert_no_l3_rows(&depth1_look);
    assert_no_duration_elapsed(&depth1_look);

    let depth2_look = serve.call_tool("look", &depth2).expect("look with depth 2");
    assert_toon_v1_not_json(&depth2_look);
    assert!(
        depth2_look.contains("descendants") && depth2_look.contains("bg_commands"),
        "look depth 2 must include descendants and bg_commands objects, got {depth2_look:?}"
    );
    assert_descendant_objects_not_id_strings(&depth2_look);
    assert_bg_command_objects(&depth2_look);
    assert_l2_descendant_row(&depth2_look, session_id);
    assert_l3_descendant_row(&depth2_look);
    assert!(
        depth2_look.contains("sleep 600")
            && depth2_look.contains("cargo test")
            && depth2_look.contains("wait"),
        "look depth 2 must include L1, L2, and L3-owned bg_commands, got {depth2_look:?}"
    );
    assert_elapsed_whole_seconds(&depth2_look, 10);
    assert_elapsed_whole_seconds(&depth2_look, 5);
    assert_no_duration_elapsed(&depth2_look);
}

#[test]
fn mcp_serve_subagents_returns_objects_with_id_layer_parent_state_tool_elapsed() {
    let session_id = "sess-mcp-subagents-objects";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(children_running_fixture(session_id));
    let serve = start_stdio_serve(&xdg, &grok_home);
    let tools = serve.list_tools();
    assert_tool_named(&tools, "look");
    assert_tool_named(&tools, "subagents");
    assert_tool_named(&tools, "bus_wait");

    let arguments = format!(r#"{{"session_id":"{session_id}"}}"#);
    let result = serve
        .call_tool("subagents", &arguments)
        .expect("an MCP client can call subagents through stdio");
    assert_toon_v1_not_json(&result);
    assert!(
        result.contains(session_id),
        "subagents keeps session_id in the MCP envelope, got {result:?}"
    );
    assert!(
        result.contains("subagents"),
        "subagents tool must return a subagents object list, not a string list of ids, got {result:?}"
    );
    assert!(
        result.contains("bg_commands"),
        "subagents tool must return bg_commands objects, got {result:?}"
    );
    assert_descendant_objects_not_id_strings(&result);
    assert_l2_descendant_row(&result, session_id);
    assert_l3_descendant_row(&result);
    assert_bg_command_objects(&result);
    assert!(
        result.contains("sleep 600") && result.contains("cargo test") && result.contains("wait"),
        "subagents must include bg_commands objects for L1, L2, and L3 owners, got {result:?}"
    );
    assert_elapsed_whole_seconds(&result, 570);
    assert_elapsed_whole_seconds(&result, 12);
    assert_elapsed_whole_seconds(&result, 10);
    assert_elapsed_whole_seconds(&result, 5);
    assert_no_duration_elapsed(&result);
}

#[test]
fn mcp_serve_bus_wait_state_matches_cli() {
    let session_id = "sess-mcp-bus-wait-state";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(children_running_fixture(session_id));
    let serve = start_stdio_serve(&xdg, &grok_home);
    let tools = serve.list_tools();
    assert_tool_named(&tools, "look");
    assert_tool_named(&tools, "subagents");
    assert_tool_named(&tools, "bus_wait");

    let arguments = format!(r#"{{"session_id":"{session_id}","state":"idle","timeout_ms":200}}"#);
    match serve.call_tool("bus_wait", &arguments) {
        Err(McpServeError::ToolFailed { name, detail }) => {
            assert_eq!(name, "bus_wait");
            let lower = detail.to_ascii_lowercase();
            assert!(
                lower.contains("timed out") || lower.contains("timeout"),
                "bus_wait state idle must timeout while look state is children_running, detail={detail:?}"
            );
        }
        other => panic!(
            "bus_wait state idle must Err(ToolFailed) with a timeout while children_running, got {other:?}"
        ),
    }

    listener.set_look_state(SessionLookState {
        state: "idle".into(),
        ..SessionLookState::default()
    });
    serve
        .call_tool("bus_wait", &arguments)
        .expect(
            "bus_wait state idle must Ok once look state is idle (poll look, do not wait for a bus event)",
        );
}
