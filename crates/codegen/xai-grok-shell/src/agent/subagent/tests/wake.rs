use super::*;
use agent_client_protocol::v1::schema as acp;

/// Wake-test wait bound. Same 45 seconds the coordinator join in this module already uses.
const WAKE_WAIT_BOUND: std::time::Duration = std::time::Duration::from_secs(45);

#[derive(Clone)]
struct RunShellChildTestRunner {
    contexts: std::sync::Arc<parking_lot::Mutex<std::collections::VecDeque<SubagentSpawnContext>>>,
    complete_first: std::sync::Arc<std::sync::atomic::AtomicBool>,
    gateway: GatewaySender,
}

impl RunShellChildTestRunner {
    fn new(
        contexts: impl IntoIterator<Item = SubagentSpawnContext>,
        complete_first: bool,
        gateway: GatewaySender,
    ) -> Self {
        Self {
            contexts: std::sync::Arc::new(parking_lot::Mutex::new(contexts.into_iter().collect())),
            complete_first: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(complete_first)),
            gateway,
        }
    }
}

impl xai_grok_tools::implementations::grok_build::task::coordinator::ChildRunner
    for RunShellChildTestRunner
{
    type Control = ShellChildRuntime;
    type RootControl =
        xai_grok_tools::implementations::grok_build::task::root_control::NoRootControl;
    type CompletionData = ShellCompletionData;
    type RunFuture = xai_grok_tools::implementations::grok_build::task::coordinator::LocalBoxFuture<
        ChildRunOutput<ShellCompletionData>,
    >;
    type ValidateFuture =
        xai_grok_tools::implementations::grok_build::task::coordinator::LocalBoxFuture<
            SubagentValidateTypeOutcome,
        >;
    type DescribeFuture =
        xai_grok_tools::implementations::grok_build::task::coordinator::LocalBoxFuture<
            SubagentDescribeOutcome,
        >;

    fn run(
        &self,
        run: xai_grok_tools::implementations::grok_build::task::coordinator::ChildRunRequest<
            Self::Control,
        >,
    ) -> Self::RunFuture {
        if self
            .complete_first
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            return Box::pin(std::future::ready(ChildRunOutput {
                result: SubagentResult {
                    success: true,
                    output: std::sync::Arc::from("prior output"),
                    subagent_id: run.request.id.clone(),
                    child_session_id: run.request.id,
                    tool_calls: 2,
                    turns: 1,
                    duration_ms: 7,
                    ..Default::default()
                },
                completion_data: ShellCompletionData::default(),
                snapshot_ref: Some("refs/grok/subagents/prior".to_owned()),
            }));
        }
        let ctx = self
            .contexts
            .try_lock_for(WAKE_WAIT_BOUND)
            .expect("run context lock within the 45s wake bound")
            .pop_front()
            .expect("run context");
        let gateway = self.gateway.clone();
        let completion_data = ShellCompletionData::from_context(&ctx, run.attempt_id.clone(), None);
        Box::pin(async move {
            within_wake_bound(
                "shell child",
                run_shell_child(run, ctx, completion_data, gateway, None),
            )
            .await
        })
    }

    fn validate_type(
        &self,
        _subagent_type: String,
        _parent_session_id: String,
    ) -> Self::ValidateFuture {
        Box::pin(std::future::ready(SubagentValidateTypeOutcome::Ok))
    }

    fn describe_type(
        &self,
        _subagent_type: String,
        _harness_agent_type: Option<String>,
        _parent_session_id: String,
    ) -> Self::DescribeFuture {
        Box::pin(std::future::ready(SubagentDescribeOutcome::Unavailable))
    }

    fn supports_wake(&self) -> bool {
        true
    }

    fn on_completed(
        &self,
        completion: ChildCompletion<Self::CompletionData>,
        terminal_published: Box<dyn FnOnce() + Send>,
    ) {
        present_child_completion(completion, &self.gateway, false);
        terminal_published();
    }
}

fn prior_wake_meta(id: &str, model_id: &str) -> SubagentMeta {
    SubagentMeta {
        subagent_id: id.to_owned(),
        attempt_id: Some("at1.prior".to_owned()),
        parent_session_id: "setup-parent".to_owned(),
        child_session_id: id.to_owned(),
        subagent_type: "general-purpose".to_owned(),
        description: "prior description".to_owned(),
        prompt: "prior prompt".to_owned(),
        status: "completed".to_owned(),
        started_at: jiff::Timestamp::now(),
        completed_at: Some(jiff::Timestamp::now()),
        duration_ms: Some(7),
        tool_calls: Some(2),
        turns: Some(1),
        error: None,
        effective_context_source: Some("new".to_owned()),
        context_normalized: false,
        fork_copy_error: None,
        persona: None,
        resumed_from: None,
        child_cwd: Some("/tmp".to_owned()),
        worktree_path: None,
        snapshot_ref: Some("refs/grok/subagents/prior".to_owned()),
        effective_model_id: Some(model_id.to_owned()),
    }
}

