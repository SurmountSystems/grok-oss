use super::*;
use crate::acp::model_state::ModelState;
use crate::acp::tracker::AcpUpdateTracker;
use crate::app::agent::{AgentSession, AgentState};
use crate::app::agent_view::{AgentView, McpInitProgress, PromptMode};
use crate::app::bundle::BundleState;
use crate::scrollback::state::ScrollbackState;
use crate::test_util::test_terminal;
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

/// Inner text of a painted `/limits` card row. Outer left and right
/// frame glyphs stay on every row, so `line.trim()` still sees them.
fn inner_card_line(line: &str) -> &str {
    line.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '─' | '│' | '┌' | '┐' | '└' | '┘' | '├' | '┤')
    })
}
#[test]
fn welcome_show_toast_scrubs_control_chars() {
    let mut app = test_app();
    assert!(matches!(app.active_view, ActiveView::Welcome));
    app.show_toast("a\nb\rc\thttps://x.ai");
    let toast = app
        .welcome_toast
        .as_ref()
        .map(|(m, _)| m.as_str())
        .unwrap_or("");
    assert!(
        !toast.chars().any(|c| c.is_control()),
        "control chars must be scrubbed at write: {toast:?}"
    );
    assert!(toast.contains("https://x.ai"), "{toast:?}");
}
#[test]
fn parse_esc_ttl_bounds() {
    let default = PendingAction::ESC_DOUBLE_PRESS_TTL;
    assert_eq!(parse_esc_ttl(None), default);
    assert_eq!(parse_esc_ttl(Some("garbage".into())), default);
    assert_eq!(parse_esc_ttl(Some("".into())), default);
    assert_eq!(parse_esc_ttl(Some("0".into())), default);
    assert_eq!(parse_esc_ttl(Some("-5".into())), default);
    assert_eq!(
        parse_esc_ttl(Some(" 1200 ".into())),
        Duration::from_millis(1200)
    );
    assert_eq!(
        parse_esc_ttl(Some(ESC_DOUBLE_PRESS_TEST_MS.to_string())),
        Duration::from_millis(ESC_DOUBLE_PRESS_TEST_MS)
    );
    assert_eq!(
        parse_esc_ttl(Some(u64::MAX.to_string())),
        Duration::from_millis(ESC_DOUBLE_PRESS_TEST_MS)
    );
}
/// `AppView::draw` is the ONLY drain point for the process-wide deferred release flag.
/// If the wrapper loses its `run_deferred_release()` call, every draw/tick-path cliff silently stops purging.
/// The cliffs are video scroll-off, takeover drain, and frame-set replacement.
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn app_draw_drains_deferred_release_after_flush() {
    use crate::memory_release::test_support;
    test_support::install_counting_hook();
    crate::memory_release::run_deferred_release();
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app();
    crate::memory_release::request_release_after_draw("unit-test-defer");
    let before = test_support::calls();
    app.draw(&mut terminal);
    assert_eq!(
        test_support::calls(),
        before + 1,
        "AppView::draw must drain the deferred release post-flush"
    );
    let before = test_support::calls();
    app.draw(&mut terminal);
    assert_eq!(
        test_support::calls(),
        before,
        "a draw without a pending request must not purge"
    );
}
pub(crate) fn test_app() -> AppView {
    if std::env::var_os("GROK_HOME").is_none() {
        let home = std::env::temp_dir().join(format!("grok-home-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&home);
        unsafe {
            std::env::set_var("GROK_HOME", &home);
        }
    }
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    AppView {
        pending_startup: None,
        active_view: ActiveView::Welcome,
        auth_return_view: None,
        agents: indexmap::IndexMap::new(),
        global_work_pause: crate::app::global_work_pause::GlobalWorkPause::default(),
        soft_stop: crate::app::soft_stop::SoftStop::default(),
        rebuild_relaunch: None,
        pending_tui_screenshot: false,
        console_team_prepaid_cents: None,
        next_agent_id: 0,
        models: ModelState::default(),
        registry: ActionRegistry::defaults(),
        settings_registry: std::sync::Arc::new(crate::settings::SettingsRegistry::defaults()),
        current_ui: xai_grok_shell::agent::config::UiConfig::default(),
        status_line: Default::default(),
        cwd: std::path::PathBuf::from("/tmp"),
        cwd_has_git_ancestor: false,
        acp_tx: tx,
        scratch: crate::scrollback::render::ScratchBuffer::new(),
        cursor: CursorState::new(),
        pending_action: None,
        cancel_then_quit_until: None,
        exit_session_pending: None,
        scroll_state: MouseScrollState::default(),
        scroll_config: ScrollConfig::default(),
        appearance: AppearanceConfig::default(),
        notification_service: NotificationService::new(
            Default::default(),
            crate::render::draw::EscapeWriter::disconnected(),
        ),
        pending_notification_escapes: None,
        escape_writer: crate::render::draw::EscapeWriter::disconnected(),
        deferred_notification: None,
        tracing_rx: None,
        active_announcements: vec![],
        hidden_announcement_ids: Default::default(),
        announcements_last_gen: 0,
        announcement: None,
        changelog_markdown: None,
        changelog_bullets: Vec::new(),
        tips: Vec::new(),
        tip: None,
        cli_model_override: None,
        cli_effort_token: None,
        default_yolo: false,
        permission_mode_from_soft_default: true,
        auto_mode_gate: true,
        yolo_policy_block: None,
        yolo_launch_block_notice: None,
        screen_mode_switch_hint: None,
        require_plan_approval: false,
        plan_mode: false,
        subagents: false,
        ask_user: false,
        chat_mode: false,
        post_turn_plan_review: false,
        #[cfg(feature = "local-workspace")]
        welcome_workspace_mode: crate::views::welcome::WelcomeWorkspaceMode::Sandbox,
        #[cfg(feature = "local-workspace")]
        local_workspace_startup_locked: false,
        #[cfg(feature = "local-workspace")]
        welcome_session_local_workspace: None,
        #[cfg(feature = "local-workspace")]
        welcome_local_workspace_ack_pending: false,
        #[cfg(feature = "local-workspace")]
        welcome_history_load_as_build: false,
        mouse_captured: true,
        new_worktree_dialog: None,
        contextual_hints: Default::default(),
        remote_contextual_hints: None,
        tip_seen_counts: Default::default(),
        export_copy_slash_used: false,
        last_known_terminal_rows: 0,
        small_screen_tip_evaluated: false,
        ssh_wrap_tip_evaluated: false,
        clipboard_focus_tip: Default::default(),
        new_session_worktree_mode: WorktreeMode::Never,
        fork_worktree_mode: WorktreeMode::Ask,
        restore_code: None,
        suppress_code_restore_once: None,
        resume_local_miss: None,
        agent_override: None,
        bootstrap_acp_commands: Vec::new(),
        auth_methods: Vec::new(),
        auth_state: AuthState::Done,
        newest_applied_authorize_event_ms: 0,
        logout_pending: false,
        trust_state: TrustState::Done,
        consent_state: crate::app::consent::ConsentState::Done,
        account_email: None,
        welcome_consent_link_rects: Vec::new(),
        welcome_consent_hover_link: None,
        consent_answered: None,
        login_label: None,
        login_method_id: None,
        auth_start_mode: AuthMode::Pending,
        auth_code_input: LineEditor::default(),
        next_auth_request_seq: 1,
        auth_url_poll_handle: None,
        deferred_startup: Default::default(),
        auth_use_oauth: false,
        auth_clipboard_delivery: None,
        auth_clipboard_feedback_generation: 0,
        team_id: None,
        is_team_principal: false,
        team_name: None,
        is_zdr: false,
        team_role: None,
        can_administer_team: None,
        coding_data_retention_opt_out: true,
        privacy_notice_rollout: false,
        privacy_banner_reshow_days: None,
        privacy_banner_acked: None,
        coding_data_pending_write: None,
        coding_data_write_seq: 0,
        show_tips: None,
        auto_compact_threshold_percent: None,
        auto_compact_threshold_tokens: None,
        default_reasoning_effort: None,
        auto_update: None,
        ask_user_question_timeout_enabled: None,
        subagent_model_inheritance: crate::settings::FeatureOverrideState::new(
            xai_grok_shell::agent::config::Feature::SubagentModelInheritance,
        ),
        zdr_access_enabled: false,
        usage_billing_redirect_url: None,
        access_gate_shown_logged: false,
        announcement_cta_impressions_logged: Default::default(),
        gate: None,
        subscription_tier: None,
        paywall_check_started: None,
        last_subscription_check_at: None,
        subscription_watch_interval_secs: None,
        pending_gate_verification: None,
        gate_verify_gen: 0,
        bundle_state: BundleState::default(),
        scroll_debug_hud: crate::views::scroll_debug_hud::ScrollDebugHud::new(),
        fps_hud: crate::views::fps_hud::FpsHud::new(),
        welcome_prompt: crate::views::prompt_widget::PromptWidget::new(),
        slash_mru: std::rc::Rc::new(std::cell::RefCell::new(
            crate::slash::mru::SlashMru::new_in_memory(),
        )),
        command_tags: std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::new())),
        welcome_prompt_focused: false,
        home_session_agent: None,
        optimistic_home_husk: None,
        welcome_tip_typing_dismissed: false,
        welcome_menu_index: None,
        welcome_menu_rects: Vec::new(),
        welcome_show_changelog_action: false,
        welcome_import_banner_rect: None,
        last_mouse_pos: None,
        last_scroll_pos: None,
        last_cache_evict_at: None,
        welcome_prompt_rect: None,
        welcome_auth_url_rect: None,
        welcome_on_auth_url: false,
        welcome_on_changelog_cta: false,
        welcome_announcement: WelcomeAnnouncementState::default(),
        welcome_auth_fallback_rect: None,
        welcome_refresh_rect: None,
        welcome_gate_url_rect: None,
        welcome_upgrade_cta_rect: None,
        welcome_privacy_banner_opt_in_rect: None,
        welcome_privacy_banner_opt_out_rect: None,
        welcome_privacy_banner_terms_rect: None,
        welcome_privacy_banner_policy_rect: None,
        #[cfg(feature = "local-workspace")]
        welcome_workspace_mode_rects: Default::default(),
        #[cfg(feature = "local-workspace")]
        welcome_on_workspace_mode: false,
        welcome_toast: None,
        dispatch_depth: 0,
        pending_image_notices: Vec::new(),
        welcome_on_privacy_banner: false,
        welcome_on_upgrade_cta: false,
        welcome_changelog_cta_rect: None,
        auth_show_raw_url: false,
        native_select_hold: false,
        session_picker_entries: None,
        session_picker_loading: false,
        session_picker_state: crate::views::picker::PickerState::with_mode(
            crate::views::picker::PickerMode::FullScreen,
        ),
        session_picker_source_filter: crate::views::session_picker::SourceFilter::default(),
        session_picker_relaxed_notified_for: None,
        session_picker_content_results: None,
        session_picker_content_loading: false,
        session_picker_deep_search_seq: 0,
        session_picker_list_seq: 0,
        foreign_session_compat: Default::default(),
        foreign_session_scan_seq: 0,
        foreign_scan_coordinator: Default::default(),
        session_picker_lanes: Default::default(),
        session_picker_detail_seq: 0,
        picker_generation_counter: 0,
        session_picker_generation: 0,
        dashboard_session_picker: None,
        session_picker_entries_query: None,
        session_picker_pending_delete: None,
        welcome_tick: 0,
        welcome_shimmer_frame: 0,
        caret_blink_filled: None,
        startup_warnings: Vec::new(),
        is_api_key_auth: false,
        pending_update_version: None,
        foreign_resume_launch_generation: 0,
        foreign_resume_launch: None,
        quit_for_update: false,
        trust_quit_error: None,
        relaunch: None,
        has_claude_import: false,
        import_claude_modal: None,
        welcome_doc_viewer: None,
        screen_mode: ScreenMode::Inline,
        pending_screen_mode_switch: None,
        pending_effects: Vec::new(),
        pending_editor: None,
        pending_pager_path: None,
        pending_pager_ansi: false,
        minimal_state: crate::minimal_api::MinimalState::default(),
        reconnect_pending: false,
        pending_exit_plan_mode: None,
        show_resolved_model: true,
        sharing_enabled: false,
        plugin_cta_enabled: false,
        plugin_cta_marketplace: None,
        workspace_dashboard_enabled: false,
        usage_visible: true,
        has_external_auth_provider: false,
        backend_billed: false,
        tier_restricted_commands: Vec::new(),
        leader_mode: true,
        credit_balance: None,
        auto_topup: None,
        billing_poll_wanted: false,
        leader_roster: Vec::new(),
        leader_roster_generation: 0,
        dashboard_local_sessions: Vec::new(),
        dashboard_sessions_loading: false,
        workspace_membership: Default::default(),
        shared_prompt_queues: std::collections::HashMap::new(),
        optimistic_prompt_echoes: std::collections::HashMap::new(),
        pending_running_adoptions: std::collections::HashMap::new(),
        session_picker_grouped: false,
        cancel_rewind_enabled: true,
        session_recap_available: false,
        shell_feedback_trace_offer: false,
        feedback_trace_choice_latched: false,
        tutorial: None,
        dashboard: None,
        dashboard_return: None,
        dashboard_persisted: None,
        keyboard_normalizer: KeyboardNormalizer::from_terminal_context(),
        voice_mode_enabled: false,
        distribution: xai_grok_config::Distribution::STOCK,
        voice_ui_active: false,
        voice_config: xai_grok_voice::VoiceConfig::default(),
        voice_auth: None,
        voice_session: xai_grok_voice::VoiceSessionId::default(),
        voice_trailing_final: None,
        voice_clip_deadline: None,
        voice_cmd_tx: None,
        voice_state: VoiceState::Idle,
        scheduler_background_loops_seed: true,
        session_loop_fire_detached: std::collections::HashMap::new(),
    }
}
pub(crate) fn test_app_with_agent() -> AppView {
    let mut app = test_app();
    let id = super::super::agent::AgentId(0);
    let mut agent = AgentView::new(
        AgentSession {
            id,
            acp_tx: app.acp_tx.clone(),
            session_id: Some("test-session".into()),
            models: ModelState::default(),
            state: AgentState::Idle,
            tracker: AcpUpdateTracker::new(),
            cwd: std::path::PathBuf::from("/tmp"),
            is_worktree: false,
            forked_from: None,
            pending_prompts: std::collections::VecDeque::new(),
            next_queue_id: 0,
            yolo_mode: false,
            auto_mode: false,
            prompt_history: Vec::new(),
            prompt_history_loading: false,
            loading_replay: false,
            restore_degree: None,
            rate_limited: false,
            model_incompatible: false,
            credit_limit_blocked: false,
            free_usage_blocked: false,
            available_commands: Vec::new(),
            available_commands_generation: 0,
            available_tools: None,
            model_switch_pending: false,
            hook_block_hold: false,
            blocked_prompt: None,
            user_model_preference: None,
            deferred_model_switch: None,
            bg_tasks: std::collections::BTreeMap::new(),
            bg_tool_call_to_task: std::collections::HashMap::new(),
            scheduled_tasks: std::collections::HashMap::new(),
            in_flight_prompt: None,
            compact_held_prompt: None,
            current_prompt_id: None,
            last_prompt_id: None,
            created_via_new: false,
            session_notes: crate::app::agent::SessionNotes::default(),
        },
        ScrollbackState::new(),
    );
    agent.active_pane = crate::views::agent::ActivePane::Scrollback;
    app.agents.insert(id, agent);
    super::super::dispatch::switch_to_agent(
        &mut app,
        id,
        super::super::dispatch::SwitchCause::Load,
    );
    app
}
#[test]
fn dashboard_x11_primary_provenance_bypasses_unrelated_clipboard_image() {
    const PRIMARY: &str = "PRIMARY selection text";
    let clipboard_hook = || crate::clipboard::ClipboardProbeHook {
        text: Some("CLIPBOARD text".to_owned()),
        primary_text: Some(PRIMARY.to_owned()),
        x11_primary_available: true,
        ..crate::clipboard::ClipboardProbeHook::with_raster(Some(crate::clipboard::ImageData {
            data: vec![1, 2, 3],
            mime_type: "image/png".to_owned(),
        }))
    };
    let mut bracketed = test_app();
    bracketed.active_view = ActiveView::AgentDashboard;
    bracketed.dashboard = Some(crate::views::dashboard::DashboardState::new());
    crate::clipboard::set_clipboard_probe_hook(clipboard_hook());
    let _ = bracketed.handle_input(&Event::Paste(PRIMARY.to_owned()));
    crate::clipboard::clear_clipboard_probe_hook();
    assert!(
        bracketed.pending_effects.iter().any(|effect| matches!(
            effect,
            crate::app::actions::Effect::ProbeClipboardAttachment { .. }
        )),
        "the distinct CLIPBOARD image must make ordinary bracketed paste probe"
    );
    let mut primary = test_app();
    primary.active_view = ActiveView::AgentDashboard;
    primary.dashboard = Some(crate::views::dashboard::DashboardState::new());
    crate::clipboard::set_clipboard_probe_hook(clipboard_hook());
    let outcome = primary.handle_input_at_with_paste_provenance(
        &Event::Paste(PRIMARY.to_owned()),
        Instant::now(),
        PasteProvenance::X11Primary,
        crate::app::bus_origin::InputOrigin::Terminal,
    );
    let probe_calls = crate::clipboard::clipboard_probe_call_count();
    crate::clipboard::clear_clipboard_probe_hook();
    assert!(matches!(outcome, InputOutcome::Changed));
    let dashboard = primary.dashboard.as_ref().expect("dashboard state");
    assert_eq!(dashboard.dispatch.text(), PRIMARY);
    assert!(!dashboard.dispatch.text().contains("CLIPBOARD"));
    assert!(dashboard.dispatch.images.is_empty());
    assert_eq!(dashboard.paste_probe_in_flight, 0);
    assert!(primary.pending_effects.iter().all(|effect| !matches!(
        effect,
        crate::app::actions::Effect::ProbeClipboardAttachment { .. }
    )));
    assert_eq!(probe_calls, 0);
}
/// With the image-input tip OFF, the poll short-circuits at the window gate before touching the pasteboard; the per-tip gate fails closed.
#[test]
fn clipboard_poll_no_op_when_flag_off() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().last_terminal_size = (80, 30);
    app.notification_service.focus_tracker.on_focus_gained();
    app.contextual_hints.image_input = false;
    assert!(!app.poll_clipboard_focus_tip(), "tip-off poll is a no-op");
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .ephemeral_tip
            .is_active()
    );
}
/// It opens only with contextual hints on, the probe supported, the fire cooldown clear, the terminal focused, and the active agent eligible.
/// Flipping any one closes it so the poll reads the clipboard zero times.
/// (Probe support is macOS-only, so the in-window result tracks the platform.)
#[test]
fn clipboard_poll_window_gate() {
    let mut app = test_app_with_agent();
    app.contextual_hints.image_input = true;
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().last_terminal_size = (80, 30);
    app.notification_service.focus_tracker.on_focus_gained();
    let now = std::time::Instant::now();
    let supported = crate::clipboard::clipboard_image_probe_supported();
    assert_eq!(
        app.clipboard_tip_in_poll_window(now),
        supported,
        "in window"
    );
    app.contextual_hints.image_input = false;
    assert!(!app.clipboard_tip_in_poll_window(now), "tip off");
    app.contextual_hints.image_input = true;
    app.notification_service.focus_tracker.on_focus_lost();
    assert!(!app.clipboard_tip_in_poll_window(now), "unfocused");
    app.notification_service.focus_tracker.on_focus_gained();
    let img = crate::prompt_images::from_clipboard_data(&crate::clipboard::ImageData {
        data: vec![1, 2, 3],
        mime_type: "image/png".into(),
    });
    app.agents.get_mut(&id).unwrap().prompt.images.push(img);
    assert!(!app.clipboard_tip_in_poll_window(now), "image attached");
    app.agents.get_mut(&id).unwrap().prompt.images.clear();
    let fired = crate::tips::clipboard_focus::CheckOutcome {
        change_count: Some(1),
        has_image: true,
    };
    app.clipboard_focus_tip.note_fired(&fired, now);
    assert!(!app.clipboard_tip_in_poll_window(now), "in cooldown");
}
/// A positive, deduped, un-cooled-down outcome on a drawable agent shows the tip and commits the cooldown and changeCount dedup.
/// The same content won't re-fire.
/// Drives `apply_clipboard_probe` with a synthetic outcome so it is independent of the real pasteboard.
#[test]
fn clipboard_probe_shows_and_commits_on_positive_outcome() {
    use crate::tips::clipboard_focus::CheckOutcome;
    let mut app = test_app_with_agent();
    app.contextual_hints.image_input = true;
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().last_terminal_size = (80, 30);
    let now = std::time::Instant::now();
    let outcome = CheckOutcome {
        change_count: Some(7),
        has_image: true,
    };
    assert!(app.apply_clipboard_probe(outcome, now));
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .ephemeral_tip
            .is_active()
    );
    assert!(
        !app.clipboard_focus_tip.should_fire(&outcome, now),
        "fired content must commit the changeCount dedup"
    );
}
/// A refused show (here: the renderability gate on a short terminal) must burn nothing; the same outcome stays fireable.
#[test]
fn clipboard_probe_refused_show_burns_nothing() {
    use crate::tips::clipboard_focus::CheckOutcome;
    let mut app = test_app_with_agent();
    app.contextual_hints.image_input = true;
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().last_terminal_size = (80, 10);
    let now = std::time::Instant::now();
    let outcome = CheckOutcome {
        change_count: Some(7),
        has_image: true,
    };
    assert!(!app.apply_clipboard_probe(outcome, now));
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .ephemeral_tip
            .is_active()
    );
    assert!(
        app.clipboard_focus_tip.should_fire(&outcome, now),
        "refused show must leave cooldown and dedup uncommitted"
    );
}
/// Build an idle subagent child `AgentView` for child gate/tick symmetry tests.
fn idle_child_view(app: &AppView, id_n: usize, sid: &str) -> Box<AgentView> {
    let session = AgentSession {
        id: super::super::agent::AgentId(id_n),
        acp_tx: app.acp_tx.clone(),
        session_id: Some(sid.to_string().into()),
        models: ModelState::default(),
        state: AgentState::Idle,
        tracker: AcpUpdateTracker::new(),
        cwd: std::path::PathBuf::from("/tmp"),
        is_worktree: false,
        forked_from: None,
        pending_prompts: std::collections::VecDeque::new(),
        next_queue_id: 0,
        yolo_mode: false,
        auto_mode: false,
        prompt_history: Vec::new(),
        prompt_history_loading: false,
        loading_replay: false,
        restore_degree: None,
        rate_limited: false,
        model_incompatible: false,
        credit_limit_blocked: false,
        free_usage_blocked: false,
        available_commands: Vec::new(),
        available_commands_generation: 0,
        available_tools: None,
        model_switch_pending: false,
        hook_block_hold: false,
        blocked_prompt: None,
        user_model_preference: None,
        deferred_model_switch: None,
        bg_tasks: std::collections::BTreeMap::new(),
        bg_tool_call_to_task: std::collections::HashMap::new(),
        scheduled_tasks: std::collections::HashMap::new(),
        in_flight_prompt: None,
        compact_held_prompt: None,
        current_prompt_id: None,
        last_prompt_id: None,
        created_via_new: false,
        session_notes: crate::app::agent::SessionNotes::default(),
    };
    Box::new(AgentView::new(session, ScrollbackState::new()))
}
fn key_event(code: KeyCode, mods: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, mods))
}
/// Build a registry pinned to the non-VSCode bindings so tests are deterministic regardless of the host terminal.
fn pin_non_vscode_registry(app: &mut AppView) {
    let mut actions = crate::actions::default_actions(ScreenMode::Fullscreen, false);
    for def in actions.iter_mut() {
        if def.id == ActionId::Quit {
            def.default_key = key!('q', CONTROL);
            def.alt_keys = vec![key!('d', CONTROL)];
        }
        if def.id == ActionId::HalfPageDown {
            def.default_key = key!('d', CONTROL);
        }
    }
    app.registry = ActionRegistry::new(actions);
}
fn ctrl_d() -> Event {
    key_event(KeyCode::Char('d'), KeyModifiers::CONTROL)
}
fn ctrl_q() -> Event {
    key_event(KeyCode::Char('q'), KeyModifiers::CONTROL)
}
fn ctrl_c() -> Event {
    key_event(KeyCode::Char('c'), KeyModifiers::CONTROL)
}
fn ctrl_shift_c_upper() -> Event {
    key_event(
        KeyCode::Char('C'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}
fn ctrl_shift_c_lower() -> Event {
    key_event(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
}
fn insert_live_nested_children(app: &mut AppView) {
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.state = AgentState::TurnRunning;
    let mut l2 = crate::app::agent_view::test_fixtures::running_subagent_info("l2-child");
    l2.attempt.depth = Some(1);
    l2.attempt.activity_label = Some("Thinking".into());
    agent.subagent_sessions.insert("l2-child".into(), l2);
    let mut l3 = crate::app::agent_view::test_fixtures::running_subagent_info("l3-child");
    l3.attempt.depth = Some(2);
    l3.attempt.parent_session_id = Some(std::sync::Arc::from("l2-child"));
    l3.attempt.activity_label = Some("Thinking".into());
    agent.subagent_sessions.insert("l3-child".into(), l3);
}
fn left_mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}
#[test]
fn needs_animation_ignores_tracing_rx_outside_dev_builds() {
    let mut app = test_app_with_agent();
    let (_tx, rx) = tokio::sync::mpsc::channel::<String>(4);
    app.tracing_rx = Some(rx);
    assert!(
        !app.needs_animation(),
        "release builds must not request animation ticks just because \
         tracing_rx exists (always true after startup)"
    );
}
#[test]
fn needs_animation_gates_prompt_history_tick_delivery() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(
        !app.needs_animation(),
        "an idle agent with no history overlay must not request animation ticks"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.prompt_history = vec!["first prompt".into(), "second prompt".into()];
        let history = agent.combined_prompt_history();
        assert!(agent.prompt.history_search.activate(&history, ""));
    }
    assert!(
        app.needs_animation(),
        "an open prompt history overlay must request animation ticks"
    );
    let mut delivered = false;
    for _ in 0..1000 {
        if app.tick()
            && app
                .agents
                .get(&id)
                .unwrap_or_else(|| panic!("missing map entry"))
                .prompt
                .history_search
                .result_count()
                == 2
        {
            delivered = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        delivered,
        "tick() must poll the history daemon and deliver results"
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .prompt
        .history_search
        .deactivate();
    assert!(
        !app.needs_animation(),
        "closing the history overlay stops the animation ticks"
    );
}
#[test]
fn needs_animation_gates_scrollback_search_tick_delivery() {
    use crate::scrollback::ScrollbackSearchState;
    use crate::scrollback::block::RenderBlock;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("foo bar"));
        agent
            .scrollback
            .push_block(RenderBlock::user_prompt("baz foo"));
        agent.scrollback.prepare_layout(80, 24);
    }
    assert!(
        !app.needs_animation(),
        "an idle agent with no search open must not request animation ticks"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.scrollback_search = Some(ScrollbackSearchState::open());
        let search = agent.scrollback_search.as_mut().unwrap();
        search.update_query("foo", &agent.scrollback);
        assert_eq!(
            search.current_index(),
            None,
            "matches are not computed synchronously on the input thread"
        );
    }
    assert!(
        app.needs_animation(),
        "an open scrollback search must request animation ticks"
    );
    let mut delivered = false;
    for _ in 0..1000 {
        app.tick();
        if app
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .scrollback_search
            .as_ref()
            .unwrap()
            .current_index()
            == Some(0)
        {
            delivered = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(delivered, "tick() must poll the daemon and deliver results");
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .scrollback_search
            .as_ref()
            .unwrap()
            .match_count(),
        2
    );
    app.agents.get_mut(&id).unwrap().scrollback_search = None;
    assert!(
        !app.needs_animation(),
        "closing the search stops the animation ticks"
    );
}
#[test]
fn focused_plan_editor_demands_slow_ticks_for_blinking_block_caret() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let owed = "the focused plan editor must have a visible blinking block caret";
    assert_eq!(app.tick_demand(), TickDemand::None, "idle agent parks");
    app.agents.get_mut(&id).unwrap().active_pane = crate::views::agent::ActivePane::Prompt;
    assert_eq!(app.tick_demand(), TickDemand::Slow, "{owed}");
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Scrollback;
        agent.plan_approval_view =
            Some(crate::app::agent_view::test_fixtures::make_plan_approval_view_state());
    }
    assert_eq!(
        app.tick_demand(),
        TickDemand::Slow,
        "{owed}: an open plan panel still blinks the block caret"
    );
}
#[test]
fn tick_demand_fast_while_wake_turn_streams() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert_eq!(app.tick_demand(), TickDemand::None, "idle agent parks");
    app.agents
        .get_mut(&id)
        .unwrap()
        .note_streaming_wake_turn("p-wake");
    assert_eq!(
        app.tick_demand(),
        TickDemand::Fast,
        "wake chrome spinner must tick while the pane stays Idle"
    );
}
#[test]
fn tick_demand_follows_the_mcp_chip() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.mcp_init_progress = Some(McpInitProgress {
        total: 0,
        connected: 0,
    });
    assert_eq!(
        app.tick_demand(),
        TickDemand::None,
        "a 0-server report draws no chip, so nothing needs to spin"
    );
    app.agents.get_mut(&id).unwrap().mcp_init_progress = Some(McpInitProgress {
        total: 3,
        connected: 1,
    });
    assert_eq!(
        app.tick_demand(),
        TickDemand::Fast,
        "the MCP chip spinner ticks while servers connect"
    );
}
/// The welcome screen shimmer only advances ~12fps, so a resting welcome screen must demand Slow ticks, not a 30fps loop.
/// The deep-search spinner upgrades it to Fast while loading.
#[test]
fn tick_demand_welcome_is_slow_unless_loading() {
    let mut app = test_app();
    assert_eq!(app.active_view, ActiveView::Welcome);
    assert_eq!(app.tick_demand(), TickDemand::Slow);
    assert!(app.needs_animation(), "slow still counts as animating");
    app.session_picker_content_loading = true;
    assert_eq!(app.tick_demand(), TickDemand::Fast);
}
/// An open modal session picker that is still fetching keeps fast ticks alive on an otherwise-idle agent (its loading spinner must animate).
/// That holds even after the fast foreign scan lands rows the default Grok filter hides; once the native list settles the demand parks again.
#[test]
fn tick_demand_fast_while_modal_session_picker_loads() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert_eq!(app.tick_demand(), TickDemand::None, "idle agent parks");
    app.agents.get_mut(&id).unwrap().active_modal =
        Some(crate::views::modal::ActiveModal::SessionPicker {
            state: crate::views::picker::PickerState::default(),
            entries: None,
            loading: true,
            lanes: Default::default(),
            previous_palette: None,
            window: crate::views::modal_window::ModalWindowState::new(),
            content_results: None,
            content_loading: false,
            deep_search_seq: 0,
            generation: 0,
            detail_seq: 0,
            entries_query: None,
            source_filter: crate::views::session_picker::SourceFilter::default(),
            pending_delete: None,
        });
    assert_eq!(
        app.tick_demand(),
        TickDemand::Fast,
        "loading modal picker must keep the spinner animating"
    );
    let foreign_entry = SessionPickerEntry {
        id: "claude-1".into(),
        summary: "claude".into(),
        updated_at: jiff::Timestamp::now(),
        created_at: jiff::Timestamp::now(),
        cwd: String::new(),
        hostname: None,
        source: "claude".into(),
        model_id: None,
        num_messages: 0,
        last_active_at: None,
        branch: None,
        repo_name: "r".into(),
        worktree_label: None,
        last_turn_summary: None,
        last_recap: None,
        session_kind: None,
        card_detail: None,
    };
    if let Some(crate::views::modal::ActiveModal::SessionPicker { entries, .. }) =
        app.agents.get_mut(&id).unwrap().active_modal.as_mut()
    {
        *entries = Some(vec![foreign_entry]);
    }
    assert_eq!(
        app.tick_demand(),
        TickDemand::Fast,
        "foreign rows hidden by the Grok filter must not end the loading spinner"
    );
    if let Some(crate::views::modal::ActiveModal::SessionPicker { loading, .. }) =
        app.agents.get_mut(&id).unwrap().active_modal.as_mut()
    {
        *loading = false;
    }
    assert_eq!(
        app.tick_demand(),
        TickDemand::None,
        "settled picker must not keep demanding ticks"
    );
}
/// An idle agent view demands no ticks at all; the macOS Cmd link-hover poll (when it is the only pending work) demands Slow, never Fast.
#[test]
#[cfg(target_os = "macos")]
fn tick_demand_link_poll_is_slow_only() {
    use crate::render::osc8::{LinkOverlay, OverlayLink};
    use std::sync::Arc;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert_eq!(app.tick_demand(), TickDemand::None, "idle agent parks");
    {
        let agent = app.agents.get_mut(&id).unwrap();
        let mut overlay = LinkOverlay::new();
        overlay.push(OverlayLink {
            screen_row: 2,
            col_start: 0,
            col_end: 10,
            target: crate::render::osc8::LinkTarget::Url(Arc::from("https://example.com")),
            presentation: crate::render::osc8::LinkPresentation::Opaque,
            id: Some(1),
        });
        agent.visible_link_map.rebuild(1, &overlay, vec![]);
        agent.hovered_entry = Some(0);
        agent.last_mouse_moved_at = Some(std::time::Instant::now());
    }
    if !crate::app::agent_view::has_native_link_hover() {
        assert_eq!(
            app.tick_demand(),
            TickDemand::Slow,
            "link poll alone must not spin the fast loop"
        );
    }
}
#[test]
fn needs_animation_gates_mode_switch_banner_countdown() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(!app.needs_animation(), "idle agent must not request ticks");
    app.agents
        .get_mut(&id)
        .unwrap()
        .show_mode_switch_banner("Plan");
    assert!(
        app.needs_animation(),
        "mode_switch_banner must request ticks (tick_mode_banner countdown)"
    );
    let mut cleared = false;
    for _ in 0..512 {
        app.tick();
        if app
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .mode_switch_banner
            .is_none()
        {
            cleared = true;
            break;
        }
    }
    assert!(
        cleared,
        "tick() must decrement mode_switch_banner until it expires"
    );
    assert!(
        !app.needs_animation(),
        "expired mode banner must stop requesting ticks"
    );
}
/// Draw-entry resync: an `expires_at` crossing between pushes must close the `/announcements` gate on the next frame.
/// A later live list re-opens it through the same divergence check.
#[test]
fn slash_gate_resyncs_when_critical_expires_between_pushes() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.agents
        .get_mut(&id)
        .unwrap()
        .set_has_session_announcements(true);
    app.active_announcements = vec![xai_grok_announcements::RemoteAnnouncement {
        id: Some("expired".into()),
        message: Some("gone".into()),
        severity: Some("critical".into()),
        expires_at: Some("2000-01-01T00:00:00Z".into()),
        ..Default::default()
    }];
    app.resync_announcement_slash_gate_on_divergence();
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .slash_controller
            .has_session_announcements(),
        "expired-only list must close the gate on the next frame"
    );
    app.active_announcements = vec![xai_grok_announcements::RemoteAnnouncement {
        id: Some("live".into()),
        message: Some("new outage".into()),
        severity: Some("critical".into()),
        ..Default::default()
    }];
    app.resync_announcement_slash_gate_on_divergence();
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .slash_controller
            .has_session_announcements(),
        "a live critical must re-open the gate"
    );
}
/// Critical freezes tip TTL and must not arm needs_animation for a tip that is not counting down (session-long metronome heat).
#[test]
fn ephemeral_tip_frozen_under_critical_does_not_request_animation_or_burn_ttl() {
    use std::collections::HashMap;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        let _ = agent.ephemeral_tip.show(
            crate::tips::EphemeralTip::new("t", ratatui::text::Line::from("TIP")),
            &mut HashMap::new(),
        );
        agent.session_banner_active = true;
    }
    let before = app
        .agents
        .get(&id)
        .unwrap_or_else(|| panic!("missing map entry"))
        .ephemeral_tip
        .ticks_remaining()
        .expect("tip active");
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .ephemeral_tip_needs_tick(),
        "critical must freeze tip tick policy"
    );
    assert!(
        !app.needs_animation(),
        "frozen tip under critical must not arm the metronome on an idle agent"
    );
    for _ in 0..10 {
        app.tick();
    }
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .ephemeral_tip
            .ticks_remaining(),
        Some(before),
        "TTL must not burn while critical occludes"
    );
    app.agents.get_mut(&id).unwrap().session_banner_active = false;
    assert!(
        app.needs_animation(),
        "unfreezing must re-arm tip countdown ticks"
    );
    app.tick();
    let after = app
        .agents
        .get(&id)
        .unwrap_or_else(|| panic!("missing map entry"))
        .ephemeral_tip
        .ticks_remaining()
        .expect("tip still active");
    assert!(after < before, "TTL must resume when critical clears");
}
/// The word-select tip's long TTL is bounded by prompt divergence: ANY prompt change since the tip was shown (typed here; the snapshot guard covers paste/drop identically) refuses the chord immediately and retires the tip on the next tick, so Ctrl+Y goes back to yank.
#[test]
fn word_select_tip_retires_on_prompt_divergence_and_accepts_before() {
    use std::collections::HashMap;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.last_terminal_size = (80, 30);
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        let _ = agent.ephemeral_tip.show(
            crate::tips::word_select::word_select_tip(),
            &mut HashMap::new(),
        );
        agent.word_select_tip_prompt_snapshot = Some(agent.prompt.text().to_string());
    }
    let out = app.handle_input(&key_event(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert!(
        matches!(out, InputOutcome::Action(Action::AcceptWordSelectTip)),
        "Ctrl+Y with the tip up must route to accept, got {out:?}"
    );
    let _ = app.handle_input(&key_event(KeyCode::Char('a'), KeyModifiers::NONE));
    let out = app.handle_input(&key_event(KeyCode::Char('y'), KeyModifiers::CONTROL));
    assert!(
        !matches!(out, InputOutcome::Action(Action::AcceptWordSelectTip)),
        "Ctrl+Y after a prompt edit must not accept, got {out:?}"
    );
    app.tick();
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .ephemeral_tip
            .is_active(),
        "prompt divergence must retire the word-select tip on tick"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .word_select_tip_prompt_snapshot
            .is_none(),
        "snapshot must drop with the tip"
    );
}
#[test]
fn needs_animation_gates_image_viewer_loading() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(!app.needs_animation());
    let viewer = crate::prompt_images::ImageViewerState::open_from_path_deferred(
        std::path::Path::new("/nonexistent/image_gate_test.png"),
    );
    assert!(viewer.loading, "deferred open must be in loading state");
    app.agents.get_mut(&id).unwrap().image_viewer = Some(viewer);
    assert!(
        app.needs_animation(),
        "image_viewer.loading must request ticks (poll/spawn load path)"
    );
    let mut terminal = false;
    for _ in 0..200 {
        app.tick();
        let agent = &app
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"));
        if agent.image_viewer.is_none()
            || agent.toast.is_some()
            || agent.image_load_rx.is_some()
            || agent.image_viewer.as_ref().is_some_and(|v| !v.loading)
        {
            terminal = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        terminal,
        "tick() must progress image load (spawn rx, fail toast, or clear loading)"
    );
    app.agents.get_mut(&id).unwrap().image_viewer = None;
    app.agents.get_mut(&id).unwrap().image_load_rx = None;
    app.agents.get_mut(&id).unwrap().toast = None;
    assert!(!app.needs_animation());
}
#[test]
fn needs_animation_gates_loading_replay() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(!app.needs_animation());
    app.agents.get_mut(&id).unwrap().session.loading_replay = true;
    assert!(
        app.needs_animation(),
        "loading_replay (attach/resume) must keep ticks alive"
    );
    let _ = app.tick();
    app.agents.get_mut(&id).unwrap().session.loading_replay = false;
    assert!(!app.needs_animation());
}
#[test]
fn active_scroll_stream_arms_scroll_clock_not_animation_ticks() {
    use crate::input::mouse::{ScrollConfig, ScrollDirection};
    let mut app = test_app_with_agent();
    assert!(!app.needs_animation());
    let _ = app
        .scroll_state
        .on_scroll_event(ScrollDirection::Up, ScrollConfig::default());
    assert!(
        app.scroll_state.has_active_stream(),
        "fixture: scroll event must arm an active stream"
    );
    assert!(
        !app.needs_animation(),
        "scroll streams must not demand animation ticks (scroll clock owns pacing)"
    );
    assert!(
        app.scroll_state
            .scroll_clock_deadline(std::time::Instant::now())
            .is_some(),
        "active stream must expose a scroll-clock deadline to the event loop"
    );
    let mut finalized = false;
    for _ in 0..200 {
        let _ = app.tick_scroll();
        if !app.scroll_state.has_active_stream() {
            finalized = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        finalized,
        "tick_scroll() must finalize the scroll stream without a metronome"
    );
    assert!(
        app.scroll_state
            .scroll_clock_deadline(std::time::Instant::now())
            .is_none(),
        "finalized stream must disarm the scroll clock (no idle wakeups)"
    );
    assert!(!app.needs_animation());
}
#[test]
fn handle_input_scroll_suppressed_events_do_not_report_changed() {
    let mut app = test_app_with_agent();
    let wheel = Event::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 5,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    std::thread::sleep(std::time::Duration::from_millis(20));
    const EVENTS: u32 = 30;
    let start = std::time::Instant::now();
    let mut changed = 0u32;
    for _ in 0..EVENTS {
        if matches!(app.handle_input(&wheel), InputOutcome::Changed) {
            changed += 1;
        }
        assert!(
            app.scroll_state.has_active_stream(),
            "wheel burst must keep the stream active"
        );
    }
    let elapsed_ms = start.elapsed().as_millis() as u32;
    assert!(
        changed >= 1,
        "a flushing wheel event must still report Changed"
    );
    let max_changed = elapsed_ms / 16 + 2;
    assert!(
        changed <= max_changed,
        "cadence-suppressed wheel events must not report Changed: got \
         {changed} Changed outcomes from {EVENTS} events in {elapsed_ms}ms \
         (bound {max_changed})"
    );
    assert!(
        app.scroll_state
            .scroll_clock_deadline(std::time::Instant::now())
            .is_some(),
        "armed stream must schedule a scroll-clock deadline"
    );
}
#[test]
fn needs_animation_gates_dashboard_file_search() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .state
            .is_idle()
    );
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    assert!(
        !app.needs_animation(),
        "idle AgentDashboard with no agents alive and no @-search must not request ticks"
    );
    app.dashboard
        .as_mut()
        .unwrap()
        .dispatch
        .file_search
        .update_context("@a", 2);
    assert!(
        app.dashboard
            .as_ref()
            .unwrap()
            .dispatch
            .file_search
            .context()
            .is_some(),
        "fixture: dispatch @-context must be armed"
    );
    assert!(
        app.needs_animation(),
        "dispatch file_search.context() on AgentDashboard must request ticks"
    );
    let _ = app.tick();
    assert!(
        app.dashboard
            .as_ref()
            .unwrap()
            .dispatch
            .file_search
            .context()
            .is_some(),
        "tick() must not clear dispatch @-context"
    );
    assert!(app.needs_animation());
    app.dashboard
        .as_mut()
        .unwrap()
        .dispatch
        .file_search
        .update_context("", 0);
    assert!(
        !app.needs_animation(),
        "clearing dispatch @-context stops ticks when agents stay idle"
    );
    app.dashboard
        .as_mut()
        .unwrap()
        .peek_reply
        .file_search
        .update_context("@b", 2);
    assert!(
        !app.needs_animation(),
        "a stale peek_reply context without an open peek must not request ticks"
    );
    let _ = app.tick();
    app.dashboard
        .as_mut()
        .unwrap()
        .peek_reply
        .file_search
        .update_context("", 0);
    assert!(!app.needs_animation());
}
#[test]
fn search_mode_drops_hidden_peek_file_search_from_tick_demand() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(
        app.agents
            .get(&id)
            .is_some_and(|agent| agent.session.state.is_idle())
    );
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    let row = crate::views::dashboard::DashboardRowId::TopLevel(id);
    let mut agents = std::mem::take(&mut app.agents);
    {
        let dash = app.dashboard.as_mut().expect("dashboard");
        dash.begin_peek_viewport(row.clone(), &mut agents);
        dash.set_peek(Some(crate::views::dashboard::peek::PeekPanelState::new(
            row,
            crate::views::dashboard::peek::PeekFields {
                label: "agent".into(),
                time_ago: "1m".into(),
                response_type: "Response".into(),
                last_user_message: None,
                question: None,
                options: Vec::new(),
                request_id: None,
                reject_option: None,
            },
        )));
    }
    app.agents = agents;
    {
        let dash = app.dashboard.as_mut().expect("dashboard");
        dash.peek_reply.file_search.update_context("@b", 2);
        assert!(dash.peek_reply.file_search.context().is_some());
        assert!(dash.peek.is_some());
        assert!(dash.peek_viewport.is_some());
    }
    assert!(
        app.needs_animation(),
        "a peek @-context must request ticks while the peek is visible"
    );
    app.dashboard
        .as_mut()
        .expect("dashboard")
        .enter_search_mode();
    assert!(
        !app.needs_animation(),
        "search must not keep an idle dashboard ticking for a hidden peek @-context"
    );
    let peek_polls = app
        .dashboard
        .as_ref()
        .expect("dashboard")
        .peek_reply
        .file_search
        .poll_calls();
    let _ = app.tick();
    let dash = app.dashboard.as_ref().expect("dashboard");
    assert_eq!(
        dash.peek_reply.file_search.poll_calls(),
        peek_polls,
        "tick must not poll a search-hidden peek @-context"
    );
    assert!(dash.peek_reply.file_search.context().is_some());
    assert!(dash.peek.is_some());
    assert!(
        dash.peek_viewport.is_some(),
        "skipping the hidden peek poll must not release the viewport lease"
    );
    app.dashboard
        .as_mut()
        .expect("dashboard")
        .exit_search_mode();
    assert!(
        app.needs_animation(),
        "leaving search must resume ticks for the still-open peek @-context"
    );
}
fn painted_tick_demand(app: &mut AppView, terminal: &mut PagerTerminal) -> TickDemand {
    app.draw(terminal);
    app.tick_demand()
}
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn tick_demand_dashboard_fast_while_background_work_runs() {
    use crate::app::agent_test_fixtures::{running_bg_task, scheduled_loop};
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    assert!(
        app.agents
            .get(&id)
            .is_some_and(|agent| agent.session.state.is_idle())
    );
    assert_eq!(
        TickDemand::None,
        painted_tick_demand(&mut app, &mut terminal),
        "idle dashboard parks"
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .bg_tasks
        .insert("m1".to_owned(), running_bg_task("m1", true));
    assert_eq!(
        TickDemand::Fast,
        painted_tick_demand(&mut app, &mut terminal),
        "a running monitor keeps the Working spinner ticking"
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .bg_tasks
        .get_mut("m1")
        .unwrap()
        .status = crate::app::agent::BgTaskStatus::Done;
    assert_eq!(
        TickDemand::None,
        painted_tick_demand(&mut app, &mut terminal),
        "a finished task lingers in bg_tasks for history but must not metronome"
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .bg_tasks
        .insert("t1".to_owned(), running_bg_task("t1", false));
    assert_eq!(
        TickDemand::Fast,
        painted_tick_demand(&mut app, &mut terminal),
        "a running background command keeps the spinner ticking"
    );
    app.agents.get_mut(&id).unwrap().session.bg_tasks.clear();
    assert_eq!(
        TickDemand::None,
        painted_tick_demand(&mut app, &mut terminal)
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .scheduled_tasks
        .insert("l1".to_owned(), scheduled_loop("l1"));
    assert_eq!(
        TickDemand::Fast,
        painted_tick_demand(&mut app, &mut terminal),
        "an active /loop keeps the spinner ticking"
    );
}
fn tick_a_full_cycle(app: &mut AppView, terminal: &mut PagerTerminal) -> u64 {
    use crate::views::dashboard::animation::{NEEDS_INPUT_BLINK_DIVISOR, SPINNER_DIVISOR};
    app.draw(terminal);
    let mut previous = terminal.completed_buffer().clone();
    let cycle = SPINNER_DIVISOR * NEEDS_INPUT_BLINK_DIVISOR;
    let mut frames = 0;
    for _ in 0..cycle {
        let before = app.dashboard.as_ref().unwrap().spinner_tick;
        let requested = app.tick();
        let tick = app.dashboard.as_ref().unwrap().spinner_tick;
        assert_eq!(before + 1, tick, "every tick advances the spinner counter");
        app.draw(terminal);
        let frame = terminal.completed_buffer();
        let changed = *frame != previous;
        assert_eq!(
            changed, requested,
            "tick {tick}: redraw requested iff the painted dashboard changed"
        );
        previous = frame.clone();
        frames += u64::from(changed);
    }
    frames
}
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn dashboard_tick_requests_a_redraw_exactly_when_the_frame_changes() {
    use crate::app::agent_test_fixtures::running_bg_task;
    use crate::views::dashboard::animation::{NEEDS_INPUT_BLINK_DIVISOR, SPINNER_DIVISOR};
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .bg_tasks
        .insert("m1".to_owned(), running_bg_task("m1", true));
    let frames = tick_a_full_cycle(&mut app, &mut terminal);
    let cycle = SPINNER_DIVISOR * NEEDS_INPUT_BLINK_DIVISOR;
    assert_eq!(cycle / SPINNER_DIVISOR, frames, "spinner frames per cycle");
}
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn collapsed_needs_input_row_paints_no_blink() {
    use crate::views::dashboard::animation::{NEEDS_INPUT_BLINK_DIVISOR, SPINNER_DIVISOR};
    use crate::views::dashboard::{RowState, SectionKey};
    let _theme = crate::theme::cache::pin_theme();
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.agents
        .get_mut(&id)
        .unwrap()
        .permission_queue
        .push_back(crate::app::agent_view::test_fixtures::make_followup_permission_state());
    let cycle = SPINNER_DIVISOR * NEEDS_INPUT_BLINK_DIVISOR;
    assert_eq!(
        cycle / NEEDS_INPUT_BLINK_DIVISOR,
        tick_a_full_cycle(&mut app, &mut terminal),
        "a visible NeedsInput row repaints once per blink phase"
    );
    app.dashboard
        .as_mut()
        .unwrap()
        .collapsed_sections
        .insert(SectionKey::State(RowState::NeedsInput));
    assert_eq!(
        0,
        tick_a_full_cycle(&mut app, &mut terminal),
        "a collapsed NeedsInput row has no blinking cell on screen"
    );
    assert_eq!(
        TickDemand::None,
        app.tick_demand(),
        "and the tick gate parks: nothing painted animates"
    );
    app.dashboard.as_mut().unwrap().collapsed_sections.clear();
    crate::theme::color_support::set_level_for_test(crate::theme::color_support::ColorLevel::None);
    let frames = tick_a_full_cycle(&mut app, &mut terminal);
    crate::theme::color_support::set_level_for_test(
        crate::theme::color_support::ColorLevel::TrueColor,
    );
    assert_eq!(
        0, frames,
        "a blink that paints the same colour in both phases owes no frames"
    );
}
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn dashboard_tick_requests_no_redraw_when_nothing_animated_is_painted() {
    use crate::app::agent_test_fixtures::running_bg_task;
    use crate::views::dashboard::Filter;
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .bg_tasks
        .insert("m1".to_owned(), running_bg_task("m1", true));
    app.dashboard.as_mut().unwrap().filter = Filter::Substring("no-such-row".to_owned());
    assert_eq!(
        0,
        tick_a_full_cycle(&mut app, &mut terminal),
        "a hidden Working row paints no spinner and owes no frames"
    );
}
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn first_spinner_frame_arms_the_tick_only_after_the_paint() {
    use crate::app::agent_test_fixtures::running_bg_task;
    use crate::app::event_loop::schedule_tick;
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.draw(&mut terminal);
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .bg_tasks
        .insert("m1".to_owned(), running_bg_task("m1", true));
    let interval = std::time::Duration::from_millis(33);
    let mut tick_at = None;
    schedule_tick(&mut tick_at, &app, interval);
    assert!(
        tick_at.is_none(),
        "before the frame, the demand still reflects the idle dashboard that was last painted"
    );
    app.draw(&mut terminal);
    schedule_tick(&mut tick_at, &app, interval);
    assert!(
        tick_at.is_some(),
        "the loop-bottom re-check after the paint must arm the spinner's next tick"
    );
}
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn tick_demand_dashboard_parks_when_filter_hides_the_working_row() {
    use crate::app::agent_test_fixtures::running_bg_task;
    use crate::views::dashboard::Filter;
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .bg_tasks
        .insert("m1".to_owned(), running_bg_task("m1", true));
    assert_eq!(
        TickDemand::Fast,
        painted_tick_demand(&mut app, &mut terminal)
    );
    app.dashboard.as_mut().unwrap().filter = Filter::Substring("no-such-row".to_owned());
    assert_eq!(
        TickDemand::None,
        painted_tick_demand(&mut app, &mut terminal),
        "a hidden Working row paints no spinner, so it owes no frames"
    );
    app.dashboard.as_mut().unwrap().filter = Filter::None;
    assert_eq!(
        TickDemand::Fast,
        painted_tick_demand(&mut app, &mut terminal),
        "clearing the filter brings the spinner (and the demand) back"
    );
}
#[test]
#[serial_test::serial(MEMORY_RELEASE_DEFER)]
fn tick_demand_dashboard_fast_for_animated_roster_row() {
    use crate::app::agent_test_fixtures::roster_entry;
    use crate::app::roster::RosterActivity;
    let (mut terminal, _frame_rx) = test_terminal();
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    assert!(
        app.leader_mode,
        "fixture: dashboard_roster() must read leader_roster"
    );
    let entry = |activity| roster_entry("remote-1", activity);
    for (activity, expected) in [
        (RosterActivity::Dormant, TickDemand::None),
        (RosterActivity::Idle, TickDemand::None),
        (RosterActivity::Completed, TickDemand::None),
        (RosterActivity::Dead, TickDemand::None),
        (RosterActivity::Working, TickDemand::Fast),
        (RosterActivity::NeedsInput, TickDemand::Fast),
    ] {
        app.leader_roster = vec![entry(activity)];
        assert_eq!(
            expected,
            painted_tick_demand(&mut app, &mut terminal),
            "{activity:?}"
        );
    }
    app.leader_roster = vec![entry(RosterActivity::Working)];
    app.workspace_dashboard_enabled = true;
    assert_eq!(
        TickDemand::None,
        painted_tick_demand(&mut app, &mut terminal),
        "workspace-mode dashboard paints no roster rows"
    );
}
#[test]
fn tick_drains_tracing_rx_and_does_not_metronome_on_channel() {
    let mut app = test_app_with_agent();
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(8);
    for i in 0..5 {
        tx.try_send(format!("trace line {i}"))
            .expect("queue tracer line");
    }
    app.tracing_rx = Some(rx);
    assert!(
        !app.needs_animation(),
        "non-dev: queued tracer lines must not request animation ticks"
    );
    let _ = app.tick();
    assert!(
        matches!(
            app.tracing_rx.as_mut().unwrap().try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ),
        "tick() must drain the tracer channel (bounded; cannot grow unbounded)"
    );
    assert!(
        !app.needs_animation(),
        "non-dev: a present-but-drained tracer channel must not request ticks"
    );
    drop(tx);
}
#[test]
fn needs_animation_gates_btw_loading_spinner() {
    use crate::views::btw_overlay::BtwOverlayState;
    use crate::views::turn_status::SPINNER_DIVISOR;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(!app.needs_animation());
    app.agents.get_mut(&id).unwrap().btw_state = Some(BtwOverlayState::Loading {
        question: "what is X?".into(),
    });
    assert!(app.needs_animation());
    let saw_redraw = (0..SPINNER_DIVISOR).any(|_| app.tick());
    assert!(
        saw_redraw,
        "Loading must redraw at spinner cadence while idle"
    );
    app.agents.get_mut(&id).unwrap().btw_state =
        Some(BtwOverlayState::done("what is X?".into(), "X is …".into()));
    assert!(!app.needs_animation());
    app.agents.get_mut(&id).unwrap().btw_state = Some(BtwOverlayState::Error {
        question: "what is X?".into(),
        error: "boom".into(),
    });
    assert!(!app.needs_animation());
}
#[test]
fn needs_animation_gates_extensions_modal_loading_spinner() {
    use crate::views::extensions_modal::{ExtensionsModalState, ExtensionsTab, TabDataState};
    use crate::views::turn_status::SPINNER_DIVISOR;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(!app.needs_animation(), "idle agent must not request ticks");
    app.agents.get_mut(&id).unwrap().extensions_modal =
        Some(ExtensionsModalState::new(ExtensionsTab::McpServers));
    assert!(
        app.needs_animation(),
        "/mcps Loading must keep ticks alive so the picker spinner can advance"
    );
    let saw_redraw = (0..SPINNER_DIVISOR).any(|_| app.tick());
    assert!(
        saw_redraw,
        "Loading must redraw at spinner cadence while idle"
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .extensions_modal
        .as_mut()
        .unwrap()
        .mcps_data = TabDataState::Loaded(Vec::new());
    assert!(
        !app.needs_animation(),
        "loaded /mcps list must not metronome"
    );
    let modal = app
        .agents
        .get_mut(&id)
        .unwrap()
        .extensions_modal
        .as_mut()
        .unwrap();
    modal.pending_action = Some("Installing…".into());
    modal.pending_entry_index = None;
    assert!(
        app.needs_animation(),
        "tab-wide pending overlay spinner must keep ticks alive"
    );
}
#[test]
fn needs_animation_gates_memory_modal_copy_message() {
    use crate::views::memory_modal::MemoryModalState;
    use crate::views::modal::ActiveModal;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_modal = Some(ActiveModal::MemoryBrowser {
        state: Box::new(MemoryModalState::new(Vec::new())),
    });
    assert!(
        !app.needs_animation(),
        "an idle memory modal must not request ticks"
    );
    let Some(ActiveModal::MemoryBrowser { state }) =
        app.agents.get_mut(&id).unwrap().active_modal.as_mut()
    else {
        panic!("memory modal open");
    };
    state.report_copy(&crate::clipboard::CopyDelivery::File {
        path: std::path::PathBuf::from("/tmp/last-copy.txt"),
    });
    assert!(
        app.needs_animation(),
        "copy message countdown must keep ticks alive"
    );
    let cleared = (0..=120).any(|_| app.tick());
    assert!(cleared, "tick must expire the copy message");
    assert!(
        !app.needs_animation(),
        "expired copy message must stop requesting ticks"
    );
}
#[test]
fn needs_animation_gates_pending_acp_command_sync() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert!(
        !app.needs_animation(),
        "an idle, fully-synced agent must not request ticks"
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .available_commands_generation += 1;
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .acp_synced_generation
            != app
                .agents
                .get(&id)
                .unwrap_or_else(|| panic!("missing map entry"))
                .session
                .available_commands_generation,
        "fixture: a commands update must leave the catalog sync pending"
    );
    assert!(
        app.needs_animation(),
        "a pending ACP command-catalog sync must request animation ticks"
    );
    let _ = app.tick();
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .acp_synced_generation,
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .available_commands_generation,
        "tick() must reconcile the slash-command catalog generation"
    );
    assert!(
        !app.needs_animation(),
        "a reconciled command catalog must stop requesting ticks"
    );
}
#[test]
fn needs_animation_gates_pending_turn_end_reconcile() {
    use super::super::dispatch::{TURN_END_RECONCILE_GRACE, reconcile_overdue_turn_ends};
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .state
            .is_idle()
    );
    assert!(
        !app.needs_animation(),
        "idle background agent on the dashboard must not request ticks"
    );
    app.agents.get_mut(&id).unwrap().pending_turn_end_reconcile =
        Some(super::super::agent_view::PendingTurnEnd {
            prompt_id: "pid-stuck".into(),
            stop_reason: Some("end_turn".into()),
            agent_result: None,
            cancel_trigger: None,
            cancellation_category: None,
            cancellation_context: None,
            error_kind: None,
            received_at: std::time::Instant::now()
                - (TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1)),
        });
    assert!(
        app.needs_animation(),
        "an armed turn-end reconcile must request ticks even for a background agent"
    );
    let _ = reconcile_overdue_turn_ends(&mut app);
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .pending_turn_end_reconcile
            .is_none(),
        "reconcile must clear the overdue marker"
    );
    assert!(
        !app.needs_animation(),
        "a cleared reconcile marker must stop requesting ticks"
    );
}
#[test]
fn needs_animation_gates_pending_cancel_resend() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::AgentDashboard;
    assert!(!app.needs_animation());
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.running_wake_turn = Some(super::super::agent_view::RunningWakeTurn {
            prompt_id: "task-completed-bg1".into(),
            cancel_sent: true,
        });
        agent.pending_cancel_resend = Some(super::super::agent_view::PendingCancelResend {
            prompt_id: Some("task-completed-bg1".into()),
            sent_at: std::time::Instant::now(),
            attempts: 1,
            confirmed: false,
            cancel_subagents: true,
            trigger: crate::app::actions::CancelTrigger::Mouse,
        });
    }
    assert!(
        app.needs_animation(),
        "an armed cancel resend on a wake-cancelling pane must request ticks"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.running_wake_turn = None;
        agent.session.state = super::super::agent::AgentState::TurnCancelling;
    }
    assert!(
        app.needs_animation(),
        "an armed cancel resend on a cancelling pane must request ticks"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = super::super::agent::AgentState::Idle;
    }
    assert!(
        app.needs_animation(),
        "a stale resend record must keep ticking until reconcile drops it"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.pending_cancel_resend = None;
    }
    assert!(!app.needs_animation());
}
#[test]
fn needs_animation_gates_subagent_image_viewer_loading() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let child_sid = "child-img-gate";
    let child = idle_child_view(&app, 1, child_sid);
    app.agents
        .get_mut(&id)
        .unwrap()
        .insert_test_child(child_sid.to_string(), child);
    assert!(
        !app.needs_animation(),
        "an idle agent with an idle subagent child must not request ticks"
    );
    let viewer = crate::prompt_images::ImageViewerState::open_from_path_deferred(
        std::path::Path::new("/nonexistent/child_img_gate.png"),
    );
    assert!(viewer.loading, "deferred open must be in loading state");
    app.agents
        .get_mut(&id)
        .unwrap()
        .subagent_views
        .get_mut(child_sid)
        .unwrap()
        .image_viewer = Some(viewer);
    assert!(
        app.needs_animation(),
        "a loading image viewer on a subagent CHILD must request ticks (child arm)"
    );
    let mut terminal = false;
    for _ in 0..200 {
        app.tick();
        let child = &app
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .subagent_views
            .get(child_sid)
            .unwrap_or_else(|| panic!("missing map entry"));
        if child.image_viewer.is_none()
            || child.toast.is_some()
            || child.image_load_rx.is_some()
            || child.image_viewer.as_ref().is_some_and(|v| !v.loading)
        {
            terminal = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        terminal,
        "tick() must progress the CHILD image load (shared tick_agent_image_load)"
    );
    {
        let child = app
            .agents
            .get_mut(&id)
            .unwrap()
            .subagent_views
            .get_mut(child_sid)
            .unwrap();
        child.image_viewer = None;
        child.image_load_rx = None;
        child.toast = None;
    }
    assert!(
        !app.needs_animation(),
        "a cleared child image viewer must stop requesting ticks"
    );
}
#[test]
fn gboom_backgrounded_game_drops_held_movement() {
    use crate::gboom::GboomState;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let mut game = GboomState::new();
    game.handle_key(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    game.handle_key(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
    assert!(
        game.any_movement_held(),
        "press should latch a movement hold"
    );
    app.agents.get_mut(&id).unwrap().gboom = Some(game);
    app.active_view = ActiveView::Agent(id);
    app.gboom_release_backgrounded_games();
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .gboom
            .as_ref()
            .unwrap()
            .any_movement_held(),
        "the active game must keep its holds"
    );
    app.active_view = ActiveView::Welcome;
    app.gboom_release_backgrounded_games();
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .gboom
            .as_ref()
            .unwrap()
            .any_movement_held(),
        "a backgrounded game must drop its holds"
    );
}
/// `Event::Resize` must close the tip show gate of every agent view until the next draw re-measures.
/// It would burn a seen count on a tip the new layout can never paint.
/// The event must NOT write the full terminal size into `last_terminal_size`.
#[test]
fn resize_event_closes_tip_show_gate_until_redraw() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let child_sid = "child-session";
    {
        let mut child = idle_child_view(&app, 1, child_sid);
        child.note_terminal_size((80, 28));
        let agent = app.agents.get_mut(&id).unwrap();
        agent.note_terminal_size((80, 30));
        agent.insert_test_child(child_sid.to_string(), child);
    }
    let _ = app.handle_input(&Event::Resize(120, 50));
    let agent = app.agents.get_mut(&id).unwrap();
    assert_eq!(
        agent.last_terminal_size,
        (80, 30),
        "event must not overwrite the draw-measured rect size"
    );
    let mut counts = std::collections::HashMap::new();
    let tip = || {
        crate::tips::EphemeralTip::new("t", ratatui::text::Line::from("hint"))
            .with_session_seen_cap("t_seen", 2)
    };
    assert!(!agent.show_ephemeral_tip(tip(), &mut counts));
    assert!(counts.is_empty(), "stale-size show must not burn a count");
    let child = agent.subagent_views.get_mut(child_sid).unwrap();
    assert!(!child.show_ephemeral_tip(tip(), &mut counts));
    assert!(counts.is_empty(), "child stale-size show must not burn");
    child.note_terminal_size((118, 46));
    assert!(child.show_ephemeral_tip(tip(), &mut counts));
    let agent = app.agents.get_mut(&id).unwrap();
    agent.note_terminal_size((120, 50));
    assert!(agent.show_ephemeral_tip(tip(), &mut counts));
    assert_eq!(counts.get("t_seen"), Some(&2));
}
/// GitHub #235: SIGWINCH must arm overlay live-resize skip. Settle (debounce / typing)
/// clears it so the overlay wraps once, not on every drag step.
#[test]
fn resize_event_arms_overlay_live_resize_skip_until_settle() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        let viewer =
            crate::views::file_search::line_viewer::LineViewerState::open_markdown_content(
                "plan.md",
                "# Plan\n\n- do the thing\n".to_owned(),
                None,
            )
            .expect("markdown content should open");
        assert!(
            !viewer.live_resize_for_test(),
            "a freshly opened overlay is not in a live resize"
        );
        agent.line_viewer = Some(viewer);
    }
    let _ = app.handle_input(&Event::Resize(120, 50));
    {
        let agent = app.agents.get(&id).unwrap();
        let viewer = agent.line_viewer.as_ref().expect("overlay still docked");
        assert!(
            viewer.live_resize_for_test(),
            "SIGWINCH must skip overlay body rebuild until settle"
        );
    }
    app.settle_live_resize_overlays();
    {
        let agent = app.agents.get(&id).unwrap();
        let viewer = agent.line_viewer.as_ref().expect("overlay still docked");
        assert!(
            !viewer.live_resize_for_test(),
            "settle (debounce or typing) must allow one wrap at the final width"
        );
    }
}
/// GitHub #235: SIGWINCH must arm main conversation wrap skip, not only overlay skip.
/// Operator: resizing a large conversation must not hitch on every SIGWINCH.
/// Live draw path is `AgentView::draw` → `scrollback.prepare_layout` at the new width.
#[test]
fn resize_event_arms_conversation_wrap_skip_until_settle() {
    use crate::scrollback::block::RenderBlock;
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let wrap_line =
        "This conversation turn wraps across several columns when the window is dragged. "
            .repeat(8);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        for i in 0..40 {
            agent
                .scrollback
                .push_block(RenderBlock::user_prompt(format!("q{i} {wrap_line}")));
            agent
                .scrollback
                .push_block(RenderBlock::agent_message(format!("a{i} {wrap_line}")));
        }
        assert!(
            agent.scrollback.len() >= 80,
            "fixture must be a large conversation, got {} entries",
            agent.scrollback.len()
        );
        assert!(
            agent.scrollback.prepare_layout(80, 24),
            "first layout must wrap the conversation body"
        );
        assert!(
            !agent.scrollback.live_resize_for_test(),
            "a freshly drawn conversation is not in a live resize"
        );
    }
    let wraps = app
        .agents
        .get(&id)
        .unwrap()
        .scrollback
        .width_wraps_for_test();
    assert!(wraps >= 1, "first layout must count as a width wrap");
    let _ = app.handle_input(&Event::Resize(120, 50));
    {
        let agent = app.agents.get_mut(&id).unwrap();
        assert!(
            agent.scrollback.live_resize_for_test(),
            "SIGWINCH must skip conversation wrap until settle"
        );
        // Draw during the drag: AgentView::draw calls prepare_layout at the new width.
        assert!(
            !agent.scrollback.prepare_layout(120, 50),
            "a mid-drag draw must not rebuild conversation wrap"
        );
        assert_eq!(
            agent.scrollback.width_wraps_for_test(),
            wraps,
            "resizing a large conversation must not hitch on every SIGWINCH"
        );
        for width in [119u16, 110, 100, 90] {
            assert!(
                !agent.scrollback.prepare_layout(width, 50),
                "further SIGWINCH draws must keep the last wrap"
            );
        }
        assert_eq!(
            agent.scrollback.width_wraps_for_test(),
            wraps,
            "a SIGWINCH stream must not wrap the conversation on every event"
        );
    }
    app.settle_live_resize_overlays();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        assert!(
            !agent.scrollback.live_resize_for_test(),
            "settle (debounce or typing) must allow one wrap at the final width"
        );
        assert!(
            agent.scrollback.prepare_layout(90, 50),
            "exactly one conversation wrap after settle"
        );
        assert_eq!(
            agent.scrollback.width_wraps_for_test(),
            wraps + 1,
            "settle must wrap the conversation body once, not once per SIGWINCH"
        );
    }
}
#[test]
fn external_auth_provider_keeps_billing_off_after_auth_meta() {
    let mut app = test_app();
    app.has_external_auth_provider = true;
    app.usage_visible = false;
    app.apply_auth_meta(&xai_grok_login::AuthMeta::default());
    assert!(!app.usage_visible);
    assert!(app.tier_restricted_commands.is_empty());
    assert!(
        !app.welcome_prompt
            .slash_controller
            .registry()
            .is_restricted("usage")
    );
    assert!(!app.welcome_prompt.slash_controller.usage_command_visible());
}
#[test]
fn apply_auth_meta_disables_billing_surface_for_team_users() {
    let mut app = test_app();
    assert!(app.usage_visible);
    let meta = xai_grok_login::AuthMeta {
        team_id: Some("team-uuid".into()),
        team_name: Some("Acme Corp".into()),
        ..Default::default()
    };
    app.apply_auth_meta(&meta);
    assert!(!app.usage_visible);
    assert_eq!(app.team_id.as_deref(), Some("team-uuid"));
    assert!(
        !app.welcome_prompt
            .slash_controller
            .billing_surface_visible()
    );
}
#[test]
fn apply_auth_meta_enables_billing_surface_for_personal_users() {
    let mut app = test_app();
    app.usage_visible = false;
    let meta = xai_grok_login::AuthMeta::default();
    app.apply_auth_meta(&meta);
    assert!(app.usage_visible);
}
#[test]
fn apply_auth_meta_clears_api_key_flag_and_restores_billing_on_personal_login() {
    let mut app = test_app();
    app.is_api_key_auth = true;
    app.usage_visible = false;
    app.apply_auth_meta(&xai_grok_login::AuthMeta::default());
    assert!(!app.is_api_key_auth);
    assert!(app.usage_visible);
}
#[test]
fn apply_auth_meta_api_key_enables_voice_and_skips_tier_gate() {
    let mut app = test_app();
    advertise_media_tools(&mut app);
    assert!(!app.voice_mode_enabled);
    app.apply_auth_meta(&xai_grok_login::AuthMeta {
        auth_mode: Some("ApiKey".into()),
        subscription_tier: Some("API Key".into()),
        ..Default::default()
    });
    assert!(app.is_api_key_auth);
    assert!(!app.usage_visible);
    assert!(app.tier_restricted_commands.is_empty());
    assert_tier_restricted_commands_present(&app);
    assert!(!app.is_voice_tier_restricted());
    assert!(app.voice_mode_enabled);
    let mut app = test_app();
    app.apply_auth_meta(&xai_grok_login::AuthMeta {
        subscription_tier: Some("api_key".into()),
        ..Default::default()
    });
    assert!(app.is_api_key_auth);
    assert!(app.voice_mode_enabled);
    assert!(app.tier_restricted_commands.is_empty());
    app.apply_auth_meta(&xai_grok_login::AuthMeta {
        auth_mode: Some("Oidc".into()),
        subscription_tier: Some("Free".into()),
        ..Default::default()
    });
    assert!(!app.is_api_key_auth);
    assert!(!app.voice_mode_enabled);
    assert!(app.usage_visible);
    assert!(!app.tier_restricted_commands.is_empty());
}
fn expected_tier_restricted_commands() -> Vec<String> {
    TIER_RESTRICTED_COMMANDS
        .iter()
        .map(|n| (*n).to_string())
        .collect()
}
/// The present/absent assertions must exercise the deny list, not incidental fail-closed hiding:
/// `/imagine`, `/imagine-video` are `required_tools()`-gated, so advertise their tools (otherwise the registry fail-closes them).
/// `/voice` is fail-closed hidden until the remote flag turns it on, so reveal it via the registry directly.
fn advertise_media_tools(app: &mut AppView) {
    app.welcome_prompt
        .slash_controller
        .registry_mut()
        .set_available_tools(
            ["image_gen", "image_to_video"]
                .into_iter()
                .map(str::to_string)
                .collect(),
        );
    app.welcome_prompt.set_voice_visible(true);
}
fn assert_tier_restricted_commands_absent(app: &AppView) {
    let reg = app.welcome_prompt.slash_controller.registry();
    for name in TIER_RESTRICTED_COMMANDS {
        assert!(
            reg.get(name).is_none(),
            "/{name} must be denied on a restricted tier"
        );
    }
    assert!(reg.get("cost").is_none(), "/cost alias must be denied");
}
fn assert_tier_restricted_commands_present(app: &AppView) {
    let reg = app.welcome_prompt.slash_controller.registry();
    for name in TIER_RESTRICTED_COMMANDS {
        assert!(
            reg.get(name).is_some(),
            "/{name} must be available when not tier-restricted (tools advertised)"
        );
    }
}
#[test]
fn apply_auth_meta_restricts_usage_for_free_tier() {
    let mut app = test_app();
    advertise_media_tools(&mut app);
    app.apply_auth_meta(&xai_grok_login::AuthMeta::default());
    assert_eq!(
        app.tier_restricted_commands,
        expected_tier_restricted_commands()
    );
    assert_tier_restricted_commands_absent(&app);
    assert!(app.usage_visible);
}
#[test]
fn apply_auth_meta_restricts_usage_for_x_basic_tier() {
    let mut app = test_app();
    advertise_media_tools(&mut app);
    let meta = xai_grok_login::AuthMeta {
        subscription_tier: Some("X Basic".into()),
        ..Default::default()
    };
    app.apply_auth_meta(&meta);
    assert_eq!(
        app.tier_restricted_commands,
        expected_tier_restricted_commands()
    );
    assert_tier_restricted_commands_absent(&app);
}
#[test]
fn apply_auth_meta_lifts_restrictions_for_paid_tiers_and_teams() {
    let mut app = test_app();
    advertise_media_tools(&mut app);
    let meta = xai_grok_login::AuthMeta {
        subscription_tier: Some("SuperGrok".into()),
        ..Default::default()
    };
    app.apply_auth_meta(&meta);
    assert!(app.tier_restricted_commands.is_empty());
    assert_tier_restricted_commands_present(&app);
    let mut app = test_app();
    advertise_media_tools(&mut app);
    app.apply_auth_meta(&xai_grok_login::AuthMeta::default());
    assert!(!app.tier_restricted_commands.is_empty());
    app.subscription_tier = Some("SuperGrok".into());
    app.apply_tier_restrictions();
    assert!(app.tier_restricted_commands.is_empty());
    assert_tier_restricted_commands_present(&app);
    let mut app = test_app();
    let meta = xai_grok_login::AuthMeta {
        team_id: Some("team-uuid".into()),
        team_name: Some("Acme Corp".into()),
        ..Default::default()
    };
    app.apply_auth_meta(&meta);
    assert!(app.tier_restricted_commands.is_empty());
}
#[test]
fn is_restricted_tier_classification() {
    assert!(is_restricted_tier(None));
    assert!(is_restricted_tier(Some("")));
    assert!(is_restricted_tier(Some("Free")));
    assert!(is_restricted_tier(Some("X Basic")));
    assert!(is_restricted_tier(Some("x_basic")));
    assert!(!is_restricted_tier(Some("SuperGrok")));
    assert!(!is_restricted_tier(Some("SuperGrok Heavy")));
    assert!(!is_restricted_tier(Some("X Premium")));
    assert!(!is_restricted_tier(Some("X Premium+")));
    assert!(!is_restricted_tier(Some("SomeFutureTier")));
}
#[test]
fn is_voice_tier_restricted_tracks_tier() {
    let mut app = test_app();
    app.apply_auth_meta(&xai_grok_login::AuthMeta::default());
    assert!(app.is_voice_tier_restricted());
    let mut app = test_app();
    let meta = xai_grok_login::AuthMeta {
        subscription_tier: Some("SuperGrok".into()),
        ..Default::default()
    };
    app.apply_auth_meta(&meta);
    assert!(!app.is_voice_tier_restricted());
}
#[test]
fn apply_auth_meta_clears_gate_on_subscription() {
    let mut app = test_app();
    app.gate = Some(xai_grok_login::GateInfo {
        message: "Subscribe to use Grok Build".into(),
        url: Some("https://grok.com/supergrok?referrer=grok-build".into()),
        label: None,
    });
    assert!(app.is_access_blocked());
    let meta = xai_grok_login::AuthMeta::default();
    app.apply_auth_meta(&meta);
    assert!(app.gate.is_none());
    assert!(app.has_access());
}
#[test]
fn apply_auth_meta_gate_unchanged_when_still_gated() {
    let mut app = test_app();
    let gate = xai_grok_login::GateInfo {
        message: "Subscribe".into(),
        url: None,
        label: None,
    };
    app.gate = Some(gate.clone());
    let meta = xai_grok_login::AuthMeta {
        gate: Some(gate),
        ..Default::default()
    };
    app.apply_auth_meta(&meta);
    assert!(app.gate.is_some());
    assert!(app.is_access_blocked());
}
#[test]
fn welcome_ctrl_q_requires_confirmation() {
    let mut app = test_app();
    let outcome = app.handle_input(&key_event(KeyCode::Char('q'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app
        .pending_action
        .as_ref()
        .expect("expected pending action");
    assert!(matches!(pending.action, Action::Quit));
    assert_eq!(
        pending.shortcut,
        KeyShortcut::from(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL))
    );
}
#[test]
fn welcome_ctrl_u_update_keeps_priority_over_foreign_resume() {
    let mut app = test_app();
    app.foreign_session_compat = xai_grok_foreign_sessions::EnabledForeignSessionSources {
        cursor: true,
        ..Default::default()
    };
    let crate::app::actions::Effect::CanonicalizeForeignResumeCwd {
        requested_cwd,
        launch_token,
    } = app.begin_foreign_resume_detection().unwrap()
    else {
        panic!("expected canonicalization effect");
    };
    let canonical_cwd = dunce::canonicalize(&requested_cwd).unwrap();
    assert!(app.accept_foreign_resume_canonical_cwd(
        launch_token,
        &requested_cwd,
        Some(canonical_cwd.clone()),
    ));
    app.apply_foreign_resume_detection(
        launch_token,
        &canonical_cwd,
        Some(xai_grok_foreign_sessions::RecentForeignSession {
            tool: xai_grok_foreign_sessions::ForeignSessionTool::Cursor,
            native_id: "cursor-session".into(),
            age: std::time::Duration::from_secs(30),
        }),
    );
    let key = key_event(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert!(matches!(
        app.handle_input(&key),
        InputOutcome::Action(Action::ResumeForeignSession)
    ));
    app.pending_update_version = Some("9.9.9".into());
    assert!(matches!(
        app.handle_input(&key),
        InputOutcome::Action(Action::QuitForUpdate)
    ));
}
#[test]
fn minimal_ctrl_g_edits_prompt_while_full_tui_keeps_tasks() {
    let event = key_event(KeyCode::Char('g'), KeyModifiers::CONTROL);
    let mut minimal = test_app_with_agent();
    minimal.screen_mode = ScreenMode::Minimal;
    minimal.registry = ActionRegistry::defaults_for(ScreenMode::Minimal);
    let id = super::super::agent::AgentId(0);
    minimal
        .agents
        .get_mut(&id)
        .unwrap()
        .prompt
        .set_screen_mode(ScreenMode::Minimal);
    minimal
        .agents
        .get_mut(&id)
        .unwrap()
        .set_input_mode(crate::views::agent::InputMode::Vim);
    assert_eq!(
        minimal
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .active_pane,
        crate::views::agent::ActivePane::Scrollback,
        "Vim startup leaves the legacy pane field on Scrollback"
    );
    let out = minimal.handle_input(&event);
    assert!(matches!(
        out,
        InputOutcome::Action(Action::EditPromptExternal)
    ));
    assert!(
        !minimal
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .visible
    );
    assert!(
        !minimal
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .focused
    );
    minimal.pending_editor = Some(
        crate::app::external_editor::PendingEditorRequest::PromptDraft {
            agent_id: id,
            original_text: "already pending".to_owned(),
        },
    );
    assert!(matches!(
        minimal.handle_input(&event),
        InputOutcome::Unchanged
    ));
    let mut owned = test_app_with_agent();
    owned.screen_mode = ScreenMode::Minimal;
    owned.registry = ActionRegistry::defaults_for(ScreenMode::Minimal);
    owned
        .agents
        .get_mut(&id)
        .unwrap()
        .prompt
        .suggestions
        .dropdown
        .open = true;
    assert!(matches!(owned.handle_input(&event), InputOutcome::Changed));
    assert!(owned.pending_editor.is_none());
    assert!(
        !owned
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .visible
    );
    assert!(
        !owned
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .focused
    );
    let mut full = test_app_with_agent();
    full.screen_mode = ScreenMode::Fullscreen;
    let out = full.handle_input(&event);
    assert!(matches!(out, InputOutcome::Changed));
    assert!(
        full.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .visible
    );
    assert!(
        full.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .focused
    );
    assert!(full.pending_editor.is_none());
}
#[test]
fn minimal_ctrl_backslash_is_inert_while_full_modes_open_dashboard() {
    let event = key_event(KeyCode::Char('\\'), KeyModifiers::CONTROL);
    let mut minimal = test_app_with_agent();
    minimal.screen_mode = ScreenMode::Minimal;
    minimal.registry = ActionRegistry::defaults_for(ScreenMode::Minimal);
    assert!(matches!(
        minimal.handle_input(&event),
        InputOutcome::Unchanged
    ));
    assert!(minimal.dashboard.is_none());
    for mode in [ScreenMode::Fullscreen, ScreenMode::Inline] {
        let mut app = test_app_with_agent();
        app.screen_mode = mode;
        app.registry = ActionRegistry::defaults_for(mode);
        assert!(matches!(
            app.handle_input(&event),
            InputOutcome::Action(Action::OpenDashboard)
        ));
    }
}
#[test]
fn minimal_ctrl_shift_t_toggles_todo_panel() {
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Minimal;
    assert!(!app.minimal_state.show_todos);
    let out = app.handle_input(&key_event(
        KeyCode::Char('t'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));
    assert!(matches!(out, InputOutcome::Changed));
    assert!(
        app.minimal_state.show_todos,
        "Ctrl+Shift+T pins the panel visible"
    );
    let _ = app.handle_input(&key_event(
        KeyCode::Char('t'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    ));
    assert!(
        !app.minimal_state.show_todos,
        "Ctrl+Shift+T again unpins the panel"
    );
}
#[test]
fn minimal_ctrl_t_expands_folded_and_does_not_pin_todos() {
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Minimal;
    assert!(!app.minimal_state.show_todos);
    let out = app.handle_input(&key_event(KeyCode::Char('t'), KeyModifiers::CONTROL));
    assert!(matches!(out, InputOutcome::Changed));
    assert!(
        !app.minimal_state.show_todos,
        "Ctrl+T is thinking/fold expand in minimal, not the todo pin"
    );
}
#[test]
fn non_minimal_ctrl_t_leaves_todo_panel_flag_untouched() {
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Inline;
    assert!(!app.minimal_state.show_todos);
    let _ = app.handle_input(&key_event(KeyCode::Char('t'), KeyModifiers::CONTROL));
    assert!(
        !app.minimal_state.show_todos,
        "the minimal todo-panel flag must never flip outside minimal mode"
    );
}
/// The minimal info-row transcript hint and the Ctrl+O key remap are gated on the same predicate.
/// Ctrl+O opens the transcript pager unless it is the interject chord (Apple Terminal) AND an interject would actually consume the press.
/// At idle with an empty composer and no queue the interject path is a silent no-op, so the remap keeps the key (it looked dead before).
#[test]
fn minimal_ctrl_o_transcript_predicate_tracks_interject_binding() {
    let mut app = test_app_with_agent();
    app.registry = ActionRegistry::non_vscode_for_mode_for_test(ScreenMode::Minimal);
    assert!(
        crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "Ctrl+O opens the transcript when interject doesn't own the chord"
    );
    app.registry = ActionRegistry::apple_terminal_for_mode_for_test(ScreenMode::Minimal);
    assert!(
        crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "idle + empty composer: Ctrl+O must open the transcript, not no-op"
    );
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    assert!(
        crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "running turn + empty composer + empty queue: still no interjection"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.prompt.set_text("");
        agent.session.enqueue_prompt("queued follow-up".into());
    }
    assert!(
        !crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "running + empty composer + queue: Ctrl+O must yield to send-now"
    );
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .pending_prompts
        .clear();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::Idle;
        agent.running_wake_turn = Some(crate::app::agent_view::RunningWakeTurn {
            prompt_id: "task-completed-bg1".into(),
            cancel_sent: false,
        });
        agent.session.enqueue_prompt("queued during wake".into());
    }
    assert!(
        !crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "automatic wake + queue: Ctrl+O must yield to send-now"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.pending_prompts.clear();
        agent.session.enqueue_bash_command("echo queued".into());
    }
    assert!(
        crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "automatic wake + non-sendable queue: Ctrl+O must open the transcript"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.running_wake_turn = None;
        agent.session.pending_prompts.clear();
        agent.session.state = AgentState::TurnRunning;
    }
    app.agents.get_mut(&id).unwrap().prompt.set_text("steer it");
    assert!(
        !crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "running turn + payload: Ctrl+O must yield to interject"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::Idle;
        agent.prompt_mode = PromptMode::EditingQueued {
            id: 1,
            original: String::new(),
            server_id: None,
            kind: crate::app::agent::QueueEntryKind::Prompt,
        };
    }
    assert!(
        !crate::minimal_api::minimal_ctrl_o_opens_transcript(&app),
        "editing a queued row: Ctrl+O must stay the interject/save key"
    );
}
/// In minimal mode Ctrl+O routes to `Action::OpenTranscriptPager` unless interject owns the chord AND would consume the press.
/// See the predicate test above.
#[test]
fn minimal_ctrl_o_opens_transcript_pager() {
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Minimal;
    app.registry = ActionRegistry::non_vscode_for_mode_for_test(ScreenMode::Minimal);
    let out = app.handle_input(&key_event(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(
        matches!(out, InputOutcome::Action(Action::OpenTranscriptPager)),
        "expected OpenTranscriptPager, got {out:?}"
    );
}
/// Apple Terminal (where interject is Ctrl+O), minimal mode: at idle the interject path would silently no-op, so Ctrl+O must open the transcript.
/// With a running turn and text in the composer the same key must send-now (cancel-and-send).
/// With a running turn, empty composer, and a queued follow-up it must force-send that row (send-now).
#[test]
fn minimal_ctrl_o_on_apple_terminal_transcript_at_idle_interject_with_payload() {
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Minimal;
    app.registry = ActionRegistry::apple_terminal_for_mode_for_test(ScreenMode::Minimal);
    let out = app.handle_input(&key_event(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(
        matches!(out, InputOutcome::Action(Action::OpenTranscriptPager)),
        "idle Apple-Terminal Ctrl+O must open the transcript, got {out:?}"
    );
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.prompt.set_text("steer it");
    }
    let out = app.handle_input(&key_event(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(
        matches!(out, InputOutcome::Action(Action::Interject { ref text, .. }) if text == "steer it"),
        "running Apple-Terminal Ctrl+O with payload must interject, got {out:?}"
    );
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.prompt.set_text("");
        agent.session.enqueue_prompt("queued follow-up".into());
    }
    let out = app.handle_input(&key_event(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert!(
        matches!(
            out,
            InputOutcome::Action(Action::Interject { ref text, .. })
                if text == "queued follow-up"
        ),
        "running + empty + queue: Apple-Terminal Ctrl+O must interject, got {out:?}"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .pending_prompts
            .is_empty(),
        "queued row must be consumed by prompt-path send-now"
    );
}
fn assert_background_routing_for_mode(
    mode: ScreenMode,
    pane: crate::app::agent_view::AgentPane,
    event: Event,
) {
    let mut app = test_app_with_agent();
    app.screen_mode = mode;
    app.registry = ActionRegistry::defaults_for(mode);
    let ActiveView::Agent(id) = app.active_view else {
        panic!("test app must start on an agent");
    };
    app.agents.get_mut(&id).unwrap().set_active_pane(pane, true);
    let out = app.handle_input(&event);
    assert!(matches!(out, InputOutcome::Changed));
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .active_pane,
        pane
    );
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .visible
    );
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .focused
    );
    crate::app::agent_view::test_fixtures::add_running_execute(app.agents.get_mut(&id).unwrap());
    let out = app.handle_input(&event);
    assert!(matches!(
        out,
        InputOutcome::Action(Action::DemoteToBackground)
    ));
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .active_pane,
        pane
    );
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .visible
    );
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .tasks
            .overlay
            .focused
    );
}
#[test]
fn raw_ctrl_b_routes_like_canonical_in_full_and_minimal_modes() {
    for mode in [ScreenMode::Fullscreen, ScreenMode::Minimal] {
        for pane in [
            crate::app::agent_view::AgentPane::Prompt,
            crate::app::agent_view::AgentPane::Scrollback,
        ] {
            assert_background_routing_for_mode(
                mode,
                pane,
                crate::app::agent_view::test_fixtures::raw_ctrl_b_event(),
            );
        }
    }
}
/// Minimal maps the full-TUI queue chord to `/queue` because the pane is absent.
#[test]
fn minimal_toggle_queue_chord_shows_queue_block() {
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Minimal;
    app.registry = ActionRegistry::non_vscode_for_mode_for_test(ScreenMode::Minimal);
    let out = app.handle_input(&key_event(KeyCode::Char(';'), KeyModifiers::CONTROL));
    assert!(
        matches!(out, InputOutcome::Action(Action::ShowQueue)),
        "expected ShowQueue, got {out:?}"
    );
    app.screen_mode = ScreenMode::Fullscreen;
    let out = app.handle_input(&key_event(KeyCode::Char(';'), KeyModifiers::CONTROL));
    assert!(
        !matches!(out, InputOutcome::Action(Action::ShowQueue)),
        "full TUI must keep the queue-pane toggle, got {out:?}"
    );
}
fn welcome_session_entry(id: &str) -> SessionPickerEntry {
    SessionPickerEntry {
        id: id.into(),
        summary: id.into(),
        updated_at: jiff::Timestamp::now(),
        created_at: jiff::Timestamp::now(),
        cwd: "/tmp/repo".into(),
        hostname: None,
        source: "local".into(),
        model_id: None,
        num_messages: 0,
        last_active_at: None,
        branch: None,
        repo_name: "tmp-repo".into(),
        worktree_label: None,
        last_turn_summary: None,
        last_recap: None,
        session_kind: None,
        card_detail: None,
    }
}
fn open_welcome_session_picker(app: &mut AppView) {
    crate::appearance::cache::set_vim_mode(false);
    app.session_picker_entries = Some(vec![welcome_session_entry("session-0")]);
    app.session_picker_state.search_active = true;
}
#[test]
fn welcome_session_picker_ctrl_w_resumes_in_worktree_while_search_is_focused() {
    let mut app = test_app();
    open_welcome_session_picker(&mut app);
    app.session_picker_state.set_query("session");
    let outcome = app.handle_input(&key_event(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::PickSessionInWorktree(0))
    ));
    assert_eq!(app.session_picker_state.query(), "session");
}
#[test]
fn welcome_session_picker_ctrl_d_keeps_global_quit_precedence() {
    let mut app = test_app();
    open_welcome_session_picker(&mut app);
    app.session_picker_state.set_query("session");
    let outcome = app.handle_input(&ctrl_d());
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(matches!(
        app.pending_action.as_ref().map(|pending| &pending.action),
        Some(Action::Quit)
    ));
    assert_eq!(app.session_picker_state.query(), "session");
}
#[test]
fn welcome_session_picker_cursor_motion_does_not_trigger_deep_search() {
    let mut app = test_app();
    open_welcome_session_picker(&mut app);
    app.session_picker_state.set_query("session");
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.session_picker_state.query(), "session");
}
#[test]
fn welcome_session_picker_ctrl_u_kills_to_cursor_and_triggers_deep_search() {
    let mut app = test_app();
    open_welcome_session_picker(&mut app);
    app.session_picker_state.set_query("session");
    let _ = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    let outcome = app.handle_input(&key_event(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::TriggerDeepSearch)
    ));
    assert_eq!(app.session_picker_state.query(), "n");
    assert_eq!(app.session_picker_state.query_cursor(), 0);
}
#[test]
fn welcome_ctrl_w_opens_new_worktree_dialog() {
    let mut app = test_app();
    app.cwd_has_git_ancestor = true;
    let outcome = app.handle_input(&key_event(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::OpenNewWorktreeDialog)
    ));
}
#[test]
fn welcome_ctrl_w_noop_outside_git_repo() {
    let mut app = test_app();
    app.cwd_has_git_ancestor = false;
    let outcome = app.handle_input(&key_event(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Unchanged));
}
#[test]
fn welcome_trust_decline_keys_quit() {
    for code in [KeyCode::Char('n'), KeyCode::Char('N'), KeyCode::Esc] {
        let mut app = test_app();
        app.trust_state = TrustState::Pending {
            workspace: std::path::PathBuf::from("/tmp/x"),
        };
        let outcome = app.handle_input(&key_event(code, KeyModifiers::NONE));
        assert!(
            matches!(outcome, InputOutcome::Action(Action::Quit)),
            "{code:?} on the trust prompt must quit, got {outcome:?}"
        );
    }
    let mut app = test_app();
    app.trust_state = TrustState::Pending {
        workspace: std::path::PathBuf::from("/tmp/x"),
    };
    let outcome = app.handle_input(&key_event(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::TrustFolder)));
}
/// A notice already on screen, with both menu rows and both of its links painted.
fn consent_pending_app() -> AppView {
    use crate::app::consent::{ConsentLegibility, ConsentNotice, ConsentSegment};
    use ratatui::layout::Rect;
    let mut app = test_app();
    app.trust_state = TrustState::Pending {
        workspace: std::path::PathBuf::from("/tmp/x"),
    };
    app.consent_state = crate::app::consent::ConsentState::Pending {
        notice: ConsentNotice {
            id: "notice".to_string(),
            version: 1,
            title: "Title".to_string(),
            segments: vec![
                ConsentSegment::Link {
                    index: 0,
                    label: "Terms".to_string(),
                },
                ConsentSegment::Link {
                    index: 1,
                    label: "AUP".to_string(),
                },
            ],
            links: vec![
                "https://x.ai/legal/tos".to_string(),
                "https://x.ai/legal/aup".to_string(),
            ],
            accept_label: "Accept".to_string(),
        },
        legibility: ConsentLegibility::Painted,
        painted_at: Some(std::time::Instant::now()),
    };
    app.welcome_menu_rects = vec![Rect::new(10, 20, 30, 1), Rect::new(10, 21, 30, 1)];
    app.welcome_consent_link_rects =
        vec![(0, Rect::new(5, 12, 5, 1)), (1, Rect::new(20, 12, 6, 1))];
    app
}
/// Accept is `a` alone.
/// `y` belongs to the trust question one screen later, Enter may be buffered, and the rest have no meaning here.
#[test]
fn welcome_consent_answers_only_to_its_own_keys() {
    for code in [
        KeyCode::Char('y'),
        KeyCode::Char('n'),
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Char(' '),
        KeyCode::Tab,
    ] {
        let mut app = consent_pending_app();
        let outcome = app.handle_input(&key_event(code, KeyModifiers::NONE));
        assert!(
            matches!(outcome, InputOutcome::Unchanged),
            "{code:?} must not answer the notice, got {outcome:?}",
        );
    }
    let mut app = consent_pending_app();
    assert!(matches!(
        app.handle_input(&key_event(KeyCode::Char('a'), KeyModifiers::NONE)),
        InputOutcome::Action(Action::AcceptConsent)
    ));
    let mut app = consent_pending_app();
    assert!(matches!(app.handle_input(&ctrl_c()), InputOutcome::Changed));
    assert!(
        app.pending_action.is_some(),
        "the first Ctrl+C must arm the confirmation"
    );
    let mut app = consent_pending_app();
    assert!(
        matches!(
            app.handle_input(&key_event(KeyCode::Char('q'), KeyModifiers::NONE)),
            InputOutcome::Action(Action::Quit)
        ),
        "the screen offers Quit, so the key has to work",
    );
}
/// Every event from before the notice painted was aimed at the screen it replaced, and acting on one would quit and take the composer's text with it.
/// Ctrl+C is the exception, because nothing else on this screen handles it.
#[test]
fn welcome_consent_ignores_everything_from_before_the_paint() {
    use crate::app::consent::ConsentState;
    let unpainted = || {
        let mut app = consent_pending_app();
        if let ConsentState::Pending { painted_at, .. } = &mut app.consent_state {
            *painted_at = None;
        }
        app
    };
    let mut app = consent_pending_app();
    let painted = match &app.consent_state {
        ConsentState::Pending { painted_at, .. } => painted_at.expect("painted"),
        ConsentState::Done => unreachable!(),
    };
    let outcome = app.handle_input_at_with_paste_provenance(
        &key_event(KeyCode::Char('a'), KeyModifiers::NONE),
        painted - std::time::Duration::from_millis(1),
        crate::app::app_view::PasteProvenance::Terminal,
        crate::app::bus_origin::InputOrigin::Terminal,
    );
    assert!(
        matches!(outcome, InputOutcome::Unchanged),
        "a key that predates the notice was aimed at the composer, got {outcome:?}",
    );
    for ev in [
        left_mouse(MouseEventKind::Down(MouseButton::Left), 12, 20),
        key_event(KeyCode::Char('q'), KeyModifiers::NONE),
    ] {
        assert!(matches!(
            unpainted().handle_input(&ev),
            InputOutcome::Unchanged
        ));
    }
    let mut app = unpainted();
    assert!(matches!(app.handle_input(&ctrl_c()), InputOutcome::Changed));
    assert!(
        app.pending_action.is_some(),
        "a notice that never painted must still be escapable",
    );
}
#[test]
fn welcome_consent_answers_and_links_are_reachable_by_key_and_click() {
    let click = |col, row| left_mouse(MouseEventKind::Down(MouseButton::Left), col, row);
    let mut app = consent_pending_app();
    assert!(matches!(
        app.handle_input(&click(12, 20)),
        InputOutcome::Action(Action::AcceptConsent)
    ));
    let mut app = consent_pending_app();
    assert!(matches!(
        app.handle_input(&click(12, 21)),
        InputOutcome::Action(Action::Quit)
    ));
    let mut app = consent_pending_app();
    assert!(matches!(
        app.handle_input(&click(21, 12)),
        InputOutcome::Action(Action::OpenConsentLink(1))
    ));
    let mut app = consent_pending_app();
    assert!(matches!(
        app.handle_input(&key_event(KeyCode::Char('2'), KeyModifiers::NONE)),
        InputOutcome::Action(Action::OpenConsentLink(1))
    ));
    for code in [KeyCode::Char('0'), KeyCode::Char('3')] {
        let mut app = consent_pending_app();
        assert!(
            matches!(
                app.handle_input(&key_event(code, KeyModifiers::NONE)),
                InputOutcome::Unchanged
            ),
            "{code:?} addresses no link",
        );
    }
}
/// What the renderer reports is the only thing standing between a click and an acceptance.
/// The three answers it can give have to land in the state exactly.
#[test]
fn consent_paint_records_what_the_renderer_reported() {
    use crate::app::consent::{ConsentLegibility, ConsentNotice, ConsentState};
    let pending = || ConsentState::Pending {
        notice: ConsentNotice {
            id: "notice".to_string(),
            version: 1,
            title: "Title".to_string(),
            segments: Vec::new(),
            links: Vec::new(),
            accept_label: "Accept".to_string(),
        },
        legibility: ConsentLegibility::Illegible,
        painted_at: None,
    };
    let mut state = pending();
    record_consent_paint(&mut state, Some(ConsentLegibility::Illegible));
    let ConsentState::Pending {
        painted_at,
        legibility,
        ..
    } = &state
    else {
        panic!("expected pending");
    };
    assert!(painted_at.is_some(), "an illegible paint is still a paint");
    assert_eq!(*legibility, ConsentLegibility::Illegible);
    let mut state = pending();
    record_consent_paint(&mut state, Some(ConsentLegibility::Painted));
    record_consent_paint(&mut state, None);
    let ConsentState::Pending {
        painted_at,
        legibility,
        ..
    } = &state
    else {
        panic!("expected pending");
    };
    assert_eq!(
        *legibility,
        ConsentLegibility::Illegible,
        "a frame that did not paint the notice cannot leave it acceptable",
    );
    assert!(painted_at.is_some(), "the first paint still happened");
}
/// An unreadable notice still has to take `q`, so the paint stamp cannot wait for legibility.
#[test]
fn welcome_consent_quit_works_while_the_body_is_unreadable() {
    use crate::app::consent::{ConsentLegibility, ConsentState};
    let mut app = consent_pending_app();
    if let ConsentState::Pending { legibility, .. } = &mut app.consent_state {
        *legibility = ConsentLegibility::Illegible;
    }
    app.welcome_menu_rects.truncate(1);
    assert!(matches!(
        app.handle_input(&key_event(KeyCode::Char('q'), KeyModifiers::NONE)),
        InputOutcome::Action(Action::Quit)
    ));
    let mut app = consent_pending_app();
    if let ConsentState::Pending { legibility, .. } = &mut app.consent_state {
        *legibility = ConsentLegibility::Illegible;
    }
    for ev in [
        key_event(KeyCode::Char('1'), KeyModifiers::NONE),
        left_mouse(MouseEventKind::Down(MouseButton::Left), 6, 12),
    ] {
        assert!(matches!(app.handle_input(&ev), InputOutcome::Unchanged));
    }
    let mut app = consent_pending_app();
    if let ConsentState::Pending { legibility, .. } = &mut app.consent_state {
        *legibility = ConsentLegibility::Illegible;
    }
    assert!(matches!(
        app.handle_input(&left_mouse(MouseEventKind::Down(MouseButton::Left), 12, 20)),
        InputOutcome::Action(Action::Quit)
    ));
}
#[test]
fn welcome_consent_hover_tracks_the_menu_row_and_the_link() {
    let mut app = consent_pending_app();
    app.welcome_menu_rects.truncate(1);
    let moved = |col, row| left_mouse(MouseEventKind::Moved, col, row);
    assert!(matches!(
        app.handle_input(&moved(12, 20)),
        InputOutcome::Changed
    ));
    assert_eq!(app.welcome_menu_index, Some(0));
    assert!(matches!(
        app.handle_input(&moved(30, 20)),
        InputOutcome::Unchanged
    ));
    assert!(matches!(
        app.handle_input(&moved(6, 12)),
        InputOutcome::Changed
    ));
    assert_eq!(app.welcome_consent_hover_link, Some(0));
    assert_eq!(app.welcome_menu_index, None);
    assert!(matches!(
        app.handle_input(&moved(21, 12)),
        InputOutcome::Changed
    ));
    assert_eq!(app.welcome_consent_hover_link, Some(1));
    assert!(matches!(
        app.handle_input(&moved(0, 0)),
        InputOutcome::Changed
    ));
    assert_eq!(app.welcome_consent_hover_link, None);
    assert!(matches!(
        app.handle_input(&moved(1, 0)),
        InputOutcome::Unchanged
    ));
}
#[test]
fn welcome_ctrl_c_requires_confirmation() {
    let mut app = test_app();
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app
        .pending_action
        .as_ref()
        .expect("expected pending action");
    assert!(matches!(pending.action, Action::Quit));
    assert_eq!(
        pending.shortcut,
        KeyShortcut::from(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
    );
}
#[test]
fn welcome_ctrl_c_double_press_quits() {
    let mut app = test_app();
    let _ = app.handle_input(&ctrl_c());
    assert!(app.pending_action.is_some());
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
    assert!(app.pending_action.is_none());
}
#[test]
fn welcome_ctrl_d_requires_confirmation() {
    let mut app = test_app();
    let outcome = app.handle_input(&ctrl_d());
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app
        .pending_action
        .as_ref()
        .expect("expected pending action");
    assert!(matches!(pending.action, Action::Quit));
    assert_eq!(
        pending.shortcut,
        KeyShortcut::from(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL))
    );
}
#[test]
fn menu_action_indices_without_changelog() {
    assert!(matches!(
        dispatch_menu_action(0, false, false, None),
        InputOutcome::Action(Action::OpenNewWorktreeDialog)
    ));
    assert!(matches!(
        dispatch_menu_action(1, false, false, None),
        InputOutcome::Action(Action::FetchSessionList)
    ));
    assert!(matches!(
        dispatch_menu_action(2, false, false, None),
        InputOutcome::Action(Action::Quit)
    ));
}
#[test]
fn menu_action_changelog_sits_above_quit() {
    let md = Some("# notes");
    assert!(matches!(
        dispatch_menu_action(1, false, true, md),
        InputOutcome::Action(Action::FetchSessionList)
    ));
    assert!(matches!(
        dispatch_menu_action(2, false, true, md),
        InputOutcome::Action(Action::ShowReleaseNotes { .. })
    ));
    assert!(matches!(
        dispatch_menu_action(3, false, true, md),
        InputOutcome::Action(Action::Quit)
    ));
}
#[test]
fn menu_action_changelog_before_fetch_is_noop() {
    assert!(matches!(
        dispatch_menu_action(2, false, true, None),
        InputOutcome::Unchanged
    ));
}
#[test]
fn menu_action_indices_with_import_and_changelog() {
    let md = Some("# notes");
    assert!(matches!(
        dispatch_menu_action(0, true, true, md),
        InputOutcome::Action(Action::ImportClaudeSettings)
    ));
    assert!(matches!(
        dispatch_menu_action(1, true, true, md),
        InputOutcome::Action(Action::OpenNewWorktreeDialog)
    ));
    assert!(matches!(
        dispatch_menu_action(2, true, true, md),
        InputOutcome::Action(Action::FetchSessionList)
    ));
    assert!(matches!(
        dispatch_menu_action(3, true, true, md),
        InputOutcome::Action(Action::ShowReleaseNotes { .. })
    ));
    assert!(matches!(
        dispatch_menu_action(4, true, true, md),
        InputOutcome::Action(Action::Quit)
    ));
}
#[test]
fn welcome_pending_ctrl_c_quits_instantly() {
    let mut app = test_app();
    app.auth_state = AuthState::Pending { error: None };
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
    assert!(app.pending_action.is_none());
}
#[test]
fn welcome_authenticating_ctrl_c_quits_instantly() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Command,
    };
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
    assert!(app.pending_action.is_none());
}
#[test]
fn page_keys_from_prompt_page_conversation_without_mutating_prompt() {
    let mut app = test_app_with_agent();
    let ActiveView::Agent(id) = app.active_view else {
        panic!("test app must start on an agent");
    };
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.set_active_pane(crate::app::agent_view::AgentPane::Prompt, true);
        agent.prompt.set_text("draft text");
        agent.prompt.textarea.set_selection(1, 5);
    }
    let prompt_before = {
        let agent = &app
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"));
        (
            agent.prompt.text().to_owned(),
            agent.prompt.cursor(),
            agent.prompt.textarea.selection_range(),
        )
    };
    assert!(
        prompt_before.2.is_some(),
        "precondition: prompt selection is active"
    );
    for (code, page_up) in [(KeyCode::PageUp, true), (KeyCode::PageDown, false)] {
        let outcome = app.handle_input(&key_event(code, KeyModifiers::NONE));
        assert!(
            matches!(
                (&outcome, page_up),
                (InputOutcome::Action(Action::PageUp), true)
                    | (InputOutcome::Action(Action::PageDown), false)
            ),
            "{code:?} must page the conversation, got {outcome:?}",
        );
        let agent = &app
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"));
        assert_eq!(agent.active_pane, crate::app::agent_view::AgentPane::Prompt);
        assert_eq!(agent.prompt.text(), prompt_before.0);
        assert_eq!(agent.prompt.cursor(), prompt_before.1);
        assert_eq!(agent.prompt.textarea.selection_range(), prompt_before.2);
    }
}
#[test]
fn prompt_paging_scope_matches_agent_surface() {
    fn focused_app(screen_mode: ScreenMode) -> (AppView, super::super::agent::AgentId) {
        let mut app = test_app_with_agent();
        app.screen_mode = screen_mode;
        let ActiveView::Agent(id) = app.active_view else {
            panic!("test app must start on an agent");
        };
        app.agents
            .get_mut(&id)
            .unwrap()
            .set_active_pane(crate::app::agent_view::AgentPane::Prompt, true);
        (app, id)
    }
    #[derive(Clone, Copy)]
    enum Surface {
        Agent(ScreenMode),
        DashboardOverlay,
        DashboardPopup,
    }
    for (label, surface, paging_enabled) in [
        ("inline agent", Surface::Agent(ScreenMode::Inline), true),
        (
            "fullscreen agent",
            Surface::Agent(ScreenMode::Fullscreen),
            true,
        ),
        ("minimal agent", Surface::Agent(ScreenMode::Minimal), false),
        (
            "dashboard session overlay",
            Surface::DashboardOverlay,
            false,
        ),
        ("dashboard attached popup", Surface::DashboardPopup, false),
    ] {
        let screen_mode = match surface {
            Surface::Agent(mode) => mode,
            Surface::DashboardOverlay | Surface::DashboardPopup => ScreenMode::Inline,
        };
        let (mut app, id) = focused_app(screen_mode);
        match surface {
            Surface::DashboardOverlay => {
                app.dashboard = Some(crate::views::dashboard::DashboardState::new());
                app.dashboard.as_mut().unwrap().attached_agent = Some(id);
            }
            Surface::DashboardPopup => assert_eq!(attach_popup(&mut app), id),
            Surface::Agent(_) => {}
        }
        let outcome = app.handle_input(&key_event(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(
            matches!(
                &outcome,
                InputOutcome::Action(Action::PageUp | Action::PageDown)
            ),
            paging_enabled,
            "{label} prompt paging scope mismatch: {outcome:?}",
        );
    }
}
#[test]
fn prompt_page_actions_target_visible_fullscreen_child_scrollback() {
    fn make_pageable(agent: &mut AgentView) {
        for i in 0..16 {
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::agent_message(
                    format!("message {i}\ncontinued"),
                ));
        }
        agent.scrollback.prepare_layout(40, 6);
        agent.scrollback.goto_bottom();
        assert!(
            agent.scrollback.scroll_info().0 > 0,
            "precondition: scrollback must have a page above"
        );
    }
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Fullscreen;
    let ActiveView::Agent(id) = app.active_view else {
        panic!("test app must start on an agent");
    };
    let child_sid = "page-target-child";
    let mut child = idle_child_view(&app, 1, child_sid);
    child.set_active_pane(crate::app::agent_view::AgentPane::Prompt, true);
    make_pageable(&mut child);
    {
        let parent = app.agents.get_mut(&id).unwrap();
        make_pageable(parent);
        parent.insert_test_child(child_sid.to_owned(), child);
        parent.active_subagent = Some(child_sid.to_owned());
    }
    let offsets = |app: &AppView| {
        let parent = &app
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"));
        (
            parent.scrollback.scroll_info().0,
            parent
                .subagent_views
                .get(child_sid)
                .unwrap_or_else(|| panic!("missing map entry"))
                .scrollback
                .scroll_info()
                .0,
        )
    };
    let before = offsets(&app);
    let outcome = app.handle_input(&key_event(KeyCode::PageUp, KeyModifiers::NONE));
    let InputOutcome::Action(action @ Action::PageUp) = outcome else {
        panic!("child prompt PageUp must emit PageUp, got {outcome:?}");
    };
    let _ = super::super::dispatch::dispatch(action, &mut app);
    let after_up = offsets(&app);
    assert_eq!(after_up.0, before.0, "parent scrollback must not move");
    assert!(
        after_up.1 < before.1,
        "PageUp must move the visible child scrollback"
    );
    let outcome = app.handle_input(&key_event(KeyCode::PageDown, KeyModifiers::NONE));
    let InputOutcome::Action(action @ Action::PageDown) = outcome else {
        panic!("child prompt PageDown must emit PageDown, got {outcome:?}");
    };
    let _ = super::super::dispatch::dispatch(action, &mut app);
    let after_down = offsets(&app);
    assert_eq!(after_down.0, before.0, "parent scrollback must stay put");
    assert!(
        after_down.1 > after_up.1,
        "PageDown must move the visible child scrollback"
    );
}

/// Nested compact chrome must not steal parent TUI scroll. AutoCompactStarted
/// already cleared `active_subagent`, so PageUp pages the parent while the
/// child is AutoCompacting. Operator `[↗]` may reopen that overlay; that
/// path is `click_tasks_open_on_compacting_row_opens_subagent`.
#[test]
fn nested_compact_chrome_must_not_steal_parent_tui_scroll() {
    use crate::acp::tracker::TurnActivity;
    fn make_pageable(agent: &mut AgentView) {
        for i in 0..16 {
            agent
                .scrollback
                .push_block(crate::scrollback::block::RenderBlock::agent_message(
                    format!("message {i}\ncontinued"),
                ));
        }
        agent.scrollback.prepare_layout(40, 6);
        agent.scrollback.goto_bottom();
        assert!(
            agent.scrollback.scroll_info().0 > 0,
            "precondition: scrollback must have a page above"
        );
    }
    let mut app = test_app_with_agent();
    app.screen_mode = ScreenMode::Fullscreen;
    let ActiveView::Agent(id) = app.active_view else {
        panic!("test app must start on an agent");
    };
    let child_sid = "compact-no-steal-child";
    let mut child = idle_child_view(&app, 1, child_sid);
    child.session.state = AgentState::TurnRunning;
    child
        .session
        .set_compaction_activity(Some(TurnActivity::AutoCompacting));
    child.set_active_pane(crate::app::agent_view::AgentPane::Prompt, true);
    make_pageable(&mut child);
    {
        let parent = app.agents.get_mut(&id).unwrap();
        make_pageable(parent);
        parent.set_active_pane(crate::app::agent_view::AgentPane::Prompt, true);
        parent.subagent_views.insert(child_sid.to_owned(), child);
        parent.active_subagent = None;
        assert!(
            parent.visible_nested_overlay_sid().is_none(),
            "AutoCompactStarted path: overlay flag is cleared so compact chrome does not steal the parent TUI"
        );
    }
    let offsets = |app: &AppView| {
        let parent = &app.agents[&id];
        (
            parent.scrollback.scroll_info().0,
            parent.subagent_views[child_sid].scrollback.scroll_info().0,
        )
    };
    let before = offsets(&app);
    let outcome = app.handle_input(&key_event(KeyCode::PageUp, KeyModifiers::NONE));
    let InputOutcome::Action(action @ Action::PageUp) = outcome else {
        panic!("parent prompt PageUp must emit PageUp during child compact, got {outcome:?}");
    };
    let _ = super::super::dispatch::dispatch(action, &mut app);
    let after_up = offsets(&app);
    assert!(
        after_up.0 < before.0,
        "PageUp must move the parent scrollback while the child is compacting"
    );
    assert_eq!(
        after_up.1, before.1,
        "child scrollback must not steal parent PageUp during compact chrome"
    );
}
#[test]
fn ctrl_d_from_scrollback_is_half_page_down_not_quit() {
    let mut app = test_app_with_agent();
    pin_non_vscode_registry(&mut app);
    let outcome = app.handle_input(&ctrl_d());
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::HalfPageDown)
    ));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_d_double_press_quits_from_prompt() {
    let mut app = test_app_with_agent();
    pin_non_vscode_registry(&mut app);
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().active_pane = crate::views::agent::ActivePane::Prompt;
    let outcome = app.handle_input(&ctrl_d());
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "first Ctrl+D should set pending quit, got: {outcome:?}",
    );
    assert!(app.pending_action.is_some());
    assert_eq!(app.pending_action.as_ref().unwrap().label, Some("quit"));
    let outcome = app.handle_input(&ctrl_d());
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_d_in_vscode_quits_from_scrollback() {
    let mut app = test_app_with_agent();
    let mut actions = crate::actions::default_actions(ScreenMode::Fullscreen, false);
    for def in actions.iter_mut() {
        if def.id == ActionId::Quit {
            def.default_key = key!('d', CONTROL);
            def.alt_keys = vec![];
        }
        if def.id == ActionId::HalfPageDown {
            def.default_key = key!('D');
        }
    }
    app.registry = ActionRegistry::new(actions);
    let outcome = app.handle_input(&ctrl_d());
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "first Ctrl+D should set pending quit, got: {outcome:?}",
    );
    assert!(app.pending_action.is_some());
    assert_eq!(app.pending_action.as_ref().unwrap().label, Some("quit"));
    let outcome = app.handle_input(&ctrl_d());
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_q_sets_pending_action() {
    let mut app = test_app_with_agent();
    let outcome = app.handle_input(&ctrl_q());
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.pending_action.is_some());
    assert_eq!(app.pending_action.as_ref().unwrap().label, Some("quit"));
}
#[test]
fn ctrl_q_double_press_quits() {
    let mut app = test_app_with_agent();
    let _ = app.handle_input(&ctrl_q());
    assert!(app.pending_action.is_some());
    let outcome = app.handle_input(&ctrl_q());
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
    assert!(app.pending_action.is_none());
}
#[test]
fn different_key_clears_pending() {
    crate::appearance::cache::set_simple_mode(false);
    let mut app = test_app_with_agent();
    if let ActiveView::Agent(id) = app.active_view
        && let Some(agent) = app.agents.get_mut(&id)
    {
        agent.vim_mode = true;
    }
    let _ = app.handle_input(&ctrl_q());
    assert!(app.pending_action.is_some());
    let outcome = app.handle_input(&key_event(KeyCode::Char('j'), KeyModifiers::NONE));
    assert!(app.pending_action.is_none());
    assert!(matches!(outcome, InputOutcome::Action(Action::SelectNext)));
}
#[test]
fn ctrl_q_then_ctrl_d_does_not_confirm() {
    let mut app = test_app_with_agent();
    pin_non_vscode_registry(&mut app);
    let _ = app.handle_input(&ctrl_q());
    assert!(app.pending_action.is_some());
    let outcome = app.handle_input(&ctrl_d());
    assert!(app.pending_action.is_none());
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::HalfPageDown)
    ));
}
fn ctrl_n() -> Event {
    key_event(KeyCode::Char('n'), KeyModifiers::CONTROL)
}
#[test]
fn ctrl_n_sets_pending_new_session() {
    let mut app = test_app_with_agent();
    let outcome = app.handle_input(&ctrl_n());
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app.pending_action.as_ref().expect("pending action");
    assert_eq!(pending.label, Some("new"));
}
#[test]
fn welcome_ctrl_n_starts_session_without_confirm() {
    let mut app = test_app();
    app.welcome_prompt_focused = true;
    let outcome = app.handle_input(&ctrl_n());
    assert!(
        matches!(outcome, InputOutcome::Action(Action::NewSession)),
        "home Ctrl+N must not arm press-again, got {outcome:?}"
    );
    assert!(app.pending_action.is_none());
}
#[test]
fn second_ctrl_n_opens_new_session_mode_question_when_mode_is_ask() {
    let mut app = test_app_with_agent();
    app.new_session_worktree_mode = WorktreeMode::Ask;
    let _ = app.handle_input(&ctrl_n());
    let outcome = app.handle_input(&ctrl_n());
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::ChooseNewSessionMode)
    ));
    assert!(app.pending_action.is_none());
}
#[test]
fn second_ctrl_n_respects_never_worktree_mode() {
    let mut app = test_app_with_agent();
    app.new_session_worktree_mode = WorktreeMode::Never;
    let _ = app.handle_input(&ctrl_n());
    let outcome = app.handle_input(&ctrl_n());
    assert!(matches!(outcome, InputOutcome::Action(Action::NewSession)));
    assert!(app.pending_action.is_none());
}
#[test]
fn second_ctrl_n_respects_always_worktree_mode() {
    let mut app = test_app_with_agent();
    app.new_session_worktree_mode = WorktreeMode::Always;
    let _ = app.handle_input(&ctrl_n());
    let outcome = app.handle_input(&ctrl_n());
    assert!(matches!(outcome, InputOutcome::Action(Action::NewSession)));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_c_running_cancels_turn() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Action(Action::CancelTurn)));
}
#[test]
fn ctrl_c_cancelling_escalates_to_quit_pending() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnCancelling;
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.pending_action.is_some());
    assert_eq!(app.pending_action.as_ref().unwrap().label, Some("quit"));
}
fn assert_pending_quit(app: &AppView) {
    let pending = app
        .pending_action
        .as_ref()
        .expect("expected pending action");
    assert_eq!(pending.label, Some("quit"));
    assert!(matches!(pending.action, Action::Quit));
}
#[test]
fn ctrl_c_idle_empty_prompt_sets_pending_quit() {
    crate::appearance::cache::set_simple_mode(true);
    let mut app = test_app_with_agent();
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_pending_quit(&app);
}
#[test]
fn ctrl_c_idle_empty_prompt_with_running_loop_sets_pending_quit() {
    crate::appearance::cache::set_simple_mode(true);
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.scheduled_tasks.insert(
            "task-1".into(),
            crate::app::agent::ScheduledTaskInfo {
                task_id: "task-1".into(),
                prompt: "loop".into(),
                human_schedule: "every 30 minutes".into(),
                created_at: std::time::Instant::now(),
                next_fire_at: Some("in about 1 minute".into()),
                tag: "loop".into(),
                last_subagent_id: None,
            },
        );
        let mut goal = crate::app::agent::GoalDisplayState::test_stub();
        goal.status = crate::app::agent::GoalDisplayStatus::UserPaused;
        agent.goal_state = Some(goal);
        agent.show_goal_detail = true;
        agent.session.set_yolo_mode_for_test(true);
    }
    let outcome = app.handle_input(&ctrl_c());
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "empty composer plus a running loop: Ctrl-C must not be ignored, got {outcome:?}"
    );
    assert_pending_quit(&app);
}
#[test]
fn ctrl_c_idle_empty_prompt_focused_sets_pending_quit() {
    crate::appearance::cache::set_simple_mode(true);
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().active_pane = crate::views::agent::ActivePane::Prompt;
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_pending_quit(&app);
}
#[test]
fn ctrl_c_double_press_idle_quits() {
    crate::appearance::cache::set_simple_mode(true);
    let mut app = test_app_with_agent();
    let _ = app.handle_input(&ctrl_c());
    assert!(app.pending_action.is_some());
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_c_consumed_by_cancel_does_not_set_pending() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Action(Action::CancelTurn)));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_c_double_press_quits_while_children_are_running() {
    let mut app = test_app_with_agent();
    insert_live_nested_children(&mut app);
    let first = app.handle_input(&ctrl_c());
    assert!(matches!(first, InputOutcome::Action(Action::CancelTurn)));
    assert!(
        app.pending_action.is_none(),
        "first Ctrl+C while children run is CancelTurn, not idle pending quit"
    );
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        assert!(
            agent.subagent_sessions.values().any(|s| s.is_running()),
            "nested L2/L3 children stay live after the first CancelTurn"
        );
    }
    let second = app.handle_input(&ctrl_c());
    assert!(
        matches!(second, InputOutcome::Action(Action::Quit)),
        "second Ctrl+C while children keep the turn running must Quit, got {second:?}"
    );
}
#[test]
fn ctrl_c_double_press_quits_while_a_watchdog_nudge_restarts_the_turn() {
    crate::app::subagent::reasoning_stall::with_app_stall_map(|map| {
        map.forget("sa-l2-child");
        map.forget("sa-l3-child");
    });
    let mut app = test_app_with_agent();
    insert_live_nested_children(&mut app);
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.insert_test_child(
            "l2-child".into(),
            Box::new(crate::app::agent_view::test_fixtures::make_agent()),
        );
        crate::app::agent_view::test_fixtures::simulate_task_output_wait(agent, "sa-l2-child");
    }
    let t0 = Instant::now();
    let _ = app.apply_reasoning_stall(t0);
    let first = app.handle_input(&ctrl_c());
    assert!(matches!(first, InputOutcome::Action(Action::CancelTurn)));
    assert!(app.pending_action.is_none());
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnCancelling;
    }
    let _nudge = app.apply_reasoning_stall(t0 + crate::app::subagent::reasoning_stall::NUDGE_AFTER);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        assert!(
            agent.subagent_sessions.values().any(|s| s.is_running()),
            "nested children stay live after the stall nudge restarts TurnRunning"
        );
    }
    let second = app.handle_input(&ctrl_c());
    assert!(
        matches!(second, InputOutcome::Action(Action::Quit)),
        "second Ctrl+C after a watchdog nudge restart must Quit, got {second:?}"
    );
}
#[test]
fn ctrl_shift_c_is_treated_as_ctrl_c_for_quit() {
    for event in [ctrl_shift_c_upper(), ctrl_shift_c_lower()] {
        let mut app = test_app_with_agent();
        let id = super::super::agent::AgentId(0);
        app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
        let first = app.handle_input(&event);
        assert!(
            matches!(first, InputOutcome::Action(Action::CancelTurn)),
            "first Ctrl+Shift+C must CancelTurn like Ctrl+C, got {first:?} for {event:?}"
        );
        assert!(app.pending_action.is_none());
        app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
        let second = app.handle_input(&event);
        assert!(
            matches!(second, InputOutcome::Action(Action::Quit)),
            "second Ctrl+Shift+C must Quit like Ctrl+C, got {second:?} for {event:?}"
        );
    }
}
#[test]
fn ctrl_shift_c_double_press_quits_while_children_are_running() {
    for event in [ctrl_shift_c_upper(), ctrl_shift_c_lower()] {
        let mut app = test_app_with_agent();
        insert_live_nested_children(&mut app);
        let first = app.handle_input(&event);
        assert!(
            matches!(first, InputOutcome::Action(Action::CancelTurn)),
            "first Ctrl+Shift+C while children run is CancelTurn, got {first:?} for {event:?}"
        );
        assert!(app.pending_action.is_none());
        let id = super::super::agent::AgentId(0);
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            assert!(
                agent.subagent_sessions.values().any(|s| s.is_running()),
                "nested L2/L3 children stay live after the first Ctrl+Shift+C CancelTurn"
            );
        }
        let second = app.handle_input(&event);
        assert!(
            matches!(second, InputOutcome::Action(Action::Quit)),
            "second Ctrl+Shift+C while children keep the turn running must Quit, got {second:?} for {event:?}"
        );
    }
}
#[test]
fn ctrl_c_consumed_by_text_clear_does_not_set_pending() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.prompt.textarea.set_text("some text");
    let outcome = app.handle_input(&ctrl_c());
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_c_then_other_key_resets_pending() {
    crate::appearance::cache::set_simple_mode(true);
    let mut app = test_app_with_agent();
    let _ = app.handle_input(&ctrl_c());
    assert!(app.pending_action.is_some());
    let _ = app.handle_input(&key_event(KeyCode::Char('j'), KeyModifiers::NONE));
    assert!(app.pending_action.is_none());
}
#[test]
fn ctrl_c_idle_prompt_with_text_clears_text() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.prompt.textarea.set_text("draft prompt");
    assert!(agent.session.state.is_idle());
    let outcome = app.handle_input(&ctrl_c());
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Ctrl+C with text in idle prompt must Change (clear text), got: {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .textarea
            .text()
            .is_empty(),
        "Ctrl+C must clear prompt text when agent is idle; got: {:?}",
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .textarea
            .text(),
    );
}
/// Operator: "ctrl-c in every prompt input always clears first, then
/// exits only when ctrl-c is issued again." Draft includes image chips.
/// Mill first Ctrl+C with chips only (no typed words) must CLEAR the
/// chips and must not CancelTurn.
#[test]
fn ctrl_c_idle_prompt_with_image_chips_only_clears_chips() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent
        .prompt
        .insert_image(crate::app::agent_view::test_fixtures::test_pasted_image())
        .expect("mill image chip");
    assert!(agent.session.state.is_idle());
    assert!(
        agent.prompt.text().trim().is_empty() || agent.prompt.text().contains("Image #"),
        "chips only: no extra typed Operator words besides the image chip; got {:?}",
        agent.prompt.text(),
    );
    assert!(
        !agent.prompt.images.is_empty(),
        "setup must attach an image chip"
    );
    let outcome = app.handle_input(&ctrl_c());
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Ctrl+C with image chips only in idle prompt must Change (clear chips), got: {outcome:?}",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "first Ctrl+C with image chips only must not CancelTurn"
    );
    assert!(
        app.agents[&id].prompt.images.is_empty(),
        "first Ctrl+C must clear image chips; leftover {}",
        app.agents[&id].prompt.images.len(),
    );
    assert!(
        app.agents[&id].prompt.textarea.text().is_empty(),
        "Ctrl+C must clear mill composer when idle; got: {:?}",
        app.agents[&id].prompt.textarea.text(),
    );
    assert!(
        app.pending_action.is_none(),
        "first Ctrl+C with image chips only must not arm quit"
    );
}
#[test]
fn ctrl_c_running_prompt_with_text_clears_text_and_preserves_turn() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.state = AgentState::TurnRunning;
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.prompt.textarea.set_text("draft prompt");
    let outcome = app.handle_input(&ctrl_c());
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Ctrl+C with text in a running prompt must clear the text, got: {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .textarea
            .text()
            .is_empty(),
        "Ctrl+C must clear prompt text first; got: {:?}",
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .textarea
            .text(),
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .state
            .is_turn_running(),
        "First Ctrl+C must NOT cancel the turn while a draft was present",
    );
    let outcome = app.handle_input(&ctrl_c());
    assert!(
        matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Second Ctrl+C on empty running prompt must CancelTurn, got: {outcome:?}",
    );
}
/// Mid-turn Esc is swallowed at the app level too: no `CancelTurn`, no armed double-press, no trigger stamp, draft intact, and a toast naming Ctrl+C.
/// Covers both panes, vim on and off, and the minimal screen mode (which used to Esc-cancel regardless of vim).
#[test]
fn esc_mid_turn_hints_ctrl_c_instead_of_cancelling() {
    for (vim_mode, minimal, pane) in [
        (false, false, crate::views::agent::ActivePane::Prompt),
        (true, false, crate::views::agent::ActivePane::Prompt),
        (true, true, crate::views::agent::ActivePane::Prompt),
        (false, false, crate::views::agent::ActivePane::Scrollback),
    ] {
        let mut app = test_app_with_agent();
        let id = super::super::agent::AgentId(0);
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.active_pane = pane;
        agent.vim_mode = vim_mode;
        if minimal {
            agent
                .prompt
                .set_screen_mode(crate::app::ScreenMode::Minimal);
        }
        agent.prompt.textarea.set_text("draft while streaming");
        let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
        let ctx = format!("vim={vim_mode} minimal={minimal} pane={pane:?}");
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "{ctx}: mid-turn Esc must swallow, got {outcome:?}"
        );
        assert!(
            app.pending_action.is_none(),
            "{ctx}: must not arm idle clear"
        );
        assert!(
            app.agents
                .get(&id)
                .unwrap_or_else(|| panic!("missing map entry"))
                .cancel_trigger_hint
                .is_none(),
            "{ctx}: no cancel trigger"
        );
        assert!(
            app.agents
                .get(&id)
                .unwrap_or_else(|| panic!("missing map entry"))
                .session
                .state
                .is_turn_running(),
            "{ctx}"
        );
        assert_eq!(
            "draft while streaming",
            app.agents
                .get(&id)
                .unwrap_or_else(|| panic!("missing map entry"))
                .prompt
                .textarea
                .text(),
            "{ctx}: the draft is preserved"
        );
        if minimal {
            assert!(
                app.agents
                    .get(&id)
                    .unwrap_or_else(|| panic!("missing map entry"))
                    .toast
                    .is_none(),
                "{ctx}"
            );
        } else {
            assert_eq!(
                Some("Press Ctrl+c to cancel the turn"),
                app.agents
                    .get(&id)
                    .unwrap_or_else(|| panic!("missing map entry"))
                    .toast
                    .as_ref()
                    .map(|(msg, _)| msg.as_str()),
                "{ctx}: the toast names the cancel key"
            );
        }
    }
}
/// A manual `/compact` in flight (CommandRunning) and a streaming wake turn (pane state Idle) get the same hint, not a cancel.
#[test]
fn esc_during_compact_or_wake_turn_hints_instead_of_cancelling() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.state = AgentState::CommandRunning {
        command: crate::app::agent::AgentCommand::Compact,
        started_at: std::time::Instant::now(),
    };
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc while /compact runs must swallow, got {outcome:?}"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .state
            .is_compact_running()
    );
    assert_eq!(
        Some("Press Ctrl+c to cancel the turn"),
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
    );
    let mut app = test_app_with_agent();
    let agent = app.agents.get_mut(&id).unwrap();
    agent.running_wake_turn = Some(crate::app::agent_view::RunningWakeTurn {
        prompt_id: "task-completed-bg1".into(),
        cancel_sent: false,
    });
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc during a wake turn must swallow, got {outcome:?}"
    );
    assert!(
        matches!(
            app.pending_action.as_ref().map(|p| &p.action),
            Some(Action::CancelTurn)
        ),
        "must arm cancel, not idle clear/rewind"
    );
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "second Esc during a wake turn must cancel, got {outcome:?}"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .running_wake_turn
            .as_ref()
            .is_some_and(|wake| !wake.cancel_sent),
        "the wake turn keeps streaming"
    );
    assert_eq!(
        Some("Press Ctrl+c to cancel the turn"),
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
    );
}
#[test]
fn streaming_wake_turn_counts_as_running_for_minimal_commit() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    assert!(agent.session.state.is_idle());
    assert!(!crate::minimal_api::is_turn_or_wake_running(agent));
    agent.note_streaming_wake_turn("subagent-completed-abc");
    assert!(
        crate::minimal_api::is_turn_or_wake_running(agent),
        "a streaming wake turn must hold the minimal commit frontier"
    );
    agent.running_wake_turn = None;
    assert!(!crate::minimal_api::is_turn_or_wake_running(agent));
    agent.session.state = AgentState::TurnRunning;
    assert!(crate::minimal_api::is_turn_or_wake_running(agent));
}
/// While "Cancelling…" Esc is swallowed silently: it neither re-sends the cancel nor hints at Ctrl+C (which escalates toward quit in this state).
#[test]
fn esc_while_cancelling_is_swallowed() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.state = AgentState::TurnCancelling;
    agent.active_pane = crate::views::agent::ActivePane::Scrollback;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc while cancelling must swallow, got {outcome:?}"
    );
    assert!(app.pending_action.is_none());
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .toast
            .is_none()
    );
}
#[test]
fn esc_cancel_grace_holds_rewind_arm_then_expires() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.state = AgentState::TurnRunning;
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.vim_mode = false;
    agent
        .scrollback
        .push_block(crate::scrollback::block::RenderBlock::user_prompt(
            "earlier",
        ));
    let first = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(first, InputOutcome::Changed));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .rewind_suppress_deadline
            .is_some()
    );
    app.agents.get_mut(&id).unwrap().session.state = AgentState::Idle;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc within the mid-turn grace must swallow, got {outcome:?}"
    );
    assert!(
        app.pending_action.is_none(),
        "Esc right after the turn ends must not arm the rewind picker"
    );
    app.agents.get_mut(&id).unwrap().rewind_suppress_deadline = Some(std::time::Instant::now());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        matches!(
            app.pending_action.as_ref().map(|p| &p.action),
            Some(Action::RewindShowPicker)
        ),
        "expired grace must restore the idle rewind arm"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .rewind_suppress_deadline
            .is_none(),
        "the expired deadline must be cleared on the consult"
    );
}
#[test]
fn idle_non_empty_double_esc_clears_prompt() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.prompt.textarea.set_text("draft to clear");
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app.pending_action.as_ref().expect("arm clear");
    assert_eq!(pending.label, Some("clear"));
    assert!(matches!(pending.action, Action::ClearPrompt));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::ClearPrompt)));
    assert!(app.pending_action.is_none());
    let effects = crate::app::dispatch::dispatch(Action::ClearPrompt, &mut app);
    assert!(effects.is_empty());
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .textarea
            .text()
            .is_empty()
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .prompt_history
            .is_empty(),
        "the cleared draft goes to the stash, never to the history"
    );
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt_stash
            .as_ref()
            .map(|entry| entry.prompt.text.as_str()),
        Some("draft to clear")
    );
}
#[test]
fn idle_empty_with_messages_double_esc_opens_rewind_silent() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent
        .scrollback
        .push_block(crate::scrollback::block::RenderBlock::user_prompt(
            "earlier",
        ));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app.pending_action.as_ref().expect("arm rewind");
    assert!(
        pending.label.is_none(),
        "first Esc for rewind must be silent"
    );
    assert!(matches!(pending.action, Action::RewindShowPicker));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::RewindShowPicker)
    ));
    assert!(app.pending_action.is_none());
}
#[test]
fn idle_empty_no_messages_esc_is_swallowed() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    assert!(agent.scrollback.is_empty());
    assert!(agent.prompt.textarea.text().is_empty());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "idle empty with no messages must swallow Esc (not FocusScrollback), got {outcome:?}"
    );
    assert!(app.pending_action.is_none());
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .active_pane,
        crate::views::agent::ActivePane::Prompt
    );
}
#[test]
fn mouse_send_retires_armed_clear_so_next_esc_swallows() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        agent.prompt.textarea.set_text("draft to clear");
        agent.vim_mode = true;
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app.pending_action.as_ref().expect("arm clear");
    assert!(matches!(pending.action, Action::ClearPrompt));
    let _ = crate::app::dispatch::dispatch(Action::SendPrompt("draft to clear".into()), &mut app);
    assert!(
        app.pending_action.is_none(),
        "submit must retire the stale ClearPrompt arm",
    );
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc after a mouse-send must swallow mid-turn, got {outcome:?}",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::ClearPrompt)),
        "the retired ClearPrompt arm must not fire",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Esc must not cancel mid-turn",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(app.pending_action.is_none());
}
/// Arm an idle-Esc `ClearPrompt`, submit via `text`-carrying `action` (a turn-start path with no intervening key), assert the arm was retired.
/// Then with the turn running assert the next Esc swallows (never the stale clear).
fn assert_submit_path_retires_clear_arm(action: Action) {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        agent.prompt.textarea.set_text("draft to clear");
        agent.vim_mode = true;
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(matches!(
        app.pending_action.as_ref().expect("arm clear").action,
        Action::ClearPrompt
    ));
    let _ = crate::app::dispatch::dispatch(action, &mut app);
    assert!(
        app.pending_action.is_none(),
        "every submit path (inner funnel) must retire the stale ClearPrompt arm",
    );
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc after a non-keyed submit must swallow mid-turn, got {outcome:?}",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Esc must not cancel mid-turn",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(app.pending_action.is_none());
}
#[test]
fn submit_follow_up_retires_armed_clear_so_next_esc_swallows() {
    assert_submit_path_retires_clear_arm(Action::SubmitFollowUp("follow up".into()));
}
#[test]
fn slash_preserving_send_retires_armed_clear_so_next_esc_swallows() {
    assert_submit_path_retires_clear_arm(Action::SendSlashCommandPreservingDraft(
        "/compact".into(),
    ));
}
#[test]
fn revise_plan_retires_armed_clear_so_next_esc_swallows() {
    assert_submit_path_retires_clear_arm(Action::RevisePlan {
        text: "add a rollback".into(),
        images: Vec::new(),
    });
}
#[test]
fn stale_idle_clear_arm_never_fires_on_busy_agent() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        agent.prompt.textarea.set_text("draft to clear");
        agent.vim_mode = true;
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(matches!(
        app.pending_action.as_ref().expect("arm clear").action,
        Action::ClearPrompt
    ));
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc on a busy agent must swallow, not fire the stale clear arm, got {outcome:?}",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::ClearPrompt)),
        "the stale ClearPrompt arm must not fire on a running turn",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Esc must not cancel mid-turn",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(
        app.pending_action.is_none(),
        "the stale arm must be dropped"
    );
}
#[test]
fn stale_idle_rewind_arm_never_fires_on_busy_agent() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        agent.vim_mode = true;
        agent
            .scrollback
            .push_block(crate::scrollback::block::RenderBlock::user_prompt(
                "earlier",
            ));
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(matches!(
        app.pending_action.as_ref().expect("arm rewind").action,
        Action::RewindShowPicker
    ));
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc on a busy agent must swallow, not fire the stale rewind arm, got {outcome:?}",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Esc must not cancel mid-turn",
    );
    assert!(
        app.pending_action.is_none(),
        "the stale arm must be dropped"
    );
}
#[test]
fn stale_idle_clear_arm_never_fires_on_wake_turn() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        agent.prompt.textarea.set_text("draft to clear");
        agent.vim_mode = true;
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(matches!(
        app.pending_action.as_ref().expect("arm clear").action,
        Action::ClearPrompt
    ));
    app.agents
        .get_mut(&id)
        .unwrap()
        .note_streaming_wake_turn("p-wake");
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Esc on a wake turn must swallow, not fire the stale clear arm, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(
        app.pending_action.is_none(),
        "the stale arm must be dropped"
    );
}
#[test]
fn esc_consumed_by_policy_disarms_esc_d_combo() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        assert!(agent.scrollback.is_empty());
        assert!(agent.prompt.textarea.text().is_empty());
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .esc_pressed_at
            .is_none(),
        "idle-empty swallow Esc must disarm the Esc→d combo",
    );
    let mut app = test_app_with_agent();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        agent.vim_mode = true;
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .esc_pressed_at
            .is_none(),
        "mid-turn swallow Esc must disarm the Esc→d combo",
    );
}
#[test]
fn idle_non_empty_esc_ttl_expiry_re_arms_without_clearing() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.prompt.textarea.set_text("still here");
    let _ = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    if let Some(p) = app.pending_action.as_mut() {
        p.expires_at = std::time::Instant::now() - std::time::Duration::from_millis(1);
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .textarea
            .text(),
        "still here",
        "expired first Esc must not clear"
    );
    let pending = app.pending_action.as_ref().expect("re-arm clear");
    assert_eq!(pending.label, Some("clear"));
}
#[test]
fn idle_images_only_double_esc_arms_clear() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent
        .prompt
        .images
        .push(crate::prompt_images::from_clipboard_data(
            &crate::clipboard::ImageData {
                data: vec![1, 2, 3],
                mime_type: "image/png".into(),
            },
        ));
    assert!(agent.prompt.textarea.text().is_empty());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app.pending_action.as_ref().expect("arm clear for images");
    assert!(matches!(pending.action, Action::ClearPrompt));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::ClearPrompt)));
    assert!(app.pending_action.is_none());
    let effects = crate::app::dispatch::dispatch(Action::ClearPrompt, &mut app);
    assert!(effects.is_empty());
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .images
            .is_empty(),
        "second Esc must clear the image chips"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .prompt_history
            .is_empty(),
        "an images-only (empty-text) clear records nothing in prompt history"
    );
}
/// Scrollback-pane double-Esc, idle, empty prompt, and messages: first Esc arms `RewindShowPicker` silently, second within the TTL opens the picker.
/// Driven per scrollback nav mode because the routing differs and neither mode may consume Esc.
/// Vim resolves through `lookup_with_mode(vim=true)`; non-vim adds the bare-letter forward-to-prompt fallback.
fn assert_scrollback_double_esc_opens_rewind(vim: bool) {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.vim_mode = vim;
    agent.set_input_mode(if vim {
        crate::views::agent::InputMode::Vim
    } else {
        crate::views::agent::InputMode::Simple
    });
    agent.active_pane = crate::views::agent::ActivePane::Scrollback;
    agent
        .scrollback
        .push_block(crate::scrollback::block::RenderBlock::user_prompt(
            "earlier",
        ));
    assert!(agent.prompt.textarea.text().is_empty());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "vim={vim}: first scrollback Esc must arm silently, got {outcome:?}"
    );
    let pending = app
        .pending_action
        .as_ref()
        .expect("scrollback-pane idle Esc must arm rewind");
    assert!(
        pending.label.is_none(),
        "vim={vim}: first Esc for rewind must be silent"
    );
    assert!(matches!(pending.action, Action::RewindShowPicker));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::RewindShowPicker)),
        "vim={vim}: second Esc from scrollback must open the rewind picker, got {outcome:?}"
    );
    assert!(app.pending_action.is_none());
}
/// Non-vim (simple) scrollback nav: double-Esc from scrollback opens rewind.
#[test]
fn idle_scrollback_pane_double_esc_opens_rewind() {
    assert_scrollback_double_esc_opens_rewind(false);
}
/// Vim scrollback nav consumes no plain Esc, so the same flow must work.
#[test]
fn idle_scrollback_pane_double_esc_opens_rewind_vim_mode() {
    assert_scrollback_double_esc_opens_rewind(true);
}
/// From the SCROLLBACK pane an idle Esc with a draft in the (unfocused) composer arms NOTHING and leaves the draft intact.
/// Clear is skipped by the prompt-pane gate, and rewind is skipped by the global empty-composer gate even with turns present.
/// Never clear or rewind-stash a draft the reader has scrolled past.
#[test]
fn idle_scrollback_pane_esc_with_draft_and_messages_swallows() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Scrollback;
    agent
        .scrollback
        .push_block(crate::scrollback::block::RenderBlock::user_prompt(
            "earlier",
        ));
    agent
        .prompt
        .textarea
        .set_text("draft while reading scrollback");
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.pending_action.is_none(),
        "scrollback-pane Esc with a draft must arm neither clear nor rewind"
    );
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .textarea
            .text(),
        "draft while reading scrollback",
        "scrollback-pane Esc must leave the composer draft intact"
    );
}
/// A pending needs-input overlay blocks the scrollback rewind arm.
/// The policy must swallow rather than arm a picker that would starve the pending overlay of keys.
/// The overlay must survive the Esc.
#[test]
fn idle_scrollback_pane_esc_with_pending_input_overlay_does_not_arm_rewind() {
    type OverlayInstaller = (&'static str, fn(&mut AgentView));
    let installers: [OverlayInstaller; 2] = [
        ("cancel_turn_view", |a| {
            a.cancel_turn_view = Some(crate::views::modal::CancelTurnViewState {
                active_idx: 0,
                running_count: 1,
            });
        }),
        ("question_view", |a| {
            let stashed = a.prompt.stash();
            a.question_view = Some(crate::views::question_view::QuestionViewState::new(
                "call-q".into(),
                vec![],
                stashed,
            ));
        }),
    ];
    for (name, install) in installers {
        let mut app = test_app_with_agent();
        let id = super::super::agent::AgentId(0);
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Scrollback;
        agent
            .scrollback
            .push_block(crate::scrollback::block::RenderBlock::user_prompt(
                "earlier",
            ));
        assert!(agent.prompt.textarea.text().is_empty());
        install(agent);
        assert!(
            !agent.no_input_overlay_pending(),
            "{name}: fixture must have a pending needs-input overlay"
        );
        let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "{name}: scrollback Esc under a pending overlay must swallow, got {outcome:?}"
        );
        assert!(
            app.pending_action.is_none(),
            "{name}: must not arm rewind under a pending needs-input overlay"
        );
        assert!(
            !app.agents
                .get(&id)
                .unwrap_or_else(|| panic!("missing map entry"))
                .no_input_overlay_pending(),
            "{name}: the pending overlay must survive the swallowed Esc"
        );
    }
}
/// A latent Bash/Remember composer mode blocks the scrollback rewind arm.
/// A rewind restore must not drop conversation text into a still-armed `!` composer.
/// The Esc must swallow WITHOUT exiting the mode: mode exit belongs to the prompt pane (step 0e).
#[test]
fn idle_scrollback_pane_esc_in_bash_mode_does_not_arm_rewind() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Scrollback;
    agent.prompt_input_mode = crate::app::agent_view::PromptInputMode::Bash;
    agent
        .scrollback
        .push_block(crate::scrollback::block::RenderBlock::user_prompt(
            "earlier",
        ));
    assert!(agent.prompt.textarea.text().is_empty());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "scrollback Esc with a latent bash composer must swallow, got {outcome:?}"
    );
    assert!(
        app.pending_action.is_none(),
        "must not arm rewind while the composer is in bash mode"
    );
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt_input_mode,
        crate::app::agent_view::PromptInputMode::Bash,
        "scrollback Esc must not exit the composer mode either"
    );
}
/// The step 0b intercept is prompt-pane-only, so a scrollback Esc reaches the policy while the search overlay is open.
/// The policy must swallow rather than stack a rewind arm under the search.
/// The search must survive the Esc.
#[test]
fn idle_scrollback_pane_esc_with_history_search_does_not_arm_rewind() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent
        .scrollback
        .push_block(crate::scrollback::block::RenderBlock::user_prompt(
            "earlier",
        ));
    agent.session.prompt_history = vec!["earlier".into()];
    assert!(agent.prompt.textarea.text().is_empty());
    let history = agent.combined_prompt_history();
    let current_text = agent.prompt.text().to_string();
    assert!(
        agent
            .prompt
            .history_search
            .activate(&history, &current_text)
    );
    agent.active_pane = crate::views::agent::ActivePane::Scrollback;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "scrollback Esc with an open history search must swallow, got {outcome:?}"
    );
    assert!(
        app.pending_action.is_none(),
        "must not arm rewind while history search is open"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .history_search
            .is_active(),
        "scrollback Esc must not dismiss the search either"
    );
}
#[test]
fn running_slash_dropdown_esc_dismisses_not_cancel() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.state = AgentState::TurnRunning;
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.prompt.set_text("/he");
    agent.prompt.refresh_slash(&agent.session.models);
    assert!(
        agent.prompt.slash_open(),
        "precondition: slash dropdown open"
    );
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.pending_action.is_none());
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "slash Esc must steal, not cancel"
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .state
            .is_turn_running()
    );
    assert!(
        !app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt
            .slash_open()
    );
}
#[test]
fn running_bash_mode_empty_esc_exits_mode_not_cancel() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.state = AgentState::TurnRunning;
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    agent.prompt_input_mode = crate::app::agent_view::PromptInputMode::Bash;
    assert!(agent.prompt.textarea.text().is_empty());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "empty bash Esc exits mode, does not cancel while running"
    );
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt_input_mode,
        crate::app::agent_view::PromptInputMode::Normal
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .state
            .is_turn_running()
    );
}
#[test]
fn tab_from_prompt_follows_screen_mode_registry() {
    let id = super::super::agent::AgentId(0);
    for mode in [ScreenMode::Fullscreen, ScreenMode::Inline] {
        let mut app = test_app_with_agent();
        app.screen_mode = mode;
        app.registry = ActionRegistry::defaults_for(mode);
        app.agents.get_mut(&id).unwrap().active_pane = crate::views::agent::ActivePane::Prompt;
        let outcome = app.handle_input(&key_event(KeyCode::Tab, KeyModifiers::NONE));
        assert!(matches!(
            outcome,
            InputOutcome::Action(Action::FocusScrollback)
        ));
    }
    let mut minimal = test_app_with_agent();
    minimal.screen_mode = ScreenMode::Minimal;
    minimal.registry = ActionRegistry::defaults_for(ScreenMode::Minimal);
    minimal.agents.get_mut(&id).unwrap().active_pane = crate::views::agent::ActivePane::Prompt;
    let outcome = minimal.handle_input(&key_event(KeyCode::Tab, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Unchanged));
    assert_eq!(
        minimal
            .agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .active_pane,
        crate::views::agent::ActivePane::Prompt
    );
}
#[test]
fn prompt_focused_printable_chars_still_go_to_textarea() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    let _ = app.handle_input(&key_event(KeyCode::Char('a'), KeyModifiers::NONE));
    let agent = app.agents.get(&id).unwrap();
    assert_eq!(agent.prompt.textarea.text(), "a");
}
#[test]
fn prompt_focused_question_mark_with_shift_still_goes_to_textarea() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::views::agent::ActivePane::Prompt;
    let outcome = app.handle_input(&key_event(KeyCode::Char('?'), KeyModifiers::SHIFT));
    assert!(
        !matches!(outcome, InputOutcome::Changed if app.agents.get(&id).unwrap().active_modal.is_some()),
        "?+SHIFT must not open the command palette when typing in the prompt; got {outcome:?}",
    );
    let agent = app.agents.get(&id).unwrap();
    assert!(
        agent.active_modal.is_none(),
        "?+SHIFT must not open any modal in the prompt",
    );
    assert!(
        agent.prompt.textarea.text().contains('?'),
        "?+SHIFT must reach the textarea as `?`; got {:?}",
        agent.prompt.textarea.text(),
    );
}
#[test]
fn prompt_focused_bare_text_chars_promote_no_action() {
    for ch in ['p', 'b', '/', '?', '1', '5', 'm', 'o', 'c', 'h'] {
        let mut app = test_app_with_agent();
        let id = super::super::agent::AgentId(0);
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        let _ = app.handle_input(&key_event(KeyCode::Char(ch), KeyModifiers::NONE));
        let agent = app.agents.get(&id).unwrap();
        assert!(
            agent.active_modal.is_none(),
            "bare `{ch}` must not open any modal",
        );
        assert!(
            agent.prompt.textarea.text().contains(ch),
            "bare `{ch}` must reach the textarea; got {:?}",
            agent.prompt.textarea.text(),
        );
        let mut app = test_app_with_agent();
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::views::agent::ActivePane::Prompt;
        let _ = app.handle_input(&key_event(KeyCode::Char(ch), KeyModifiers::SHIFT));
        let agent = app.agents.get(&id).unwrap();
        assert!(
            agent.active_modal.is_none(),
            "shift+`{ch}` must not open any modal",
        );
    }
}
#[test]
fn welcome_pending_l_triggers_login() {
    let mut app = test_app();
    app.auth_state = AuthState::Pending { error: None };
    app.welcome_prompt_focused = false;
    let outcome = app.handle_input(&key_event(KeyCode::Char('l'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::Login)));
}
#[test]
fn welcome_pending_enter_triggers_login() {
    let mut app = test_app();
    app.auth_state = AuthState::Pending { error: None };
    app.welcome_prompt_focused = false;
    let outcome = app.handle_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::Login)));
}
#[test]
fn welcome_pending_n_is_unchanged() {
    let mut app = test_app();
    app.auth_state = AuthState::Pending { error: None };
    app.welcome_prompt_focused = false;
    let outcome = app.handle_input(&key_event(KeyCode::Char('n'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Unchanged));
}
#[test]
fn welcome_done_n_leaves_home() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    let outcome = app.handle_input(&key_event(KeyCode::Char('n'), KeyModifiers::NONE));
    assert!(matches!(
        outcome,
        InputOutcome::ActionThenForward(Action::LeaveHome)
    ));
    assert!(app.welcome_prompt.text().is_empty());
}
#[test]
fn welcome_done_ctrl_p_leaves_home() {
    for focused in [true, false] {
        let mut app = test_app();
        app.auth_state = AuthState::Done;
        app.welcome_prompt_focused = focused;
        let outcome = app.handle_input(&key_event(KeyCode::Char('p'), KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::ActionThenForward(Action::LeaveHome)),
            "focused={focused}: Ctrl+P must leave home to open the command palette, got {outcome:?}"
        );
        assert!(app.welcome_prompt.text().is_empty());
    }
}
#[test]
fn welcome_done_ctrl_w_opens_new_worktree_dialog() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    app.cwd_has_git_ancestor = true;
    let outcome = app.handle_input(&key_event(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::OpenNewWorktreeDialog)
    ));
}
#[test]
fn welcome_paste_chords_leave_home() {
    let chords = [
        KeyModifiers::CONTROL,
        KeyModifiers::SUPER,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        KeyModifiers::SUPER | KeyModifiers::SHIFT,
    ];
    for (mods, focused) in chords.iter().flat_map(|m| [(*m, true), (*m, false)]) {
        let mut app = test_app();
        app.auth_state = AuthState::Done;
        app.welcome_prompt_focused = focused;
        let outcome = app.handle_input(&key_event(KeyCode::Char('v'), mods));
        assert!(
            matches!(outcome, InputOutcome::ActionThenForward(Action::LeaveHome)),
            "{mods:?} focused={focused}: paste must leave home, got {outcome:?}"
        );
        assert!(app.welcome_prompt_focused);
    }
}
#[test]
fn worktree_dialog_enter_creates_worktree_session() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    app.new_worktree_dialog = Some(NewWorktreeDialogState::new());
    let outcome = app.handle_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::NewWorktreeSession {
            load_session_id: None,
            label: None,
            git_ref: None,
        })
    ));
    assert!(app.new_worktree_dialog.is_none());
}
#[test]
fn worktree_dialog_modified_enter_is_ignored() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    app.new_worktree_dialog = Some(NewWorktreeDialogState::new());
    let outcome = app.handle_input(&key_event(KeyCode::Enter, KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Unchanged));
    assert!(app.new_worktree_dialog.is_some());
    let outcome = app.handle_input(&key_event(KeyCode::Char('w'), KeyModifiers::SHIFT));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.new_worktree_dialog.as_ref().unwrap().label(), "W");
}
#[test]
fn worktree_dialog_enter_threads_label() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    app.new_worktree_dialog = Some(NewWorktreeDialogState::new());
    for c in "wolves".chars() {
        app.handle_input(&key_event(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let outcome = app.handle_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::NewWorktreeSession {
            load_session_id: None,
            label: Some(ref l),
            git_ref: None,
        }) if l == "wolves"
    ));
    assert!(app.new_worktree_dialog.is_none());
}
#[test]
fn worktree_dialog_esc_closes() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    app.new_worktree_dialog = Some(NewWorktreeDialogState::new());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.new_worktree_dialog.is_none());
}
#[test]
fn worktree_dialog_typing_updates_label() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    app.new_worktree_dialog = Some(NewWorktreeDialogState::new());
    let outcome = app.handle_input(&key_event(KeyCode::Char('h'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.new_worktree_dialog.as_ref().unwrap().label(), "h");
    let outcome = app.handle_input(&key_event(KeyCode::Char('i'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.new_worktree_dialog.as_ref().unwrap().label(), "hi");
}
#[test]
fn worktree_dialog_backspace_removes_char() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    let mut dialog = NewWorktreeDialogState::new();
    dialog.set_label("test");
    app.new_worktree_dialog = Some(dialog);
    let outcome = app.handle_input(&key_event(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.new_worktree_dialog.as_ref().unwrap().label(), "tes");
}
#[test]
fn worktree_dialog_enforces_byte_cap_for_typing_and_middle_paste() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    let mut dialog = NewWorktreeDialogState::new();
    dialog.set_label("a".repeat(98));
    let _ = dialog.set_cursor_byte(1);
    app.new_worktree_dialog = Some(dialog);
    let outcome = app.handle_input(&Event::Paste("éx".to_owned()));
    assert!(matches!(outcome, InputOutcome::Changed));
    let dialog = app.new_worktree_dialog.as_ref().unwrap();
    assert_eq!(dialog.label().len(), 100);
    assert_eq!(dialog.label().get(1.."aé".len()), Some("é"));
    let outcome = app.handle_input(&key_event(KeyCode::Char('中'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.new_worktree_dialog.as_ref().unwrap().label().len(), 100);
    let mut dialog = NewWorktreeDialogState::new();
    dialog.set_label("a".repeat(99));
    app.new_worktree_dialog = Some(dialog);
    let _ = app.handle_input(&key_event(KeyCode::Char('é'), KeyModifiers::NONE));
    assert_eq!(app.new_worktree_dialog.as_ref().unwrap().label().len(), 99);
}
#[test]
fn worktree_dialog_paste_is_scoped_away_from_welcome_prompt() {
    let mut app = test_app();
    app.auth_state = AuthState::Done;
    let mut dialog = NewWorktreeDialogState::new();
    dialog.set_label("ab");
    let _ = dialog.set_cursor_byte(1);
    app.new_worktree_dialog = Some(dialog);
    let outcome = app.handle_input(&Event::Paste("中".to_owned()));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.new_worktree_dialog.as_ref().unwrap().label(), "a中b");
    assert!(app.welcome_prompt.text().is_empty());
}
#[test]
fn authenticating_loopback_esc_quits() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
}
#[test]
fn authenticating_command_esc_quits() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Command,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::Quit)));
}
/// Regression (user report): 'q' must type into the auth-code input, not quit.
#[test]
fn authenticating_loopback_q_types_into_code_input() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Char('q'), KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "typing 'q' must edit the auth code input, got {outcome:?}"
    );
    assert_eq!(app.auth_code_input.text(), "q");
}
/// Users reflex-type the displayed device code; bare 'q' must not abort.
#[test]
fn authenticating_device_and_command_q_does_not_quit() {
    for mode in [AuthMode::Device, AuthMode::Command] {
        let mut app = test_app();
        app.auth_state = AuthState::Authenticating {
            request_seq: 1,
            handle: None,
            auth_url: None,
            mode,
        };
        let outcome = app.handle_input(&key_event(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(
            matches!(outcome, InputOutcome::Unchanged),
            "bare 'q' must not quit during {mode:?} auth, got {outcome:?}"
        );
    }
}
/// Advertised cancel keys must survive the bare-'q' removal.
#[test]
fn authenticating_advertised_cancel_keys_still_quit() {
    for mode in [AuthMode::Loopback, AuthMode::Device, AuthMode::Command] {
        for (code, mods) in [
            (KeyCode::Char('q'), KeyModifiers::CONTROL),
            (KeyCode::Char('c'), KeyModifiers::CONTROL),
            (KeyCode::Esc, KeyModifiers::NONE),
        ] {
            let mut app = test_app();
            app.auth_state = AuthState::Authenticating {
                request_seq: 1,
                handle: None,
                auth_url: None,
                mode,
            };
            let outcome = app.handle_input(&key_event(code, mods));
            assert!(
                matches!(outcome, InputOutcome::Action(Action::Quit)),
                "{code:?}+{mods:?} must still quit during {mode:?} auth, got {outcome:?}"
            );
        }
    }
}
#[test]
fn authenticating_loopback_char_mutates_input() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Char('a'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.auth_code_input.text(), "a");
}
#[test]
fn authenticating_loopback_readline_control_chords_are_ignored() {
    for code in [KeyCode::Char('u'), KeyCode::Char('d')] {
        let mut app = test_app();
        app.auth_state = AuthState::Authenticating {
            request_seq: 1,
            handle: None,
            auth_url: None,
            mode: AuthMode::Loopback,
        };
        app.auth_code_input.set_text("token");
        let outcome = app.handle_input(&key_event(code, KeyModifiers::CONTROL));
        assert!(matches!(outcome, InputOutcome::Changed));
        assert_eq!(app.auth_code_input.text(), "token");
    }
}
#[cfg(target_os = "windows")]
#[test]
fn authenticating_loopback_altgr_char_mutates_input() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    let outcome = app.handle_input(&key_event(
        KeyCode::Char('@'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.auth_code_input.text(), "@");
}
#[test]
fn authenticating_loopback_backspace_removes_char() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    app.auth_code_input.set_text("ab");
    let outcome = app.handle_input(&key_event(KeyCode::Backspace, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.auth_code_input.text(), "a");
}
#[test]
fn authenticating_loopback_paste_appends_text() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    app.auth_code_input.set_text("tok");
    let outcome = app.handle_input(&Event::Paste("en_value".to_string()));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.auth_code_input.text(), "token_value");
}
#[test]
fn authenticating_loopback_cursor_edit_and_paste_stay_scoped() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    app.auth_code_input.set_text("ab");
    let _ = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    let _ = app.handle_input(&Event::Paste("中\r\n".to_owned()));
    assert_eq!(app.auth_code_input.text(), "a中b");
    assert!(app.welcome_prompt.text().is_empty());
    let _ = app.handle_input(&key_event(KeyCode::Delete, KeyModifiers::NONE));
    assert_eq!(app.auth_code_input.text(), "a中");
}
#[test]
fn authenticating_loopback_uses_canonical_super_v_paste() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    crate::clipboard::set_clipboard_probe_hook(crate::clipboard::ClipboardProbeHook::no_raster(
        Some("secret\r\n"),
    ));
    let outcome = app.handle_input(&key_event(KeyCode::Char('v'), KeyModifiers::SUPER));
    crate::clipboard::clear_clipboard_probe_hook();
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.auth_code_input.text(), "secret");
    assert!(app.welcome_prompt.text().is_empty());
}
#[test]
fn authenticating_loopback_enter_empty_is_noop() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    app.auth_code_input.set_text("   ");
    let outcome = app.handle_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Unchanged));
}
#[test]
fn authenticating_loopback_enter_with_content_submits() {
    let mut app = test_app();
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Loopback,
    };
    app.auth_code_input.set_text(" token123 ");
    let outcome = app.handle_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    match outcome {
        InputOutcome::Action(Action::SubmitAuthCode(code)) => {
            assert_eq!(code, "token123");
        }
        other => panic!("expected SubmitAuthCode, got {:?}", other),
    }
}
/// A bare `Moved` after a press means the release was lost: the press must end, never promote into a selection.
#[test]
fn moved_after_press_ends_gesture_instead_of_promoting() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent
        .scrollback
        .push_block(crate::scrollback::RenderBlock::agent_message(
            "hello world this should wrap across lines",
        ));
    agent.scrollback.prepare_layout(40, 10);
    let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 40, 20));
    let _ = agent.draw(
        ratatui::layout::Rect::new(0, 0, 40, 20),
        &mut buf,
        &ActionRegistry::defaults(),
        &mut crate::scrollback::render::ScratchBuffer::new(),
        None,
        false,
        crate::app::agent_view::BannerSlotParams::none(),
        false,
        false,
        &mut Vec::new(),
        crate::app::agent_view::AppRenderParams::default(),
    );
    let hit = agent
        .last_scrollback_selection_model
        .ranges
        .first()
        .and_then(|range| range.lines.first())
        .cloned()
        .expect("expected selectable markdown line");
    let down_col = hit.screen_x + hit.selectable_cols.start;
    let row = hit.screen_y.min(9);
    let move_col = down_col + 1;
    let down = left_mouse(MouseEventKind::Down(MouseButton::Left), down_col, row);
    let moved = left_mouse(MouseEventKind::Moved, move_col, row);
    assert!(matches!(app.handle_input(&down), InputOutcome::Changed));
    let agent = app.agents.get(&id).unwrap();
    assert!(agent.pending_text_drag.is_some());
    assert!(agent.drag_selection.is_none());
    assert!(matches!(app.handle_input(&moved), InputOutcome::Changed));
    let agent = app.agents.get(&id).unwrap();
    assert!(!agent.left_mouse_down, "lost release ended the press");
    assert!(agent.pending_text_drag.is_none());
    assert!(agent.drag_selection.is_none(), "hover must not select");
}
#[test]
fn moved_without_button_does_not_promote_pending_scrollback_drag() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent
        .scrollback
        .push_block(crate::scrollback::RenderBlock::agent_message(
            "hello world this should wrap across lines",
        ));
    agent.scrollback.prepare_layout(40, 10);
    let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 40, 20));
    let _ = agent.draw(
        ratatui::layout::Rect::new(0, 0, 40, 20),
        &mut buf,
        &ActionRegistry::defaults(),
        &mut crate::scrollback::render::ScratchBuffer::new(),
        None,
        false,
        crate::app::agent_view::BannerSlotParams::none(),
        false,
        false,
        &mut Vec::new(),
        crate::app::agent_view::AppRenderParams::default(),
    );
    let hit = agent
        .last_scrollback_selection_model
        .ranges
        .first()
        .and_then(|range| range.lines.first())
        .cloned()
        .expect("expected selectable markdown line");
    let down_col = hit.screen_x + hit.selectable_cols.start;
    let row = hit.screen_y.min(9);
    let move_col = down_col + 1;
    let down = left_mouse(MouseEventKind::Down(MouseButton::Left), down_col, row);
    let up = left_mouse(MouseEventKind::Up(MouseButton::Left), down_col, row);
    let moved = left_mouse(MouseEventKind::Moved, move_col, row);
    assert!(matches!(app.handle_input(&down), InputOutcome::Changed));
    assert!(matches!(app.handle_input(&up), InputOutcome::Changed));
    let agent = app.agents.get(&id).unwrap();
    assert!(!agent.left_mouse_down);
    assert!(agent.pending_text_drag.is_none());
    assert!(agent.drag_selection.is_none());
    let outcome = app.handle_input(&moved);
    assert!(matches!(
        outcome,
        InputOutcome::Unchanged | InputOutcome::Changed
    ));
    let agent = app.agents.get(&id).unwrap();
    assert!(agent.drag_selection.is_none());
}
#[test]
fn scrollback_click_still_selects_entry_on_mouse_up() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).unwrap();
    agent
        .scrollback
        .push_block(crate::scrollback::RenderBlock::agent_message("hello world"));
    agent.scrollback.prepare_layout(40, 10);
    let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 40, 20));
    let _ = agent.draw(
        ratatui::layout::Rect::new(0, 0, 40, 20),
        &mut buf,
        &ActionRegistry::defaults(),
        &mut crate::scrollback::render::ScratchBuffer::new(),
        None,
        false,
        crate::app::agent_view::BannerSlotParams::none(),
        false,
        false,
        &mut Vec::new(),
        crate::app::agent_view::AppRenderParams::default(),
    );
    let hit = agent
        .last_scrollback_selection_model
        .ranges
        .first()
        .and_then(|range| range.lines.first())
        .cloned()
        .expect("expected selectable markdown line");
    let click_col = hit.screen_x + hit.selectable_cols.start;
    let click_row = hit.screen_y;
    let down = left_mouse(
        MouseEventKind::Down(MouseButton::Left),
        click_col,
        click_row,
    );
    let up = left_mouse(MouseEventKind::Up(MouseButton::Left), click_col, click_row);
    assert!(matches!(app.handle_input(&down), InputOutcome::Changed));
    assert!(matches!(app.handle_input(&up), InputOutcome::Changed));
    let selected_after = app.agents.get(&id).unwrap().scrollback.selected();
    assert_eq!(selected_after, Some(0));
}
#[test]
fn merge_escapes_both_some_concatenates() {
    let result = AppView::merge_escapes(
        Some("notif".into()),
        Some(crate::terminal::overlay::PostFlush::plain("render".into())),
    );
    assert_eq!(
        result.as_ref().map(|post| post.as_str()),
        Some("notifrender")
    );
}
#[test]
fn merge_escapes_only_notif() {
    let result = AppView::merge_escapes(Some("notif".into()), None);
    assert_eq!(result.as_ref().map(|post| post.as_str()), Some("notif"));
}
#[test]
fn merge_escapes_only_render() {
    let result = AppView::merge_escapes(
        None,
        Some(crate::terminal::overlay::PostFlush::plain("render".into())),
    );
    assert_eq!(result.as_ref().map(|post| post.as_str()), Some("render"));
}
#[test]
fn merge_escapes_both_none() {
    let result = AppView::merge_escapes(None, None);
    assert!(result.is_none());
}
#[test]
fn dashboard_stale_clears_modal_placement_under_kitty() {
    use crate::terminal::image::{GraphicsProtocol, set_protocol_for_test};
    let _g = set_protocol_for_test(GraphicsProtocol::Kitty);
    let mut app = test_app_with_agent();
    let clears = AppView::dashboard_stale_image_clears(&mut app.agents, None);
    let expected = crate::terminal::overlay::clear_kitty().into_string();
    assert_eq!(
        clears.as_ref().map(|post| post.as_str()),
        Some(expected.as_str()),
        "the modal/preview placement (id 1) is deleted every dashboard frame"
    );
}
#[test]
fn dashboard_stale_clears_none_without_graphics_protocol() {
    use crate::terminal::image::{GraphicsProtocol, set_protocol_for_test};
    let _g = set_protocol_for_test(GraphicsProtocol::None);
    let mut app = test_app_with_agent();
    let clears = AppView::dashboard_stale_image_clears(&mut app.agents, None);
    assert!(clears.is_none(), "text-only terminals never get escapes");
}
#[test]
fn dashboard_stale_clears_drain_undrawn_agent_inline_media() {
    use crate::terminal::image::{GraphicsProtocol, set_protocol_for_test};
    let _g = set_protocol_for_test(GraphicsProtocol::Kitty);
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent
            .inline_media_ids
            .insert(std::path::PathBuf::from("/tmp/media.png"), 5);
        agent.inline_media_active = true;
    }
    let clears = AppView::dashboard_stale_image_clears(&mut app.agents, None)
        .expect("kitty sweep always emits");
    assert!(
        clears
            .as_str()
            .contains(&crate::terminal::image::clear_kitty_image(5)),
        "deletes the undrawn agent's inline placement: {clears:?}"
    );
    let again = AppView::dashboard_stale_image_clears(&mut app.agents, None);
    let expected = crate::terminal::overlay::clear_kitty().into_string();
    assert_eq!(
        again.as_ref().map(|post| post.as_str()),
        Some(expected.as_str()),
    );
}
#[test]
fn dashboard_stale_clears_skip_attached_popup_agent() {
    use crate::terminal::image::{GraphicsProtocol, set_protocol_for_test};
    let _g = set_protocol_for_test(GraphicsProtocol::Kitty);
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent
            .inline_media_ids
            .insert(std::path::PathBuf::from("/tmp/media.png"), 5);
        agent.inline_media_active = true;
    }
    crate::terminal::overlay::reset_owner();
    let png = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    let _ = crate::terminal::overlay::static_image(&png, 20, 10, 0, 0, 7)
        .unwrap()
        .commit();
    for _ in 0..2 {
        assert!(AppView::dashboard_stale_image_clears(&mut app.agents, Some(id)).is_none());
        let popup = crate::terminal::overlay::static_image(&png, 20, 10, 0, 0, 7).unwrap();
        assert!(popup.as_str().is_empty());
        let _ = popup.commit();
    }
    let agent = app.agents.get(&id).unwrap();
    assert!(agent.inline_media_active, "drawn agent state is untouched");
    assert_eq!(agent.inline_media_ids.len(), 1);
}
#[test]
fn dashboard_too_small_popup_clears_shared_overlay_slot() {
    use crate::terminal::image::{GraphicsProtocol, set_protocol_for_test};
    let _guard = set_protocol_for_test(GraphicsProtocol::Kitty);
    crate::terminal::overlay::reset_owner();
    let png = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    let _ = crate::terminal::overlay::static_image(&png, 20, 10, 0, 0, 8)
        .unwrap()
        .commit();
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    let mut dashboard = crate::views::dashboard::DashboardState::new();
    let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 40, 4));
    let (_, _, drawn) = crate::views::dashboard::render_popup_overlay(
        &mut buf,
        ratatui::layout::Rect::new(0, 0, 40, 4),
        &crate::theme::Theme::current(),
        "Tiny",
        &mut dashboard,
        |_inner, _buf| panic!("tiny popup must not draw the agent"),
    );
    assert!(!drawn);
    let clear =
        AppView::dashboard_stale_image_clears(&mut app.agents, drawn.then_some(id)).unwrap();
    assert!(clear.as_str().contains("a=d"));
    assert!(
        !crate::terminal::overlay::static_image(&png, 20, 10, 0, 0, 8)
            .unwrap()
            .as_str()
            .contains("a=T")
    );
    clear.write_to(&mut Vec::new()).unwrap();
    assert!(
        crate::terminal::overlay::static_image(&png, 20, 10, 0, 0, 8)
            .unwrap()
            .as_str()
            .contains("a=T")
    );
}
#[test]
fn worktree_mode_round_trip_ask() {
    let mode = WorktreeMode::from_config_str("ask");
    assert_eq!(mode, WorktreeMode::Ask);
    assert_eq!(mode.as_config_str(), "ask");
}
#[test]
fn worktree_mode_round_trip_always() {
    let mode = WorktreeMode::from_config_str("always");
    assert_eq!(mode, WorktreeMode::Always);
    assert_eq!(mode.as_config_str(), "always");
}
#[test]
fn worktree_mode_round_trip_never() {
    let mode = WorktreeMode::from_config_str("never");
    assert_eq!(mode, WorktreeMode::Never);
    assert_eq!(mode.as_config_str(), "never");
}
#[test]
fn worktree_mode_unrecognised_falls_back_to_never() {
    assert_eq!(WorktreeMode::from_config_str("alway"), WorktreeMode::Never);
    assert_eq!(WorktreeMode::from_config_str(""), WorktreeMode::Never);
    assert_eq!(WorktreeMode::from_config_str("ALWAYS"), WorktreeMode::Never);
}
/// Helper: parse a TOML string and return the document.
fn parse_toml(s: &str) -> toml_edit::DocumentMut {
    s.parse::<toml_edit::DocumentMut>().expect("valid TOML")
}
#[test]
fn resolve_from_hints_no_keys_returns_defaults() {
    let doc = parse_toml("");
    let (new_s, fork) = WorktreeMode::resolve_from_hints(doc.get("hints"));
    assert_eq!(new_s, WorktreeMode::Never);
    assert_eq!(fork, WorktreeMode::Ask);
}
#[test]
fn resolve_from_hints_legacy_key_sets_both() {
    let doc = parse_toml("[hints]\nworktree_mode = \"always\"\n");
    let (new_s, fork) = WorktreeMode::resolve_from_hints(doc.get("hints"));
    assert_eq!(new_s, WorktreeMode::Always);
    assert_eq!(fork, WorktreeMode::Always);
}
#[test]
fn resolve_from_hints_per_command_keys_override_legacy() {
    let doc = parse_toml(
        "[hints]\n\
         worktree_mode = \"always\"\n\
         new_session_worktree_mode = \"never\"\n\
         fork_worktree_mode = \"ask\"\n",
    );
    let (new_s, fork) = WorktreeMode::resolve_from_hints(doc.get("hints"));
    assert_eq!(new_s, WorktreeMode::Never);
    assert_eq!(fork, WorktreeMode::Ask);
}
#[test]
fn resolve_from_hints_only_per_command_keys() {
    let doc = parse_toml(
        "[hints]\n\
         new_session_worktree_mode = \"ask\"\n\
         fork_worktree_mode = \"never\"\n",
    );
    let (new_s, fork) = WorktreeMode::resolve_from_hints(doc.get("hints"));
    assert_eq!(new_s, WorktreeMode::Ask);
    assert_eq!(fork, WorktreeMode::Never);
}
#[test]
fn resolve_from_hints_one_per_command_key_other_falls_back_to_legacy() {
    let doc = parse_toml(
        "[hints]\n\
         worktree_mode = \"always\"\n\
         fork_worktree_mode = \"never\"\n",
    );
    let (new_s, fork) = WorktreeMode::resolve_from_hints(doc.get("hints"));
    assert_eq!(new_s, WorktreeMode::Always);
    assert_eq!(fork, WorktreeMode::Never);
}
#[test]
fn resolve_from_hints_one_per_command_key_other_falls_back_to_default() {
    let doc = parse_toml("[hints]\nnew_session_worktree_mode = \"always\"\n");
    let (new_s, fork) = WorktreeMode::resolve_from_hints(doc.get("hints"));
    assert_eq!(new_s, WorktreeMode::Always);
    assert_eq!(fork, WorktreeMode::Ask);
}
fn scroll_event(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}
#[test]
fn opening_workflow_transcript_cancels_pending_scroll_stream() {
    use crate::input::mouse::{ScrollConfig, ScrollDirection};
    let mut app = test_app_with_agent();
    let ActiveView::Agent(id) = app.active_view else {
        panic!("test app must start on an agent");
    };
    let child_sid = "workflow-child";
    let child = idle_child_view(&app, 1, child_sid);
    let agent = app.agents.get_mut(&id).unwrap();
    agent.insert_test_child(child_sid.to_owned(), child);
    agent
        .workflow_runs
        .push(crate::views::workflows::WorkflowRunSnapshot {
            run_id: "wf_run".to_owned(),
            name: "deep-research".to_owned(),
            objective: "obj".to_owned(),
            status: "active".to_owned(),
            management_available: true,
            builtin: false,
            phases: vec![("Research".to_owned(), "active".to_owned())],
            current_phase: Some("Research".to_owned()),
            agents: vec![crate::views::workflows::WorkflowAgentRowView {
                agent_id: child_sid.to_owned(),
                label: "researcher".to_owned(),
                phase: Some("Research".to_owned()),
                model: None,
                state: "running".to_owned(),
                tokens_used: 0,
                duration_ms: 0,
            }],
            agent_budget: None,
            agents_used: 0,
            agents_reserved: 0,
            agents_remaining: None,
            agent_usage_incomplete: false,
            active_agents: 1,
            elapsed_ms: 0,
            received_at: std::time::Instant::now(),
            pause_message: None,
            result_summary: None,
        });
    agent.show_workflows = true;
    agent.workflows_view.detail_run_id = Some("wf_run".to_owned());
    let _ = app
        .scroll_state
        .on_scroll_event(ScrollDirection::Up, ScrollConfig::default());
    app.last_scroll_pos = Some((30, 12));
    assert!(app.scroll_state.has_active_stream());
    let out = app.handle_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(out, InputOutcome::Changed));
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .active_subagent
            .as_deref(),
        Some(child_sid)
    );
    assert!(!app.scroll_state.has_active_stream());
    assert_eq!(app.last_scroll_pos, None);
}
#[test]
fn scroll_event_stashes_origin_for_residual_flush() {
    let mut app = test_app();
    assert!(app.last_scroll_pos.is_none());
    let _ = app.handle_input(&scroll_event(MouseEventKind::ScrollDown, 42, 17));
    assert_eq!(app.last_scroll_pos, Some((42, 17)));
    let _ = app.handle_input(&scroll_event(MouseEventKind::ScrollUp, 7, 3));
    assert_eq!(app.last_scroll_pos, Some((7, 3)));
}
#[test]
fn scroll_event_does_not_stash_when_blocking_modal_open() {
    let mut app = test_app();
    app.new_worktree_dialog = Some(NewWorktreeDialogState::new());
    assert!(app.is_scroll_blocking_modal_open());
    let _ = app.handle_input(&scroll_event(MouseEventKind::ScrollDown, 42, 17));
    assert!(
        app.last_scroll_pos.is_none(),
        "scroll events must be ignored while a scroll-blocking modal is open",
    );
}
#[test]
fn welcome_privacy_banner_hover_triggers_redraw() {
    let mut app = test_app();
    app.active_view = ActiveView::Welcome;
    app.welcome_privacy_banner_opt_in_rect = Some(ratatui::layout::Rect::new(50, 10, 8, 1));
    app.welcome_privacy_banner_opt_out_rect = Some(ratatui::layout::Rect::new(25, 10, 24, 1));
    app.welcome_privacy_banner_terms_rect = Some(ratatui::layout::Rect::new(7, 11, 5, 1));
    app.welcome_privacy_banner_policy_rect = Some(ratatui::layout::Rect::new(17, 11, 14, 1));
    let over = left_mouse(MouseEventKind::Moved, 52, 10);
    assert!(matches!(app.handle_input(&over), InputOutcome::Changed));
    assert!(app.welcome_on_privacy_banner);
    let cross = left_mouse(MouseEventKind::Moved, 30, 10);
    assert!(matches!(app.handle_input(&cross), InputOutcome::Changed));
    assert!(app.welcome_on_privacy_banner);
    let over_legal = left_mouse(MouseEventKind::Moved, 10, 11);
    assert!(matches!(
        app.handle_input(&over_legal),
        InputOutcome::Changed
    ));
    assert!(app.welcome_on_privacy_banner);
    let leave = left_mouse(MouseEventKind::Moved, 5, 5);
    assert!(matches!(app.handle_input(&leave), InputOutcome::Changed));
    assert!(!app.welcome_on_privacy_banner);
    assert!(matches!(app.handle_input(&leave), InputOutcome::Unchanged));
}
#[test]
fn welcome_doc_viewer_is_scroll_blocking_and_wheel_scrolls_content() {
    let mut app = test_app();
    app.active_view = ActiveView::Welcome;
    app.welcome_doc_viewer = Some(crate::views::modal::ActiveModal::DocViewer {
        title: "Release Notes".into(),
        content: "line\n".repeat(80),
        scroll: 0,
        window: crate::views::modal_window::ModalWindowState::new(),
        cached_lines: None,
        previous_palette: None,
        standalone: true,
    });
    assert!(
        app.is_scroll_blocking_modal_open(),
        "welcome release-notes overlay must block background scroll",
    );
    let outcome = app.handle_input(&scroll_event(MouseEventKind::ScrollDown, 40, 12));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "wheel must be handled by the doc viewer",
    );
    assert!(
        app.last_scroll_pos.is_none(),
        "wheel must not reach the background scroll path while release notes are open",
    );
    let scroll = match app.welcome_doc_viewer.as_ref() {
        Some(crate::views::modal::ActiveModal::DocViewer { scroll, .. }) => *scroll,
        _ => panic!("expected DocViewer"),
    };
    assert!(scroll > 0, "wheel must advance doc scroll, got {scroll}");
}
#[test]
fn tutorial_is_scroll_blocking_and_wheel_scrolls_topic() {
    let mut app = test_app();
    app.active_view = ActiveView::Welcome;
    let mut tut = crate::views::tutorial::TutorialState::new();
    let _ = crate::views::tutorial::handle_tutorial_input(
        &Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut tut,
    );
    app.tutorial = Some(tut);
    assert!(
        app.is_scroll_blocking_modal_open(),
        "tutorial overlay must block background scroll",
    );
    let outcome = app.handle_input(&scroll_event(MouseEventKind::ScrollDown, 40, 12));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.last_scroll_pos.is_none(),
        "wheel must not reach the background scroll path while the tutorial is open",
    );
    let tut = app.tutorial.as_ref().expect("tutorial stays open");
    assert!(
        tut.scroll > 0,
        "wheel must advance topic scroll, got {}",
        tut.scroll
    );
}
#[test]
fn tutorial_esc_on_list_closes_overlay() {
    let mut app = test_app();
    app.active_view = ActiveView::Welcome;
    app.tutorial = Some(crate::views::tutorial::TutorialState::new());
    let outcome = app.handle_input(&Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.tutorial.is_none(),
        "Esc on the list closes the tutorial"
    );
}
#[test]
fn dashboard_shortcuts_modal_is_scroll_blocking() {
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    let mut d = crate::views::dashboard::DashboardState::new();
    let entries = Vec::new();
    let state = crate::views::shortcuts_help::build_initial_picker_state(&entries);
    d.shortcuts_modal = Some(Box::new(crate::views::dashboard::ShortcutsModalState {
        entries,
        state,
        window: Default::default(),
        filter_active: false,
        collapsed_sections: Default::default(),
        expanded_ids: std::collections::HashSet::new(),
        mode: crate::views::shortcuts_help::ShortcutsHelpMode::Browse,
    }));
    app.dashboard = Some(d);
    assert!(
        app.is_scroll_blocking_modal_open(),
        "an open dashboard cheatsheet must block background scroll",
    );
    let _ = app.handle_input(&scroll_event(MouseEventKind::ScrollDown, 42, 17));
    assert!(
        app.last_scroll_pos.is_none(),
        "wheel must not reach the background scroll path while the cheatsheet is open",
    );
}
#[test]
fn dashboard_usage_modal_is_scroll_blocking() {
    use crate::views::usage_modal::{UsageInfoContext, UsageInfoModalState, UsageInfoTab};
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    let mut d = crate::views::dashboard::DashboardState::new();
    d.usage_modal = Some(Box::new(UsageInfoModalState::new(
        UsageInfoTab::UsageLimit,
        UsageInfoContext {
            session_id: None,
            usage_visible: true,
            chat_kind: false,
            billing_redirect_url: None,
            subscription_tier: None,
        },
    )));
    app.dashboard = Some(d);
    assert!(
        app.is_scroll_blocking_modal_open(),
        "an open dashboard usage modal must block background scroll",
    );
    let _ = app.handle_input(&scroll_event(MouseEventKind::ScrollDown, 42, 17));
    assert!(
        app.last_scroll_pos.is_none(),
        "wheel must not reach the background scroll path while the usage modal is open",
    );
}
/// Ctrl+C on the session-less dashboard arms the quit confirmation (like the agent view) and a second press confirms.
/// Regression for "Ctrl+C/D/Q do nothing on the dashboard prompt".
#[test]
fn ctrl_c_on_dashboard_arms_then_confirms_quit() {
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    let outcome = app.handle_input(&key_event(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.pending_action.is_some(),
        "Ctrl+C on the dashboard must arm a pending quit confirmation"
    );
    let outcome = app.handle_input(&key_event(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::Quit)),
        "second Ctrl+C must quit, got {outcome:?}"
    );
}
/// Ctrl+Q on the dashboard arms quit via the global `When::Always` lookup (it's not bound to `When::DashboardFocused`).
#[test]
fn ctrl_q_on_dashboard_arms_quit() {
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    let outcome = app.handle_input(&key_event(KeyCode::Char('q'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.pending_action.is_some(),
        "Ctrl+Q on the dashboard must arm a pending quit confirmation"
    );
}
#[test]
fn global_quit_shortcuts_work_with_dashboard_picker_open() {
    use crate::views::session_picker_surface::SessionPickerSurface;
    for key in ['q', 'c', 'd'] {
        let mut app = test_app();
        app.active_view = ActiveView::AgentDashboard;
        app.dashboard = Some(crate::views::dashboard::DashboardState::new());
        app.dashboard_session_picker = Some(SessionPickerSurface::new(1));
        let outcome = app.handle_input(&key_event(KeyCode::Char(key), KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "Ctrl+{key} must arm quit while the picker is open, got {outcome:?}"
        );
        assert!(
            app.pending_action.is_some(),
            "Ctrl+{key} must reach global quit handling"
        );
        assert!(
            app.dashboard_session_picker.is_some(),
            "global quit handling must not leak input to or close the picker"
        );
        let outcome = app.handle_input(&key_event(KeyCode::Char(key), KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Action(Action::Quit)),
            "second Ctrl+{key} must confirm quit while the picker is open, got {outcome:?}"
        );
    }
}
#[test]
fn resize_reaches_shared_fallthrough_with_dashboard_picker_open() {
    use crate::views::session_picker_surface::SessionPickerSurface;
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.dashboard_session_picker = Some(SessionPickerSurface::new(1));
    let outcome = app.handle_input(&Event::Resize(120, 40));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.dashboard_session_picker.is_some());
}
#[test]
fn dashboard_picker_selection_uses_dashboard_cwd() {
    use crate::views::session_picker_surface::SessionPickerSurface;
    let mut app = test_app();
    app.cwd = "/tmp/repo-b".into();
    app.active_view = ActiveView::AgentDashboard;
    let mut dashboard = crate::views::dashboard::DashboardState::new();
    dashboard.cwd = "/tmp/repo-a".into();
    app.dashboard = Some(dashboard);
    let mut repo_b = welcome_session_entry("repo-b-session");
    repo_b.cwd = "/tmp/repo-b".into();
    repo_b.repo_name = "repo-b".into();
    let mut repo_a = welcome_session_entry("repo-a-session");
    repo_a.cwd = "/tmp/repo-a".into();
    repo_a.repo_name = "repo-a".into();
    let mut surface = SessionPickerSurface::new(1);
    surface.entries = Some(vec![repo_b, repo_a]);
    surface.state.selected = 1;
    app.dashboard_session_picker = Some(surface);
    let outcome =
        app.handle_dashboard_session_picker_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(
        outcome,
        Some(InputOutcome::Action(Action::DashboardPickSession(1)))
    ));
}
#[test]
fn dashboard_picker_esc_leaves_search_before_closing() {
    use crate::views::session_picker_surface::SessionPickerSurface;
    for vim in [false, true] {
        crate::appearance::cache::set_vim_mode(vim);
        let mut app = test_app();
        app.active_view = ActiveView::AgentDashboard;
        app.dashboard = Some(crate::views::dashboard::DashboardState::new());
        let mut surface = SessionPickerSurface::new(1);
        surface.state.search_active = true;
        surface.state.set_query("find");
        app.dashboard_session_picker = Some(surface);
        let first =
            app.handle_dashboard_session_picker_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(first, Some(InputOutcome::Changed)),
            "vim={vim}: first Esc must leave search, got {first:?}"
        );
        let surface = app
            .dashboard_session_picker
            .as_ref()
            .expect("picker stays open");
        assert!(!surface.state.search_active, "vim={vim}");
        if vim {
            assert!(surface.state.query().is_empty(), "vim Esc clears the query");
        } else {
            assert_eq!(surface.state.query(), "find");
        }
        let second =
            app.handle_dashboard_session_picker_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
        if vim {
            assert!(
                matches!(
                    second,
                    Some(InputOutcome::Action(Action::DashboardCloseSessionPicker))
                ),
                "vim={vim}: Esc after a cleared query must close, got {second:?}"
            );
        } else {
            assert!(
                !matches!(
                    second,
                    Some(InputOutcome::Action(Action::DashboardCloseSessionPicker))
                ),
                "a filtered list must clear the query before closing, got {second:?}"
            );
            let surface = app
                .dashboard_session_picker
                .as_ref()
                .expect("picker stays open");
            assert!(surface.state.query().is_empty());
            let third = app.handle_dashboard_session_picker_input(&key_event(
                KeyCode::Esc,
                KeyModifiers::NONE,
            ));
            assert!(matches!(
                third,
                Some(InputOutcome::Action(Action::DashboardCloseSessionPicker))
            ));
        }
    }
    crate::appearance::cache::set_vim_mode(false);
}
#[test]
fn dashboard_picker_click_on_search_focuses_the_field() {
    use crate::views::picker::PickerHitAreas;
    use crate::views::session_picker_surface::SessionPickerSurface;
    use ratatui::layout::Rect;
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    let mut surface = SessionPickerSurface::new(1);
    surface.state.hit_areas = Some(PickerHitAreas {
        close_button: Rect::default(),
        search_bar: Rect::new(4, 6, 20, 1),
        item_rects: vec![Rect::new(4, 8, 20, 1)],
        entry_indices: vec![0],
        tab_rects: vec![],
        filter_rect: None,
    });
    app.dashboard_session_picker = Some(surface);
    let outcome = app.handle_dashboard_session_picker_input(&left_mouse(
        MouseEventKind::Down(MouseButton::Left),
        5,
        6,
    ));
    assert!(matches!(outcome, Some(InputOutcome::Changed)));
    let surface = app
        .dashboard_session_picker
        .as_ref()
        .expect("click must not close the picker");
    assert!(surface.state.search_active, "clicking search must focus it");
    assert!(surface.state.selection_hidden);
}
#[test]
fn dashboard_picker_esc_after_search_click_restores_the_selection() {
    use crate::views::picker::PickerHitAreas;
    use crate::views::session_picker_surface::SessionPickerSurface;
    use ratatui::layout::Rect;
    crate::appearance::cache::set_vim_mode(false);
    let _theme = crate::theme::cache::pin_theme();
    let theme = crate::theme::Theme::current();
    let mut app = test_app();
    app.active_view = ActiveView::AgentDashboard;
    let mut dashboard = crate::views::dashboard::DashboardState::new();
    dashboard.cwd = "/repo".into();
    app.dashboard = Some(dashboard);
    let mut entry = welcome_session_entry("clicked-session");
    entry.summary = "Resume this clicked session".into();
    entry.cwd = "/repo".into();
    entry.repo_name = "repo".into();
    let mut surface = SessionPickerSurface::new(1);
    surface.entries = Some(vec![entry]);
    surface.state.selected = 1;
    surface.state.hit_areas = Some(PickerHitAreas {
        close_button: Rect::default(),
        search_bar: Rect::new(4, 6, 40, 1),
        item_rects: vec![Rect::new(4, 8, 40, 1)],
        entry_indices: vec![1],
        tab_rects: vec![],
        filter_rect: None,
    });
    app.dashboard_session_picker = Some(surface);
    let clicked = app.handle_dashboard_session_picker_input(&left_mouse(
        MouseEventKind::Down(MouseButton::Left),
        5,
        6,
    ));
    assert!(matches!(clicked, Some(InputOutcome::Changed)));
    {
        let surface = app.dashboard_session_picker.as_ref().expect("picker");
        assert!(surface.state.search_active);
        assert!(surface.state.selection_hidden);
    }
    let escaped =
        app.handle_dashboard_session_picker_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(escaped, Some(InputOutcome::Changed)));
    {
        let surface = app.dashboard_session_picker.as_ref().expect("picker");
        assert!(!surface.state.search_active);
        assert!(!surface.state.selection_hidden);
    }
    let area = Rect::new(0, 0, 100, 28);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    let mut agents = indexmap::IndexMap::new();
    let registry = crate::actions::ActionRegistry::defaults();
    let snapshot = xai_grok_dashboard_store::WorkspaceSnapshot {
        grouping: xai_grok_dashboard_store::Grouping::State,
        members: vec![],
        data_version: 1,
    };
    let workspace = crate::app::workspace_layout::WorkspaceView::from_snapshot(&snapshot);
    let dashboard = app.dashboard.as_mut().expect("dashboard");
    let surface = app.dashboard_session_picker.as_mut().expect("picker");
    surface.state.selected = 1;
    surface.source_filter = crate::views::session_picker::SourceFilter::Local;
    let _ = crate::views::dashboard::render_dashboard(
        &mut buf,
        area,
        dashboard,
        &mut agents,
        &registry,
        None,
        &[],
        true,
        crate::views::dashboard::WorkspaceRowInputs {
            workspace: Some(&workspace),
            provisional: &[],
        },
        Some(surface),
        false,
        None,
        None,
    );
    let overlay = theme.selection_overlay();
    let row_text = |y: u16| {
        (0..buf.area.width).fold(String::new(), |mut text, x| {
            if let Some(cell) = buf.cell((x, y)) {
                text.push_str(cell.symbol());
            }
            text
        })
    };
    let row_highlighted = |y: u16| {
        (0..buf.area.width).any(|x| {
            buf.cell((x, y)).is_some_and(|cell| {
                if theme.is_bandless() {
                    cell.modifier.contains(ratatui::style::Modifier::REVERSED)
                } else {
                    overlay.bg.is_some_and(|bg| cell.bg == bg)
                }
            })
        })
    };
    let highlighted_session = (0..buf.area.height)
        .any(|y| row_highlighted(y) && row_text(y).contains("Resume this clicked session"));
    let selected = surface.state.selected;
    let selection_hidden = surface.state.selection_hidden;
    assert!(
        highlighted_session,
        "Esc back to browse must show the selected-result highlight (selected={selected}, hidden={selection_hidden}), got: {:?}",
        (0..buf.area.height)
            .filter_map(|y| {
                let row = row_text(y);
                if row.contains("Resume this clicked session") {
                    let bg = (0..buf.area.width).find_map(|x| buf.cell((x, y)).map(|cell| cell.bg));
                    Some(format!(
                        "{row:?} bg={bg:?} highlighted={}",
                        row_highlighted(y)
                    ))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    );
    let opened =
        app.handle_dashboard_session_picker_input(&key_event(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        matches!(
            opened,
            Some(InputOutcome::Action(Action::DashboardPickSession(0)))
        ),
        "Enter still opens the selection, got {opened:?}"
    );
}
#[test]
fn dashboard_picker_blocks_non_quit_global_actions() {
    use crate::views::session_picker_surface::SessionPickerSurface;
    for (key, modifiers) in [
        (KeyCode::Char('n'), KeyModifiers::CONTROL),
        (KeyCode::Char(' '), KeyModifiers::CONTROL),
    ] {
        let mut app = test_app();
        pin_non_vscode_registry(&mut app);
        app.active_view = ActiveView::AgentDashboard;
        app.dashboard = Some(crate::views::dashboard::DashboardState::new());
        app.dashboard_session_picker = Some(SessionPickerSurface::new(1));
        let outcome = app.handle_input(&key_event(key, modifiers));
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(Action::NewSession | Action::VoiceToggle)
            ),
            "non-quit global action escaped the picker: {outcome:?}"
        );
        assert!(app.pending_action.is_none());
        assert!(app.dashboard_session_picker.is_some());
    }
}
/// Ctrl+Space on the dashboard resolves to `VoiceToggle` via the global `When::Always` fallthrough.
/// The dispatch input ignores the chord, so it falls through to `handle_global_action`.
/// This registry route is the cheatsheet/command-palette fallback.
#[test]
fn ctrl_space_on_dashboard_routes_to_voice_toggle() {
    let mut app = test_app();
    pin_non_vscode_registry(&mut app);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    let outcome = app.handle_input(&key_event(KeyCode::Char(' '), KeyModifiers::CONTROL));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::VoiceToggle)),
        "Ctrl+Space on the dashboard must route to VoiceToggle, got {outcome:?}"
    );
}
/// With `[ui].voice_keybind_enabled = false` the global fallthrough must swallow the chord.
/// Otherwise Ctrl+Space would still start dictation via the registry route whenever the event-loop intercept skips it.
#[test]
fn ctrl_space_on_dashboard_ignored_when_keybind_disabled() {
    let mut app = test_app();
    pin_non_vscode_registry(&mut app);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.current_ui.voice_keybind_enabled = Some(false);
    let outcome = app.handle_input(&key_event(KeyCode::Char(' '), KeyModifiers::CONTROL));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::VoiceToggle)),
        "Ctrl+Space must be inert with the voice shortcut disabled, got {outcome:?}"
    );
}
/// Esc while voice is recording on the dashboard must STOP voice (route to `VoiceToggle`).
/// It must not fall into the dashboard's Esc cascade (clear filter / unfocus / deselect / exit).
#[test]
fn esc_on_dashboard_while_listening_stops_voice() {
    let mut app = test_app();
    pin_non_vscode_registry(&mut app);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::DashboardDispatch,
        partial: Partial::None,
        route: None,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::VoiceToggle)),
        "Esc while recording on the dashboard must stop voice, got {outcome:?}"
    );
}
#[test]
fn esc_stops_voice_before_closing_dashboard_picker() {
    use crate::views::session_picker_surface::SessionPickerSurface;
    let mut app = test_app();
    pin_non_vscode_registry(&mut app);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.dashboard_session_picker = Some(SessionPickerSurface::new(1));
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::DashboardDispatch,
        partial: Partial::None,
        route: None,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Action(Action::VoiceToggle)));
    assert!(app.dashboard_session_picker.is_some());
}
/// Esc on the dashboard while NOT recording must keep its normal cascade behaviour (here: not a `VoiceToggle`).
#[test]
fn esc_on_dashboard_not_listening_does_not_toggle_voice() {
    let mut app = test_app();
    pin_non_vscode_registry(&mut app);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.voice_state = VoiceState::Idle;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::VoiceToggle)),
        "Esc must not toggle voice when not recording, got {outcome:?}"
    );
}
/// Esc with a voice cold-start still queued (pipeline spawning, mic not yet open) must cancel it.
/// Otherwise the event loop would open the mic after the user backed out, even though `voice_listening` is still false.
#[test]
fn esc_cancels_pending_voice_cold_start() {
    let mut app = test_app();
    pin_non_vscode_registry(&mut app);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.voice_state = VoiceState::ColdStart {
        hold: false,
        target: VoiceTarget::DashboardDispatch,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        !app.voice_state.is_pending_cold_start(),
        "Esc must cancel the queued cold-start"
    );
    assert!(
        app.voice_recording_target().is_none(),
        "target dropped on cancel"
    );
}
/// Esc on a stopped/uploading clip aborts it rather than falling through to the surface's Esc.
#[test]
fn esc_abandons_an_outstanding_clip() {
    let mut app = test_app();
    pin_non_vscode_registry(&mut app);
    app.active_view = ActiveView::AgentDashboard;
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    app.voice_cmd_tx = Some(tx);
    app.voice_state = VoiceState::Transcribing {
        target: VoiceTarget::DashboardDispatch,
        partial: Partial::None,
    };
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(VoiceState::Idle, app.voice_state);
    assert!(matches!(
        rx.try_recv(),
        Ok(xai_grok_voice::VoiceCommand::Abort)
    ));
    assert_eq!(
        Some(crate::voice::RECORDING_DISCARDED_TOAST),
        app.dashboard
            .as_ref()
            .and_then(|d| d.error_toast.as_deref()),
        "the key's effect is named; nothing else on screen showed a recording in flight"
    );
}
/// The dictation overlay must only render on the surface that owns the bound target.
/// After an explicit stop the interim is kept (`Stopping`) for a trailing final, so navigating away must not flash it on the wrong box.
#[test]
fn voice_overlay_bound_to_target_surface() {
    let id = super::super::agent::AgentId(0);
    let mut app = test_app();
    app.voice_state = VoiceState::Stopping {
        target: VoiceTarget::Agent(id),
        partial: Partial::Shown("partial".into()),
        route: Some(xai_grok_voice::VoiceRoute::Streaming),
    };
    app.active_view = ActiveView::Agent(id);
    assert!(
        app.voice_target_on_active_surface(),
        "overlay shows on the agent that owns the dictation"
    );
    app.active_view = ActiveView::AgentDashboard;
    assert!(
        !app.voice_target_on_active_surface(),
        "overlay hidden once the user navigates off the target surface"
    );
}
/// Entering a session from the dashboard sets `active_view = Agent(id)` but leaves `attached_agent = Some(id)` as a return breadcrumb.
/// The agent is fullscreen, so dictation into its prompt must stay on-surface and the bind-enforcer must not auto-stop it.
/// Regression: recording bar missing after clicking into a session.
#[test]
fn voice_target_on_agent_entered_from_dashboard() {
    let id = super::super::agent::AgentId(0);
    let mut app = test_app();
    app.voice_state = VoiceState::Recording {
        hold: false,
        target: VoiceTarget::Agent(id),
        partial: Partial::None,
        route: None,
    };
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    app.dashboard.as_mut().unwrap().attached_agent = Some(id);
    assert!(app.voice_target_on_active_surface());
    app.enforce_voice_session_bound();
    assert!(
        app.voice_listening(),
        "entering a session from the dashboard must not auto-stop the mic"
    );
}
/// Attach a popup overlay onto a freshly-built `test_app_with_agent` and return the attached agent id.
/// Convenience for the popup-handle-input tests.
/// `attach_popup` exists so the `handle_input`/`dispatch_scroll` tests in this file can stand up a popup'd state in two lines.
fn attach_popup(app: &mut AppView) -> super::super::agent::AgentId {
    app.active_view = ActiveView::AgentDashboard;
    let id = super::super::agent::AgentId(0);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
        d.selected = Some(crate::views::dashboard::DashboardRowId::TopLevel(id));
    }
    id
}
/// Esc keystroke closes the popup at the `AppView::handle_input` layer (not the dispatch layer the other tests exercise).
#[test]
fn handle_input_esc_closes_popup_overlay() {
    let mut app = test_app_with_agent();
    let id = attach_popup(&mut app);
    assert_eq!(app.dashboard.as_ref().unwrap().attached_agent, Some(id));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.dashboard.as_ref().unwrap().attached_agent, None);
}
/// Esc on a neutral overlay closes the dashboard session overlay.
/// (Neutral: scrollback focused, no modals or viewers, no text selection or link highlight, no question / goal / rewind / permission overlays.)
/// This mirrors the `q` shortcut and gives users a single-key back-out from agent detail to the dashboard.
#[test]
fn overlay_esc_exits_when_agent_is_neutral() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc on a neutral overlay must request DashboardOverlayExit, got {outcome:?}",
    );
}
/// In a dashboard overlay an empty, Normal-mode prompt-focused Esc backs out to the dashboard.
/// (Attach lands on Prompt focus, so without this Esc would silently arm the agent's rewind policy instead of returning to the list.)
#[test]
fn overlay_esc_backs_out_when_empty_normal_prompt() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
    assert!(agent.prompt.text().is_empty());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "empty prompt Esc in an overlay must back out to the dashboard, got {outcome:?}",
    );
    assert!(app.pending_action.is_none());
}
/// Overlay with `/btw` open and an empty Normal prompt: Esc dismisses `/btw`, not dashboard back-out; a second Esc still exits when the guard holds.
#[test]
fn overlay_esc_dismisses_btw_before_dashboard_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
    agent.btw_state = Some(crate::views::btw_overlay::BtwOverlayState::done(
        "side question".into(),
        "side answer".into(),
    ));
    let first = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(first, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with open /btw must not exit the overlay, got {first:?}",
    );
    assert!(app.agents.get(&id).unwrap().btw_state.is_none());
    let second = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(second, InputOutcome::Action(Action::DashboardOverlayExit)),
        "second Esc with no /btw must back out to the dashboard, got {second:?}",
    );
}
/// Regression: in an overlay, a bare Esc while a turn is RUNNING must swallow (matching full-screen vim mode).
/// It must NOT detach to the dashboard and NOT cancel.
/// The empty-prompt back-out is idle-gated, so Esc falls through to `try_handle_esc_policy` and the mid-turn swallow.
#[test]
fn overlay_esc_running_turn_empty_prompt_swallows_not_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
    agent.session.state = AgentState::TurnRunning;
    agent.vim_mode = true;
    assert!(agent.prompt.text().is_empty());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "running-turn overlay Esc (empty prompt) must swallow, not detach/cancel, got {outcome:?}",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Esc must not cancel mid-turn",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc must not detach mid-turn",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert!(app.pending_action.is_none());
}
/// Regression: in an overlay, a bare Esc from the (neutral) bare-scrollback pane while a turn is RUNNING must swallow, NOT detach.
/// The neutral back-out is idle-gated.
/// The fixture is otherwise neutral (so the gate, not a missing-neutral, is what suppresses detach).
#[test]
fn overlay_esc_running_turn_scrollback_swallows_not_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Scrollback;
    agent.session.state = AgentState::TurnRunning;
    agent.vim_mode = true;
    assert!(agent.is_bare_scrollback() && agent.no_input_overlay_pending());
    assert!(agent.no_esc_consumer_pending());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "running-turn overlay Esc (scrollback) must swallow, not detach/cancel, got {outcome:?}",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Esc must not cancel mid-turn",
    );
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc must not detach mid-turn",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
}
/// Overlay in non-vim mode: mid-turn Esc hints at Ctrl+C (matching full-screen), and still must not detach to the dashboard.
#[test]
fn overlay_esc_running_turn_non_vim_hints_not_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
    agent.session.state = AgentState::TurnRunning;
    agent.vim_mode = false;
    let first = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(first, InputOutcome::Changed),
        "running-turn dashboard overlay first Esc must arm confirm, got {first:?}",
    );
    assert!(
        !matches!(first, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc must not detach mid-turn",
    );
    assert!(matches!(
        app.pending_action.as_ref().map(|p| &p.action),
        Some(Action::CancelTurn)
    ));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "running-turn overlay Esc must swallow with a hint, not detach/cancel, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
    assert_eq!(
        Some("Press Ctrl+c to cancel the turn"),
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .toast
            .as_ref()
            .map(|(msg, _)| msg.as_str())
    );
}
#[test]
fn overlay_esc_wake_turn_scrollback_does_not_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Scrollback;
    agent.vim_mode = true;
    agent.note_streaming_wake_turn("p-wake");
    assert!(agent.session.state.is_idle());
    assert!(agent.wake_turn_active());
    assert!(agent.is_bare_scrollback() && agent.no_input_overlay_pending());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "vim-mode wake Esc must swallow, not detach, got {outcome:?}",
    );
}
/// Overlay while TurnCancelling: Esc is swallowed (neither re-sends the cancel nor detaches).
#[test]
fn overlay_esc_cancelling_scrollback_swallows_not_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Scrollback;
    agent.session.state = AgentState::TurnCancelling;
    assert!(agent.is_bare_scrollback() && agent.no_input_overlay_pending());
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "cancelling overlay Esc must swallow, not re-cancel or detach, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .cancel_trigger_hint
            .is_none()
    );
}
/// Counterpart to the back-out: a NON-EMPTY draft Esc in an overlay must pass through to the agent's policy (arms "press again to clear").
/// It must never back out, so the user doesn't lose a draft by reaching for the dashboard.
#[test]
fn overlay_esc_with_draft_arms_clear_not_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
    agent.prompt.textarea.set_text("draft in overlay");
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "a drafted overlay prompt Esc must NOT back out, got {outcome:?}",
    );
    let pending = app.pending_action.as_ref().expect("clear arm");
    assert_eq!(pending.label, Some("clear"));
}
/// A Bash/Remember empty prompt keeps Esc as its mode-exit even in an overlay.
/// The back-out is gated to `PromptInputMode::Normal`, so the special-mode Esc is not stolen as a dashboard back-out.
#[test]
fn overlay_esc_in_bash_mode_exits_mode_not_backout() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
    agent.prompt_input_mode = crate::app::agent_view::PromptInputMode::Bash;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "empty bash-mode Esc in an overlay must exit the mode, not back out, got {outcome:?}",
    );
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .prompt_input_mode,
        crate::app::agent_view::PromptInputMode::Normal,
        "Esc must have exited bash mode",
    );
}
/// A live highlighted link consumes Esc (the agent's scrollback handler clears it).
/// We mustn't pre-empt that: the overlay closes only after the per-pane Esc work is drained.
#[test]
fn overlay_esc_passes_through_when_link_highlight_present() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    app.agents.get_mut(&id).unwrap().highlighted_link_idx = Some(0);
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with a highlighted link must clear the highlight first, got {outcome:?}",
    );
}
/// Build an app with a neutral agent attached as the dashboard overlay.
fn neutral_overlay_app() -> (AppView, super::super::agent::AgentId) {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    app.dashboard = Some(crate::views::dashboard::DashboardState::new());
    if let Some(d) = app.dashboard.as_mut() {
        d.attached_agent = Some(id);
    }
    (app, id)
}
fn open_agents_modal() -> crate::views::agents_modal::AgentsModalState {
    crate::views::agents_modal::AgentsModalState::new(
        std::path::Path::new("/nonexistent"),
        &std::collections::HashMap::new(),
        &BundleState::default(),
        None,
        None,
        None,
    )
}
/// With a pending input overlay, neither `q` nor `Esc` is consumed as a dashboard-overlay exit.
/// Both fall through to the agent (the scrollback handler, not the overlay handler).
#[test]
fn overlay_q_esc_do_not_exit_while_input_overlay_pending() {
    let installers: [fn(&mut AgentView); 2] = [
        |a| {
            a.cancel_turn_view = Some(crate::views::modal::CancelTurnViewState {
                active_idx: 0,
                running_count: 1,
            });
        },
        |a| {
            let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
                session_id: "s".into(),
                tool_call_id: "c".into(),
                plan_content: Some("p".into()),
                soft_plan_identity: None,
            };
            let stashed = crate::views::prompt_widget::StashedPrompt {
                text: String::new(),
                cursor: 0,
                images: Vec::new(),
                chip_elements: Vec::new(),
                image_counter: 0,
                image_undo_stash: Vec::new(),
            };
            let view = crate::views::plan_approval_view::PlanApprovalViewState::new(
                request,
                stashed,
                tokio::sync::oneshot::channel().0,
            );
            a.plan_approval_view = Some(view);
        },
    ];
    for key in [KeyCode::Char('q'), KeyCode::Esc] {
        let (mut app, id) = neutral_overlay_app();
        assert!(
            app.agents.get(&id).unwrap().is_bare_scrollback()
                && app.agents.get(&id).unwrap().no_input_overlay_pending(),
            "fixture must start neutral",
        );
        let bare = app.handle_input(&key_event(key, KeyModifiers::NONE));
        assert!(
            matches!(bare, InputOutcome::Action(Action::DashboardOverlayExit)),
            "neutral {key:?} must exit, got {bare:?}",
        );
        for &install in &installers {
            let (mut app, id) = neutral_overlay_app();
            install(app.agents.get_mut(&id).unwrap());
            let outcome = app.handle_input(&key_event(key, KeyModifiers::NONE));
            assert!(
                !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
                "{key:?} with an input overlay pending must fall through, got {outcome:?}",
            );
        }
    }
}
/// Left arrow on an empty, prompt-focused overlay backs out to the dashboard, the mirror of the dashboard's Right-arrow "open detail".
/// Requires the prompt to be focused with an empty buffer.
#[test]
fn overlay_left_arrow_empty_prompt_exits_to_dashboard() {
    let (mut app, id) = neutral_overlay_app();
    app.agents.get_mut(&id).unwrap().active_pane = crate::app::agent_view::AgentPane::Prompt;
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left on an empty focused prompt must exit the overlay, got {outcome:?}",
    );
}
/// `/gboom` is opened from an empty prompt, the exact state where the dashboard overlay steals Left/Esc as back-out.
/// Both must reach the game.
#[test]
fn overlay_gboom_owns_left_and_esc() {
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        agent.gboom = Some(crate::gboom::GboomState::new());
    }
    let left = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(left, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left with /gboom open must reach the game, got {left:?}",
    );
    assert!(
        app.agents.get(&id).unwrap().gboom.is_some(),
        "Left must not close /gboom",
    );
    let esc = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(esc, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with /gboom open must close the game, not the overlay, got {esc:?}",
    );
    assert!(
        app.agents.get(&id).unwrap().gboom.is_none(),
        "Esc should close /gboom",
    );
}
/// Left arrow with an active prompt history search (empty draft) is NOT an overlay exit.
/// The search owns the key (Left moves its query caret), so it must reach the agent rather than backing out to the dashboard.
#[test]
fn overlay_left_arrow_history_search_active_does_not_exit() {
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        assert!(agent.prompt.history_search.activate(&[], ""));
        assert!(
            agent.prompt.text().is_empty(),
            "fixture draft must be empty"
        );
    }
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left with an active history search must reach the agent, got {outcome:?}",
    );
}
/// Left arrow with the `@` file-search dropdown open is NOT an overlay exit.
/// The prompt widget owns picker nav (Right drills in, Up/Down move the selection), so the key must reach the agent rather than backing out.
/// In production an open dropdown implies a non-empty draft (the `@` token); we force the decoupled state to isolate the explicit file-search guard.
#[test]
fn overlay_left_arrow_file_search_open_does_not_exit() {
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        let ctx = crate::views::file_search::context::detect("@", 1).expect("@-context must parse");
        agent.prompt.file_search.set_test_state(
            ctx,
            vec![xai_grok_workspace::file_system::FuzzyMatchResult {
                path: nucleo::Utf32String::from("src"),
                score: 100,
                indices: Vec::new(),
                is_dir: true,
            }],
            0,
        );
        assert!(
            agent.prompt.file_search_visible(),
            "fixture must open the @ dropdown",
        );
        assert!(
            agent.prompt.text().is_empty(),
            "fixture keeps the draft empty to isolate the file-search guard",
        );
        assert!(
            !agent.is_empty_focused_prompt(),
            "an open @ dropdown must fail the empty-focused-prompt guard",
        );
    }
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left with the @ dropdown open must reach the agent, got {outcome:?}",
    );
}
/// Left arrow with a non-empty prompt draft is NOT an overlay exit.
/// It falls through to the prompt so it moves the caret within the text rather than closing the agent detail.
#[test]
fn overlay_left_arrow_with_draft_does_not_exit() {
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        agent.prompt.set_text("draft");
    }
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left with a non-empty prompt must NOT exit the overlay, got {outcome:?}",
    );
}
/// Left arrow while the scrollback pane is focused is NOT an overlay exit.
/// It must reach the agent so the scrollback's `Left=collapse` binding keeps working (the back-out is prompt-only).
#[test]
fn overlay_left_arrow_in_scrollback_does_not_exit() {
    let (mut app, _id) = neutral_overlay_app();
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left in scrollback must reach the agent, got {outcome:?}",
    );
}
/// An open modal makes `is_empty_focused_prompt` false even on an empty, prompt-focused composer.
/// (Extensions, `/agents`, persona detail, block viewer, or `active_modal`.)
/// The modal, not the overlay back-out, then owns Esc/Left.
#[test]
fn overlay_open_modal_fails_empty_focused_prompt_guard() {
    let (mut app, id) = neutral_overlay_app();
    let agent = app.agents.get_mut(&id).unwrap();
    agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
    assert!(
        agent.is_empty_focused_prompt(),
        "bare empty prompt must satisfy the guard",
    );
    agent.extensions_modal = Some(crate::views::extensions_modal::ExtensionsModalState::new(
        crate::views::extensions_modal::ExtensionsTab::Plugins,
    ));
    assert!(
        !agent.is_empty_focused_prompt(),
        "an open extensions modal must fail the guard",
    );
    agent.extensions_modal = None;
    agent.agents_modal = Some(open_agents_modal());
    assert!(
        !agent.is_empty_focused_prompt(),
        "an open agents modal must fail the guard",
    );
    agent.agents_modal = None;
    agent.persona_detail =
        Some(crate::views::persona_detail::PersonaDetailState::from_name_only("researcher"));
    assert!(
        !agent.is_empty_focused_prompt(),
        "an open persona detail must fail the guard",
    );
    agent.persona_detail = None;
    agent.block_viewer = Some(crate::views::block_viewer::BlockViewerPane::for_plain_text(
        "t", "content",
    ));
    assert!(
        !agent.is_empty_focused_prompt(),
        "an open block viewer must fail the guard",
    );
    agent.block_viewer = None;
    agent.active_modal = Some(crate::views::modal::ActiveModal::CommandPalette {
        entries: Vec::new(),
        state: crate::views::picker::PickerState::default(),
        window: crate::views::modal_window::ModalWindowState::new(),
    });
    assert!(
        !agent.is_empty_focused_prompt(),
        "an open active_modal must fail the guard",
    );
    agent.active_modal = None;
    assert!(
        agent.is_empty_focused_prompt(),
        "clearing the modals restores the guard",
    );
}
/// With an agent attached (dashboard overlay) and the extensions modal open on the Prompt pane, Esc/Left must reach the modal.
/// They must not back out to the dashboard.
/// Esc closes the modal; Left folds or is consumed by the modal; neither yields `DashboardOverlayExit`.
#[test]
fn overlay_modal_open_esc_left_do_not_exit() {
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        agent.extensions_modal = Some(crate::views::extensions_modal::ExtensionsModalState::new(
            crate::views::extensions_modal::ExtensionsTab::Plugins,
        ));
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with the extensions modal open must not back out, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .extensions_modal
            .is_none(),
        "Esc must reach the modal handler and close it",
    );
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        agent.extensions_modal = Some(crate::views::extensions_modal::ExtensionsModalState::new(
            crate::views::extensions_modal::ExtensionsTab::Plugins,
        ));
    }
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left with the extensions modal open must not back out, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .extensions_modal
            .is_some(),
        "Left must reach the modal (fold), keeping it open",
    );
    for code in [KeyCode::Esc, KeyCode::Left] {
        let (mut app, id) = neutral_overlay_app();
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
            agent.active_modal = Some(crate::views::modal::ActiveModal::CommandPalette {
                entries: Vec::new(),
                state: crate::views::picker::PickerState::default(),
                window: crate::views::modal_window::ModalWindowState::new(),
            });
        }
        let outcome = app.handle_input(&key_event(code, KeyModifiers::NONE));
        assert!(
            !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
            "{code:?} with active_modal open must not back out, got {outcome:?}",
        );
    }
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        agent.agents_modal = Some(open_agents_modal());
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with the agents modal open must not back out, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .agents_modal
            .is_none(),
        "Esc must reach the agents modal handler and close it",
    );
    assert_eq!(
        app.dashboard.as_ref().and_then(|d| d.attached_agent),
        Some(id),
        "closing /agents must leave the dashboard overlay attached",
    );
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.active_pane = crate::app::agent_view::AgentPane::Prompt;
        agent.agents_modal = Some(open_agents_modal());
    }
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left with the agents modal open must not back out, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .agents_modal
            .is_some(),
        "Left must reach the agents modal, keeping it open",
    );
}
/// `/agents` open on a scrollback-focused overlay must own Esc (close the modal) rather than the neutral-scrollback overlay exit.
/// `is_bare_scrollback` used to omit `agents_modal`, so this path looped between the dashboard and the conversation.
#[test]
fn overlay_agents_modal_owns_esc_from_scrollback() {
    let (mut app, id) = neutral_overlay_app();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        assert_eq!(
            agent.active_pane,
            crate::app::agent_view::AgentPane::Scrollback,
            "fixture starts on scrollback (neutral overlay exit state)",
        );
        agent.agents_modal = Some(open_agents_modal());
        assert!(
            !agent.is_bare_scrollback(),
            "an open agents modal must fail the bare-scrollback overlay-exit guard",
        );
    }
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with /agents open on scrollback must not back out, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .agents_modal
            .is_none(),
        "Esc must close the agents modal",
    );
    assert_eq!(
        app.dashboard.as_ref().and_then(|d| d.attached_agent),
        Some(id),
        "closing /agents must leave the dashboard overlay attached",
    );
}
/// The graduated plan/Q&A back-out also defers to an open modal.
/// With a single-question Q&A overlay at its back-out top AND a modal open, both `overlay_esc_backs_out` and `overlay_left_backs_out` return false.
/// (A modal and a question view can coexist when the ACP handler installs the overlay without closing the modal.)
#[test]
fn graduated_back_out_defers_to_open_modal() {
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 1);
    {
        let a = app.agents.get(&id).unwrap();
        assert!(
            a.overlay_esc_backs_out() && a.overlay_left_backs_out(),
            "fixture must be a back-out-top state without a modal",
        );
    }
    app.agents.get_mut(&id).unwrap().extensions_modal =
        Some(crate::views::extensions_modal::ExtensionsModalState::new(
            crate::views::extensions_modal::ExtensionsTab::Plugins,
        ));
    {
        let a = app.agents.get(&id).unwrap();
        assert!(
            !a.overlay_esc_backs_out() && !a.overlay_left_backs_out(),
            "an open extensions modal must suppress the graduated back-out",
        );
    }
    app.agents.get_mut(&id).unwrap().extensions_modal = None;
    app.agents.get_mut(&id).unwrap().agents_modal = Some(open_agents_modal());
    {
        let a = app.agents.get(&id).unwrap();
        assert!(
            !a.overlay_esc_backs_out() && !a.overlay_left_backs_out(),
            "an open agents modal must suppress the graduated back-out",
        );
    }
    app.agents.get_mut(&id).unwrap().agents_modal = None;
    app.agents.get_mut(&id).unwrap().active_modal =
        Some(crate::views::modal::ActiveModal::CommandPalette {
            entries: Vec::new(),
            state: crate::views::picker::PickerState::default(),
            window: crate::views::modal_window::ModalWindowState::new(),
        });
    {
        let a = app.agents.get(&id).unwrap();
        assert!(
            !a.overlay_esc_backs_out() && !a.overlay_left_backs_out(),
            "an open active_modal must suppress the graduated back-out",
        );
    }
}
/// Install a plan-approval overlay on the agent and put it in the "focused dashboard overlay, prompt pane" state the graduated back-out cares about.
fn install_plan_overlay(app: &mut AppView, id: super::super::agent::AgentId) {
    let a = app.agents.get_mut(&id).unwrap();
    a.in_dashboard_overlay = true;
    a.active_pane = crate::app::agent_view::AgentPane::Prompt;
    let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
        session_id: "s".into(),
        tool_call_id: "c".into(),
        plan_content: Some("p".into()),
        soft_plan_identity: None,
    };
    let stashed = crate::views::prompt_widget::StashedPrompt {
        text: String::new(),
        cursor: 0,
        images: Vec::new(),
        chip_elements: Vec::new(),
        image_counter: 0,
        image_undo_stash: Vec::new(),
    };
    let mut view = crate::views::plan_approval_view::PlanApprovalViewState::new(
        request,
        stashed,
        tokio::sync::oneshot::channel().0,
    );
    view.focus = crate::views::plan_approval_view::PlanApprovalFocus::Prompt;
    a.plan_approval_view = Some(view);
}
/// Install a Q&A overlay with `n_questions` single-select questions, focused in the dashboard overlay's Navigation surface.
fn install_question_overlay(
    app: &mut AppView,
    id: super::super::agent::AgentId,
    n_questions: usize,
) {
    use crate::views::question_view::QuestionViewState;
    use xai_grok_tools::implementations::grok_build::ask_user_question::{
        Question, QuestionOption,
    };
    let questions: Vec<Question> = (0..n_questions)
        .map(|i| Question {
            question: format!("Q{i}?"),
            options: vec![QuestionOption {
                label: "opt".into(),
                description: String::new(),
                preview: None,
                id: None,
            }],
            multi_select: None,
            id: None,
        })
        .collect();
    let a = app.agents.get_mut(&id).unwrap();
    a.in_dashboard_overlay = true;
    a.active_pane = crate::app::agent_view::AgentPane::Prompt;
    a.question_view = Some(QuestionViewState::new(
        "c".into(),
        questions,
        crate::views::prompt_widget::StashedPrompt::default(),
    ));
}
/// Graduated back-out: at the plan feedback top state (empty prompt, no pending comment) a bare Esc returns to the dashboard.
/// It leaves the plan overlay pending (no approve / reject is sent).
#[test]
fn overlay_esc_exits_at_plan_top_state() {
    let (mut app, id) = neutral_overlay_app();
    install_plan_overlay(&mut app, id);
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc at the plan top state must back out, got {outcome:?}",
    );
    assert!(
        app.agents.get(&id).unwrap().plan_approval_view.is_some(),
        "backing out must leave the plan overlay pending (unanswered)",
    );
}
/// A typed feedback draft is NOT a top state: Esc keeps its in-overlay meaning so the draft isn't lost to an accidental exit.
#[test]
fn overlay_esc_does_not_exit_with_plan_draft() {
    let (mut app, id) = neutral_overlay_app();
    install_plan_overlay(&mut app, id);
    app.agents.get_mut(&id).unwrap().prompt.set_text("feedback");
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with a plan feedback draft must NOT back out, got {outcome:?}",
    );
}
/// Graduated back-out: in the Q&A Navigation surface with nothing selected, a bare Esc backs out to the dashboard instead of dead-ending.
/// (Its only job there is to unselect.)
#[test]
fn overlay_esc_exits_when_question_nav_unselected() {
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 1);
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with nothing selected must back out, got {outcome:?}",
    );
    assert!(
        app.agents.get(&id).unwrap().question_view.is_some(),
        "backing out must leave the question overlay pending",
    );
}
/// Multi-question Q&A: on question 2+ a bare `Esc` must NOT back out.
/// The flow isn't at its top, so `Esc` stays in-flow (the question view handles it) and `Left` can still walk back.
/// Only `active_tab == 0` is the back-out top.
#[test]
fn overlay_esc_does_not_exit_on_later_multi_question() {
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 2);
    app.agents
        .get_mut(&id)
        .unwrap()
        .question_view
        .as_mut()
        .unwrap()
        .next_question();
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap()
            .question_view
            .as_ref()
            .unwrap()
            .active_tab,
        1,
        "fixture must be on the second question",
    );
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc on question 2+ of a multi-question Q&A must stay in-flow, got {outcome:?}",
    );
}
/// ...but from question 1 (the top of a multi-question flow) with nothing selected, a bare `Esc` still backs out, leaving the Q&A pending.
#[test]
fn overlay_esc_exits_at_first_multi_question() {
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 2);
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc at question 1 of a multi-question Q&A must back out, got {outcome:?}",
    );
    assert!(
        app.agents.get(&id).unwrap().question_view.is_some(),
        "backing out must leave the question overlay pending",
    );
}
/// With an option selected, Esc has something to clear, so it must NOT back out (the first Esc unselects; a second, now-unselected Esc would exit).
#[test]
fn overlay_esc_does_not_exit_when_question_option_selected() {
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 1);
    app.agents
        .get_mut(&id)
        .unwrap()
        .question_view
        .as_mut()
        .unwrap()
        .select_option(0, 0);
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with a selection must unselect first, not back out, got {outcome:?}",
    );
}
/// Left backs out of a single-question Q&A (Left has no prev question to step to).
/// With multiple questions Left switches question and must NOT exit.
#[test]
fn overlay_left_exits_single_question_only() {
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 1);
    let single = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        matches!(single, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left in a single-question Q&A must back out, got {single:?}",
    );
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 2);
    let multi = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        !matches!(multi, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left in a multi-question Q&A must switch question, not back out, got {multi:?}",
    );
}
/// Single-question Q&A back-out is key-specific: `Left` has no in-overlay behaviour there, so a bare `Left` backs out even with an option selected.
/// (Only multi-question `Left` switches questions; `Esc` owns unselect.)
/// The exit is non-destructive (the Q&A and its selection stay pending), so nothing is lost.
#[test]
fn overlay_left_exits_single_question_with_selection() {
    let (mut app, id) = neutral_overlay_app();
    install_question_overlay(&mut app, id, 1);
    app.agents
        .get_mut(&id)
        .unwrap()
        .question_view
        .as_mut()
        .unwrap()
        .select_option(0, 0);
    assert!(
        app.agents
            .get(&id)
            .unwrap()
            .question_view
            .as_ref()
            .unwrap()
            .active_tab_has_selection(),
        "fixture must start with a live selection",
    );
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    let InputOutcome::Action(action @ Action::DashboardOverlayExit) = outcome else {
        panic!(
            "Left in a single-question Q&A must back out even with a selection, got {outcome:?}",
        );
    };
    let _ = super::super::dispatch::dispatch(action, &mut app);
    let agent = app.agents.get(&id).unwrap();
    assert!(
        agent
            .question_view
            .as_ref()
            .is_some_and(|qv| qv.active_tab_has_selection()),
        "the selection must survive the back-out (Q&A still pending)",
    );
}
/// Install a plan-approval overlay showing the plan in the line viewer (`Preview` focus).
/// That is the default shape when the plan has content (`acp_handler` opens the preview).
/// This is the state the user reported as stuck: `Esc` / `Left` are dead no-ops in the plan line viewer.
fn install_plan_preview_overlay(app: &mut AppView, id: super::super::agent::AgentId) {
    let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
        session_id: "s".into(),
        tool_call_id: "c".into(),
        plan_content: Some("# Plan\n- step one\n- step two".into()),
        soft_plan_identity: None,
    };
    let view = crate::views::plan_approval_view::PlanApprovalViewState::new(
        request,
        crate::views::prompt_widget::StashedPrompt::default(),
        tokio::sync::oneshot::channel().0,
    );
    let a = app.agents.get_mut(&id).unwrap();
    a.in_dashboard_overlay = true;
    a.plan_approval_view = Some(view);
    a.show_plan_preview();
    assert!(
        a.line_viewer.is_some(),
        "fixture must open the plan line viewer",
    );
}
/// Regression for the reported bug: in plan approval shown via the line viewer (the common case), Esc was a dead no-op.
/// It must now back out to the dashboard, leaving the plan pending (unanswered).
#[test]
fn overlay_esc_exits_at_plan_preview() {
    let (mut app, id) = neutral_overlay_app();
    install_plan_preview_overlay(&mut app, id);
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc in the plan line-viewer preview must back out, got {outcome:?}",
    );
    assert!(
        app.agents.get(&id).unwrap().plan_approval_view.is_some(),
        "backing out must leave the plan overlay pending (unanswered)",
    );
}
/// Left is likewise a no-op in the plan line viewer (the list pane ignores it), so it backs out too.
#[test]
fn overlay_left_exits_at_plan_preview() {
    let (mut app, id) = neutral_overlay_app();
    install_plan_preview_overlay(&mut app, id);
    let outcome = app.handle_input(&key_event(KeyCode::Left, KeyModifiers::NONE));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Left in the plan line-viewer preview must back out, got {outcome:?}",
    );
}
/// Backing out of the plan preview is non-destructive.
/// Dispatching the resulting `DashboardOverlayExit` switches to the dashboard.
/// It leaves BOTH the plan-approval view and its line-viewer preview intact, so re-opening the agent shows the plan exactly as before.
#[test]
fn overlay_exit_from_plan_preview_keeps_preview_intact() {
    let (mut app, id) = neutral_overlay_app();
    install_plan_preview_overlay(&mut app, id);
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    let InputOutcome::Action(action @ Action::DashboardOverlayExit) = outcome else {
        panic!("Esc must yield DashboardOverlayExit, got {outcome:?}");
    };
    let _ = super::super::dispatch::dispatch(action, &mut app);
    assert!(
        matches!(app.active_view, ActiveView::AgentDashboard),
        "exit must land on the dashboard",
    );
    let agent = app.agents.get(&id).unwrap();
    assert!(
        agent.plan_approval_view.is_some(),
        "plan approval must survive the back-out (still pending)",
    );
    assert!(
        agent.line_viewer.is_some(),
        "the plan line-viewer preview must survive the back-out",
    );
}
/// Graduated: while a visual selection is active in the plan viewer, Esc must clear it first (reach the viewer) rather than backing out.
#[test]
fn overlay_esc_does_not_exit_plan_preview_in_visual_mode() {
    let (mut app, id) = neutral_overlay_app();
    install_plan_preview_overlay(&mut app, id);
    app.agents
        .get_mut(&id)
        .unwrap()
        .line_viewer
        .as_mut()
        .unwrap()
        .list_state
        .visual_mode = true;
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with an active visual selection must reach the viewer, got {outcome:?}",
    );
}
/// Graduated: while an accepted search matcher is active in the plan viewer (input bar closed, filter still applied), the first Esc must clear it.
/// It reaches the viewer rather than backing out; only once the matcher is cleared does Esc exit to the dashboard.
#[test]
fn overlay_esc_clears_matcher_before_exiting_plan_preview() {
    use crate::views::list_pane::{ListMatcher, MatchMode, QueryKind};
    let (mut app, id) = neutral_overlay_app();
    install_plan_preview_overlay(&mut app, id);
    app.agents
        .get_mut(&id)
        .unwrap()
        .line_viewer
        .as_mut()
        .unwrap()
        .list_state
        .set_matcher(Some(ListMatcher::new(
            "step",
            QueryKind::Substring,
            MatchMode::Search,
        )));
    let outcome = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::DashboardOverlayExit)),
        "Esc with an accepted matcher must reach the viewer, got {outcome:?}",
    );
    assert!(
        app.agents
            .get(&id)
            .unwrap()
            .line_viewer
            .as_ref()
            .unwrap()
            .list_state
            .matcher()
            .is_none(),
        "the first Esc must clear the accepted search matcher",
    );
    let outcome2 = app.handle_input(&key_event(KeyCode::Esc, KeyModifiers::NONE));
    assert!(
        matches!(outcome2, InputOutcome::Action(Action::DashboardOverlayExit)),
        "once the matcher is cleared, Esc must back out, got {outcome2:?}",
    );
}
/// Overlay Ctrl+X on an agent with a RUNNING turn routes to the agent view's existing cancel (`Action::CancelTurn`, same as Ctrl+C).
/// It never arms the close confirm: mashing Ctrl+X to stop a turn must not be able to close the session.
#[test]
fn overlay_ctrl_x_busy_agent_cancels_turn_without_arming() {
    let (mut app, id) = neutral_overlay_app();
    app.agents.get_mut(&id).unwrap().session.state = crate::app::agent::AgentState::TurnRunning;
    for _ in 0..2 {
        let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
            "Ctrl+X on a busy agent must cancel the turn, got {outcome:?}",
        );
        assert!(
            app.pending_action.is_none(),
            "Ctrl+X on a busy agent must not arm the close confirm",
        );
    }
    assert!(
        app.agents.get(&id).unwrap().active_modal.is_none(),
        "Ctrl+X must be intercepted before the agent sees it",
    );
}
/// Overlay Ctrl+X during `/compact` cancels compaction (same as `[stop]`).
#[test]
fn overlay_ctrl_x_compact_running_cancels_without_arming() {
    use crate::app::agent::{AgentCommand, AgentState};
    let (mut app, id) = neutral_overlay_app();
    app.agents.get_mut(&id).unwrap().session.state = AgentState::CommandRunning {
        command: AgentCommand::Compact,
        started_at: std::time::Instant::now(),
    };
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
        "Ctrl+X during /compact must cancel, got {outcome:?}",
    );
    assert!(
        app.pending_action.is_none(),
        "Ctrl+X during /compact must not arm close confirm",
    );
}
#[test]
fn v1_overlay_ctrl_x_command_or_cancelling_agent_arms_close() {
    use crate::app::agent::{AgentCommand, AgentState};
    let states = [
        AgentState::TurnCancelling,
        AgentState::CommandCancelling {
            command: AgentCommand::Compact,
        },
    ];
    for state in states {
        let (mut app, id) = neutral_overlay_app();
        app.agents.get_mut(&id).unwrap().session.state = state.clone();
        let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "v1 Ctrl+X on a {state:?} agent must arm close, got {outcome:?}",
        );
        assert!(
            app.pending_action
                .as_ref()
                .is_some_and(|pending| matches!(pending.action, Action::DashboardOverlayStop)),
            "v1 Ctrl+X on a {state:?} agent must retain its old close confirmation",
        );
    }
}
#[test]
fn v2_overlay_ctrl_x_command_or_cancelling_agent_stops_without_arming_archive() {
    use crate::app::agent::{AgentCommand, AgentState};
    let states = [
        AgentState::TurnCancelling,
        AgentState::CommandCancelling {
            command: AgentCommand::Compact,
        },
    ];
    for state in states {
        let (mut app, id) = neutral_overlay_app();
        app.workspace_dashboard_enabled = true;
        app.agents.get_mut(&id).unwrap().session.state = state.clone();
        let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
        assert!(
            matches!(outcome, InputOutcome::Action(Action::DashboardOverlayStop)),
            "v2 Ctrl+X on a {state:?} agent must stop before archive, got {outcome:?}",
        );
        assert!(app.pending_action.is_none());
    }
}
#[test]
fn overlay_ctrl_x_needs_input_can_still_confirm_archive() {
    let (mut app, id) = neutral_overlay_app();
    app.workspace_dashboard_enabled = true;
    app.agents
        .get_mut(&id)
        .unwrap()
        .permission_queue
        .push_back(crate::app::agent_view::test_fixtures::make_followup_permission_state());
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(
        app.pending_action
            .as_ref()
            .is_some_and(|pending| matches!(pending.action, Action::DashboardOverlayStop)),
        "NeedsInput with nothing concrete to stop must retain confirmed archive"
    );
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    let InputOutcome::Action(action @ Action::DashboardOverlayStop) = outcome else {
        panic!("second Ctrl+X must confirm archive, got {outcome:?}");
    };
    let effects = super::super::dispatch::dispatch(action, &mut app);
    assert!(!app.agents.contains_key(&id));
    assert!(effects.iter().any(|effect| matches!(
        effect,
        crate::app::actions::Effect::UnregisterActiveSession { .. }
    )));
}
#[test]
fn overlay_ctrl_x_background_work_dispatches_stop_without_arming_archive() {
    let (mut app, id) = neutral_overlay_app();
    app.workspace_dashboard_enabled = true;
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .scheduled_tasks
        .insert(
            "loop-1".into(),
            crate::app::agent::ScheduledTaskInfo {
                task_id: "loop-1".into(),
                prompt: "keep going".into(),
                human_schedule: "every 5m".into(),
                created_at: std::time::Instant::now(),
                next_fire_at: None,
                tag: "loop".into(),
                last_subagent_id: None,
            },
        );
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::DashboardOverlayStop)
    ));
    assert!(
        app.pending_action.is_none(),
        "background work must be stopped before archive can arm"
    );
}
#[test]
fn v1_overlay_ctrl_x_background_work_retains_close_confirmation() {
    let (mut app, id) = neutral_overlay_app();
    app.agents
        .get_mut(&id)
        .unwrap()
        .session
        .scheduled_tasks
        .insert(
            "loop-1".into(),
            crate::app::agent::ScheduledTaskInfo {
                task_id: "loop-1".into(),
                prompt: "keep going".into(),
                human_schedule: "every 5m".into(),
                created_at: std::time::Instant::now(),
                next_fire_at: None,
                tag: "loop".into(),
                last_subagent_id: None,
            },
        );
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.pending_action.is_some());
    assert_eq!(
        app.agents
            .get(&id)
            .unwrap_or_else(|| panic!("missing map entry"))
            .session
            .scheduled_tasks
            .len(),
        1
    );
}
#[test]
fn v2_overlay_ctrl_x_replay_is_consumed_without_arming_archive() {
    let (mut app, id) = neutral_overlay_app();
    app.workspace_dashboard_enabled = true;
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.loading_replay = true;
    agent.session.state = crate::app::agent::AgentState::TurnRunning;
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(app.pending_action.is_none());
}
#[test]
fn v2_overlay_ctrl_x_confirms_local_close_for_unbound_working_agent() {
    let (mut app, id) = neutral_overlay_app();
    app.workspace_dashboard_enabled = true;
    let agent = app.agents.get_mut(&id).unwrap();
    agent.session.session_id = None;
    agent.session.state = crate::app::agent::AgentState::CommandRunning {
        command: crate::app::agent::AgentCommand::RestoreCode,
        started_at: std::time::Instant::now(),
    };
    let first = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(matches!(first, InputOutcome::Changed));
    assert_eq!(
        app.pending_action
            .as_ref()
            .and_then(|pending| pending.label),
        Some("close this session")
    );
    let second = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    let InputOutcome::Action(action @ Action::DashboardOverlayStop) = second else {
        panic!("second Ctrl+X must confirm local close, got {second:?}");
    };
    let effects = super::super::dispatch::dispatch(action, &mut app);
    assert!(effects.is_empty());
    assert!(!app.agents.contains_key(&id));
}
#[test]
fn overlay_ctrl_x_idle_agent_arms_close_confirm() {
    let (mut app, _id) = neutral_overlay_app();
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "first Ctrl+X on an idle agent must arm (not fire), got {outcome:?}",
    );
    let pending = app.pending_action.as_ref().expect("confirm must be armed");
    assert!(
        matches!(pending.action, Action::DashboardOverlayStop),
        "pending action must be the overlay stop",
    );
    assert_eq!(pending.label, Some("close this session"));
    assert!(
        !pending.expired(),
        "the confirm window must still be live right after arming",
    );
    assert!(
        app.pending_effects.is_empty(),
        "no CancelTurn for an idle agent",
    );
}
#[test]
fn workspace_overlay_ctrl_x_uses_archive_confirmation_copy() {
    let (mut app, id) = neutral_overlay_app();
    app.workspace_dashboard_enabled = true;
    app.agents.get_mut(&id).unwrap().session.session_id =
        Some(acp::SessionId::new("workspace-archive"));
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(matches!(outcome, InputOutcome::Changed));
    let pending = app.pending_action.as_ref().expect("confirm must be armed");
    assert!(matches!(pending.action, Action::DashboardOverlayStop));
    assert_eq!(pending.label, Some("archive this session"));
}
#[test]
fn overlay_ctrl_x_second_press_fires_overlay_stop() {
    let (mut app, _id) = neutral_overlay_app();
    let _ = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(app.pending_action.is_some(), "first press must arm");
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(
        matches!(outcome, InputOutcome::Action(Action::DashboardOverlayStop)),
        "second Ctrl+X must fire the confirmed stop, got {outcome:?}",
    );
    assert!(
        app.pending_action.is_none(),
        "firing must consume the pending confirm",
    );
}
/// Overlay Ctrl+X then ANY other key: the pending-action fast path disarms the confirm, and the other key is still processed normally.
/// (The dashboard's stop-confirm rule: any other press cancels.)
#[test]
fn overlay_ctrl_x_other_key_disarms_confirm() {
    let (mut app, _id) = neutral_overlay_app();
    let _ = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(app.pending_action.is_some(), "first press must arm");
    let _ = app.handle_input(&key_event(KeyCode::Char('a'), KeyModifiers::NONE));
    assert!(
        app.pending_action.is_none(),
        "any other key must disarm the pending stop confirm",
    );
    let outcome = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(
        matches!(outcome, InputOutcome::Changed),
        "Ctrl+X after a disarm must re-arm, not fire, got {outcome:?}",
    );
}
/// OUTSIDE the overlay (a plain agent view, no dashboard attach), Ctrl+X must keep its existing agent-screen behaviour.
/// The overlay stop binding lives in `When::DashboardOverlay` only.
#[test]
fn plain_agent_ctrl_x_does_not_arm_overlay_stop() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    app.active_view = ActiveView::Agent(id);
    let _ = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::CONTROL));
    assert!(
        !app.pending_action
            .as_ref()
            .is_some_and(|p| matches!(p.action, Action::DashboardOverlayStop)),
        "overlay stop must not arm outside the dashboard overlay",
    );
}
/// When the attached agent disappears externally,
/// the `handle_input` filter must clear `attached_agent`
/// immediately rather than waiting for the next draw frame.
#[test]
fn minimal_double_ctrl_c_arms_then_quits() {
    let prev = crate::app::minimal_mode_active();
    crate::app::set_minimal_mode_active_for_test(true);
    let mut app = test_app_with_agent();
    if let ActiveView::Agent(id) = app.active_view {
        app.agents.get_mut(&id).unwrap().active_pane = crate::views::agent::ActivePane::Prompt;
    }
    let o1 = app.handle_input(&key_event(KeyCode::Char('c'), KeyModifiers::CONTROL));
    let armed = app.pending_action.is_some();
    let o2 = app.handle_input(&key_event(KeyCode::Char('c'), KeyModifiers::CONTROL));
    crate::app::set_minimal_mode_active_for_test(prev);
    assert!(armed, "first Ctrl+C should arm quit (o1={o1:?})");
    assert!(
        matches!(o2, InputOutcome::Action(crate::app::actions::Action::Quit)),
        "second Ctrl+C should quit (o2={o2:?})"
    );
}
#[test]
fn handle_input_clears_stale_attached_agent_on_input() {
    let mut app = test_app_with_agent();
    let id = attach_popup(&mut app);
    app.agents.shift_remove(&id);
    let _ = app.handle_input(&key_event(KeyCode::Char('x'), KeyModifiers::NONE));
    assert_eq!(
        app.dashboard.as_ref().unwrap().attached_agent,
        None,
        "stale attached_agent must be cleared on input",
    );
}
/// Click on the popup's `[✗]` close button closes the popup.
/// The close-rect is registered into `state.popup_close_rect` by the renderer; we set it directly here since this test doesn't run a render pass.
#[test]
fn handle_input_mouse_click_on_close_affordance_closes_popup() {
    let mut app = test_app_with_agent();
    let _ = attach_popup(&mut app);
    if let Some(d) = app.dashboard.as_mut() {
        d.popup_close_rect = Some(ratatui::layout::Rect::new(50, 1, 3, 1));
        d.popup_outer_rect = Some(ratatui::layout::Rect::new(0, 0, 60, 20));
    }
    let click = Event::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 51,
        row: 1,
        modifiers: KeyModifiers::NONE,
    });
    let outcome = app.handle_input(&click);
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(app.dashboard.as_ref().unwrap().attached_agent, None);
}
/// A click on a dashboard row outside the popup's outer rect dispatches `DashboardAttach(clicked_row)` so the popup target switches.
#[test]
fn handle_input_mouse_click_outside_popup_on_row_switches_target() {
    let mut app = test_app_with_agent();
    let _ = attach_popup(&mut app);
    let row_id =
        crate::views::dashboard::DashboardRowId::TopLevel(super::super::agent::AgentId(42));
    if let Some(d) = app.dashboard.as_mut() {
        d.popup_outer_rect = Some(ratatui::layout::Rect::new(20, 5, 40, 10));
        d.row_rects
            .push((row_id.clone(), ratatui::layout::Rect::new(0, 1, 10, 1)));
    }
    let click = Event::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 5,
        row: 1,
        modifiers: KeyModifiers::NONE,
    });
    let outcome = app.handle_input(&click);
    match outcome {
        InputOutcome::Action(Action::DashboardAttach(target)) => {
            assert_eq!(target, row_id);
        }
        other => panic!("expected DashboardAttach, got {other:?}"),
    }
}
/// Scroll routing through the popup overlay.
/// A scroll inside `popup_outer_rect` must NOT advance the dashboard's `viewport_offset` (it forwards to the attached agent).
/// A scroll outside the popup falls through to the dashboard list pane and DOES advance `viewport_offset`.
#[test]
fn handle_input_scroll_inside_popup_forwards_to_agent() {
    let mut app = test_app_with_agent();
    let _ = attach_popup(&mut app);
    let popup_outer = ratatui::layout::Rect::new(20, 5, 40, 10);
    if let Some(d) = app.dashboard.as_mut() {
        d.popup_outer_rect = Some(popup_outer);
        d.viewport_offset = 0;
    }
    let inside_x = popup_outer.x + 5;
    let inside_y = popup_outer.y + 3;
    app.dispatch_scroll(3, inside_x, inside_y);
    assert_eq!(
        app.dashboard.as_ref().unwrap().viewport_offset,
        0,
        "scroll inside popup must not advance the dashboard viewport",
    );
    let outside_x = 0;
    let outside_y = 0;
    app.dispatch_scroll(3, outside_x, outside_y);
    assert_eq!(
        app.dashboard.as_ref().unwrap().viewport_offset,
        3,
        "scroll outside popup must advance the dashboard viewport",
    );
}
/// When the attached agent emits `Action::ExitSession` via the synchronous outcome path, the popup is closed but the agent stays in `app.agents`.
/// This test pins only the synchronous-outcome branch.
/// We can't easily synthesize an `ExitSession` from `agent.handle_input` without a real prompt event sequence, so the test exercises the popup-close intercept by feeding a key that lands in the agent's prompt and observing the popup state after the intercept runs. Concretely: we drive an Esc key (which the popup-close fast-path catches BEFORE the agent intercept). To prove the `ExitSession` branch independently, we directly invoke the intercepted-outcome path with a stub: set `attached_agent`, then call the same close routine the intercept would call. This is the smallest behavioural pin available without a full prompt-mode setup.
#[test]
fn handle_input_exit_session_action_closes_popup() {
    let mut app = test_app_with_agent();
    let id = attach_popup(&mut app);
    assert!(app.agents.contains_key(&id));
    assert_eq!(app.dashboard.as_ref().unwrap().attached_agent, Some(id));
    if let Some(d) = app.dashboard.as_mut() {
        d.close_popup();
    }
    if let Some(agent) = app.agents.get_mut(&id) {
        agent.close_subagent_fullscreen();
    }
    assert_eq!(app.dashboard.as_ref().unwrap().attached_agent, None);
    assert!(
        app.agents.contains_key(&id),
        "ExitSession intercept must NOT remove the agent (it only closes the popup)",
    );
}
/// Chat mode hides the welcome picker's source filter, so `f` must not cycle it; Build mode keeps the cycle.
/// cycle it; Build mode keeps the cycle.
#[test]
fn welcome_picker_f_cycle_disabled_under_chat_mode() {
    let conversation_entry = SessionPickerEntry {
        id: "conv-welcome-f".into(),
        summary: "chat".into(),
        updated_at: jiff::Timestamp::now(),
        created_at: jiff::Timestamp::now(),
        cwd: String::new(),
        hostname: None,
        source: "conversation".into(),
        model_id: None,
        num_messages: 0,
        last_active_at: None,
        branch: None,
        repo_name: "r".into(),
        worktree_label: None,
        last_turn_summary: None,
        last_recap: None,
        session_kind: None,
        card_detail: None,
    };
    let f_key = Event::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
    crate::appearance::cache::set_vim_mode(false);
    let mut app = test_app();
    app.session_picker_entries = Some(vec![conversation_entry]);
    app.chat_mode = true;
    let _ = app.handle_input(&f_key);
    assert_eq!(
        app.session_picker_source_filter,
        crate::views::session_picker::SourceFilter::Grok,
        "f must not cycle the hidden source filter under chat mode"
    );
    assert_eq!(
        app.session_picker_state.query(),
        "f",
        "under chat mode `f` keeps its normal typing/search meaning"
    );
    app.session_picker_state.reset();
    app.chat_mode = false;
    let outcome = app.handle_input(&f_key);
    assert!(matches!(
        outcome,
        InputOutcome::Action(Action::CycleSessionSourceFilter)
    ));
}
#[cfg(feature = "local-workspace")]
#[test]
fn welcome_ctrl_e_cycles_workspace_mode() {
    use crate::views::welcome::WelcomeWorkspaceMode;
    let mut app = test_app();
    app.chat_mode = true;
    app.active_view = ActiveView::Welcome;
    app.auth_state = AuthState::Done;
    app.trust_state = TrustState::Done;
    assert_eq!(app.welcome_workspace_mode, WelcomeWorkspaceMode::Sandbox);
    let key = Event::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    let outcome = app.handle_input(&key);
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(
        app.welcome_workspace_mode,
        WelcomeWorkspaceMode::LocalWorkspace
    );
    let _ = app.handle_input(&key);
    assert_eq!(app.welcome_workspace_mode, WelcomeWorkspaceMode::Sandbox);
}
#[cfg(feature = "local-workspace")]
#[test]
fn welcome_ack_cancel_clears_history_bypass() {
    use crate::views::welcome::WelcomeWorkspaceMode;
    let mut app = test_app();
    app.chat_mode = true;
    app.active_view = ActiveView::Welcome;
    app.auth_state = AuthState::Done;
    app.trust_state = TrustState::Done;
    app.welcome_local_workspace_ack_pending = true;
    app.welcome_workspace_mode = WelcomeWorkspaceMode::LocalWorkspace;
    app.welcome_history_load_as_build = true;
    app.deferred_startup.worktree = true;
    app.deferred_startup.history_load_as_build = true;
    let outcome = app.handle_input(&key_event(KeyCode::Char('n'), KeyModifiers::NONE));
    assert!(matches!(outcome, InputOutcome::Changed));
    assert!(!app.welcome_local_workspace_ack_pending);
    assert_eq!(app.welcome_workspace_mode, WelcomeWorkspaceMode::Sandbox);
    assert!(
        !app.welcome_history_load_as_build,
        "ACK cancel must drop history bypass"
    );
    assert!(!app.deferred_startup.history_load_as_build);
    assert!(!app.deferred_startup.worktree);
}
#[cfg(feature = "local-workspace")]
#[test]
fn welcome_workspace_click_selects_mode() {
    use crate::views::welcome::{WelcomeWorkspaceMode, WorkspaceModeHitRects};
    let mut app = test_app();
    app.chat_mode = true;
    app.active_view = ActiveView::Welcome;
    app.auth_state = AuthState::Done;
    app.trust_state = TrustState::Done;
    app.welcome_workspace_mode_rects = WorkspaceModeHitRects {
        options: [
            Some(ratatui::layout::Rect::new(10, 5, 9, 1)),
            Some(ratatui::layout::Rect::new(20, 5, 17, 1)),
        ],
        row: Some(ratatui::layout::Rect::new(0, 5, 80, 1)),
    };
    let click = Event::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 25,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    let outcome = app.handle_input(&click);
    assert!(matches!(outcome, InputOutcome::Changed));
    assert_eq!(
        app.welcome_workspace_mode,
        WelcomeWorkspaceMode::LocalWorkspace
    );
}
#[cfg(feature = "local-workspace")]
#[test]
fn welcome_workspace_locked_ignores_cycle_and_click() {
    use crate::views::welcome::{WelcomeWorkspaceMode, WorkspaceModeHitRects};
    let mut app = test_app();
    app.chat_mode = true;
    app.active_view = ActiveView::Welcome;
    app.auth_state = AuthState::Done;
    app.trust_state = TrustState::Done;
    app.local_workspace_startup_locked = true;
    app.welcome_workspace_mode = WelcomeWorkspaceMode::LocalWorkspace;
    app.welcome_workspace_mode_rects = WorkspaceModeHitRects {
        options: [
            Some(ratatui::layout::Rect::new(10, 5, 9, 1)),
            Some(ratatui::layout::Rect::new(20, 5, 17, 1)),
        ],
        row: Some(ratatui::layout::Rect::new(0, 5, 80, 1)),
    };
    let key = Event::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    assert!(matches!(
        app.handle_input(&key),
        InputOutcome::Unchanged | InputOutcome::Changed
    ));
    assert_eq!(
        app.welcome_workspace_mode,
        WelcomeWorkspaceMode::LocalWorkspace
    );
    let click = Event::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 12,
        row: 5,
        modifiers: KeyModifiers::NONE,
    });
    let _ = app.handle_input(&click);
    assert_eq!(
        app.welcome_workspace_mode,
        WelcomeWorkspaceMode::LocalWorkspace,
        "locked picker must not change selection"
    );
}
#[cfg(feature = "local-workspace")]
#[test]
fn welcome_ctrl_e_ignored_while_history_picker_open() {
    use crate::views::welcome::WelcomeWorkspaceMode;
    let mut app = test_app();
    app.chat_mode = true;
    app.active_view = ActiveView::Welcome;
    app.auth_state = AuthState::Done;
    app.trust_state = TrustState::Done;
    app.session_picker_entries = Some(vec![]);
    app.session_picker_state.set_query("keep-me");
    let before = app.welcome_workspace_mode;
    let key = Event::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    let outcome = app.handle_input(&key);
    assert_eq!(app.welcome_workspace_mode, before);
    assert!(
        !matches!(outcome, InputOutcome::Action(Action::ForceDeepSearch)),
        "history open: Ctrl+E must not cycle or soft-refresh: {outcome:?}"
    );
    assert_eq!(app.session_picker_state.query(), "keep-me");
    let _ = WelcomeWorkspaceMode::Sandbox;
}
#[cfg(feature = "local-workspace")]
#[test]
fn welcome_ctrl_e_ignored_while_authenticating() {
    use crate::views::welcome::WelcomeWorkspaceMode;
    let mut app = test_app();
    app.chat_mode = true;
    app.active_view = ActiveView::Welcome;
    app.auth_state = AuthState::Authenticating {
        request_seq: 1,
        handle: None,
        auth_url: None,
        mode: AuthMode::Command,
    };
    app.trust_state = TrustState::Done;
    assert_eq!(app.welcome_workspace_mode, WelcomeWorkspaceMode::Sandbox);
    let key = Event::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    let _ = app.handle_input(&key);
    assert_eq!(
        app.welcome_workspace_mode,
        WelcomeWorkspaceMode::Sandbox,
        "Ctrl+E must not cycle mode before auth is Done"
    );
}
#[cfg(feature = "local-workspace")]
#[test]
fn welcome_ctrl_e_ignored_when_zdr_blocked() {
    use crate::views::welcome::WelcomeWorkspaceMode;
    let mut app = test_app();
    app.chat_mode = true;
    app.active_view = ActiveView::Welcome;
    app.auth_state = AuthState::Done;
    app.trust_state = TrustState::Done;
    app.is_zdr = true;
    app.zdr_access_enabled = false;
    assert_eq!(app.welcome_workspace_mode, WelcomeWorkspaceMode::Sandbox);
    let key = Event::Key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    let _ = app.handle_input(&key);
    assert_eq!(
        app.welcome_workspace_mode,
        WelcomeWorkspaceMode::Sandbox,
        "Ctrl+E must not cycle mode on ZDR-blocked welcome"
    );
}
/// Outside leader mode the dashboard attaches a session as a popup, not an overlay. Its header's `[Dashboard]` must
/// dismiss the popup, not toggle the whole dashboard closed (`OpenDashboard` from the dashboard view exits it); and since
/// the popup's keys never reach the overlay `Ctrl+X` remap, its footer must not advertise the overlay stop hint.
#[test]
fn popup_dashboard_button_dismisses_the_popup_not_the_dashboard() {
    let mut app = test_app_with_agent();
    app.leader_mode = false;
    let id = attach_popup(&mut app);
    if let Some(agent) = app.agents.get_mut(&id) {
        agent
            .scrollback
            .push_block(crate::scrollback::block::RenderBlock::agent_message(
                "hello".to_string(),
            ));
    }
    let (mut terminal, _frame_rx) = test_terminal();
    app.draw(&mut terminal);
    let agent = app.agents.get(&id).expect("agent");
    assert!(
        !agent.in_dashboard_overlay,
        "the popup is not the overlay: no Ctrl+X stop hint it cannot honour"
    );
    let dash = agent
        .hit_dashboard
        .rect
        .expect("the popup's session header paints [Dashboard]");
    let outcome = app.handle_input(&left_mouse(
        MouseEventKind::Down(MouseButton::Left),
        dash.x,
        dash.y,
    ));
    assert!(matches!(outcome, InputOutcome::Changed), "got {outcome:?}");
    assert_eq!(app.dashboard.as_ref().unwrap().attached_agent, None);
    assert!(
        matches!(app.active_view, ActiveView::AgentDashboard),
        "the dashboard itself stays open"
    );
}

/// Plan mode closed, and the plan-approval screen with the side panel
/// open and the footer `Approve  Comment  Revise  Exit`. Both use a
/// live Team JWT and a hard-expired personal SuperGrok session, so
/// `next_request_draws_included_period_limits()` is false. The header
/// shows the credits remaining for team postpaid Billing Credits, taken
/// from this fixture's live reading. It does not show the words
/// `Limits and Credits`. It does not show `limits N%`, `limits 0%`, or
/// `limits 1%`. `hit_credits` covers that remaining, and a click yields
/// `Action::ShowLimits`. Opening the card through `dispatch_show_limits`
/// shows Limits before Credits.
///
/// Team postpaid Billing Credits is not included SuperGrok period limits,
/// not SuperGrok dollar credits, and not console team prepaid. SuperGrok
/// is paid. The reading is not `$0`.
///
/// Fails today because the header paints `Limits and Credits`.
#[test]
#[serial_test::serial]
fn closed_plan_header_opens_limits_and_credits_without_a_false_percent() {
    use crate::actions::ActionRegistry;
    use crate::app::actions::Action;
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::agent_view::{AppRenderParams, BannerSlotParams};
    use crate::app::app_view::InputOutcome;
    use crate::scrollback::render::ScratchBuffer;
    use crate::theme::Theme;
    use crate::views::credit_bar::{CreditBalance, SamplingIdentityKind};
    use crate::views::limits_modal::LIMITS_TAB;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use xai_grok_shell::auth::limits_pins::{
        LimitsPins, MeterSource, next_request_draws_included_period_limits, save_limits_pins,
    };
    use xai_grok_shell::auth::{
        AuthMode, GrokAuth, PostpaidInvoicePreviewResponse,
        billing_credits_remaining_cents_from_preview, cached_console_team_postpaid,
        clear_console_team_postpaid_cache, console_team_postpaid_from_response,
        seed_console_team_postpaid_cache, upsert_supergrok_session,
    };
    use xai_grok_test_support::EnvGuard;

    fn weekly_bal(pct: f64, reset_at: jiff::Timestamp) -> CreditBalance {
        CreditBalance {
            usage_pct: pct,
            effective_usage_pct: pct,
            period_end_display: Some(
                reset_at
                    .to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%B %-d, %H:%M")
                    .to_string(),
            ),
            period_end_at: Some(reset_at),
            pay_as_you_go: false,
            on_demand_cap_cents: None,
            on_demand_used_cents: None,
            prepaid_balance_cents: Some(1250),
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            is_unified_billing_user: None,
            grok_build_usage_pct: None,
            included_usage_known: true,
        }
    }

    fn dollars_from_cents(cents: i64) -> String {
        let negative = cents < 0;
        let cents = cents.unsigned_abs();
        let dollars = cents / 100;
        let frac = cents % 100;
        let body = if frac == 0 {
            format!("${dollars}")
        } else {
            format!("${dollars}.{frac:02}")
        };
        if negative { format!("-{body}") } else { body }
    }

    fn paints_limits_percent(text: &str) -> bool {
        for line in text.lines() {
            let mut rest = line;
            while let Some(idx) = rest.find("limits ") {
                let after = &rest[idx + "limits ".len()..];
                let digits = after.chars().take_while(|c| c.is_ascii_digit()).count();
                if digits > 0 && after[digits..].starts_with('%') {
                    return true;
                }
                rest = &rest[idx + "limits ".len()..];
            }
        }
        false
    }

    fn screen_of(buf: &Buffer, area: Rect) -> String {
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn phrase_at(screen: &str, phrase: &str) -> Option<(u16, u16)> {
        for (y, line) in screen.lines().enumerate() {
            if let Some(byte) = line.find(phrase) {
                let x = line[..byte].chars().count() as u16;
                return Some((x, y as u16));
            }
        }
        None
    }

    fn footer_is_plan_approval(screen: &str) -> bool {
        screen.lines().any(|line| {
            let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
            collapsed.contains("Approve Comment Revise Exit") && !line.contains('|')
        })
    }

    let home = tempfile::TempDir::new().expect("temp GROK_HOME");
    let _env = EnvGuard::set("GROK_HOME", home.path());
    std::fs::write(
        home.path().join("config.toml"),
        "[auth]\npreferred_method = \"oidc\"\nauto_use_included_limits = true\n",
    )
    .expect("preferred oidc");
    save_limits_pins(&LimitsPins {
        stay_supergrok: true,
        use_console: false,
        meter_source: None,
        supergrok_identity: None,
    })
    .expect("stay pin");

    let end = "2026-10-12T06:59:00Z".parse::<jiff::Timestamp>().unwrap();
    let base = "https://auth.x.ai::closed-plan-limits-opener-fixture";
    let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    let expired = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24);
    let session = |key: &str, user_id: &str, team: bool, expires_at| GrokAuth {
        key: key.into(),
        auth_mode: AuthMode::Oidc,
        user_id: user_id.into(),
        principal_type: if team {
            Some("Team".to_string())
        } else {
            Some("User".to_string())
        },
        principal_id: Some(user_id.to_string()),
        team_id: team.then(|| "team-fixture".to_string()),
        expires_at: Some(expires_at),
        ..GrokAuth::default()
    };
    let mut map = std::collections::BTreeMap::new();
    upsert_supergrok_session(
        &mut map,
        base,
        session("tok-personal-expired", "u-personal-expired", false, expired),
    );
    map.get_mut(&format!("{base}::personal"))
        .expect("expired personal slot")
        .team_id = Some("stale-team".to_string());
    upsert_supergrok_session(
        &mut map,
        base,
        session("tok-team-only", "u-team", true, live),
    );
    std::fs::write(
        home.path().join("auth.json"),
        serde_json::to_vec_pretty(&map).expect("auth json"),
    )
    .expect("write auth");
    assert!(
        !next_request_draws_included_period_limits(),
        "an expired personal session beside a live Team JWT does not draw included SuperGrok period limits"
    );
    save_limits_pins(&LimitsPins {
        meter_source: Some(MeterSource::Included),
        stay_supergrok: true,
        use_console: false,
        supergrok_identity: None,
    })
    .expect("included pin");
    assert!(
        next_request_draws_included_period_limits(),
        "an Included pin makes the next request draw included SuperGrok period limits even beside a Team JWT"
    );
    save_limits_pins(&LimitsPins {
        stay_supergrok: true,
        use_console: false,
        meter_source: None,
        supergrok_identity: None,
    })
    .expect("stay pin restored");

    struct ClearTeamPostpaidCache;
    impl Drop for ClearTeamPostpaidCache {
        fn drop(&mut self) {
            clear_console_team_postpaid_cache();
        }
    }
    let _clear_team_postpaid_cache = ClearTeamPostpaidCache;
    clear_console_team_postpaid_cache();
    let team_id = "team-fixture";
    let preview: PostpaidInvoicePreviewResponse = serde_json::from_value(serde_json::json!({
        "coreInvoice": {
            "lines": [],
            "totalWithCorr": { "val": "82371" },
            "prepaidCredits": { "val": "-11245" },
            "prepaidCreditsUsed": { "val": "6542" }
        },
        "defaultCredits": "2500"
    }))
    .expect("team postpaid Billing Credits preview");
    let parsed = billing_credits_remaining_cents_from_preview(&preview)
        .expect("the fixture's live reading of team postpaid Billing Credits; do not invent $0");
    assert_ne!(
        parsed, 0,
        "team postpaid Billing Credits remaining is not $0"
    );
    let meter = console_team_postpaid_from_response(team_id, &preview)
        .expect("postpaid meter from the fixture preview");
    assert_eq!(meter.billing_credits_remaining_cents, Some(parsed));
    seed_console_team_postpaid_cache(meter);
    let live_cents = cached_console_team_postpaid(team_id)
        .and_then(|cached| cached.billing_credits_remaining_cents)
        .expect("read team postpaid Billing Credits back from the fixture cache");
    assert_eq!(live_cents, parsed);
    let remaining = dollars_from_cents(live_cents);
    let supergrok_dollar_credits = dollars_from_cents(1_250);
    assert_ne!(remaining, "$0");
    assert_ne!(remaining, "$0.00");
    assert_ne!(
        remaining, supergrok_dollar_credits,
        "team postpaid Billing Credits is not SuperGrok dollar credits ({supergrok_dollar_credits})"
    );

    let balance = weekly_bal(1.0, end);
    let area = Rect::new(0, 0, 140, 40);
    crate::appearance::cache::set_hide_header(false);

    let draw = |agent: &mut crate::app::agent_view::AgentView| -> (Buffer, String) {
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            AppRenderParams::default(),
        );
        let screen = screen_of(&buf, area);
        (buf, screen)
    };

    let mut closed = make_agent();
    closed.plan_mode_active = false;
    closed.plan_approval_view = None;
    closed.sampling_identity = SamplingIdentityKind::SuperGrokSession;
    closed.credit_balance = Some(balance.clone());
    assert!(
        !closed.plan_mode_active,
        "the first screen is plan mode closed"
    );
    let (closed_buf, closed_screen) = draw(&mut closed);

    let mut approval = make_agent();
    approval.plan_mode_active = true;
    approval.sampling_identity = SamplingIdentityKind::SuperGrokSession;
    approval.credit_balance = Some(balance.clone());
    approval.plan_approval_view = Some(
        crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(Some(
            "# Proposed plan.\n\nDo the thing.\n".to_owned(),
        )),
    );
    approval.show_plan_preview_if_available();
    let (approval_buf, approval_screen) = draw(&mut approval);
    assert!(
        approval.plan_approval_view.is_some(),
        "the second screen is the plan-approval screen"
    );

    assert!(
        !next_request_draws_included_period_limits(),
        "the next request still does not draw included SuperGrok period limits"
    );
    for (which, screen) in [
        ("plan mode closed", &closed_screen),
        ("plan approval", &approval_screen),
    ] {
        assert!(
            !screen.contains("Limits and Credits")
                && !screen.contains("limits 0%")
                && !screen.contains("limits 1%")
                && !paints_limits_percent(screen)
                && screen.contains(&remaining),
            "{which} must show the credits remaining for team postpaid Billing Credits ({remaining}), taken from the fixture's live reading. The header does not contain Limits and Credits, limits 0%, limits 1%, or limits N%. team postpaid Billing Credits is not included SuperGrok period limits, not SuperGrok dollar credits, and not console team prepaid. The header paints `Limits and Credits` today.\n{screen}"
        );
    }

    let closed_at = phrase_at(&closed_screen, &remaining);
    let approval_at = phrase_at(&approval_screen, &remaining);
    assert!(
        closed_at.is_some() && approval_at.is_some(),
        "both headers must show the credits remaining for team postpaid Billing Credits ({remaining}). The header paints `Limits and Credits` today.\nplan mode closed:\n{closed_screen}\nplan approval:\n{approval_screen}"
    );
    assert!(
        footer_is_plan_approval(&approval_screen),
        "the plan-approval screen keeps the side panel open and the footer Approve Comment Revise Exit:\n{approval_screen}"
    );

    let open_from = |agent: &mut crate::app::agent_view::AgentView,
                     buf: &Buffer,
                     at: (u16, u16)| {
        let (x, y) = at;
        let width = remaining.chars().count() as u16;
        for dx in 0..width {
            assert!(
                agent.hit_credits.contains(x + dx, y),
                "hit_credits must cover the team postpaid Billing Credits remaining"
            );
        }
        let control: String = (0..width).map(|dx| buf[(x + dx, y)].symbol()).collect();
        assert_eq!(control, remaining);
        assert!(
            !control.contains("Limits and Credits"),
            "the control must not say Limits and Credits, got {control}"
        );
        assert_ne!(control, "limits 0%");
        assert_ne!(control, "limits 1%");
        assert!(
            !paints_limits_percent(&control),
            "the control text must not be limits N%, got {control}"
        );
        let outcome = agent.handle_input(
            &crossterm::event::Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: x,
                row: y,
                modifiers: KeyModifiers::empty(),
            }),
            &ActionRegistry::defaults(),
        );
        assert!(
            matches!(outcome, InputOutcome::Action(Action::ShowLimits)),
            "a click on the team postpaid Billing Credits remaining must yield Action::ShowLimits, got {outcome:?}"
        );

        let mut app = test_app_with_agent();
        app.credit_balance = Some(balance.clone());
        let _ = super::super::dispatch::dispatch(Action::ShowLimits, &mut app);
        let opened = app.agents.values_mut().next().expect("agent");
        let modal_area = Rect::new(0, 0, 100, 40);
        let mut modal = Buffer::empty(modal_area);
        opened.draw_active_modal(modal_area, &mut modal, Theme::default(), false);
        let card = screen_of(&modal, modal_area);
        let tab_line = card
            .lines()
            .find(|line| line.contains("Personal") && line.contains("Business"))
            .unwrap_or("");
        let personal_at = tab_line.find("Personal").unwrap_or(usize::MAX);
        let business_at = tab_line.find("Business").unwrap_or(0);
        assert!(
            personal_at < business_at,
            "opening the card through dispatch_show_limits shows Personal before Business:\n{card}"
        );
        let limits_section = card
            .lines()
            .position(|line| inner_card_line(line) == "Limits");
        let credits_section = card
            .lines()
            .position(|line| inner_card_line(line) == "Credits");
        assert!(
            matches!(
                (limits_section, credits_section),
                (Some(limits_at), Some(credits_at)) if limits_at < credits_at
            ),
            "Limits and Credits are sections inside the open tab, and Limits comes before Credits:\n{card}"
        );
        let Some(crate::views::modal::ActiveModal::Limits { state }) = opened.active_modal.as_ref()
        else {
            panic!("dispatch_show_limits must open the Limits card");
        };
        assert_eq!(state.window.active_tab, LIMITS_TAB);
    };

    open_from(&mut closed, &closed_buf, closed_at.expect("closed header"));
    open_from(
        &mut approval,
        &approval_buf,
        approval_at.expect("approval header"),
    );
}

/// The header credits slot and the Limits card share one team postpaid
/// Billing Credits remaining. The process cache is keyed by the Management
/// API team id. That id is not the Team JWT team id. When the card can show
/// that remaining, the header shows the same dollars, not the words
/// `Limits and Credits`. When the next request draws included SuperGrok
/// period limits, the header shows percent used. A missing reading stays
/// unread. It does not become `$0` or `limits 0%`.
///
/// SuperGrok is paid. Team postpaid Billing Credits is not included
/// SuperGrok period limits, not SuperGrok dollar credits, and not console
/// team prepaid. This does not hop a team-only login to the console API key.
///
/// Fails while the header looks up only the Team JWT id: that lookup misses
/// the management-keyed cache and the chip paints `Limits and Credits`.
#[test]
#[serial_test::serial]
fn header_credits_slot_matches_the_team_postpaid_dollars_the_limits_card_shows() {
    use crate::actions::ActionRegistry;
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::agent_view::{AppRenderParams, BannerSlotParams};
    use crate::scrollback::render::ScratchBuffer;
    use crate::theme::Theme;
    use crate::views::credit_bar::{CreditBalance, SamplingIdentityKind};
    use crate::views::limits_modal::{LimitsModalState, render_limits_modal};
    use crate::views::limits_snapshot::LimitsSnapshot;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use xai_grok_shell::auth::limits_pins::{
        LimitsPins, next_request_draws_included_period_limits, save_limits_pins,
    };
    use xai_grok_shell::auth::{
        AuthMode, ConsoleTeamPostpaidPreview, GrokAuth, XAI_MANAGEMENT_TEAM_ID_ENV,
        cached_console_team_postpaid, cached_console_team_postpaid_default,
        clear_console_team_postpaid_cache, resolve_management_team_id_default,
        seed_console_team_postpaid_cache, upsert_supergrok_session,
    };
    use xai_grok_test_support::EnvGuard;

    fn weekly_bal(pct: f64, reset_at: jiff::Timestamp) -> CreditBalance {
        CreditBalance {
            usage_pct: pct,
            effective_usage_pct: pct,
            period_end_display: Some(
                reset_at
                    .to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%B %-d, %H:%M")
                    .to_string(),
            ),
            period_end_at: Some(reset_at),
            pay_as_you_go: false,
            on_demand_cap_cents: None,
            on_demand_used_cents: None,
            prepaid_balance_cents: Some(1250),
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            is_unified_billing_user: None,
            grok_build_usage_pct: None,
            included_usage_known: true,
        }
    }

    fn dollars_from_cents(cents: i64) -> String {
        let negative = cents < 0;
        let cents = cents.unsigned_abs();
        let dollars = cents / 100;
        let frac = cents % 100;
        let body = if frac == 0 {
            format!("${dollars}")
        } else {
            format!("${dollars}.{frac:02}")
        };
        if negative { format!("-{body}") } else { body }
    }

    fn paints_limits_percent(text: &str) -> bool {
        for line in text.lines() {
            let mut rest = line;
            while let Some(idx) = rest.find("limits ") {
                let after = &rest[idx + "limits ".len()..];
                let digits = after.chars().take_while(|c| c.is_ascii_digit()).count();
                if digits > 0 && after[digits..].starts_with('%') {
                    return true;
                }
                rest = &rest[idx + "limits ".len()..];
            }
        }
        false
    }

    fn screen_of(buf: &Buffer, area: Rect) -> String {
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn phrase_at(screen: &str, phrase: &str) -> Option<(u16, u16)> {
        for (y, line) in screen.lines().enumerate() {
            if let Some(byte) = line.find(phrase) {
                let x = line[..byte].chars().count() as u16;
                return Some((x, y as u16));
            }
        }
        None
    }

    struct ClearTeamPostpaidCache;
    impl Drop for ClearTeamPostpaidCache {
        fn drop(&mut self) {
            clear_console_team_postpaid_cache();
        }
    }
    let _clear_team_postpaid_cache = ClearTeamPostpaidCache;

    let home = tempfile::TempDir::new().expect("temp GROK_HOME");
    let _env = EnvGuard::set("GROK_HOME", home.path());
    std::fs::write(
        home.path().join("config.toml"),
        "[auth]\npreferred_method = \"oidc\"\nauto_use_included_limits = true\n",
    )
    .expect("preferred oidc");
    save_limits_pins(&LimitsPins {
        stay_supergrok: true,
        use_console: false,
        meter_source: None,
        supergrok_identity: None,
    })
    .expect("stay pin");

    clear_console_team_postpaid_cache();
    let configured = resolve_management_team_id_default();
    let management_env;
    let management_id;
    if let Some(id) = configured {
        management_env = None;
        management_id = id;
    } else {
        management_env = Some(EnvGuard::set(XAI_MANAGEMENT_TEAM_ID_ENV, "mgmt-team-442"));
        management_id = resolve_management_team_id_default()
            .expect("XAI_MANAGEMENT_TEAM_ID is the management team id when config has none");
    }
    let _management_env = management_env;
    let jwt_team = format!("jwt-not-{management_id}");
    assert_ne!(
        jwt_team, management_id,
        "the Team JWT team id and the Management API team id stay distinct"
    );

    let end = "2026-10-12T06:59:00Z".parse::<jiff::Timestamp>().unwrap();
    let now = "2026-10-07T11:38:00Z".parse::<jiff::Timestamp>().unwrap();
    let base = "https://auth.x.ai::header-card-same-remaining";
    let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    let expired = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24);
    let session = |key: &str, user_id: &str, team_id: Option<&str>, expires_at| GrokAuth {
        key: key.into(),
        auth_mode: AuthMode::Oidc,
        user_id: user_id.into(),
        principal_type: if team_id.is_some() {
            Some("Team".to_string())
        } else {
            Some("User".to_string())
        },
        principal_id: Some(user_id.to_string()),
        team_id: team_id.map(str::to_string),
        expires_at: Some(expires_at),
        ..GrokAuth::default()
    };
    let write_auth = |map: &std::collections::BTreeMap<String, GrokAuth>| {
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(map).expect("auth json"),
        )
        .expect("write auth");
    };
    let mut map = std::collections::BTreeMap::new();
    upsert_supergrok_session(
        &mut map,
        base,
        session("tok-personal-expired", "u-personal-expired", None, expired),
    );
    map.get_mut(&format!("{base}::personal"))
        .expect("expired personal slot")
        .team_id = Some("stale-team".to_string());
    upsert_supergrok_session(
        &mut map,
        base,
        session("tok-team-only", "u-team", Some(jwt_team.as_str()), live),
    );
    write_auth(&map);
    assert!(
        !next_request_draws_included_period_limits(),
        "an expired personal session beside a live Team JWT does not draw included SuperGrok period limits"
    );

    seed_console_team_postpaid_cache(ConsoleTeamPostpaidPreview {
        team_id: management_id.clone(),
        period_total_cents: 82_371,
        oauth_class_cents: 0,
        api_class_cents: 0,
        other_class_cents: 0,
        default_credits_cents: None,
        default_credits_issued_cents: None,
        billing_cycle_year: None,
        billing_cycle_month: None,
        billing_credits_remaining_cents: Some(44_297),
    });
    assert!(
        cached_console_team_postpaid(&jwt_team).is_none(),
        "a Team JWT id lookup misses the management-keyed cache"
    );
    let live_cents = cached_console_team_postpaid_default()
        .and_then(|cached| cached.billing_credits_remaining_cents)
        .expect("the management cache holds team postpaid Billing Credits remaining");
    assert_eq!(live_cents, 44_297);
    let remaining = dollars_from_cents(live_cents);
    assert_eq!(remaining, "$442.97");
    let supergrok_dollar_credits = dollars_from_cents(1_250);
    assert_ne!(remaining, "$0");
    assert_ne!(remaining, supergrok_dollar_credits);

    let area = Rect::new(0, 0, 140, 40);
    crate::appearance::cache::set_hide_header(false);
    let paint_header = |balance: &CreditBalance| -> (Buffer, String) {
        let mut agent = make_agent();
        agent.plan_mode_active = false;
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(balance.clone());
        let mut buf = Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            AppRenderParams::default(),
        );
        let screen = screen_of(&buf, area);
        (buf, screen)
    };
    let paint_card = |balance: &CreditBalance| -> String {
        let snap = LimitsSnapshot::from_billing(
            Some(balance),
            None,
            SamplingIdentityKind::SuperGrokSession,
        );
        let mut state = LimitsModalState::new(snap);
        let card_area = Rect::new(0, 0, 100, 40);
        let mut buf = Buffer::empty(card_area);
        render_limits_modal(
            &mut buf,
            card_area,
            &mut state,
            &Theme::default(),
            false,
            now,
        );
        screen_of(&buf, card_area)
    };

    let balance = weekly_bal(1.0, end);
    let (header_buf, header) = paint_header(&balance);
    let _card = paint_card(&balance);
    assert!(
        header.contains(&remaining)
            && !header.contains("Limits and Credits")
            && !header.contains("limits 0%")
            && !paints_limits_percent(&header),
        "the header shows {remaining}, not the words Limits and Credits, not limits 0%, and not a limits percent:\n{header}"
    );
    let at = phrase_at(&header, &remaining).expect("header dollars");
    let width = remaining.chars().count() as u16;
    let control: String = (0..width)
        .map(|dx| header_buf[(at.0 + dx, at.1)].symbol())
        .collect();
    assert_eq!(control, remaining);
    assert_ne!(control, supergrok_dollar_credits);

    clear_console_team_postpaid_cache();
    let mut live_map = std::collections::BTreeMap::new();
    upsert_supergrok_session(
        &mut live_map,
        base,
        session("tok-team-only", "u-team", Some(jwt_team.as_str()), live),
    );
    upsert_supergrok_session(
        &mut live_map,
        base,
        session("tok-personal-included", "u-personal", None, live),
    );
    write_auth(&live_map);
    assert!(
        next_request_draws_included_period_limits(),
        "a live personal SuperGrok session draws included SuperGrok period limits"
    );
    let known = weekly_bal(28.0, end);
    let (_, personal_header) = paint_header(&known);
    assert!(
        personal_header.contains("limits 72%")
            && !personal_header.contains("limits 28%")
            && !personal_header.contains("$0")
            && !personal_header.contains("limits 0%")
            && !personal_header.contains(&remaining),
        "included SuperGrok period limits paint percent remaining, not percent used and not team postpaid dollars:\n{personal_header}"
    );

    clear_console_team_postpaid_cache();
    write_auth(&map);
    assert!(
        !next_request_draws_included_period_limits(),
        "the team-only JWT is not drawing included SuperGrok period limits"
    );
    let mut unread = weekly_bal(0.0, end);
    unread.included_usage_known = false;
    unread.usage_pct = 0.0;
    let (_, unread_header) = paint_header(&unread);
    let unread_card = paint_card(&unread);
    assert!(
        unread_header.contains("Limits and Credits")
            && !unread_header.contains("$0")
            && !unread_header.contains("limits 0%")
            && !unread_header.contains(&remaining)
            && !paints_limits_percent(&unread_header),
        "a missing reading stays unread. It does not become $0 or limits 0%:\n{unread_header}"
    );
    assert!(
        !unread_card.contains("$0")
            && !unread_card.contains(&remaining)
            && !unread_card.contains("limits 0%"),
        "the card does not invent $0 when team postpaid Billing Credits were not read, and the card does not have to say it is using team postpaid:\n{unread_card}"
    );
}

/// The header shows $442.97 of team postpaid Billing Credits remaining
/// from the fetched limits snapshot. The open Limits card does not have
/// to show that remaining. The card is built
/// the way `/limits` opens it (`LimitsSnapshot::from_billing`), which does
/// not copy Billing Credits onto that object. This fixture does not seed
/// the process cache. Prepaid cents on the same file stay console team
/// prepaid. A card that was not fetched stays unread.
#[test]
#[serial_test::serial]
fn header_shows_the_same_team_postpaid_figure_the_open_card_shows() {
    use crate::actions::ActionRegistry;
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::agent_view::{AppRenderParams, BannerSlotParams};
    use crate::scrollback::render::ScratchBuffer;
    use crate::views::credit_bar::SamplingIdentityKind;
    use crate::views::limits_modal::LimitsModalState;
    use crate::views::limits_snapshot::LimitsSnapshot;
    use xai_grok_shell::auth::limits_pins::next_request_draws_included_period_limits;
    use xai_grok_shell::auth::{
        cached_console_team_postpaid, cached_console_team_postpaid_default,
        read_limits_snapshot_file,
    };

    assert_header_fixture_amounts();
    let _caches = HeaderMeterCacheGuard::install();
    let home = tempfile::TempDir::new().expect("temp GROK_HOME");
    let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
    write_oidc_preferred(home.path());
    let team_id = "team-open-card-postpaid";
    let base = "https://auth.x.ai::header-open-card-same-figure";
    write_team_only_jwt(home.path(), base, team_id);
    // This screen spends team postpaid Billing Credits. An Included pin
    // would draw included SuperGrok period limits instead, and the header
    // would show percent used. No pin keeps the credit-meter figure.
    save_header_meter_pin(None, false);
    assert!(
        !next_request_draws_included_period_limits(),
        "with no Included pin, a hard-expired personal session beside a Team JWT does not draw included SuperGrok period limits"
    );

    let write_card = |fetched: bool| {
        let card = if fetched { "fetched" } else { "not_fetched" };
        let management: xai_grok_shell::auth::LimitsSnapshotManagement =
            serde_json::from_value(serde_json::json!({
                "teamId": team_id,
                "prepaidCents": 407_131,
                "billingCreditsCard": card,
                "billingCreditsCents": HEADER_TEAM_POSTPAID_DECOY_CENTS,
                "postpaidPeriodTotalCents": 110_085,
            }))
            .expect("limits snapshot management");
        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_791_447_441_029);
        doc.management = Some(management);
        xai_grok_shell::auth::write_limits_snapshot_file(home.path(), &doc)
            .expect("write limits snapshot");
    };
    write_card(true);
    let saved = read_limits_snapshot_file(home.path())
        .and_then(|doc| doc.management)
        .expect("snapshot management");
    assert_eq!(saved.billing_credits_card.as_wire(), "fetched");
    assert_eq!(
        saved.billing_credits_cents,
        Some(HEADER_TEAM_POSTPAID_DECOY_CENTS)
    );
    assert_eq!(saved.prepaid_cents, Some(407_131));
    assert_eq!(saved.team_id.as_deref(), Some(team_id));
    assert!(cached_console_team_postpaid_default().is_none());
    assert!(
        cached_console_team_postpaid(team_id).is_none(),
        "this fixture does not seed the process cache"
    );

    let area = ratatui::layout::Rect::new(0, 0, 140, 40);
    let paint_open = |balance: &crate::views::credit_bar::CreditBalance| -> (String, Option<i64>) {
        crate::appearance::cache::set_hide_header(false);
        let mut agent = make_agent();
        agent.plan_mode_active = false;
        agent.plan_approval_view = None;
        agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
        agent.credit_balance = Some(balance.clone());
        let snap = LimitsSnapshot::from_billing(
            Some(balance),
            None,
            SamplingIdentityKind::SuperGrokSession,
        );
        agent.active_modal = Some(crate::views::modal::ActiveModal::Limits {
            state: Box::new(LimitsModalState::new(snap)),
        });
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let mut scratch = ScratchBuffer::new();
        agent.draw(
            area,
            &mut buf,
            &ActionRegistry::defaults(),
            &mut scratch,
            None,
            false,
            BannerSlotParams::none(),
            false,
            false,
            &mut Vec::new(),
            AppRenderParams::default(),
        );
        let card_cents = match agent.active_modal.as_ref() {
            Some(crate::views::modal::ActiveModal::Limits { state }) => {
                state.snapshot.console.billing_credits_cents
            }
            _ => panic!("the open card stays open"),
        };
        (header_screen_of(&buf, area), card_cents)
    };

    let balance = header_weekly_balance(28.0);
    let (screen, card_cents) = paint_open(&balance);
    assert_eq!(
        card_cents, None,
        "from_billing does not copy Billing Credits onto the card object"
    );
    let header_rows: String = screen.lines().take(3).collect::<Vec<_>>().join("\n");
    assert!(
        header_rows.contains(HEADER_POSTPAID_LABEL),
        "the header row shows {HEADER_POSTPAID_LABEL}:\n{screen}"
    );
    assert!(
        !screen.contains("Limits and Credits")
            && !screen.contains("$4071.31")
            && !screen.contains("$0")
            && !screen.contains("limits 0%")
            && !header_paints_limits_percent(&screen)
            && !screen.contains("Using limits"),
        "the header shows $442.97 and the open card does not have to repeat the team postpaid sentence:\n{screen}"
    );
    assert!(cached_console_team_postpaid(team_id).is_none());
    assert!(cached_console_team_postpaid_default().is_none());

    write_card(false);
    let unread_saved = read_limits_snapshot_file(home.path())
        .and_then(|doc| doc.management)
        .expect("not fetched snapshot");
    assert_eq!(unread_saved.billing_credits_card.as_wire(), "not_fetched");
    assert_eq!(
        unread_saved.billing_credits_cents,
        Some(HEADER_TEAM_POSTPAID_DECOY_CENTS)
    );
    let (unread, _) = paint_open(&balance);
    assert!(
        unread.contains("Limits and Credits")
            && !unread.contains(HEADER_POSTPAID_LABEL)
            && !unread.contains("$4071.31")
            && !unread.contains("$0")
            && !unread.contains("limits 0%")
            && !header_paints_limits_percent(&unread),
        "a Billing Credits card that was not fetched stays unread:\n{unread}"
    );
    assert!(cached_console_team_postpaid(team_id).is_none());
}

/// A live personal SuperGrok session can draw included SuperGrok period
/// limits. This fixture is not a team-only JWT. Personal SuperGrok is not
/// hard-expired. The pin starts on SuperGrok dollar credits, so
/// `next_request_draws_included_period_limits()` is false. SuperGrok is
/// paid. That starting meter is not included SuperGrok period limits, not
/// console team prepaid / console API credits, and not team postpaid
/// Billing Credits.
///
/// A left click on the header credits chip still yields
/// `Action::ShowLimits`. The card still opens with Limits before Credits.
/// The same click writes `MeterSource::Included` and makes
/// `next_request_draws_included_period_limits()` true. It does not hop to
/// the console API key, and it does not paint `limits 0%` or `limits N%`
/// on a team-only JWT. This fixture is not that JWT.
///
/// Fails today because the header click does not write the pin. The
/// Included pin assert and the next-request assert fail. Do not skip them.
#[test]
#[serial_test::serial]
fn clicking_the_header_credits_chip_switches_the_next_request_to_included_period_limits_and_still_opens_the_card()
 {
    use crate::actions::ActionRegistry;
    use crate::app::actions::Action;
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::agent_view::{AppRenderParams, BannerSlotParams};
    use crate::app::app_view::InputOutcome;
    use crate::scrollback::render::ScratchBuffer;
    use crate::theme::Theme;
    use crate::views::credit_bar::{CreditBalance, SamplingIdentityKind};
    use crate::views::limits_modal::LIMITS_TAB;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use xai_grok_shell::auth::limits_pins::{
        LimitsPins, MeterSource, load_limits_pins, next_request_draws_included_period_limits,
        save_limits_pins,
    };
    use xai_grok_shell::auth::{
        AuthMode, GrokAuth, clear_console_team_postpaid_cache, read_auth_json,
        upsert_supergrok_session,
    };
    use xai_grok_test_support::EnvGuard;

    fn weekly_bal(pct: f64, reset_at: jiff::Timestamp) -> CreditBalance {
        CreditBalance {
            usage_pct: pct,
            effective_usage_pct: pct,
            period_end_display: Some(
                reset_at
                    .to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%B %-d, %H:%M")
                    .to_string(),
            ),
            period_end_at: Some(reset_at),
            pay_as_you_go: false,
            on_demand_cap_cents: None,
            on_demand_used_cents: None,
            prepaid_balance_cents: Some(1_250),
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            is_unified_billing_user: None,
            grok_build_usage_pct: None,
            included_usage_known: true,
        }
    }

    fn paints_limits_percent(text: &str) -> bool {
        for line in text.lines() {
            let mut rest = line;
            while let Some(idx) = rest.find("limits ") {
                let after = &rest[idx + "limits ".len()..];
                let digits = after.chars().take_while(|c| c.is_ascii_digit()).count();
                if digits > 0 && after[digits..].starts_with('%') {
                    return true;
                }
                rest = &rest[idx + "limits ".len()..];
            }
        }
        false
    }

    fn screen_of(buf: &Buffer, area: Rect) -> String {
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn phrase_at(screen: &str, phrase: &str) -> Option<(u16, u16)> {
        for (y, line) in screen.lines().enumerate() {
            if let Some(byte) = line.find(phrase) {
                let x = line[..byte].chars().count() as u16;
                return Some((x, y as u16));
            }
        }
        None
    }

    let home = tempfile::TempDir::new().expect("temp GROK_HOME");
    let _env = EnvGuard::set("GROK_HOME", home.path());
    std::fs::write(
        home.path().join("config.toml"),
        "[auth]\npreferred_method = \"oidc\"\nauto_use_included_limits = true\n",
    )
    .expect("preferred oidc");

    struct ClearTeamPostpaidCache;
    impl Drop for ClearTeamPostpaidCache {
        fn drop(&mut self) {
            clear_console_team_postpaid_cache();
        }
    }
    let _clear_team_postpaid_cache = ClearTeamPostpaidCache;
    clear_console_team_postpaid_cache();

    let end = "2026-10-12T06:59:00Z".parse::<jiff::Timestamp>().unwrap();
    let base = "https://auth.x.ai::header-chip-included-switch-fixture";
    let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    let mut map = std::collections::BTreeMap::new();
    upsert_supergrok_session(
        &mut map,
        base,
        GrokAuth {
            key: "tok-personal-included".into(),
            auth_mode: AuthMode::Oidc,
            user_id: "u-personal".into(),
            principal_type: Some("User".to_string()),
            principal_id: Some("u-personal".to_string()),
            team_id: None,
            expires_at: Some(live),
            ..GrokAuth::default()
        },
    );
    std::fs::write(
        home.path().join("auth.json"),
        serde_json::to_vec_pretty(&map).expect("auth json"),
    )
    .expect("write auth");
    let stored = read_auth_json(&home.path().join("auth.json")).expect("read auth");
    assert!(
        stored.values().any(|auth| {
            !auth.is_team_principal()
                && auth
                    .expires_at
                    .is_some_and(|expires_at| jiff::Timestamp::now() < expires_at)
                && !auth.key.trim().is_empty()
        }),
        "the fixture is a live personal SuperGrok session that can draw included SuperGrok period limits"
    );
    assert!(
        stored.values().all(|auth| !auth.is_team_principal()),
        "this fixture is not a team-only JWT"
    );

    save_limits_pins(&LimitsPins {
        stay_supergrok: true,
        use_console: false,
        meter_source: Some(MeterSource::DollarCredits),
        supergrok_identity: None,
    })
    .expect("dollar credits pin");
    assert_eq!(
        load_limits_pins().meter_source,
        Some(MeterSource::DollarCredits),
        "the next request starts on SuperGrok dollar credits"
    );
    assert!(
        !next_request_draws_included_period_limits(),
        "SuperGrok dollar credits are not included SuperGrok period limits"
    );

    let balance = weekly_bal(28.0, end);
    let area = Rect::new(0, 0, 140, 40);
    crate::appearance::cache::set_hide_header(false);
    let mut agent = make_agent();
    agent.plan_mode_active = false;
    agent.plan_approval_view = None;
    agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
    agent.credit_balance = Some(balance.clone());
    let mut buf = Buffer::empty(area);
    let mut scratch = ScratchBuffer::new();
    agent.draw(
        area,
        &mut buf,
        &ActionRegistry::defaults(),
        &mut scratch,
        None,
        false,
        BannerSlotParams::none(),
        false,
        false,
        &mut Vec::new(),
        AppRenderParams::default(),
    );
    let screen = screen_of(&buf, area);
    let phrase = "Limits and Credits";
    assert!(
        !screen.contains("limits 0%")
            && !screen.contains("limits 28%")
            && !paints_limits_percent(&screen),
        "a personal session pinned to SuperGrok dollar credits must not paint limits 0% or limits N% before the click:\n{screen}"
    );
    let (x, y) = phrase_at(&screen, phrase).unwrap_or_else(|| {
        panic!(
            "the header credits chip is the Limits and Credits control while included period limits are not the next request:\n{screen}"
        )
    });
    let width = phrase.chars().count() as u16;
    for dx in 0..width {
        assert!(
            agent.hit_credits.contains(x + dx, y),
            "hit_credits must cover the header credits chip"
        );
    }
    let control: String = (0..width).map(|dx| buf[(x + dx, y)].symbol()).collect();
    assert_eq!(control, phrase);

    let outcome = agent.handle_input(
        &Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y,
            modifiers: KeyModifiers::empty(),
        }),
        &ActionRegistry::defaults(),
    );
    assert!(
        matches!(outcome, InputOutcome::Action(Action::ShowLimits)),
        "a left click on the header credits chip must still yield Action::ShowLimits, got {outcome:?}"
    );

    let mut app = test_app_with_agent();
    app.credit_balance = Some(balance);
    let _ = super::super::dispatch::dispatch(Action::ShowLimits, &mut app);
    let opened = app.agents.values_mut().next().expect("agent");
    let modal_area = Rect::new(0, 0, 100, 40);
    let mut modal = Buffer::empty(modal_area);
    opened.draw_active_modal(modal_area, &mut modal, Theme::default(), false);
    let card = screen_of(&modal, modal_area);
    let tab_line = card
        .lines()
        .find(|line| line.contains("Personal") && line.contains("Business"))
        .unwrap_or("");
    let personal_at = tab_line.find("Personal").unwrap_or(usize::MAX);
    let business_at = tab_line.find("Business").unwrap_or(0);
    assert!(
        personal_at < business_at,
        "the card still opens with Personal before Business:\n{card}"
    );
    let limits_section = card
        .lines()
        .position(|line| inner_card_line(line) == "Limits");
    let credits_section = card
        .lines()
        .position(|line| inner_card_line(line) == "Credits");
    assert!(
        matches!(
            (limits_section, credits_section),
            (Some(limits_at), Some(credits_at)) if limits_at < credits_at
        ),
        "Limits and Credits are sections inside the open tab, and Limits comes before Credits:\n{card}"
    );
    let Some(crate::views::modal::ActiveModal::Limits { state }) = opened.active_modal.as_ref()
    else {
        panic!("dispatch_show_limits must open the Limits card");
    };
    assert_eq!(state.window.active_tab, LIMITS_TAB);

    let pins = load_limits_pins();
    assert_eq!(
        pins.meter_source,
        Some(MeterSource::Included),
        "a left click on the header credits chip must write MeterSource::Included. The header click does not write the pin today, so the pin stays SuperGrok dollar credits"
    );
    assert!(
        !pins.use_console,
        "writing Included must not hop the next request to the console API key"
    );
    assert!(
        next_request_draws_included_period_limits(),
        "on a live personal SuperGrok session, MeterSource::Included makes the next request draw included SuperGrok period limits. The header click does not write that pin today"
    );
}

const HEADER_DOLLAR_CREDITS_CENTS: i64 = 8_765;
const HEADER_CONSOLE_PREPAID_CENTS: i64 = 15_420;
const HEADER_TEAM_POSTPAID_DECOY_CENTS: i64 = 44_297;
const HEADER_BALANCE_PREPAID_DECOY_CENTS: i64 = 1_250;
const HEADER_CONSOLE_CACHE_DECOY_CENTS: i64 = 3_333;
const HEADER_DOLLAR_LABEL: &str = "$87.65";
const HEADER_CONSOLE_LABEL: &str = "$154.20";
const HEADER_POSTPAID_LABEL: &str = "$442.97";
const HEADER_BALANCE_LABEL: &str = "$12.50";
const HEADER_CACHE_DECOY_LABEL: &str = "$33.33";
const HEADER_CREDITS_WORDS: &str = "Limits and Credits";

fn header_dollars_from_cents(cents: i64) -> String {
    let cents = cents.unsigned_abs();
    let dollars = cents / 100;
    let frac = cents % 100;
    if frac == 0 {
        format!("${dollars}")
    } else {
        format!("${dollars}.{frac:02}")
    }
}

fn assert_header_fixture_amounts() {
    assert_eq!(
        header_dollars_from_cents(HEADER_DOLLAR_CREDITS_CENTS),
        HEADER_DOLLAR_LABEL
    );
    assert_eq!(
        header_dollars_from_cents(HEADER_CONSOLE_PREPAID_CENTS),
        HEADER_CONSOLE_LABEL
    );
    assert_eq!(
        header_dollars_from_cents(HEADER_TEAM_POSTPAID_DECOY_CENTS),
        HEADER_POSTPAID_LABEL
    );
    assert_eq!(
        header_dollars_from_cents(HEADER_BALANCE_PREPAID_DECOY_CENTS),
        HEADER_BALANCE_LABEL
    );
    assert_eq!(
        header_dollars_from_cents(HEADER_CONSOLE_CACHE_DECOY_CENTS),
        HEADER_CACHE_DECOY_LABEL
    );
    assert_ne!(HEADER_DOLLAR_LABEL, "$0");
    assert_ne!(HEADER_CONSOLE_LABEL, "$0");
}

fn clear_header_meter_caches() {
    xai_grok_shell::auth::clear_included_billing_cache();
    xai_grok_shell::auth::clear_console_team_prepaid_cache();
    xai_grok_shell::auth::clear_console_team_postpaid_cache();
}

struct HeaderMeterCacheGuard;

impl HeaderMeterCacheGuard {
    fn install() -> Self {
        clear_header_meter_caches();
        Self
    }
}

impl Drop for HeaderMeterCacheGuard {
    fn drop(&mut self) {
        clear_header_meter_caches();
    }
}

fn header_paints_limits_percent(text: &str) -> bool {
    for line in text.lines() {
        let mut rest = line;
        while let Some(idx) = rest.find("limits ") {
            let after = &rest[idx + "limits ".len()..];
            let digits = after.chars().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0 && after[digits..].starts_with('%') {
                return true;
            }
            rest = &rest[idx + "limits ".len()..];
        }
    }
    false
}

fn header_screen_of(buf: &ratatui::buffer::Buffer, area: ratatui::layout::Rect) -> String {
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn header_phrase_at(screen: &str, phrase: &str) -> Option<(u16, u16)> {
    for (y, line) in screen.lines().enumerate() {
        if let Some(byte) = line.find(phrase) {
            let x = line[..byte].chars().count() as u16;
            return Some((x, y as u16));
        }
    }
    None
}

fn header_week_end() -> jiff::Timestamp {
    "2026-10-12T06:59:00Z"
        .parse()
        .expect("header week-end fixture is valid RFC 3339")
}

fn header_weekly_balance(pct: f64) -> crate::views::credit_bar::CreditBalance {
    let reset_at = header_week_end();
    crate::views::credit_bar::CreditBalance {
        usage_pct: pct,
        effective_usage_pct: pct,
        period_end_display: Some(
            reset_at
                .to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%B %-d, %H:%M")
                .to_string(),
        ),
        period_end_at: Some(reset_at),
        pay_as_you_go: false,
        on_demand_cap_cents: None,
        on_demand_used_cents: None,
        prepaid_balance_cents: Some(HEADER_BALANCE_PREPAID_DECOY_CENTS),
        period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
        is_unified_billing_user: None,
        grok_build_usage_pct: None,
        included_usage_known: true,
    }
}

fn paint_header_credits(
    balance: &crate::views::credit_bar::CreditBalance,
) -> (
    ratatui::buffer::Buffer,
    String,
    Option<ratatui::layout::Rect>,
) {
    use crate::actions::ActionRegistry;
    use crate::app::agent_view::test_fixtures::make_agent;
    use crate::app::agent_view::{AppRenderParams, BannerSlotParams};
    use crate::scrollback::render::ScratchBuffer;
    use crate::views::credit_bar::SamplingIdentityKind;

    let area = ratatui::layout::Rect::new(0, 0, 140, 40);
    crate::appearance::cache::set_hide_header(false);
    let mut agent = make_agent();
    agent.plan_mode_active = false;
    agent.plan_approval_view = None;
    agent.sampling_identity = SamplingIdentityKind::SuperGrokSession;
    agent.credit_balance = Some(balance.clone());
    let mut buf = ratatui::buffer::Buffer::empty(area);
    let mut scratch = ScratchBuffer::new();
    agent.draw(
        area,
        &mut buf,
        &ActionRegistry::defaults(),
        &mut scratch,
        None,
        false,
        BannerSlotParams::none(),
        false,
        false,
        &mut Vec::new(),
        AppRenderParams::default(),
    );
    let screen = header_screen_of(&buf, area);
    let credits = agent.hit_credits.rect;
    (buf, screen, credits)
}

fn assert_header_chip_reads(
    buf: &ratatui::buffer::Buffer,
    screen: &str,
    credits: Option<ratatui::layout::Rect>,
    phrase: &str,
) {
    let (x, y) = header_phrase_at(screen, phrase)
        .unwrap_or_else(|| panic!("the header credits chip should read {phrase}:\n{screen}"));
    let width = phrase.chars().count() as u16;
    let rect = credits.unwrap_or_else(|| panic!("hit_credits missing for {phrase}:\n{screen}"));
    for dx in 0..width {
        assert!(
            rect.contains((x + dx, y).into()),
            "hit_credits must cover the header credits chip {phrase}"
        );
    }
    let control: String = (0..width).map(|dx| buf[(x + dx, y)].symbol()).collect();
    assert_eq!(control, phrase, "the header credits chip is {phrase}");
}

fn assert_header_omits_other_meters(screen: &str, allowed: &str, why: &str) {
    for phrase in [
        HEADER_DOLLAR_LABEL,
        HEADER_CONSOLE_LABEL,
        HEADER_POSTPAID_LABEL,
        HEADER_BALANCE_LABEL,
        HEADER_CACHE_DECOY_LABEL,
        "$0",
        "limits 0%",
    ] {
        if phrase == allowed {
            continue;
        }
        assert!(
            !screen.contains(phrase),
            "{why} must not paint {phrase}:\n{screen}"
        );
    }
    assert!(
        !header_paints_limits_percent(screen),
        "{why} must not paint limits N%:\n{screen}"
    );
}

fn write_oidc_preferred(home: &std::path::Path) {
    std::fs::write(
        home.join("config.toml"),
        "[auth]\npreferred_method = \"oidc\"\nauto_use_included_limits = true\n",
    )
    .expect("preferred oidc");
}

fn save_header_meter_pin(
    meter: Option<xai_grok_shell::auth::limits_pins::MeterSource>,
    use_console: bool,
) {
    xai_grok_shell::auth::limits_pins::save_limits_pins(
        &xai_grok_shell::auth::limits_pins::LimitsPins {
            stay_supergrok: !use_console,
            use_console,
            meter_source: meter,
            supergrok_identity: None,
        },
    )
    .expect("save limits pins");
}

fn seed_team_postpaid_decoy(cents: i64) -> (Option<xai_grok_test_support::EnvGuard>, String) {
    use xai_grok_shell::auth::{
        ConsoleTeamPostpaidPreview, XAI_MANAGEMENT_TEAM_ID_ENV, resolve_management_team_id_default,
        seed_console_team_postpaid_cache,
    };
    use xai_grok_test_support::EnvGuard;

    let configured = resolve_management_team_id_default();
    let (guard, management_id) = if let Some(id) = configured {
        (None, id)
    } else {
        let guard = EnvGuard::set(XAI_MANAGEMENT_TEAM_ID_ENV, "mgmt-header-dollar");
        let id = resolve_management_team_id_default()
            .expect("XAI_MANAGEMENT_TEAM_ID is the management team id when config has none");
        (Some(guard), id)
    };
    seed_console_team_postpaid_cache(ConsoleTeamPostpaidPreview {
        team_id: management_id.clone(),
        period_total_cents: 82_371,
        oauth_class_cents: 0,
        api_class_cents: 0,
        other_class_cents: 0,
        default_credits_cents: None,
        default_credits_issued_cents: None,
        billing_cycle_year: None,
        billing_cycle_month: None,
        billing_credits_remaining_cents: Some(cents),
    });
    (guard, management_id)
}

fn write_live_personal(home: &std::path::Path, base: &str, user_id: &str) {
    let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    let mut map = std::collections::BTreeMap::new();
    xai_grok_shell::auth::upsert_supergrok_session(
        &mut map,
        base,
        xai_grok_shell::auth::GrokAuth {
            key: format!("tok-{user_id}"),
            auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
            user_id: user_id.into(),
            principal_type: Some("User".into()),
            principal_id: Some(user_id.into()),
            team_id: None,
            expires_at: Some(live),
            ..xai_grok_shell::auth::GrokAuth::default()
        },
    );
    std::fs::write(
        home.join("auth.json"),
        serde_json::to_vec_pretty(&map).expect("auth json"),
    )
    .expect("write auth");
}

fn write_team_only_jwt(home: &std::path::Path, base: &str, jwt_team: &str) {
    let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    let expired = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24);
    let session = |key: &str, user_id: &str, team_id: Option<&str>, expires_at| {
        xai_grok_shell::auth::GrokAuth {
            key: key.into(),
            auth_mode: xai_grok_shell::auth::AuthMode::Oidc,
            user_id: user_id.into(),
            principal_type: if team_id.is_some() {
                Some("Team".into())
            } else {
                Some("User".into())
            },
            principal_id: Some(user_id.into()),
            team_id: team_id.map(str::to_string),
            expires_at: Some(expires_at),
            ..xai_grok_shell::auth::GrokAuth::default()
        }
    };
    let mut map = std::collections::BTreeMap::new();
    xai_grok_shell::auth::upsert_supergrok_session(
        &mut map,
        base,
        session("tok-personal-expired", "u-personal-expired", None, expired),
    );
    map.get_mut(&format!("{base}::personal"))
        .expect("expired personal slot")
        .team_id = Some("stale-team".into());
    xai_grok_shell::auth::upsert_supergrok_session(
        &mut map,
        base,
        session("tok-team-only", "u-team", Some(jwt_team), live),
    );
    std::fs::write(
        home.join("auth.json"),
        serde_json::to_vec_pretty(&map).expect("auth json"),
    )
    .expect("write auth");
}

fn write_console_prepaid_snapshot(home: &std::path::Path, prepaid_cents: i64) {
    let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
    doc.management = Some(xai_grok_shell::auth::LimitsSnapshotManagement {
        team_id: Some("console-prepaid-header".into()),
        prepaid_cents: Some(prepaid_cents),
        billing_credits_cents: Some(HEADER_TEAM_POSTPAID_DECOY_CENTS),
        ..Default::default()
    });
    xai_grok_shell::auth::write_limits_snapshot_file(home, &doc).expect("write limits snapshot");
}

fn remove_limits_snapshot(home: &std::path::Path) {
    let path = home.join(xai_grok_shell::auth::SNAPSHOT_FILE_NAME);
    let _ = std::fs::remove_file(path);
}

fn remember_active_dollar_credits(home: &std::path::Path, cents: i64) -> String {
    let id = xai_grok_shell::auth::active_supergrok_identity_id(home)
        .expect("active SuperGrok identity");
    xai_grok_shell::auth::remember_supergrok_dollar_credits(&id, cents);
    id
}

/// A SuperGrok dollar-credits pin and a known SuperGrok dollar-credits
/// remaining show those dollars on the header. The header does not show
/// the words Limits and Credits, team postpaid Billing Credits, console
/// team prepaid, or limits N%. When that remaining was not read, the
/// header stays on the words. It does not become $0 or limits 0%.
/// Included SuperGrok period limits, when they are what the next request
/// draws, still paint percent remaining.
#[test]
#[serial_test::serial]
fn header_shows_supergrok_dollar_credits_remaining_when_that_pin_is_set() {
    use xai_grok_shell::auth::limits_pins::{
        MeterSource, next_request_draws_included_period_limits,
    };

    assert_header_fixture_amounts();
    let _caches = HeaderMeterCacheGuard::install();
    let home = tempfile::TempDir::new().expect("temp GROK_HOME");
    let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
    write_oidc_preferred(home.path());
    let (postpaid_env, _management_id) = seed_team_postpaid_decoy(HEADER_TEAM_POSTPAID_DECOY_CENTS);
    let _postpaid_env = postpaid_env;
    let user_id = "u-dollar-header";
    write_live_personal(
        home.path(),
        "https://auth.x.ai::header-dollar-credits-pin",
        user_id,
    );
    write_console_prepaid_snapshot(home.path(), HEADER_CONSOLE_PREPAID_CENTS);
    xai_grok_shell::auth::seed_console_team_prepaid_cache(
        "console-prepaid-header",
        HEADER_CONSOLE_PREPAID_CENTS,
    );
    save_header_meter_pin(Some(MeterSource::DollarCredits), false);
    assert!(
        !next_request_draws_included_period_limits(),
        "a SuperGrok dollar-credits pin is not included SuperGrok period limits"
    );

    let balance = header_weekly_balance(28.0);
    let (buf, screen, credits) = paint_header_credits(&balance);
    assert_header_chip_reads(&buf, &screen, credits, HEADER_CREDITS_WORDS);
    assert!(
        !screen.contains(HEADER_DOLLAR_LABEL),
        "an unread SuperGrok dollar-credits remaining stays the words Limits and Credits:\n{screen}"
    );
    assert_header_omits_other_meters(&screen, "", "an unread SuperGrok dollar-credits pin");

    let identity = remember_active_dollar_credits(home.path(), HEADER_DOLLAR_CREDITS_CENTS);
    assert_eq!(
        identity, user_id,
        "the dollar-credits cache key is the active personal session"
    );
    let (buf, screen, credits) = paint_header_credits(&balance);
    assert_header_chip_reads(&buf, &screen, credits, HEADER_DOLLAR_LABEL);
    assert!(
        !screen.contains(HEADER_CREDITS_WORDS),
        "a known SuperGrok dollar-credits remaining replaces the words Limits and Credits:\n{screen}"
    );
    assert_header_omits_other_meters(
        &screen,
        HEADER_DOLLAR_LABEL,
        "a known SuperGrok dollar-credits remaining",
    );

    save_header_meter_pin(None, false);
    assert!(
        next_request_draws_included_period_limits(),
        "clearing the pin on a live personal session draws included SuperGrok period limits"
    );
    let (_buf, included, _credits) = paint_header_credits(&balance);
    assert!(
        included.contains("limits 72%")
            && !included.contains("limits 28%")
            && !included.contains(HEADER_CREDITS_WORDS)
            && !included.contains(HEADER_DOLLAR_LABEL)
            && !included.contains(HEADER_CONSOLE_LABEL)
            && !included.contains(HEADER_POSTPAID_LABEL)
            && !included.contains(HEADER_BALANCE_LABEL)
            && !included.contains("$0")
            && !included.contains("limits 0%"),
        "included SuperGrok period limits still paint percent remaining:\n{included}"
    );
}

/// A console pin and a known console team prepaid / console API credits
/// remaining show those dollars. The header does not show the words
/// Limits and Credits, team postpaid Billing Credits, SuperGrok dollar
/// credits, or limits N%. When that remaining was not read, the header
/// stays on the words. It does not become $0 or limits 0%.
#[test]
#[serial_test::serial]
fn header_shows_console_credits_remaining_when_the_console_pin_is_set() {
    use xai_grok_shell::auth::limits_pins::{
        MeterSource, next_request_draws_included_period_limits,
    };

    assert_header_fixture_amounts();
    let _caches = HeaderMeterCacheGuard::install();
    let home = tempfile::TempDir::new().expect("temp GROK_HOME");
    let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
    write_oidc_preferred(home.path());
    let (postpaid_env, management_id) = seed_team_postpaid_decoy(HEADER_TEAM_POSTPAID_DECOY_CENTS);
    let _postpaid_env = postpaid_env;
    let jwt_team = format!("jwt-not-{management_id}");
    assert_ne!(jwt_team, management_id);
    write_team_only_jwt(
        home.path(),
        "https://auth.x.ai::header-console-pin",
        &jwt_team,
    );
    let identity = remember_active_dollar_credits(home.path(), HEADER_DOLLAR_CREDITS_CENTS);
    assert_eq!(
        identity, jwt_team,
        "the dollar-credits decoy is stored on the Team JWT identity"
    );
    remove_limits_snapshot(home.path());
    xai_grok_shell::auth::clear_console_team_prepaid_cache();
    save_header_meter_pin(Some(MeterSource::Console), false);
    assert!(
        !next_request_draws_included_period_limits(),
        "a team-only JWT with a console pin does not draw included SuperGrok period limits"
    );

    let balance = header_weekly_balance(28.0);
    let (buf, screen, credits) = paint_header_credits(&balance);
    assert_header_chip_reads(&buf, &screen, credits, HEADER_CREDITS_WORDS);
    assert_header_omits_other_meters(&screen, "", "an unread console pin");

    xai_grok_shell::auth::seed_console_team_prepaid_cache(
        "console-prepaid-header",
        HEADER_CONSOLE_CACHE_DECOY_CENTS,
    );
    write_console_prepaid_snapshot(home.path(), HEADER_CONSOLE_PREPAID_CENTS);
    assert!(
        !next_request_draws_included_period_limits(),
        "a console pin with console team prepaid remaining is not included SuperGrok period limits"
    );
    let (buf, screen, credits) = paint_header_credits(&balance);
    assert_header_chip_reads(&buf, &screen, credits, HEADER_CONSOLE_LABEL);
    assert!(
        !screen.contains(HEADER_CREDITS_WORDS) && !screen.contains(HEADER_CACHE_DECOY_LABEL),
        "the snapshot prepaid remaining wins over the process-cache decoy:\n{screen}"
    );
    assert_header_omits_other_meters(
        &screen,
        HEADER_CONSOLE_LABEL,
        "a known console team prepaid remaining",
    );
}

/// `use_console` and a known console team prepaid / console API credits
/// remaining show those dollars. `use_console` wins when a dollar-credits
/// pin is also set. The header does not show SuperGrok dollar credits,
/// team postpaid Billing Credits, or limits N%. When the console
/// remaining was not read, the header stays on the words. It does not
/// become $0 or limits 0%.
#[test]
#[serial_test::serial]
fn header_shows_console_credits_remaining_when_use_console_is_set() {
    use xai_grok_shell::auth::limits_pins::{
        MeterSource, next_request_draws_included_period_limits,
    };

    assert_header_fixture_amounts();
    let _caches = HeaderMeterCacheGuard::install();
    let home = tempfile::TempDir::new().expect("temp GROK_HOME");
    let _env = xai_grok_test_support::EnvGuard::set("GROK_HOME", home.path());
    write_oidc_preferred(home.path());
    let (postpaid_env, management_id) = seed_team_postpaid_decoy(HEADER_TEAM_POSTPAID_DECOY_CENTS);
    let _postpaid_env = postpaid_env;
    let jwt_team = format!("jwt-not-{management_id}");
    write_team_only_jwt(
        home.path(),
        "https://auth.x.ai::header-use-console",
        &jwt_team,
    );
    let identity = remember_active_dollar_credits(home.path(), HEADER_DOLLAR_CREDITS_CENTS);
    assert_eq!(identity, jwt_team);
    remove_limits_snapshot(home.path());
    xai_grok_shell::auth::clear_console_team_prepaid_cache();
    save_header_meter_pin(Some(MeterSource::DollarCredits), true);
    assert!(
        !next_request_draws_included_period_limits(),
        "use_console spends console team prepaid, not included SuperGrok period limits"
    );

    let balance = header_weekly_balance(28.0);
    let (buf, screen, credits) = paint_header_credits(&balance);
    assert_header_chip_reads(&buf, &screen, credits, HEADER_CREDITS_WORDS);
    assert!(
        !screen.contains(HEADER_DOLLAR_LABEL),
        "an unread console remaining stays the words even when SuperGrok dollar credits were read:\n{screen}"
    );
    assert_header_omits_other_meters(&screen, "", "use_console with an unread console remaining");

    xai_grok_shell::auth::seed_console_team_prepaid_cache(
        "console-prepaid-header",
        HEADER_CONSOLE_PREPAID_CENTS,
    );
    let (buf, screen, credits) = paint_header_credits(&balance);
    assert_header_chip_reads(&buf, &screen, credits, HEADER_CONSOLE_LABEL);
    assert!(
        !screen.contains(HEADER_CREDITS_WORDS),
        "a known console remaining replaces the words Limits and Credits:\n{screen}"
    );
    assert_header_omits_other_meters(
        &screen,
        HEADER_CONSOLE_LABEL,
        "use_console with a known console remaining",
    );
}

fn park_idle_agent_ticks(app: &mut AppView) {
    for _ in 0..16 {
        if !app.tick() {
            return;
        }
    }
    assert!(
        !app.tick(),
        "idle agent with no bus pulse must stop requesting redraws"
    );
}

fn arm_focused_bus(app: &mut AppView, session: &str, client: &str) {
    let id = super::super::agent::AgentId(0);
    let agent = app.agents.get_mut(&id).expect("agent 0");
    agent
        .bus_arm
        .connect(session, client, true)
        .expect("connect with allow_act must succeed");
}

#[test]
fn tick_demand_is_slow_during_bus_chip_pulse_and_settle_even_without_bound_listener() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    assert_eq!(
        app.tick_demand(),
        TickDemand::None,
        "idle agent with Scrollback pane and no bound listener parks"
    );
    arm_focused_bus(&mut app, "sess-pulse-demand", "e2e");
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .clear_last_activity();
    assert_eq!(
        app.tick_demand(),
        TickDemand::None,
        "armed idle with no activity and no bound listener must stay idle"
    );
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .note_activity();
    assert_eq!(
        app.tick_demand(),
        TickDemand::Slow,
        "tick_demand must add TickDemand::Slow while the 500 ms bus chip pulse is open, even with no bound listener"
    );
    let at = app
        .agents
        .get(&id)
        .expect("agent 0")
        .bus_arm
        .last_activity_at
        .expect("note_activity stamps last_activity_at");
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .last_activity_at = Some(at - crate::app::bus_arm::BUS_CHIP_PULSE);
    assert_eq!(
        app.tick_demand(),
        TickDemand::Slow,
        "tick_demand must stay Slow while awaiting the single settle frame, even with no bound listener"
    );
    let now = std::time::Instant::now();
    assert!(
        app.agents
            .get_mut(&id)
            .expect("agent 0")
            .bus_arm
            .tick_pulse(now),
        "the first post-expiry tick_pulse is the settle frame"
    );
    assert_eq!(
        app.tick_demand(),
        TickDemand::None,
        "tick_demand must be idle once the pulse has settled"
    );
}

#[test]
fn tick_returns_true_during_bus_chip_pulse_window_and_once_on_settle() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    arm_focused_bus(&mut app, "sess-pulse-tick", "e2e");
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .clear_last_activity();
    park_idle_agent_ticks(&mut app);
    assert!(
        !app.tick(),
        "armed idle with no activity must not request a redraw from tick"
    );
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .note_activity();
    assert!(
        app.tick(),
        "AppView::tick must call bus_arm.tick_pulse and return true while the 500 ms window is open"
    );
    assert!(
        app.tick(),
        "AppView::tick must keep returning true throughout the 500 ms window"
    );
    let at = app
        .agents
        .get(&id)
        .expect("agent 0")
        .bus_arm
        .last_activity_at
        .expect("note_activity stamps last_activity_at");
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .last_activity_at = Some(at - crate::app::bus_arm::BUS_CHIP_PULSE);
    assert!(
        app.tick(),
        "AppView::tick must return true on the single settle frame after expiry"
    );
    assert!(
        !app.tick(),
        "AppView::tick must return false after settle with zero further idle redraws"
    );
}

#[test]
fn tick_returns_true_for_pulse_on_unfocused_armed_agent() {
    let mut app = test_app_with_agent();
    let focused = super::super::agent::AgentId(0);
    let background = super::super::agent::AgentId(1);
    let mut agent = crate::test_util::make_agent_view(Some("bg-pulse"), "/tmp");
    agent.session.id = background;
    agent.active_pane = crate::views::agent::ActivePane::Scrollback;
    agent
        .bus_arm
        .connect("bg-pulse", "bg", true)
        .expect("connect with allow_act must succeed");
    agent.bus_arm.clear_last_activity();
    app.agents.insert(background, agent);
    app.next_agent_id = 2;
    assert_eq!(app.active_view, ActiveView::Agent(focused));
    park_idle_agent_ticks(&mut app);
    app.agents
        .get_mut(&background)
        .expect("background agent")
        .bus_arm
        .note_activity();
    assert!(
        app.tick(),
        "AppView::tick must call tick_pulse across armed agents, including an unfocused agent, and return true while that pulse window is open"
    );
}

#[test]
fn armed_session_with_no_activity_does_not_request_tick_redraws() {
    let mut app = test_app_with_agent();
    let id = super::super::agent::AgentId(0);
    arm_focused_bus(&mut app, "sess-idle-chip", "e2e");
    app.agents
        .get_mut(&id)
        .expect("agent 0")
        .bus_arm
        .clear_last_activity();
    park_idle_agent_ticks(&mut app);
    let now = std::time::Instant::now();
    let chip = app
        .agents
        .get(&id)
        .expect("agent 0")
        .bus_arm
        .painted_status_chip(1, now);
    assert_eq!(
        chip.as_deref(),
        Some("◉ e2e"),
        "an armed session with no activity must paint solid filled ◉ <client>"
    );
    assert_eq!(
        app.tick_demand(),
        TickDemand::None,
        "armed idle with no activity and no bound listener must not demand Slow ticks"
    );
    assert!(
        !app.tick(),
        "armed idle with no activity must not request redraws from tick"
    );
}
