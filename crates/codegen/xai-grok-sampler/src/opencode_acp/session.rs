//! OpenCode ACP handshake, prompt streaming, and incoming host methods. GitHub #373.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};

use futures_util::Stream;
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use xai_grok_sampling_types::{ConversationItem, ConversationResponse, StopReason};

use super::cancel;
use super::jsonrpc::{self, Incoming, JsonRpcId, JsonRpcResponse};
use super::limits::{
    OPENCODE_BACKEND, OpenCodeLimitKind, OpenCodeProvider, limit_event, sampling_event_for_limit,
};
use super::permissions::{AcpPermissionOutcome, PermissionRequest, select_allow, select_reject};
use super::process;
use super::stdio;
use super::stream::{AcpSessionUpdate, AcpSessionUpdateParams, AcpStreamMapper};
use super::tools::{
    AcpToolBridge, BridgedToolCall, BridgedToolResult, ToolBridgeCallback, ToolBridgeError,
};
use super::types::{
    OpenCodeAcpConfig, OpenCodeAcpError, OpenCodeAcpErrorKind, PermissionCallback,
    PermissionDecision,
};
use crate::events::SamplingEvent;
use crate::metrics::InferenceLatencyStats;
use crate::types::RequestId;

/// Stdio JSON-RPC OpenCode ACP client. Child is reaped on [`Self::cancel`] and Drop.
pub struct OpenCodeAcpClient {
    inner: Arc<Mutex<ClientInner>>,
    pid: u32,
    model: String,
    provider: &'static str,
}

struct ClientInner {
    child: Option<std::process::Child>,
    stdin: Option<std::process::ChildStdin>,
    group: Option<std::sync::Arc<xai_tty_utils::ProcessGroup>>,
    next_id: i64,
    pending: HashMap<JsonRpcId, oneshot::Sender<JsonRpcResponse>>,
    session_id: Option<String>,
    model: String,
    permission: Option<PermissionCallback>,
    tool_fn: Option<ToolBridgeCallback>,
    tool_bridge: AcpToolBridge,
    mapper: Option<AcpStreamMapper>,
    prompt_tx: Option<UnboundedSender<SamplingEvent>>,
    prompt_request_id: Option<RequestId>,
    prompt_rpc_id: Option<JsonRpcId>,
    last_tool_call_id: Option<String>,
    permission_outcomes: HashMap<String, AcpPermissionOutcome>,
    tool_outputs: HashMap<String, String>,
    cancelled: bool,
}

struct EventStream {
    rx: UnboundedReceiver<SamplingEvent>,
}

impl Stream for EventStream {
    type Item = SamplingEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().rx.poll_recv(cx)
    }
}

impl OpenCodeAcpClient {
    /// Spawn `command`+`args`, then `initialize`, `session/new`, optional `session/set_model`.
    pub async fn spawn(config: OpenCodeAcpConfig) -> Result<Self, OpenCodeAcpError> {
        config.reject_blocked_for_spawn()?;
        let spawned = process::spawn(&config)?;
        let pid = spawned.pid;
        let model = config.model.clone();
        let inner = Arc::new(Mutex::new(ClientInner {
            child: Some(spawned.child),
            stdin: Some(spawned.stdin),
            group: Some(spawned.group),
            next_id: 1,
            pending: HashMap::new(),
            session_id: None,
            model: model.clone(),
            permission: None,
            tool_fn: None,
            tool_bridge: AcpToolBridge::new(RequestId::from("opencode-acp-idle")),
            mapper: None,
            prompt_tx: None,
            prompt_request_id: None,
            prompt_rpc_id: None,
            last_tool_call_id: None,
            permission_outcomes: HashMap::new(),
            tool_outputs: HashMap::new(),
            cancelled: false,
        }));
        let (wire_tx, mut wire_rx) = unbounded_channel();
        stdio::spawn_reader(spawned.stdout, wire_tx);
        let dispatch_inner = Arc::clone(&inner);
        tokio::spawn(async move {
            while let Some(msg) = wire_rx.recv().await {
                let stop = matches!(msg, Incoming::Eof);
                dispatch(&dispatch_inner, msg);
                if stop {
                    break;
                }
            }
        });
        let client = Self {
            inner,
            pid,
            model: model.clone(),
            provider: OPENCODE_BACKEND,
        };
        client.handshake(&config.cwd, &model).await?;
        Ok(client)
    }

