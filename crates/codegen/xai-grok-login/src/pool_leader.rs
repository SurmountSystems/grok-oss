//! Leader-only routing for pool slot refreshes (#330).
//!
//! Contract (tests below):
//! - Every pool slot refresh-token exchange comes from the pool leader: the one session holding
//!   pool_leader.lock in the grok home. A follower asks the leader over pool_leader.sock and reads
//!   the stored key afterwards; it never calls the auth server, including after a 401.
//! - One refresh per token: the leader refreshes one slot at a time, and only when the stored key is
//!   still the key the caller held. A request about an older key is answered with the stored one.
//! - The rotated refresh token is stored with its access key before anyone is told about the new key.
//! - Takeover: when the leader ends, the lock is released. The next session that needs a refresh finds
//!   no answer on the socket and tries the lock without blocking; exactly one wins.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::pool::{PoolRefreshResult, PoolSlot, PoolSlotRefresher, SuperGrokPool};

const POOL_LEADER_LOCK: &str = "pool_leader.lock";
const POOL_LEADER_SOCK: &str = "pool_leader.sock";
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_ATTEMPTS: u32 = 50;
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// What a routed pool slot refresh did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutedPoolRefresh {
    /// The slot now holds a newer key than the caller's (this call or an earlier one refreshed it).
    /// Both are the stored values, so saving them again is harmless.
    Refreshed {
        key: String,
        refresh_token: Option<String>,
    },
    /// The refresh token was rejected (invalid_grant).
    Rejected,
    /// Any other failure; retry_after carries a server Retry-After when given, reason a short name.
    Failed {
        retry_after: Option<Duration>,
        reason: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
struct SlotRequest {
    user_id: String,
    /// A hash of the key the caller holds (never the key itself).
    held_key_hash: String,
}

#[derive(Serialize, Deserialize)]
struct SlotReply {
    /// "refreshed", "rejected" or "failed".
    result: String,
    retry_after_secs: Option<u64>,
    /// For "failed": a short reason name, never a secret.
    #[serde(default)]
    reason: Option<String>,
}

struct PoolLeaderHold {
    _lock: std::fs::File,
    server: tokio::task::JoinHandle<()>,
    sock: PathBuf,
}

impl Drop for PoolLeaderHold {
    fn drop(&mut self) {
        self.server.abort();
        // Still under the file lock, so this is our own socket.
        let _ = std::fs::remove_file(&self.sock);
    }
}

fn key_hash(key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// One session's way to refresh pool slots: as the pool leader, or by asking it.
pub struct PoolRefreshRouter {
    home: PathBuf,
    refresher: Arc<dyn PoolSlotRefresher>,
    hold: parking_lot::Mutex<Option<PoolLeaderHold>>,
    /// The leader refreshes one slot at a time.
    flight: tokio::sync::Mutex<()>,
    /// Rotated slot tokens the leader could not store yet, by user id. The spent refresh token is
    /// never sent again; these are stored on the next request for the slot or by the retry worker.
    unstored: parking_lot::Mutex<std::collections::HashMap<String, (String, Option<String>)>>,
    store_retry_running: std::sync::atomic::AtomicBool,
}

/// How often the leader retries storing a rotated slot token whose store failed.
const STORE_RETRY_INTERVAL: Duration = Duration::from_secs(30);

impl PoolRefreshRouter {
    pub fn new(grok_home: &Path, refresher: Arc<dyn PoolSlotRefresher>) -> Arc<Self> {
        Arc::new(Self {
            home: grok_home.to_path_buf(),
            refresher,
            hold: parking_lot::Mutex::new(None),
            flight: tokio::sync::Mutex::new(()),
            unstored: parking_lot::Mutex::new(std::collections::HashMap::new()),
            store_retry_running: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub fn is_leader(&self) -> bool {
        self.hold.lock().is_some()
    }

    /// Tries to become the pool leader without blocking; true when this session is the leader.
    pub fn try_become_leader(self: &Arc<Self>) -> bool {
        let mut hold = self.hold.lock();
        if hold.is_some() {
            return true;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return false;
        }
        let _ = std::fs::create_dir_all(&self.home);
        let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.home.join(POOL_LEADER_LOCK))
        else {
            return false;
        };
        if file.try_lock_exclusive().is_err() {
            return false;
        }
        let sock = self.home.join(POOL_LEADER_SOCK);
        let _ = std::fs::remove_file(&sock);
        let listener = match std::os::unix::net::UnixListener::bind(&sock)
            .and_then(|l| l.set_nonblocking(true).map(|()| l))
            .and_then(UnixListener::from_std)
        {
            Ok(listener) => listener,
            Err(e) => {
                tracing::warn!(error = %e, "pool: leader socket bind failed");
                return false;
            }
        };
        let server = tokio::spawn(serve(listener, Arc::downgrade(self)));
        xai_grok_telemetry::unified_log::info(
            "pool.leader.acquired",
            None,
            Some(serde_json::json!({ "pid": std::process::id() })),
        );
        *hold = Some(PoolLeaderHold {
            _lock: file,
            server,
            sock,
        });
        true
    }

    /// Gives up the pool leader role (session end).
    pub fn resign(&self) {
        self.hold.lock().take();
    }

    /// Refreshes one slot whose key held_key was rejected or is due, through the pool leader.
    pub async fn refresh_slot(
        self: &Arc<Self>,
        user_id: &str,
        held_key: &str,
    ) -> RoutedPoolRefresh {
        let request = SlotRequest {
            user_id: user_id.to_owned(),
            held_key_hash: key_hash(held_key),
        };
        let result = 'route: {
            if self.try_become_leader() {
                break 'route self.lead(&request).await;
            }
            let sock = self.home.join(POOL_LEADER_SOCK);
            for _ in 0..CONNECT_ATTEMPTS {
                match UnixStream::connect(&sock).await {
                    Ok(stream) => break 'route ask(stream, &request).await,
                    Err(_) => {
                        if self.try_become_leader() {
                            break 'route self.lead(&request).await;
                        }
                        tokio::time::sleep(RETRY_DELAY).await;
                    }
                }
            }
            SlotReply {
                result: "failed".into(),
                retry_after_secs: None,
                reason: Some("no_leader".into()),
            }
        };
        if result.result == "refreshed" {
            SuperGrokPool::open(&self.home).invalidate_slot_secrets(user_id);
        }
        match result.result.as_str() {
            "refreshed" => match SuperGrokPool::open(&self.home).read_secrets(user_id) {
                Ok((key, refresh_token)) if key != held_key => {
                    RoutedPoolRefresh::Refreshed { key, refresh_token }
                }
                _ => RoutedPoolRefresh::Failed {
                    retry_after: None,
                    reason: None,
                },
            },
            "rejected" => RoutedPoolRefresh::Rejected,
            _ => RoutedPoolRefresh::Failed {
                retry_after: result.retry_after_secs.map(Duration::from_secs),
                reason: result.reason,
            },
        }
    }

    /// Retries storing kept rotated tokens until none are left (the pool side of the #325 write-back).
    fn spawn_store_retry(self: &Arc<Self>) {
        use std::sync::atomic::Ordering;
        if self.store_retry_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(STORE_RETRY_INTERVAL).await;
                let Some(router) = weak.upgrade() else {
                    return;
                };
                let _flight = router.flight.lock().await;
                let pool = SuperGrokPool::open(&router.home);
                let pending: Vec<_> = router
                    .unstored
                    .lock()
                    .iter()
                    .map(|(id, tokens)| (id.clone(), tokens.clone()))
                    .collect();
                for (user_id, (key, refresh_token)) in pending {
                    if pool
                        .refresh_account(&user_id, &key, refresh_token.as_deref())
                        .is_ok()
                    {
                        router.unstored.lock().remove(&user_id);
                        xai_grok_telemetry::unified_log::info(
                            "pool.leader.kept_token_stored",
                            None,
                            None,
                        );
                    }
                }
                if router.unstored.lock().is_empty() {
                    router.store_retry_running.store(false, Ordering::Release);
                    return;
                }
            }
        });
    }

    /// The leader's side: one slot at a time, and only if the caller still holds the stored key.
    async fn lead(self: &Arc<Self>, request: &SlotRequest) -> SlotReply {
        let reply = |result: &str, retry_after_secs: Option<u64>| SlotReply {
            result: result.into(),
            retry_after_secs,
            reason: None,
        };
        let _flight = self.flight.lock().await;
        let pool = SuperGrokPool::open(&self.home);
        // A rotated token kept from a failed store: store it now; never exchange the spent one.
        let kept = self.unstored.lock().get(&request.user_id).cloned();
        if let Some((key, refresh_token)) = kept {
            return match pool.refresh_account(&request.user_id, &key, refresh_token.as_deref()) {
                Ok(()) => {
                    self.unstored.lock().remove(&request.user_id);
                    reply("refreshed", None)
                }
                Err(_) => SlotReply {
                    reason: Some("store_failed".into()),
                    ..reply("failed", None)
                },
            };
        }
        pool.invalidate_slot_secrets(&request.user_id);
        let Ok((stored_key, refresh_token)) = pool.read_secrets(&request.user_id) else {
            return reply("failed", None);
        };
        if key_hash(&stored_key) != request.held_key_hash {
            // Already refreshed (by an earlier request or the proactive pass): no second refresh.
            return reply("refreshed", None);
        }
        let Some(slot) = pool.load_slots().ok().and_then(|slots| {
            slots
                .into_iter()
                .find(|slot: &PoolSlot| slot.user_id == request.user_id)
        }) else {
            return reply("failed", None);
        };
        // Re-read stored secrets immediately before the exchange.
        pool.invalidate_slot_secrets(&request.user_id);
        let Ok((stored_key, refresh_token)) = pool.read_secrets(&request.user_id) else {
            return reply("failed", None);
        };
        if key_hash(&stored_key) != request.held_key_hash {
            return reply("refreshed", None);
        }
        match self
            .refresher
            .refresh(&slot, refresh_token.as_deref())
            .await
        {
            PoolRefreshResult::Refreshed { key, refresh_token } => {
                // The rotated refresh token is stored with its key before anyone hears about the new key.
                match pool.refresh_account(&request.user_id, &key, refresh_token.as_deref()) {
                    Ok(()) => reply("refreshed", None),
                    Err(e) => {
                        xai_grok_telemetry::unified_log::error(
                            "pool.leader.store_failed",
                            None,
                            Some(
                                serde_json::json!({ "order": slot.order, "error": e.to_string() }),
                            ),
                        );
                        // Keep the rotated token (the old one is spent) and retry storing it.
                        self.unstored
                            .lock()
                            .insert(request.user_id.clone(), (key, refresh_token));
                        self.spawn_store_retry();
                        SlotReply {
                            reason: Some("store_failed".into()),
                            ..reply("failed", None)
                        }
                    }
                }
            }
            PoolRefreshResult::Rejected => {
                let Ok((after_key, after_rt)) = pool.read_secrets(&request.user_id) else {
                    return reply("rejected", None);
                };
                if after_key != stored_key || after_rt != refresh_token {
                    // Newer stored tokens (a sign-in during this exchange). Keep them.
                    return reply("refreshed", None);
                }
                reply("rejected", None)
            }
            PoolRefreshResult::Failed {
                retry_after,
                reason,
            } => SlotReply {
                reason: reason.map(str::to_owned),
                ..reply("failed", retry_after.map(|d| d.as_secs()))
            },
        }
    }
}

