//! B5 mcp-serve bus, stdio only.
//!
//! The product module is `xai_grok_shell::session_bus::mcp_serve`. These tests
//! name that module before it exists. Missing `mcp_serve` is the intended red.

#![cfg(unix)]

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{Map, Value, json};
use tempfile::TempDir;
use xai_grok_shell::session_bus::listen::{
    BgCommandRow, BindRequest, DescendantRow, SessionLayer, SessionListener, SessionLookState,
    TranscriptTurn, TurnSummary, bind_session_socket, grok_oss_dir, normalize_look_state,
};
use xai_grok_shell::session_bus::mcp_serve::{
    McpServe, McpServeError, McpServeNetworkListener, McpServeRequest, McpServeTransport,
    start_stdio,
};
use xai_grok_shell::session_bus::methods::{LookRequest, look};
use xai_grok_shell::session_bus::transcript::TranscriptError;
use xai_grok_shell::session_bus::{
    OutputFormat, RenderOptions, Verbosity, render_error, render_reply,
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

/// Env var that marks the child process in_own_process starts for one test.
const OWN_PROCESS_TEST_ENV: &str = "GROK_TEST_OWN_PROCESS";

/// Runs body in a child process of this test binary that runs only the test name.
/// Listen sockets are counted per process, and other tests in this binary bind session
/// sockets while they run, so a count taken in the shared process is not this test's own.
fn in_own_process(name: &str, body: impl FnOnce()) {
    if std::env::var(OWN_PROCESS_TEST_ENV).as_deref() == Ok(name) {
        body();
        return;
    }
    let exe = std::env::current_exe().expect("current test binary");
    let out = std::process::Command::new(exe)
        .args([name, "--exact", "--nocapture"])
        .env(OWN_PROCESS_TEST_ENV, name)
        .output()
        .expect("run the test in its own process");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{name} failed in its own process:\n{stdout}\n{stderr}"
    );
}

#[test]
fn mcp_serve_bus_does_not_open_a_network_listener() {
    in_own_process(
        "mcp_serve_bus_does_not_open_a_network_listener",
        mcp_serve_bus_does_not_open_a_network_listener_body,
    );
}

fn mcp_serve_bus_does_not_open_a_network_listener_body() {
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
                ..DescendantRow::default()
            },
            DescendantRow {
                id: "l3-a".into(),
                layer: "L3".into(),
                parent: "l2-a".into(),
                state: "thinking".into(),
                tool: String::new(),
                elapsed_secs: 12,
                ..DescendantRow::default()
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

const TWO_NEWLINE_TEXT: &str = "line one\n\nline two";
const TWO_NEWLINE_FLAT: &str = "line one  line two";

const FORMAT_VERBOSITY_PAIRS: [(&str, &str); 6] = [
    ("toon", "quiet"),
    ("toon", "normal"),
    ("toon", "full"),
    ("json", "quiet"),
    ("json", "normal"),
    ("json", "full"),
];

const BUS_TOOL_NAMES: [&str; 12] = [
    "look",
    "sessions",
    "transcript",
    "owns",
    "events_since",
    "bus_wait",
    "resolve",
    "subagents",
    "score",
    "subscribe",
    "approve",
    "deny",
];

fn turn_summary(id: &str, summary: &str) -> TurnSummary {
    TurnSummary {
        id: id.into(),
        summary: summary.into(),
        ..TurnSummary::default()
    }
}

fn transcript_turn(id: &str, text: &str) -> TranscriptTurn {
    TranscriptTurn {
        id: id.into(),
        text: text.into(),
        ..TranscriptTurn::default()
    }
}

fn output_format(name: &str) -> OutputFormat {
    match name {
        "toon" => OutputFormat::Toon,
        "json" => OutputFormat::Json,
        other => panic!("unknown format {other}"),
    }
}

fn verbosity(name: &str) -> Verbosity {
    match name {
        "quiet" => Verbosity::Quiet,
        "normal" => Verbosity::Normal,
        "full" => Verbosity::Full,
        other => panic!("unknown verbosity {other}"),
    }
}

fn render_opts(format: &str, verbosity_name: &str, depth: u32) -> RenderOptions {
    RenderOptions {
        format: output_format(format),
        verbosity: verbosity(verbosity_name),
        depth,
    }
}

fn with_format_verbosity(base: Value, format: &str, verbosity_name: &str) -> String {
    let mut object = match base {
        Value::Object(map) => map,
        _ => panic!("MCP arguments must be a JSON object"),
    };
    object.insert("format".into(), json!(format));
    object.insert("verbosity".into(), json!(verbosity_name));
    Value::Object(object).to_string()
}

fn decode_reply(text: &str) -> Value {
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        serde_json::from_str(trimmed)
            .unwrap_or_else(|err| panic!("JSON reply must parse, {err}: {text:?}"))
    } else {
        xai_grok_tools::toon_decode(trimmed)
            .unwrap_or_else(|err| panic!("TOON reply must decode, {err}: {text:?}"))
    }
}