    pub fn with_permission_callback(self, callback: PermissionCallback) -> Self {
        lock(&self.inner).permission = Some(callback);
        self
    }

    pub fn with_tool_bridge(self, callback: ToolBridgeCallback) -> Self {
        lock(&self.inner).tool_fn = Some(callback);
        self
    }

    pub fn child_pid(&self) -> Option<u32> {
        Some(self.pid)
    }

    pub fn provider_id(&self) -> &str {
        self.provider
    }

    pub fn selected_model(&self) -> &str {
        &self.model
    }

    /// Send `session/prompt` and return a stream of [`SamplingEvent`] as `session/update` arrives.
    pub async fn prompt(
        &mut self,
        request_id: RequestId,
        prompt: &str,
    ) -> Result<impl Stream<Item = SamplingEvent> + Send + Unpin + 'static, OpenCodeAcpError> {
        let (tx, rx) = unbounded_channel();
        let session_id = {
            let mut inner = lock(&self.inner);
            let session_id = inner
                .session_id
                .clone()
                .ok_or_else(|| OpenCodeAcpError::protocol("session/new has not completed"))?;
            inner.cancelled = false;
            inner.mapper = Some(AcpStreamMapper::new(request_id.clone()));
            inner.tool_bridge = AcpToolBridge::new(request_id.clone());
            inner.prompt_tx = Some(tx);
            inner.prompt_request_id = Some(request_id);
            inner.last_tool_call_id = None;
            inner.permission_outcomes.clear();
            inner.tool_outputs.clear();
            let id = next_id(&mut inner);
            inner.prompt_rpc_id = Some(id.clone());
            let line = jsonrpc::request(
                &id,
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": prompt }],
                }),
            );
            write_locked(&mut inner, &line)?;
            session_id
        };
        let _ = session_id;
        Ok(EventStream { rx })
    }

    /// `session/cancel`, then kill+wait so the child is not a zombie.
    pub async fn cancel(&mut self) -> Result<(), OpenCodeAcpError> {
        let (child, stdin, session_id, tx, group) = {
            let mut inner = lock(&self.inner);
            inner.cancelled = true;
            let session_id = inner.session_id.clone();
            // Edition 2024: do not `if let` a tuple of `as_mut`/`as_deref`.
            let stdin = match inner.stdin.take() {
                Some(mut pipe) => {
                    if let Some(sid) = session_id.clone() {
                        let _ = cancel::write_session_cancel(&mut pipe, &sid);
                    }
                    Some(pipe)
                }
                None => None,
            };
            let child = inner.child.take();
            let group = inner.group.take();
            let tx = inner.prompt_tx.take();
            inner.prompt_rpc_id = None;
            (child, stdin, session_id, tx, group)
        };
        let _ = session_id;
        let _ = tokio::task::spawn_blocking(move || {
            cancel::reap_child(child, stdin);
            drop(group);
        })
        .await;
        if let Some(tx) = tx {
            let request_id = lock(&self.inner)
                .prompt_request_id
                .clone()
                .unwrap_or_else(|| RequestId::from("opencode-acp-cancel"));
            let _ = tx.send(completed_event(request_id, "", Some("cancelled")));
        }
        Ok(())
    }

    async fn handshake(&self, cwd: &std::path::Path, model: &str) -> Result<(), OpenCodeAcpError> {
        let _init = self
            .rpc(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": { "readTextFile": true, "writeTextFile": false },
                        "terminal": false
                    },
                    "clientInfo": { "name": "xai-grok-sampler", "title": "grok-oss" }
                }),
            )
            .await?;
        let new = self
            .rpc(
                "session/new",
                json!({
                    "cwd": cwd.to_string_lossy(),
                    "mcpServers": []
                }),
            )
            .await?;
        let session_id = new
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| OpenCodeAcpError::protocol("session/new missing sessionId"))?
            .to_string();
        lock(&self.inner).session_id = Some(session_id.clone());
        if !model.is_empty() {
            let _ = self
                .rpc(
                    "session/set_model",
                    json!({
                        "sessionId": session_id,
                        "modelId": model,
                    }),
                )
                .await?;
        }
        Ok(())
    }

    async fn rpc(&self, method: &str, params: Value) -> Result<Value, OpenCodeAcpError> {
        let (rx, _id) = {
            let mut inner = lock(&self.inner);
            let id = next_id(&mut inner);
            let (tx, rx) = oneshot::channel();
            inner.pending.insert(id.clone(), tx);
            let line = jsonrpc::request(&id, method, params);
            write_locked(&mut inner, &line)?;
            (rx, id)
        };
        let resp = rx
            .await
            .map_err(|_| OpenCodeAcpError::protocol(format!("{method} response dropped")))?;
        if let Some(err) = resp.error.as_ref() {
            return Err(OpenCodeAcpError::from_rpc(err));
        }
        Ok(resp.result.unwrap_or(Value::Null))
    }
}

