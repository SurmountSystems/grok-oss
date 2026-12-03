//! JSON-RPC wrappers for schema `ExtRequest` / `ExtNotification`.
//!
//! ACP 5.6.1 / schema 1.22.0: `ExtRequest` and `ExtNotification` do not
//! implement `JsonRpcRequest` / `JsonRpcNotification`. Aggregate
//! `ClientRequest` only parses extension methods whose names start with `_`.
//! Product methods use `x.ai/` without that prefix. Register these wrappers
//! *before* the `ClientRequest` / `ClientNotification` catch-all handlers;
//! a catch-all parse miss does not fall through.

use std::sync::Arc;

use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{JsonRpcMessage, JsonRpcNotification, JsonRpcRequest, UntypedMessage};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// Product `x.ai/` methods plus spec `_`-prefixed extension methods.
pub fn is_extension_method(method: &str) -> bool {
    method.starts_with("x.ai/") || method.starts_with('_')
}

/// Schema 1.22.0 `AgentNotification` only parses extension names that start with `_`.
/// Product methods are `x.ai/` without that prefix. Prefix on the agent-to-client
/// wire so a Client.v1() `AgentNotification` handler still receives the params.
pub(crate) fn wire_extension_notification(
    notification: acp::ExtNotification,
) -> acp::ExtNotification {
    if notification.method.starts_with('_') {
        return notification;
    }
    acp::ExtNotification::new(format!("_{}", notification.method), notification.params)
}

/// Incoming JSON-RPC wrapper around [`acp::ExtRequest`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExtMethodRequest(pub acp::ExtRequest);

/// Incoming JSON-RPC wrapper around [`acp::ExtNotification`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExtMethodNotification(pub acp::ExtNotification);

fn parse_raw_params(
    params: &serde_json::Value,
) -> Result<Arc<RawValue>, agent_client_protocol::Error> {
    serde_json::value::RawValue::from_string(params.to_string())
        .map(Arc::from)
        .map_err(|err| {
            agent_client_protocol::Error::invalid_params().data(serde_json::json!({
                "error": err.to_string(),
            }))
        })
}

impl JsonRpcMessage for ExtMethodRequest {
    fn matches_method(method: &str) -> bool {
        is_extension_method(method)
    }

    fn method(&self) -> &str {
        &self.0.method
    }

    fn to_untyped_message(&self) -> Result<UntypedMessage, agent_client_protocol::Error> {
        UntypedMessage::new(self.method(), &self.0)
    }

    fn parse_message(
        method: &str,
        params: &serde_json::Value,
    ) -> Result<Self, agent_client_protocol::Error> {
        if !is_extension_method(method) {
            return Err(agent_client_protocol::Error::method_not_found());
        }
        Ok(Self(acp::ExtRequest::new(
            method,
            parse_raw_params(params)?,
        )))
    }
}

impl JsonRpcRequest for ExtMethodRequest {
    type Response = serde_json::Value;
}

impl JsonRpcMessage for ExtMethodNotification {
    fn matches_method(method: &str) -> bool {
        is_extension_method(method)
    }

    fn method(&self) -> &str {
        &self.0.method
    }

    fn to_untyped_message(&self) -> Result<UntypedMessage, agent_client_protocol::Error> {
        UntypedMessage::new(self.method(), &self.0)
    }

    fn parse_message(
        method: &str,
        params: &serde_json::Value,
    ) -> Result<Self, agent_client_protocol::Error> {
        if !is_extension_method(method) {
            return Err(agent_client_protocol::Error::method_not_found());
        }
        Ok(Self(acp::ExtNotification::new(
            method,
            parse_raw_params(params)?,
        )))
    }
}

impl JsonRpcNotification for ExtMethodNotification {}