fn assert_mcp_v1_no_ok(text: &str) {
    let value = decode_reply(text);
    assert_eq!(
        value.get("v").and_then(Value::as_u64),
        Some(1),
        "render_reply writes v: 1; MCP must keep it, got {text:?}"
    );
    assert!(
        value.get("ok").is_none(),
        "MCP must not add ok, got {text:?}"
    );
}

fn assert_format_shape(text: &str, format: &str) {
    let trimmed = text.trim_start();
    match format {
        "json" => assert!(
            trimmed.starts_with('{'),
            "format json must be one JSON object, got {text:?}"
        ),
        "toon" => assert_toon_v1_not_json(text),
        other => panic!("unknown format {other}"),
    }
    assert_mcp_v1_no_ok(text);
}

fn descendant_visible_at_depth(depth: u32, layer: &str) -> bool {
    match depth {
        0 => false,
        1 => layer == "L2",
        _ => layer == "L2" || layer == "L3",
    }
}

fn filter_rows_by_depth(
    session_id: &str,
    depth: u32,
    descendants: &[DescendantRow],
    bg_commands: &[BgCommandRow],
) -> (Vec<DescendantRow>, Vec<BgCommandRow>) {
    if depth == 0 {
        return (Vec::new(), Vec::new());
    }
    let descendants: Vec<DescendantRow> = descendants
        .iter()
        .filter(|row| descendant_visible_at_depth(depth, &row.layer))
        .cloned()
        .collect();
    let bg_commands = bg_commands
        .iter()
        .filter(|row| {
            row.owner == session_id || descendants.iter().any(|child| child.id == row.owner)
        })
        .cloned()
        .collect();
    (descendants, bg_commands)
}

fn descendant_json(row: &DescendantRow) -> Value {
    json!({
        "id": row.id,
        "layer": row.layer,
        "parent": row.parent,
        "state": row.state,
        "tool": row.tool,
        "elapsed": row.elapsed_secs,
    })
}

fn bg_command_json(row: &BgCommandRow) -> Value {
    json!({
        "owner": row.owner,
        "command": row.command,
        "elapsed": row.elapsed_secs,
    })
}

fn turn_json(turn: &TurnSummary) -> Value {
    let mut row = Map::new();
    row.insert("id".into(), json!(turn.id));
    row.insert("summary".into(), json!(turn.summary));
    if let Some(started_at) = &turn.started_at {
        row.insert("started_at".into(), json!(started_at));
    }
    Value::Object(row)
}

fn cli_look_fields(snap: &SessionLookState, session_id: &str, depth: u32) -> Value {
    let (descendants, bg_commands) =
        filter_rows_by_depth(session_id, depth, &snap.descendants, &snap.bg_commands);
    let mut fields = Map::new();
    fields.insert("ok".into(), json!("look"));
    fields.insert("n".into(), json!(snap.turns.len() as u64));
    fields.insert("goal".into(), json!(snap.goal.clone().unwrap_or_default()));
    fields.insert("plan".into(), json!(snap.plan.clone().unwrap_or_default()));
    fields.insert(
        "pending_approval".into(),
        json!(snap.pending_approval.clone().unwrap_or_default()),
    );
    fields.insert("state".into(), json!(normalize_look_state(&snap.state)));
    fields.insert(
        "turns".into(),
        Value::Array(snap.turns.iter().map(turn_json).collect()),
    );
    if !snap.todos.is_empty() {
        fields.insert("todos".into(), json!(snap.todos));
    }
    if !snap.dirty_files.is_empty() {
        fields.insert("dirty_files".into(), json!(snap.dirty_files));
    }
    if !descendants.is_empty() {
        fields.insert(
            "descendants".into(),
            Value::Array(descendants.iter().map(descendant_json).collect()),
        );
    }
    if !bg_commands.is_empty() {
        fields.insert(
            "bg_commands".into(),
            Value::Array(bg_commands.iter().map(bg_command_json).collect()),
        );
    }
    Value::Object(fields)
}