async fn assert_wake_setup_failure_preserves_prior_durable_state(
    build_failure: impl FnOnce(std::path::PathBuf) -> SubagentSetupFailure,
) {
    use crate::session::storage::StorageAdapter;
    use xai_grok_sampling_types::conversation::ConversationItem;
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };

    let mut ctx = ctx_with_toggle(HashMap::new());
    ctx.sampling_config.model = "test".to_owned();
    ctx.model_id = acp::SessionModeId::new("test");
    ctx.parent_agent_name = Some("general-purpose".to_owned());
    let meta_dir = tempfile::tempdir().expect("meta dir");
    let id = uuid::Uuid::now_v7().to_string();
    let prior_meta = prior_wake_meta(&id, "test");
    assert!(write_subagent_meta(meta_dir.path(), &prior_meta));
    assert!(write_subagent_output(meta_dir.path(), "prior output"));
    ctx.setup_failure = Some(build_failure(meta_dir.path().to_path_buf()));
    ctx.parent_session_id = "setup-parent".into();
    ctx.parent_cwd = std::path::PathBuf::from("/tmp");
    let child_info = SessionInfo {
        id: acp::SessionId::new(id.clone()),
        cwd: "/tmp".to_owned(),
    };
    let storage = crate::session::storage::jsonl::JsonlStorageAdapter::with_root(
        crate::util::grok_home::grok_home(),
    );
    within_wake_bound(
        "session init",
        storage.init_session(&child_info, acp::SessionModeId::new("test")),
    )
    .await
    .expect("session");
    within_wake_bound(
        "system message",
        storage.append_chat_message(&child_info, &ConversationItem::system("prior system")),
    )
    .await
    .expect("system message");
    within_wake_bound(
        "assistant message",
        storage.append_chat_message(&child_info, &ConversationItem::assistant("prior work")),
    )
    .await
    .expect("assistant message");
    within_wake_bound(
        "prior model",
        storage.update_current_model(&child_info, &acp::SessionModeId::new("prior-model")),
    )
    .await
    .expect("prior model");
    ctx.model_id = acp::SessionModeId::new("rejected-wake-model");
    ctx.sampling_config.model = "rejected-wake-model".to_owned();
    let child_session_dir = crate::session::persistence::session_dir(&child_info);
    let prior_transcript =
        std::fs::read(child_session_dir.join("chat_history.jsonl")).expect("prior transcript");
    let prior_summary_bytes =
        std::fs::read(child_session_dir.join("summary.json")).expect("prior summary");
    let prior_summary: crate::session::persistence::Summary =
        serde_json::from_slice(&prior_summary_bytes).expect("parse prior summary");
    let (parent_cmd_tx, mut parent_cmd_rx) = mpsc::unbounded_channel();
    ctx.parent_cmd_tx = Some(parent_cmd_tx);
    let (gateway, mut gateway_rx) = test_gateway_with_receiver();
    let (command_tx, command_rx) = SubagentCoordinator::<RunShellChildTestRunner>::channel();
    let coordinator = tokio::task::spawn_local(
        SubagentCoordinator::from_channel(
            command_rx,
            RunShellChildTestRunner::new([ctx], true, gateway),
            CoordinatorConfig::default(),
        )
        .run(),
    );
    let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
    assert!(
        within_wake_bound(
            "prior spawn",
            backend.spawn(auto_wake_test_request(&id), None),
        )
        .await
        .expect("prior spawn")
        .success
    );
    while parent_cmd_rx.try_recv().is_ok() {}
    while gateway_rx.try_recv().is_ok() {}
    assert_eq!(
        within_wake_bound(
            "wake send",
            backend.send_active_message(
                ActiveAgentMessageRequest::try_new(&id, "continue").expect("wake request"),
            ),
        )
        .await,
        ActiveAgentMessageOutcome::NotActiveOrFinalizing
    );
    let restored = within_wake_bound("prior snapshot query", backend.query(&id, false, None))
        .await
        .expect("restored prior snapshot");
    assert!(matches!(
        restored.status,
        SubagentSnapshotStatus::Completed { ref output, .. } if output == "prior output"
    ));
    drop(backend);
    within_wake_bound("coordinator", coordinator)
        .await
        .expect("coordinator");

    let restored_meta: SubagentMeta = serde_json::from_str(
        &std::fs::read_to_string(meta_dir.path().join("meta.json")).expect("meta"),
    )
    .expect("metadata");
    assert_eq!(prior_meta.attempt_id, restored_meta.attempt_id);
    assert_eq!(prior_meta.status, restored_meta.status);
    assert_eq!(prior_meta.completed_at, restored_meta.completed_at);
    assert_eq!(prior_meta.snapshot_ref, restored_meta.snapshot_ref);
    assert_eq!(prior_meta.error, restored_meta.error);
    assert_eq!(
        read_subagent_output(meta_dir.path()).as_deref(),
        Some("prior output")
    );
    assert_eq!(
        std::fs::read(child_session_dir.join("chat_history.jsonl"))
            .expect("transcript after rejected wake"),
        prior_transcript,
    );
    let restored_summary_bytes =
        std::fs::read(child_session_dir.join("summary.json")).expect("restored summary");
    let restored_summary: crate::session::persistence::Summary =
        serde_json::from_slice(&restored_summary_bytes).expect("parse restored summary");
    assert_eq!(restored_summary_bytes, prior_summary_bytes);
    assert_eq!(
        restored_summary.current_model_id,
        prior_summary.current_model_id
    );
    assert_eq!(
        restored_summary.next_trace_turn,
        prior_summary.next_trace_turn
    );
    assert_eq!(restored_summary.attempt_id, prior_summary.attempt_id);
    assert!(parent_cmd_rx.try_recv().is_err());
    assert!(gateway_rx.try_recv().is_err());
}

