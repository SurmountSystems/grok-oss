//! ACP 5.6.1 / schema 1.22.0 incoming agent method table.
//!
//! `Agent.v1()` does not dispatch JSON-RPC methods until they are registered with
//! `on_receive_request`. Unknown methods return `-32601 Method not found`. This
//! module registers `initialize`, `session/resume`, `session/close`, product
//! `x.ai/` extension methods, and the rest of the [`AcpAgent`] table. Extension
//! wrappers are registered before the `ClientRequest` catch-all because that
//! catch-all only parses `_`-prefixed extension names and does not fall through.

use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{
    Agent, Client, HandleConnectionClose, HandleDispatchFrom, RunWithConnectionTo,
};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::AcpClientGatewaySender;
use crate::common::{AcpResult, acp_internal_error};
use crate::ext_rpc::{ExtMethodNotification, ExtMethodRequest};
use crate::gateway::AcpGatewayReceiver;
use crate::message::{AcpAgent, AcpAgentMessage, SetSessionModelRequest};

/// Sender plus receiver for inbound client-to-agent JSON-RPC.
pub fn agent_inbound_table() -> (
    AcpClientGatewaySender,
    mpsc::UnboundedReceiver<AcpAgentMessage>,
) {
    let (tx, rx) = mpsc::unbounded_channel();
    (AcpClientGatewaySender::new(tx), rx)
}

/// Dispatch inbound [`AcpAgentMessage`] values to `agent` on the current `LocalSet`.
pub async fn run_agent_inbound<A>(
    rx: mpsc::UnboundedReceiver<AcpAgentMessage>,
    agent: A,
    on_meta: impl Fn(&acp::Meta) -> tracing::Span + 'static,
) where
    A: AcpAgent + 'static,
{
    AcpGatewayReceiver::<Client, A>::new(rx, agent)
        .with_on_meta(on_meta)
        .run()
        .await;
}

/// `Agent.v1()` builder with JSON-RPC `initialize` and the product agent method table.
///
/// `inbound` must be the sender from [`agent_inbound_table`]. Pair it with
/// [`run_agent_inbound`] on the `!Send` [`AcpAgent`] (typically `MvpAgent`).
pub fn agent_v1(
    name: impl ToString,
    inbound: AcpClientGatewaySender,
) -> agent_client_protocol::v1::Builder<Agent, impl HandleDispatchFrom<Client>> {
    with_agent_methods(Agent.v1().name(name), inbound)
}

/// Register JSON-RPC `initialize` plus the rest of the [`AcpAgent`] method table.
pub fn with_agent_methods<H, Run, Close>(
    builder: agent_client_protocol::v1::Builder<Agent, H, Run, Close>,
    inbound: AcpClientGatewaySender,
) -> agent_client_protocol::v1::Builder<Agent, impl HandleDispatchFrom<Client>, Run, Close>
where
    H: HandleDispatchFrom<Client>,
    Run: RunWithConnectionTo<Client>,
    Close: HandleConnectionClose<Client>,
{
    let inbound_init = inbound.clone();
    let inbound_ext = inbound.clone();
    let inbound_model = inbound.clone();
    let inbound_resume = inbound.clone();
    let inbound_close = inbound.clone();
    let inbound_table = inbound.clone();
    let inbound_ext_note = inbound.clone();
    let inbound_note = inbound;

    builder
        .on_receive_request(
            async move |request: acp::InitializeRequest, responder, _cx| {
                let inbound = inbound_init.clone();
                tokio::task::spawn_local(async move {
                    match inbound.initialize(request).await {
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
        .on_receive_request(
            async move |request: ExtMethodRequest, responder, _cx| {
                let inbound = inbound_ext.clone();
                tokio::task::spawn_local(async move {
                    match inbound.ext_method(request.0).await {
                        Ok(response) => match to_value(response) {
                            Ok(value) => {
                                let _ = responder.respond(value);
                            }
                            Err(error) => {
                                let _ = responder.respond_with_error(error);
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
        .on_receive_request(
            async move |request: SetSessionModelRequest, responder, _cx| {
                let inbound = inbound_model.clone();
                tokio::task::spawn_local(async move {
                    match inbound.set_session_model(request.0).await {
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
        .on_receive_request(
            async move |request: acp::ResumeSessionRequest, responder, _cx| {
                let inbound = inbound_resume.clone();
                tokio::task::spawn_local(async move {
                    match inbound.resume_session(request).await {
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
        .on_receive_request(
            async move |request: acp::CloseSessionRequest, responder, _cx| {
                let inbound = inbound_close.clone();
                tokio::task::spawn_local(async move {
                    match inbound.close_session(request).await {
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
        .on_receive_request(
            async move |request: acp::ClientRequest, responder, _cx| {
                let inbound = inbound_table.clone();
                tokio::task::spawn_local(async move {
                    match dispatch_client_request(&inbound, request).await {
                        Ok(value) => {
                            let _ = responder.respond(value);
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
            async move |notification: ExtMethodNotification, _cx| {
                let inbound = inbound_ext_note.clone();
                tokio::task::spawn_local(async move {
                    let _ = inbound.ext_notification(notification.0).await;
                });
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |notification: acp::ClientNotification, _cx| {
                let inbound = inbound_note.clone();
                tokio::task::spawn_local(async move {
                    dispatch_client_notification(&inbound, notification).await;
                });
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
}

async fn dispatch_client_request(
    inbound: &AcpClientGatewaySender,
    request: acp::ClientRequest,
) -> AcpResult<serde_json::Value> {
    match request {
        acp::ClientRequest::InitializeRequest(args) => to_value(inbound.initialize(args).await?),
        acp::ClientRequest::AuthenticateRequest(args) => {
            to_value(inbound.authenticate(args).await?)
        }
        acp::ClientRequest::NewSessionRequest(args) => to_value(inbound.new_session(args).await?),
        acp::ClientRequest::LoadSessionRequest(args) => to_value(inbound.load_session(args).await?),
        acp::ClientRequest::ResumeSessionRequest(args) => {
            to_value(inbound.resume_session(args).await?)
        }
        acp::ClientRequest::CloseSessionRequest(args) => {
            to_value(inbound.close_session(args).await?)
        }
        acp::ClientRequest::SetSessionModeRequest(args) => {
            to_value(inbound.set_session_mode(args).await?)
        }
        acp::ClientRequest::PromptRequest(args) => to_value(inbound.prompt(args).await?),
        acp::ClientRequest::ExtMethodRequest(args) => to_value(inbound.ext_method(args).await?),
        other => Err(agent_client_protocol::Error::method_not_found()
            .data(serde_json::Value::String(other.method().to_string()))),
    }
}

async fn dispatch_client_notification(
    inbound: &AcpClientGatewaySender,
    notification: acp::ClientNotification,
) {
    match notification {
        acp::ClientNotification::CancelNotification(args) => {
            let _ = inbound.cancel(args).await;
        }
        acp::ClientNotification::ExtNotification(args) => {
            let _ = inbound.ext_notification(args).await;
        }
        _ => {}
    }
}

fn to_value<T: Serialize>(value: T) -> AcpResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|err| acp_internal_error(err.to_string()))
}
