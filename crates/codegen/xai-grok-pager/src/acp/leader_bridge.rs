//! Bridge a leader IPC connection into an `AcpClientChannel`.
//!
//! Adapts the leader's raw JSON string channels into the typed ACP channel interface.
//! ACP 5.6.1: crate-root `Client` is a connection builder. ByteStreams plus `Client.v1()`
//! is the v1 transport.

use std::sync::Arc;
use std::thread;

use anyhow::Result;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex as TokioMutex, mpsc};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use tokio_util::io::simplex;
use tokio_util::sync::CancellationToken;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{ByteStreams, Client};
use xai_acp_lib::{
    AcpClient, AcpClientChannel, AcpGatewayReceiver, AcpGatewaySender, acp_channels,
    acp_internal_error,
};
pub use xai_grok_shell::leader::ConnectionStatus;
use xai_grok_shell::leader::{LeaderConnection, LeaderReconnector, ReconnectPolicy};

const MAX_BUF: usize = 8 * 1024 * 1024;

/// ACP 5.6.1 / schema 1.22.0: `ProtocolVersion` is a `u16`. `ProtocolVersion::V1` is integer `1`.
/// A string `"1"` is not valid (`serde` rejects strings). Older leader IPC still emits that string
/// on initialize; `Client.v1()` then returns `-32602` (`initialize.protocolVersion must be a valid
/// ACP protocol version`). Coerce a numeric string to the integer before ByteStreams.
fn map_acp_protocol_version_line(json_line: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(json_line) else {
        return json_line.to_owned();
    };
    let Some(root) = value.as_object_mut() else {
        return json_line.to_owned();
    };
    let mut changed = false;
    for key in ["params", "result"] {
        if coerce_numeric_protocol_version(root.get_mut(key)) {
            changed = true;
        }
    }
    if !changed {
        return json_line.to_owned();
    }
    serde_json::to_string(&value).unwrap_or_else(|_| json_line.to_owned())
}

fn coerce_numeric_protocol_version(container: Option<&mut serde_json::Value>) -> bool {
    let Some(obj) = container.and_then(serde_json::Value::as_object_mut) else {
        return false;
    };
    let Some(serde_json::Value::String(raw)) = obj.get("protocolVersion") else {
        return false;
    };
    let Ok(n) = raw.parse::<u16>() else {
        return false;
    };
    obj.insert(
        "protocolVersion".into(),
        serde_json::Value::Number(serde_json::Number::from(u64::from(n))),
    );
    true
}

pub struct LeaderBridge {
    pub channel: AcpClientChannel,
    pub cancel: CancellationToken,
    pub thread_handle: thread::JoinHandle<Result<()>>,
}

/// How [`forward_outbound_line`] resolved one outbound line.
#[derive(Debug, PartialEq, Eq)]
enum ForwardOutcome {
    Sent,
    /// The connection the line was composed for died and a new one replaced it; the line was dropped.
    DroppedStale,
    Cancelled,
}

/// A failed send means the connection is dead. That duplicates the transcript; the reconnect re-init re-establishes
/// state explicitly instead. Scoping is by FIRST OBSERVED send failure, a best-effort heuristic. A pre-disconnect
/// line whose first send happens after the swap never fails and goes out on the new connection.
async fn forward_outbound_line(
    leader_tx: &TokioMutex<mpsc::UnboundedSender<String>>,
    cancel: &CancellationToken,
    mut pending: String,
) -> ForwardOutcome {
    let mut failed_on: Option<mpsc::UnboundedSender<String>> = None;
    loop {
        {
            let tx = leader_tx.lock().await;
            if let Some(ref dead) = failed_on
                && !tx.same_channel(dead)
            {
                return ForwardOutcome::DroppedStale;
            }
            pending = match tx.send(pending) {
                Ok(()) => return ForwardOutcome::Sent,
                Err(mpsc::error::SendError(returned)) => returned,
            };
            if failed_on.is_none() {
                failed_on = Some(tx.clone());
            }
        }
        tracing::debug!("Writer send failed; holding line until the reconnect swap");
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return ForwardOutcome::Cancelled,
            _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
        }
    }
}

