//! GitHub #367 requirement 2: nested child session bag and grok_build bash.
//!
//! Nested L3 rebuilds a fresh child bag in `AgentRebuildSpec`. These tests
//! thread spawn `write_paths` / `read_only` into that spec and go through
//! nested bash, not the helper math.
//!
//! Production `run_shell_child` must copy those fields through
//! `spawn_session_on_thread` / `spawn_session_actor` into `AgentRebuildSpec`.
//! Hardcoded `None` empties the child bag and turns scoped refuse into a no-op.
//!
//! Tests 2-4 write a repo-root stray file named [`STRAY_UNTRACKED`], never a
//! shell keyword (`then`, `do`, `fi`, `else`, ...). Track A refuses unquoted `>`
//! into those keywords before grok_build bash can apply the write-set check.

use super::agent_rebuild::test_rebuild_spec_default;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use xai_grok_agent::Agent;
use xai_grok_agent::config::AgentDefinition;
use xai_grok_agent::prompt::context::PromptAudience;
use xai_grok_tools::implementations::grok_build::BashTool;
use xai_grok_tools::implementations::grok_build::bash::{BashToolInput, BashToolOutput};
use xai_grok_tools::implementations::grok_build::task::TaskTool;
use xai_grok_tools::implementations::grok_build::task::backend::{
    ChannelBackend, SubagentBackendResource,
};
use xai_grok_tools::implementations::grok_build::task::types::{
    CurrentPromptIdResource, SubagentEvent, SubagentOwner, SubagentRequest, SubagentResult,
    SubagentValidateTypeOutcome,
};
use xai_grok_tools::types::output::ToolOutput;
use xai_grok_tools::types::resources::{Cwd, SubagentReadOnly, SubagentWritePaths};
use xai_grok_tools::types::tool_metadata::test_ctx;
use xai_tool_types::TaskToolInput;

/// Repo-root stray file for tests 2 and 3. Not a shell keyword, so Track A
/// allows `printf ... > stray_untracked.txt` and grok_build bash reaches the
/// write-set / parent-after-child checks.
const STRAY_UNTRACKED: &str = "stray_untracked.txt";

fn isolated_git_repo() -> tempfile::TempDir {
    xai_test_utils::git::ensure_hermetic_git_on_path();
    let dir = tempfile::TempDir::new().expect("temp git repo");
    xai_test_utils::git::init_git_repo(dir.path());
    std::fs::write(dir.path().join("tracked.txt"), "committed\n").expect("tracked file");
    xai_test_utils::git::git_commit_all(dir.path(), "init");
    dir
}

fn allowed_path(repo: &Path) -> PathBuf {
    let allowed = repo.join("src").join("allowed.rs");
    std::fs::create_dir_all(allowed.parent().expect("src dir")).expect("src");
    std::fs::write(&allowed, "fn allowed() {}\n").expect("allowed file");
    allowed
}

fn assigned_spawn_request(id: &str, allowed: &Path, read_only: Option<bool>) -> SubagentRequest {
    SubagentRequest {
        id: id.to_owned(),
        prompt: "work".to_owned(),
        description: "child".to_owned(),
        subagent_type: "general-purpose".to_owned(),
        parent_session_id: "parent-session".to_owned(),
        parent_prompt_id: None,
        resume_from: None,
        cwd: None,
        runtime_overrides: Default::default(),
        run_in_background: true,
        surface_completion: false,
        await_to_completion: false,
        fork_context: false,
        owner: SubagentOwner::Task,
        implement_loop_effort: None,
        cancel_token: tokio_util::sync::CancellationToken::new(),
        spawn_root: Default::default(),
        tool_call_id: None,
        write_paths: Some(vec![allowed.to_string_lossy().into_owned()]),
        read_only,
    }
}

