//! Shared CLI and MCP renderer for session-bus replies.
//!
//! `--format` is `toon` or `json`. `--verbosity` is `quiet`, `normal`, or `full`.
//! `render_reply` writes `v: 1`, projects fields for `method`, then encodes.
//! JSON is one object. TOON and JSON have the same keys and rows.
//! Only the CLI uses [`render_error`]. MCP does not add `ok`.

use std::fmt;

use clap::ValueEnum;
use serde_json::{Map, Value};

use super::look_contract::{
    BgCommandRow, DescendantRow, filter_bg_commands_for_visible_owners,
    filter_descendants_by_depth, project_bg_command_row, project_descendant_row,
};

/// `--format toon|json`. Default is TOON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum OutputFormat {
    #[default]
    Toon,
    Json,
}

/// `--verbosity quiet|normal|full`. Default is normal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum Verbosity {
    Quiet,
    #[default]
    Normal,
    Full,
}

/// Format, verbosity, and look/subagents depth for one reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderOptions {
    pub format: OutputFormat,
    pub verbosity: Verbosity,
    pub depth: u32,
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Toon => f.write_str("toon"),
            Self::Json => f.write_str("json"),
        }
    }
}

impl fmt::Display for Verbosity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Quiet => f.write_str("quiet"),
            Self::Normal => f.write_str("normal"),
            Self::Full => f.write_str("full"),
        }
    }
}

/// Project `fields` for `method` and encode as TOON or one JSON object.
/// Always writes `v: 1`. The CLI caller puts `ok` or `error` into `fields`.
pub fn render_reply(method: &str, fields: Value, opts: &RenderOptions) -> String {
    encode_value(&project_reply(method, fields, opts), opts.format)
}

/// CLI-only error object. Same error code in TOON and JSON. Always writes `v: 1`.
pub fn render_error(code: &str, extra: Value, opts: &RenderOptions) -> String {
    let mut object = Map::new();
    object.insert("v".to_owned(), Value::from(1u64));
    object.insert("error".to_owned(), Value::String(code.to_owned()));
    if let Value::Object(extra) = extra {
        for (key, value) in extra {
            if key != "v" && key != "error" {
                object.insert(key, value);
            }
        }
    }
    encode_value(&Value::Object(object), opts.format)
}

fn encode_value(value: &Value, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => serde_json::to_string(value).unwrap_or_default(),
        OutputFormat::Toon => xai_grok_tools::toon_encode(value).unwrap_or_default(),
    }
}

fn project_reply(method: &str, fields: Value, opts: &RenderOptions) -> Value {
    let src = match fields {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".to_owned(), other);
            map
        }
    };
    let mut out = Map::new();
    out.insert("v".to_owned(), Value::from(1u64));
    match method {
        "look" => project_look(&mut out, &src, opts),
        "subagents" => project_subagents(&mut out, &src, opts),
        "transcript" => project_transcript(&mut out, &src, opts),
        "sessions" => project_sessions(&mut out, &src, opts),
        "plan" => project_plan(&mut out, &src, opts),
        "owns" => project_owns(&mut out, &src, opts),
        "resolve" => project_resolve(&mut out, &src, opts),
        "subscribe" => project_subscribe(&mut out, &src, opts),
        "events_since" => project_events_since(&mut out, &src, opts),
        "score" => project_score(&mut out, &src, opts),
        _ => project_status_or_passthrough(&mut out, &src, opts),
    }
    Value::Object(out)
}

fn project_look(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    let quiet = matches!(opts.verbosity, Verbosity::Quiet);
    let full = matches!(opts.verbosity, Verbosity::Full);
    copy_status(out, src);
    let turns = src
        .get("turns")
        .map(|turns| project_turns(turns, opts.verbosity, "summary"));
    if !quiet {
        let n = turns
            .as_ref()
            .and_then(Value::as_array)
            .map(|rows| rows.len() as u64)
            .or_else(|| src.get("n").and_then(Value::as_u64))
            .unwrap_or(0);
        out.insert("n".to_owned(), Value::from(n));
        copy_if_present(out, src, "goal");
        copy_if_present(out, src, "plan");
        copy_if_present(out, src, "pending_approval");
    }
    copy_if_present(out, src, "state");
    copy_if_present(out, src, "state_secs");
    copy_if_present(out, src, "secs_since_tool_call");
    copy_if_present(out, src, "pool_limits");
    if let Some(turns) = turns {
        out.insert("turns".to_owned(), turns);
    }
    let (descendants, bg_commands) = project_nested_tables(src, "descendants", opts, quiet);
    if let Some(descendants) = descendants {
        out.insert("descendants".to_owned(), descendants);
    }
    if !quiet {
        if let Some(bg_commands) = bg_commands {
            out.insert("bg_commands".to_owned(), bg_commands);
        }
    }
    if full {
        copy_if_present(out, src, "todos");
        copy_if_present(out, src, "dirty_files");
    }
}