/// Bridge a `LeaderConnection` into an `AcpClientChannel`.
/// When `reconnector` is `Some`, the bridge automatically attempts to reconnect on leader disconnect using the given `policy`.
/// On reconnection failure (or if `reconnector` is `None`), the cancel token fires so the caller can exit.
pub fn bridge_leader_connection(
    conn: LeaderConnection,
    cancel: CancellationToken,
    reconnector: Option<LeaderReconnector>,
    policy: ReconnectPolicy,
) -> Result<LeaderBridge> {
    let (leader_tx, leader_rx) = conn.into_channels();
    bridge_channels(leader_tx, leader_rx, cancel, reconnector, policy)
}

/// Bridge raw IPC channels into an `AcpClientChannel`.
/// Spawns a dedicated thread with a `LocalSet` because `Client.v1()` ByteStreams I/O is local.
/// On leader disconnect, reconnects via `reconnector` (if provided) or fires the cancel token.
pub(crate) fn bridge_channels(
    leader_tx: mpsc::UnboundedSender<String>,
    leader_rx: mpsc::UnboundedReceiver<String>,
    cancel: CancellationToken,
    reconnector: Option<LeaderReconnector>,
    policy: ReconnectPolicy,
) -> Result<LeaderBridge> {
    let (client_channel, agent_channel) = acp_channels();

    let (incoming_write, incoming_read) = simplex::new(MAX_BUF);
    let (outgoing_write, outgoing_read) = simplex::new(MAX_BUF);

    let bridge_cancel = cancel.clone();
    let thread_handle = thread::Builder::new()
        .name("pager-leader-bridge".into())
        .spawn(move || -> Result<()> {
            let mut builder = tokio::runtime::Builder::new_current_thread();
            let rt = xai_tty_utils::runtime::apply_blocking_pool(builder.enable_all()).build()?;
            let local = tokio::task::LocalSet::new();
            local.block_on(&rt, async move {
                let leader_tx_shared = Arc::new(TokioMutex::new(leader_tx));

                // Reader: forwards leader IPC lines into the incoming simplex pipe read by Client.v1() ByteStreams
                let cancel_r = bridge_cancel.clone();
                let leader_tx_for_reader = leader_tx_shared.clone();
                let reader_task = tokio::task::spawn_local(async move {
                    let mut incoming_write = incoming_write;
                    let mut leader_rx = leader_rx;
                    loop {
                        tokio::select! {
                            biased;
                            _ = cancel_r.cancelled() => break,
                            msg = leader_rx.recv() => {
                                match msg {
                                    Some(json_line) => {
                                        let json_line = map_acp_protocol_version_line(&json_line);
                                        if incoming_write.write_all(json_line.as_bytes()).await.is_err()
                                            || incoming_write.write_all(b"\n").await.is_err()
                                        {
                                            break;
                                        }
                                    }
                                    None => {
                                        tracing::warn!("Leader connection closed");

                                        if let Some(ref reconnector) = reconnector {
                                            tracing::info!("Attempting to reconnect to leader...");
                                            match reconnector.reconnect(policy, &cancel_r).await {
                                                Ok((new_tx, new_rx, _disconnect_rx)) => {
                                                    tracing::info!("Reconnected to leader IPC");
                                                    leader_rx = new_rx;
                                                    *leader_tx_for_reader.lock().await = new_tx;
                                                    // Swap first, notify second; see `LeaderReconnector::notify_connected`
                                                    reconnector.notify_connected();
                                                    continue;
                                                }
                                                Err(e) => {
                                                    tracing::error!(error = %e, "Failed to reconnect to leader");
                                                    cancel_r.cancel();
                                                    break;
                                                }
                                            }
                                        } else {
                                            cancel_r.cancel();
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                });

                // Writer: forwards Client.v1() ByteStreams output from the outgoing simplex pipe to leader IPC
                let cancel_w = bridge_cancel.clone();
                let leader_tx_for_writer = leader_tx_shared;
                let writer_task = tokio::task::spawn_local(async move {
                    let mut reader = BufReader::new(outgoing_read);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        tokio::select! {
                            biased;
                            _ = cancel_w.cancelled() => break,
                            result = reader.read_line(&mut line) => {
                                match result {
                                    Ok(0) => break,
                                    Ok(_) => {
                                        let pending = line.trim_end();
                                        if pending.is_empty() {
                                            continue;
                                        }
                                        match forward_outbound_line(
                                            &leader_tx_for_writer,
                                            &cancel_w,
                                            pending.to_string(),
                                        )
                                        .await
                                        {
                                            ForwardOutcome::Sent => {}
                                            ForwardOutcome::DroppedStale => {
                                                // Unified-log marker: this drop is deliberate. Replaying a stale `session/load` would double-replay the
                                                // transcript. But the drop can eat one-shot notifications like `session/cancel`, a known stuck-cancel failure.
                                                // Record WHAT was dropped so the next investigation sees it in the unified log.
                                                let method = serde_json::from_str::<serde_json::Value>(pending)
                                                    .ok()
                                                    .and_then(|j| {
                                                        j.get("method").and_then(|m| m.as_str()).map(str::to_owned)
                                                    });
                                                crate::unified_log::warn(
                                                    "leader.ipc.outbound_dropped_stale",
                                                    None,
                                                    Some(serde_json::json!({
                                                        "method": method,
                                                        "len": pending.len(),
                                                    })),
                                                );
                                                tracing::debug!(
                                                    "Dropped outbound line composed for a replaced leader connection"
                                                );
                                            }
                                            ForwardOutcome::Cancelled => break,
                                        }
                                    }
                                    Err(_) => break,
                                }
                            }
                        }
                    }
                });

                // ACP 5.6.1: ClientSideConnection is gone. ByteStreams plus Client.v1() is the
                // v1 transport. Incoming client handlers stay on the gateway sender.
                let gw_tx = AcpGatewaySender::new(agent_channel.tx).with_tracing(true);
                let incoming = incoming_read.compat();
                let outgoing = outgoing_write.compat_write();
                let perm = gw_tx.clone();
                let session_n = gw_tx.clone();
                let ext_m = gw_tx.clone();
                let ext_n = gw_tx.clone();
                tokio::task::spawn_local(async move {
                    // ACP 5.6.1: ExtRequest / ExtResponse / ExtNotification are payloads,
                    // not JsonRpcRequest / JsonRpcResponse / JsonRpcNotification. Receive
                    // wraps them as AgentRequest::ExtMethodRequest / AgentNotification::ExtNotification.
                    // Handlers are `Pin<Box<dyn Future + Send>>`; AcpClient is `async_trait(?Send)`,
                    // so await the boxed future on a local task (test-support AgentConnection).
                    let io = Client
                        .v1()
                        .name("pager-leader-bridge")
                        .on_receive_request(
                            async move |request: acp::RequestPermissionRequest, responder, _cx| {
                                let handler = perm.clone();
                                tokio::task::spawn_local(async move {
                                    match handler.request_permission(request).await {
                                        Ok(response) => {
                                            let _ = responder.respond(response);
                                        }
                                        Err(error) => {
                                            let _ = responder.respond_with_error(error);
                                        }
                                    }
                                });
                                Ok(())
                            },
                            agent_client_protocol::on_receive_request!(),
                        )
                        .on_receive_notification(
                            async move |notification: acp::SessionNotification, _cx| {
                                let handler = session_n.clone();
                                tokio::task::spawn_local(async move {
                                    let _ = handler.session_notification(notification).await;
                                });
                                Ok(())
                            },
                            agent_client_protocol::on_receive_notification!(),
                        )
                        .on_receive_request(
                            async move |request: acp::AgentRequest, responder, _cx| {
                                let acp::AgentRequest::ExtMethodRequest(request) = request else {
                                    let _ = responder
                                        .respond_with_error(acp::Error::method_not_found().into());
                                    return Ok(());
                                };
                                let handler = ext_m.clone();
                                tokio::task::spawn_local(async move {
                                    match handler.ext_method(request).await {
                                        Ok(response) => match serde_json::from_str(response.0.get())
                                        {
                                            Ok(value) => {
                                                let _ = responder.respond(value);
                                            }
                                            Err(error) => {
                                                let _ = responder.respond_with_error(
                                                    acp_internal_error(error.to_string()),
                                                );
                                            }
                                        },
                                        Err(error) => {
                                            let _ = responder.respond_with_error(error);
                                        }
                                    }
                                });
                                Ok(())
                            },
                            agent_client_protocol::on_receive_request!(),
                        )
                        .on_receive_notification(
                            async move |notification: acp::AgentNotification, _cx| {
                                let acp::AgentNotification::ExtNotification(notification) =
                                    notification
                                else {
                                    return Ok(());
                                };
                                let handler = ext_n.clone();
                                tokio::task::spawn_local(async move {
                                    let _ = handler.ext_notification(notification).await;
                                });
                                Ok(())
                            },
                            agent_client_protocol::on_receive_notification!(),
                        )
                        .connect_with(
                            ByteStreams::new(outgoing, incoming),
                            async move |cx| {
                                AcpGatewayReceiver::new(agent_channel.rx, cx)
                                    .with_tracing(true)
                                    .run()
                                    .await;
                                Ok(())
                            },
                        );
                    let _ = io.await;
                });
                tokio::task::yield_now().await;

                bridge_cancel.cancelled().await;
                reader_task.abort();
                writer_task.abort();
                Ok(())
            })
        })?;

    Ok(LeaderBridge {
        channel: client_channel,
        cancel,
        thread_handle,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use xai_acp_lib::acp_send;

    #[tokio::test]
    async fn forward_outbound_line_delivers_on_live_channel() {
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let shared = TokioMutex::new(tx);
        let cancel = CancellationToken::new();

        assert_eq!(
            forward_outbound_line(&shared, &cancel, "hello".into()).await,
            ForwardOutcome::Sent
        );
        assert_eq!(rx.recv().await.as_deref(), Some("hello"));
    }

    /// A line whose send failed is HELD (blocking later lines) until the reader swaps in a fresh tx, then DROPPED. It
    /// is neither discarded at first failure (silent outbound loss) nor replayed onto the new connection. Replaying a
    /// stale `session/load` would double-replay the transcript.
    #[tokio::test]
    async fn forward_outbound_line_drops_stale_line_after_swap_and_sends_next() {
        let (dead_tx, dead_rx) = mpsc::unbounded_channel::<String>();
        drop(dead_rx);
        let shared = Arc::new(TokioMutex::new(dead_tx));
        let cancel = CancellationToken::new();

        let (new_tx, mut new_rx) = mpsc::unbounded_channel::<String>();
        let swapped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let swapper_shared = shared.clone();
        let swapper_swapped = swapped.clone();
        let swapper = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            // Flag BEFORE the swap: a `DroppedStale` return implies the new tx was observed, which happens-after this store
            swapper_swapped.store(true, std::sync::atomic::Ordering::SeqCst);
            *swapper_shared.lock().await = new_tx;
        });

        assert_eq!(
            forward_outbound_line(&shared, &cancel, "stale request".into()).await,
            ForwardOutcome::DroppedStale
        );
        assert!(
            swapped.load(std::sync::atomic::Ordering::SeqCst),
            "the line must be HELD until the swap, not dropped on first failure"
        );
        swapper.await.unwrap();

        assert_eq!(
            forward_outbound_line(&shared, &cancel, "fresh request".into()).await,
            ForwardOutcome::Sent
        );
        assert_eq!(
            new_rx.recv().await.as_deref(),
            Some("fresh request"),
            "the first line on the new connection is the post-swap one"
        );
        assert!(
            new_rx.try_recv().is_err(),
            "the stale line must not be re-delivered onto the new connection"
        );
    }

    #[tokio::test]
    async fn forward_outbound_line_cancellation_exits_retry() {
        let (dead_tx, dead_rx) = mpsc::unbounded_channel::<String>();
        drop(dead_rx);
        let shared = TokioMutex::new(dead_tx);
        let cancel = CancellationToken::new();
        cancel.cancel();

        assert_eq!(
            forward_outbound_line(&shared, &cancel, "x".into()).await,
            ForwardOutcome::Cancelled
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bridge_passes_initialize_round_trip() {
        let cancel = CancellationToken::new();

        let (fake_leader_tx, bridge_leader_rx) = mpsc::unbounded_channel::<String>();
        let (bridge_leader_tx, mut fake_leader_rx) = mpsc::unbounded_channel::<String>();

        let bridge = bridge_channels(
            bridge_leader_tx,
            bridge_leader_rx,
            cancel.clone(),
            None,
            ReconnectPolicy::bounded(),
        )
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let fake_leader = tokio::spawn(async move {
            let msg = fake_leader_rx.recv().await.expect("expected a message");
            let req: serde_json::Value =
                serde_json::from_str(&msg).expect("invalid JSON from bridge");
            let id = req.get("id").expect("missing id").clone();

            let response = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "1",
                    "serverCapabilities": {},
                    "authMethods": []
                }
            });
            fake_leader_tx
                .send(serde_json::to_string(&response).unwrap())
                .unwrap();
        });

        let _resp: acp::InitializeResponse = acp_send(
            acp::InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
                acp::ClientCapabilities::new()
                    .fs(acp::FileSystemCapabilities::new())
                    .terminal(false),
            ),
            &bridge.channel.tx,
        )
        .await
        .expect("initialize should succeed through bridge");

        fake_leader.await.unwrap();
        cancel.cancel();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bridge_cancels_on_leader_disconnect_without_reconnector() {
        let cancel = CancellationToken::new();

        let (leader_inbound_tx, bridge_leader_rx) = mpsc::unbounded_channel::<String>();
        let (bridge_leader_tx, _leader_outbound_rx) = mpsc::unbounded_channel::<String>();

        let bridge = bridge_channels(
            bridge_leader_tx,
            bridge_leader_rx,
            cancel.clone(),
            None,
            ReconnectPolicy::bounded(),
        )
        .unwrap();

        drop(leader_inbound_tx);

        tokio::time::timeout(std::time::Duration::from_secs(5), bridge.cancel.cancelled())
            .await
            .expect("bridge should cancel after leader disconnect");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn writer_does_not_break_pipe_on_send_failure() {
        let cancel = CancellationToken::new();

        let (leader_inbound_tx, bridge_leader_rx) = mpsc::unbounded_channel::<String>();
        let (bridge_leader_tx, leader_outbound_rx) = mpsc::unbounded_channel::<String>();

        let bridge = bridge_channels(
            bridge_leader_tx,
            bridge_leader_rx,
            cancel.clone(),
            None,
            ReconnectPolicy::bounded(),
        )
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        // Drop the outbound receiver so leader_tx.send() will fail in the writer.
        drop(leader_outbound_rx);

        // Spawn a background task that pushes an outbound ACP request.
        // acp_send blocks for a response that will never arrive (the outbound receiver is dropped)
        // The writer task should survive the failed send rather than breaking the simplex pipe
        let tx = bridge.channel.tx.clone();
        tokio::spawn(async move {
            let _ = acp_send(
                acp::InitializeRequest::new(ProtocolVersion::V1).client_capabilities(
                    acp::ClientCapabilities::new()
                        .fs(acp::FileSystemCapabilities::new())
                        .terminal(false),
                ),
                &tx,
            )
            .await;
        });

        // Give the writer time to hit the send failure and sleep/retry.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        // The bridge should still be alive; the writer must not have broken the pipe by exiting
        assert!(
            !cancel.is_cancelled(),
            "writer should survive send failures (reader not disconnected yet)"
        );

        // Now disconnect the leader fully so the reader triggers cancel.
        drop(leader_inbound_tx);
        tokio::time::timeout(std::time::Duration::from_secs(5), bridge.cancel.cancelled())
            .await
            .expect("bridge should eventually cancel after full disconnect");
    }
}
