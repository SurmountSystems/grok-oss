//! Leader-only routing for auth server calls (#330).
//!
//! Contract (tests in manager_tests.rs, "#330"):
//! - Every refresh-token exchange with the auth server comes from the auth leader: the one session that holds
//!   the leader file lock for its login (auth_leader-<scope tag>.lock next to auth.json).
//! - A follower never calls the auth server, including after a 401. It asks the leader over a Unix socket
//!   (auth_leader-<scope tag>.sock), waits for the answer, and adopts the stored login.
//! - One refresh per token: the leader refreshes only when the asking session still holds the leader's own
//!   login (or no valid login exists). A request about an older login is answered with the newer stored one.
//! - Takeover: when the leader session ends, its file lock is released. The next session that needs a refresh
//!   finds no answer on the socket and tries the file lock without blocking: exactly one wins and refreshes,
//!   the rest ask it. No session refreshes without the lock, so a handover never doubles a refresh.

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration as StdDuration;

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::error::{AuthError, RefreshTokenError, RefreshTokenFailedReason};
use crate::model::GrokAuth;
use crate::refresh::RefreshReason;

use super::{AuthManager, RefreshUrgency};

/// How long a follower waits for the leader's answer. Covers a slow auth server and its in-call retries.
const LEADER_REPLY_TIMEOUT: StdDuration = StdDuration::from_secs(60);
/// How many times a follower tries the socket (or the leader lock) before giving up for this call.
const LEADER_CONNECT_ATTEMPTS: u32 = 50;
/// Pause between those tries, while a new leader binds its socket.
const LEADER_RETRY_DELAY: StdDuration = StdDuration::from_millis(100);

/// The held leader file lock and the socket server. Dropping it removes the socket, then releases the lock.
pub(super) struct AuthLeaderHold {
    _lock: std::fs::File,
    server: tokio::task::JoinHandle<()>,
    sock: PathBuf,
}

impl Drop for AuthLeaderHold {
    fn drop(&mut self) {
        self.server.abort();
        // Still under the file lock, so this is our own socket and not a new leader's.
        let _ = std::fs::remove_file(&self.sock);
    }
}

/// What the refresh chain does after asking for leadership.
pub(super) enum LeaderGate {
    /// This session is the leader: go on to the exchange.
    Lead,
    /// The leader refreshed (or already had a newer login); this is the stored login.
    Adopted(Box<GrokAuth>),
    /// No login for this call; the error is transient.
    Failed(AuthError),
}

#[derive(Serialize, Deserialize)]
struct LeaderRequest {
    scope: String,
    server_rejected: bool,
    user_facing: bool,
    /// A hash of the login the asking session holds (never the key itself).
    held_key_hash: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct LeaderReply {
    ok: bool,
    error: Option<String>,
    /// For a permanent refresh failure: its reason name, so the follower records the same verdict.
    #[serde(default)]
    permanent: Option<String>,
}

/// Why the leader could not refresh for a follower.
enum LeaderFailure {
    Transient(String),
    Permanent(RefreshTokenFailedReason),
}

fn reason_name(reason: RefreshTokenFailedReason) -> &'static str {
    match reason {
        RefreshTokenFailedReason::RefreshTokenRejected => "refresh_token_rejected",
        RefreshTokenFailedReason::ClientRejected => "client_rejected",
        RefreshTokenFailedReason::ProviderInteractiveRequired => "provider_interactive_required",
        RefreshTokenFailedReason::Other => "other",
    }
}

fn reason_from_name(name: &str) -> RefreshTokenFailedReason {
    match name {
        "refresh_token_rejected" => RefreshTokenFailedReason::RefreshTokenRejected,
        "client_rejected" => RefreshTokenFailedReason::ClientRejected,
        "provider_interactive_required" => RefreshTokenFailedReason::ProviderInteractiveRequired,
        _ => RefreshTokenFailedReason::Other,
    }
}

