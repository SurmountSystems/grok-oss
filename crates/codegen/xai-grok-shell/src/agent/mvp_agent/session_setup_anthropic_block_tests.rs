//! Live resume / `new_session` apply path: Anthropic/Claude must not keep xAI spawn defaults.
//!
//! Helper-only `fallback_model_entry_for_apply` is not this file. These tests call
//! `restore_persisted_model` and `prompt` so a swallowed `model_switch::apply` error fails.

use super::*;
use crate::agent::config::{EndpointsConfig, ModelEntry};
use crate::session::persistence::Summary;
use std::sync::{Arc, OnceLock};
use xai_acp_lib::{AcpAgent, AcpAgentGatewaySender as GatewaySender};
use xai_grok_login::{AuthManager, GrokComConfig};
use xai_grok_sampling_types::ANTHROPIC_BLOCKED_REASON;

fn assert_explicit_block_text(text: &str) {
    assert_eq!(text, ANTHROPIC_BLOCKED_REASON);
    assert!(
        text.contains("Anthropic") && text.contains("Claude"),
        "error must name Anthropic and Claude, got {text}"
    );
    assert!(
        text.to_ascii_lowercase().contains("permanently blocked"),
        "error must say permanently blocked, got {text}"
    );
    assert!(
        !text.contains("sk-") && !text.contains("api_key"),
        "error must not leak secrets, got {text}"
    );
}

fn build_minimal_agent_for_tests() -> MvpAgent {
    let temp_dir = tempfile::tempdir().unwrap();
    let auth_manager =
        std::sync::Arc::new(AuthManager::new(temp_dir.path(), GrokComConfig::default()));
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let gateway = GatewaySender::new(tx);
    let cfg = crate::agent::config::Config::default();
    MvpAgent::new(gateway, &cfg, auth_manager, None, None).expect("valid test config")
}

