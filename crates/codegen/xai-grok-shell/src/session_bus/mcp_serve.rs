//! Stdio MCP serve over the live L1 session bus.
//!
//! Transport is stdin/stdout only. This module does not bind TCP or Unix.
//! Default replies stay today's `toon_v1` map. Format or verbosity goes through
//! `render_reply`. MCP does not add `ok`. Errors stay `McpServeError`.

use super::act::ActRequest;
use super::approve::{approve, deny};
use super::limits_reply;
use super::listen::SessionLayer;
use super::look_contract::{BgCommandRow, DescendantRow, SubagentsSnapshot, normalize_look_state};
use super::methods::{
    BusEvent, BusListContext, BusWaitRequest, EventsSinceRequest, LookRequest, OwnsRequest,
    SubscribeRequest, TranscriptError, TranscriptRequest, TranscriptTurn, TurnSummary,
    bus_sessions, bus_wait, events_since, look, owns, score, subagents, subscribe, transcript,
};
use super::output::{OutputFormat, RenderOptions, Verbosity, render_reply};
use super::resolve::{ResolveSession, resolve_name};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TOOL_NAMES: [&str; 16] = [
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
    "limits",
    "queue-list",
    "queue_list",
    "controls",
];

/// Default `bus_wait` limit when the tool arguments omit `timeout_ms`.
const DEFAULT_BUS_WAIT_MS: u64 = 1_000;

/// Paths for stdio MCP serve over one L1 bus home.
#[derive(Debug, Clone, Copy)]
pub struct McpServeRequest<'a> {
    pub xdg_runtime_dir: &'a Path,
    pub grok_home: &'a Path,
}

/// MCP transport. Session-bus mcp-serve is stdio only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServeTransport {
    Stdio,
}

/// Network listeners mcp-serve must not open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpServeNetworkListener {
    Tcp,
    Unix,
}

/// Failures named by the session-bus mcp-serve tests.
#[derive(Debug, Clone, thiserror::Error)]
pub enum McpServeError {
    #[error("unknown MCP tool {name}")]
    UnknownTool { name: String },
    #[error("invalid MCP tool arguments: {detail}")]
    InvalidArguments { detail: String },
    #[error("MCP tool {name} failed: {detail}")]
    ToolFailed { name: String, detail: String },
    #[error("MCP tool result is not TOON")]
    ToonEncode,
}

/// Stdio MCP server handle over the live L1 session bus.
#[derive(Debug)]
pub struct McpServe {
    transport: McpServeTransport,
    xdg_runtime_dir: PathBuf,
    grok_home: PathBuf,
}

impl McpServe {
    /// MCP tools this serve exposes. Names match the live bus methods plus wait.
    #[must_use]
    pub fn list_tools(&self) -> Vec<String> {
        TOOL_NAMES.iter().map(|name| (*name).to_owned()).collect()
    }

    /// Call one named tool. `arguments` is the MCP JSON object.
    pub fn call_tool(&self, name: &str, arguments: &str) -> Result<String, McpServeError> {
        match name {
            "look" => self.tool_look(arguments),
            "sessions" => self.tool_sessions(arguments),
            "transcript" => self.tool_transcript(arguments),
            "owns" => self.tool_owns(arguments),
            "events_since" => self.tool_events_since(arguments),
            "bus_wait" => self.tool_bus_wait(arguments),
            "resolve" => self.tool_resolve(arguments),
            "subagents" => self.tool_subagents(arguments),
            "score" => self.tool_score(arguments),
            "subscribe" => self.tool_subscribe(arguments),
            "approve" => self.tool_permission("approve", arguments),
            "deny" => self.tool_permission("deny", arguments),
            "limits" => self.tool_limits(arguments),
            "queue-list" | "queue_list" => self.tool_queue_list(arguments),
            "controls" => self.tool_controls(arguments),
            _ => Err(McpServeError::UnknownTool {
                name: name.to_owned(),
            }),
        }
    }

    #[must_use]
    pub fn transport(&self) -> McpServeTransport {
        self.transport
    }

    /// Always empty. mcp-serve does not bind TCP or Unix.
    #[must_use]
    pub fn network_listeners(&self) -> Vec<McpServeNetworkListener> {
        Vec::new()
    }