fn object_keys(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default()
}

fn assert_shared_fields_match(mcp: &Value, cli: &Value, context: &str) {
    let mcp_object = mcp
        .as_object()
        .unwrap_or_else(|| panic!("{context}: MCP reply must be an object, got {mcp}"));
    let cli_object = cli
        .as_object()
        .unwrap_or_else(|| panic!("{context}: CLI projection must be an object, got {cli}"));
    let shared: BTreeSet<&String> = mcp_object
        .keys()
        .filter(|key| cli_object.contains_key(*key))
        .collect();
    assert!(
        !shared.is_empty(),
        "{context}: MCP and CLI projection must share fields, mcp={} cli={}",
        object_keys(mcp).into_iter().collect::<Vec<_>>().join(","),
        object_keys(cli).into_iter().collect::<Vec<_>>().join(",")
    );
    for key in shared {
        assert_eq!(
            mcp_object.get(key),
            cli_object.get(key),
            "{context}: shared field {key} must match between MCP and CLI projection"
        );
    }
}

fn look_projection_fixture(session_id: &str) -> SessionLookState {
    let mut state = children_running_fixture(session_id);
    state.goal = Some("ship the session bus".into());
    state.plan = Some("bind then look".into());
    state.pending_approval = Some("tool-1".into());
    state.todos = vec!["write stream C tests".into()];
    state.dirty_files = vec!["src/foo.rs".into()];
    state.turns = vec![turn_summary("t1", "hello")];
    state
}

fn sample_transcript_turns() -> Vec<TranscriptTurn> {
    vec![
        transcript_turn("turn-a", "first body"),
        transcript_turn("turn-b", TWO_NEWLINE_TEXT),
        transcript_turn("turn-c", "third body"),
    ]
}

fn call_ok(serve: &McpServe, name: &str, arguments: &str) -> String {
    serve
        .call_tool(name, arguments)
        .unwrap_or_else(|err| panic!("{name} with {arguments} must succeed, got {err:?}"))
}

fn assert_not_invalid_arguments(
    result: Result<String, McpServeError>,
    tool: &str,
    arguments: &str,
) {
    match result {
        Err(McpServeError::InvalidArguments { detail }) => panic!(
            "{tool} must accept format and verbosity, InvalidArguments {detail:?} for {arguments}"
        ),
        Err(McpServeError::UnknownTool { name }) => {
            panic!("{tool} must stay a live bus tool, got UnknownTool {name}")
        }
        Ok(_) | Err(_) => {}
    }
}