/// Wake tests that run child turns use their own grok home on this thread. The tests use a
/// current-thread runtime and a LocalSet, so their spawned tasks see it too. Before, they
/// ran under the process GROK_HOME, which #[serial] tests repoint to their own temp homes:
/// a wake turn then read that home and cleared the serial test's exhausted memo through
/// load_supergrok_session_candidates (seen Dec 17, 2026 in a full shell run, failing
/// apply_billing_100_pct_marks_session_when_dual_auth_ready and two wake tests). The three
/// wake-start tests that write their prior session files from other threads still use the
/// process home.
fn own_grok_home() -> (xai_dirs::ThreadGrokHomeGuard, tempfile::TempDir) {
    let home = tempfile::TempDir::new().expect("own grok home");
    let guard = xai_dirs::set_thread_grok_home_for_tests(home.path());
    (guard, home)
}

#[tokio::test(flavor = "current_thread")]
async fn wake_setup_failures_preserve_prior_durable_state_and_lifecycle() {
    let (_own_home_guard, _own_home) = own_grok_home();
    tokio::task::LocalSet::new()
        .run_until(async {
            within_wake_bound(
                "sampling client setup failure",
                assert_wake_setup_failure_preserves_prior_durable_state(|meta_dir| {
                    SubagentSetupFailure::SamplingClient { meta_dir }
                }),
            )
            .await;
            let blocker = tempfile::NamedTempFile::new().expect("blocker");
            within_wake_bound(
                "persistence setup failure",
                assert_wake_setup_failure_preserves_prior_durable_state(|meta_dir| {
                    SubagentSetupFailure::Persistence {
                        meta_dir,
                        persistence_dir: blocker.path().to_path_buf(),
                    }
                }),
            )
            .await;
        })
        .await;
}

fn configure_completion_harness(
    ctx: &mut SubagentSpawnContext,
    server: &xai_grok_test_support::MockInferenceServer,
    harness: RunShellChildHarnessConfig,
) {
    ctx.run_shell_child_harness = Some(harness);
    ctx.parent_session_id = "setup-parent".into();
    ctx.sampling_config.base_url = server.url();
    ctx.sampling_config.model = "test-model".into();
    ctx.sampling_config.api_backend = crate::sampling::ApiBackend::Responses;
    ctx.model_id = acp::SessionModeId::new("test-model");
}

/// Ends the test if this guard is still alive after [`WAKE_WAIT_BOUND`].
/// The deadline is `recv_timeout` on another OS thread, so it fires even
/// when the test's `current_thread` runtime is blocked and cannot poll.
struct WakeBoundGuard {
    done_tx: Option<std::sync::mpsc::Sender<()>>,
    watchdog: Option<std::thread::JoinHandle<()>>,
}

impl Drop for WakeBoundGuard {
    fn drop(&mut self) {
        if let Some(done_tx) = self.done_tx.take() {
            let _ = done_tx.send(());
        }
        // Detach. The watchdog waits only in `recv_timeout`, and this send wakes that wait.
        // Joining here would sit on the test's `current_thread` runtime.
        drop(self.watchdog.take());
    }
}

fn arm_wake_bound(what: &'static str) -> WakeBoundGuard {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let watchdog = std::thread::Builder::new()
        .name("wake-wait-bound".into())
        .spawn(move || {
            if done_rx.recv_timeout(WAKE_WAIT_BOUND).is_err() {
                eprintln!("{what} exceeded the 45s wake bound");
                std::process::exit(101);
            }
        })
        .expect("spawn wake wait bound");
    WakeBoundGuard {
        done_tx: Some(done_tx),
        watchdog: Some(watchdog),
    }
}

async fn within_wake_bound<T>(what: &'static str, fut: impl std::future::Future<Output = T>) -> T {
    let _bound = arm_wake_bound(what);
    match tokio::time::timeout(WAKE_WAIT_BOUND, fut).await {
        Ok(value) => value,
        Err(_) => panic!("{what} exceeded the 45s wake bound"),
    }
}

fn within_wake_bound_sync<T>(what: &'static str, body: impl FnOnce() -> T) -> T {
    let _bound = arm_wake_bound(what);
    body()
}

struct ParentUsageAck {
    stop: Option<std::sync::mpsc::Sender<()>>,
    outcome_rx: std::sync::mpsc::Receiver<Result<(), &'static str>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ParentUsageAck {
    /// Stops the ack thread. A stuck stop wait fails the test via `recv_timeout`.
    fn finish(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let outcome = self.outcome_rx.recv_timeout(WAKE_WAIT_BOUND);
        // Detach. Joining here could sit on the test thread if the ack thread were still inside a wait.
        drop(self.thread.take());
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(reason)) => panic!("{reason}"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("parent usage ack did not finish within the 45s wake bound");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("parent usage ack thread dropped its outcome");
            }
        }
    }
}