    fn tool_look(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let depth = optional_u64(&args, "depth", 0)?;
        let depth = u32::try_from(depth).unwrap_or(u32::MAX);
        let state = look(LookRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
        })
        .map_err(|err| tool_failed("look", err))?;
        let (descendants, bg_commands) =
            filter_look_rows_by_depth(session_id, depth, &state.descendants, &state.bg_commands);
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        if output.given() {
            fields.insert("n".to_owned(), Value::from(state.turns.len() as u64));
            fields.insert(
                "goal".to_owned(),
                Value::String(state.goal.clone().unwrap_or_default()),
            );
            fields.insert(
                "plan".to_owned(),
                Value::String(state.plan.clone().unwrap_or_default()),
            );
            fields.insert(
                "pending_approval".to_owned(),
                Value::String(state.pending_approval.clone().unwrap_or_default()),
            );
            fields.insert(
                "state".to_owned(),
                Value::String(normalize_look_state(&state.state).to_owned()),
            );
            let turns = state
                .turns
                .iter()
                .map(|turn| look_turn_object(turn, false))
                .collect();
            fields.insert("turns".to_owned(), Value::Array(turns));
        } else {
            if let Some(goal) = state.goal.clone() {
                fields.insert("goal".to_owned(), Value::String(goal));
            }
            if let Some(plan) = state.plan.clone() {
                fields.insert("plan".to_owned(), Value::String(plan));
            }
            if let Some(pending) = state.pending_approval.clone() {
                fields.insert("pending_approval".to_owned(), Value::String(pending));
            }
            if !state.turns.is_empty() {
                let turns = state
                    .turns
                    .iter()
                    .map(|turn| look_turn_object(turn, true))
                    .collect();
                fields.insert("turns".to_owned(), Value::Array(turns));
            }
        }
        if !state.todos.is_empty() {
            fields.insert(
                "todos".to_owned(),
                Value::Array(state.todos.into_iter().map(Value::String).collect()),
            );
        }
        if !state.dirty_files.is_empty() {
            fields.insert(
                "dirty_files".to_owned(),
                Value::Array(state.dirty_files.into_iter().map(Value::String).collect()),
            );
        }
        insert_row_tables(&mut fields, descendants, bg_commands);
        reply("look", fields, &output, depth)
    }

    fn tool_sessions(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let rows = bus_sessions(&BusListContext {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
        })
        .map_err(|err| tool_failed("sessions", err))?;
        let sessions = rows
            .into_iter()
            .map(|row| {
                let mut object = Map::new();
                object.insert("id".to_owned(), Value::String(row.id));
                if let Some(title) = row.title {
                    object.insert("title".to_owned(), Value::String(title));
                }
                object.insert("act_armed".to_owned(), Value::Bool(row.act_armed));
                if !row.binary_version.is_empty() {
                    object.insert(
                        "binary_version".to_owned(),
                        Value::String(row.binary_version),
                    );
                }
                if !row.binary_built_at.is_empty() {
                    object.insert(
                        "binary_built_at".to_owned(),
                        Value::String(row.binary_built_at),
                    );
                }
                Value::Object(object)
            })
            .collect();
        let mut fields = Map::new();
        fields.insert("sessions".to_owned(), Value::Array(sessions));
        reply("sessions", fields, &output, 0)
    }

    fn tool_transcript(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let since_turn_id = optional_str(&args, "since_turn_id")?.unwrap_or("");
        let slice = transcript(TranscriptRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
            since_turn_id,
            child: optional_str(&args, "child")?,
        })
        .map_err(transcript_failed)?;
        let flatten = !output.given();
        let n = slice.turns.len() as u64;
        let turns = slice
            .turns
            .iter()
            .map(|turn| transcript_turn_object(turn, flatten))
            .collect();
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        fields.insert(
            "since_turn_id".to_owned(),
            Value::String(since_turn_id.to_owned()),
        );
        if output.given() {
            fields.insert("n".to_owned(), Value::from(n));
        }
        fields.insert("turns".to_owned(), Value::Array(turns));
        reply("transcript", fields, &output, 0)
    }

    fn tool_owns(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let path = required_str(&args, "path")?;
        let layer = owns(OwnsRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
            path: Path::new(path),
        })
        .map_err(|err| tool_failed("owns", err))?;
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        fields.insert("path".to_owned(), Value::String(path.to_owned()));
        fields.insert(
            "layer".to_owned(),
            Value::String(layer_name(layer).to_owned()),
        );
        reply("owns", fields, &output, 0)
    }

    fn tool_events_since(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let since_seq = optional_u64(&args, "since_seq", 0)?;
        let events = events_since(EventsSinceRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
            since_seq,
        })
        .map_err(|err| tool_failed("events_since", err))?;
        let event_values = events.into_iter().map(event_value).collect();
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        fields.insert("since_seq".to_owned(), Value::from(since_seq));
        fields.insert("events".to_owned(), Value::Array(event_values));
        reply("events_since", fields, &output, 0)
    }

    fn tool_bus_wait(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let timeout_ms = optional_u64(&args, "timeout_ms", DEFAULT_BUS_WAIT_MS)?;
        if let Some(state) = optional_str(&args, "state")? {
            return self.tool_bus_wait_state(session_id, state, timeout_ms, &output);
        }
        let filter_kind = optional_str(&args, "filter_kind")?;
        let event = bus_wait(BusWaitRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
            filter_kind,
            timeout: Duration::from_millis(timeout_ms),
        })
        .map_err(|err| tool_failed("bus_wait", err))?;
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        match event_value(event) {
            Value::Object(event_fields) => {
                for (key, value) in event_fields {
                    fields.insert(key, value);
                }
            }
            other => {
                fields.insert("event".to_owned(), other);
            }
        }
        reply("bus_wait", fields, &output, 0)
    }

    fn tool_bus_wait_state(
        &self,
        session_id: &str,
        requested: &str,
        timeout_ms: u64,
        output: &OutputArgs,
    ) -> Result<String, McpServeError> {
        let want = normalize_look_state(requested);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let state = look(LookRequest {
                xdg_runtime_dir: &self.xdg_runtime_dir,
                grok_home: &self.grok_home,
                session_id,
            })
            .map_err(|err| tool_failed("bus_wait", err))?;
            if normalize_look_state(&state.state) == want {
                let mut fields = Map::new();
                fields.insert(
                    "session_id".to_owned(),
                    Value::String(session_id.to_owned()),
                );
                fields.insert("state".to_owned(), Value::String(want.to_owned()));
                return reply("bus_wait", fields, output, 0);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(McpServeError::ToolFailed {
                    name: "bus_wait".to_owned(),
                    detail: "timed out waiting for look state".to_owned(),
                });
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        }
    }

    fn tool_resolve(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let query = required_str(&args, "query")?;
        let rows = bus_sessions(&BusListContext {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
        })
        .map_err(|err| tool_failed("resolve", err))?;
        let sessions: Vec<ResolveSession> = rows
            .into_iter()
            .map(|row| ResolveSession {
                session_id: row.id,
                registry_title: row.title,
                generated_title: None,
                session_summary: None,
                cwd: String::new(),
            })
            .collect();
        match resolve_name(query, &sessions) {
            Ok(hit) => {
                let mut fields = Map::new();
                fields.insert("session_id".into(), Value::String(hit.session_id));
                fields.insert(
                    "matched_field".into(),
                    Value::String(hit.matched_field.to_string()),
                );
                fields.insert("matched_value".into(), Value::String(hit.matched_value));
                reply("resolve", fields, &output, 0)
            }
            Err(err) => Err(tool_failed("resolve", err)),
        }
    }

    fn tool_subagents(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let depth = optional_u64(&args, "depth", 2)?;
        let depth = u32::try_from(depth).unwrap_or(u32::MAX);
        let snapshot: SubagentsSnapshot = subagents(LookRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
        })
        .map_err(|err| tool_failed("subagents", err))?;
        let (descendants, bg_commands) = filter_look_rows_by_depth(
            session_id,
            depth,
            &snapshot.descendants,
            &snapshot.bg_commands,
        );
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        if output.given() {
            fields.insert("n".to_owned(), Value::from(descendants.len() as u64));
            fields.insert(
                "descendants".to_owned(),
                Value::Array(descendants.iter().cloned().map(descendant_object).collect()),
            );
            fields.insert(
                "bg_commands".to_owned(),
                Value::Array(bg_commands.iter().cloned().map(bg_command_object).collect()),
            );
        } else {
            fields.insert(
                "subagents".to_owned(),
                Value::Array(descendants.into_iter().map(descendant_object).collect()),
            );
            fields.insert(
                "bg_commands".to_owned(),
                Value::Array(bg_commands.into_iter().map(bg_command_object).collect()),
            );
        }
        reply("subagents", fields, &output, depth)
    }

    fn tool_score(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let value = score(LookRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
        })
        .map_err(|err| tool_failed("score", err))?;
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        fields.insert("score".to_owned(), Value::from(value));
        reply("score", fields, &output, 0)
    }

    fn tool_subscribe(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let since_seq = match args.get("since_seq") {
            None | Some(Value::Null) => None,
            _ => Some(optional_u64(&args, "since_seq", 0)?),
        };
        let max_tokens_per_min = match args.get("max_tokens_per_min") {
            None | Some(Value::Null) => None,
            _ => Some(optional_u64(&args, "max_tokens_per_min", 0)? as u32),
        };
        let _sub = subscribe(SubscribeRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
            since_seq,
            max_tokens_per_min,
        })
        .map_err(|err| tool_failed("subscribe", err))?;
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        if !output.given() {
            fields.insert("ok".to_owned(), Value::Bool(true));
        }
        reply("subscribe", fields, &output, 0)
    }

    fn tool_permission(
        &self,
        method: &'static str,
        arguments: &str,
    ) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let client = required_str(&args, "client")?;
        let origin_id = required_str(&args, "origin_id")?;
        let text = required_str(&args, "text")?;
        let layer = match required_str(&args, "target_layer")? {
            "L1" => SessionLayer::L1,
            "L2" => SessionLayer::L2,
            "L3" => SessionLayer::L3,
            other => {
                return Err(McpServeError::InvalidArguments {
                    detail: format!("target_layer must be L1, L2, or L3, got {other}"),
                });
            }
        };
        let request = ActRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            xdg_state_home: &self.xdg_runtime_dir,
            session_id,
            client,
            origin_id,
            text,
            target_layer: layer,
        };
        let accepted = if method == "approve" {
            approve(request)
        } else {
            deny(request)
        }
        .map_err(|err| tool_failed(method, err))?;
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        fields.insert("method".to_owned(), Value::String(method.to_owned()));
        fields.insert("client".to_owned(), Value::String(accepted.client));
        fields.insert("origin_id".to_owned(), Value::String(accepted.origin_id));
        fields.insert("text".to_owned(), Value::String(accepted.text));
        reply(method, fields, &output, 0)
    }

    /// Snapshot-only SuperGrok pool printout. Same fields as `grok-oss bus limits`.
    fn tool_limits(&self, arguments: &str) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let refresh = optional_bool(&args, "refresh", false)?;
        let report = limits_reply(&self.grok_home, refresh);
        let value = serde_json::to_value(&report).map_err(|err| tool_failed("limits", err))?;
        let fields = match value {
            Value::Object(map) => map,
            other => {
                let mut map = Map::new();
                map.insert("value".to_owned(), other);
                map
            }
        };
        reply("limits", fields, &output, 0)
    }

    /// Queued local and shared rows in display order. Does not need `[bus] allow_act`.
    fn tool_queue_list(&self, arguments: &str) -> Result<String, McpServeError> {
        self.tool_session_table("queue-list", "queue", arguments)
    }

    /// On-screen controls the TUI shows right now. Does not need `[bus] allow_act`.
    fn tool_controls(&self, arguments: &str) -> Result<String, McpServeError> {
        self.tool_session_table("controls", "controls", arguments)
    }

    /// Session-scoped read table. Rows come from the live TUI; this process
    /// has no AppView, so the table is empty until a socket read exists.
    fn tool_session_table(
        &self,
        method: &'static str,
        table_key: &'static str,
        arguments: &str,
    ) -> Result<String, McpServeError> {
        let args = parse_object(arguments)?;
        let output = parse_output_args(&args)?;
        let session_id = required_str(&args, "session_id")?;
        let _ = look(LookRequest {
            xdg_runtime_dir: &self.xdg_runtime_dir,
            grok_home: &self.grok_home,
            session_id,
        })
        .map_err(|err| tool_failed(method, err))?;
        let mut fields = Map::new();
        fields.insert(
            "session_id".to_owned(),
            Value::String(session_id.to_owned()),
        );
        fields.insert("n".to_owned(), Value::from(0u64));
        fields.insert(table_key.to_owned(), Value::Array(Vec::new()));
        reply(method, fields, &output, 0)
    }
}

