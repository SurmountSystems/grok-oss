//! #126: /goal clear runs immediately while another turn is active.

use super::super::support::*;
use super::super::*;
use crate::session::persistence::PersistenceMsg;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{mpsc, oneshot};

struct Fixture {
    actor: Arc<SessionActor>,
    cmd_tx: mpsc::UnboundedSender<crate::session::SessionCommand>,
    loop_task: tokio::task::JoinHandle<()>,
    deleted: Arc<AtomicUsize>,
    _tmp: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.loop_task.abort();
    }
}

impl Fixture {
    async fn new(running: bool) -> Self {
        let tmp = tempfile::TempDir::new().expect("tempdir");
        let (gateway_tx, mut gateway_rx) =
            mpsc::unbounded_channel::<xai_acp_lib::AcpClientMessage>();
        tokio::task::spawn_local(async move {
            while let Some(message) = gateway_rx.recv().await {
                if let xai_acp_lib::AcpClientMessage::SessionNotification(args) = message {
                    let _ = args.response_tx.send(Ok(()));
                }
            }
        });
        let (persistence_tx, mut persistence_rx) = mpsc::unbounded_channel::<PersistenceMsg>();
        let deleted = Arc::new(AtomicUsize::new(0));
        let deleted_task = Arc::clone(&deleted);
        tokio::task::spawn_local(async move {
            while let Some(msg) = persistence_rx.recv().await {
                match msg {
                    PersistenceMsg::DeleteGoalModeState { respond_to } => {
                        deleted_task.fetch_add(1, Ordering::SeqCst);
                        let _ = respond_to.send(Ok(()));
                    }
                    PersistenceMsg::FlushAndAck { respond_to } => {
                        let _ = respond_to.send(Ok(()));
                    }
                    _ => {}
                }
            }
        });
        let (mut actor, event_rx) =
            create_test_actor_ex(0, 256_000, 85, gateway_tx, persistence_tx).await;
        actor.events = crate::session::events::EventTracker::new(tmp.path());
        actor.goal_enabled = true;
        set_goal_harness_for_tests(&actor);
        actor.goal_planner_enabled = false;
        actor.goal_tracker = Arc::new(parking_lot::Mutex::new(
            crate::session::goal_tracker::GoalTracker::new(tmp.path().to_path_buf()),
        ));
        actor.setup_goal("ship the parser", None).await;
        // Make /goal available to the normal slash resolver without registering goal tools.
        actor.background_workflows_enabled = true;
        assert_eq!(
            actor.goal_plan.lock().primary_goal(),
            Some("ship the parser")
        );
        assert!(actor.goal_tracker.lock().snapshot().is_some());
        let actor = Arc::new(actor);
        if running {
            let epoch = actor.turn_report.start_next_turn();
            let handle = tokio::task::spawn_local(std::future::pending::<()>()).abort_handle();
            let mut state = actor.state.lock().await;
            state
                .pending_inputs
                .push_back(user_item("running-turn", "owner"));
            state
                .pending_inputs
                .push_back(user_item("later-prompt", "owner"));
            state.running_task = Some(AgentTask::new_at_epoch("running-turn", epoch, handle));
            state.front_message_committed = false;
        }
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (_chat_tx, chat_rx) = mpsc::unbounded_channel();
        // Keep the chat-state sender alive for the lifetime of the loop.
        tokio::task::spawn_local(async move {
            let _chat_tx = _chat_tx;
            std::future::pending::<()>().await;
        });
        let loop_task = tokio::task::spawn_local(super::super::run_session(
            Arc::clone(&actor),
            cmd_rx,
            chat_rx,
            event_rx,
            None,
            Arc::new(parking_lot::Mutex::new(
                xai_grok_workspace::file_system::CodebaseIndexManager::new(),
            )),
            tmp.path().to_path_buf(),
            crate::session::fs_watch::FsWatchCapabilities::none(),
        ));
        Self {
            actor,
            cmd_tx,
            loop_task,
            deleted,
            _tmp: tmp,
        }
    }

