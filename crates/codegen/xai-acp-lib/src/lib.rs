#![deny(clippy::indexing_slicing)]

mod agent_handlers;
mod channel;
mod common;
mod ext_rpc;
mod gateway;
mod line_reader;
mod message;
mod normalize;
mod stdin_reader;

pub use self::{
    agent_handlers::{agent_inbound_table, agent_v1, run_agent_inbound, with_agent_methods},
    channel::{AcpAgentChannel, AcpChannel, AcpClientChannel, acp_channels, acp_send},
    common::{
        AcpAgentRx, AcpAgentTx, AcpChannelFailure, AcpClientRx, AcpClientTx, AcpResult, AcpRxo,
        AcpTxo, acp_channel_failure, acp_internal_error,
    },
    ext_rpc::{ExtMethodNotification, ExtMethodRequest, is_extension_method},
    gateway::{
        AcpAgentGatewayReceiver, AcpAgentGatewaySender, AcpClientGatewayReceiver,
        AcpClientGatewaySender, AcpGatewayReceiver, AcpGatewaySender, acp_gateway,
    },
    message::{
        AcpAgent, AcpAgentMessage, AcpAgentMessageBox, AcpAgentMessageGeneric, AcpArgs, AcpArgsBox,
        AcpClient, AcpClientMessage, AcpClientMessageBox, AcpClientMessageGeneric, AcpMethod,
        AcpRequest, AcpSide, Boxed, SESSION_SET_MODEL_METHOD, SetSessionModelRequest,
        StorageMarker, Unboxed,
    },
};

pub use self::line_reader::LineBufferedRead;
pub use self::stdin_reader::ThreadReader;
pub use self::stdin_reader::spawn_stdin_byte_reader;
pub use self::stdin_reader::spawn_stdin_line_reader;

#[doc(hidden)]
pub use self::common::compact_json;