/// A short, stable tag for a string (FNV-1a, 64 bit): file names for a login scope, and login identity on the socket.
fn scope_tag(scope: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in scope.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

impl AuthManager {
    fn auth_leader_paths(&self) -> (PathBuf, PathBuf) {
        let dir = self
            .path
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_default();
        let tag = scope_tag(&self.scope);
        (
            dir.join(format!("auth_leader-{tag}.lock")),
            dir.join(format!("auth_leader-{tag}.sock")),
        )
    }

    /// Whether this session is the auth leader for its login.
    pub fn is_auth_leader(&self) -> bool {
        self.auth_leader.lock().is_some()
    }

    /// Tries to become the auth leader for this session's login without blocking.
    /// Returns true when this session is (or just became) the leader.
    pub(crate) fn try_become_auth_leader(self: &Arc<Self>) -> bool {
        let mut slot = self.auth_leader.lock();
        if slot.is_some() {
            return true;
        }
        // The socket server needs a runtime; without one this session stays a follower.
        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let (lock_path, sock_path) = self.auth_leader_paths();
        if let Some(dir) = lock_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
        else {
            return false;
        };
        if file.try_lock_exclusive().is_err() {
            return false;
        }
        // We hold the lock, so any socket file left here belongs to a leader that is gone.
        let _ = std::fs::remove_file(&sock_path);
        let listener = match std::os::unix::net::UnixListener::bind(&sock_path)
            .and_then(|l| l.set_nonblocking(true).map(|()| l))
            .and_then(UnixListener::from_std)
        {
            Ok(listener) => listener,
            Err(e) => {
                tracing::warn!(error = %e, "auth: leader socket bind failed");
                return false;
            }
        };
        let server = tokio::spawn(serve_followers(listener, Arc::downgrade(self)));
        xai_grok_telemetry::unified_log::info(
            "auth.leader.acquired",
            None,
            Some(serde_json::json!({ "pid": std::process::id() })),
        );
        *slot = Some(AuthLeaderHold {
            _lock: file,
            server,
            sock: sock_path,
        });
        true
    }

    /// Gives up leadership (logout, or this session no longer holds a login).
    pub(crate) fn resign_auth_leader(&self) {
        if self.auth_leader.lock().take().is_some() {
            xai_grok_telemetry::unified_log::info(
                "auth.leader.resigned",
                None,
                Some(serde_json::json!({ "pid": std::process::id() })),
            );
        }
    }

    /// Called by the refresh chain right before it would take the auth file lock and exchange.
    /// The leader goes on; a follower asks the leader and adopts its stored login.
    pub(super) async fn auth_leader_gate(
        self: &Arc<Self>,
        reason: RefreshReason,
        urgency: RefreshUrgency,
    ) -> LeaderGate {
        if self.try_become_auth_leader() {
            return LeaderGate::Lead;
        }
        let (_, sock) = self.auth_leader_paths();
        let held_key = self.current_or_expired().map(|a| a.key);
        let request = LeaderRequest {
            scope: self.scope.clone(),
            server_rejected: reason == RefreshReason::ServerRejected,
            user_facing: urgency == RefreshUrgency::UserFacing,
            held_key_hash: held_key.as_deref().map(scope_tag),
        };
        for _ in 0..LEADER_CONNECT_ATTEMPTS {
            match UnixStream::connect(&sock).await {
                Ok(stream) => {
                    return match ask_leader(stream, &request).await {
                        Ok(()) => self.adopt_after_leader(reason, held_key.as_deref()),
                        Err(LeaderFailure::Transient(e)) => {
                            LeaderGate::Failed(AuthError::transient(format!("auth leader: {e}")))
                        }
                        Err(LeaderFailure::Permanent(failed)) => {
                            self.follow_leader_verdict(failed, held_key)
                        }
                    };
                }
                Err(_) => {
                    if self.try_become_auth_leader() {
                        return LeaderGate::Lead;
                    }
                    tokio::time::sleep(LEADER_RETRY_DELAY).await;
                }
            }
        }
        LeaderGate::Failed(AuthError::transient("auth leader did not answer"))
    }

    /// The leader's exchange for the login this session holds failed permanently: record the same verdict.
    /// invalid_grant (and only invalid_grant) means the refresh token is dead, so this session drops the
    /// login as the leader did; any other reason is recorded against the key, as the leader records it.
    fn follow_leader_verdict(
        &self,
        failed: RefreshTokenFailedReason,
        held_key: Option<String>,
    ) -> LeaderGate {
        if failed == RefreshTokenFailedReason::RefreshTokenRejected {
            if let Some(adopted) = self.try_adopt_disk_token(
                RefreshReason::ServerRejected,
                "auth: adopted a login after the leader's invalid_grant",
            ) {
                return LeaderGate::Adopted(Box::new(adopted));
            }
            self.clear_inner();
        } else if let Some(key) = held_key {
            self.record_permanent_failure(key, failed.into());
        }
        LeaderGate::Failed(AuthError::permanent(failed))
    }

    fn adopt_after_leader(&self, reason: RefreshReason, held_key: Option<&str>) -> LeaderGate {
        if let Some(adopted) =
            self.try_adopt_disk_token(reason, "auth: adopted the auth leader's login")
        {
            return LeaderGate::Adopted(Box::new(adopted));
        }
        // The stored login may already be the one we hold (the leader found it newer than the 401).
        match self.current() {
            Some(auth)
                if reason != RefreshReason::ServerRejected || held_key != Some(&auth.key) =>
            {
                LeaderGate::Adopted(Box::new(auth))
            }
            _ => LeaderGate::Failed(AuthError::transient(
                "auth leader answered but no new login is stored",
            )),
        }
    }

    /// The leader's side of one follower request.
    async fn answer_follower(self: Arc<Self>, request: LeaderRequest) -> Result<(), LeaderFailure> {
        if request.scope != self.scope {
            return Err(LeaderFailure::Transient(
                "the leader holds a different login".into(),
            ));
        }
        // Start from the newest stored login, so a request about an older one is answered without a refresh.
        self.pick_up_sibling_token();
        let leader_hash = self.current().map(|a| scope_tag(&a.key));
        if leader_hash.is_some() && leader_hash != request.held_key_hash {
            return Ok(());
        }
        let reason = if request.server_rejected {
            RefreshReason::ServerRejected
        } else {
            RefreshReason::PreRequest
        };
        let urgency = if request.user_facing {
            RefreshUrgency::UserFacing
        } else {
            RefreshUrgency::Background
        };
        let token_type = self.token_type();
        let refresh: std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<GrokAuth, AuthError>> + Send + '_>,
        > = Box::pin(self.refresh_chain(token_type, reason, urgency));
        refresh.await.map(|_| ()).map_err(|e| match e {
            AuthError::Refresh(RefreshTokenError::Permanent(failed)) => {
                LeaderFailure::Permanent(failed.reason)
            }
            other => LeaderFailure::Transient(other.to_string()),
        })
    }
}

async fn ask_leader(stream: UnixStream, request: &LeaderRequest) -> Result<(), LeaderFailure> {
    let exchange = async {
        let (read, mut write) = stream.into_split();
        let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
        line.push('\n');
        write
            .write_all(line.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        let mut reply = String::new();
        BufReader::new(read)
            .read_line(&mut reply)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::from_str::<LeaderReply>(reply.trim()).map_err(|e| format!("bad reply: {e}"))
    };
    match tokio::time::timeout(LEADER_REPLY_TIMEOUT, exchange).await {
        Err(_) => Err(LeaderFailure::Transient("no answer in time".into())),
        Ok(Err(e)) => Err(LeaderFailure::Transient(e)),
        Ok(Ok(reply)) if reply.ok => Ok(()),
        Ok(Ok(reply)) => match reply.permanent {
            Some(name) => Err(LeaderFailure::Permanent(reason_from_name(&name))),
            None => Err(LeaderFailure::Transient(
                reply.error.unwrap_or_else(|| "refresh failed".into()),
            )),
        },
    }
}

async fn serve_followers(listener: UnixListener, leader: Weak<AuthManager>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(LEADER_RETRY_DELAY).await;
            continue;
        };
        let Some(mgr) = leader.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read).read_line(&mut line).await.is_err() {
                return;
            }
            let failed = |error: String, permanent: Option<String>| LeaderReply {
                ok: false,
                error: Some(error),
                permanent,
            };
            let reply = match serde_json::from_str::<LeaderRequest>(line.trim()) {
                Ok(request) => match mgr.answer_follower(request).await {
                    Ok(()) => LeaderReply {
                        ok: true,
                        error: None,
                        permanent: None,
                    },
                    Err(LeaderFailure::Transient(e)) => failed(e, None),
                    Err(LeaderFailure::Permanent(reason)) => failed(
                        reason.user_message().to_string(),
                        Some(reason_name(reason).to_owned()),
                    ),
                },
                Err(e) => failed(format!("bad request: {e}"), None),
            };
            if let Ok(mut out) = serde_json::to_string(&reply) {
                out.push('\n');
                let _ = write.write_all(out.as_bytes()).await;
            }
        });
    }
}
