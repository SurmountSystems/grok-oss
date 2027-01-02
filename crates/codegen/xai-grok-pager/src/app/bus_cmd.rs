//! `grok-oss bus` client: wait/print, clap verbs, and TOON errors on stdout.

use crate::app::bus_arm::BusArmError;
use crate::app::cli::{BusArgs, BusCommand, McpServeArgs, McpServeCommand};
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use xai_grok_shell::session_bus::act::{self, ActRequest};
use xai_grok_shell::session_bus::approve::{approve, deny};
use xai_grok_shell::session_bus::config::load_bus_config;
use xai_grok_shell::session_bus::events::{
    BusWaitError, BusWaitRequest, EventsSinceError, EventsSinceRequest, SubscribeRequest, bus_wait,
    events_since, subscribe,
};
use xai_grok_shell::session_bus::frames::{
    MAX_MESSAGE_BYTES, encode_act_frame, encode_act_frame_labeled,
};
use xai_grok_shell::session_bus::listen::{
    SessionLookState, TranscriptTurn, TurnSummary, send_connect_identity, send_expect, send_look,
    send_type, send_type_labeled,
};
use xai_grok_shell::session_bus::look_contract::{
    BgCommandRow, DescendantRow, SubagentsSnapshot, normalize_look_state,
};
use xai_grok_shell::session_bus::mcp_serve::{McpServeRequest, start_stdio};
use xai_grok_shell::session_bus::methods::{
    BusListContext, BusSessionRow, LookRequest, bus_sessions, controls as bus_methods_controls,
    look, plan, plan_inventory, score, subagents,
};
use xai_grok_shell::session_bus::owns::{OwnsRequest, owns};
use xai_grok_shell::session_bus::resolve::{
    ResolveError, ResolveMatch, ResolveSession, SessionBinaryIdentity, resolve_name,
    resolve_prefer_newest_binary,
};
use xai_grok_shell::session_bus::transcript::{TranscriptRequest, transcript};
use xai_grok_shell::session_bus::{
    OutputFormat, RenderOptions, ResolveClientIdentityRequest, Verbosity, render_error,
    render_reply, resolve_client_identity,
};

/// Marker: stdout already has TOON `v: 1` / `error:`. Do not print `bus: ...` on stderr.
#[derive(Debug)]
pub struct PrintedToonError;

impl std::fmt::Display for PrintedToonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "toon")
    }
}

impl std::error::Error for PrintedToonError {}

/// True when stdout already has TOON `v: 1` / `error:`. Walk the anyhow chain:
/// `fail_printed` wraps `PrintedToonError` in `.context(...)`, so a top-level
/// `downcast_ref` misses it and the binary would print a second `bus: ...` line.
pub fn toon_already_on_stdout(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<PrintedToonError>())
}

fn fail_printed(message: impl std::fmt::Display) -> Result<()> {
    Err(anyhow::Error::new(PrintedToonError).context(message.to_string()))
}

thread_local! {
    static OUTPUT_FORMAT: Cell<OutputFormat> = const { Cell::new(OutputFormat::Toon) };
    static OUTPUT_VERBOSITY: Cell<Verbosity> = const { Cell::new(Verbosity::Normal) };
    static LIVE_APP: RefCell<Option<*mut crate::app::app_view::AppView>> =
        const { RefCell::new(None) };
}

struct OutputGuard {
    prev_format: OutputFormat,
    prev_verbosity: Verbosity,
}

impl OutputGuard {
    fn push(format: OutputFormat, verbosity: Verbosity) -> Self {
        let prev_format = OUTPUT_FORMAT.with(|cell| cell.replace(format));
        let prev_verbosity = OUTPUT_VERBOSITY.with(|cell| cell.replace(verbosity));
        Self {
            prev_format,
            prev_verbosity,
        }
    }
}

impl Drop for OutputGuard {
    fn drop(&mut self) {
        OUTPUT_FORMAT.with(|cell| cell.set(self.prev_format));
        OUTPUT_VERBOSITY.with(|cell| cell.set(self.prev_verbosity));
    }
}

fn current_opts(depth: u32) -> RenderOptions {
    RenderOptions {
        format: OUTPUT_FORMAT.with(Cell::get),
        verbosity: OUTPUT_VERBOSITY.with(Cell::get),
        depth,
    }
}

/// Outcome of a bus stdout write. A closed pipe is success, not a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BusWrite {
    Written,
    Closed,
}

/// Write bus stdout. `BrokenPipe` is a clean stop (exit 0, nothing on stderr).
/// Any other write error is nonzero with a short message.
fn write_bus_stdout(out: &mut impl Write, bytes: &[u8]) -> Result<BusWrite> {
    match out.write_all(bytes).and_then(|_| out.flush()) {
        Ok(()) => Ok(BusWrite::Written),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(BusWrite::Closed),
        Err(e) => Err(e).context("stdout write failed"),
    }
}

fn emit_stdout(text: String) -> Result<BusWrite> {
    if text.is_empty() {
        return Ok(BusWrite::Written);
    }
    let mut line = text;
    if !line.ends_with('\n') {
        line.push('\n');
    }
    write_bus_stdout(&mut io::stdout(), line.as_bytes())
}

fn print_reply(method: &str, fields: Value, depth: u32) -> Result<()> {
    emit_stdout(render_reply(method, fields, &current_opts(depth)))?;
    Ok(())
}

fn print_ok(method: &str) -> Result<()> {
    print_ok_fields(method, json!({}), 0)
}

pub(crate) fn print_ok_fields(method: &str, extra: Value, depth: u32) -> Result<()> {
    let mut fields = match extra {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".to_owned(), other);
            map
        }
    };
    fields
        .entry("ok".to_owned())
        .or_insert_with(|| json!(method));
    print_reply(method, Value::Object(fields), depth)
}

pub(crate) fn print_err(code: &str) -> Result<()> {
    print_err_fields(code, json!({}))
}

fn print_err_fields(code: &str, extra: Value) -> Result<()> {
    match emit_stdout(render_error(code, extra, &current_opts(0)))? {
        BusWrite::Closed => Ok(()),
        BusWrite::Written => fail_printed(format!("error: {code}")),
    }
}

fn emit_plan_body(body: &str) -> Result<()> {
    if body.is_empty() {
        return Ok(());
    }
    emit_stdout("\n".to_owned())?;
    emit_stdout(body.to_owned())?;
    Ok(())
}

fn connected_client_map() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_connected_clients() -> std::sync::MutexGuard<'static, HashMap<String, String>> {
    connected_client_map()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn record_connected_client(session_id: &str, client: &str) {
    lock_connected_clients().insert(session_id.to_owned(), client.to_owned());
}

fn clear_connected_client(session_id: &str) {
    lock_connected_clients().remove(session_id);
}

fn recorded_client(session_id: &str) -> Option<String> {
    lock_connected_clients().get(session_id).cloned()
}

/// Dispatch `grok-oss bus` with `--format` and `--verbosity`.
pub fn run(args: &BusArgs) -> Result<()> {
    let _guard = OutputGuard::push(args.format, args.verbosity);
    run_command(&args.command)
}

/// Dispatch `grok-oss bus` with `--format` and `--verbosity`.
pub fn run_args(args: &BusArgs) -> Result<()> {
    run(args)
}

fn run_command(command: &BusCommand) -> Result<()> {
    match command {
        BusCommand::Sessions => run_sessions(),
        BusCommand::Look { session, depth } => run_look(session.as_deref(), *depth),
        BusCommand::Connect { name, client } => run_connect(name, client.as_deref()),
        BusCommand::Disconnect { name, client: _ } => run_disconnect(name),
        BusCommand::Type {
            session,
            text,
            client,
            stdin,
            submit,
            allow_concurrent_workspace,
        } => run_type(
            session,
            client,
            text,
            *stdin,
            *submit,
            *allow_concurrent_workspace,
        ),
        BusCommand::Interject {
            session,
            text,
            client,
        } => run_typed_act(session, client, "interject", &text.join(" ")),
        BusCommand::Queue {
            session,
            text,
            client,
        } => run_typed_act(session, client, "queue", &text.join(" ")),
        BusCommand::Key {
            session,
            key,
            client,
        } => {
            if xai_grok_shell::session_bus::act::is_quit_key_name(key) {
                run_quit_act(session, client, "key", key)
            } else {
                run_typed_act(session, client, "key", key)
            }
        }
        BusCommand::Touch {
            session,
            label,
            client,
        } => run_typed_act(session, client, "touch", label),
        BusCommand::Quit {
            session,
            client,
            all_tabs,
        } => run_quit_act(
            session,
            client,
            "quit",
            if *all_tabs { "all-tabs" } else { "" },
        ),
        BusCommand::Scroll {
            session,
            lines,
            client,
        } => run_typed_act(session, client, "scroll", &lines.to_string()),
        BusCommand::Expect {
            session,
            text,
            client,
        } => run_expect(session, text, client.as_deref()),
        BusCommand::Wait {
            session,
            state,
            timeout,
        } => run_wait(session, state.as_deref(), *timeout),
        BusCommand::Plan { session } => run_plan(session),
        BusCommand::Screen {
            session,
            ansi,
            png,
            subagent,
            ocr,
        } => super::bus_screen::run_screen(
            session.as_deref(),
            *ansi,
            png.as_deref(),
            subagent.as_deref(),
            *ocr,
        ),
        BusCommand::Resolve { name } => run_resolve(name),
        BusCommand::Subagents { session, depth } => run_subagents(session, *depth),
        BusCommand::Transcript {
            session,
            since,
            child,
        } => run_transcript(session, since.as_deref(), child.as_deref()),
        BusCommand::Owns { session, path } => run_owns(session, path),
        BusCommand::Score { session } => run_score(session),
        BusCommand::Subscribe {
            session,
            client: _,
            max_tokens_per_min,
            since_seq,
        } => run_subscribe(session, *max_tokens_per_min, *since_seq),
        BusCommand::EventsSince { session, since_seq } => run_events_since(session, since_seq),
        BusCommand::Approve { session, client } => run_tool_permission(session, client, true),
        BusCommand::Deny { session, client } => run_tool_permission(session, client, false),
        BusCommand::Limits { session, refresh } => run_limits(session, *refresh),
        BusCommand::Cancel {
            session,
            client,
            child,
        } => run_cancel(session, client, child.as_deref()),
        BusCommand::QueueList { session } => run_f1_queue_list(session),
        BusCommand::QueueCancel {
            session,
            index,
            client,
        } => run_f1_queue_act_cmd(session, client, "queue-cancel", &index.to_string()),
        BusCommand::QueueEdit {
            session,
            index,
            text,
            client,
        } => run_f1_queue_act_cmd(
            session,
            client,
            "queue-edit",
            &format!("{index} {}", text.join(" ")),
        ),
        BusCommand::QueueSendNow {
            session,
            index,
            client,
        } => run_f1_queue_act_cmd(session, client, "queue-send-now", &index.to_string()),
        BusCommand::QueueMove {
            session,
            from,
            to,
            client,
        } => run_f1_queue_act_cmd(session, client, "queue-move", &format!("{from} {to}")),
        BusCommand::QueueClear { session, client } => {
            run_f1_queue_act_cmd(session, client, "queue-clear", "")
        }
        BusCommand::Pause {
            session,
            client,
            state,
        } => run_f1_press_cmd(session, client, "pause", pause_control_id(state)),
        BusCommand::SoftStop {
            session,
            client,
            state,
        } => run_f1_press_cmd(session, client, "soft-stop", soft_stop_control_id(state)),
        BusCommand::Controls { session } => run_controls(session),
        BusCommand::Press {
            session,
            id,
            client,
        } => run_f1_press_cmd(session, client, "press", id),
    }
}

/// SuperGrok pool printout. Read: no `[bus] allow_act`.
fn run_limits(session: &str, refresh: bool) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let _session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let report = xai_grok_shell::session_bus::limits_reply(&grok_home, refresh);
    let value = serde_json::to_value(&report).context("serialize limits")?;
    let mut fields = match value {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".to_owned(), other);
            map
        }
    };
    let n = fields
        .get("accounts")
        .and_then(Value::as_array)
        .map(|accounts| accounts.len() as u64)
        .unwrap_or(0);
    fields.insert("n".to_owned(), Value::from(n));
    print_ok_fields("limits", Value::Object(fields), 0)
}

fn run_cancel(session: &str, client: &str, child: Option<&str>) -> Result<()> {
    let mut extra = Map::new();
    extra.insert("applied".to_owned(), Value::Bool(true));
    extra.insert(
        "effect".to_owned(),
        Value::String("turn_cancelled".to_owned()),
    );
    if let Some(child) = child {
        extra.insert("child".to_owned(), Value::String(child.to_owned()));
    }
    run_typed_act_fields(session, client, "cancel", child.unwrap_or(""), extra)
}

pub fn set_live_app(app: Option<&mut crate::app::app_view::AppView>) {
    LIVE_APP.with(|cell| {
        *cell.borrow_mut() = app.map(|app| app as *mut crate::app::app_view::AppView);
    });
}

fn with_live_app<R>(f: impl FnOnce(&mut crate::app::app_view::AppView) -> R) -> Option<R> {
    LIVE_APP.with(|cell| {
        let ptr = *cell.borrow();
        let ptr = ptr?;
        if ptr.is_null() {
            None
        } else {
            // SAFETY: set_live_app stores this thread's TUI AppView, or None.
            Some(f(unsafe { &mut *ptr }))
        }
    })
}

fn pause_control_id(state: &str) -> &'static str {
    match state {
        "on" | "true" | "1" => "pause.on",
        _ => "pause.off",
    }
}

fn soft_stop_control_id(state: &str) -> &'static str {
    match state {
        "off" | "false" | "0" => "soft_stop.off",
        _ => "soft_stop.on",
    }
}

fn bus_control_err_code(err: crate::app::bus_controls::BusControlError) -> &'static str {
    use crate::app::bus_controls::BusControlError;
    match err {
        BusControlError::NoSuchControl => "no_such_control",
        BusControlError::Disabled => "disabled",
        BusControlError::QueueChanged => "queue_changed",
        BusControlError::NeedsAllowPlanApprove => "needs_allow_plan_approve",
        BusControlError::NeedsAllowApprove => "needs_allow_approve",
    }
}

fn queue_act_from_cmd(
    method: &str,
    text: &str,
    rows: &[crate::app::bus_controls::BusQueueRow],
) -> Result<crate::app::bus_controls::BusQueueAct, crate::app::bus_controls::BusControlError> {
    use crate::app::bus_controls::{BusControlError, BusQueueAct};
    let row_id = |index: usize| {
        rows.iter()
            .find(|row| row.index == index)
            .map(|row| row.id.clone())
            .ok_or(BusControlError::QueueChanged)
    };
    match method {
        "queue-cancel" => {
            let index = text
                .trim()
                .parse::<usize>()
                .map_err(|_| BusControlError::QueueChanged)?;
            Ok(BusQueueAct::Cancel(row_id(index)?))
        }
        "queue-edit" => {
            let text = text.trim();
            let (idx_s, rest) = match text.split_once(char::is_whitespace) {
                Some(pair) => pair,
                None => (text, ""),
            };
            let index = idx_s
                .parse::<usize>()
                .map_err(|_| BusControlError::QueueChanged)?;
            Ok(BusQueueAct::Edit(row_id(index)?, rest.to_owned()))
        }
        "queue-send-now" => {
            let index = text
                .trim()
                .parse::<usize>()
                .map_err(|_| BusControlError::QueueChanged)?;
            Ok(BusQueueAct::SendNow(row_id(index)?))
        }
        "queue-move" => {
            let mut parts = text.split_whitespace();
            let from = parts
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or(BusControlError::QueueChanged)?;
            let to = parts
                .next()
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or(BusControlError::QueueChanged)?;
            Ok(BusQueueAct::Move(row_id(from)?, to))
        }
        "queue-clear" => Ok(BusQueueAct::Clear),
        _ => Err(BusControlError::NoSuchControl),
    }
}