impl Drop for ParentUsageAck {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

/// Acks `RecordSubagentUsage` on another OS thread. The test's `current_thread`
/// runtime never blocks in `recv().await` for these commands.
fn spawn_parent_usage_ack(
    parent_cmd_rx: mpsc::UnboundedReceiver<SessionCommand>,
) -> ParentUsageAck {
    let (stop_tx, stop_rx) = std::sync::mpsc::channel();
    let (outcome_tx, outcome_rx) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("wake-parent-usage-ack".into())
        .spawn(move || {
            let outcome = drive_parent_usage_ack(parent_cmd_rx, stop_rx);
            let _ = outcome_tx.send(outcome);
        })
        .expect("spawn parent usage ack thread");
    ParentUsageAck {
        stop: Some(stop_tx),
        outcome_rx,
        thread: Some(thread),
    }
}

fn drive_parent_usage_ack(
    mut parent_cmd_rx: mpsc::UnboundedReceiver<SessionCommand>,
    stop: std::sync::mpsc::Receiver<()>,
) -> Result<(), &'static str> {
    loop {
        let idle_started = std::time::Instant::now();
        loop {
            match parent_cmd_rx.try_recv() {
                Ok(command) => {
                    if let SessionCommand::RecordSubagentUsage { respond_to, .. } = command {
                        let _ = respond_to.send(());
                    }
                    break;
                }
                Err(mpsc::error::TryRecvError::Disconnected) => return Ok(()),
                Err(mpsc::error::TryRecvError::Empty) => {
                    let left = WAKE_WAIT_BOUND.saturating_sub(idle_started.elapsed());
                    if left.is_zero() {
                        return Err("parent usage ack receive exceeded the 45s wake bound");
                    }
                    let slice = left.min(std::time::Duration::from_millis(50));
                    match stop.recv_timeout(slice) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            return Ok(());
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn unpublished_wake_completion_preserves_prior_durable_state_and_worktree() {
    let (_own_home_guard, _own_home) = own_grok_home();
    xai_test_utils::require_git!();
    use crate::session::storage::StorageAdapter;
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };
    use xai_test_utils::git::{run_git, seed_repo_with_remote};

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let temp = tempfile::TempDir::new().expect("tempdir");
            let (repo, _remote) =
                within_wake_bound_sync("seed repo", || seed_repo_with_remote(temp.path()));
            let id = uuid::Uuid::now_v7().to_string();
            let worktree = temp.path().join("wake-worktree");
            within_wake_bound_sync("wake worktree", || {
                xai_fast_worktree::WorktreeBuilder::new(&repo, &worktree)
                    .create()
                    .expect("worktree");
            });
            let meta_dir = temp.path().join("meta");
            let mut prior_meta = prior_wake_meta(&id, "test-model");
            prior_meta.child_cwd = Some(worktree.to_string_lossy().into_owned());
            prior_meta.worktree_path = Some(worktree.to_string_lossy().into_owned());
            prior_meta.snapshot_ref = Some("refs/grok/subagents/prior".to_owned());
            let prior_head =
                within_wake_bound_sync("prior head", || run_git(&repo, &["rev-parse", "HEAD"]));
            let prior_ref = prior_meta.snapshot_ref.as_deref().expect("snapshot ref");
            within_wake_bound_sync("prior ref", || {
                run_git(&repo, &["update-ref", prior_ref, &prior_head]);
            });
            assert!(write_subagent_meta(&meta_dir, &prior_meta));
            assert!(write_subagent_output(&meta_dir, "prior output"));

            let child_info = SessionInfo {
                id: acp::SessionId::new(id.clone()),
                cwd: worktree.to_string_lossy().into_owned(),
            };
            let storage = crate::session::storage::jsonl::JsonlStorageAdapter::with_root(
                crate::util::grok_home::grok_home(),
            );
            within_wake_bound(
                "session init",
                storage.init_session(&child_info, acp::SessionModeId::new("test-model")),
            )
            .await
            .expect("session");
            within_wake_bound(
                "system message",
                storage.append_chat_message(
                    &child_info,
                    &xai_grok_sampling_types::conversation::ConversationItem::system(
                        "prior system",
                    ),
                ),
            )
            .await
            .expect("system message");
            within_wake_bound(
                "assistant message",
                storage.append_chat_message(
                    &child_info,
                    &xai_grok_sampling_types::conversation::ConversationItem::assistant(
                        "prior work",
                    ),
                ),
            )
            .await
            .expect("assistant message");

            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            let mut ctx = ctx_with_toggle(HashMap::new());
            let completion_harness = RunShellChildHarnessConfig::new(
                meta_dir.clone(),
                InitialAttemptBehavior::CompleteBeforeAdmission,
            );
            configure_completion_harness(&mut ctx, &server, completion_harness.clone());
            ctx.parent_cwd = repo.clone();
            let mut config = crate::agent::config::Config::default();
            config.feature_values.insert(
                crate::agent::config::Feature::SubagentWorktreeSnapshot,
                true,
            );
            ctx.agent_config = Some(config);
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ctx.parent_cmd_tx = Some(parent_cmd_tx);
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let (gateway, mut gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ctx], true, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
            assert!(
                within_wake_bound(
                    "prior spawn",
                    backend.spawn(auto_wake_test_request(&id), None),
                )
                .await
                .expect("prior spawn")
                .success
            );
            while gateway_rx.try_recv().is_ok() {}

            assert_eq!(
                within_wake_bound(
                    "wake send",
                    backend.send_active_message(
                        ActiveAgentMessageRequest::try_new(&id, "continue").expect("wake request"),
                    ),
                )
                .await,
                ActiveAgentMessageOutcome::NotActiveOrFinalizing
            );
            let restored =
                within_wake_bound("prior snapshot query", backend.query(&id, false, None))
                    .await
                    .expect("restored prior snapshot");
            assert!(matches!(
                restored.status,
                SubagentSnapshotStatus::Completed { ref output, .. }
                    if output == "prior output"
            ));
            drop(backend);
            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();

            let restored_meta: SubagentMeta = serde_json::from_str(
                &std::fs::read_to_string(meta_dir.join("meta.json")).expect("meta"),
            )
            .expect("metadata");
            assert_eq!(restored_meta.attempt_id, prior_meta.attempt_id);
            assert_eq!(restored_meta.status, prior_meta.status);
            assert_eq!(restored_meta.completed_at, prior_meta.completed_at);
            assert_eq!(restored_meta.snapshot_ref, prior_meta.snapshot_ref);
            assert_eq!(
                within_wake_bound_sync("restored ref", || run_git(
                    &repo,
                    &["rev-parse", prior_ref]
                )),
                prior_head
            );
            assert_eq!(
                read_subagent_output(&meta_dir).as_deref(),
                Some("prior output")
            );
            assert!(worktree.is_dir());
            assert!(
                std::iter::from_fn(|| gateway_rx.try_recv().ok()).all(|message| {
                    !matches!(
                        message,
                        xai_acp_lib::AcpClientMessage::ExtNotification(args)
                            if args.request.params.get().contains("subagent_spawned")
                    )
                }),
                "unpublished wake must not emit SubagentSpawned"
            );
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn ordinary_spawn_with_failed_metadata_write_persists_output_and_disposes_worktree() {
    let (_own_home_guard, _own_home) = own_grok_home();
    xai_test_utils::require_git!();
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };
    use xai_test_utils::git::seed_repo_with_remote;

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let temp = tempfile::TempDir::new().expect("tempdir");
            let (repo, _remote) =
                within_wake_bound_sync("seed repo", || seed_repo_with_remote(temp.path()));
            let meta_dir = temp.path().join("meta");
            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            server.set_response("ordinary output");
            let id = uuid::Uuid::now_v7().to_string();
            let mut ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut ctx,
                &server,
                RunShellChildHarnessConfig::new(meta_dir.clone(), InitialAttemptBehavior::Normal),
            );
            ctx.parent_cwd = repo;
            ctx.fail_start_metadata_write = true;
            let mut config = crate::agent::config::Config::default();
            config.feature_values.insert(
                crate::agent::config::Feature::SubagentWorktreeSnapshot,
                true,
            );
            ctx.agent_config = Some(config);
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ctx.parent_cmd_tx = Some(parent_cmd_tx);
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let (gateway, _gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ctx], false, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
            let mut request = auto_wake_test_request(&id);
            request.runtime_overrides.isolation =
                Some(xai_tool_types::SubagentIsolationMode::Worktree);
            let result = within_wake_bound("ordinary spawn", backend.spawn(request, None))
                .await
                .expect("ordinary spawn");
            assert!(result.success);
            let output = result.output.to_string();
            assert_eq!(
                read_subagent_output(&meta_dir).as_deref(),
                Some(output.as_str())
            );
            let persisted: SubagentMeta = serde_json::from_str(
                &std::fs::read_to_string(meta_dir.join("meta.json")).expect("completion meta"),
            )
            .expect("metadata");
            assert_eq!(persisted.status, "completed");
            let worktree = persisted.worktree_path.as_deref().expect("worktree path");
            assert!(
                std::path::Path::new(worktree).starts_with(_own_home.path()),
                "the child worker thread must create its worktree under this test's own grok home, got {worktree}"
            );
            assert!(!std::path::Path::new(worktree).exists());
            assert!(persisted.snapshot_ref.is_some());

            drop(backend);
            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn ordinary_spawn_disposes_worktree_when_only_remote_settings_enable_snapshot() {
    let (_own_home_guard, _own_home) = own_grok_home();
    xai_test_utils::require_git!();
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };
    use xai_test_utils::git::seed_repo_with_remote;

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let temp = tempfile::TempDir::new().expect("tempdir");
            let (repo, _remote) =
                within_wake_bound_sync("seed repo", || seed_repo_with_remote(temp.path()));
            let meta_dir = temp.path().join("meta");
            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            server.set_response("ordinary output");
            let id = uuid::Uuid::now_v7().to_string();
            let mut ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut ctx,
                &server,
                RunShellChildHarnessConfig::new(meta_dir.clone(), InitialAttemptBehavior::Normal),
            );
            ctx.parent_cwd = repo;
            ctx.remote_settings = Some(crate::util::config::RemoteSettings {
                subagent_worktree_snapshot_enabled: Some(true),
                ..Default::default()
            });
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ctx.parent_cmd_tx = Some(parent_cmd_tx);
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let (gateway, _gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ctx], false, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
            let mut request = auto_wake_test_request(&id);
            request.runtime_overrides.isolation =
                Some(xai_tool_types::SubagentIsolationMode::Worktree);
            let result = within_wake_bound("ordinary spawn", backend.spawn(request, None))
                .await
                .expect("ordinary spawn");
            assert!(result.success);
            let persisted: SubagentMeta = serde_json::from_str(
                &std::fs::read_to_string(meta_dir.join("meta.json")).expect("completion meta"),
            )
            .expect("metadata");
            assert_eq!(persisted.status, "completed");
            let worktree = persisted.worktree_path.as_deref().expect("worktree path");
            assert!(
                std::path::Path::new(worktree).starts_with(_own_home.path()),
                "the child worker thread must create its worktree under this test's own grok home, got {worktree}"
            );
            assert!(
                !std::path::Path::new(worktree).exists(),
                "remote subagent_worktree_snapshot_enabled must reach the post-spawn dispose gate"
            );
            assert!(persisted.snapshot_ref.is_some());

            drop(backend);
            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();
        })
        .await;
}

