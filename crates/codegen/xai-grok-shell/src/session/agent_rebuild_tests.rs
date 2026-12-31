use super::*;

use xai_grok_tools::implementations::grok_build::task::backend::SubagentBackend;
use xai_grok_tools::implementations::grok_build::task::coordinator::{
    ChildCompletion, ChildControl, ChildRunOutput, ChildRunRequest, ChildRunner, SendBoxFuture,
    SubagentCoordinator, SubagentProgress,
};
use xai_grok_tools::implementations::grok_build::task::types::{
    AgentMessageSenderResource, SubagentDescribeOutcome, SubagentOwner, SubagentRequest,
    SubagentValidateTypeOutcome,
};
use xai_grok_tools::types::resources::{SubagentReadOnly, SubagentWritePaths};
use xai_grok_tools::types::tool::ToolKind;

struct SenderProbeRunner(tokio::sync::mpsc::UnboundedSender<Option<AgentMessageSender>>);
struct SenderProbeControl;

impl ChildControl for SenderProbeControl {
    type ProgressFuture = std::future::Ready<SubagentProgress>;
    fn progress(&self) -> Self::ProgressFuture {
        std::future::ready(Default::default())
    }
    fn cancel(&self) {}
}

impl ChildRunner for SenderProbeRunner {
    type Control = SenderProbeControl;
    type RootControl =
        xai_grok_tools::implementations::grok_build::task::root_control::NoRootControl;
    type CompletionData = ();
    type RunFuture = SendBoxFuture<ChildRunOutput<()>>;
    type ValidateFuture = SendBoxFuture<SubagentValidateTypeOutcome>;
    type DescribeFuture = SendBoxFuture<SubagentDescribeOutcome>;

    fn run(&self, run: ChildRunRequest<Self::Control>) -> Self::RunFuture {
        let sender = self.0.clone();
        Box::pin(async move {
            sender.send(run.agent_message_sender).unwrap();
            std::future::pending().await
        })
    }
    fn validate_type(&self, _: String, _: String) -> Self::ValidateFuture {
        Box::pin(std::future::pending())
    }
    fn describe_type(&self, _: String, _: Option<String>, _: String) -> Self::DescribeFuture {
        Box::pin(std::future::pending())
    }
    fn supports_wake(&self) -> bool {
        true
    }
    fn supports_agent_message_sender(&self) -> bool {
        true
    }
    fn on_completed(&self, _: ChildCompletion<()>, terminal_published: Box<dyn FnOnce() + Send>) {
        terminal_published();
    }
}

async fn mint_test_sender(owner: SubagentOwner) -> Option<AgentMessageSender> {
    let (coordinator_sender, receiver) = SubagentCoordinator::<SenderProbeRunner>::channel();
    let (sender_tx, mut sender_rx) = tokio::sync::mpsc::unbounded_channel();
    let actor = tokio::spawn(
        SubagentCoordinator::from_channel(
            receiver,
            SenderProbeRunner(sender_tx),
            Default::default(),
        )
        .run(),
    );
    let backend = xai_grok_tools::implementations::grok_build::task::backend::ChannelBackend::from_coordinator(coordinator_sender);
    let id = uuid::Uuid::now_v7().to_string();
    let spawn = tokio::spawn(async move {
        backend
            .spawn(
                SubagentRequest {
                    id,
                    prompt: "work".to_owned(),
                    description: "child".to_owned(),
                    subagent_type: "general-purpose".to_owned(),
                    parent_session_id: "root".to_owned(),
                    parent_prompt_id: None,
                    resume_from: None,
                    cwd: None,
                    runtime_overrides: Default::default(),
                    run_in_background: true,
                    surface_completion: false,
                    await_to_completion: false,
                    fork_context: false,
                    owner,
                    implement_loop_effort: None,
                    cancel_token: tokio_util::sync::CancellationToken::new(),
                    spawn_root: Default::default(),
                    tool_call_id: None,
                    write_paths: None,
                    read_only: None,
                },
                None,
            )
            .await
    });
    let sender = sender_rx.recv().await.unwrap();
    actor.abort();
    spawn.abort();
    sender
}

#[tokio::test(flavor = "current_thread")]
async fn child_rebuild_rejects_coordinator_authority() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (coordinator_sender, _receiver) =
                SubagentCoordinator::<SenderProbeRunner>::channel();
            let mut spec = test_rebuild_spec_default();
            let spec_fields = Arc::get_mut(&mut spec).unwrap();
            spec_fields.prompt_audience = PromptAudience::Subagent;
            spec_fields.subagent_coordinator_sender = Some(coordinator_sender);

            let result = spec
                .build_agent(
                    AgentDefinition::default_grok_build(),
                    xai_grok_agent::DEFAULT_SYSTEM_PROMPT_LABEL,
                )
                .await;
            assert!(matches!(result, Err(AgentBuildError::InvalidConfig(_))));
        })
        .await;
}