fn press_effect_field(effects: &[crate::app::actions::Effect]) -> Value {
    if effects.is_empty() {
        Value::String("none".to_owned())
    } else {
        Value::String("control_applied".to_owned())
    }
}

fn run_f1_queue_list(session: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let _session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let fields = with_live_app(|app| queue_list_fields(Some(app)))
        .unwrap_or_else(|| queue_list_fields(None));
    print_ok_fields("queue-list", Value::Object(fields), 0)
}

fn run_f1_queue_act_cmd(session: &str, client: &str, method: &str, text: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let _session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    if let Some(outcome) = with_live_app(|app| {
        let Some(agent) = f1_agent(app) else {
            return Err(crate::app::bus_controls::BusControlError::Disabled);
        };
        let rows = f1_queue_rows(app, agent);
        let act = queue_act_from_cmd(method, text, &rows)?;
        f1_queue_act(app, agent, act)
    }) {
        match outcome {
            Ok(effects) => print_ok_fields(
                method,
                json!({
                    "applied": !effects.is_empty(),
                    "n_effects": effects.len(),
                }),
                0,
            ),
            Err(err) => print_err(bus_control_err_code(err)),
        }
    } else {
        run_typed_act_fields(session, client, method, text, Map::new())
    }
}

fn run_controls(session: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let fields =
        with_live_app(|app| controls_fields(Some(app))).unwrap_or_else(
            || match bus_methods_controls(LookRequest {
                xdg_runtime_dir: &xdg,
                grok_home: &grok_home,
                session_id: &session_id,
            }) {
                Ok(list) => shell_controls_to_fields(list),
                Err(_) => controls_fields(None),
            },
        );
    print_ok_fields("controls", Value::Object(fields), 0)
}

fn run_f1_press_cmd(session: &str, client: &str, method: &str, id: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let _session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    if let Some(outcome) = with_live_app(|app| {
        let Some(agent) = f1_agent(app) else {
            return Err(crate::app::bus_controls::BusControlError::Disabled);
        };
        f1_press(app, agent, id)
    }) {
        match outcome {
            Ok(effects) => {
                let mut extra = Map::new();
                extra.insert("applied".to_owned(), Value::Bool(!effects.is_empty()));
                extra.insert("effect".to_owned(), press_effect_field(&effects));
                extra.insert("id".to_owned(), Value::String(id.to_owned()));
                extra.insert("n_effects".to_owned(), json!(effects.len()));
                print_ok_fields(method, Value::Object(extra), 0)
            }
            Err(err) => print_err(bus_control_err_code(err)),
        }
    } else {
        let mut extra = Map::new();
        extra.insert("id".to_owned(), Value::String(id.to_owned()));
        run_typed_act_fields(session, client, method, id, extra)
    }
}

fn run_typed_act_fields(
    name: &str,
    client: &str,
    method: &str,
    text: &str,
    extra: Map<String, Value>,
) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    let origin_id = unique_origin(method);
    send_typed_act(
        &xdg,
        &grok_home,
        &session_id,
        method,
        client,
        &origin_id,
        text,
        extra,
    )
}

fn queue_list_fields(app: Option<&crate::app::app_view::AppView>) -> Map<String, Value> {
    if let Some(app) = app {
        return f1_queue_list_fields(app);
    }
    rows_to_queue_fields(Vec::new())
}

fn f1_agent(app: &crate::app::app_view::AppView) -> Option<crate::app::agent::AgentId> {
    match app.active_view {
        crate::app::app_view::ActiveView::Agent(id) => Some(id),
        _ => None,
    }
}

fn f1_queue_rows(
    app: &crate::app::app_view::AppView,
    agent: crate::app::agent::AgentId,
) -> Vec<crate::app::bus_controls::BusQueueRow> {
    crate::app::bus_controls::bus_queue_rows(app, agent)
}

fn f1_visible_controls(
    app: &crate::app::app_view::AppView,
    agent: crate::app::agent::AgentId,
) -> Vec<crate::app::bus_controls::BusControl> {
    crate::app::bus_controls::bus_visible_controls(app, agent)
}

fn f1_queue_list_fields(app: &crate::app::app_view::AppView) -> Map<String, Value> {
    match f1_agent(app) {
        Some(agent) => rows_to_queue_fields(f1_queue_rows(app, agent)),
        None => rows_to_queue_fields(Vec::new()),
    }
}

fn rows_to_queue_fields(rows: Vec<crate::app::bus_controls::BusQueueRow>) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("n".to_owned(), Value::from(rows.len() as u64));
    let queue = rows
        .into_iter()
        .map(|row| {
            json!({
                "index": row.index,
                "id": row.id,
                "source": row.source,
                "held_for_edit": row.held_for_edit,
                "preview": row.preview,
            })
        })
        .collect();
    fields.insert("queue".to_owned(), Value::Array(queue));
    fields
}

fn controls_fields(app: Option<&crate::app::app_view::AppView>) -> Map<String, Value> {
    if let Some(app) = app {
        return f1_controls_fields(app);
    }
    controls_to_fields(Vec::new())
}

fn f1_controls_fields(app: &crate::app::app_view::AppView) -> Map<String, Value> {
    match f1_agent(app) {
        Some(agent) => controls_to_fields(f1_visible_controls(app, agent)),
        None => controls_to_fields(Vec::new()),
    }
}

fn controls_to_fields(controls: Vec<crate::app::bus_controls::BusControl>) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("n".to_owned(), Value::from(controls.len() as u64));
    let rows = controls
        .into_iter()
        .map(|ctrl| {
            json!({
                "id": ctrl.id,
                "label": ctrl.label,
                "area": ctrl.area,
                "enabled": ctrl.enabled,
            })
        })
        .collect();
    fields.insert("controls".to_owned(), Value::Array(rows));
    fields
}

fn shell_controls_to_fields(
    controls: Vec<xai_grok_shell::session_bus::methods::BusControl>,
) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("n".to_owned(), Value::from(controls.len() as u64));
    let rows = controls
        .into_iter()
        .map(|ctrl| {
            json!({
                "id": ctrl.id,
                "label": ctrl.label,
                "area": ctrl.area,
                "enabled": ctrl.enabled,
            })
        })
        .collect();
    fields.insert("controls".to_owned(), Value::Array(rows));
    fields
}

#[allow(dead_code)]
fn f1_press(
    app: &mut crate::app::app_view::AppView,
    agent: crate::app::agent::AgentId,
    id: &str,
) -> Result<Vec<crate::app::actions::Effect>, crate::app::bus_controls::BusControlError> {
    crate::app::bus_controls::bus_press_control(app, agent, id)
}

#[allow(dead_code)]
fn f1_queue_act(
    app: &mut crate::app::app_view::AppView,
    agent: crate::app::agent::AgentId,
    act: crate::app::bus_controls::BusQueueAct,
) -> Result<Vec<crate::app::actions::Effect>, crate::app::bus_controls::BusControlError> {
    crate::app::bus_controls::bus_queue_act(app, agent, act)
}

/// Stdio MCP serve. `mcp-serve bus` stays on stdin until EOF.
pub fn run_mcp_serve(args: &McpServeArgs) -> Result<()> {
    match args.command {
        McpServeCommand::Bus => run_mcp_serve_bus(),
    }
}

/// Success reply for `grok-oss bus connect`. Connect arms that session for that client.
fn print_connect_ok(session_id: &str, client: &str) -> Result<()> {
    print_ok_fields(
        "connect",
        json!({
            "id": session_id,
            "act_armed": true,
            "connected_client": client,
        }),
        0,
    )
}

/// Success reply for `grok-oss bus sessions`. Connect arms that session for that client; this list
/// does not record the client. Field order matches the user-guide table.
fn print_sessions_ok(rows: &[BusSessionRow]) -> Result<()> {
    let sessions: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "id": row.id,
                "title": row.title.as_deref().unwrap_or(""),
                "act_armed": row.act_armed,
                "binary_version": row.binary_version,
                "binary_built_at": row.binary_built_at,
            })
        })
        .collect();
    print_ok_fields("sessions", json!({ "sessions": sessions }), 0)
}

fn look_turn_value(turn: &TurnSummary) -> Value {
    let mut row = Map::new();
    row.insert("id".to_owned(), json!(turn.id));
    row.insert("summary".to_owned(), json!(turn.summary));
    if let Some(started_at) = &turn.started_at {
        row.insert("started_at".to_owned(), json!(started_at));
    }
    Value::Object(row)
}

fn transcript_turn_value(turn: &TranscriptTurn) -> Value {
    let mut row = Map::new();
    row.insert("id".to_owned(), json!(turn.id));
    row.insert("text".to_owned(), json!(turn.text));
    if let Some(started_at) = &turn.started_at {
        row.insert("started_at".to_owned(), json!(started_at));
    }
    Value::Object(row)
}

fn descendant_value(row: &DescendantRow) -> Value {
    json!({
        "id": row.id,
        "layer": row.layer,
        "parent": row.parent,
        "state": row.state,
        "tool": row.tool,
        "elapsed": row.elapsed_secs,
    })
}

fn bg_command_value(row: &BgCommandRow) -> Value {
    json!({
        "owner": row.owner,
        "command": row.command,
        "elapsed": row.elapsed_secs,
    })
}

fn look_reply_fields(session_id: &str, snap: &SessionLookState) -> Value {
    json!({
        "session_id": session_id,
        "n": snap.turns.len(),
        "goal": snap.goal.as_deref().unwrap_or(""),
        "plan": snap.plan.as_deref().unwrap_or(""),
        "pending_approval": snap.pending_approval.as_deref().unwrap_or(""),
        "state": normalize_look_state(&snap.state),
        "state_secs": snap.state_secs,
        "secs_since_tool_call": snap.secs_since_tool_call,
        "pool_limits": snap.pool_limits,
        "turns": snap.turns.iter().map(look_turn_value).collect::<Vec<_>>(),
        "descendants": snap.descendants.iter().map(descendant_value).collect::<Vec<_>>(),
        "bg_commands": snap.bg_commands.iter().map(bg_command_value).collect::<Vec<_>>(),
        "todos": snap.todos,
        "dirty_files": snap.dirty_files,
        "truncated": snap.truncated,
    })
}

fn unique_origin(method: &str) -> String {
    static N: AtomicU32 = AtomicU32::new(0);
    format!(
        "o{:.4}-{:x}-{:x}",
        method,
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

fn run_type(
    name: &str,
    client: &str,
    text: &[String],
    stdin: bool,
    submit: bool,
    allow_concurrent_workspace: bool,
) -> Result<()> {
    let typed = if stdin {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf)?;
        buf
    } else {
        text.join(" ")
    };
    if submit && !allow_concurrent_workspace {
        if sibling_workspace_has_live_turn(name)? {
            return print_err("concurrent_workspace");
        }
    }
    run_typed_act(name, client, "type", &typed)?;
    if submit {
        run_typed_act(name, client, "key", "Enter")?;
    }
    Ok(())
}

/// `--submit` refuses when another live session in this workspace already has a
/// live turn, unless `--allow-concurrent-workspace`.
fn sibling_workspace_has_live_turn(name: &str) -> Result<bool> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    let workspace = session_workspace_key(&grok_home, &session_id);
    let rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
    })
    .context("bus sessions")?;
    for row in rows {
        if row.id == session_id {
            continue;
        }
        if session_workspace_key(&grok_home, &row.id) != workspace {
            continue;
        }
        if look_state_token(&xdg, &grok_home, &row.id).is_some_and(|state| state != "idle") {
            return Ok(true);
        }
    }
    Ok(false)
}

fn session_workspace_key(grok_home: &Path, session_id: &str) -> String {
    workspace_key(&disk_titles(grok_home, session_id).cwd)
}

fn workspace_key(raw: &str) -> String {
    let path = if raw.is_empty() {
        match std::env::current_dir() {
            Ok(cwd) => cwd,
            Err(_) => return String::new(),
        }
    } else {
        PathBuf::from(raw)
    };
    dunce::canonicalize(&path)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn run_wait(session: &str, state: Option<&str>, timeout: Option<u64>) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let deadline = Instant::now() + Duration::from_secs(timeout.unwrap_or(60));
    if let Some(wanted) = state {
        return wait_for_look_state(&xdg, &grok_home, &session_id, wanted, deadline);
    }
    let initial_n = send_look(&xdg, &session_id)
        .map(|snap| snap.turns.len())
        .unwrap_or(0);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return print_err("timeout");
        }
        let slice = remaining.min(Duration::from_millis(200));
        match bus_wait(BusWaitRequest {
            xdg_runtime_dir: &xdg,
            grok_home: &grok_home,
            session_id: &session_id,
            filter_kind: None,
            timeout: slice,
        }) {
            Ok(_) => {
                return print_ok_fields("wait", json!({}), 0);
            }
            Err(BusWaitError::NoSession { .. }) => {
                return print_err("no_session");
            }
            Err(BusWaitError::Timeout) => {
                if let Ok(snap) = send_look(&xdg, &session_id) {
                    if snap.turns.len() > initial_n {
                        return print_ok_fields("wait", json!({}), 0);
                    }
                }
            }
        }
    }
}

fn wait_for_look_state(
    xdg: &Path,
    grok_home: &Path,
    session_id: &str,
    wanted: &str,
    deadline: Instant,
) -> Result<()> {
    let wanted = normalize_look_state(wanted);
    loop {
        if look_state_token(xdg, grok_home, session_id).as_deref() == Some(wanted) {
            return print_ok_fields("wait", json!({}), 0);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return print_err("timeout");
        }
        let slice = remaining.min(Duration::from_millis(200));
        match bus_wait(BusWaitRequest {
            xdg_runtime_dir: xdg,
            grok_home,
            session_id,
            filter_kind: None,
            timeout: slice,
        }) {
            Ok(_) => {}
            Err(BusWaitError::NoSession { .. }) => {
                return print_err("no_session");
            }
            Err(BusWaitError::Timeout) => {}
        }
    }
}

fn look_state_token(xdg: &Path, grok_home: &Path, session_id: &str) -> Option<String> {
    send_look(xdg, session_id)
        .ok()
        .or_else(|| look(look_request(xdg, grok_home, session_id)).ok())
        .map(|snap| normalize_look_state(&snap.state).to_owned())
}

fn run_plan(session: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let req = LookRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id: &session_id,
    };
    let (path, body) = plan(req);
    let plans: Vec<Value> = plan_inventory(req)
        .into_iter()
        .map(|entry| {
            json!({
                "identity": entry.identity,
                "path": entry.path.display().to_string(),
                "dock_open": entry.dock_open,
                "github_issue": entry.github_issue.unwrap_or_default(),
                "github_pr": entry.github_pr.unwrap_or_default(),
            })
        })
        .collect();
    print_ok_fields(
        "plan",
        json!({
            "path": path.display().to_string(),
            "plans": plans,
        }),
        0,
    )?;
    emit_plan_body(&body)
}