/// Start stdio MCP serve over the live L1 session bus. Does not bind TCP or Unix.
pub fn start_stdio(request: McpServeRequest<'_>) -> Result<McpServe, McpServeError> {
    Ok(McpServe {
        transport: McpServeTransport::Stdio,
        xdg_runtime_dir: request.xdg_runtime_dir.to_path_buf(),
        grok_home: request.grok_home.to_path_buf(),
    })
}

struct OutputArgs {
    format: Option<OutputFormat>,
    verbosity: Option<Verbosity>,
}

impl OutputArgs {
    fn given(&self) -> bool {
        self.format.is_some() || self.verbosity.is_some()
    }

    fn render_opts(&self, depth: u32) -> RenderOptions {
        RenderOptions {
            format: self.format.unwrap_or(OutputFormat::Toon),
            verbosity: self.verbosity.unwrap_or(Verbosity::Normal),
            depth,
        }
    }
}

fn parse_output_args(args: &Map<String, Value>) -> Result<OutputArgs, McpServeError> {
    Ok(OutputArgs {
        format: parse_format(args)?,
        verbosity: parse_verbosity(args)?,
    })
}

fn parse_format(args: &Map<String, Value>) -> Result<Option<OutputFormat>, McpServeError> {
    match optional_str(args, "format")? {
        None => Ok(None),
        Some("toon") => Ok(Some(OutputFormat::Toon)),
        Some("json") => Ok(Some(OutputFormat::Json)),
        Some(other) => Err(McpServeError::InvalidArguments {
            detail: format!("format must be toon or json, got {other}"),
        }),
    }
}