fn project_subagents(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    let quiet = matches!(opts.verbosity, Verbosity::Quiet);
    copy_status(out, src);
    let table_key = if src.contains_key("descendants") {
        "descendants"
    } else {
        "subagents"
    };
    let (descendants, bg_commands) = project_nested_tables(src, table_key, opts, quiet);
    if !quiet {
        let n = descendants
            .as_ref()
            .and_then(Value::as_array)
            .map(|rows| rows.len() as u64)
            .unwrap_or(0);
        out.insert("n".to_owned(), Value::from(n));
    }
    if let Some(descendants) = descendants {
        out.insert(table_key.to_owned(), descendants);
    }
    if !quiet {
        if let Some(bg_commands) = bg_commands {
            out.insert("bg_commands".to_owned(), bg_commands);
        }
        copy_if_present(out, src, "note");
    }
}

fn project_transcript(
    out: &mut Map<String, Value>,
    src: &Map<String, Value>,
    opts: &RenderOptions,
) {
    let quiet = matches!(opts.verbosity, Verbosity::Quiet);
    copy_status(out, src);
    let turns = src
        .get("turns")
        .map(|turns| project_turns(turns, opts.verbosity, "text"));
    if !quiet {
        let n = turns
            .as_ref()
            .and_then(Value::as_array)
            .map(|rows| rows.len() as u64)
            .or_else(|| src.get("n").and_then(Value::as_u64));
        if let Some(n) = n {
            out.insert("n".to_owned(), Value::from(n));
        }
        copy_if_present(out, src, "session_id");
        copy_if_present(out, src, "since_turn_id");
    }
    if let Some(turns) = turns {
        out.insert("turns".to_owned(), turns);
    }
}

fn project_sessions(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    copy_status(out, src);
    let quiet = matches!(opts.verbosity, Verbosity::Quiet);
    if let Some(rows) = src.get("sessions").and_then(Value::as_array) {
        let sessions = rows
            .iter()
            .map(|row| project_session_row(row, quiet))
            .collect();
        out.insert("sessions".to_owned(), Value::Array(sessions));
    }
}

fn project_plan(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    match opts.verbosity {
        Verbosity::Quiet => {
            copy_if_present(out, src, "path");
            copy_if_present(out, src, "error");
        }
        Verbosity::Normal | Verbosity::Full => copy_all_except_v(out, src),
    }
}

fn project_owns(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    match opts.verbosity {
        Verbosity::Quiet => {
            copy_if_present(out, src, "layer");
            copy_if_present(out, src, "write_set");
            copy_if_present(out, src, "error");
        }
        Verbosity::Normal | Verbosity::Full => copy_all_except_v(out, src),
    }
}

fn project_resolve(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    match opts.verbosity {
        Verbosity::Quiet => {
            if src.contains_key("id") {
                copy_if_present(out, src, "id");
            } else {
                copy_if_present(out, src, "session_id");
            }
            copy_if_present(out, src, "error");
        }
        Verbosity::Normal | Verbosity::Full => copy_all_except_v(out, src),
    }
}

fn project_subscribe(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    match opts.verbosity {
        Verbosity::Quiet => {
            copy_if_present(out, src, "seq");
            copy_if_present(out, src, "error");
        }
        Verbosity::Normal | Verbosity::Full => copy_all_except_v(out, src),
    }
}

fn project_events_since(
    out: &mut Map<String, Value>,
    src: &Map<String, Value>,
    opts: &RenderOptions,
) {
    match opts.verbosity {
        Verbosity::Quiet => {
            if src.contains_key("seq") {
                copy_if_present(out, src, "seq");
            } else {
                copy_if_present(out, src, "since_seq");
            }
            copy_if_present(out, src, "error");
            if let Some(events) = src.get("events").and_then(Value::as_array) {
                let rows = events
                    .iter()
                    .map(|event| {
                        let mut row = Map::new();
                        if let Some(seq) = event.get("seq") {
                            row.insert("seq".to_owned(), seq.clone());
                        }
                        Value::Object(row)
                    })
                    .collect();
                out.insert("events".to_owned(), Value::Array(rows));
            }
        }
        Verbosity::Normal | Verbosity::Full => copy_all_except_v(out, src),
    }
}