/// `bus quit` and the quit keys (issue #312). Print the TUI `effect:`
/// (`tab_closed` or `session_exiting`). Never hardcode `session_exiting`.
fn run_quit_act(name: &str, client: &str, method: &str, text: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    let origin_id = unique_origin(method);
    let label = resolved_act_label(client, &grok_home);
    let frame = encode_act_frame_labeled(method, client, &origin_id, text, label.as_deref());
    if frame.len().saturating_sub(4) > MAX_MESSAGE_BYTES {
        return print_err("text_too_large");
    }
    match send_act_frame_reading_effect(&xdg, &session_id, method, &frame) {
        Ok(effect) => print_ok_fields(method, quit_ok_fields(effect.as_deref()), 0),
        Err(err) if err.code() == crate::app::bus_adapter::AUTH_EXPIRED => print_err_fields(
            err.code(),
            json!({ "hint": crate::app::bus_adapter::AUTH_EXPIRED_HINT }),
        ),
        Err(err) => print_err(typed_act_error_code(method, err.code())),
    }
}

fn quit_ok_fields(effect: Option<&str>) -> Value {
    let mut extra = Map::new();
    if let Some(effect) = effect {
        extra.insert("effect".to_owned(), Value::String(effect.to_owned()));
        if effect == "session_exiting" {
            extra.insert(
                "note".to_owned(),
                Value::String("the session is exiting".to_owned()),
            );
        }
    }
    Value::Object(extra)
}

#[cfg(unix)]
fn act_ok_effect_from_frame(bytes: &[u8]) -> Option<String> {
    let length = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?);
    let payload = bytes.get(4..4 + length as usize)?;
    let text = std::str::from_utf8(payload).ok()?;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("effect:") else {
            continue;
        };
        let value = rest.trim();
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    None
}

fn send_act_frame_reading_effect(
    xdg: &Path,
    session_id: &str,
    method: &str,
    frame: &[u8],
) -> Result<Option<String>, xai_grok_shell::session_bus::listen::SendActError> {
    use xai_grok_shell::session_bus::frames::{act_error_code_from_frame, is_act_ok_frame};
    use xai_grok_shell::session_bus::listen::{SendActError, socket_path};
    #[cfg(not(unix))]
    {
        let _ = (xdg, session_id, method, frame);
        return Err(SendActError::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "session bus type requires a Unix socket",
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let path = socket_path(xdg, session_id);
        let mut stream = UnixStream::connect(&path)?;
        let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        stream.write_all(frame)?;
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
                    if is_act_ok_frame(&buf, method) {
                        return Ok(act_ok_effect_from_frame(&buf));
                    }
                    if let Some(code) = act_error_code_from_frame(&buf) {
                        return Err(SendActError::Refused { code });
                    }
                    if buf.len() > MAX_MESSAGE_BYTES.saturating_add(4) {
                        break;
                    }
                }
                Err(err)
                    if err.kind() == io::ErrorKind::WouldBlock
                        || err.kind() == io::ErrorKind::TimedOut
                        || err.kind() == io::ErrorKind::Interrupted =>
                {
                    break;
                }
                Err(err) => return Err(err.into()),
            }
        }
        if is_act_ok_frame(&buf, method) {
            return Ok(act_ok_effect_from_frame(&buf));
        }
        if let Some(code) = act_error_code_from_frame(&buf) {
            return Err(SendActError::Refused { code });
        }
        Err(SendActError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "session bus type reply is not TOON type.ok",
        )))
    }
}

fn run_typed_act(name: &str, client: &str, method: &str, text: &str) -> Result<()> {
    run_typed_act_fields(name, client, method, text, Map::new())
}

fn nonempty_client(client: Option<&str>) -> Option<&str> {
    client.map(str::trim).filter(|value| !value.is_empty())
}

fn env_lookup(key: &str) -> Option<String> {
    std::env::var(key).ok()
}

fn resolved_act_label(client: &str, grok_home: &Path) -> Option<String> {
    let bus_config = load_bus_config(grok_home);
    let identity = resolve_client_identity(ResolveClientIdentityRequest {
        explicit_client: None,
        grok_home,
        env: &env_lookup,
        bus_config: &bus_config,
    });
    let display = identity.display_name.trim();
    if identity.client_id == client && !display.is_empty() && display != client {
        Some(display.to_owned())
    } else {
        None
    }
}

fn send_typed_act(
    xdg: &Path,
    grok_home: &Path,
    session_id: &str,
    method: &str,
    client: &str,
    origin_id: &str,
    text: &str,
    extra: Map<String, Value>,
) -> Result<()> {
    let label = resolved_act_label(client, grok_home);
    let frame = encode_act_frame_labeled(method, client, origin_id, text, label.as_deref());
    let payload = frame.len().saturating_sub(4);
    if payload > MAX_MESSAGE_BYTES {
        return print_err("text_too_large");
    }
    let sent = match label.as_deref() {
        Some(label) => send_type_labeled(
            xdg,
            session_id,
            method,
            client,
            Some(label),
            origin_id,
            text,
        ),
        None => send_type(xdg, session_id, method, client, origin_id, text),
    };
    match sent {
        Ok(()) => print_ok_fields(method, Value::Object(extra), 0),
        Err(err) if err.code() == crate::app::bus_adapter::AUTH_EXPIRED => print_err_fields(
            err.code(),
            json!({ "hint": crate::app::bus_adapter::AUTH_EXPIRED_HINT }),
        ),
        Err(err) => print_err(typed_act_error_code(method, err.code())),
    }
}

fn typed_act_error_code<'a>(method: &str, code: &'a str) -> &'a str {
    if method == "cancel" && code == "unknown_method" {
        "unsupported_by_session_version"
    } else {
        code
    }
}

/// Fail unless the latest look contains every string. Connect arms that session for that client
/// for acts. Expect is a read: `--client` is optional when `GROK_BUS_CLIENT`
/// is set, and the e2e call names the session plus needles only.
fn run_expect(name: &str, needles: &[String], _client: Option<&str>) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    match send_expect(&xdg, &session_id, needles) {
        Ok(()) => print_ok_fields("expect", json!({}), 0),
        Err(err) => print_err(err.code()),
    }
}

/// Act verbs send `--client` / `GROK_BUS_CLIENT`. A client that does not match
/// the connected client is `not_armed`. Compile surface for the CLI tests.
#[cfg(all(test, unix))]
fn run_act(session_id: &str, client: &str) -> Result<()> {
    match recorded_client(session_id) {
        Some(connected) if connected == client => Ok(()),
        _ => Err(BusArmError::NotArmed.into()),
    }
}

pub(crate) fn runtime_paths() -> Result<(PathBuf, PathBuf)> {
    let grok_home = xai_grok_config::grok_home();
    let xdg = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .context("XDG_RUNTIME_DIR is not set")?;
    Ok((xdg, grok_home))
}

fn run_sessions() -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let mut rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
    })
    .context("bus sessions")?;
    fill_empty_binary_identity(&mut rows);
    fill_empty_titles(&mut rows, &grok_home);
    print_sessions_ok(&rows)
}

fn run_connect(name: &str, explicit_client: Option<&str>) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let bus_config = load_bus_config(&grok_home);
    if !bus_config.allow_act {
        return print_err("act_disabled");
    }
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    let identity = resolve_client_identity(ResolveClientIdentityRequest {
        explicit_client: nonempty_client(explicit_client),
        grok_home: &grok_home,
        env: &env_lookup,
        bus_config: &bus_config,
    });
    set_session_act_armed(&session_id, true)?;
    record_connected_client(&session_id, &identity.client_id);
    let identity_file = identity
        .identity_file
        .as_ref()
        .and_then(|path| path.to_str());
    send_connect_identity(
        &xdg,
        &session_id,
        &identity.client_id,
        Some(identity.display_name.as_str()),
        identity_file,
    )
    .with_context(|| format!("notify live TUI session {session_id} of connect"))?;
    wait_for_session_row_or_fail(
        &xdg,
        &grok_home,
        &session_id,
        |row| {
            row.act_armed || row.connected_client.as_deref() == Some(identity.display_name.as_str())
        },
        Duration::from_secs(8),
    )?;
    print_connect_ok(&session_id, &identity.display_name)
}

fn run_disconnect(name: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    send_kind_frame(&xdg, &session_id, "disconnect")
        .with_context(|| format!("notify live TUI session {session_id} of disconnect"))?;
    set_session_act_armed(&session_id, false)?;
    clear_connected_client(&session_id);
    wait_for_session_row_or_fail(
        &xdg,
        &grok_home,
        &session_id,
        |row| !row.act_armed,
        Duration::from_secs(8),
    )?;
    print_ok_fields(
        "disconnect",
        json!({
            "id": session_id,
            "act_armed": false,
        }),
        0,
    )
}

pub(crate) fn resolve_unique_session(xdg: &Path, grok_home: &Path, name: &str) -> Result<String> {
    let rows = bus_sessions(&BusListContext {
        xdg_runtime_dir: xdg,
        grok_home,
    })
    .context("bus sessions")?;
    let sessions: Vec<ResolveSession> = rows
        .iter()
        .map(|row| row_to_resolve(row, grok_home))
        .collect();
    match resolve_name(name, &sessions) {
        Ok(matched) => Ok(matched.session_id),
        Err(ResolveError::Ambiguous { query, matches }) => {
            let identities: Vec<SessionBinaryIdentity> = rows
                .iter()
                .map(|row| SessionBinaryIdentity {
                    session_id: row.id.clone(),
                    binary_version: row.binary_version.clone(),
                    binary_built_at: row.binary_built_at.clone(),
                })
                .collect();
            match resolve_prefer_newest_binary(name, &sessions, &identities) {
                Ok(matched) => Ok(matched.session_id),
                Err(ResolveError::Ambiguous { query, matches }) => {
                    print_ambiguous_toon(&query, &matches, &rows);
                    fail_printed(ambiguous_connect_message(&query, &matches, &rows))
                        .map(|()| unreachable!())
                }
                Err(err) => fail_resolve(err),
            }
        }
        Err(err) => fail_resolve(err),
    }
}

fn fail_resolve(err: ResolveError) -> Result<String> {
    match err {
        ResolveError::NotFound { query } => {
            let _ = print_err("not_found");
            fail_printed(format!(
                "error: not_found\nno live session matched {query:?}"
            ))
            .map(|()| unreachable!())
        }
        other => {
            let _ = print_err("not_found");
            fail_printed(other.to_string()).map(|()| unreachable!())
        }
    }
}

fn print_ambiguous_toon(query: &str, matches: &[ResolveMatch], rows: &[BusSessionRow]) {
    let listed: Vec<Value> = matches
        .iter()
        .map(|matched| {
            let row = rows.iter().find(|row| row.id == matched.session_id);
            json!({
                "id": matched.session_id,
                "binary_version": row.map(|row| row.binary_version.as_str()).unwrap_or(""),
                "binary_built_at": row.map(|row| row.binary_built_at.as_str()).unwrap_or(""),
            })
        })
        .collect();
    let _ = print_err_fields(
        "ambiguous",
        json!({
            "query": query,
            "n": listed.len(),
            "matches": listed,
        }),
    );
}

fn row_to_resolve(row: &BusSessionRow, grok_home: &Path) -> ResolveSession {
    let disk = disk_titles(grok_home, &row.id);
    ResolveSession {
        session_id: row.id.clone(),
        registry_title: nonempty(row.title.clone()).or(disk.registry_title),
        generated_title: disk.generated_title,
        session_summary: disk.session_summary,
        cwd: disk.cwd,
    }
}

struct DiskTitles {
    registry_title: Option<String>,
    generated_title: Option<String>,
    session_summary: Option<String>,
    cwd: String,
}

fn disk_titles(grok_home: &Path, session_id: &str) -> DiskTitles {
    let registry = xai_grok_active_sessions::list_in(grok_home)
        .ok()
        .into_iter()
        .flatten()
        .find(|row| row.session_id.to_string() == session_id);
    let cwd = registry
        .as_ref()
        .map(|row| row.cwd.clone())
        .unwrap_or_default();
    let registry_title = nonempty(registry.and_then(|row| row.title.clone()));
    let path = summary_json_path(grok_home, &cwd, session_id);
    let (generated_title, session_summary) = path
        .as_ref()
        .map(|p| summary_titles(p))
        .unwrap_or((None, None));
    DiskTitles {
        registry_title,
        generated_title,
        session_summary,
        cwd,
    }
}

fn fill_empty_titles(rows: &mut [BusSessionRow], grok_home: &Path) {
    // Independent per-row disk reads. Slice order is the sessions TOON order.
    std::thread::scope(|scope| {
        for row in rows {
            if nonempty(row.title.clone()).is_some() {
                continue;
            }
            scope.spawn(move || {
                let disk = disk_titles(grok_home, &row.id);
                row.title = disk
                    .generated_title
                    .or(disk.registry_title)
                    .or(disk.session_summary);
            });
        }
    });
}

fn nonempty(title: Option<String>) -> Option<String> {
    title.filter(|t| !t.trim().is_empty())
}

fn summary_json_path(grok_home: &Path, cwd: &str, session_id: &str) -> Option<PathBuf> {
    if !cwd.is_empty() {
        return Some(
            xai_grok_config::sessions_cwd_dir_in(grok_home, cwd)
                .join(session_id)
                .join("summary.json"),
        );
    }
    let sessions = grok_home.join("sessions");
    let dir = std::fs::read_dir(&sessions).ok()?;
    for entry in dir.flatten() {
        let candidate = entry.path().join(session_id).join("summary.json");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn summary_titles(path: &Path) -> (Option<String>, Option<String>) {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(_) => return (None, None),
    };
    let value: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(_) => return (None, None),
    };
    let generated_title = nonempty(
        value
            .get("generated_title")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
    );
    let session_summary = nonempty(
        value
            .get("session_summary")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
    );
    (generated_title, session_summary)
}

fn ambiguous_connect_message(
    query: &str,
    matches: &[ResolveMatch],
    rows: &[BusSessionRow],
) -> String {
    let mut text = format!("error: ambiguous\nseveral live sessions matched {query:?}:");
    for matched in matches {
        let row = rows.iter().find(|row| row.id == matched.session_id);
        let version = row.map(|row| row.binary_version.as_str()).unwrap_or("");
        let built_at = row.map(|row| row.binary_built_at.as_str()).unwrap_or("");
        text.push_str(&format!(
            "\n  {}  {version}  {built_at}",
            matched.session_id
        ));
    }
    text
}

fn set_session_act_armed(session_id: &str, armed: bool) -> Result<()> {
    xai_grok_shell::session_bus::listen::set_session_act_armed(session_id, armed)
}

fn fill_empty_binary_identity(rows: &mut [BusSessionRow]) {
    let (version, built_at) = process_binary_identity();
    for row in rows {
        if row.binary_version.is_empty() {
            row.binary_version = version.clone();
        }
        if row.binary_built_at.is_empty() {
            row.binary_built_at = built_at.clone();
        }
    }
}