fn parse_verbosity(args: &Map<String, Value>) -> Result<Option<Verbosity>, McpServeError> {
    match optional_str(args, "verbosity")? {
        None => Ok(None),
        Some("quiet") => Ok(Some(Verbosity::Quiet)),
        Some("normal") => Ok(Some(Verbosity::Normal)),
        Some("full") => Ok(Some(Verbosity::Full)),
        Some(other) => Err(McpServeError::InvalidArguments {
            detail: format!("verbosity must be quiet, normal, or full, got {other}"),
        }),
    }
}

fn reply(
    method: &str,
    fields: Map<String, Value>,
    output: &OutputArgs,
    depth: u32,
) -> Result<String, McpServeError> {
    if output.given() {
        Ok(render_reply(
            method,
            Value::Object(fields),
            &output.render_opts(depth),
        ))
    } else {
        toon_v1(fields)
    }
}

/// Default MCP look/transcript path: LF and CR become a space, then trim.
fn flatten_line(raw: &str) -> String {
    raw.replace(['\n', '\r'], " ").trim().to_string()
}

fn look_turn_object(turn: &TurnSummary, flatten: bool) -> Value {
    let mut row = Map::new();
    row.insert("id".to_owned(), Value::String(turn.id.clone()));
    let summary = if flatten {
        flatten_line(&turn.summary)
    } else {
        turn.summary.clone()
    };
    row.insert("summary".to_owned(), Value::String(summary));
    if !flatten {
        if let Some(started_at) = &turn.started_at {
            row.insert("started_at".to_owned(), Value::String(started_at.clone()));
        }
    }
    Value::Object(row)
}

