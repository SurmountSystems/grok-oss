//! In-process `session/load` harness: a real `MvpAgent` wired to a client over
//! ACP duplex pipes, so a test can time a real load round-trip without a
//! subprocess.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{Agent, ByteStreams, Client};
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use xai_acp_lib::{
    AcpAgent, AcpAgentGatewayReceiver as GatewayReceiver, AcpAgentGatewaySender as GatewaySender,
    AcpClient, acp_internal_error, agent_inbound_table, agent_v1, run_agent_inbound,
};

use crate::agent::config::Config as AgentConfig;
use crate::agent::mvp_agent::MvpAgent;

const DUPLEX_BUFFER_BYTES: usize = 16 * 1024 * 1024;
const INIT_TIMEOUT: Duration = Duration::from_secs(60);
const LOAD_TIMEOUT: Duration = Duration::from_secs(180);

/// A completed `session/load` over the shared in-process harness. `client_conn`
/// is returned so the caller keeps the connection alive for any post-load
/// notifications (e.g. the re-advertise) it still wants to observe.
pub struct LoadedAgent {
    pub client_conn: ConnectionTo<Agent>,
    pub load_started: Instant,
    pub load_elapsed: Duration,
}

/// Stand up a real `MvpAgent` over in-process ACP pipes wired to `client`, run
/// the initialize and authenticate handshake, then time one `session/load`
/// round-trip. Must run inside a `LocalSet`, since it spawns local tasks.
pub async fn load_session_via_agent<C: AcpClient + Clone + 'static>(
    client: C,
    client_type: &str,
    session_id: acp::SessionId,
    cwd: PathBuf,
) -> LoadedAgent {
    let agent_config = AgentConfig::default();
    let auth_manager = Arc::new(agent_config.create_auth_manager());
    let (gw_tx, gw_rx) = tokio::sync::mpsc::unbounded_channel();
    let gateway = GatewaySender::new(gw_tx);
    let agent = Rc::new(
        MvpAgent::new(gateway, &agent_config, auth_manager, None, None).expect("valid config"),
    );
    let keepalive = Rc::clone(&agent);

    let (c2a_a, c2a_b) = tokio::io::duplex(DUPLEX_BUFFER_BYTES);
    let (a2c_a, a2c_b) = tokio::io::duplex(DUPLEX_BUFFER_BYTES);

    // ACP 5.6.1: AgentSideConnection is gone. ByteStreams plus agent_v1 registers
    // JSON-RPC initialize on the agent method table.
    tokio::task::spawn_local(async move {
        let incoming = c2a_b.compat();
        let outgoing = a2c_a.compat_write();
        let (inbound, inbound_rx) = agent_inbound_table();
        tokio::task::spawn_local(run_agent_inbound(
            inbound_rx,
            Rc::clone(&keepalive),
            xai_grok_otel::span_from_meta_traceparent,
        ));
        let _keepalive = keepalive;
        let io = agent_v1("grok-oss", inbound).connect_with(
            ByteStreams::new(outgoing, incoming),
            async move |cx| {
                GatewayReceiver::new(gw_rx, cx)
                    .with_on_meta(xai_grok_otel::span_from_meta_traceparent)
                    .run()
                    .await;
                Ok(())
            },
        );
        let _ = io.await;
    });

    let (incoming_tx, mut incoming_rx) = mpsc::unbounded_channel();
    let client_gw = GatewaySender::new(incoming_tx);
    let (cx_tx, cx_rx) = oneshot::channel();
    let perm = client_gw.clone();
    let session_n = client_gw.clone();
    let ext_m = client_gw.clone();
    let ext_n = client_gw;

    // ACP 5.6.1: ClientSideConnection is gone. ByteStreams plus Client.v1() is the
    // v1 transport. Incoming client handlers stay on the gateway sender.
    tokio::task::spawn_local(async move {
        let incoming = a2c_b.compat();
        let outgoing = c2a_a.compat_write();
        let io = Client
            .v1()
            .name("session-load-harness")
            .on_receive_request(
                async move |request: acp::RequestPermissionRequest, responder, _cx| {
                    // ACP 5.6.1 casts this handler to `Pin<Box<dyn Future + Send>>`.
                    // `AcpClient` is `async_trait(?Send)`, so await the boxed future on
                    // a local task the way `xai-grok-test-support` AgentConnection does.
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
                        let _ = responder.respond_with_error(acp::Error::method_not_found().into());
                        return Ok(());
                    };
                    let handler = ext_m.clone();
                    tokio::task::spawn_local(async move {
                        match handler.ext_method(request).await {
                            Ok(response) => match serde_json::from_str(response.0.get()) {
                                Ok(value) => {
                                    let _ = responder.respond(value);
                                }
                                Err(error) => {
                                    let _ = responder
                                        .respond_with_error(acp_internal_error(error.to_string()));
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
                    let acp::AgentNotification::ExtNotification(notification) = notification else {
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
            .connect_with(ByteStreams::new(outgoing, incoming), async move |cx| {
                let _ = cx_tx.send(cx.clone());
                cx.incoming_closed().await;
                Ok(())
            });
        let _ = io.await;
    });

    tokio::task::spawn_local(async move {
        while let Some(msg) = incoming_rx.recv().await {
            msg.route_to_client(client.clone(), |fut| {
                tokio::task::spawn_local(fut);
            });
        }
    });

    let client_conn = cx_rx.await.expect("client connected");

    let init = tokio::time::timeout(
        INIT_TIMEOUT,
        client_conn.initialize(
            acp::InitializeRequest::new(ProtocolVersion::V1)
                .client_capabilities(
                    acp::ClientCapabilities::new()
                        .fs(acp::FileSystemCapabilities::new())
                        .terminal(false),
                )
                .meta(
                    serde_json::json!({
                        "startupHints": { "nonInteractive": true, "skipGitStatus": true, "skipProjectLayout": true },
                        "clientType": client_type,
                        "clientVersion": "0.0-test",
                    })
                    .as_object()
                    .cloned(),
                ),
        ),
    )
    .await
    .expect("initialize timed out")
    .expect("initialize failed");

    // Best-effort auth: the mock backend accepts anything and `load` does not
    // require a prior success, so ignore any failure here.
    if let Some(method) = init
        .auth_methods
        .iter()
        .find(|m| &*m.id().0 == "xai.api_key")
    {
        let _ = client_conn
            .authenticate(
                acp::AuthenticateRequest::new(method.id().clone())
                    .meta(serde_json::json!({ "headless": true }).as_object().cloned()),
            )
            .await;
    }

    let load_started = Instant::now();
    tokio::time::timeout(
        LOAD_TIMEOUT,
        AcpAgent::load_session(&client_conn, acp::LoadSessionRequest::new(session_id, cwd)),
    )
    .await
    .expect("session/load timed out (>180s)")
    .expect("session/load failed");
    let load_elapsed = load_started.elapsed();

    LoadedAgent {
        client_conn,
        load_started,
        load_elapsed,
    }
}
