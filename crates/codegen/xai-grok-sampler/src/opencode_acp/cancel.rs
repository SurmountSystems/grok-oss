//! `session/cancel` then kill+wait the OpenCode ACP child. GitHub #373.

use std::process::ChildStdin;

use super::jsonrpc;
use super::process;
use super::stdio;
use super::types::OpenCodeAcpError;

/// JSON-RPC notification the mock matches as `session/cancel`.
pub fn session_cancel_line(session_id: &str) -> String {
    jsonrpc::notification(
        "session/cancel",
        serde_json::json!({ "sessionId": session_id }),
    )
}

pub fn write_session_cancel(
    stdin: &mut ChildStdin,
    session_id: &str,
) -> Result<(), OpenCodeAcpError> {
    stdio::write_json_line(stdin, &session_cancel_line(session_id)).map_err(OpenCodeAcpError::from)
}

/// Close stdin, kill, wait. Safe if the child already exited.
pub fn reap_child(child: Option<std::process::Child>, stdin: Option<ChildStdin>) {
    drop(stdin);
    process::take_and_reap(child);
}