/// The child's actor no longer binds itself; `run_shell_child` binds it once the actor is up,
/// ahead of the first turn, and teardown releases it.
#[tokio::test(flavor = "current_thread")]
async fn ordinary_spawn_binds_the_child_workspace_session_before_its_first_turn() {
    let (_own_home_guard, _own_home) = own_grok_home();
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let temp = tempfile::TempDir::new().expect("tempdir");
            let meta_dir = temp.path().join("meta");
            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            server.set_response("bound output");
            // Park the child's first turn at the model so its binding is observable mid-turn.
            server.hold_agent_completions();
            let id = uuid::Uuid::now_v7().to_string();
            let mut ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut ctx,
                &server,
                RunShellChildHarnessConfig::new(meta_dir.clone(), InitialAttemptBehavior::Normal),
            );
            ctx.parent_cwd = temp.path().to_path_buf();
            let workspace_ops = ctx.workspace_ops.clone();
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ctx.parent_cmd_tx = Some(parent_cmd_tx);
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let (gateway, _gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ctx], false, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
            let request = auto_wake_test_request(&id);
            let spawned =
                tokio::task::spawn_local(async move { backend.spawn(request, None).await });
            let first_turn_at_model = async {
                while server.request_count() == 0 {
                    tokio::task::yield_now().await;
                }
            };
            tokio::time::timeout(std::time::Duration::from_secs(30), first_turn_at_model)
                .await
                .expect("the child's first turn reaches the model");
            let workspace = workspace_ops
                .workspace_handle()
                .expect("local workspace ops");
            assert!(
                workspace.session(&id).is_some(),
                "the child's toolset is bound before its first turn dispatches"
            );
            server.release_agent_completions();
            let result = within_wake_bound("ordinary spawn", spawned)
                .await
                .expect("spawn task")
                .expect("ordinary spawn");
            assert!(result.success);
            assert!(
                workspace.session(&id).is_none(),
                "teardown releases the child's binding"
            );

            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn unacked_wake_start_and_abort_fail_closed_without_parking_runner() {
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let meta_dir = tempfile::tempdir().expect("meta dir");
            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            server.set_response("completed output");
            let id = uuid::Uuid::now_v7().to_string();
            let mut ordinary_ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut ordinary_ctx,
                &server,
                RunShellChildHarnessConfig::new(
                    meta_dir.path().to_path_buf(),
                    InitialAttemptBehavior::Normal,
                ),
            );
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ordinary_ctx.parent_cmd_tx = Some(parent_cmd_tx.clone());
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let mut wake_ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut wake_ctx,
                &server,
                RunShellChildHarnessConfig::new(
                    meta_dir.path().to_path_buf(),
                    InitialAttemptBehavior::Normal,
                )
                .hold_wake_flush_acks(),
            );
            wake_ctx.parent_cmd_tx = Some(parent_cmd_tx);
            let child_cwd = ordinary_ctx.parent_cwd.to_string_lossy().into_owned();
            let (gateway, mut gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ordinary_ctx, wake_ctx], false, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
            let ordinary = within_wake_bound(
                "ordinary spawn",
                backend.spawn(auto_wake_test_request(&id), None),
            )
            .await
            .expect("ordinary spawn");
            assert!(
                ordinary.success,
                "ordinary spawn failed: {:?}",
                ordinary.error
            );
            let child_info = SessionInfo {
                id: acp::SessionId::new(id.clone()),
                cwd: child_cwd,
            };
            let child_session_dir = crate::session::persistence::session_dir(&child_info);
            let prior_transcript = std::fs::read(child_session_dir.join("chat_history.jsonl"))
                .expect("prior transcript");
            let prior_summary: crate::session::persistence::Summary = serde_json::from_slice(
                &std::fs::read(child_session_dir.join("summary.json")).expect("prior summary"),
            )
            .expect("parse prior summary");
            let prior_meta =
                std::fs::read(meta_dir.path().join("meta.json")).expect("prior metadata");
            while gateway_rx.try_recv().is_ok() {}

            let wake = within_wake_bound(
                "wake send",
                backend.send_active_message(
                    ActiveAgentMessageRequest::try_new(&id, "continue").expect("wake request"),
                ),
            )
            .await;
            assert_eq!(wake, ActiveAgentMessageOutcome::NotActiveOrFinalizing);
            let restored = within_wake_bound(
                "prior snapshot query",
                backend.query(&id, true, Some(5_000)),
            )
            .await
            .expect("restored prior snapshot");
            assert!(matches!(
                restored.status,
                SubagentSnapshotStatus::Completed { ref output, .. }
                    if output == "completed output"
            ));
            assert_eq!(
                std::fs::read(child_session_dir.join("chat_history.jsonl"))
                    .expect("transcript after timeout"),
                prior_transcript
            );
            assert_eq!(
                std::fs::read(meta_dir.path().join("meta.json")).expect("metadata after timeout"),
                prior_meta
            );
            let restored_summary: crate::session::persistence::Summary = serde_json::from_slice(
                &std::fs::read(child_session_dir.join("summary.json"))
                    .expect("summary after timeout"),
            )
            .expect("parse summary after timeout");
            assert_eq!(restored_summary.attempt_id, prior_summary.attempt_id);
            assert_eq!(
                restored_summary.next_trace_turn,
                prior_summary.next_trace_turn
            );
            assert!(
                std::iter::from_fn(|| gateway_rx.try_recv().ok()).all(|message| {
                    !matches!(
                        message,
                        xai_acp_lib::AcpClientMessage::ExtNotification(args)
                            if args.request.params.get().contains("subagent_spawned")
                    )
                }),
                "timed-out wake must not publish a new lifecycle"
            );

            drop(backend);
            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_deferred_start_restores_prior_without_publication() {
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };

    tokio::task::LocalSet::new()
        .run_until(async {
            let meta_dir = tempfile::tempdir().expect("meta dir");
            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            server.set_response("completed output");
            let id = uuid::Uuid::now_v7().to_string();
            let mut ordinary_ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut ordinary_ctx,
                &server,
                RunShellChildHarnessConfig::new(
                    meta_dir.path().to_path_buf(),
                    InitialAttemptBehavior::Normal,
                ),
            );
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ordinary_ctx.parent_cmd_tx = Some(parent_cmd_tx.clone());
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let child_cwd = ordinary_ctx.parent_cwd.to_string_lossy().into_owned();
            let mut wake_ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut wake_ctx,
                &server,
                RunShellChildHarnessConfig::new(
                    meta_dir.path().to_path_buf(),
                    InitialAttemptBehavior::Normal,
                )
                .reject_deferred_start_commit(),
            );
            wake_ctx.parent_cmd_tx = Some(parent_cmd_tx);
            let (gateway, mut gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ordinary_ctx, wake_ctx], false, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
            let ordinary = within_wake_bound(
                "ordinary spawn",
                backend.spawn(auto_wake_test_request(&id), None),
            )
            .await
            .expect("ordinary spawn");
            assert!(
                ordinary.success,
                "ordinary spawn failed: {:?}",
                ordinary.error
            );
            let child_info = SessionInfo {
                id: acp::SessionId::new(id.clone()),
                cwd: child_cwd,
            };
            let child_session_dir = crate::session::persistence::session_dir(&child_info);
            let prior_summary =
                std::fs::read(child_session_dir.join("summary.json")).expect("prior summary");
            let prior_meta =
                std::fs::read(meta_dir.path().join("meta.json")).expect("prior metadata");
            assert!(write_subagent_output(
                meta_dir.path(),
                "prior output sentinel"
            ));
            while gateway_rx.try_recv().is_ok() {}

            assert_eq!(
                within_wake_bound(
                    "wake send",
                    backend.send_active_message(
                        ActiveAgentMessageRequest::try_new(&id, "continue").expect("wake request"),
                    ),
                )
                .await,
                ActiveAgentMessageOutcome::NotActiveOrFinalizing
            );
            let restored = within_wake_bound(
                "restored prior completion",
                backend.query(&id, true, Some(5_000)),
            )
            .await
            .expect("restored prior completion");
            assert!(
                matches!(restored.status, SubagentSnapshotStatus::Completed { .. }),
                "expected restored completion, got {:?}",
                restored.status
            );
            assert_eq!(
                std::fs::read(meta_dir.path().join("meta.json")).expect("restored metadata"),
                prior_meta
            );
            assert_eq!(
                std::fs::read(child_session_dir.join("summary.json")).expect("restored summary"),
                prior_summary
            );
            assert_eq!(
                read_subagent_output(meta_dir.path()).as_deref(),
                Some("prior output sentinel")
            );
            assert!(
                std::iter::from_fn(|| gateway_rx.try_recv().ok()).all(|message| {
                    !matches!(
                        message,
                        xai_acp_lib::AcpClientMessage::ExtNotification(args)
                            if args.request.params.get().contains("subagent_spawned")
                    )
                }),
                "rejected settle must not publish SubagentSpawned"
            );

            drop(backend);
            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn started_wake_with_failed_metadata_write_preserves_prior_durable_artifacts() {
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let meta_dir = tempfile::tempdir().expect("meta dir");
            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            server.set_response("completed output");
            let id = uuid::Uuid::now_v7().to_string();
            let mut ordinary_ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut ordinary_ctx,
                &server,
                RunShellChildHarnessConfig::new(
                    meta_dir.path().to_path_buf(),
                    InitialAttemptBehavior::Normal,
                ),
            );
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ordinary_ctx.parent_cmd_tx = Some(parent_cmd_tx.clone());
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let mut wake_ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut wake_ctx,
                &server,
                RunShellChildHarnessConfig::new(
                    meta_dir.path().to_path_buf(),
                    InitialAttemptBehavior::Normal,
                ),
            );
            wake_ctx.parent_cmd_tx = Some(parent_cmd_tx);
            wake_ctx.fail_start_metadata_write = true;
            let child_cwd = ordinary_ctx.parent_cwd.to_string_lossy().into_owned();
            let (gateway, mut gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ordinary_ctx, wake_ctx], false, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, "setup-parent");
            let ordinary = within_wake_bound(
                "ordinary spawn",
                backend.spawn(auto_wake_test_request(&id), None),
            )
            .await
            .expect("ordinary spawn");
            assert!(
                ordinary.success,
                "ordinary spawn failed: {:?}",
                ordinary.error
            );
            let child_info = SessionInfo {
                id: acp::SessionId::new(id.clone()),
                cwd: child_cwd,
            };
            let child_session_dir = crate::session::persistence::session_dir(&child_info);
            let prior_summary: crate::session::persistence::Summary = serde_json::from_slice(
                &std::fs::read(child_session_dir.join("summary.json")).expect("prior summary"),
            )
            .expect("parse prior summary");
            let prior_meta =
                std::fs::read(meta_dir.path().join("meta.json")).expect("prior metadata");
            assert!(write_subagent_output(
                meta_dir.path(),
                "prior output sentinel"
            ));
            while gateway_rx.try_recv().is_ok() {}

            assert!(matches!(
                within_wake_bound(
                    "wake send",
                    backend.send_active_message(
                        ActiveAgentMessageRequest::try_new(&id, "continue").expect("wake request"),
                    ),
                )
                .await,
                ActiveAgentMessageOutcome::Accepted { .. }
            ));
            let wake = within_wake_bound("wake completion", backend.query(&id, true, Some(5_000)))
                .await
                .expect("wake completion");
            assert!(matches!(
                wake.status,
                SubagentSnapshotStatus::Completed { .. }
            ));

            assert_eq!(
                std::fs::read(meta_dir.path().join("meta.json")).expect("restored metadata"),
                prior_meta,
            );
            assert_eq!(
                read_subagent_output(meta_dir.path()).as_deref(),
                Some("prior output sentinel"),
            );
            let restored_summary: crate::session::persistence::Summary = serde_json::from_slice(
                &std::fs::read(child_session_dir.join("summary.json")).expect("restored summary"),
            )
            .expect("parse restored summary");
            assert_eq!(
                restored_summary.next_trace_turn,
                prior_summary.next_trace_turn.saturating_add(1)
            );
            assert_ne!(restored_summary.attempt_id, prior_summary.attempt_id);
            assert!(
                restored_summary
                    .attempt_id
                    .as_deref()
                    .and_then(xai_message_delivery_core::AttemptId::parse)
                    .is_some()
            );

            drop(backend);
            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();
        })
        .await;
}