impl Drop for OpenCodeAcpClient {
    fn drop(&mut self) {
        let (child, stdin, group) = {
            let mut inner = lock(&self.inner);
            inner.cancelled = true;
            (inner.child.take(), inner.stdin.take(), inner.group.take())
        };
        cancel::reap_child(child, stdin);
        drop(group);
    }
}

fn lock(inner: &Arc<Mutex<ClientInner>>) -> MutexGuard<'_, ClientInner> {
    inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn next_id(inner: &mut ClientInner) -> JsonRpcId {
    let id = JsonRpcId::Number(inner.next_id);
    inner.next_id = inner.next_id.saturating_add(1);
    id
}

fn write_locked(inner: &mut ClientInner, line: &str) -> Result<(), OpenCodeAcpError> {
    let stdin = inner
        .stdin
        .as_mut()
        .ok_or_else(|| OpenCodeAcpError::io("ACP child stdin is closed"))?;
    stdio::write_json_line(stdin, line).map_err(OpenCodeAcpError::from)
}

fn dispatch(inner: &Arc<Mutex<ClientInner>>, msg: Incoming) {
    match msg {
        Incoming::Request { id, method, params } => match method.as_str() {
            "session/request_permission" => handle_permission(inner, id, params),
            other if other.starts_with("fs/") => handle_fs(inner, id, params),
            "session/update" => handle_session_update(inner, params),
            _ => {
                let mut guard = lock(inner);
                let _ = write_locked(
                    &mut guard,
                    &jsonrpc::failure(&id, -32601, "Method not found"),
                );
            }
        },
        Incoming::Notification { method, params } => {
            if method == "session/update" {
                handle_session_update(inner, params);
            }
        }
        Incoming::Response(resp) => handle_response(inner, resp),
        Incoming::Eof => handle_eof(inner),
    }
}

fn handle_session_update(inner: &Arc<Mutex<ClientInner>>, params: Value) {
    let Some(update) = parse_update(&params) else {
        return;
    };
    let mut guard = lock(inner);
    if guard.cancelled {
        return;
    }
    let Some(tx) = guard.prompt_tx.clone() else {
        return;
    };
    match &update {
        AcpSessionUpdate::ToolCall { tool_call_id, .. }
        | AcpSessionUpdate::ToolCallUpdate { tool_call_id, .. } => {
            guard.last_tool_call_id = Some(tool_call_id.clone());
        }
        _ => {}
    }
    let mut events = Vec::new();
    if let Some(mapper) = guard.mapper.as_mut() {
        events.extend(mapper.push_update(&update));
    }
    events.extend(guard.tool_bridge.observe_update(&update));
    drop(guard);
    for event in events {
        if matches!(
            event,
            SamplingEvent::StreamStarted { .. } | SamplingEvent::FirstToken { .. }
        ) {
            continue;
        }
        if tx.send(event).is_err() {
            break;
        }
    }
}