fn project_score(out: &mut Map<String, Value>, src: &Map<String, Value>, opts: &RenderOptions) {
    match opts.verbosity {
        Verbosity::Quiet => {
            copy_if_present(out, src, "score");
            copy_if_present(out, src, "error");
        }
        Verbosity::Normal | Verbosity::Full => copy_all_except_v(out, src),
    }
}

fn project_status_or_passthrough(
    out: &mut Map<String, Value>,
    src: &Map<String, Value>,
    opts: &RenderOptions,
) {
    match opts.verbosity {
        Verbosity::Quiet => copy_status(out, src),
        Verbosity::Normal | Verbosity::Full => copy_all_except_v(out, src),
    }
}

fn project_nested_tables(
    src: &Map<String, Value>,
    descendant_key: &str,
    opts: &RenderOptions,
    quiet: bool,
) -> (Option<Value>, Option<Value>) {
    if opts.depth == 0 {
        return (None, None);
    }
    let original: Vec<DescendantRow> = src
        .get(descendant_key)
        .and_then(Value::as_array)
        .map(|rows| rows.iter().map(descendant_from_value).collect())
        .unwrap_or_default();
    let visible = filter_descendants_by_depth(&original, opts.depth);
    let descendants = src.contains_key(descendant_key).then(|| {
        Value::Array(
            visible
                .iter()
                .map(|row| project_descendant_row(row, quiet))
                .collect(),
        )
    });
    let bg_commands = if quiet {
        None
    } else {
        src.get("bg_commands")
            .and_then(Value::as_array)
            .map(|rows| {
                let commands: Vec<BgCommandRow> = rows.iter().map(bg_from_value).collect();
                let session_id = src.get("session_id").and_then(Value::as_str);
                let filtered = filter_bg_commands_for_visible_owners(
                    &commands, &original, &visible, session_id,
                );
                Value::Array(filtered.iter().map(project_bg_command_row).collect())
            })
    };
    (descendants, bg_commands)
}

fn project_turns(turns: &Value, verbosity: Verbosity, text_key: &str) -> Value {
    let Some(items) = turns.as_array() else {
        return turns.clone();
    };
    Value::Array(
        items
            .iter()
            .map(|turn| project_turn_row(turn, verbosity, text_key))
            .collect(),
    )
}

fn project_turn_row(turn: &Value, verbosity: Verbosity, text_key: &str) -> Value {
    let mut row = Map::new();
    row.insert(
        "id".to_owned(),
        turn.get("id")
            .cloned()
            .unwrap_or_else(|| Value::String(String::new())),
    );
    match verbosity {
        Verbosity::Quiet => {}
        Verbosity::Normal => {
            let text = match turn.get(text_key) {
                Some(Value::String(raw)) => Value::String(flatten_trim(raw)),
                Some(other) => other.clone(),
                None => Value::String(String::new()),
            };
            row.insert(text_key.to_owned(), text);
        }
        Verbosity::Full => {
            row.insert(
                text_key.to_owned(),
                turn.get(text_key)
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new())),
            );
            if let Some(started) = turn
                .get("started_at")
                .filter(|value| started_at_present(value))
            {
                row.insert("started_at".to_owned(), started.clone());
            }
        }
    }
    Value::Object(row)
}

fn project_session_row(row: &Value, quiet: bool) -> Value {
    let mut object = Map::new();
    object.insert(
        "id".to_owned(),
        row.get("id")
            .cloned()
            .unwrap_or_else(|| Value::String(String::new())),
    );
    if !quiet {
        object.insert(
            "title".to_owned(),
            row.get("title")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
        );
        object.insert(
            "act_armed".to_owned(),
            row.get("act_armed").cloned().unwrap_or(Value::Bool(false)),
        );
        object.insert(
            "binary_version".to_owned(),
            row.get("binary_version")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
        );
        object.insert(
            "binary_built_at".to_owned(),
            row.get("binary_built_at")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
        );
    }
    Value::Object(object)
}