async fn child_agent(
    definition: AgentDefinition,
    sender: Option<AgentMessageSender>,
    active_agent_messages_enabled: bool,
) -> Agent {
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut spec = test_rebuild_spec_default();
    let fields = Arc::get_mut(&mut spec).unwrap();
    fields.prompt_audience = PromptAudience::Subagent;
    fields.subagent_depth = 1;
    fields.subagent_event_tx = Some(event_tx);
    fields.agent_message_sender = sender;
    fields.active_agent_messages_enabled = active_agent_messages_enabled;
    spec.build_agent(definition, xai_grok_agent::DEFAULT_SYSTEM_PROMPT_LABEL)
        .await
        .unwrap()
}

async fn advertised_names(agent: &Agent) -> Vec<String> {
    agent
        .tool_definitions()
        .await
        .into_iter()
        .map(|definition| definition.function.name)
        .collect()
}

/// GitHub #236: nested L2 rebuild must advertise native spawn_subagent.
#[tokio::test(flavor = "current_thread")]
async fn l2_rebuild_advertises_native_spawn_subagent() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
            let mut spec = test_rebuild_spec_default();
            let fields = Arc::get_mut(&mut spec).unwrap();
            fields.prompt_audience = PromptAudience::Subagent;
            fields.subagent_depth = 1;
            fields.subagents_enabled = true;
            fields.subagents_max_depth =
                xai_grok_tools::implementations::grok_build::task::MAX_SUBAGENT_DEPTH;
            fields.subagent_event_tx = Some(event_tx);
            let agent = spec
                .build_agent(
                    AgentDefinition::explore(),
                    xai_grok_agent::DEFAULT_SYSTEM_PROMPT_LABEL,
                )
                .await
                .expect("L2 rebuild should build");
            let names = advertised_names(&agent).await;
            assert!(
                names.iter().any(|name| name == "spawn_subagent"),
                "L2 rebuild must inject native spawn_subagent; got {names:?}"
            );
            assert!(
                names
                    .iter()
                    .any(|name| name == "get_command_or_subagent_output"),
                "L2 rebuild spawn_subagent requires get_command_or_subagent_output; got {names:?}"
            );
            assert!(
                names.iter().any(|name| name == "kill_command_or_subagent"),
                "L2 rebuild spawn_subagent requires kill_command_or_subagent; got {names:?}"
            );
            assert_eq!(
                xai_grok_tools::implementations::grok_build::task::MAX_SUBAGENT_DEPTH,
                2,
                "MAX_SUBAGENT_DEPTH stays 2"
            );
        })
        .await;
}

/// GitHub #236: L3 rebuild omits spawn_subagent. Depth stays 2.
#[tokio::test(flavor = "current_thread")]
async fn l3_rebuild_omits_native_spawn_subagent() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
            let mut spec = test_rebuild_spec_default();
            let fields = Arc::get_mut(&mut spec).unwrap();
            fields.prompt_audience = PromptAudience::Subagent;
            fields.subagent_depth = 2;
            fields.subagents_enabled = false;
            fields.subagents_max_depth =
                xai_grok_tools::implementations::grok_build::task::MAX_SUBAGENT_DEPTH;
            fields.subagent_event_tx = Some(event_tx);
            let agent = spec
                .build_agent(
                    AgentDefinition::general_purpose(),
                    xai_grok_agent::DEFAULT_SYSTEM_PROMPT_LABEL,
                )
                .await
                .expect("L3 rebuild should build");
            let names = advertised_names(&agent).await;
            assert!(
                !names.iter().any(|name| name == "spawn_subagent"),
                "an L3 still cannot spawn; got {names:?}"
            );
            assert!(
                names.iter().any(|name| name == "todo_write"),
                "L3 keeps todo_write; got {names:?}"
            );
        })
        .await;
}

