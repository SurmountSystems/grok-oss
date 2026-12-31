//! Spawn and reap the OpenCode ACP child. Kill+wait, no zombies. GitHub #373.

use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;

use xai_tty_utils::ProcessGroup;

use super::types::{OpenCodeAcpConfig, OpenCodeAcpError};

/// Live child stdio handles. Env values from config are never logged.
pub struct SpawnedProcess {
    pub child: Child,
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub pid: u32,
    /// Keep this `Arc` until the child is reaped so the process scope can kill the tree.
    pub group: Arc<ProcessGroup>,
}

/// Spawn `command` + `args` with piped stdin/stdout. stderr is discarded.
/// The child is enrolled via [`xai_tty_utils::ProcessScope::spawn_std`].
pub fn spawn(config: &OpenCodeAcpConfig) -> Result<SpawnedProcess, OpenCodeAcpError> {
    config.reject_blocked_for_spawn()?;
    let mut cmd = Command::new(&config.command);
    cmd.args(&config.args)
        .current_dir(&config.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, value) in &config.env {
        cmd.env(key, value);
    }
    let (mut child, group) = xai_tty_utils::global_process_scope()
        .spawn_std(cmd)
        .map_err(|err| {
            OpenCodeAcpError::spawn(format!("failed to spawn OpenCode ACP command: {err}"))
        })?;
    let pid = child.id();
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| OpenCodeAcpError::spawn("ACP child stdin was not piped"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| OpenCodeAcpError::spawn("ACP child stdout was not piped"))?;
    Ok(SpawnedProcess {
        child,
        stdin,
        stdout,
        pid,
        group,
    })
}

/// SIGKILL then waitpid so the child cannot remain a zombie.
pub fn kill_and_wait(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub fn take_and_reap(child: Option<Child>) {
    if let Some(mut child) = child {
        kill_and_wait(&mut child);
    }
}