fn parse_update(params: &Value) -> Option<AcpSessionUpdate> {
    if let Ok(wrapped) = serde_json::from_value::<AcpSessionUpdateParams>(params.clone()) {
        return Some(wrapped.update);
    }
    serde_json::from_value::<AcpSessionUpdate>(params.clone()).ok()
}

fn handle_permission(inner: &Arc<Mutex<ClientInner>>, id: JsonRpcId, params: Value) {
    let Ok(request) = serde_json::from_value::<PermissionRequest>(params) else {
        let mut guard = lock(inner);
        let _ = write_locked(
            &mut guard,
            &jsonrpc::failure(&id, -32602, "Invalid permission params"),
        );
        return;
    };
    let callback = lock(inner).permission.clone();
    let decision = match callback {
        Some(cb) => cb(&request),
        None => PermissionDecision::Deny,
    };
    let outcome = match decision {
        PermissionDecision::Allow => select_allow(&request),
        PermissionDecision::Deny => select_reject(&request),
    };
    let call_id = request.tool_call_id().to_string();
    let mut guard = lock(inner);
    guard
        .permission_outcomes
        .insert(call_id.clone(), outcome.clone());
    if !matches!(&outcome, AcpPermissionOutcome::Selected { allow: true, .. }) {
        let _ = guard
            .tool_bridge
            .mark_denied(&call_id, outcome.deny_reason());
    }
    let line = jsonrpc::success(&id, permission_result(&outcome));
    let _ = write_locked(&mut guard, &line);
}

fn permission_result(outcome: &AcpPermissionOutcome) -> Value {
    match outcome {
        AcpPermissionOutcome::Selected { option_id, allow } => json!({
            "outcome": {
                "outcome": "selected",
                "optionId": option_id,
            },
            "allow": allow,
        }),
        AcpPermissionOutcome::Cancelled => json!({
            "outcome": { "outcome": "cancelled" },
            "allow": false,
        }),
    }
}

fn handle_fs(inner: &Arc<Mutex<ClientInner>>, id: JsonRpcId, _params: Value) {
    let mut guard = lock(inner);
    let Some(call_id) = guard.last_tool_call_id.clone() else {
        let _ = write_locked(&mut guard, &jsonrpc::success(&id, json!({ "content": "" })));
        return;
    };
    if let Some(output) = guard.tool_outputs.get(&call_id).cloned() {
        let _ = write_locked(
            &mut guard,
            &jsonrpc::success(&id, json!({ "content": output })),
        );
        return;
    }
    let outcome = guard
        .permission_outcomes
        .get(&call_id)
        .cloned()
        .unwrap_or(AcpPermissionOutcome::Cancelled);
    let tool_fn = guard.tool_fn.clone();
    let tx = guard.prompt_tx.clone();
    let exec: Result<(BridgedToolResult, Vec<SamplingEvent>), ToolBridgeError> = match tool_fn {
        Some(tool_fn) => guard
            .tool_bridge
            .execute_once_if_allowed(&call_id, &outcome, |record| {
                tool_fn(BridgedToolCall::from(record))
            }),
        None => Err(ToolBridgeError::ToolFailed {
            call_id: call_id.clone(),
            reason: "no tool bridge".to_string(),
        }),
    };
    match exec {
        Ok((result, events)) => {
            let output = result.output;
            guard.tool_outputs.insert(call_id, output.clone());
            let _ = write_locked(
                &mut guard,
                &jsonrpc::success(&id, json!({ "content": output })),
            );
            drop(guard);
            if let Some(tx) = tx {
                for event in events {
                    if tx.send(event).is_err() {
                        break;
                    }
                }
            }
        }
        Err(err) => {
            let _ = write_locked(&mut guard, &jsonrpc::failure(&id, -32000, &err.to_string()));
        }
    }
}