#[test]
fn mcp_serve_look_format_verbosity_depth_matches_cli_projection() {
    let session_id = "sess-mcp-look-projection";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(look_projection_fixture(session_id));
    let serve = start_stdio_serve(&xdg, &grok_home);
    let snap = look(LookRequest {
        xdg_runtime_dir: xdg.path(),
        grok_home: grok_home.path(),
        session_id,
    })
    .expect("look snapshot for CLI projection");

    for (format, verbosity_name) in FORMAT_VERBOSITY_PAIRS {
        for depth in [0_u32, 1, 2] {
            let mut args = Map::new();
            args.insert("session_id".into(), json!(session_id));
            args.insert("format".into(), json!(format));
            args.insert("verbosity".into(), json!(verbosity_name));
            args.insert("depth".into(), json!(depth));
            let mcp_text = call_ok(&serve, "look", &Value::Object(args).to_string());
            assert_format_shape(&mcp_text, format);
            let mcp_value = decode_reply(&mcp_text);
            assert!(
                mcp_value.get("state").is_some(),
                "look with format or verbosity must add state, got {mcp_text:?}"
            );
            assert!(
                mcp_value.get("ok").is_none(),
                "MCP look must not add ok, got {mcp_text:?}"
            );

            let cli_text = render_reply(
                "look",
                cli_look_fields(&snap, session_id, depth),
                &render_opts(format, verbosity_name, depth),
            );
            let cli_value = decode_reply(&cli_text);
            assert_shared_fields_match(
                &mcp_value,
                &cli_value,
                &format!("look {format}/{verbosity_name}/depth {depth}"),
            );

            match depth {
                0 => {
                    for needle in ["l2-a", "l3-a"] {
                        if verbosity_name == "quiet" || verbosity_name == "normal" {
                            let descendants = mcp_value.get("descendants");
                            assert!(
                                descendants.is_none()
                                    || descendants
                                        .and_then(Value::as_array)
                                        .is_some_and(|rows| rows.is_empty()),
                                "look depth 0 omits descendant ids, got {mcp_text:?}"
                            );
                            assert!(
                                !mcp_text.contains(needle)
                                    || mcp_value
                                        .get("descendants")
                                        .and_then(Value::as_array)
                                        .is_some_and(|rows| rows.is_empty()),
                                "look depth 0 must omit {needle}, got {mcp_text:?}"
                            );
                        }
                    }
                }
                1 => {
                    let blob = mcp_text.clone();
                    assert!(
                        blob.contains("l2-a"),
                        "look depth 1 must include L2 descendant ids, got {blob:?}"
                    );
                    assert!(
                        !blob.contains("l3-a"),
                        "look depth 1 must omit L3 descendant ids, got {blob:?}"
                    );
                }
                _ => {
                    assert!(
                        mcp_text.contains("l2-a") && mcp_text.contains("l3-a"),
                        "look depth 2 must include L2 and L3 descendant ids, got {mcp_text:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn mcp_serve_subagents_accepts_depth_format_verbosity() {
    let session_id = "sess-mcp-subagents-depth-fmt";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(children_running_fixture(session_id));
    let serve = start_stdio_serve(&xdg, &grok_home);

    let default = call_ok(
        &serve,
        "subagents",
        &json!({ "session_id": session_id }).to_string(),
    );
    assert_toon_v1_not_json(&default);
    assert_mcp_v1_no_ok(&default);
    assert_l2_descendant_row(&default, session_id);
    assert_l3_descendant_row(&default);

    for (format, verbosity_name) in FORMAT_VERBOSITY_PAIRS {
        for depth in [0_u32, 1, 2] {
            let arguments = json!({
                "session_id": session_id,
                "format": format,
                "verbosity": verbosity_name,
                "depth": depth,
            })
            .to_string();
            let result = call_ok(&serve, "subagents", &arguments);
            assert_format_shape(&result, format);
            match depth {
                0 => {
                    assert!(
                        !result.contains("l2-a") && !result.contains("l3-a"),
                        "subagents depth 0 omits nested tables, got {result:?}"
                    );
                }
                1 => {
                    assert!(
                        result.contains("l2-a"),
                        "subagents depth 1 must include L2, got {result:?}"
                    );
                    assert!(
                        !result.contains("l3-a"),
                        "subagents depth 1 must omit L3, got {result:?}"
                    );
                }
                _ => {
                    assert!(
                        result.contains("l2-a") && result.contains("l3-a"),
                        "subagents depth 2 must include L2 and L3, got {result:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn mcp_serve_transcript_and_sessions_cover_six_format_verbosity_pairs() {
    let session_id = "sess-mcp-six-pairs";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(SessionLookState::default());
    listener.set_transcript_turns(sample_transcript_turns());
    let serve = start_stdio_serve(&xdg, &grok_home);

    for (format, verbosity_name) in FORMAT_VERBOSITY_PAIRS {
        let sessions = call_ok(
            &serve,
            "sessions",
            &json!({ "format": format, "verbosity": verbosity_name }).to_string(),
        );
        assert_format_shape(&sessions, format);
        let sessions_value = decode_reply(&sessions);
        assert!(
            sessions.contains(session_id) || sessions_value.to_string().contains(session_id),
            "sessions {format}/{verbosity_name} must list the live L1, got {sessions:?}"
        );
        if verbosity_name == "quiet" {
            if let Some(rows) = sessions_value.get("sessions").and_then(Value::as_array) {
                for row in rows {
                    if let Some(object) = row.as_object() {
                        assert!(
                            object.keys().all(|key| key == "id"),
                            "quiet sessions rows are id only, got {row}"
                        );
                    }
                }
            }
        }

        let transcript = call_ok(
            &serve,
            "transcript",
            &json!({
                "session_id": session_id,
                "format": format,
                "verbosity": verbosity_name,
            })
            .to_string(),
        );
        assert_format_shape(&transcript, format);
        let transcript_value = decode_reply(&transcript);
        for id in ["turn-a", "turn-b", "turn-c"] {
            assert!(
                transcript.contains(id) || transcript_value.to_string().contains(id),
                "transcript {format}/{verbosity_name} must keep turn id {id}, got {transcript:?}"
            );
        }
        match verbosity_name {
            "quiet" => assert!(
                !transcript.contains("first body"),
                "quiet transcript is turn ids, not full text, got {transcript:?}"
            ),
            "full" => {
                let decoded = transcript_value.to_string();
                assert!(
                    transcript.contains('\n')
                        || decoded.contains(TWO_NEWLINE_TEXT)
                        || decoded.contains("line one\\n\\nline two"),
                    "full transcript keeps newlines in turn text, got {transcript:?}"
                );
            }
            _ => {}
        }
    }
}

#[test]
fn mcp_serve_default_look_without_new_args_stays_today() {
    let session_id = "sess-mcp-default-look";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(SessionLookState {
        goal: Some(LOOK_GOAL.into()),
        turns: vec![turn_summary("turn-nl", TWO_NEWLINE_TEXT)],
        ..SessionLookState::default()
    });
    let serve = start_stdio_serve(&xdg, &grok_home);
    let result = call_ok(
        &serve,
        "look",
        &json!({ "session_id": session_id }).to_string(),
    );
    assert_toon_v1_not_json(&result);
    let value = decode_reply(&result);
    assert_eq!(value.get("v").and_then(Value::as_u64), Some(1));
    assert!(
        value.get("ok").is_none(),
        "default MCP look stays today's toon_v1 map with no ok, got {result:?}"
    );
    assert!(
        value.get("state").is_none(),
        "default MCP look without format or verbosity must not add state, got {result:?}"
    );
    assert!(
        result.contains(LOOK_GOAL),
        "default look must still return today's goal field, got {result:?}"
    );
    assert!(
        result.contains(session_id),
        "default look keeps session_id, got {result:?}"
    );

    let summary = value
        .get("turns")
        .and_then(Value::as_array)
        .and_then(|turns| turns.first())
        .and_then(|turn| turn.get("summary"))
        .and_then(Value::as_str)
        .unwrap_or("");
    assert_eq!(
        summary, TWO_NEWLINE_FLAT,
        "default look replaces LF with a space and trims, got {result:?}"
    );
    assert_eq!(
        summary.lines().count(),
        1,
        "a turn with two newlines must come back on one line, got {summary:?} in {result:?}"
    );
    assert!(
        !result.contains(TWO_NEWLINE_TEXT),
        "default look must not keep raw newlines in turn text, got {result:?}"
    );
}

#[test]
fn mcp_serve_transcript_without_since_returns_all_turns() {
    let session_id = "sess-mcp-transcript-since";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_transcript_turns(sample_transcript_turns());
    let serve = start_stdio_serve(&xdg, &grok_home);

    let omitted = call_ok(
        &serve,
        "transcript",
        &json!({ "session_id": session_id }).to_string(),
    );
    assert_toon_v1_not_json(&omitted);
    let omitted_value = decode_reply(&omitted);
    for id in ["turn-a", "turn-b", "turn-c"] {
        assert!(
            omitted.contains(id),
            "omitted since_turn_id returns every turn, missing {id} in {omitted:?}"
        );
    }
    let omitted_text = omitted_value
        .get("turns")
        .and_then(Value::as_array)
        .and_then(|turns| {
            turns.iter().find_map(|turn| {
                (turn.get("id").and_then(Value::as_str) == Some("turn-b"))
                    .then(|| turn.get("text").and_then(Value::as_str).unwrap_or(""))
            })
        })
        .unwrap_or("");
    assert_eq!(
        omitted_text, TWO_NEWLINE_FLAT,
        "default transcript replaces LF/CR with a space and trims, got {omitted:?}"
    );
    assert_eq!(
        omitted_text.lines().count(),
        1,
        "default transcript two-newline turn comes back on one line, got {omitted_text:?}"
    );

    let empty = call_ok(
        &serve,
        "transcript",
        &json!({ "session_id": session_id, "since_turn_id": "" }).to_string(),
    );
    for id in ["turn-a", "turn-b", "turn-c"] {
        assert!(
            empty.contains(id),
            "empty since_turn_id returns every turn, missing {id} in {empty:?}"
        );
    }

    let after_a = call_ok(
        &serve,
        "transcript",
        &json!({ "session_id": session_id, "since_turn_id": "turn-a" }).to_string(),
    );
    assert!(
        after_a.contains("turn-b") && after_a.contains("turn-c"),
        "known since_turn_id still returns later turns, got {after_a:?}"
    );
    assert!(
        !after_a.contains("turn-a")
            || decode_reply(&after_a)
                .get("turns")
                .and_then(Value::as_array)
                .is_some_and(|turns| turns
                    .iter()
                    .all(|turn| turn.get("id").and_then(Value::as_str) != Some("turn-a"))),
        "known since_turn_id must not include the cursor turn, got {after_a:?}"
    );
}

#[test]
fn mcp_serve_every_bus_tool_accepts_format_and_verbosity() {
    let session_id = "sess-mcp-every-tool-fmt";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(SessionLookState {
        state: "idle".into(),
        dirty_files: vec!["src/lib.rs".into()],
        ..SessionLookState::default()
    });
    listener.set_write_paths(SessionLayer::L1, &["src/lib.rs"]);
    listener.set_transcript_turns(sample_transcript_turns());
    let serve = start_stdio_serve(&xdg, &grok_home);
    let tools = serve.list_tools();
    for name in BUS_TOOL_NAMES {
        assert_tool_named(&tools, name);
    }
    for forbidden in ["type", "interject", "queue", "plan_approve", "plan-approve"] {
        assert!(
            !tools.iter().any(|tool| tool == forbidden),
            "no new MCP tool names, found {forbidden} in {tools:?}"
        );
    }

    let required: [(&str, Value); 12] = [
        ("look", json!({ "session_id": session_id })),
        ("sessions", json!({})),
        ("transcript", json!({ "session_id": session_id })),
        (
            "owns",
            json!({ "session_id": session_id, "path": "src/lib.rs" }),
        ),
        ("events_since", json!({ "session_id": session_id })),
        (
            "bus_wait",
            json!({ "session_id": session_id, "state": "idle", "timeout_ms": 200 }),
        ),
        ("resolve", json!({ "query": session_id })),
        ("subagents", json!({ "session_id": session_id })),
        ("score", json!({ "session_id": session_id })),
        ("subscribe", json!({ "session_id": session_id })),
        (
            "approve",
            json!({
                "session_id": session_id,
                "client": "test",
                "origin_id": "o1",
                "text": "ok",
                "target_layer": "L1",
            }),
        ),
        (
            "deny",
            json!({
                "session_id": session_id,
                "client": "test",
                "origin_id": "o2",
                "text": "no",
                "target_layer": "L1",
            }),
        ),
    ];

    for (tool, base) in required {
        let arguments = with_format_verbosity(base, "json", "normal");
        let result = serve.call_tool(tool, &arguments);
        assert_not_invalid_arguments(result.clone(), tool, &arguments);
        match result {
            Ok(text) => {
                assert_format_shape(&text, "json");
            }
            Err(McpServeError::ToolFailed { .. }) => {}
            Err(other) => panic!("{tool} format/verbosity must be accepted, got {other:?}"),
        }
    }
}

#[test]
fn mcp_serve_bus_wait_and_score_ignore_depth() {
    let session_id = "sess-mcp-no-depth-wait-score";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_look_state(SessionLookState {
        state: "idle".into(),
        ..SessionLookState::default()
    });
    let serve = start_stdio_serve(&xdg, &grok_home);

    let score_plain = call_ok(
        &serve,
        "score",
        &json!({ "session_id": session_id }).to_string(),
    );
    let score_with_depth = serve.call_tool(
        "score",
        &json!({ "session_id": session_id, "depth": 2 }).to_string(),
    );
    match score_with_depth {
        Err(McpServeError::InvalidArguments { detail }) => {
            panic!("score has no depth; extra depth is ignored, not rejected, got {detail:?}")
        }
        Ok(text) => {
            assert_eq!(
                decode_reply(&text).get("score"),
                decode_reply(&score_plain).get("score"),
                "score must ignore depth, plain={score_plain:?} with_depth={text:?}"
            );
        }
        Err(other) => panic!("score with depth must not fail as a depth error, got {other:?}"),
    }

    let wait_with_depth = serve.call_tool(
        "bus_wait",
        &json!({
            "session_id": session_id,
            "state": "idle",
            "timeout_ms": 200,
            "depth": 2,
        })
        .to_string(),
    );
    match wait_with_depth {
        Err(McpServeError::InvalidArguments { detail }) => {
            panic!("bus_wait has no depth; extra depth is ignored, not rejected, got {detail:?}")
        }
        Ok(_) | Err(McpServeError::ToolFailed { .. }) => {}
        Err(other) => panic!("bus_wait with depth must ignore depth, got {other:?}"),
    }
}

#[test]
fn mcp_serve_transcript_tool_failed_includes_code_not_render_error() {
    let session_id = "sess-mcp-transcript-err";
    let (xdg, grok_home, mut listener) = live_l1(session_id);
    listener.set_transcript_turns(sample_transcript_turns());
    let serve = start_stdio_serve(&xdg, &grok_home);
    let opts = render_opts("json", "normal", 0);
    let rendered_no_session = render_error("no_session", json!({}), &opts);
    let rendered_unknown = render_error("unknown_turn", json!({}), &opts);

    let missing_id = "missing-transcript-session";
    let no_session = serve.call_tool(
        "transcript",
        &json!({
            "session_id": missing_id,
            "format": "json",
            "verbosity": "normal",
        })
        .to_string(),
    );
    match no_session {
        Ok(text) => panic!(
            "MCP errors stay McpServeError, not render_error, got Ok {text:?} vs {rendered_no_session:?}"
        ),
        Err(McpServeError::ToolFailed { name, detail }) => {
            assert_eq!(name, "transcript");
            let code = TranscriptError::NoSession {
                session_id: missing_id.into(),
            }
            .code();
            assert_eq!(code, "no_session");
            assert!(
                detail.contains(code),
                "tool_failed(transcript) must include TranscriptError::code(), got {detail:?}"
            );
            assert_ne!(detail, rendered_no_session);
        }
        Err(other) => panic!("transcript miss must be ToolFailed, got {other:?}"),
    }

    let unknown = serve.call_tool(
        "transcript",
        &json!({
            "session_id": session_id,
            "since_turn_id": "no-such-turn",
            "format": "toon",
            "verbosity": "quiet",
        })
        .to_string(),
    );
    match unknown {
        Ok(text) => panic!(
            "unknown since stays McpServeError, not render_error, got Ok {text:?} vs {rendered_unknown:?}"
        ),
        Err(McpServeError::ToolFailed { name, detail }) => {
            assert_eq!(name, "transcript");
            let code = TranscriptError::UnknownTurn {
                session_id: session_id.into(),
                since_turn_id: "no-such-turn".into(),
            }
            .code();
            assert_eq!(code, "unknown_turn");
            assert!(
                detail.contains(code),
                "tool_failed(transcript) must include unknown_turn, got {detail:?}"
            );
            assert_ne!(detail, rendered_unknown);
        }
        Err(other) => panic!("unknown since must be ToolFailed, got {other:?}"),
    }
}