fn transcript_turn_object(turn: &TranscriptTurn, flatten: bool) -> Value {
    let mut row = Map::new();
    row.insert("id".to_owned(), Value::String(turn.id.clone()));
    let text = if flatten {
        flatten_line(&turn.text)
    } else {
        turn.text.clone()
    };
    row.insert("text".to_owned(), Value::String(text));
    if !flatten {
        if let Some(started_at) = &turn.started_at {
            row.insert("started_at".to_owned(), Value::String(started_at.clone()));
        }
    }
    Value::Object(row)
}

/// Depth 0 omits both tables even when the snapshot has rows. Depth 1 is L2
/// plus bg rows owned by the L1 or those L2s. Depth 2+ is the full snapshot.
fn filter_look_rows_by_depth(
    session_id: &str,
    depth: u32,
    descendants: &[DescendantRow],
    bg_commands: &[BgCommandRow],
) -> (Vec<DescendantRow>, Vec<BgCommandRow>) {
    if depth == 0 {
        return (Vec::new(), Vec::new());
    }
    if depth == 1 {
        let descendants: Vec<DescendantRow> = descendants
            .iter()
            .filter(|row| row.layer == "L2")
            .cloned()
            .collect();
        let bg_commands = bg_commands
            .iter()
            .filter(|row| row.owner == session_id || descendants.iter().any(|d| d.id == row.owner))
            .cloned()
            .collect();
        return (descendants, bg_commands);
    }
    (descendants.to_vec(), bg_commands.to_vec())
}

