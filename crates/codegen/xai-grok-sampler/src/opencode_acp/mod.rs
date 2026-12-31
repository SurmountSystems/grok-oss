//! Native agy ACP stdio client. GitHub #373, repurposed from retired OpenCode ACP.
//!
//! Newline JSON-RPC over a child process. Production spawn is `agy acp` with
//! `gemini-4-neon-*`. Mock only in tests. Never log credentials.

pub mod agy;
#[cfg(test)]
mod agy_acp_defaults_tests;
pub mod cancel;
pub mod jsonrpc;
pub mod limits;
#[cfg(test)]
mod opencode_acp_cancel_tests;
#[cfg(test)]
mod opencode_acp_limits_tests;
#[cfg(test)]
mod opencode_acp_permission_tests;
#[cfg(test)]
mod opencode_acp_stream_tests;
#[cfg(test)]
mod opencode_acp_tools_tests;
pub mod permissions;
pub mod process;
pub mod session;
pub mod stdio;
pub mod stream;
pub mod tools;
pub mod types;

pub use limits::{
    DEFAULT_OPENCODE_MODEL, OPENCODE_BACKEND, OpenCodeLimitKind, XAI_BACKEND, XAI_HOST,
    classify_opencode_limit,
};
pub use permissions::PermissionRequest;
pub use session::OpenCodeAcpClient;
pub use tools::{BridgedToolCall, BridgedToolResult};
pub use types::{
    AGY_ACP_ARG, AGY_COMMAND, OpenCodeAcpConfig, OpenCodeAcpError, OpenCodeAcpErrorKind,
    PermissionDecision,
};