    fn send(
        &self,
        prompt_id: &str,
        text: &str,
    ) -> oneshot::Receiver<crate::session::commands::PromptTurnResult> {
        let (respond_to, rx) = oneshot::channel();
        self.cmd_tx
            .send(crate::session::SessionCommand::Prompt {
                prompt_id: prompt_id.to_string(),
                prompt_blocks: vec![acp::ContentBlock::Text(acp::TextContent::new(text))],
                prompt_mode: crate::session::plan_mode::PromptMode::default(),
                artifact_upload_ctx: None,
                client_identifier: None,
                screen_mode: None,
                verbatim: false,
                traceparent: None,
                json_schema: None,
                send_now: false,
                unstick_retry: false,
                admission: None,
                tool_overrides_update: None,
                respond_to,
                prompt_admitted: None,
                persist_ack: None,
                parsed_prompt_tx: None,
                soft_plan_identity: None,
            })
            .expect("session loop is running");
        rx
    }

    /// The session loop handles commands in order, so this returns only after
    /// every earlier command has been handled.
    async fn barrier(&self) {
        let (respond_to, rx) = oneshot::channel();
        self.cmd_tx
            .send(crate::session::SessionCommand::GetToolOverrides { respond_to })
            .expect("session loop is running");
        tokio::time::timeout(std::time::Duration::from_secs(10), rx)
            .await
            .expect("session loop responds")
            .expect("session loop is alive");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn mid_turn_goal_clear_executes_immediately_without_queueing() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let f = Fixture::new(true).await;
            let mut rx = f.send("mid-turn-goal-clear-test", "/goal clear");
            f.barrier().await;

            let state = f.actor.state.lock().await;
            let queued: Vec<String> = state
                .pending_inputs
                .iter()
                .map(|item| item.prompt_id.clone())
                .collect();
            assert!(
                f.actor.goal_tracker.lock().snapshot().is_none(),
                "/goal clear must clear the goal while the turn is still running; queued inputs: {queued:?}"
            );
            assert!(f.actor.goal_plan.lock().primary_goal().is_none());
            assert_eq!(f.deleted.load(Ordering::SeqCst), 1);
            assert_eq!(
                queued,
                vec!["running-turn".to_string(), "later-prompt".to_string()],
                "/goal clear must not enter the queue or change other prompts"
            );
            let running = state
                .running_task
                .as_ref()
                .expect("the running turn must continue");
            assert_eq!(running.prompt_id, "running-turn");
            assert!(!running.handle.is_finished());
            assert!(
                !state.front_message_committed,
                "clearing the goal must not change the running turn's commit state"
            );
            drop(state);
            let response = tokio::time::timeout(std::time::Duration::from_secs(3), &mut rx)
                .await
                .expect("/goal clear must respond before the running turn ends")
                .expect("/goal clear response sender");
            assert!(response.is_ok(), "unexpected response: {response:?}");
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mid_turn_goal_clear_idle_session_still_clears() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let f = Fixture::new(false).await;
            let rx = f.send("idle-goal-clear", "/goal clear");
            let response = tokio::time::timeout(std::time::Duration::from_secs(10), rx)
                .await
                .expect("idle /goal clear responds")
                .expect("idle /goal clear response sender");
            assert!(response.is_ok(), "unexpected response: {response:?}");
            assert!(f.actor.goal_tracker.lock().snapshot().is_none());
            assert!(f.actor.goal_plan.lock().primary_goal().is_none());
            assert_eq!(f.deleted.load(Ordering::SeqCst), 1);
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn mid_turn_goal_clear_leaves_other_prompts_queued() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let f = Fixture::new(true).await;
            let _status = f.send("status-prompt", "/goal status");
            let _ordinary = f.send("ordinary-prompt", "please run /goal clear later");
            f.barrier().await;

            let state = f.actor.state.lock().await;
            let queued: Vec<&str> = state
                .pending_inputs
                .iter()
                .map(|item| item.prompt_id.as_str())
                .collect();
            assert_eq!(
                queued,
                vec![
                    "running-turn",
                    "later-prompt",
                    "status-prompt",
                    "ordinary-prompt"
                ]
            );
            assert!(f.actor.goal_tracker.lock().snapshot().is_some());
            assert_eq!(f.deleted.load(Ordering::SeqCst), 0);
        })
        .await;
}
