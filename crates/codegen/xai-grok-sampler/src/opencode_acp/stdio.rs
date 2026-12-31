//! Line-based stdio JSON-RPC. One JSON object per newline. GitHub #373.

use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStdin, ChildStdout};
use std::thread;

use tokio::sync::mpsc::UnboundedSender;

use super::jsonrpc::{self, Incoming};

/// Write one JSON-RPC line and flush. Callers must not log the payload.
pub fn write_json_line(stdin: &mut ChildStdin, line: &str) -> std::io::Result<()> {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return Ok(());
    }
    stdin.write_all(trimmed.as_bytes())?;
    stdin.write_all(b"\n")?;
    stdin.flush()
}

/// Read stdout lines on a dedicated thread. Sends [`Incoming::Eof`] then exits.
pub fn spawn_reader(stdout: ChildStdout, tx: UnboundedSender<Incoming>) {
    let _ = thread::Builder::new()
        .name("opencode-acp-stdio".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if let Some(incoming) = jsonrpc::parse_line(&line) {
                            if tx.send(incoming).is_err() {
                                break;
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(Incoming::Eof);
        });
}
