//! Newline-delimited JSON-RPC 2.0 for OpenCode ACP stdio. GitHub #373.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// JSON-RPC request id. Numeric ids match the mock `json_id` helper.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    Number(i64),
    String(String),
}

/// JSON-RPC error object. `data.retryAfter` is used for rate limits.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

/// JSON-RPC response (result or error) keyed by id.
#[derive(Debug, Clone)]
pub struct JsonRpcResponse {
    pub id: JsonRpcId,
    pub result: Option<Value>,
    pub error: Option<JsonRpcError>,
}

/// One parsed stdio line.
#[derive(Debug, Clone)]
pub enum Incoming {
    Request {
        id: JsonRpcId,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Response(JsonRpcResponse),
    Eof,
}

#[derive(Debug, Deserialize)]
struct Wire {
    #[serde(default)]
    id: Option<JsonRpcId>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Option<Value>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<JsonRpcError>,
}

/// Parse one newline JSON-RPC object. Invalid lines are ignored.
pub fn parse_line(line: &str) -> Option<Incoming> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let wire: Wire = serde_json::from_str(trimmed).ok()?;
    match (wire.method, wire.id) {
        (Some(method), Some(id)) => Some(Incoming::Request {
            id,
            method,
            params: wire.params.unwrap_or(Value::Null),
        }),
        (Some(method), None) => Some(Incoming::Notification {
            method,
            params: wire.params.unwrap_or(Value::Null),
        }),
        (None, Some(id)) => Some(Incoming::Response(JsonRpcResponse {
            id,
            result: wire.result,
            error: wire.error,
        })),
        (None, None) => None,
    }
}

pub fn request(id: &JsonRpcId, method: &str, params: Value) -> String {
    encode(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
}

pub fn notification(method: &str, params: Value) -> String {
    encode(&json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    }))
}

pub fn success(id: &JsonRpcId, result: Value) -> String {
    encode(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }))
}

pub fn failure(id: &JsonRpcId, code: i64, message: &str) -> String {
    encode(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    }))
}

fn encode(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| {
        "{\"jsonrpc\":\"2.0\",\"error\":{\"code\":-32603,\"message\":\"encode failed\"}}"
            .to_string()
    })
}