async fn rebuild_child_session(repo: &Path, request: &SubagentRequest) -> Agent {
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut spec = test_rebuild_spec_default();
    let fields = Arc::get_mut(&mut spec).unwrap();
    fields.working_directory = repo.to_path_buf();
    fields.bridge_state_path = repo.join("child_tool_state.json");
    fields.prompt_audience = PromptAudience::Subagent;
    fields.subagent_depth = 1;
    fields.subagent_event_tx = Some(event_tx);
    fields.session_id_str = request.id.clone();
    fields.owner_session_id = Some(request.id.clone());
    fields.write_paths = request.write_paths.clone();
    fields.read_only = request.read_only;
    spec.build_agent(
        AgentDefinition::default_grok_build(),
        xai_grok_agent::DEFAULT_SYSTEM_PROMPT_LABEL,
    )
    .await
    .expect("nested L3 child rebuild should build")
}

async fn rebuild_parent_session(repo: &Path, session_id: &str) -> Agent {
    let (event_tx, _event_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut spec = test_rebuild_spec_default();
    let fields = Arc::get_mut(&mut spec).unwrap();
    fields.working_directory = repo.to_path_buf();
    fields.bridge_state_path = repo.join("parent_tool_state.json");
    fields.prompt_audience = PromptAudience::Primary;
    fields.subagent_depth = 0;
    fields.subagent_event_tx = Some(event_tx);
    fields.session_id_str = session_id.to_string();
    fields.owner_session_id = Some(session_id.to_string());
    spec.build_agent(
        AgentDefinition::default_grok_build(),
        xai_grok_agent::DEFAULT_SYSTEM_PROMPT_LABEL,
    )
    .await
    .expect("parent session rebuild should build")
}

async fn run_nested_bash(
    resources: xai_grok_tools::types::resources::SharedResources,
    command: &str,
) -> Result<String, String> {
    let result = xai_tool_runtime::Tool::run(
        &BashTool,
        test_ctx(resources),
        BashToolInput {
            command: command.to_string(),
            timeout: None,
            description: "write-set probe".to_string(),
            is_background: false,
            block_until_ms: None,
        },
    )
    .await;
    match result {
        Ok(BashToolOutput::Foreground(bash)) => Ok(bash.output_for_prompt),
        Ok(other) => Err(format!("expected foreground bash, got {other:?}")),
        Err(err) => Err(err.to_string()),
    }
}

fn make_backend() -> (
    SubagentBackendResource,
    mpsc::UnboundedReceiver<SubagentEvent>,
) {
    let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<SubagentEvent>();
    let (proxy_tx, proxy_rx) = mpsc::unbounded_channel::<SubagentEvent>();
    let backend = SubagentBackendResource(Arc::new(ChannelBackend::new(raw_tx)));
    tokio::spawn(async move {
        while let Some(event) = raw_rx.recv().await {
            match event {
                SubagentEvent::ValidateType(req) => {
                    let _ = req.respond_to.send(SubagentValidateTypeOutcome::Ok);
                }
                SubagentEvent::Spawn(spawn) => {
                    if proxy_tx.send(SubagentEvent::Spawn(spawn)).is_err() {
                        break;
                    }
                }
                other => {
                    if proxy_tx.send(other).is_err() {
                        break;
                    }
                }
            }
        }
    });
    (backend, proxy_rx)
}

fn drain_spawn_ok(mut rx: mpsc::UnboundedReceiver<SubagentEvent>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if let Some(SubagentEvent::Spawn(boxed)) = rx.recv().await {
            let _ = boxed.respond_with(|boxed| SubagentResult {
                success: true,
                output: std::sync::Arc::from(""),
                subagent_id: boxed.id.clone(),
                child_session_id: boxed.id.clone(),
                ..Default::default()
            });
        }
    })
}

fn task_input_with_write_set(allowed: &Path, task_id: &str) -> TaskToolInput {
    TaskToolInput {
        description: "child write set".into(),
        prompt: "do it".into(),
        subagent_type: "general-purpose".into(),
        subagent_type_specified: false,
        run_in_background: true,
        capability_mode: None,
        isolation: None,
        resume_from: None,
        follow_up: None,
        cwd: None,
        model: None,
        workspace: None,
        task_id: Some(task_id.to_owned()),
        write_paths: vec![allowed.to_string_lossy().into_owned()],
    }
}

