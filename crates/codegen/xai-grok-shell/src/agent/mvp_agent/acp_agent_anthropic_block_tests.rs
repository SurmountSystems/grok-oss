//! Live prompt restore path: a latched Claude model must not continue on xAI.

use super::*;
use crate::agent::config::{EndpointsConfig, ModelEntry};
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

/// Prompt restore of a latched Claude catalog row must not continue with the session's grok model.
#[tokio::test(flavor = "current_thread")]
async fn resumed_session_claude_model_cannot_send_a_turn() {
    let agent = build_minimal_agent_for_tests();
    let mut claude = ModelEntry::fallback("claude-sonnet", &EndpointsConfig::default());
    claude.info.model = "claude-sonnet".to_string();
    claude.info.user_selectable = true;
    agent.models_manager.insert_test_entry("inherits", claude);
    agent.models_manager.insert_test_entry(
        "grok-4.7",
        ModelEntry::fallback("grok-4.7", &EndpointsConfig::default()),
    );
    agent.models_manager.settle_first_catalog_for_tests(true);
    let sid = acp::SessionId::new("prompt-restore-claude");
    let mut handle = make_test_handle("grok-4.7");
    handle.info.id = sid.clone();
    agent.insert_resident(&sid, handle);
    agent
        .session_registry
        .set_unavailable_model(&sid, acp::SessionModeId::new("inherits"));
    let err = agent
        .prompt(acp::PromptRequest::new(
            sid,
            vec![acp::ContentBlock::from("hi")],
        ))
        .await
        .expect_err(
            "prompt restore of a latched Claude catalog row must not continue with grok spawn defaults",
        );
    assert_explicit_block_text(&err.message);
}