async fn ask(stream: UnixStream, request: &SlotRequest) -> SlotReply {
    let failed = || SlotReply {
        result: "failed".into(),
        retry_after_secs: None,
        reason: Some("leader_unanswered".into()),
    };
    let exchange = async {
        let (read, mut write) = stream.into_split();
        let mut line = serde_json::to_string(request).ok()?;
        line.push('\n');
        write.write_all(line.as_bytes()).await.ok()?;
        let mut reply = String::new();
        BufReader::new(read).read_line(&mut reply).await.ok()?;
        serde_json::from_str::<SlotReply>(reply.trim()).ok()
    };
    tokio::time::timeout(REPLY_TIMEOUT, exchange)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(failed)
}

async fn serve(listener: UnixListener, leader: Weak<PoolRefreshRouter>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(RETRY_DELAY).await;
            continue;
        };
        let Some(router) = leader.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read).read_line(&mut line).await.is_err() {
                return;
            }
            let reply = match serde_json::from_str::<SlotRequest>(line.trim()) {
                Ok(request) => router.lead(&request).await,
                Err(_) => SlotReply {
                    result: "failed".into(),
                    retry_after_secs: None,
                    reason: Some("bad_request".into()),
                },
            };
            if let Ok(mut out) = serde_json::to_string(&reply) {
                out.push('\n');
                let _ = write.write_all(out.as_bytes()).await;
            }
        });
    }
}