fn descendant_from_value(value: &Value) -> DescendantRow {
    DescendantRow {
        id: value_string(value, "id"),
        layer: value_string(value, "layer"),
        parent: value_string(value, "parent"),
        state: value_string(value, "state"),
        tool: value_string(value, "tool"),
        elapsed_secs: value_u64(value.get("elapsed").or_else(|| value.get("elapsed_secs"))),
        state_secs: value_u64(value.get("state_secs")),
        secs_since_tool_call: value.get("secs_since_tool_call").and_then(|v| match v {
            Value::Null => None,
            Value::Number(n) => n
                .as_u64()
                .or_else(|| n.as_i64().and_then(|i| u64::try_from(i).ok())),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }),
        last_line: super::look_contract::clip_last_line(&value_string(value, "last_line")),
    }
}

fn bg_from_value(value: &Value) -> BgCommandRow {
    BgCommandRow {
        owner: value_string(value, "owner"),
        command: value_string(value, "command"),
        elapsed_secs: value_u64(value.get("elapsed").or_else(|| value.get("elapsed_secs"))),
    }
}

fn value_string(row: &Value, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

fn value_u64(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(number)) => number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|n| u64::try_from(n).ok()))
            .unwrap_or(0),
        Some(Value::String(text)) => text.parse().unwrap_or(0),
        _ => 0,
    }
}

fn started_at_present(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) if text.is_empty() => false,
        _ => true,
    }
}

/// Quiet and normal replace line feed and carriage return, then trim, matching today's wire.
fn flatten_trim(raw: &str) -> String {
    raw.replace(['\n', '\r'], " ").trim().to_owned()
}

fn copy_status(out: &mut Map<String, Value>, src: &Map<String, Value>) {
    copy_if_present(out, src, "ok");
    copy_if_present(out, src, "error");
}

fn copy_if_present(out: &mut Map<String, Value>, src: &Map<String, Value>, key: &str) {
    if let Some(value) = src.get(key) {
        out.insert(key.to_owned(), value.clone());
    }
}