fn process_binary_identity() -> (String, String) {
    let full = xai_grok_version::full_version();
    let version = if full.contains(" (") && full.contains(')') {
        full.to_owned()
    } else {
        format!("{full} (dev)")
    };
    let built_at = option_env!("BINARY_BUILT_AT")
        .filter(|stamp| !stamp.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(rfc3339_utc_now);
    (version, built_at)
}

fn rfc3339_utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_735_689_600);
    rfc3339_utc_from_unix_secs(secs)
}

fn rfc3339_utc_from_unix_secs(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400) as u32;
    let hour = tod / 3_600;
    let min = (tod % 3_600) / 60;
    let sec = tod % 60;
    let (year, month, day) = civil_from_unix_epoch_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn civil_from_unix_epoch_days(days_since_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d)
}

/// Maps `send_look` errors the CLI prints without calling `look()`.
pub(crate) fn look_cli_error_code(err: &io::Error) -> Option<&'static str> {
    if err.kind() == io::ErrorKind::FileTooLarge && err.to_string().contains("look_too_large") {
        Some("look_too_large")
    } else {
        None
    }
}

fn run_look(session: Option<&str>, depth: u32) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = match session {
        Some(name) => resolve_unique_session(&xdg, &grok_home, name)?,
        None => {
            let rows = bus_sessions(&BusListContext {
                xdg_runtime_dir: &xdg,
                grok_home: &grok_home,
            })
            .context("bus sessions")?;
            match rows.as_slice() {
                [only] => only.id.clone(),
                [] => bail!("no live L1 session bus"),
                _ => bail!("pass a session id: grok-oss bus look <session>"),
            }
        }
    };
    let snap = match send_look(&xdg, &session_id) {
        Ok(snap) => snap,
        Err(err) => {
            if let Some(code) = look_cli_error_code(&err) {
                return print_err(code);
            }
            match look(LookRequest {
                xdg_runtime_dir: &xdg,
                grok_home: &grok_home,
                session_id: &session_id,
            }) {
                Ok(snap) => snap,
                Err(_) => {
                    return print_err("no_session");
                }
            }
        }
    };
    print_ok_fields("look", look_reply_fields(&session_id, &snap), depth)
}

fn look_request<'a>(xdg: &'a Path, grok_home: &'a Path, session_id: &'a str) -> LookRequest<'a> {
    LookRequest {
        xdg_runtime_dir: xdg,
        grok_home,
        session_id,
    }
}

fn run_resolve(name: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, name)?;
    print_ok_fields("resolve", json!({ "id": session_id }), 0)
}

fn run_subagents(session: &str, depth: u32) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let snap = load_subagents_snapshot(&xdg, &grok_home, &session_id);
    print_ok_fields(
        "subagents",
        json!({
            "session_id": session_id,
            "descendants": snap.descendants.iter().map(descendant_value).collect::<Vec<_>>(),
            "bg_commands": snap.bg_commands.iter().map(bg_command_value).collect::<Vec<_>>(),
            "note": "nested L2 and L3 agents have no socket of their own",
        }),
        depth,
    )
}

fn load_subagents_snapshot(xdg: &Path, grok_home: &Path, session_id: &str) -> SubagentsSnapshot {
    let from_sub = subagents(look_request(xdg, grok_home, session_id)).ok();
    if let Some(snap) = &from_sub {
        if !snap.descendants.is_empty() || !snap.bg_commands.is_empty() {
            return snap.clone();
        }
    }
    match send_look(xdg, session_id)
        .ok()
        .or_else(|| look(look_request(xdg, grok_home, session_id)).ok())
    {
        Some(look) => SubagentsSnapshot {
            descendants: look.descendants,
            bg_commands: look.bg_commands,
        },
        None => from_sub.unwrap_or_default(),
    }
}

fn run_transcript(session: &str, since: Option<&str>, child: Option<&str>) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let since_turn_id = since.unwrap_or("");
    match transcript(TranscriptRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id: &session_id,
        since_turn_id,
        child,
    }) {
        Ok(slice) => {
            let turns: Vec<Value> = slice.turns.iter().map(transcript_turn_value).collect();
            print_ok_fields(
                "transcript",
                json!({
                    "n": turns.len(),
                    "turns": turns,
                }),
                0,
            )
        }
        Err(err) => print_err(err.code()),
    }
}

fn run_owns(session: &str, path: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let path_buf = PathBuf::from(path);
    let layer = owns(OwnsRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id: &session_id,
        path: &path_buf,
    })
    .map(owns_layer_name)
    .unwrap_or("L1");
    print_ok_fields(
        "owns",
        json!({
            "path": path,
            "layer": layer,
            "write_set": path,
        }),
        0,
    )
}

fn owns_layer_name(layer: xai_grok_shell::session_bus::listen::SessionLayer) -> &'static str {
    match layer {
        xai_grok_shell::session_bus::listen::SessionLayer::L1 => "L1",
        xai_grok_shell::session_bus::listen::SessionLayer::L2 => "L2",
        xai_grok_shell::session_bus::listen::SessionLayer::L3 => "L3",
    }
}

fn run_score(session: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let scored = score(look_request(&xdg, &grok_home, &session_id)).unwrap_or(0);
    print_ok_fields("score", json!({ "score": scored }), 0)
}

fn run_subscribe(
    session: &str,
    max_tokens_per_min: Option<u32>,
    since_seq: Option<u64>,
) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let _sub = subscribe(SubscribeRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id: &session_id,
        max_tokens_per_min,
        since_seq,
    });
    print_ok_fields("subscribe", json!({ "seq": since_seq.unwrap_or(0) }), 0)
}

fn run_events_since(session: &str, since_seq: &str) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let seq: u64 = since_seq.parse().unwrap_or(0);
    match events_since(EventsSinceRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        session_id: &session_id,
        since_seq: seq,
    }) {
        Ok(events) => {
            let rows: Vec<Value> = events
                .into_iter()
                .map(|event| json!({ "seq": event.seq, "type": event.kind }))
                .collect();
            print_ok_fields(
                "events_since",
                json!({
                    "seq": seq,
                    "n": rows.len(),
                    "events": rows,
                }),
                0,
            )
        }
        Err(EventsSinceError::NoSession { .. }) => print_err("no_session"),
    }
}

fn run_tool_permission(session: &str, client: &str, is_approve: bool) -> Result<()> {
    let (xdg, grok_home) = runtime_paths()?;
    let session_id = resolve_unique_session(&xdg, &grok_home, session)?;
    let method = if is_approve { "approve" } else { "deny" };
    let origin_id = unique_origin(method);
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| grok_home.join("state"));
    let _ = std::fs::create_dir_all(&state_home);
    let request = ActRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
        xdg_state_home: &state_home,
        origin_id: &origin_id,
        text: method,
        target_layer: xai_grok_shell::session_bus::listen::SessionLayer::L1,
        client,
        session_id: &session_id,
    };
    let result = if is_approve {
        approve(request)
    } else {
        deny(request)
    };
    match result {
        Ok(_) => print_ok_fields(method, json!({}), 0),
        Err(err) => print_err(err.code()),
    }
}

fn run_mcp_serve_bus() -> Result<()> {
    let (xdg, grok_home) = runtime_paths().unwrap_or_else(|_| {
        (
            std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp")),
            xai_grok_config::grok_home(),
        )
    });
    let _serve = start_stdio(McpServeRequest {
        xdg_runtime_dir: &xdg,
        grok_home: &grok_home,
    });
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut line = String::new();
    while input.read_line(&mut line)? != 0 {
        line.clear();
    }
    Ok(())
}