/// A [PoolSlotRefresher] for the proactive pass that sends the exchange through the pool leader,
/// so proactive and live-request refreshes share one leader and one refresh per token.
pub struct RoutedPoolSlotRefresher(pub Arc<PoolRefreshRouter>);

#[async_trait::async_trait]
impl PoolSlotRefresher for RoutedPoolSlotRefresher {
    async fn refresh(&self, slot: &PoolSlot, _refresh_token: Option<&str>) -> PoolRefreshResult {
        let pool = SuperGrokPool::open(&self.0.home);
        let Ok((held_key, _)) = pool.read_secrets(&slot.user_id) else {
            return PoolRefreshResult::Failed {
                retry_after: None,
                reason: None,
            };
        };
        match self.0.refresh_slot(&slot.user_id, &held_key).await {
            RoutedPoolRefresh::Refreshed { key, refresh_token } => {
                PoolRefreshResult::Refreshed { key, refresh_token }
            }
            RoutedPoolRefresh::Rejected => PoolRefreshResult::Rejected,
            RoutedPoolRefresh::Failed { retry_after, .. } => PoolRefreshResult::Failed {
                retry_after,
                reason: None,
            },
        }
    }
}

#[cfg(test)]
mod pool_leader_contract_tests {
    use super::*;
    use crate::model::{AuthMode, GrokAuth};
    use std::sync::atomic::{AtomicU32, Ordering};