async fn assert_no_child_messaging(agent: &Agent) {
    let bridge = agent.tool_bridge();
    assert!(
        bridge
            .read_resource::<AgentMessageSenderResource>()
            .await
            .is_none()
    );
    assert!(
        bridge
            .tool_for_kind(ToolKind::ActiveAgentMessage)
            .await
            .is_none()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn child_rebuild_message_authority_respects_grant_workflow_and_capability_ceiling() {
    use xai_tool_types::SubagentCapabilityMode;

    tokio::task::LocalSet::new()
        .run_until(async {
            let sender = mint_test_sender(SubagentOwner::Task)
                .await
                .expect("non-workflow child sender");
            let mut definition = AgentDefinition::default_grok_build();
            definition.capability_mode = Some(SubagentCapabilityMode::All);
            let agent = child_agent(definition.clone(), Some(sender.clone()), true).await;
            let bridge = agent.tool_bridge();
            assert!(bridge.read_resource::<AgentMessageSenderResource>().await.is_some());
            let backend = bridge
                .read_resource::<
                    xai_grok_tools::implementations::grok_build::task::backend::SubagentBackendResource,
                >()
                .await
                .unwrap();
            assert_eq!(
                backend
                    .backend()
                    .send_active_message(
                        xai_grok_tools::implementations::grok_build::task::types::ActiveAgentMessageRequest::try_new(
                            "child",
                            "follow up",
                        )
                        .unwrap(),
                    )
                    .await,
                xai_grok_tools::implementations::grok_build::task::types::ActiveAgentMessageOutcome::Unsupported,
            );
            assert!(bridge.tool_for_kind(ToolKind::ActiveAgentMessage).await.is_some());

            let ungranted = child_agent(definition.clone(), Some(sender.clone()), false).await;
            assert_no_child_messaging(&ungranted).await;
            let workflow_sender = mint_test_sender(SubagentOwner::workflow("workflow-run")).await;
            assert!(workflow_sender.is_none());
            assert_no_child_messaging(&child_agent(definition.clone(), workflow_sender, true).await)
                .await;
            // The production spawn policy filters the definition; the rebuild must not add messaging back.
            definition.capability_mode = Some(SubagentCapabilityMode::ReadOnly);
            xai_grok_subagent_resolution::apply_child_tool_policy(
                &mut definition,
                Some(SubagentCapabilityMode::ReadOnly),
                true,
            );
            assert_no_child_messaging(&child_agent(definition, Some(sender), true).await).await;
        })
        .await;
}

/// Production nested spawn must copy `request.write_paths` / `request.read_only`
/// through `spawn_session_on_thread` into `AgentRebuildSpec`. Hardcoded `None`
/// empties the child bag.
#[test]
fn production_spawn_threads_write_paths_and_read_only_into_agent_rebuild_spec() {
    let handle_request = include_str!("../agent/subagent/handle_request.rs");
    let spawn_idx = handle_request
        .find("session::spawn_session_on_thread")
        .expect("run_shell_child must call session::spawn_session_on_thread");
    let spawn_tail = &handle_request[spawn_idx..];
    let await_idx = spawn_tail
        .find(".await")
        .expect("spawn_session_on_thread must be awaited");
    let spawn_call = &spawn_tail[..await_idx];
    assert!(
        spawn_call.contains("request.write_paths.clone()")
            || spawn_call.contains("request.write_paths"),
        "production nested spawn must pass request.write_paths into spawn_session_on_thread; dropping it empties the child bag"
    );
    assert!(
        spawn_call.contains("request.read_only"),
        "production nested spawn must pass request.read_only into spawn_session_on_thread; dropping it empties the child bag"
    );

    let spawn = include_str!("acp_session_impl/spawn.rs");
    let spec_idx = spawn
        .find("crate::session::agent_rebuild::AgentRebuildSpec {")
        .expect("spawn_session_actor must construct AgentRebuildSpec");
    let spec_tail = &spawn[spec_idx..];
    let spec_end = spec_tail
        .find("\n    });")
        .expect("AgentRebuildSpec literal must close");
    let spec_body = &spec_tail[..spec_end];
    let copies_write_paths =
        spec_body.contains("write_paths,") || spec_body.contains("write_paths: write_paths");
    let copies_read_only =
        spec_body.contains("read_only,") || spec_body.contains("read_only: read_only");
    assert!(
        copies_write_paths && !spec_body.contains("write_paths: None"),
        "production spawn_session_actor must copy write_paths into AgentRebuildSpec; hardcoded None empties the child bag"
    );
    assert!(
        copies_read_only && !spec_body.contains("read_only: None"),
        "production spawn_session_actor must copy read_only into AgentRebuildSpec; hardcoded None empties the child bag"
    );
}

/// `AgentRebuildSpec` with `write_paths: None` / `read_only: None` must not
/// insert scoped-refuse facts. That is the empty-bag failure mode when
/// production spawn drops the fields.
#[tokio::test(flavor = "current_thread")]
async fn rebuild_spec_none_write_paths_leaves_child_bag_without_subagent_write_paths() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let agent = child_agent(AgentDefinition::default_grok_build(), None, false).await;
            assert!(
                agent
                    .tool_bridge()
                    .read_resource::<SubagentWritePaths>()
                    .await
                    .is_none(),
                "None write_paths must leave the child bag without SubagentWritePaths; an empty bag is a no-op refuse"
            );
            assert!(
                agent
                    .tool_bridge()
                    .read_resource::<SubagentReadOnly>()
                    .await
                    .is_none(),
                "None read_only must leave the child bag without SubagentReadOnly"
            );
        })
        .await;
}
