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
    BindRequest, SessionLayer, SessionListener, SessionLookState, bind_session_socket, grok_oss_dir,
};
use xai_grok_shell::session_bus::mcp_serve::{
    McpServeNetworkListener, McpServeRequest, McpServeTransport, start_stdio,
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