fn make_test_handle(model: &str) -> crate::session::SessionHandle {
    let (cmd_tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (persistence_tx, _persistence_rx) = tokio::sync::mpsc::unbounded_channel();
    let (hunk_event_tx, _hunk_event_rx) = tokio::sync::mpsc::unbounded_channel();
    let hunk_cancel = tokio_util::sync::CancellationToken::new();
    let hunk_tracker_handle = xai_hunk_tracker::HunkTrackerActor::spawn(
        "test".to_string(),
        std::path::PathBuf::from("/tmp"),
        hunk_event_tx,
        xai_hunk_tracker::TrackingMode::AllDirty,
        hunk_cancel,
    );
    crate::session::SessionHandle {
        context_window_selection: Default::default(),
        cmd_tx,
        persistence_tx,
        registry_write_order: Default::default(),
        current_prompt_id: std::sync::Arc::new(std::sync::Mutex::new(None)),
        pending_interactions: std::sync::Arc::new(std::sync::Mutex::new(
            std::collections::HashMap::new(),
        )),
        active_work: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        info: crate::session::info::Info {
            id: acp::SessionId::new("test"),
            cwd: "/tmp".to_string(),
        },
        max_turns: None,
        resolved_tool_overrides: std::sync::Arc::new(arc_swap::ArcSwapOption::empty()),
        spawn_snapshot: crate::session::SpawnSnapshot {
            applied_tool_overrides: None,
            memory_mode: None,
        },
        hunk_tracker_handle,
        chat_state_handle: xai_chat_state::ChatStateHandle::noop(),
        signals_handle: crate::session::signals::SessionSignalsHandle::new(),
        gateway_enabled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        emit_local_background_tasks: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        client_caps: crate::session::notifications::SessionClientCaps::new(false, true),
        mcp_servers: Default::default(),
        initial_client_mcp_servers: Default::default(),
        display_cwd: None,
        feedback_manager: std::sync::Arc::new(
            crate::session::feedback_manager::FeedbackManager::local_only("test"),
        ),
        upload_queue: Arc::new(OnceLock::new()),
        upload_failures_since_success: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        tool_context: crate::tools::ToolContext::new_local_context(
            xai_grok_paths::AbsPathBuf::new(std::path::PathBuf::from("/tmp")).unwrap(),
            std::sync::Arc::new(xai_grok_workspace::file_system::LocalFs::new(
                std::path::PathBuf::from("/tmp"),
            )),
            std::sync::Arc::new(crate::terminal::LocalTerminalRunner),
        ),
        model_id: acp::SessionModeId::new(model),
        scheduler_background_loops: true,
        reasoning_effort: None,
        yolo_mode: false,
        origin_client: Some(crate::http::OriginClientInfo {
            product: "grok-tui".to_string(),
            version: None,
        }),
        code_nav_enabled: false,
        ask_user_question_enabled: true,
        non_interactive: false,
        plan_mode: std::sync::Arc::new(parking_lot::Mutex::new(
            crate::session::plan_mode::PlanModeTracker::new(std::path::PathBuf::from("/tmp")),
        )),
        force_compact: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        permission_handle: xai_grok_workspace::permission::PermissionHandle::allow_all(),
        attribution_callback: None,
        agent_name: "grok-build".to_string(),
        managed_mcp_proxy_base_url: String::new(),
        session_default_agent_profile: None,
        allowed_subagent_types: None,
        hook_registry: None,
        workspace_ops: xai_grok_workspace::WorkspaceOps::for_test(),
        terminal_backend: None,
        tools_notification_handle: None,
        scheduler_handle: None,
        sampler_handle: xai_grok_sampler::SamplerHandle::noop(),
        parent_session_id: None,
    }
}

fn claude_catalog_entry(model: &str) -> ModelEntry {
    let mut entry = ModelEntry::fallback(model, &EndpointsConfig::default());
    entry.info.model = model.to_string();
    entry.info.user_selectable = true;
    entry
}

async fn restore_then_prompt(
    persisted: &str,
    catalog_key: Option<(&str, ModelEntry)>,
) -> (
    Option<String>,
    Result<acp::PromptResponse, agent_client_protocol::Error>,
) {
    let agent = build_minimal_agent_for_tests();
    agent.models_manager.insert_test_entry(
        "grok-4.7",
        ModelEntry::fallback("grok-4.7", &EndpointsConfig::default()),
    );
    if let Some((key, entry)) = catalog_key {
        agent.models_manager.insert_test_entry(key, entry);
    }
    agent.models_manager.settle_first_catalog_for_tests(true);
    let sid = acp::SessionId::new(format!("resume-claude-{persisted}"));
    let mut handle = make_test_handle("grok-4.7");
    handle.info.id = sid.clone();
    agent.insert_resident(&sid, handle);
    let info = crate::session::info::Info {
        id: sid.clone(),
        cwd: "/tmp".to_string(),
    };
    let summary = Summary::new(&info, acp::SessionModeId::new(persisted)).unwrap();
    agent.restore_persisted_model(&sid, &summary, None).await;
    let latched = agent
        .session_registry
        .unavailable_model(&sid)
        .map(|m| m.0.to_string());
    let prompt = agent
        .prompt(acp::PromptRequest::new(
            sid,
            vec![acp::ContentBlock::from("hi")],
        ))
        .await;
    (latched, prompt)
}

/// Named contract: a resumed Claude session cannot send a turn.
/// Fails if `restore_persisted_model` swallows `model_switch::apply` and keeps xAI spawn defaults.
#[tokio::test(flavor = "current_thread")]
async fn resumed_session_claude_model_cannot_send_a_turn() {
    let (latched, prompt) = restore_then_prompt(
        "inherits",
        Some(("inherits", claude_catalog_entry("claude-sonnet"))),
    )
    .await;
    assert_eq!(
        latched.as_deref(),
        Some("inherits"),
        "restore must latch the persisted Claude catalog row, not keep grok spawn defaults"
    );
    let err = prompt.expect_err(
        "a resumed Claude catalog row must not send a turn and must not continue on xAI",
    );
    assert_explicit_block_text(&err.message);

    let (latched, prompt) = restore_then_prompt("claude-opus-4", None).await;
    assert_eq!(
        latched.as_deref(),
        Some("claude-opus-4"),
        "restore must latch a persisted Claude slug instead of auto-switching to grok-4.7"
    );
    let err = prompt.expect_err(
        "a resumed Claude slug must not send a turn and must not silently keep xAI spawn defaults",
    );
    assert_explicit_block_text(&err.message);
}

#[test]
fn anthropic_blocked_apply_error_does_not_keep_spawn_defaults() {
    let blocked = crate::agent::config::anthropic_blocked_to_acp(
        xai_grok_sampling_types::AnthropicBlockedError {
            reason: ANTHROPIC_BLOCKED_REASON.to_owned(),
        },
    );
    let err = surface_anthropic_blocked_apply(blocked)
        .expect_err("Anthropic-blocked apply must surface, not keep spawn defaults");
    assert_explicit_block_text(&err.message);

    surface_anthropic_blocked_apply(acp::Error::invalid_params().data("unknown session id"))
        .expect("non-Anthropic apply errors may still keep spawn defaults");
}

#[tokio::test]
async fn new_session_claude_custom_model_does_not_keep_spawn_defaults() {
    let agent = build_minimal_agent_for_tests();
    let init = acp::InitializeRequest::new(agent_client_protocol::schema::ProtocolVersion::V1);
    agent.initialize_request.set(init).unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let meta = serde_json::json!({ "modelId": "claude-opus-4" })
        .as_object()
        .cloned();
    let err = agent
        .new_session_inner(acp::NewSessionRequest::new(cwd.path().to_path_buf()).meta(meta))
        .await
        .expect_err("session/new must not keep grok spawn defaults for a Claude modelId");
    assert_explicit_block_text(&err.message);
}