/// Production nested spawn must copy `request.write_paths` / `request.read_only`
/// into `AgentRebuildSpec`. Hardcoded `None` empties the child bag.
fn assert_production_nested_spawn_forwards_write_set() {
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

    let actor_idx = spawn
        .find("let actor_fut = spawn_session_actor(")
        .expect("spawn_session_on_thread must call spawn_session_actor");
    let actor_tail = &spawn[actor_idx..];
    let actor_end = actor_tail
        .find("\n                );")
        .expect("spawn_session_actor call must close");
    let actor_call = &actor_tail[..actor_end];
    assert!(
        actor_call.contains("write_paths") && actor_call.contains("read_only"),
        "spawn_session_on_thread must forward write_paths and read_only into spawn_session_actor"
    );
}

/// Nested L3 child bag must receive `SubagentWritePaths` / `SubagentReadOnly`
/// from the spawn request. Fails if production spawn drops the fields or
/// the child bag is empty.
#[tokio::test(flavor = "current_thread")]
async fn nested_child_session_resources_receive_subagent_write_paths() {
    assert_production_nested_spawn_forwards_write_set();
    tokio::task::LocalSet::new()
        .run_until(async {
            let repo = isolated_git_repo();
            let allowed = allowed_path(repo.path());
            let request = assigned_spawn_request("child-write-set", &allowed, Some(true));
            assert_eq!(
                request.write_paths.as_deref(),
                Some([allowed.to_string_lossy().into_owned()].as_slice()),
                "spawn request must carry the assigned write set"
            );
            assert_eq!(request.read_only, Some(true));

            let child = rebuild_child_session(repo.path(), &request).await;
            let write_paths = child
                .tool_bridge()
                .read_resource::<SubagentWritePaths>()
                .await;
            let read_only = child
                .tool_bridge()
                .read_resource::<SubagentReadOnly>()
                .await;
            let assigned = write_paths.unwrap_or_else(|| {
                panic!(
                    "child session Resources must contain SubagentWritePaths matching spawn request.write_paths={:?}; child bag was empty",
                    request.write_paths
                )
            });
            assert_eq!(
                assigned.0,
                vec![allowed.clone()],
                "child SubagentWritePaths must match SubagentRequest.write_paths"
            );
            let flag = read_only.unwrap_or_else(|| {
                panic!(
                    "child session Resources must contain SubagentReadOnly when request.read_only={:?}",
                    request.read_only
                )
            });
            assert!(
                flag.0,
                "child SubagentReadOnly must be true when request.read_only is Some(true)"
            );
        })
        .await;
}

/// Nested grok_build bash on the child session must refuse a stray untracked
/// file at the git root. Fails if production spawn drops the fields or the
/// child bag is empty (empty lookup is a no-op refuse).
#[tokio::test(flavor = "current_thread")]
async fn nested_child_bash_refuses_write_outside_assigned_write_set() {
    assert_production_nested_spawn_forwards_write_set();
    tokio::task::LocalSet::new()
        .run_until(async {
            let repo = isolated_git_repo();
            let allowed = allowed_path(repo.path());
            let request = assigned_spawn_request("child-bash-write-set", &allowed, None);
            assert!(
                request
                    .write_paths
                    .as_ref()
                    .is_some_and(|paths| paths.iter().any(|path| path == &allowed.to_string_lossy())),
                "spawn request must assign the allowed path"
            );

            let child = rebuild_child_session(repo.path(), &request).await;
            child
                .tool_bridge()
                .update_resource(Cwd(repo.path().to_path_buf()))
                .await;
            let resources = child.tool_bridge().shared_resources().await;
            let prompt = run_nested_bash(
                resources,
                &format!("printf '%s\\n' '--- horizon /-- after = else ---' > {STRAY_UNTRACKED}"),
            )
            .await
            .expect("nested grok_build bash must return a foreground result");
            let stray = repo.path().join(STRAY_UNTRACKED);
            assert!(
                stray.is_file(),
                "stray untracked root file must remain on disk: {}",
                stray.display()
            );
            assert!(
                prompt.contains("Subagent shell cannot write outside the assigned write set")
                    && prompt.contains(STRAY_UNTRACKED)
                    && prompt.contains("The files were left on disk."),
                "nested grok_build bash must refuse a write outside the assigned write set; got {prompt:?}"
            );
        })
        .await;
}