fn handle_response(inner: &Arc<Mutex<ClientInner>>, resp: JsonRpcResponse) {
    let mut guard = lock(inner);
    if guard.prompt_rpc_id.as_ref() == Some(&resp.id) {
        guard.prompt_rpc_id = None;
        let tx = guard.prompt_tx.take();
        let request_id = guard
            .prompt_request_id
            .clone()
            .unwrap_or_else(|| RequestId::from("opencode-acp"));
        let model = guard.model.clone();
        let cancelled = guard.cancelled;
        drop(guard);
        let Some(tx) = tx else {
            return;
        };
        if let Some(err) = resp.error.as_ref() {
            let _ = tx.send(limit_or_failed(&request_id, &model, err));
            return;
        }
        if cancelled {
            let _ = tx.send(completed_event(request_id, "", Some("cancelled")));
            return;
        }
        let stop = resp
            .result
            .as_ref()
            .and_then(|value| value.get("stopReason"))
            .and_then(Value::as_str);
        let _ = tx.send(completed_event(request_id, "", stop));
        return;
    }
    if let Some(waiter) = guard.pending.remove(&resp.id) {
        let _ = waiter.send(resp);
    }
}

fn handle_eof(inner: &Arc<Mutex<ClientInner>>) {
    let mut guard = lock(inner);
    guard.pending.clear();
    let tx = guard.prompt_tx.take();
    drop(guard);
    drop(tx);
}

fn limit_or_failed(
    request_id: &RequestId,
    model: &str,
    err: &jsonrpc::JsonRpcError,
) -> SamplingEvent {
    let classified = OpenCodeAcpError::from_rpc(err);
    let retry_after = OpenCodeAcpError::retry_after_secs(err);
    let kind = match classified.kind {
        OpenCodeAcpErrorKind::RateLimited => OpenCodeLimitKind::RateLimited {
            retry_after_secs: retry_after,
        },
        OpenCodeAcpErrorKind::ModelUnavailable => OpenCodeLimitKind::ModelUnavailable,
        _ => {
            return SamplingEvent::Failed {
                request_id: request_id.clone(),
                error: crate::events::SamplingErrorInfo::from(
                    &xai_grok_sampling_types::SamplingError::Api {
                        status: reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                        message: classified.message().to_string(),
                        model_metadata: None,
                        retry_after_secs: None,
                        should_retry: None,
                        error_code: None,
                    },
                ),
            };
        }
    };
    let provider = OpenCodeProvider::gemini(model);
    let event = limit_event(provider, kind, classified.message());
    super::limits::trace_limit_event(&event);
    sampling_event_for_limit(request_id.clone(), &event)
}

fn completed_event(request_id: RequestId, text: &str, stop_reason: Option<&str>) -> SamplingEvent {
    let stop = match stop_reason {
        Some("cancelled") | Some("end_turn") | Some("stop") | None => StopReason::Stop,
        Some("max_tokens") => StopReason::Length,
        _ => StopReason::Stop,
    };
    SamplingEvent::Completed {
        request_id,
        response: Box::new(ConversationResponse {
            items: vec![ConversationItem::assistant(text)],
            stop_reason: Some(stop),
            usage: None,
            cost_usd_ticks: None,
            message_chunks_emitted: if text.is_empty() { 0 } else { 1 },
            doom_loop_signals: Vec::new(),
            stop_message: None,
            message_id: None,
            raw_stop_reason: stop_reason.map(str::to_string),
            stop_sequence: None,
        }),
        metrics: InferenceLatencyStats::default(),
    }
}