fn descendant_object(row: DescendantRow) -> Value {
    let mut object = Map::new();
    object.insert("id".to_owned(), Value::String(row.id));
    object.insert("layer".to_owned(), Value::String(row.layer));
    object.insert("parent".to_owned(), Value::String(row.parent));
    object.insert("state".to_owned(), Value::String(row.state));
    object.insert("tool".to_owned(), Value::String(row.tool));
    object.insert("elapsed".to_owned(), Value::from(row.elapsed_secs));
    Value::Object(object)
}

fn bg_command_object(row: BgCommandRow) -> Value {
    let mut object = Map::new();
    object.insert("owner".to_owned(), Value::String(row.owner));
    object.insert("command".to_owned(), Value::String(row.command));
    object.insert("elapsed".to_owned(), Value::from(row.elapsed_secs));
    Value::Object(object)
}

fn insert_row_tables(
    fields: &mut Map<String, Value>,
    descendants: Vec<DescendantRow>,
    bg_commands: Vec<BgCommandRow>,
) {
    if !descendants.is_empty() {
        fields.insert(
            "descendants".to_owned(),
            Value::Array(descendants.into_iter().map(descendant_object).collect()),
        );
    }
    if !bg_commands.is_empty() {
        fields.insert(
            "bg_commands".to_owned(),
            Value::Array(bg_commands.into_iter().map(bg_command_object).collect()),
        );
    }
}

fn parse_object(arguments: &str) -> Result<Map<String, Value>, McpServeError> {
    let trimmed = arguments.trim();
    if trimmed.is_empty() {
        return Ok(Map::new());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|err| McpServeError::InvalidArguments {
            detail: err.to_string(),
        })?;
    match value {
        Value::Object(map) => Ok(map),
        Value::Null => Ok(Map::new()),
        _ => Err(McpServeError::InvalidArguments {
            detail: "MCP tool arguments must be a JSON object".to_owned(),
        }),
    }
}

fn required_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, McpServeError> {
    match args.get(key) {
        Some(Value::String(value)) if !value.is_empty() => Ok(value.as_str()),
        _ => Err(McpServeError::InvalidArguments {
            detail: format!("{key} is required"),
        }),
    }
}

fn optional_str<'a>(
    args: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, McpServeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.is_empty() => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(McpServeError::InvalidArguments {
            detail: format!("{key} must be a string"),
        }),
    }
}

fn optional_u64(args: &Map<String, Value>, key: &str, default: u64) -> Result<u64, McpServeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => {
            number
                .as_u64()
                .ok_or_else(|| McpServeError::InvalidArguments {
                    detail: format!("{key} must be a non-negative integer"),
                })
        }
        Some(Value::String(text)) => text.parse().map_err(|_| McpServeError::InvalidArguments {
            detail: format!("{key} must be a non-negative integer"),
        }),
        Some(_) => Err(McpServeError::InvalidArguments {
            detail: format!("{key} must be a non-negative integer"),
        }),
    }
}

fn optional_bool(
    args: &Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, McpServeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(Value::String(text)) => match text.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(McpServeError::InvalidArguments {
                detail: format!("{key} must be a boolean"),
            }),
        },
        Some(_) => Err(McpServeError::InvalidArguments {
            detail: format!("{key} must be a boolean"),
        }),
    }
}

fn toon_v1(fields: Map<String, Value>) -> Result<String, McpServeError> {
    let mut object = Map::new();
    object.insert("v".to_owned(), Value::from(1u64));
    for (key, value) in fields {
        if key != "v" {
            object.insert(key, value);
        }
    }
    xai_grok_tools::toon_encode(&Value::Object(object)).map_err(|_| McpServeError::ToonEncode)
}