fn wait_for_session_row<F>(
    xdg: &Path,
    grok_home: &Path,
    session_id: &str,
    pred: F,
    timeout: Duration,
) -> Option<BusSessionRow>
where
    F: Fn(&BusSessionRow) -> bool,
{
    let start = Instant::now();
    loop {
        if let Ok(rows) = bus_sessions(&BusListContext {
            xdg_runtime_dir: xdg,
            grok_home,
        }) {
            if let Some(row) = rows
                .into_iter()
                .find(|row| row.id == session_id && pred(row))
            {
                return Some(row);
            }
        }
        if start.elapsed() >= timeout {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Fail the command when the live TUI row never matches. A timeout must not
/// print success TOON.
fn wait_for_session_row_or_fail<F>(
    xdg: &Path,
    grok_home: &Path,
    session_id: &str,
    pred: F,
    timeout: Duration,
) -> Result<()>
where
    F: Fn(&BusSessionRow) -> bool,
{
    if wait_for_session_row(xdg, grok_home, session_id, pred, timeout).is_none() {
        return print_err("timeout");
    }
    Ok(())
}

fn send_kind_frame(xdg: &Path, session_id: &str, kind: &str) -> Result<()> {
    use std::os::unix::net::UnixStream;
    let path = xai_grok_shell::session_bus::listen::socket_path(xdg, session_id);
    let mut stream =
        UnixStream::connect(&path).with_context(|| format!("connect session bus {session_id}"))?;
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let payload = format!("v: 1\nkind: {kind}\n");
    let mut framed = (payload.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(payload.as_bytes());
    stream.write_all(&framed)?;
    stream.flush()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut buf = Vec::new();
    let _ = std::io::Read::read_to_end(&mut stream, &mut buf);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::{
        MAX_MESSAGE_BYTES, emit_plan_body, encode_act_frame, print_ok, print_ok_fields,
        print_reply, run, run_act, run_args, run_command, wait_for_session_row_or_fail,
        write_bus_stdout,
    };
    use crate::app::cli::{BusArgs, BusCommand, Command, PagerArgs};
    use crate::test_util::EnvVarGuard;
    use clap::Parser;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;
    use xai_grok_shell::session_bus::events::{RaiseEventRequest, raise_event};
    use xai_grok_shell::session_bus::listen::{
        AcceptedBus, BindRequest, SessionLayer, SessionListener, SessionLookState, TurnSummary,
        bind_session_socket, grok_oss_dir,
    };
    use xai_grok_shell::session_bus::look_contract::{
        BgCommandRow, DescendantRow, SubagentsSnapshot, normalize_look_state,
    };
    use xai_grok_shell::session_bus::methods::{BusListContext, bus_sessions};

    const CLIENT: &str = "e2e";
    const OTHER_CLIENT: &str = "other-client";
    const ENV_CLIENT: &str = "env-bus-client";
    const DUP_TITLE: &str = "Operator session";
    const RUNNING_VERSION: &str = "1.0.44 (c37ac0b8dead)";
    const RUNNING_BUILT_AT: &str = "2026-12-09T12:00:00Z";
    const INSTALLED_VERSION: &str = "1.0.45 (5e2ca35cbeef)";
    const OTHER_VERSION: &str = "1.0.45 (5e2ca35cbeef)";
    const _OTHER_BUILT_AT: &str = "2026-12-10T18:00:00Z";
    // No L2/L3 substring: layer_token_from_name cannot guess the layer from these ids.
    const NESTED_L2_ID: &str = "01nestedchildaaaa0000000001";
    const NESTED_L3_ID: &str = "01nestedchildbbbb0000000002";

    fn chmod_0700(path: &Path) {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
    }

    /// Bind temp is `$XDG_RUNTIME_DIR/grok-oss/{id}.sock.{pid}.tmp`.
    /// Linux `sockaddr_un.sun_path` is 108 bytes. Pin under `/tmp` with prefix `e`.
    fn short_temp(expect: &'static str) -> TempDir {
        tempfile::Builder::new()
            .prefix("e")
            .tempdir_in("/tmp")
            .expect(expect)
    }

    fn unique_session_id(tag: &str) -> String {
        static N: AtomicU32 = AtomicU32::new(0);
        // `as_nanos()` was 19 digits and overflowed sun_path. Truncated tag + hex tick.
        format!("e{:.6}-{:x}", tag, N.fetch_add(1, Ordering::Relaxed))
    }

    fn l1_bind<'a>(xdg: &'a Path, session_id: &'a str) -> BindRequest<'a> {
        BindRequest {
            xdg_runtime_dir: xdg,
            session_id,
            layer: SessionLayer::L1,
        }
    }

    fn prepare_runtime(xdg: &Path, grok_home: &Path) {
        let dir = grok_oss_dir(xdg);
        fs::create_dir_all(&dir).expect("mkdir grok-oss");
        chmod_0700(&dir);
        fs::write(grok_home.join("config.toml"), "[bus]\nallow_act = true\n")
            .expect("write config.toml");
    }

    fn list_sessions<'a>(xdg: &'a Path, grok_home: &'a Path) -> BusListContext<'a> {
        BusListContext {
            xdg_runtime_dir: xdg,
            grok_home,
        }
    }

    fn looks_like_version_with_commit(stamp: &str) -> bool {
        let Some((version, rest)) = stamp.split_once(" (") else {
            return false;
        };
        !version.is_empty() && rest.contains(')')
    }

    fn looks_like_rfc3339(stamp: &str) -> bool {
        let bytes = stamp.as_bytes();
        bytes.len() >= 20
            && bytes.first() == Some(&b'2')
            && bytes.get(4) == Some(&b'-')
            && bytes.get(7) == Some(&b'-')
            && bytes.get(10) == Some(&b'T')
            && (stamp.contains('Z') || stamp.contains('+') || stamp.rfind('-').unwrap_or(0) > 10)
    }

    fn row_armed(xdg: &Path, grok_home: &Path, session_id: &str) -> bool {
        bus_sessions(&list_sessions(xdg, grok_home))
            .expect("bus sessions")
            .iter()
            .find(|row| row.id == session_id)
            .expect("session row")
            .act_armed
    }

    fn write_bus_config(grok_home: &Path, body: &str) {
        fs::write(grok_home.join("config.toml"), body).expect("write config.toml");
    }

    fn output_records_client(output: &str, client: &str) -> bool {
        let colon_space = format!("connected_client: {client}");
        let colon = format!("connected_client:{client}");
        let equals = format!("connected_client={client}");
        output.contains(&colon_space) || output.contains(&colon) || output.contains(&equals)
    }

    fn capture_stdout(f: impl FnOnce() -> anyhow::Result<()>) -> (anyhow::Result<()>, String) {
        use std::io::{Read, Seek, SeekFrom, Write};
        use std::os::unix::io::AsRawFd;
        let mut tmp = tempfile::tempfile().expect("stdout capture file");
        let stdout = std::io::stdout();
        let mut handle = stdout.lock();
        let _ = handle.flush();
        let stdout_fd = handle.as_raw_fd();
        let saved = unsafe { libc::dup(stdout_fd) };
        assert!(saved >= 0, "dup stdout");
        let rc = unsafe { libc::dup2(tmp.as_raw_fd(), stdout_fd) };
        assert!(rc >= 0, "dup2 capture file onto stdout");
        drop(handle);
        let result = f();
        let stdout = std::io::stdout();
        let mut handle = stdout.lock();
        let _ = handle.flush();
        let rc = unsafe { libc::dup2(saved, stdout_fd) };
        assert!(rc >= 0, "restore stdout");
        unsafe {
            libc::close(saved);
        }
        drop(handle);
        tmp.seek(SeekFrom::Start(0)).expect("rewind capture");
        let mut buf = String::new();
        tmp.read_to_string(&mut buf).expect("read capture");
        (result, buf)
    }

    fn run_with_closed_stdout(
        f: impl FnOnce() -> anyhow::Result<()>,
    ) -> (anyhow::Result<()>, String, bool) {
        use std::io::{Read, Seek, SeekFrom, Write};
        use std::os::unix::io::AsRawFd;
        use std::panic::{AssertUnwindSafe, catch_unwind};

        let (pipe_read, pipe_write) = std::io::pipe().expect("closed stdout pipe");
        drop(pipe_read);
        let mut stderr_tmp = tempfile::tempfile().expect("stderr capture file");

        let stdout = std::io::stdout();
        let mut stdout_handle = stdout.lock();
        let _ = stdout_handle.flush();
        let stdout_fd = stdout_handle.as_raw_fd();
        let saved_stdout = unsafe { libc::dup(stdout_fd) };
        assert!(saved_stdout >= 0, "dup stdout");
        let rc = unsafe { libc::dup2(pipe_write.as_raw_fd(), stdout_fd) };
        assert!(rc >= 0, "dup2 closed pipe onto stdout");
        drop(stdout_handle);

        let stderr = std::io::stderr();
        let mut stderr_handle = stderr.lock();
        let _ = stderr_handle.flush();
        let stderr_fd = stderr_handle.as_raw_fd();
        let saved_stderr = unsafe { libc::dup(stderr_fd) };
        assert!(saved_stderr >= 0, "dup stderr");
        let rc = unsafe { libc::dup2(stderr_tmp.as_raw_fd(), stderr_fd) };
        assert!(rc >= 0, "dup2 capture file onto stderr");
        drop(stderr_handle);

        let panicked_result = catch_unwind(AssertUnwindSafe(f));

        let stdout = std::io::stdout();
        let mut stdout_handle = stdout.lock();
        let _ = stdout_handle.flush();
        let rc = unsafe { libc::dup2(saved_stdout, stdout_fd) };
        assert!(rc >= 0, "restore stdout");
        unsafe {
            libc::close(saved_stdout);
        }
        drop(stdout_handle);

        let stderr = std::io::stderr();
        let mut stderr_handle = stderr.lock();
        let _ = stderr_handle.flush();
        let rc = unsafe { libc::dup2(saved_stderr, stderr_fd) };
        assert!(rc >= 0, "restore stderr");
        unsafe {
            libc::close(saved_stderr);
        }
        drop(stderr_handle);
        drop(pipe_write);

        stderr_tmp.seek(SeekFrom::Start(0)).expect("rewind stderr");
        let mut stderr_buf = String::new();
        stderr_tmp
            .read_to_string(&mut stderr_buf)
            .expect("read stderr");

        match panicked_result {
            Ok(result) => (result, stderr_buf, false),
            Err(_) => (
                Err(anyhow::anyhow!("bus stdout write panicked")),
                stderr_buf,
                true,
            ),
        }
    }

    fn assert_closed_stdout_is_clean(result: anyhow::Result<()>, stderr: &str, panicked: bool) {
        assert!(!panicked, "closed pipe must not panic; stderr {stderr:?}");
        assert!(
            result.is_ok(),
            "closed pipe is exit 0, got {result:?}; stderr {stderr:?}"
        );
        assert!(
            !stderr.to_ascii_lowercase().contains("broken pipe"),
            "stderr must not mention broken pipe, got {stderr:?}"
        );
    }

    fn write_bus_stdout_to_closed_pipe(bytes: &[u8]) -> anyhow::Result<()> {
        let (reader, mut writer) = std::io::pipe().expect("pipe");
        drop(reader);
        write_bus_stdout(&mut writer, bytes).map(|_| ())
    }

    fn nested_snapshot(l1_id: &str) -> SubagentsSnapshot {
        SubagentsSnapshot {
            descendants: vec![
                DescendantRow {
                    id: NESTED_L2_ID.to_owned(),
                    layer: "L2".to_owned(),
                    parent: l1_id.to_owned(),
                    state: "tool_running".to_owned(),
                    tool: "bash".to_owned(),
                    elapsed_secs: 570,
                    last_line: String::new(),
                    secs_since_tool_call: None,
                    state_secs: 0,
                },
                DescendantRow {
                    id: NESTED_L3_ID.to_owned(),
                    layer: "L3".to_owned(),
                    parent: NESTED_L2_ID.to_owned(),
                    state: "thinking".to_owned(),
                    tool: String::new(),
                    elapsed_secs: 3,
                    last_line: String::new(),
                    secs_since_tool_call: None,
                    state_secs: 0,
                },
            ],
            bg_commands: vec![
                BgCommandRow {
                    owner: l1_id.to_owned(),
                    command: "sleep 90".to_owned(),
                    elapsed_secs: 8,
                },
                BgCommandRow {
                    owner: NESTED_L2_ID.to_owned(),
                    command: "cargo test".to_owned(),
                    elapsed_secs: 4,
                },
                BgCommandRow {
                    owner: NESTED_L3_ID.to_owned(),
                    command: "npm install".to_owned(),
                    elapsed_secs: 2,
                },
            ],
        }
    }

    fn children_running_look(l1_id: &str) -> SessionLookState {
        let snap = nested_snapshot(l1_id);
        SessionLookState {
            turns: vec![TurnSummary {
                id: "t1".into(),
                summary: "one turn".into(),
                started_at: None,
            }],
            goal: Some("goal-token".into()),
            plan: Some("plan-token".into()),
            pending_approval: Some("approval-token".into()),
            state: "children_running".into(),
            descendants: snap.descendants,
            bg_commands: snap.bg_commands,
            ..SessionLookState::default()
        }
    }

    fn run_bus_argv(argv: &[&str]) -> (anyhow::Result<()>, String) {
        let args = match PagerArgs::try_parse_from(argv)
            .unwrap_or_else(|err| panic!("expected clap parse of {argv:?}, got {err}"))
            .command
        {
            Some(Command::Bus(args)) => args,
            other => panic!("expected bus command, got {other:?}"),
        };
        capture_stdout(|| run(&args))
    }

    fn look_state_line(stdout: &str) -> &str {
        stdout
            .lines()
            .find(|line| line.starts_with("state:"))
            .unwrap_or("")
    }

    fn line_has_cells(stdout: &str, cells: &[&str]) -> bool {
        stdout
            .lines()
            .any(|line| cells.iter().all(|cell| line.contains(cell)))
    }

    fn toon_empty_cell(cell: &str) -> bool {
        let trimmed = cell.trim();
        trimmed.is_empty() || trimmed == "\"\""
    }

    struct NestedLookLive {
        _xdg: TempDir,
        grok_home: TempDir,
        _listener: SessionListener,
        session_id: String,
        _xdg_env: EnvVarGuard,
        _home_env: EnvVarGuard,
    }

    fn start_nested_look(tag: &str) -> NestedLookLive {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id(tag);
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_look_state(children_running_look(&session_id));
        let xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        NestedLookLive {
            grok_home,
            _xdg: xdg,
            _listener: listener,
            session_id,
            _xdg_env: xdg_env,
            _home_env: home_env,
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn wait_for_session_row_or_fail_times_out_with_error_toon() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("wait-timeout");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let (result, stdout) = capture_stdout(|| {
            wait_for_session_row_or_fail(
                xdg.path(),
                grok_home.path(),
                &session_id,
                |_| false,
                Duration::from_millis(80),
            )
        });
        assert!(
            result.is_err(),
            "a TUI row that never matches must fail the command"
        );
        assert!(
            stdout.contains("error: timeout"),
            "timeout must print error TOON, got {stdout:?}"
        );
        assert!(
            stdout.contains("v: 1"),
            "error TOON must include v: 1, got {stdout:?}"
        );
    }

    #[test]
    fn bus_sessions_reports_id_binary_version_and_built_at() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("stamp");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let rows =
            bus_sessions(&list_sessions(xdg.path(), grok_home.path())).expect("bus sessions");
        let row = rows
            .iter()
            .find(|row| row.id == session_id)
            .expect("bound session row");
        assert_eq!(row.id, session_id, "each bus sessions entry adds id");
        assert!(
            looks_like_version_with_commit(&row.binary_version),
            "binary_version is crate version plus git short hash, baked at build (VERSION_WITH_COMMIT), got {:?}",
            row.binary_version
        );
        assert!(
            looks_like_rfc3339(&row.binary_built_at),
            "binary_built_at is RFC 3339, baked at build, got {:?}",
            row.binary_built_at
        );
    }

    #[test]
    fn bus_sessions_reports_running_binary_not_installed_binary() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("running");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_binary_identity(RUNNING_VERSION, RUNNING_BUILT_AT);
        let rows =
            bus_sessions(&list_sessions(xdg.path(), grok_home.path())).expect("bus sessions");
        let row = rows
            .iter()
            .find(|row| row.id == session_id)
            .expect("bound session row");
        assert_eq!(
            row.binary_version, RUNNING_VERSION,
            "sessions reports the binary this process is running"
        );
        assert_eq!(
            row.binary_built_at, RUNNING_BUILT_AT,
            "sessions reports the running process binary_built_at"
        );
        assert_ne!(
            row.binary_version, INSTALLED_VERSION,
            "sessions must not report a newer installed binary"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_sessions_stdout_is_toon_v1() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("sessions-toon");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_title(DUP_TITLE);
        listener.set_binary_identity(RUNNING_VERSION, RUNNING_BUILT_AT);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let (result, stdout) = capture_stdout(|| run_command(&BusCommand::Sessions));
        result.expect("bus sessions");
        assert!(
            stdout.contains("v: 1"),
            "bus sessions stdout is TOON v: 1, got {stdout:?}"
        );
        assert!(
            stdout.contains("sessions[1]{id,title,act_armed,binary_version,binary_built_at}:"),
            "bus sessions stdout is the sessions table, got {stdout:?}"
        );
        assert!(
            stdout.contains(&session_id),
            "bus sessions stdout includes the live session id, got {stdout:?}"
        );
        assert!(
            stdout.contains(RUNNING_VERSION) && stdout.contains(RUNNING_BUILT_AT),
            "bus sessions stdout includes the running binary identity, got {stdout:?}"
        );
        assert!(
            !stdout.contains("title="),
            "bus sessions stdout is not the leftover key=value lines, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_by_session_id_arms_that_session() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("connect-id");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run_command(&BusCommand::Connect {
            name: session_id.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect("bus connect by session id");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "an exact id match arms that session"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_by_id_ignores_duplicate_titles() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let id_a = unique_session_id("dup-a");
        let id_b = unique_session_id("dup-b");
        let mut first = bind_session_socket(l1_bind(xdg.path(), &id_a)).expect("bind first");
        let mut second = bind_session_socket(l1_bind(xdg.path(), &id_b)).expect("bind second");
        first.set_title(DUP_TITLE);
        second.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run_command(&BusCommand::Connect {
            name: id_a.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect("exact id match always wins and is never ambiguous");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &id_a),
            "connect by id arms the named session"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_b),
            "the same-titled other session stays unarmed"
        );
        drop(first);
        drop(second);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_by_generated_title_from_summary_json() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("generated-title");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let cwd = "/tmp/e2e-probe-cwd";
        let summary_dir =
            xai_grok_config::sessions_cwd_dir_in(grok_home.path(), cwd).join(&session_id);
        fs::create_dir_all(&summary_dir).expect("mkdir session dir");
        fs::write(
            summary_dir.join("summary.json"),
            r#"{"generated_title":"E2E Probe","title_is_manual":true,"session_summary":""}"#,
        )
        .expect("write summary.json");
        let registry = serde_json::json!([{
            "session_id": session_id,
            "pid": std::process::id(),
            "cwd": cwd,
            "opened_at": "2026-01-01T00:00:00Z"
        }]);
        fs::write(
            grok_home.path().join("active_sessions.json"),
            serde_json::to_vec(&registry).expect("registry json"),
        )
        .expect("write registry");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run_command(&BusCommand::Connect {
            name: "E2E Probe".to_owned(),
            client: Some(CLIENT.to_owned()),
        })
        .expect("connect by generated_title from summary.json without live_meta title");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "connect by generated_title arms the live socket session"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_disconnect_by_session_id() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("disconnect-id");
        let mut listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        listener.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run_command(&BusCommand::Connect {
            name: session_id.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect("bus connect by session id");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "connect arms before disconnect"
        );
        run_command(&BusCommand::Disconnect {
            name: session_id.clone(),
            client: None,
        })
        .expect("bus disconnect by session id");
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "disconnect by session id disarms that session"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_ambiguous_name_error_lists_binary_per_match() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let id_a = unique_session_id("amb-a");
        let id_b = unique_session_id("amb-b");
        let mut first = bind_session_socket(l1_bind(xdg.path(), &id_a)).expect("bind first");
        let mut second = bind_session_socket(l1_bind(xdg.path(), &id_b)).expect("bind second");
        first.set_title(DUP_TITLE);
        second.set_title(DUP_TITLE);
        first.set_binary_identity(RUNNING_VERSION, RUNNING_BUILT_AT);
        second.set_binary_identity(OTHER_VERSION, RUNNING_BUILT_AT);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let err = run_command(&BusCommand::Connect {
            name: DUP_TITLE.to_owned(),
            client: Some(CLIENT.to_owned()),
        })
        .expect_err("an ambiguous title errors and arms nothing");
        let text = err.to_string();
        assert!(
            text.contains(&id_a),
            "ambiguous error lists first match id, got {text}"
        );
        assert!(
            text.contains(&id_b),
            "ambiguous error lists second match id, got {text}"
        );
        assert!(
            text.contains(RUNNING_VERSION),
            "ambiguous error lists first match binary_version, got {text}"
        );
        assert!(
            text.contains(OTHER_VERSION),
            "ambiguous error lists second match binary_version, got {text}"
        );
        assert!(
            text.contains(RUNNING_BUILT_AT),
            "ambiguous error lists first match binary_built_at, got {text}"
        );
        assert!(
            text.matches(RUNNING_BUILT_AT).count() >= 2,
            "same compile-time built_at lists both matches, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_a),
            "ambiguous title arms nothing on the first match"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_b),
            "ambiguous title arms nothing on the second match"
        );
        drop(first);
        drop(second);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_requires_allow_act() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        write_bus_config(grok_home.path(), "[bus]\nallow_act = false\n");
        let session_id = unique_session_id("allow-act");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let err = run_command(&BusCommand::Connect {
            name: session_id.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect_err("bus connect is refused when allow_act is false");
        let text = err.to_string();
        assert!(
            text.contains("allow_act") || text.contains("act_disabled"),
            "connect is refused when allow_act is false, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "refused connect arms nothing when allow_act is false"
        );
        write_bus_config(grok_home.path(), "");
        let err = run_command(&BusCommand::Connect {
            name: session_id.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect_err("bus connect is refused when allow_act is missing");
        let text = err.to_string();
        assert!(
            text.contains("allow_act") || text.contains("act_disabled"),
            "connect is refused when allow_act is missing, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "refused connect arms nothing when allow_act is missing"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_arms_and_records_client() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("record-client");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let (result, connect_out) = capture_stdout(|| {
            run_command(&BusCommand::Connect {
                name: session_id.clone(),
                client: Some(CLIENT.to_owned()),
            })
        });
        result.expect("bus connect with --client");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "allow_act true connect arms that session"
        );
        let (sessions_result, sessions_out) = capture_stdout(|| run_command(&BusCommand::Sessions));
        sessions_result.expect("bus sessions");
        assert!(
            output_records_client(&connect_out, CLIENT)
                || output_records_client(&sessions_out, CLIENT),
            "connect records the client, connect stdout {connect_out:?}, sessions stdout {sessions_out:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_disconnect_always_allowed() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("disc-allow");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run_command(&BusCommand::Connect {
            name: session_id.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect("bus connect before disconnect");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "connect arms before allow_act is turned off"
        );
        write_bus_config(grok_home.path(), "[bus]\nallow_act = false\n");
        run_command(&BusCommand::Disconnect {
            name: session_id.clone(),
            client: None,
        })
        .expect("disconnect is always allowed");
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &session_id),
            "disconnect disarms even when allow_act is false"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_connect_without_client_flag_uses_GROK_BUS_CLIENT() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("env-client");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "connect", session_id.as_str()])
            .expect("missing --client falls back to GROK_BUS_CLIENT");
        let command = match parsed.command {
            Some(Command::Bus(boxed_bus)) => {
                let BusArgs { command, .. } = *boxed_bus;
                command
            }
            other => panic!("expected bus connect, got {other:?}"),
        };
        let (name, client) = match command {
            BusCommand::Connect { name, client } => (name, client),
            other => panic!("expected Connect after parse without --client, got {other:?}"),
        };
        assert_eq!(
            client.as_deref(),
            None,
            "clap connect without --client does not bind GROK_BUS_CLIENT"
        );
        let (result, connect_out) =
            capture_stdout(|| run_command(&BusCommand::Connect { name, client }));
        result.expect("bus connect from GROK_BUS_CLIENT");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "env-client connect arms that session"
        );
        let (sessions_result, sessions_out) = capture_stdout(|| run_command(&BusCommand::Sessions));
        sessions_result.expect("bus sessions");
        assert!(
            output_records_client(&connect_out, ENV_CLIENT)
                || output_records_client(&sessions_out, ENV_CLIENT),
            "GROK_BUS_CLIENT is the recorded client, connect stdout {connect_out:?}, sessions stdout {sessions_out:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_connect_cli_accepts_omitted_client_and_resolves_display_name() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        fs::write(
            grok_home.path().join("bus_client.json"),
            r#"{"client_id":"fixture-bot","display_name":"Fixture Bot"}"#,
        )
        .expect("write identity json");
        let session_id = unique_session_id("omit-client");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let _client_env = EnvVarGuard::unset("GROK_BUS_CLIENT");
        let _bot_env = EnvVarGuard::unset("GROK_BOT_NAME");
        let _file_env = EnvVarGuard::unset("GROK_BUS_CLIENT_FILE");
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "connect", session_id.as_str()])
            .expect("connect without --client parses");
        let command = match parsed.command {
            Some(Command::Bus(boxed_bus)) => {
                let BusArgs { command, .. } = *boxed_bus;
                command
            }
            other => panic!("expected bus connect, got {other:?}"),
        };
        let (name, client) = match command {
            BusCommand::Connect { name, client } => (name, client),
            other => panic!("expected Connect after parse without --client, got {other:?}"),
        };
        assert_eq!(name, session_id);
        assert_eq!(
            client.as_deref(),
            None,
            "omitted --client stays None after parse"
        );
        let (result, connect_out) =
            capture_stdout(|| run_command(&BusCommand::Connect { name, client: None }));
        result.expect("connect without --client resolves identity");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "omitted --client connect still connects the session"
        );
        let (sessions_result, sessions_out) = capture_stdout(|| run_command(&BusCommand::Sessions));
        sessions_result.expect("bus sessions");
        assert!(
            output_records_client(&connect_out, "Fixture Bot")
                || output_records_client(&sessions_out, "Fixture Bot"),
            "connected_client is the identity display name, connect stdout {connect_out:?}, sessions stdout {sessions_out:?}"
        );
    }

    fn bus_command(parsed: PagerArgs) -> BusCommand {
        match parsed.command {
            Some(Command::Bus(boxed_bus)) => {
                let BusArgs { command, .. } = *boxed_bus;
                command
            }
            other => panic!("expected bus command, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_type_without_client_flag_uses_GROK_BUS_CLIENT() {
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "type", "sess", "E2EBUSMARKER"])
            .expect("missing --client falls back to GROK_BUS_CLIENT");
        match bus_command(parsed) {
            BusCommand::Type {
                session,
                text,
                client,
                ..
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["E2EBUSMARKER"]);
                assert_eq!(
                    client, ENV_CLIENT,
                    "clap type without --client reads GROK_BUS_CLIENT"
                );
            }
            other => panic!("expected Type after parse without --client, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_type_accepts_client_flag_after_text() {
        let _client_env = EnvVarGuard::unset("GROK_BUS_CLIENT");
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "type",
            "sess",
            "E2EBUSMARKER",
            "--client",
            "e2e",
        ])
        .expect("type with --client after text parses");
        match bus_command(parsed) {
            BusCommand::Type {
                session,
                text,
                client,
                ..
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["E2EBUSMARKER"]);
                assert_eq!(
                    client, "e2e",
                    "--client after text is the flag, not typed text"
                );
            }
            other => panic!("expected Type with --client after text, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_expect_matches_e2e_argv_without_client() {
        let _client_env = EnvVarGuard::unset("GROK_BUS_CLIENT");
        let parsed =
            PagerArgs::try_parse_from(["grok-oss", "bus", "expect", "E2E Probe", "MOCKRESPONSE"])
                .expect("e2e bus expect argv parses without --client");
        match bus_command(parsed) {
            BusCommand::Expect {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "E2E Probe");
                assert_eq!(text, vec!["MOCKRESPONSE"]);
                assert_eq!(client, None, "e2e expect does not pass --client");
            }
            other => panic!("expected Expect matching e2e argv, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_expect_without_client_flag_uses_GROK_BUS_CLIENT() {
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "expect", "sess", "MOCKRESPONSE"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Expect {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["MOCKRESPONSE"]);
                assert_eq!(
                    client.as_deref(),
                    Some(ENV_CLIENT),
                    "--client is optional when GROK_BUS_CLIENT is set"
                );
            }
            other => panic!("expected Expect after parse without --client, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_expect_accepts_client_flag_after_text() {
        let _client_env = EnvVarGuard::unset("GROK_BUS_CLIENT");
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "expect",
            "sess",
            "MOCKRESPONSE",
            "--client",
            "e2e",
        ])
        .expect("expect with --client after text parses");
        match bus_command(parsed) {
            BusCommand::Expect {
                session,
                text,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(text, vec!["MOCKRESPONSE"]);
                assert_eq!(
                    client.as_deref(),
                    Some("e2e"),
                    "--client after text is the flag, not a needle"
                );
            }
            other => panic!("expected Expect with --client after text, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_expect_sends_length_prefixed_toon_on_the_live_session_socket() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("expect-socket");
        let listener = bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let handle = std::thread::spawn(move || {
            let start = Instant::now();
            let mut got_expect = false;
            while start.elapsed() < Duration::from_secs(5) {
                match listener.try_accept_bus() {
                    Some(AcceptedBus::Connect { .. }) => {}
                    Some(AcceptedBus::Act(pending)) => {
                        let _ = pending.reply_error("not_armed");
                    }
                    Some(AcceptedBus::Expect(pending)) => {
                        let match_ok = pending.needles() == ["MOCKRESPONSE".to_owned()].as_slice();
                        if match_ok {
                            pending.reply_ok().expect("expect.ok");
                        } else {
                            pending.reply_error("expect_miss").expect("expect_miss");
                        }
                        got_expect = true;
                        break;
                    }
                    Some(AcceptedBus::Screen(pending)) => {
                        let _ = pending.reply_error("subagent_screen_unsupported");
                    }
                    Some(AcceptedBus::Read) => {}
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            got_expect
        });
        run_command(&BusCommand::Connect {
            name: session_id.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect("connect before expect");
        let (result, out) = capture_stdout(|| {
            run_command(&BusCommand::Expect {
                session: session_id.clone(),
                text: vec!["MOCKRESPONSE".to_owned()],
                client: None,
            })
        });
        result.expect("bus expect after connect");
        assert!(
            out.contains("v: 1"),
            "expect success prints TOON, got {out:?}"
        );
        assert!(
            handle.join().expect("acceptor"),
            "live listener accepted length-prefixed expect after connect"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    #[allow(non_snake_case)]
    fn grok_oss_bus_key_scroll_touch_without_client_flag_use_GROK_BUS_CLIENT() {
        let _client_env = EnvVarGuard::set("GROK_BUS_CLIENT", ENV_CLIENT);
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "key", "sess", "Tab"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Key {
                session,
                key,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(key, "Tab");
                assert_eq!(client, ENV_CLIENT);
            }
            other => panic!("expected Key after parse without --client, got {other:?}"),
        }
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "scroll", "sess", "-200"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Scroll {
                session,
                lines,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(lines, -200);
                assert_eq!(client, ENV_CLIENT);
            }
            other => panic!("expected Scroll after parse without --client, got {other:?}"),
        }
        match bus_command(
            PagerArgs::try_parse_from(["grok-oss", "bus", "touch", "sess", "comment"])
                .expect("missing --client falls back to GROK_BUS_CLIENT"),
        ) {
            BusCommand::Touch {
                session,
                label,
                client,
            } => {
                assert_eq!(session, "sess");
                assert_eq!(label, "comment");
                assert_eq!(client, ENV_CLIENT);
            }
            other => panic!("expected Touch after parse without --client, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_act_from_other_client_is_refused_with_not_armed() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("other-act");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        run_command(&BusCommand::Connect {
            name: session_id.clone(),
            client: Some(CLIENT.to_owned()),
        })
        .expect("bus connect arms client e2e");
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "session A is armed for client X before the other client acts"
        );
        let err = run_act(&session_id, OTHER_CLIENT)
            .expect_err("an act whose client does not match the connected client is not_armed");
        let text = err.to_string();
        assert!(
            text.contains("not_armed"),
            "other-client act is not_armed, got {text}"
        );
        assert!(
            row_armed(xdg.path(), grok_home.path(), &session_id),
            "a refused other-client act does not disarm the connected client"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn grok_oss_bus_connect_ambiguous_name_errors_and_arms_nothing() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let id_a = unique_session_id("amb-orig-a");
        let id_b = unique_session_id("amb-orig-b");
        let mut first = bind_session_socket(l1_bind(xdg.path(), &id_a)).expect("bind first");
        let mut second = bind_session_socket(l1_bind(xdg.path(), &id_b)).expect("bind second");
        first.set_title(DUP_TITLE);
        second.set_title(DUP_TITLE);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let err = run_command(&BusCommand::Connect {
            name: DUP_TITLE.to_owned(),
            client: Some(CLIENT.to_owned()),
        })
        .expect_err("a title that matches more than one session errors");
        let text = err.to_string();
        assert!(
            text.contains("ambiguous"),
            "ambiguous title is error: ambiguous, got {text}"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_a),
            "ambiguous title arms nothing on the first match"
        );
        assert!(
            !row_armed(xdg.path(), grok_home.path(), &id_b),
            "ambiguous title arms nothing on the second match"
        );
        drop(first);
        drop(second);
    }

    #[test]
    fn grok_oss_bus_disconnect_accepts_client_flag() {
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "disconnect",
            "sess-1",
            "--client",
            "e2e",
        ])
        .expect("disconnect --client is a flag");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Disconnect { name, client },
                format: _,
                verbosity: _,
            }) => {
                assert_eq!(name, "sess-1");
                assert_eq!(client.as_deref(), Some("e2e"));
            }
            other => panic!("expected bus disconnect, got {other:?}"),
        }
    }

    #[test]
    fn grok_oss_bus_resolve_is_a_clap_verb() {
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "resolve", "sess-1"])
            .expect("bus resolve is a clap verb");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::Resolve { name },
                format: _,
                verbosity: _,
            }) => assert_eq!(name, "sess-1"),
            other => panic!("expected bus resolve, got {other:?}"),
        }
    }

    #[test]
    fn grok_oss_mcp_serve_bus_is_stdio_only() {
        use crate::app::cli::{McpServeArgs, McpServeCommand};
        let parsed = PagerArgs::try_parse_from(["grok-oss", "mcp-serve", "bus"])
            .expect("mcp-serve bus is a clap verb");
        match parsed.command {
            Some(Command::McpServe(args)) if matches!(args.command, McpServeCommand::Bus) => {}
            other => panic!("expected mcp-serve bus, got {other:?}"),
        }
    }

    #[test]
    fn grok_oss_bus_subscribe_accepts_client_flag() {
        let parsed = PagerArgs::try_parse_from([
            "grok-oss",
            "bus",
            "subscribe",
            "sess-1",
            "--client",
            "e2e",
        ])
        .expect("subscribe --client is a flag");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command:
                    BusCommand::Subscribe {
                        session, client, ..
                    },
                format: _,
                verbosity: _,
            }) => {
                assert_eq!(session, "sess-1");
                assert_eq!(client.as_deref(), Some("e2e"));
            }
            other => panic!("expected bus subscribe, got {other:?}"),
        }
    }

    #[test]
    fn grok_oss_bus_events_since_alias_is_a_clap_verb() {
        let parsed = PagerArgs::try_parse_from(["grok-oss", "bus", "events_since", "sess-1", "0"])
            .expect("bus events_since is a clap alias");
        match parsed.command.and_then(Command::into_bus_args) {
            Some(BusArgs {
                command: BusCommand::EventsSince { session, since_seq },
                format: _,
                verbosity: _,
            }) => {
                assert_eq!(session, "sess-1");
                assert_eq!(since_seq, "0");
            }
            other => panic!("expected bus events-since, got {other:?}"),
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_look_default_omits_descendants_table() {
        let live = start_nested_look("look-default");
        let (result, stdout) = run_bus_argv(&["grok-oss", "bus", "look", live.session_id.as_str()]);
        result.expect("bus look");
        assert!(
            !stdout.contains("descendants["),
            "default look must omit the descendants table, got {stdout:?}"
        );
        assert!(
            !stdout.contains("bg_commands["),
            "default look must omit the background command table, got {stdout:?}"
        );

        let (zero_result, zero_out) = run_bus_argv(&[
            "grok-oss",
            "bus",
            "look",
            live.session_id.as_str(),
            "--depth",
            "0",
        ]);
        zero_result.expect("bus look --depth 0");
        assert!(
            !zero_out.contains("descendants["),
            "look --depth 0 must omit the descendants table, got {zero_out:?}"
        );
        assert!(
            !zero_out.contains("bg_commands["),
            "look --depth 0 must omit the background command table, got {zero_out:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_look_without_depth_output_is_unchanged() {
        let live = start_nested_look("look-unchanged");
        let (result, stdout) = run_bus_argv(&["grok-oss", "bus", "look", live.session_id.as_str()]);
        result.expect("bus look");
        assert!(stdout.contains("v: 1"), "look keeps v: 1, got {stdout:?}");
        assert!(
            stdout.contains("ok: look"),
            "look keeps ok: look, got {stdout:?}"
        );
        assert!(
            stdout.contains("n: 1"),
            "look n is today's turn count, got {stdout:?}"
        );
        assert!(
            stdout.contains("goal: goal-token"),
            "look keeps goal, got {stdout:?}"
        );
        assert!(
            stdout.contains("plan: plan-token"),
            "look keeps plan, got {stdout:?}"
        );
        assert!(
            stdout.contains("pending_approval: approval-token"),
            "look keeps pending_approval, got {stdout:?}"
        );
        assert!(
            stdout.contains("turns[1]{id,summary}:"),
            "look keeps the turns table, got {stdout:?}"
        );
        assert_eq!(
            normalize_look_state("children_running"),
            "children_running",
            "normalize_look_state must not map children_running to idle"
        );
        assert_eq!(
            look_state_line(&stdout).trim(),
            "state: children_running",
            "look without --depth may print children_running, got {stdout:?}"
        );
        assert!(
            !stdout.contains("descendants["),
            "look without --depth must not print descendants, got {stdout:?}"
        );
        assert!(
            !stdout.contains("bg_commands["),
            "look without --depth must not print bg_commands, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_look_default_toon_matches_today() {
        let live = start_nested_look("look-default-toon");
        let args = BusArgs {
            format: super::OutputFormat::Toon,
            verbosity: super::Verbosity::Normal,
            command: BusCommand::Look {
                session: Some(live.session_id.clone()),
                depth: 0,
            },
        };
        let (result, stdout) = capture_stdout(|| run_args(&args));
        result.expect("bus look");
        let expected = concat!(
            "v: 1\n",
            "ok: look\n",
            "n: 1\n",
            "goal: goal-token\n",
            "plan: plan-token\n",
            "pending_approval: approval-token\n",
            "state: children_running\n",
            "state_secs: 0\n",
            "secs_since_tool_call: null\n",
            "pool_limits: null\n",
            "turns[1]{id,summary}:\n",
            "  t1,one turn\n",
        );
        assert_eq!(
            stdout.as_bytes(),
            expected.as_bytes(),
            "default look TOON must be byte-identical to today, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_look_subagents_transcript_sessions_cover_six_format_verbosity_pairs() {
        let live = start_nested_look("six-pairs");
        let session = live.session_id.clone();
        let formats = [super::OutputFormat::Toon, super::OutputFormat::Json];
        let verbosities = [
            super::Verbosity::Quiet,
            super::Verbosity::Normal,
            super::Verbosity::Full,
        ];
        let mut outputs: Vec<(&str, super::OutputFormat, super::Verbosity, String)> = Vec::new();
        for format in formats {
            for verbosity in verbosities {
                let commands = [
                    (
                        "look",
                        BusCommand::Look {
                            session: Some(session.clone()),
                            depth: 0,
                        },
                    ),
                    (
                        "subagents",
                        BusCommand::Subagents {
                            session: session.clone(),
                            depth: 2,
                        },
                    ),
                    (
                        "transcript",
                        BusCommand::Transcript {
                            session: session.clone(),
                            since: None,
                            child: None,
                        },
                    ),
                    ("sessions", BusCommand::Sessions),
                ];
                for (verb, command) in commands {
                    let (_result, stdout) = capture_stdout(|| {
                        run_args(&BusArgs {
                            format,
                            verbosity,
                            command,
                        })
                    });
                    assert!(
                        !stdout.is_empty(),
                        "{verb} {format}/{verbosity} must produce output, got {stdout:?}"
                    );
                    outputs.push((verb, format, verbosity, stdout));
                }
            }
        }
        fn stdout_for<'a>(
            rows: &'a [(&str, super::OutputFormat, super::Verbosity, String)],
            verb: &str,
            format: super::OutputFormat,
            verbosity: super::Verbosity,
        ) -> &'a str {
            rows.iter()
                .find(|(v, f, vb, _)| *v == verb && *f == format && *vb == verbosity)
                .map(|(_, _, _, s)| s.as_str())
                .expect("six-pair run")
        }
        for verb in ["look", "subagents", "transcript", "sessions"] {
            let toon_quiet = stdout_for(
                &outputs,
                verb,
                super::OutputFormat::Toon,
                super::Verbosity::Quiet,
            );
            let toon_full = stdout_for(
                &outputs,
                verb,
                super::OutputFormat::Toon,
                super::Verbosity::Full,
            );
            let json_quiet = stdout_for(
                &outputs,
                verb,
                super::OutputFormat::Json,
                super::Verbosity::Quiet,
            );
            let json_full = stdout_for(
                &outputs,
                verb,
                super::OutputFormat::Json,
                super::Verbosity::Full,
            );
            assert_ne!(
                toon_quiet, json_quiet,
                "{verb}: renderer json vs toon must differ (quiet), toon={toon_quiet:?} json={json_quiet:?}"
            );
            assert_ne!(
                toon_full, json_full,
                "{verb}: renderer json vs toon must differ (full), toon={toon_full:?} json={json_full:?}"
            );
            // Error-only transcript (no live turns) uses render_error; verbosity does not change it.
            let error_only = toon_quiet.contains("error:") || json_quiet.contains("\"error\"");
            if !error_only {
                assert_ne!(
                    toon_quiet, toon_full,
                    "{verb}: renderer quiet vs full must differ (toon), quiet={toon_quiet:?} full={toon_full:?}"
                );
                assert_ne!(
                    json_quiet, json_full,
                    "{verb}: renderer quiet vs full must differ (json), quiet={json_quiet:?} full={json_full:?}"
                );
            }
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_transcript_prints_the_real_error_instead_of_n_zero() {
        use std::io::Write;
        use std::os::unix::net::UnixListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use xai_grok_shell::session_bus::listen::TranscriptTurn;

        let formats = [super::OutputFormat::Toon, super::OutputFormat::Json];
        let verbosity = super::Verbosity::Normal;

        fn assert_code(result: &super::Result<()>, stdout: &str, code: &str) {
            assert!(
                result.is_err(),
                "transcript {code} must return Err, stdout {stdout:?}"
            );
            assert!(
                stdout.contains(code),
                "stdout/stderr must contain {code}, got {stdout:?}"
            );
            assert!(
                !stdout.contains("n: 0"),
                "transcript {code} must not print n: 0, got {stdout:?}"
            );
        }

        fn run_formats(
            session: &str,
            since: Option<String>,
            code: &str,
            formats: [super::OutputFormat; 2],
            verbosity: super::Verbosity,
        ) {
            for format in formats {
                let (result, stdout) = capture_stdout(|| {
                    run_args(&BusArgs {
                        format,
                        verbosity,
                        command: BusCommand::Transcript {
                            session: session.to_owned(),
                            since: since.clone(),
                            child: None,
                        },
                    })
                });
                assert_code(&result, &stdout, code);
            }
        }

        {
            let xdg = short_temp("xdg runtime dir");
            let grok_home = short_temp("grok home");
            prepare_runtime(xdg.path(), grok_home.path());
            let session_id = unique_session_id("no-session");
            let sock = grok_oss_dir(xdg.path()).join(format!("{session_id}.sock"));
            std::os::unix::fs::symlink("/no/such/session-bus.sock", &sock).expect("dangling sock");
            let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
            let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
            run_formats(&session_id, None, "no_session", formats, verbosity);
        }

        {
            let live = start_nested_look("no-transcript");
            run_formats(&live.session_id, None, "no_transcript", formats, verbosity);
        }

        {
            let xdg = short_temp("xdg runtime dir");
            let grok_home = short_temp("grok home");
            prepare_runtime(xdg.path(), grok_home.path());
            let session_id = unique_session_id("unknown-turn");
            let mut listener =
                bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
            listener.set_transcript_turns(vec![TranscriptTurn {
                id: "t1".into(),
                text: "hello".into(),
                started_at: None,
            }]);
            let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
            let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
            run_formats(
                &session_id,
                Some("no-such-turn".into()),
                "unknown_turn",
                formats,
                verbosity,
            );
        }

        {
            let xdg = short_temp("xdg runtime dir");
            let grok_home = short_temp("grok home");
            prepare_runtime(xdg.path(), grok_home.path());
            let session_id = unique_session_id("too-large");
            let sock = grok_oss_dir(xdg.path()).join(format!("{session_id}.sock"));
            let listener = UnixListener::bind(&sock).expect("bind stub sock");
            listener
                .set_nonblocking(true)
                .expect("nonblocking stub sock");
            let stop = Arc::new(AtomicBool::new(false));
            let stop_thread = Arc::clone(&stop);
            let accept = listener.try_clone().expect("clone stub sock");
            let handle = std::thread::spawn(move || {
                while !stop_thread.load(Ordering::Relaxed) {
                    match accept.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.write_all(
                                &xai_grok_shell::session_bus::frames::encode_act_error_frame(
                                    "transcript_too_large",
                                ),
                            );
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
            });
            let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
            let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
            run_formats(
                &session_id,
                None,
                "transcript_too_large",
                formats,
                verbosity,
            );
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
            drop(listener);
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_type_over_the_size_limit_prints_text_too_large() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("type-too-large");
        let listener = bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let text = "a".repeat(MAX_MESSAGE_BYTES);
        let payload = encode_act_frame("type", CLIENT, "bus-type-probe", &text)
            .len()
            .saturating_sub(4);
        assert!(
            payload > MAX_MESSAGE_BYTES,
            "fixture text must make encode_act_frame payload exceed MAX_MESSAGE_BYTES, payload={payload}"
        );
        let (result, stdout) = capture_stdout(|| {
            run_args(&BusArgs {
                format: super::OutputFormat::Toon,
                verbosity: super::Verbosity::Normal,
                command: BusCommand::Type {
                    session: session_id.clone(),
                    client: CLIENT.to_owned(),
                    stdin: false,
                    submit: false,
                    allow_concurrent_workspace: false,
                    text: vec![text],
                },
            })
        });
        assert!(
            result.is_err(),
            "oversize type must fail, stdout {stdout:?}"
        );
        assert!(
            stdout.contains("text_too_large"),
            "oversize type prints text_too_large, got {stdout:?}"
        );
        let mut sent = false;
        while let Some(accepted) = listener.try_accept_bus() {
            if matches!(accepted, AcceptedBus::Act(_)) {
                sent = true;
            }
        }
        assert!(!sent, "oversize type must not send on the session socket");
    }

    fn collect_socket_acts(
        listener: SessionListener,
        n: usize,
        reply_error: Option<&'static str>,
        timeout: Duration,
    ) -> std::thread::JoinHandle<Vec<(String, String)>> {
        std::thread::spawn(move || {
            let start = Instant::now();
            let mut got = Vec::new();
            while start.elapsed() < timeout && got.len() < n {
                match listener.try_accept_bus() {
                    Some(AcceptedBus::Act(pending)) => {
                        let method = pending.method().to_owned();
                        let text = pending.text().to_owned();
                        if let Some(code) = reply_error {
                            pending.reply_error(code).expect("act error reply");
                        } else {
                            pending.reply_ok().expect("act.ok");
                        }
                        got.push((method, text));
                    }
                    Some(AcceptedBus::Expect(pending)) => {
                        let _ = pending.reply_error("expect_miss");
                    }
                    Some(AcceptedBus::Screen(pending)) => {
                        let _ = pending.reply_error("subagent_screen_unsupported");
                    }
                    Some(_) => {}
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            got
        })
    }

    fn register_workspace(grok_home: &Path, session_id: &str, cwd: &str) {
        xai_grok_active_sessions::register_in(
            grok_home,
            xai_grok_active_sessions::ActiveSession::new(
                agent_client_protocol::v1::schema::SessionId::new(session_id),
                std::process::id(),
                cwd,
                jiff::Timestamp::now(),
            ),
        )
        .expect("register workspace cwd");
    }

    struct WorkspacePair {
        _xdg: TempDir,
        grok_home: TempDir,
        target: SessionListener,
        _sibling: SessionListener,
        target_id: String,
        _xdg_env: EnvVarGuard,
        _home_env: EnvVarGuard,
    }

    fn start_workspace_pair(tag: &str, sibling_state: &str) -> WorkspacePair {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let target_id = unique_session_id(&format!("{tag}-t"));
        let sibling_id = unique_session_id(&format!("{tag}-s"));
        let cwd = grok_home.path().display().to_string();
        register_workspace(grok_home.path(), &target_id, &cwd);
        register_workspace(grok_home.path(), &sibling_id, &cwd);
        let target = bind_session_socket(l1_bind(xdg.path(), &target_id)).expect("bind target");
        let mut sibling =
            bind_session_socket(l1_bind(xdg.path(), &sibling_id)).expect("bind sibling");
        sibling.set_look_state(SessionLookState {
            state: sibling_state.into(),
            ..SessionLookState::default()
        });
        let xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        WorkspacePair {
            grok_home,
            _xdg: xdg,
            target,
            _sibling: sibling,
            target_id,
            _xdg_env: xdg_env,
            _home_env: home_env,
        }
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_cancel_cli_uses_the_session_socket() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let l1_id = unique_session_id("cxl-l1");
        let child_id = unique_session_id("cxl-ch");
        let l1_listener = bind_session_socket(l1_bind(xdg.path(), &l1_id)).expect("bind L1");
        let child_listener =
            bind_session_socket(l1_bind(xdg.path(), &child_id)).expect("bind child session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let l1_handle = collect_socket_acts(l1_listener, 1, None, Duration::from_secs(5));
        let (result, stdout) = capture_stdout(|| {
            run_command(&BusCommand::Cancel {
                session: l1_id,
                client: CLIENT.to_owned(),
                child: None,
            })
        });
        result.unwrap_or_else(|err| panic!("bus cancel L1, stdout {stdout:?}: {err:#}"));
        let acts = l1_handle.join().expect("cancel acceptor");
        assert_eq!(
            acts,
            vec![("cancel".to_owned(), String::new())],
            "L1 cancel sends method cancel with empty text, stdout {stdout:?}"
        );
        assert!(
            stdout.contains("ok: cancel"),
            "cancel success prints ok: cancel, got {stdout:?}"
        );

        let child_handle = collect_socket_acts(child_listener, 1, None, Duration::from_secs(5));
        let (child_result, child_out) = capture_stdout(|| {
            run_command(&BusCommand::Cancel {
                session: child_id,
                client: CLIENT.to_owned(),
                child: Some(NESTED_L2_ID.to_owned()),
            })
        });
        child_result
            .unwrap_or_else(|err| panic!("bus cancel --child, stdout {child_out:?}: {err:#}"));
        let child_acts = child_handle.join().expect("cancel --child acceptor");
        assert_eq!(
            child_acts,
            vec![("cancel".to_owned(), NESTED_L2_ID.to_owned())],
            "cancel --child sends the child id as text, stdout {child_out:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_cancel_unknown_method_is_unsupported_by_session_version() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("cxl-unk");
        let listener = bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let handle =
            collect_socket_acts(listener, 1, Some("unknown_method"), Duration::from_secs(5));
        let (result, stdout) = capture_stdout(|| {
            run_command(&BusCommand::Cancel {
                session: session_id,
                client: CLIENT.to_owned(),
                child: None,
            })
        });
        let _ = handle.join();
        assert!(
            result.is_err(),
            "unknown_method cancel must fail, stdout {stdout:?}"
        );
        assert!(
            stdout.contains("error: unsupported_by_session_version"),
            "older binary unknown_method maps to unsupported_by_session_version, got {stdout:?}"
        );
        assert!(
            !stdout.contains("unknown_method"),
            "cancel must not print unknown_method to the operator, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_type_submit_refuses_when_sibling_workspace_has_live_turn() {
        let pair = start_workspace_pair("ws-ref", "thinking");
        let handle = collect_socket_acts(pair.target, 2, None, Duration::from_millis(400));
        let (result, stdout) = run_bus_argv(&[
            "grok-oss",
            "bus",
            "type",
            pair.target_id.as_str(),
            "hello",
            "--submit",
            "--client",
            CLIENT,
        ]);
        let acts = handle.join().expect("type acceptor");
        assert!(
            result.is_err(),
            "type --submit with a live sibling must fail, stdout {stdout:?}"
        );
        assert!(
            stdout.contains("error: concurrent_workspace"),
            "type --submit refuses with concurrent_workspace, got {stdout:?}"
        );
        assert!(
            acts.is_empty(),
            "type --submit must not send when a sibling workspace has a live turn, got {acts:?}"
        );
        drop(pair.grok_home);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_type_submit_allow_concurrent_workspace_sends() {
        let pair = start_workspace_pair("ws-alw", "thinking");
        let handle = collect_socket_acts(pair.target, 2, None, Duration::from_secs(5));
        let (result, stdout) = run_bus_argv(&[
            "grok-oss",
            "bus",
            "type",
            pair.target_id.as_str(),
            "hello",
            "--submit",
            "--allow-concurrent-workspace",
            "--client",
            CLIENT,
        ]);
        result.unwrap_or_else(|err| {
            panic!("type --submit --allow-concurrent-workspace, stdout {stdout:?}: {err:#}")
        });
        let acts = handle.join().expect("type acceptor");
        assert_eq!(
            acts,
            vec![
                ("type".to_owned(), "hello".to_owned()),
                ("key".to_owned(), "Enter".to_owned()),
            ],
            "allow-concurrent-workspace still types and submits, stdout {stdout:?}"
        );
        drop(pair.grok_home);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_look_depth_one_prints_l2_rows() {
        let live = start_nested_look("look-depth-1");
        let (result, stdout) = run_bus_argv(&[
            "grok-oss",
            "bus",
            "look",
            live.session_id.as_str(),
            "--depth",
            "1",
        ]);
        result.expect("bus look --depth 1");
        assert!(
            stdout.contains("descendants[1]{id,layer,parent,state,tool,elapsed,state_secs}:"),
            "depth 1 prints one L2 descendant row, got {stdout:?}"
        );
        assert!(
            line_has_cells(
                &stdout,
                &[
                    NESTED_L2_ID,
                    "L2",
                    live.session_id.as_str(),
                    "tool_running",
                    "bash",
                    "570",
                ],
            ),
            "depth 1 prints the L2 row, got {stdout:?}"
        );
        assert!(
            !stdout.contains(NESTED_L3_ID),
            "depth 1 must not print L3 rows, got {stdout:?}"
        );
        assert!(
            stdout.contains("bg_commands[2]{owner,command,elapsed}:"),
            "depth 1 prints L1 and L2 background command rows, got {stdout:?}"
        );
        assert!(
            line_has_cells(&stdout, &[live.session_id.as_str(), "sleep 90", "8"]),
            "depth 1 includes L1 background commands, got {stdout:?}"
        );
        assert!(
            line_has_cells(&stdout, &[NESTED_L2_ID, "cargo test", "4"]),
            "depth 1 includes L2 background commands, got {stdout:?}"
        );
        assert!(
            !stdout.contains("npm install"),
            "depth 1 must not print L3-owned background commands, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_look_depth_two_prints_l2_and_l3_rows() {
        let live = start_nested_look("look-depth-2");
        let (result, stdout) = run_bus_argv(&[
            "grok-oss",
            "bus",
            "look",
            live.session_id.as_str(),
            "--depth",
            "2",
        ]);
        result.expect("bus look --depth 2");
        assert!(
            stdout.contains("descendants[2]{id,layer,parent,state,tool,elapsed,state_secs}:"),
            "depth 2 prints L2 and L3 descendant rows, got {stdout:?}"
        );
        assert!(
            line_has_cells(
                &stdout,
                &[
                    NESTED_L2_ID,
                    "L2",
                    live.session_id.as_str(),
                    "tool_running",
                    "bash",
                    "570",
                ],
            ),
            "depth 2 prints the L2 row, got {stdout:?}"
        );
        assert!(
            line_has_cells(
                &stdout,
                &[NESTED_L3_ID, "L3", NESTED_L2_ID, "thinking", "3"],
            ),
            "depth 2 prints the L3 row, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_look_depth_prints_background_command_rows() {
        let live = start_nested_look("look-bg");
        let (result, stdout) = run_bus_argv(&[
            "grok-oss",
            "bus",
            "look",
            live.session_id.as_str(),
            "--depth",
            "2",
        ]);
        result.expect("bus look --depth 2");
        assert!(
            stdout.contains("bg_commands[3]{owner,command,elapsed}:"),
            "depth 2 prints L1, L2, and L3 background command rows, got {stdout:?}"
        );
        assert!(
            line_has_cells(&stdout, &[live.session_id.as_str(), "sleep 90", "8"]),
            "background command elapsed is whole seconds, got {stdout:?}"
        );
        assert!(
            line_has_cells(&stdout, &[NESTED_L2_ID, "cargo test", "4"]),
            "depth 2 includes L2 background commands, got {stdout:?}"
        );
        assert!(
            line_has_cells(&stdout, &[NESTED_L3_ID, "npm install", "2"]),
            "depth 2 includes L3 background commands, got {stdout:?}"
        );
        assert!(
            !stdout.contains("8.0"),
            "elapsed is whole seconds, not a float, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_subagents_prints_live_rows_and_drops_layer_token_from_name() {
        let live = start_nested_look("subagents-live");
        let (result, stdout) =
            run_bus_argv(&["grok-oss", "bus", "subagents", live.session_id.as_str()]);
        result.expect("bus subagents");
        assert!(
            stdout.contains("n: 2"),
            "subagents n is the live descendant count, got {stdout:?}"
        );
        assert!(
            stdout.contains("descendants[2]{id,layer,parent,state,tool,elapsed,state_secs}:"),
            "subagents prints the same descendant table as look --depth 2, got {stdout:?}"
        );
        assert!(
            line_has_cells(
                &stdout,
                &[
                    NESTED_L2_ID,
                    "L2",
                    live.session_id.as_str(),
                    "tool_running",
                    "bash",
                    "570",
                ],
            ),
            "subagents prints the L2 row from the snapshot, not a name guess, got {stdout:?}"
        );
        assert!(
            line_has_cells(
                &stdout,
                &[NESTED_L3_ID, "L3", NESTED_L2_ID, "thinking", "3"],
            ),
            "subagents prints the L3 row from the snapshot, got {stdout:?}"
        );
        assert!(
            !line_has_cells(&stdout, &[NESTED_L2_ID, "L1"]),
            "subagents must not guess L1 from a name without L2, got {stdout:?}"
        );
        assert!(
            stdout.contains("bg_commands[3]{owner,command,elapsed}:"),
            "subagents prints the same background command table as look --depth 2, got {stdout:?}"
        );
        assert!(
            stdout.contains("note: nested L2 and L3 agents have no socket of their own"),
            "subagents keeps the nested-socket note, got {stdout:?}"
        );
        assert!(
            !stdout.contains("subagents["),
            "subagents must not print the name-and-guessed-layer table, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_wait_state_idle_does_not_return_while_state_is_children_running() {
        let live = start_nested_look("wait-idle");
        assert_ne!(
            normalize_look_state("children_running"),
            "idle",
            "wait --state idle uses the same idle rule as look"
        );
        let xdg = std::env::var("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR");
        let grok_home = live.grok_home.path().to_path_buf();
        let session_id = live.session_id.clone();
        let xdg_path = std::path::PathBuf::from(xdg);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            let _ = raise_event(RaiseEventRequest {
                xdg_runtime_dir: &xdg_path,
                grok_home: &grok_home,
                session_id: &session_id,
                kind: "turn",
                turn_id: Some("t1"),
                summary: "event-while-children-running",
            });
        });
        let (result, stdout) = run_bus_argv(&[
            "grok-oss",
            "bus",
            "wait",
            live.session_id.as_str(),
            "--state",
            "idle",
            "--timeout",
            "2",
        ]);
        assert!(
            result.is_err(),
            "wait --state idle must not return ok while look state is children_running, stdout {stdout:?}"
        );
        assert!(
            stdout.contains("error: timeout"),
            "wait --state idle times out while children_running, got {stdout:?}"
        );
        assert!(
            !stdout.contains("ok: wait"),
            "wait --state idle must not print ok: wait while children_running, got {stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_stdout_broken_pipe_on_listen_exits_zero() {
        let (result, stderr, panicked) = run_with_closed_stdout(|| {
            print_reply(
                "look",
                serde_json::json!({ "session_id": "sess-listen" }),
                0,
            )
        });
        assert_closed_stdout_is_clean(result, &stderr, panicked);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_stdout_broken_pipe_on_get_exits_zero() {
        let (result, stderr, panicked) = run_with_closed_stdout(|| print_ok("wait"));
        assert_closed_stdout_is_clean(result, &stderr, panicked);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_stdout_broken_pipe_on_send_exits_zero() {
        let (result, stderr, panicked) =
            run_with_closed_stdout(|| print_ok_fields("type", serde_json::json!({}), 0));
        assert_closed_stdout_is_clean(result, &stderr, panicked);
    }

    /// `grok-oss bus plan` prints `plan_inventory` as a `plans` table. Two SQL
    /// identities, empty github keys. Does not call `gh`.
    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_plan_cli_prints_plans_table_from_inventory() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("plan-inventory");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let db = grok_home
            .path()
            .join(xai_grok_shell::grok_oss::GROK_OSS_DB_FILE);
        let store = xai_grok_shell::grok_oss::open_at(&db).expect("open grok_oss.db");
        store
            .upsert_session_plan(
                &session_id,
                xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY,
                Some("primary"),
                "# Primary plan\n",
                false,
                "[]",
            )
            .expect("store primary identity");
        store
            .upsert_session_plan(
                &session_id,
                xai_grok_shell::grok_oss::SECONDARY_PLAN_IDENTITY,
                Some("secondary"),
                "# Secondary Isolated Preview\n",
                true,
                "[]",
            )
            .expect("store secondary identity");
        drop(store);
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());

        let (result, stdout) = run_bus_argv(&["grok-oss", "bus", "plan", session_id.as_str()]);
        result.expect("bus plan");

        let header = stdout
            .lines()
            .find(|line| line.trim_start().starts_with("plans["))
            .unwrap_or("");
        assert!(
            header.contains("plans[2]")
                && header.contains("identity")
                && header.contains("github_issue")
                && header.contains("github_pr"),
            "CLI output must include a plans table with two identities and github_issue / github_pr keys, got {stdout:?}"
        );
        let keys: Vec<&str> = header
            .split_once('{')
            .and_then(|(_, rest)| rest.split_once('}'))
            .map(|(inside, _)| inside.split(',').collect())
            .unwrap_or_default();
        let issue_i = keys
            .iter()
            .position(|key| *key == "github_issue")
            .expect("github_issue key in plans header");
        let pr_i = keys
            .iter()
            .position(|key| *key == "github_pr")
            .expect("github_pr key in plans header");
        let id_i = keys
            .iter()
            .position(|key| *key == "identity")
            .expect("identity key in plans header");
        let rows: Vec<&str> = stdout
            .lines()
            .skip_while(|line| !line.trim_start().starts_with("plans["))
            .skip(1)
            .take_while(|line| line.starts_with(' '))
            .collect();
        assert_eq!(
            rows.len(),
            2,
            "plans table must have two rows, got {stdout:?}"
        );
        let mut identities = Vec::new();
        for row in &rows {
            let cells: Vec<&str> = row.trim().split(',').collect();
            assert_eq!(
                cells.len(),
                keys.len(),
                "row must have a cell per header key, keys={keys:?} row={row:?} stdout={stdout:?}"
            );
            let issue = cells.get(issue_i).copied().unwrap_or("missing");
            let pr = cells.get(pr_i).copied().unwrap_or("missing");
            assert!(
                toon_empty_cell(issue) && toon_empty_cell(pr),
                "github_issue and github_pr must be empty, got issue={issue:?} pr={pr:?} row={row:?} stdout={stdout:?}"
            );
            identities.push(cells.get(id_i).copied().unwrap_or("").to_string());
        }
        assert!(
            identities
                .iter()
                .any(|id| id == xai_grok_shell::grok_oss::SESSION_PLAN_IDENTITY)
                && identities
                    .iter()
                    .any(|id| id == xai_grok_shell::grok_oss::SECONDARY_PLAN_IDENTITY),
            "plans table must list both stored identities, got {identities:?} stdout={stdout:?}"
        );
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_stdout_broken_pipe_on_plan_exits_zero() {
        let (result, stderr, panicked) = run_with_closed_stdout(|| {
            print_ok_fields("plan", serde_json::json!({ "path": "/tmp/plan.md" }), 0)?;
            emit_plan_body("# Plan\n\nbody")
        });
        assert_closed_stdout_is_clean(result, &stderr, panicked);
    }

    #[test]
    #[serial_test::serial(bus_b1c_cli)]
    fn bus_command_with_stdout_already_closed_exits_zero_without_panic() {
        let xdg = short_temp("xdg runtime dir");
        let grok_home = short_temp("grok home");
        prepare_runtime(xdg.path(), grok_home.path());
        let session_id = unique_session_id("closed-stdout");
        let _listener =
            bind_session_socket(l1_bind(xdg.path(), &session_id)).expect("bind session");
        let _xdg_env = EnvVarGuard::set("XDG_RUNTIME_DIR", xdg.path());
        let _home_env = EnvVarGuard::set("GROK_HOME", grok_home.path());
        let (result, stderr, panicked) =
            run_with_closed_stdout(|| run_command(&BusCommand::Sessions));
        assert_closed_stdout_is_clean(result, &stderr, panicked);
    }

    #[test]
    fn bus_stdout_broken_pipe_on_reply_ok_plan_header_plan_body_is_clean_exit() {
        let reply = b"v: 1\nok: look\n";
        let ok = b"v: 1\nok: wait\n";
        let plan_header = b"v: 1\nok: plan\npath: /tmp/plan.md\n";
        let plan_body = b"# Plan\n\nbody\n";
        write_bus_stdout_to_closed_pipe(reply).expect("BrokenPipe on reply is a clean exit");
        write_bus_stdout_to_closed_pipe(ok).expect("BrokenPipe on ok is a clean exit");
        write_bus_stdout_to_closed_pipe(plan_header)
            .expect("BrokenPipe on plan header is a clean exit");
        write_bus_stdout_to_closed_pipe(plan_body)
            .expect("BrokenPipe on plan body is a clean exit");

        struct Denied;
        impl std::io::Write for Denied {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "denied",
                ))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let err =
            write_bus_stdout(&mut Denied, b"x\n").expect_err("any other write error is nonzero");
        let text = format!("{err:#}");
        assert!(
            text.contains("stdout write failed"),
            "other write errors use a short message, got {text}"
        );
    }
}

#[cfg(all(test, unix))]
#[path = "bus_look_cli_tests.rs"]
mod bus_look_cli_tests;