fn copy_all_except_v(out: &mut Map<String, Value>, src: &Map<String, Value>) {
    for (key, value) in src {
        if key != "v" {
            out.insert(key.clone(), value.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    const TURN_END_NL: &str = "first line\nsecond line\n";
    const TURN_START_NL: &str = "\nstarts with newline";
    const STARTED_AT: &str = "2026-12-13T00:00:00Z";
    const DEPTH_FULL: u32 = 2;

    fn look_fields() -> Value {
        json!({
            "ok": "look",
            "n": 2,
            "goal": "ship the bus",
            "plan": "/tmp/plan.md",
            "pending_approval": "",
            "state": "thinking",
            "turns": [
                {
                    "id": "1640",
                    "summary": TURN_END_NL,
                    "started_at": STARTED_AT
                },
                {
                    "id": "1654",
                    "summary": TURN_START_NL
                }
            ],
            "descendants": [
                {
                    "id": "l2-1",
                    "layer": "L2",
                    "parent": "l1",
                    "state": "thinking",
                    "tool": "bash",
                    "elapsed": 3
                },
                {
                    "id": "l3-1",
                    "layer": "L3",
                    "parent": "l2-1",
                    "state": "tool_running",
                    "tool": "",
                    "elapsed": 1
                }
            ],
            "bg_commands": [
                {
                    "owner": "l2-1",
                    "command": "sleep 10",
                    "elapsed": 2
                }
            ],
            "todos": ["write the renderer"],
            "dirty_files": ["src/session_bus/output.rs"]
        })
    }

    fn subagents_fields() -> Value {
        let look = look_fields();
        json!({
            "ok": "subagents",
            "n": 2,
            "descendants": look.get("descendants").cloned().expect("look descendants fixture"),
            "bg_commands": look.get("bg_commands").cloned().expect("look bg_commands fixture"),
            "note": "nested L2 and L3 agents have no socket of their own"
        })
    }

    fn transcript_fields() -> Value {
        json!({
            "ok": "transcript",
            "n": 2,
            "session_id": "s1",
            "since_turn_id": "1640",
            "turns": [
                {
                    "id": "1640",
                    "text": TURN_END_NL,
                    "started_at": STARTED_AT
                },
                {
                    "id": "1654",
                    "text": TURN_START_NL
                }
            ]
        })
    }

    fn sessions_fields() -> Value {
        json!({
            "sessions": [
                {
                    "id": "s1",
                    "title": "Grok OSS",
                    "act_armed": true,
                    "binary_version": "1.0.45",
                    "binary_built_at": "2026-12-01T00:00:00Z"
                },
                {
                    "id": "s2",
                    "title": "",
                    "act_armed": false,
                    "binary_version": "",
                    "binary_built_at": ""
                }
            ]
        })
    }

    fn flatten_trim(raw: &str) -> String {
        raw.replace(['\n', '\r'], " ").trim().to_string()
    }

    fn parse_json_object(text: &str) -> Value {
        let value: Value = serde_json::from_str(text).unwrap_or_else(|err| {
            panic!("JSON must be one object: {err}; body {text:?}");
        });
        assert!(value.is_object(), "JSON must be one object, got {value:?}");
        value
    }

    fn parse_toon_object(text: &str) -> Value {
        assert!(
            !text.trim().is_empty(),
            "TOON output must be non-empty; body {text:?}"
        );
        let value = xai_grok_tools::toon_decode(text).unwrap_or_else(|err| {
            panic!("TOON must decode: {err}; body {text:?}");
        });
        assert!(
            value.is_object(),
            "TOON must decode to one object, got {value:?}"
        );
        value
    }

    fn parse_rendered(
        method: &str,
        fields: Value,
        format: OutputFormat,
        verbosity: Verbosity,
        depth: u32,
    ) -> Value {
        let text = render_reply(
            method,
            fields,
            &RenderOptions {
                format,
                verbosity,
                depth,
            },
        );
        match format {
            OutputFormat::Json => parse_json_object(&text),
            OutputFormat::Toon => parse_toon_object(&text),
        }
    }

    fn object_keys(value: &Value) -> BTreeSet<String> {
        match value {
            Value::Object(map) => map.keys().cloned().collect(),
            _ => BTreeSet::new(),
        }
    }

    fn key_shape(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut out = serde_json::Map::new();
                for (k, v) in map {
                    out.insert(k.clone(), key_shape(v));
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(key_shape).collect()),
            _ => Value::Null,
        }
    }

    fn assert_v1(value: &Value) {
        assert_eq!(
            value.get("v").and_then(Value::as_u64),
            Some(1),
            "render_reply writes v: 1, got {value:?}"
        );
    }

    fn assert_has_keys(value: &Value, required: &[&str]) {
        let have = object_keys(value);
        for key in required {
            assert!(
                have.contains(*key),
                "missing key {key} in {have:?} from {value:?}"
            );
        }
    }

    fn assert_absent_keys(value: &Value, forbidden: &[&str]) {
        let have = object_keys(value);
        for key in forbidden {
            assert!(
                !have.contains(*key),
                "unexpected key {key} in {have:?} from {value:?}"
            );
        }
    }

    fn assert_exact_row_keys(rows: &Value, expected: &[&str]) {
        let expected: BTreeSet<&str> = expected.iter().copied().collect();
        let Some(items) = rows.as_array() else {
            panic!("expected array of objects, got {rows:?}");
        };
        assert!(
            !items.is_empty(),
            "expected a non-empty array of objects, got {rows:?}"
        );
        for (i, item) in items.iter().enumerate() {
            let have = object_keys(item);
            let have_refs: BTreeSet<&str> = have.iter().map(String::as_str).collect();
            assert_eq!(
                have_refs, expected,
                "row {i} field names {have:?} != {expected:?} in {item:?}"
            );
        }
    }

    fn assert_row_omits_fields(rows: &Value, forbidden: &[&str]) {
        let Some(items) = rows.as_array() else {
            panic!("expected array of objects, got {rows:?}");
        };
        for (i, item) in items.iter().enumerate() {
            let have = object_keys(item);
            for key in forbidden {
                assert!(
                    !have.contains(*key),
                    "row {i} must not include {key}, got {have:?} in {item:?}"
                );
            }
        }
    }

    fn turn_field<'a>(parsed: &'a Value, index: usize, field: &str) -> &'a str {
        parsed
            .get("turns")
            .and_then(Value::as_array)
            .and_then(|turns| turns.get(index))
            .and_then(|turn| turn.get(field))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("missing turns[{index}].{field} in {parsed}"))
    }

    fn turn_row(parsed: &Value, index: usize) -> &Value {
        parsed
            .get("turns")
            .and_then(Value::as_array)
            .and_then(|turns| turns.get(index))
            .unwrap_or_else(|| panic!("missing turns[{index}] in {parsed}"))
    }

    fn agent_rows(parsed: &Value) -> &Value {
        parsed
            .get("descendants")
            .or_else(|| parsed.get("subagents"))
            .unwrap_or_else(|| panic!("missing descendants/subagents in {parsed}"))
    }

    fn assert_toon_json_match(
        method: &str,
        fields: &Value,
        verbosity: Verbosity,
        depth: u32,
    ) -> (Value, Value) {
        let json = parse_rendered(method, fields.clone(), OutputFormat::Json, verbosity, depth);
        let toon = parse_rendered(method, fields.clone(), OutputFormat::Toon, verbosity, depth);
        assert_v1(&json);
        assert_v1(&toon);
        assert_eq!(
            key_shape(&json),
            key_shape(&toon),
            "{method} {verbosity:?}: TOON and JSON must have the same keys and row shapes; json={json:?} toon={toon:?}"
        );
        (json, toon)
    }

    #[test]
    fn render_look_toon_and_json_match_keys_for_quiet_normal_and_full() {
        let fields = look_fields();
        for verbosity in [Verbosity::Quiet, Verbosity::Normal, Verbosity::Full] {
            let (json, _toon) = assert_toon_json_match("look", &fields, verbosity, DEPTH_FULL);
            assert_has_keys(&json, &["v", "state", "turns"]);
            match verbosity {
                Verbosity::Quiet => {
                    assert_absent_keys(
                        &json,
                        &[
                            "n",
                            "goal",
                            "plan",
                            "pending_approval",
                            "todos",
                            "dirty_files",
                            "bg_commands",
                        ],
                    );
                    assert_exact_row_keys(json.get("turns").expect("quiet look turns"), &["id"]);
                    assert_exact_row_keys(
                        json.get("descendants").expect("quiet look descendants"),
                        &["id", "layer", "state"],
                    );
                }
                Verbosity::Normal => {
                    assert_has_keys(
                        &json,
                        &[
                            "n",
                            "goal",
                            "plan",
                            "pending_approval",
                            "state",
                            "turns",
                            "descendants",
                            "bg_commands",
                        ],
                    );
                    assert_absent_keys(&json, &["todos", "dirty_files"]);
                    assert_exact_row_keys(
                        json.get("turns").expect("normal look turns"),
                        &["id", "summary"],
                    );
                    assert_exact_row_keys(
                        json.get("descendants").expect("normal look descendants"),
                        &[
                            "id",
                            "layer",
                            "parent",
                            "state",
                            "tool",
                            "elapsed",
                            "state_secs",
                        ],
                    );
                    assert_exact_row_keys(
                        json.get("bg_commands").expect("normal look bg_commands"),
                        &["owner", "command", "elapsed"],
                    );
                }
                Verbosity::Full => {
                    assert_has_keys(
                        &json,
                        &[
                            "n",
                            "goal",
                            "plan",
                            "pending_approval",
                            "state",
                            "turns",
                            "descendants",
                            "bg_commands",
                            "todos",
                            "dirty_files",
                        ],
                    );
                    assert_exact_row_keys(
                        json.get("descendants").expect("full look descendants"),
                        &[
                            "id",
                            "layer",
                            "parent",
                            "state",
                            "tool",
                            "elapsed",
                            "state_secs",
                        ],
                    );
                    assert_exact_row_keys(
                        json.get("bg_commands").expect("full look bg_commands"),
                        &["owner", "command", "elapsed"],
                    );
                    assert_eq!(
                        turn_row(&json, 0).get("started_at").and_then(Value::as_str),
                        Some(STARTED_AT),
                        "full look includes started_at when present"
                    );
                    assert!(
                        turn_row(&json, 1).get("started_at").is_none(),
                        "full look omits started_at when the source has no real time"
                    );
                    assert_eq!(turn_field(&json, 0, "summary"), TURN_END_NL);
                    assert_eq!(turn_field(&json, 1, "summary"), TURN_START_NL);
                }
            }
        }
    }

    #[test]
    fn render_subagents_toon_and_json_match_keys_for_quiet_normal_and_full() {
        let fields = subagents_fields();
        for verbosity in [Verbosity::Quiet, Verbosity::Normal, Verbosity::Full] {
            let (json, _toon) = assert_toon_json_match("subagents", &fields, verbosity, DEPTH_FULL);
            match verbosity {
                Verbosity::Quiet => {
                    assert_absent_keys(&json, &["n", "note", "bg_commands"]);
                    assert_exact_row_keys(agent_rows(&json), &["id", "layer", "state"]);
                }
                Verbosity::Normal | Verbosity::Full => {
                    assert_has_keys(&json, &["n", "note", "bg_commands"]);
                    assert_exact_row_keys(
                        agent_rows(&json),
                        &[
                            "id",
                            "layer",
                            "parent",
                            "state",
                            "tool",
                            "elapsed",
                            "state_secs",
                        ],
                    );
                    assert_exact_row_keys(
                        json.get("bg_commands").expect("subagents bg_commands"),
                        &["owner", "command", "elapsed"],
                    );
                }
            }
        }
    }

    #[test]
    fn render_transcript_toon_and_json_match_keys_for_quiet_normal_and_full() {
        let fields = transcript_fields();
        for verbosity in [Verbosity::Quiet, Verbosity::Normal, Verbosity::Full] {
            let (json, _toon) = assert_toon_json_match("transcript", &fields, verbosity, 0);
            assert_has_keys(&json, &["v", "turns"]);
            match verbosity {
                Verbosity::Quiet => {
                    assert_exact_row_keys(
                        json.get("turns").expect("quiet transcript turns"),
                        &["id"],
                    );
                    assert_absent_keys(&json, &["n"]);
                }
                Verbosity::Normal => {
                    assert_has_keys(&json, &["n", "turns"]);
                    assert_exact_row_keys(
                        json.get("turns").expect("normal transcript turns"),
                        &["id", "text"],
                    );
                    assert_eq!(turn_field(&json, 0, "text"), flatten_trim(TURN_END_NL));
                    assert_eq!(turn_field(&json, 1, "text"), flatten_trim(TURN_START_NL));
                }
                Verbosity::Full => {
                    assert_eq!(turn_field(&json, 0, "text"), TURN_END_NL);
                    assert_eq!(turn_field(&json, 1, "text"), TURN_START_NL);
                    assert_eq!(
                        turn_row(&json, 0).get("started_at").and_then(Value::as_str),
                        Some(STARTED_AT)
                    );
                    assert!(turn_row(&json, 1).get("started_at").is_none());
                }
            }
        }
    }

    #[test]
    fn render_sessions_toon_and_json_match_keys_for_quiet_normal_and_full() {
        let fields = sessions_fields();
        let mut normal_shape: Option<Value> = None;
        for verbosity in [Verbosity::Quiet, Verbosity::Normal, Verbosity::Full] {
            let (json, _toon) = assert_toon_json_match("sessions", &fields, verbosity, 0);
            let rows = json.get("sessions").expect("sessions table");
            match verbosity {
                Verbosity::Quiet => {
                    assert_exact_row_keys(rows, &["id"]);
                }
                Verbosity::Normal => {
                    assert_exact_row_keys(
                        rows,
                        &[
                            "id",
                            "title",
                            "act_armed",
                            "binary_version",
                            "binary_built_at",
                        ],
                    );
                    normal_shape = Some(key_shape(&json));
                }
                Verbosity::Full => {
                    assert_eq!(
                        Some(key_shape(&json)),
                        normal_shape,
                        "sessions full matches today's normal fields"
                    );
                }
            }
        }
    }

    #[test]
    fn render_quiet_look_contains_only_ids_and_state() {
        let fields = look_fields();
        for format in [OutputFormat::Toon, OutputFormat::Json] {
            let depth0 = parse_rendered("look", fields.clone(), format, Verbosity::Quiet, 0);
            assert_v1(&depth0);
            assert_eq!(
                depth0.get("state").and_then(Value::as_str),
                Some("thinking")
            );
            assert_exact_row_keys(depth0.get("turns").expect("quiet look turns"), &["id"]);
            assert_eq!(turn_field(&depth0, 0, "id"), "1640");
            assert_eq!(turn_field(&depth0, 1, "id"), "1654");
            assert!(
                depth0.get("descendants").is_none(),
                "depth 0 omits descendant ids, got {depth0:?}"
            );
            assert_absent_keys(
                &depth0,
                &[
                    "todos",
                    "dirty_files",
                    "goal",
                    "plan",
                    "pending_approval",
                    "n",
                ],
            );
            assert_row_omits_fields(
                depth0.get("turns").expect("quiet look turns"),
                &["summary", "text", "started_at"],
            );

            let depth2 =
                parse_rendered("look", fields.clone(), format, Verbosity::Quiet, DEPTH_FULL);
            assert_v1(&depth2);
            assert_eq!(
                depth2.get("state").and_then(Value::as_str),
                Some("thinking")
            );
            assert_exact_row_keys(
                depth2.get("descendants").expect("quiet look descendants"),
                &["id", "layer", "state"],
            );
            assert_row_omits_fields(
                depth2.get("descendants").expect("quiet look descendants"),
                &["parent", "tool", "elapsed"],
            );
            assert_absent_keys(&depth2, &["todos", "dirty_files", "bg_commands"]);
        }
    }

    #[test]
    fn render_full_keeps_newlines_in_turn_text() {
        let look = look_fields();
        let transcript = transcript_fields();
        for format in [OutputFormat::Toon, OutputFormat::Json] {
            let look_parsed =
                parse_rendered("look", look.clone(), format, Verbosity::Full, DEPTH_FULL);
            assert_eq!(turn_field(&look_parsed, 0, "summary"), TURN_END_NL);
            assert_eq!(turn_field(&look_parsed, 1, "summary"), TURN_START_NL);

            let transcript_parsed =
                parse_rendered("transcript", transcript.clone(), format, Verbosity::Full, 0);
            assert_eq!(turn_field(&transcript_parsed, 0, "text"), TURN_END_NL);
            assert_eq!(turn_field(&transcript_parsed, 1, "text"), TURN_START_NL);
            assert_eq!(
                turn_field(&look_parsed, 0, "summary").as_bytes(),
                TURN_END_NL.as_bytes()
            );
            assert_eq!(
                turn_field(&transcript_parsed, 0, "text").as_bytes(),
                TURN_END_NL.as_bytes()
            );
        }
    }

    #[test]
    fn normal_output_trims_flattened_turn_text_like_today() {
        let look = look_fields();
        let transcript = transcript_fields();
        for format in [OutputFormat::Toon, OutputFormat::Json] {
            let look_parsed =
                parse_rendered("look", look.clone(), format, Verbosity::Normal, DEPTH_FULL);
            assert_eq!(
                turn_field(&look_parsed, 0, "summary"),
                flatten_trim(TURN_END_NL)
            );
            assert_eq!(
                turn_field(&look_parsed, 1, "summary"),
                flatten_trim(TURN_START_NL)
            );
            assert!(
                !turn_field(&look_parsed, 0, "summary").ends_with('\n'),
                "normal look must trim a trailing newline"
            );
            assert!(
                !turn_field(&look_parsed, 1, "summary").starts_with('\n'),
                "normal look must trim a leading newline"
            );

            let transcript_parsed = parse_rendered(
                "transcript",
                transcript.clone(),
                format,
                Verbosity::Normal,
                0,
            );
            assert_eq!(
                turn_field(&transcript_parsed, 0, "text"),
                flatten_trim(TURN_END_NL)
            );
            assert_eq!(
                turn_field(&transcript_parsed, 1, "text"),
                flatten_trim(TURN_START_NL)
            );
        }
    }

    /// CLI only. MCP reports errors through the protocol.
    #[test]
    fn render_error_is_valid_toon_and_json() {
        let extra = json!({});
        let json_text = render_error(
            "no_session",
            extra.clone(),
            &RenderOptions {
                format: OutputFormat::Json,
                verbosity: Verbosity::Normal,
                depth: 0,
            },
        );
        let toon_text = render_error(
            "no_session",
            extra,
            &RenderOptions {
                format: OutputFormat::Toon,
                verbosity: Verbosity::Normal,
                depth: 0,
            },
        );
        let json = parse_json_object(&json_text);
        let toon = parse_toon_object(&toon_text);
        assert_v1(&json);
        assert_v1(&toon);
        assert_eq!(
            json.get("error").and_then(Value::as_str),
            Some("no_session")
        );
        assert_eq!(
            toon.get("error").and_then(Value::as_str),
            Some("no_session")
        );
        assert_eq!(
            key_shape(&json),
            key_shape(&toon),
            "error TOON and JSON must have the same keys"
        );
    }
}