fn event_value(event: BusEvent) -> Value {
    let mut object = Map::new();
    object.insert("seq".to_owned(), Value::from(event.seq));
    object.insert("kind".to_owned(), Value::String(event.kind));
    object.insert("session".to_owned(), Value::String(event.session));
    if let Some(turn_id) = event.turn_id {
        object.insert("turn_id".to_owned(), Value::String(turn_id));
    }
    object.insert("summary".to_owned(), Value::String(event.summary));
    object.insert("monotonic_ns".to_owned(), Value::from(event.monotonic_ns));
    object.insert("wall_clock".to_owned(), Value::from(event.wall_clock));
    Value::Object(object)
}

fn layer_name(layer: SessionLayer) -> &'static str {
    match layer {
        SessionLayer::L1 => "L1",
        SessionLayer::L2 => "L2",
        SessionLayer::L3 => "L3",
    }
}

fn tool_failed(name: &'static str, err: impl std::fmt::Display) -> McpServeError {
    McpServeError::ToolFailed {
        name: name.to_owned(),
        detail: err.to_string(),
    }
}

fn transcript_failed(err: TranscriptError) -> McpServeError {
    McpServeError::ToolFailed {
        name: "transcript".to_owned(),
        detail: format!("{}: {err}", err.code()),
    }
}

#[cfg(test)]
mod wave1_mcp_serve_tests {
    use super::*;

    fn serve() -> McpServe {
        start_stdio(McpServeRequest {
            xdg_runtime_dir: Path::new("/tmp"),
            grok_home: Path::new("/tmp"),
        })
        .expect("stdio mcp-serve")
    }

    /// Stream D live-socket tools. Today TOOL_NAMES omits these names.
    #[test]
    fn mcp_serve_live_socket_tools_include_resolve_subagents_score_subscribe_approve() {
        let tools = serve().list_tools();
        for name in [
            "resolve",
            "subagents",
            "score",
            "subscribe",
            "approve",
            "deny",
        ] {
            assert!(
                tools.iter().any(|tool| tool == name),
                "mcp-serve must expose {name} on the live socket, got {tools:?}"
            );
        }
    }

    /// Plan-panel Approve has no bus path. This named fact must stay true.
    #[test]
    fn mcp_serve_list_tools_does_not_include_plan_panel_approve() {
        let tools = serve().list_tools();
        for name in ["plan_approve", "plan-approve", "plan_panel_approve"] {
            assert!(
                !tools.iter().any(|tool| tool == name),
                "plan-panel Approve must not grow a bus path, found {name}"
            );
        }
    }

    #[test]
    fn mcp_serve_call_tool_resolve_is_not_unknown_tool() {
        match serve().call_tool("resolve", r#"{"query":"goldfish"}"#) {
            Ok(_) => {}
            Err(McpServeError::UnknownTool { name }) => {
                panic!("resolve must be a live-socket tool, got UnknownTool {name}")
            }
            Err(_) => {}
        }
    }

    #[test]
    fn mcp_serve_bus_lists_queue_list_and_controls_read_tools() {
        let tools = serve().list_tools();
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
        assert!(
            tools.iter().any(|name| name == "limits"),
            "mcp-serve bus must list limits as a read tool, got {tools:?}"
        );
    }

    #[test]
    fn mcp_serve_call_tool_limits_queue_list_controls_are_not_unknown_tool() {
        let serve = serve();
        for (name, args) in [
            ("limits", "{}"),
            ("queue-list", r#"{"session_id":"s"}"#),
            ("queue_list", r#"{"session_id":"s"}"#),
            ("controls", r#"{"session_id":"s"}"#),
        ] {
            match serve.call_tool(name, args) {
                Ok(_) => {}
                Err(McpServeError::UnknownTool { name }) => {
                    panic!("{name} must be a read tool, got UnknownTool {name}")
                }
                Err(_) => {}
            }
        }
    }

    #[test]
    fn mcp_serve_limits_matches_bus_limits_printout() {
        let body = serve()
            .call_tool("limits", "{}")
            .expect("limits is a read tool");
        assert!(
            body.contains("supergrok_pool_usage") || body.contains("printout_not_billing_truth"),
            "limits must be the bus limits printout, got {body}"
        );
    }
}