    pub(super) struct CountingSlotRefresher {
        pub(super) calls: Arc<AtomicU32>,
    }
    #[async_trait::async_trait]
    impl PoolSlotRefresher for CountingSlotRefresher {
        async fn refresh(
            &self,
            _slot: &PoolSlot,
            refresh_token: Option<&str>,
        ) -> PoolRefreshResult {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            PoolRefreshResult::Refreshed {
                key: format!("slot-key-new-{n}"),
                refresh_token: Some(format!("{}-next", refresh_token.unwrap_or("none"))),
            }
        }
    }

    /// One session and the counter for auth-server calls that session would make.
    type PoolLeaderSession = (Arc<PoolRefreshRouter>, Arc<AtomicU32>);

    struct FixedSlotRefresher {
        calls: Arc<AtomicU32>,
        result: PoolRefreshResult,
    }
    #[async_trait::async_trait]
    impl PoolSlotRefresher for FixedSlotRefresher {
        async fn refresh(
            &self,
            _slot: &PoolSlot,
            _refresh_token: Option<&str>,
        ) -> PoolRefreshResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result.clone()
        }
    }

    /// One temp home with one pool slot, and N sessions (routers), each with its own counting refresher.
    fn fixture(n: usize) -> (tempfile::TempDir, Vec<PoolLeaderSession>) {
        fixture_with(n, |calls| Arc::new(CountingSlotRefresher { calls }))
    }

    fn fixture_with(
        n: usize,
        make: impl Fn(Arc<AtomicU32>) -> Arc<dyn PoolSlotRefresher>,
    ) -> (tempfile::TempDir, Vec<PoolLeaderSession>) {
        let dir = tempfile::tempdir().unwrap();
        SuperGrokPool::open(dir.path())
            .add_account(
                &GrokAuth {
                    key: "slot-key-old".into(),
                    auth_mode: AuthMode::Oidc,
                    user_id: "slot-user".into(),
                    email: Some("slot@example.com".into()),
                    refresh_token: Some("slot-rt-1".into()),
                    ..GrokAuth::test_default()
                },
                &[],
            )
            .unwrap();
        let routers = (0..n)
            .map(|_| {
                let calls = Arc::new(AtomicU32::new(0));
                let router = PoolRefreshRouter::new(dir.path(), make(calls.clone()));
                (router, calls)
            })
            .collect();
        (dir, routers)
    }

    fn total(routers: &[PoolLeaderSession]) -> u32 {
        routers.iter().map(|(_, c)| c.load(Ordering::SeqCst)).sum()
    }

    async fn refresh_all(routers: &[PoolLeaderSession], held: &str) -> Vec<RoutedPoolRefresh> {
        let handles: Vec<_> = routers
            .iter()
            .map(|(r, _)| {
                let r = r.clone();
                let held = held.to_owned();
                tokio::spawn(async move { r.refresh_slot("slot-user", &held).await })
            })
            .collect();
        let mut out = Vec::new();
        for h in handles {
            out.push(h.await.unwrap());
        }
        out
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_the_pool_leader_calls_the_auth_server_for_a_slot() {
        let (dir, routers) = fixture(3);
        assert!(routers[0].0.try_become_leader());
        assert!(
            !routers[1].0.try_become_leader(),
            "one pool leader per home"
        );
        let out = routers[1].0.refresh_slot("slot-user", "slot-key-old").await;
        assert!(
            matches!(out, RoutedPoolRefresh::Refreshed { .. }),
            "{out:?}"
        );
        assert_eq!(
            routers[0].1.load(Ordering::SeqCst),
            1,
            "the leader refreshed"
        );
        assert_eq!(
            routers[1].1.load(Ordering::SeqCst),
            0,
            "a follower never calls the auth server"
        );
        let (key, rt) = SuperGrokPool::open(dir.path())
            .read_secrets("slot-user")
            .unwrap();
        assert_eq!(key, "slot-key-new-0");
        assert_eq!(
            rt.as_deref(),
            Some("slot-rt-1-next"),
            "the rotated token is stored"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_401s_on_one_slot_make_one_refresh() {
        let (_dir, routers) = fixture(5);
        for out in refresh_all(&routers, "slot-key-old").await {
            match out {
                RoutedPoolRefresh::Refreshed { key, .. } => assert_eq!(key, "slot-key-new-0"),
                other => panic!("every session gets the new key, got {other:?}"),
            }
        }
        assert_eq!(total(&routers), 1, "one refresh per token");
        assert_eq!(routers.iter().filter(|(r, _)| r.is_leader()).count(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pool_leader_handover_does_not_stampede_auth_server() {
        let (_dir, mut routers) = fixture(5);
        assert!(routers[0].0.try_become_leader());
        let (old, old_calls) = routers.remove(0);
        old.resign();
        drop(old);
        for out in refresh_all(&routers, "slot-key-old").await {
            assert!(
                matches!(out, RoutedPoolRefresh::Refreshed { .. }),
                "{out:?}"
            );
        }
        assert_eq!(old_calls.load(Ordering::SeqCst), 0);
        assert_eq!(total(&routers), 1, "one refresh after the handover");
        assert_eq!(
            routers.iter().filter(|(r, _)| r.is_leader()).count(),
            1,
            "exactly one new leader"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pool_follower_gets_rejected_when_the_leader_gets_invalid_grant() {
        let (_dir, routers) = fixture_with(2, |calls| {
            Arc::new(FixedSlotRefresher {
                calls,
                result: PoolRefreshResult::Rejected,
            })
        });
        assert!(routers[0].0.try_become_leader());
        let out = routers[1].0.refresh_slot("slot-user", "slot-key-old").await;
        assert_eq!(
            out,
            RoutedPoolRefresh::Rejected,
            "the follower marks the slot the same way"
        );
        assert_eq!(routers[1].1.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_invalid_grant_reaches_a_follower_as_rejected() {
        let (_dir, routers) = fixture_with(2, |calls| {
            Arc::new(FixedSlotRefresher {
                calls,
                result: PoolRefreshResult::Failed {
                    retry_after: None,
                    reason: Some("network"),
                },
            })
        });
        assert!(routers[0].0.try_become_leader());
        let out = routers[1].0.refresh_slot("slot-user", "slot-key-old").await;
        assert_eq!(
            out,
            RoutedPoolRefresh::Failed {
                retry_after: None,
                reason: Some("network".into()),
            },
            "a network failure is not a dead slot"
        );
    }

    /// A rotated slot token whose store fails is kept by the leader and stored later, and the
    /// spent refresh token is never sent again (same idea as the #325 login write-back).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn pool_slot_rotated_token_whose_store_fails_is_kept_and_stored_later() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, routers) = fixture(2);
        assert!(routers[0].0.try_become_leader());
        let creds = dir.path().join("provider_credentials.json");
        assert!(
            creds.is_file(),
            "the fixture stores slot secrets in this file"
        );
        std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o400)).unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let first = routers[1].0.refresh_slot("slot-user", "slot-key-old").await;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&creds, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            matches!(first, RoutedPoolRefresh::Failed { .. }),
            "{first:?}"
        );
        assert_eq!(total(&routers), 1);
        let second = routers[1].0.refresh_slot("slot-user", "slot-key-old").await;
        match second {
            RoutedPoolRefresh::Refreshed { key, refresh_token } => {
                assert_eq!(key, "slot-key-new-0", "the kept token is stored");
                assert_eq!(refresh_token.as_deref(), Some("slot-rt-1-next"));
            }
            other => panic!("the kept token is stored on the next request, got {other:?}"),
        }
        assert_eq!(
            total(&routers),
            1,
            "the spent refresh token is never sent again"
        );
    }
}

#[cfg(test)]
mod pool_cross_process_cache_tests {
    use super::*;
    use crate::credentials_store::test_hooks;
    use crate::model::{AuthMode, GrokAuth};
    use crate::pool::{pool_refresh_url, pool_secret_url};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    #[tokio::test]
    #[serial_test::serial]
    async fn follower_reads_tokens_another_process_stored_after_leader_refresh() {
        let _hooks = test_hooks::simulate_in_memory_keyring();
        let dir = tempfile::tempdir().unwrap();
        let _keyring = crate::pool::use_mock_keyring_for_pool_tests(dir.path());
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(
            &GrokAuth {
                key: "cross-process-old".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "cross-process-user".into(),
                email: Some("cross-process@example.com".into()),
                refresh_token: Some("cross-process-old-refresh".into()),
                ..GrokAuth::test_default()
            },
            &[],
        )
        .unwrap();
        let (held, _) = pool.read_secrets("cross-process-user").unwrap();
        assert_eq!(held, "cross-process-old");

        // Another process holds leadership and stores new tokens without
        // touching this process's credential cache.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.path().join(POOL_LEADER_LOCK))
            .unwrap();
        lock.try_lock_exclusive().unwrap();
        let listener = UnixListener::bind(dir.path().join(POOL_LEADER_SOCK)).unwrap();
        let home = dir.path().to_path_buf();
        let leader = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            BufReader::new(read).read_line(&mut line).await.unwrap();
            test_hooks::mock_seed(&pool_secret_url("cross-process-user"), "cross-process-new");
            test_hooks::mock_seed(
                &pool_refresh_url("cross-process-user"),
                "cross-process-new-refresh",
            );
            SuperGrokPool::open(&home)
                .clear_refresh_block("cross-process-user")
                .unwrap();
            let reply = SlotReply {
                result: "refreshed".into(),
                retry_after_secs: None,
                reason: None,
            };
            let mut out = serde_json::to_string(&reply).unwrap();
            out.push('\n');
            write.write_all(out.as_bytes()).await.unwrap();
        });

        let follower = PoolRefreshRouter::new(
            dir.path(),
            Arc::new(super::pool_leader_contract_tests::CountingSlotRefresher {
                calls: Arc::new(std::sync::atomic::AtomicU32::new(0)),
            }),
        );
        let result = follower.refresh_slot("cross-process-user", &held).await;
        leader.await.unwrap();
        assert_eq!(
            result,
            RoutedPoolRefresh::Refreshed {
                key: "cross-process-new".into(),
                refresh_token: Some("cross-process-new-refresh".into()),
            }
        );
        let loaded = pool.load_for_use(&[]).unwrap();
        assert_eq!(loaded[0].key, "cross-process-new");
        assert_eq!(
            loaded[0].refresh_token.as_deref(),
            Some("cross-process-new-refresh")
        );
    }

    #[test]
    #[serial_test::serial]
    fn pool_reads_adopt_tokens_written_by_another_process() {
        let _hooks = test_hooks::simulate_in_memory_keyring();
        let dir = tempfile::tempdir().unwrap();
        let _keyring = crate::pool::use_mock_keyring_for_pool_tests(dir.path());
        let pool = SuperGrokPool::open(dir.path());
        pool.add_account(
            &GrokAuth {
                key: "passive-old".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "passive-user".into(),
                email: Some("passive@example.com".into()),
                refresh_token: Some("passive-old-refresh".into()),
                ..GrokAuth::test_default()
            },
            &[],
        )
        .unwrap();
        assert_eq!(pool.load_for_use(&[]).unwrap()[0].key, "passive-old");

        test_hooks::mock_seed(&pool_secret_url("passive-user"), "passive-new");
        test_hooks::mock_seed(&pool_refresh_url("passive-user"), "passive-new-refresh");
        pool.clear_refresh_block("passive-user").unwrap();

        let loaded = SuperGrokPool::open(dir.path()).load_for_use(&[]).unwrap();
        assert_eq!(loaded[0].key, "passive-new");
        assert_eq!(
            loaded[0].refresh_token.as_deref(),
            Some("passive-new-refresh")
        );
    }
}