/// GitHub issue 308. An L2's child is an L3 under Structured Hierarchical
/// Subagents (spec 0016). The SubagentSpawned update must name the L2 that
/// spawned it as parent_session_id, so `bus subagents` can list it as
/// L3 under that L2. The envelope still goes to the root session, and the
/// root still owns the meta.json.
#[tokio::test(flavor = "current_thread")]
async fn an_l2_child_is_announced_as_l3_with_the_l2_as_parent() {
    let (_own_home_guard, _own_home) = own_grok_home();
    use xai_grok_tools::implementations::grok_build::task::backend::{
        ChannelBackend, SubagentBackend,
    };
    use xai_grok_tools::implementations::grok_build::task::coordinator::{
        CoordinatorConfig, SubagentCoordinator,
    };

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let temp = tempfile::TempDir::new().expect("tempdir");
            let meta_dir = temp.path().join("meta");
            let server = within_wake_bound(
                "mock inference server",
                xai_grok_test_support::MockInferenceServer::start(),
            )
            .await
            .expect("mock server");
            server.set_response("l3 output");
            let id = uuid::Uuid::now_v7().to_string();
            let mut ctx = ctx_with_toggle(HashMap::new());
            configure_completion_harness(
                &mut ctx,
                &server,
                RunShellChildHarnessConfig::new(meta_dir.clone(), InitialAttemptBehavior::Normal),
            );
            ctx.parent_cwd = temp.path().to_path_buf();
            let l1 = ctx.parent_session_id.clone();
            let l2 = "l2-coordinator-session";
            let (parent_cmd_tx, parent_cmd_rx) = mpsc::unbounded_channel();
            ctx.parent_cmd_tx = Some(parent_cmd_tx);
            let usage_ack = spawn_parent_usage_ack(parent_cmd_rx);
            let (gateway, mut gateway_rx) = test_gateway_with_receiver();
            let (command_tx, command_rx) =
                SubagentCoordinator::<RunShellChildTestRunner>::channel();
            let coordinator = tokio::task::spawn_local(
                SubagentCoordinator::from_channel(
                    command_rx,
                    RunShellChildTestRunner::new([ctx], false, gateway),
                    CoordinatorConfig::default(),
                )
                .run(),
            );
            let backend = ChannelBackend::for_coordinator_session(command_tx, l2);
            let mut request = auto_wake_test_request(&id);
            request.description = "L3 example contract tests".into();
            request.runtime_overrides.spawn_depth = Some(2);
            request.runtime_overrides.immediate_parent_session_id = Some(l2.to_owned());
            let result = within_wake_bound("l3 spawn", backend.spawn(request, None))
                .await
                .expect("l3 spawn");
            assert!(result.success, "the L3 test child must finish: {result:?}");

            let spawned: Vec<serde_json::Value> = std::iter::from_fn(|| gateway_rx.try_recv().ok())
                .filter_map(|message| match message {
                    xai_acp_lib::AcpClientMessage::ExtNotification(args) => {
                        serde_json::from_str::<serde_json::Value>(args.request.params.get()).ok()
                    }
                    _ => None,
                })
                .filter(|params| {
                    params
                        .get("update")
                        .and_then(|u| u.get("sessionUpdate"))
                        .and_then(|v| v.as_str())
                        == Some("subagent_spawned")
                })
                .collect();
            assert_eq!(
                spawned.len(),
                1,
                "exactly one subagent_spawned broadcast, got {spawned:?}"
            );
            let params = &spawned[0];
            assert_eq!(
                params
                    .get("update")
                    .and_then(|u| u.get("parent_session_id"))
                    .and_then(|v| v.as_str()),
                Some(l2),
                "an L2's child must be announced with the L2 as its parent, got {params}"
            );
            assert_eq!(
                params.get("sessionId").and_then(|v| v.as_str()),
                Some(l1.as_str()),
                "the notification is still sent on the root session's channel, got {params}"
            );
            let meta: SubagentMeta = serde_json::from_str(
                &std::fs::read_to_string(meta_dir.join("meta.json")).expect("meta"),
            )
            .expect("metadata");
            assert_eq!(
                meta.parent_session_id, l1,
                "the root session still owns the child's meta.json"
            );

            drop(backend);
            within_wake_bound("coordinator", coordinator)
                .await
                .expect("coordinator");
            usage_ack.finish();
        })
        .await;
}