/// After the child exits, parent grok_build bash must not stay scoped to that
/// child's write set. TaskTool::run still leaves the facts on the parent bag.
#[tokio::test(flavor = "current_thread")]
async fn parent_session_is_not_constrained_by_finished_child_write_set() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let repo = isolated_git_repo();
            let allowed = allowed_path(repo.path());
            let task_id = format!("parent-after-child-{}", allowed.display());
            let (backend, rx) = make_backend();
            let drain = drain_spawn_ok(rx);

            let parent = rebuild_parent_session(repo.path(), "parent-session").await;
            parent.tool_bridge().update_resource(backend).await;
            parent
                .tool_bridge()
                .update_resource(CurrentPromptIdResource("prompt-123".to_string()))
                .await;
            parent
                .tool_bridge()
                .update_resource(Cwd(repo.path().to_path_buf()))
                .await;

            let spawn = xai_tool_runtime::Tool::run(
                &TaskTool,
                test_ctx(parent.tool_bridge().shared_resources().await),
                task_input_with_write_set(&allowed, &task_id),
            )
            .await
            .expect("parent spawn with write_paths must succeed");
            match spawn {
                ToolOutput::Text(text) => {
                    assert!(
                        text.text.contains("Subagent started in background")
                            || text.text.contains(&task_id),
                        "spawn must return a background notice, got {}",
                        text.text
                    );
                }
                other => panic!("expected text output, got {other:?}"),
            }
            let _ = tokio::time::timeout(Duration::from_millis(500), drain).await;
            xai_grok_tools::implementations::editor_infra::per_path_write_lock::release_holder(
                &task_id,
            );

            let prompt = run_nested_bash(
                parent.tool_bridge().shared_resources().await,
                &format!("printf '%s\\n' '--- horizon /-- after = else ---' > {STRAY_UNTRACKED}"),
            )
            .await
            .expect("parent grok_build bash must return a foreground result");
            let stray = repo.path().join(STRAY_UNTRACKED);
            assert!(
                stray.is_file(),
                "parent write outside the finished child's set must leave the file: {}",
                stray.display()
            );
            assert!(
                !prompt.contains("Subagent shell cannot write outside the assigned write set"),
                "parent session must not stay constrained by a finished child's write set; got {prompt:?}"
            );
        })
        .await;
}

/// Read-only nested child grok_build bash must refuse a worktree modification.
/// Does not delete the stray file. Fails if the child bag is empty.
#[tokio::test(flavor = "current_thread")]
async fn nested_child_read_only_cannot_modify_worktree() {
    assert_production_nested_spawn_forwards_write_set();
    tokio::task::LocalSet::new()
        .run_until(async {
            let repo = isolated_git_repo();
            let allowed = allowed_path(repo.path());
            let request = assigned_spawn_request("child-read-only", &allowed, Some(true));
            assert_eq!(
                request.read_only,
                Some(true),
                "spawn request must mark the nested child read-only"
            );

            let child = rebuild_child_session(repo.path(), &request).await;
            let flag = child
                .tool_bridge()
                .read_resource::<SubagentReadOnly>()
                .await
                .expect(
                    "read-only nested child bag must contain SubagentReadOnly; child bag was empty",
                );
            assert!(
                flag.0,
                "child SubagentReadOnly must be true when request.read_only is Some(true)"
            );

            child
                .tool_bridge()
                .update_resource(Cwd(repo.path().to_path_buf()))
                .await;
            let resources = child.tool_bridge().shared_resources().await;
            let prompt = run_nested_bash(
                resources,
                &format!("printf '%s\\n' '--- horizon /-- after = else ---' > {STRAY_UNTRACKED}"),
            )
            .await
            .expect("nested grok_build bash must return a foreground result");
            let stray = repo.path().join(STRAY_UNTRACKED);
            assert!(
                stray.is_file(),
                "read-only nested child must leave the worktree file on disk: {}",
                stray.display()
            );
            let lowered = prompt.to_ascii_lowercase();
            assert!(
                prompt.contains("Read-only subagent shell cannot modify the git worktree")
                    && prompt.contains(STRAY_UNTRACKED)
                    && prompt.contains("The files were left on disk.")
                    && (lowered.contains("read-only") || lowered.contains("read only")),
                "read-only nested grok_build bash must refuse a worktree modification; got {prompt:?}"
            );
        })
        .await;
}
