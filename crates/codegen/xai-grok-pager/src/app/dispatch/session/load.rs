//! Session loading, session pickers, and deep-search dispatchers.
use super::foreign::{
    dispatch_fetch_session_list, invalidate_foreign_picker, next_picker_list_generation,
};
use super::fork::build_child_fork_marker;
use super::lifecycle::{
    abandon_unused_empty_for_load, clear_startup_actions, dispatch_new_session_inner,
    dispatch_new_worktree_session, refuse_chat_mode_build_agent,
};
use super::picker_routing::{PickerRequest, PickerSeqKind, accept_picker_result};
use crate::acp::tracker::AcpUpdateTracker;
use crate::app::actions::{Action, Effect, ModelChoice};
use crate::app::agent::QueueEntryKind;
use crate::app::agent::{AgentCommand, AgentId, AgentSession, AgentState};
use crate::app::agent_view::{AgentView, PromptInputMode};
#[cfg(feature = "local-workspace")]
use crate::app::app_view::ActiveView;
use crate::app::app_view::AppView;
use crate::app::cancel_latency::TurnEnd;
use crate::app::dispatch::ctx::{
    SwitchCause, find_agent_id_by_session_id, get_active_agent, get_active_agent_mut,
    switch_to_agent, with_active_agent,
};
use crate::app::dispatch::modes::inherit_auto_mode;
use crate::app::dispatch::prompt::{defer_to_open_reload_window, supersede_open_reload_window};
use crate::app::dispatch::queue::{maybe_drain_queue, note_peek_page_flip};
use crate::app::dispatch::router::dispatch;
use crate::app::dispatch::status::notify_session_ready;
use crate::app::dispatch::transcript::extensions_modal_tab_fetches;
use crate::scrollback::block::RenderBlock;
use crate::scrollback::blocks::SessionEvent;
use crate::scrollback::state::ScrollbackState;
use crate::views::session_picker_surface::SessionPickerHost;
use agent_client_protocol::v1::schema as acp;
use std::path::{Path, PathBuf};
/// Create a placeholder agent and load an existing session by ID.
/// `session_cwd` overrides the CWD in the `LoadSessionRequest`.
/// This is needed when resuming a session that was created in a different CWD (e.g., a worktree).
pub(in crate::app::dispatch) fn dispatch_load_session(
    app: &mut AppView,
    session_id: String,
    session_cwd: Option<std::path::PathBuf>,
    chat_kind: bool,
) -> Vec<Effect> {
    if !app.session_startup_allowed() {
        #[cfg(feature = "local-workspace")]
        {
            app.deferred_startup.history_load_as_build = app.welcome_history_load_as_build;
            app.welcome_history_load_as_build = false;
        }
        app.deferred_startup.session =
            Some(crate::app::session_startup::DeferredSessionStartup::Load {
                session_id,
                session_cwd,
                chat_kind,
            });
        return vec![];
    }
    dispatch_load_session_ungated(app, session_id, session_cwd, chat_kind, true, true)
}
/// Clear `session_id` from any existing agent that already owns the given session, then return a freshly constructed [`acp::SessionId`].
/// Without this, `find_session_match` finds the stale agent first (IndexMap insertion order) and routes ACP notifications to it, not the new agent.
pub(in crate::app::dispatch) fn clear_stale_session_id(
    app: &mut AppView,
    session_id: &str,
) -> acp::SessionId {
    let sid = acp::SessionId::new(session_id);
    let replaced_agents = app
        .agents
        .iter()
        .filter_map(|(agent_id, agent)| {
            (agent.session.session_id.as_ref() == Some(&sid)).then_some(*agent_id)
        })
        .collect::<std::collections::HashSet<_>>();
    if let Some(dashboard) = app.dashboard.as_mut() {
        dashboard.prepare_agent_unbind(&replaced_agents, &mut app.agents);
    }
    for agent in app.agents.values_mut() {
        if agent.session.session_id.as_ref() == Some(&sid) {
            agent.unbind_session_id();
        }
    }
    sid
}
pub(in crate::app::dispatch) fn focus_if_session_already_open(
    app: &mut AppView,
    session_id: &str,
    chat_kind: bool,
) -> Option<AgentId> {
    use crate::app::app_view::ActiveView;
    use crate::views::dashboard::DashboardRowId;
    let expected_conversation_entry = session_opens_as_chat(app, chat_kind);
    let existing_id = app.agents.iter().find_map(|(id, a)| {
        let sid_ok = a
            .session
            .session_id
            .as_ref()
            .is_some_and(|sid| &*sid.0 == session_id);
        if !sid_ok || a.conversation_entry != expected_conversation_entry {
            return None;
        }
        if a.loading_placeholder_id.is_some() && !a.session.loading_replay {
            return None;
        }
        Some(*id)
    })?;
    if let Some(agent) = app.agents.get_mut(&existing_id) {
        agent.close_subagent_fullscreen();
    }
    let retarget_overlay = match app.active_view {
        ActiveView::AgentDashboard => true,
        ActiveView::Agent(visible) => app.dashboard.as_ref().is_some_and(|d| {
            d.attached_agent == Some(visible) || d.attached_agent == Some(existing_id)
        }),
        _ => false,
    };
    if retarget_overlay && let Some(d) = app.dashboard.as_mut() {
        d.focus_row(DashboardRowId::TopLevel(existing_id));
        d.attached_agent = Some(existing_id);
    }
    switch_to_agent(app, existing_id, SwitchCause::Load);
    Some(existing_id)
}
/// Matches the effects layer's `is_chat_path` after history-bypass clearing of `SessionFlags.chat_mode`.
/// True for a conversation-entry row, or under sticky `--chat` without the local-disk history bypass.
/// Gateway resumes (no bypass) are Chat; history-bypass local-disk rows stay Build.
pub(in crate::app::dispatch) fn session_opens_as_chat(app: &AppView, chat_kind: bool) -> bool {
    if chat_kind {
        return true;
    }
    #[cfg(feature = "local-workspace")]
    if app.welcome_history_load_as_build {
        return false;
    }
    app.chat_mode
}
fn dispatch_load_session_ungated(
    app: &mut AppView,
    session_id: String,
    session_cwd: Option<std::path::PathBuf>,
    chat_kind: bool,
    restore_fork_parent: bool,
    focus: bool,
) -> Vec<Effect> {
    #[cfg(feature = "local-workspace")]
    let bypass_chat_refusal = app.welcome_history_load_as_build;
    #[cfg(not(feature = "local-workspace"))]
    let bypass_chat_refusal = false;
    if !bypass_chat_refusal
        && crate::app::session_startup::chat_mode_refuses_local_build_load(
            app.chat_mode,
            chat_kind,
            &session_id,
            &app.cwd,
        )
    {
        #[cfg(feature = "local-workspace")]
        {
            app.welcome_history_load_as_build = false;
        }
        app.show_toast(crate::app::session_startup::CHAT_MODE_LOCAL_BUILD_REFUSAL);
        return vec![];
    }
    invalidate_picker_fetch_on_dismiss(app);
    if focus_if_session_already_open(app, &session_id, chat_kind).is_some() {
        #[cfg(feature = "local-workspace")]
        {
            app.welcome_history_load_as_build = false;
        }
        return vec![];
    }
    let mut effects = abandon_unused_empty_for_load(app, &session_id);
    let identity_rebind = super::super::dashboard::WorkspaceIdentityRebind::capture(app);
    let acp_session_id = clear_stale_session_id(app, &session_id);
    let agent_id = AgentId(app.next_agent_id);
    app.next_agent_id += 1;
    let mut scrollback = ScrollbackState::new();
    scrollback.set_appearance(app.appearance.clone());
    let loading_msg = if matches!(app.restore_code, Some(true)) {
        format!("Restoring code for session {}...", session_id)
    } else {
        format!("Loading session {}...", session_id)
    };
    let loading_placeholder_id = scrollback.push_block(RenderBlock::system(loading_msg));
    let agent = AgentView::from_app(
        app,
        AgentSession {
            id: agent_id,
            acp_tx: app.acp_tx.clone(),
            session_id: Some(acp_session_id),
            models: app.models.clone(),
            state: AgentState::Idle,
            tracker: AcpUpdateTracker::new(),
            cwd: session_cwd.clone().unwrap_or_else(|| app.cwd.clone()),
            is_worktree: crate::app::session_startup::parent_session_is_worktree(
                &session_id,
                session_cwd.as_deref().unwrap_or(app.cwd.as_path()),
            ),
            forked_from: None,
            pending_prompts: std::collections::VecDeque::new(),
            next_queue_id: 0,
            yolo_mode: app.default_yolo,
            auto_mode: inherit_auto_mode(app),
            prompt_history: Vec::new(),
            prompt_history_loading: true,
            loading_replay: true,
            restore_degree: None,
            rate_limited: false,
            model_incompatible: false,
            credit_limit_blocked: false,
            free_usage_blocked: false,
            available_commands: app.bootstrap_acp_commands.clone(),
            available_commands_generation: 1,
            available_tools: None,
            model_switch_pending: false,
            hook_block_hold: false,
            blocked_prompt: None,
            user_model_preference: None,
            deferred_model_switch: app.deferred_model_switch_from_cli(),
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
        scrollback,
    );
    app.agents.insert(agent_id, agent);
    identity_rebind.apply(app);
    let conversation_entry = session_opens_as_chat(app, chat_kind);
    let agent_mut = app.agents.get_mut(&agent_id).unwrap();
    agent_mut.attached_as_viewer = true;
    agent_mut.begin_replay_window();
    agent_mut.loading_placeholder_id = Some(loading_placeholder_id);
    agent_mut.prompt.set_compact(app.appearance.prompt.compact);
    agent_mut.prompt.adopt_slash_mru(app.slash_mru.clone());
    agent_mut
        .prompt
        .adopt_command_tags(app.command_tags.clone());
    agent_mut
        .prompt
        .set_contextual_hints(app.contextual_hints.undo, app.contextual_hints.plan_mode);
    agent_mut.set_session_recap_available(app.session_recap_available);
    agent_mut.set_voice_mode_available(app.voice_mode_enabled);
    agent_mut.scrollback.begin_batch();
    if matches!(app.restore_code, Some(true)) {
        agent_mut.session.start_command(AgentCommand::RestoreCode);
        agent_mut.turn_started_at = Some(std::time::Instant::now());
    }
    agent_mut.apply_app_scoped_gates(
        app.sharing_enabled,
        app.usage_visible,
        !app.has_external_auth_provider,
        app.chat_mode,
        app.screen_mode,
        &app.active_announcements,
        &app.tier_restricted_commands,
    );
    agent_mut.chat_kind = chat_kind || app.chat_mode;
    agent_mut.conversation_entry = conversation_entry;
    #[cfg(feature = "local-workspace")]
    {
        let history_build = app.welcome_history_load_as_build;
        let local_intent = match &app.welcome_session_local_workspace {
            Some(Some(_)) => true,
            Some(None) => false,
            None => {
                if chat_kind {
                    false
                } else {
                    crate::app::session_startup::active_local_workspace()
                        .ok()
                        .flatten()
                        .is_some()
                }
            }
        };
        let (mode, cli_locked) =
            crate::views::welcome::workspace_mode::indicator_for_opening_session(
                chat_kind,
                history_build,
                app.local_workspace_startup_locked,
                local_intent,
            );
        agent_mut.workspace_mode = mode;
        agent_mut.workspace_mode_cli_locked = cli_locked;
    }
    agent_mut.apply_credit_balance(app.credit_balance.clone(), app.auto_topup.clone());
    agent_mut
        .prompt
        .slash_controller
        .registry_mut()
        .set_plugins_visible(!app.appearance.disable_plugins);
    if focus {
        switch_to_agent(app, agent_id, SwitchCause::Load);
    }
    if restore_fork_parent {
        let parent_cwd = session_cwd.clone().unwrap_or_else(|| app.cwd.clone());
        if let Some(parent_id) =
            crate::app::session_startup::fork_parent_session_id(&session_id, &parent_cwd)
        {
            // The parent is for the family switcher. It must not take focus
            // from the child that was just opened, and it must not load its
            // own parent.
            effects.extend(dispatch_load_session_ungated(
                app,
                parent_id,
                Some(parent_cwd),
                chat_kind,
                false,
                false,
            ));
        }
    }
    effects.push(Effect::LoadSession {
        agent_id,
        session_id,
        session_cwd,
        // Conversation-entry bit; effects OR SessionFlags.chat_mode for meta.
        chat_kind,
    });
    effects
}
/// Load the session selected in the session picker.
pub(in crate::app::dispatch) fn dispatch_pick_session(
    app: &mut AppView,
    index: usize,
) -> Vec<Effect> {
    use crate::views::modal::ActiveModal;
    if session_picker_external_filter_active(app) {
        let source = get_active_agent(app)
            .and_then(|agent| match agent.active_modal.as_ref() {
                Some(ActiveModal::SessionPicker {
                    entries: Some(entries),
                    ..
                }) => entries.get(index),
                _ => None,
            })
            .or_else(|| {
                app.session_picker_entries
                    .as_ref()
                    .and_then(|entries| entries.get(index))
            })
            .map(|entry| entry.source.as_str());
        if !source.is_some_and(crate::app::foreign_sessions::is_foreign_picker_source) {
            return vec![];
        }
    }
    let mut picker_dismissed = false;
    let entry_data = if let Some(agent) = get_active_agent_mut(app) {
        if let Some(ActiveModal::SessionPicker { entries, .. }) = agent.active_modal.as_mut() {
            let data = entries
                .as_ref()
                .and_then(|s| s.get(index))
                .map(|e| (e.id.clone(), e.source.clone(), e.cwd.clone()));
            agent.active_modal = None;
            picker_dismissed = true;
            data
        } else {
            None
        }
    } else {
        None
    };
    if picker_dismissed {
        invalidate_picker_fetch_on_dismiss(app);
    }
    let (session_id, source, cwd) = match entry_data {
        Some(d) => d,
        None => {
            let sessions = match app.session_picker_entries.take() {
                Some(s) => s,
                None => return vec![],
            };
            if !picker_dismissed {
                invalidate_picker_fetch_on_dismiss(app);
            }
            let entry = match sessions.get(index) {
                Some(e) => e,
                None => return vec![],
            };
            let d = (entry.id.clone(), entry.source.clone(), entry.cwd.clone());
            app.session_picker_loading = false;
            app.session_picker_state.set_query("");
            app.session_picker_state.search_active = false;
            app.session_picker_state.expanded.clear();
            app.session_picker_content_results = None;
            app.session_picker_content_loading = false;
            d
        }
    };
    if let Some(foreign_source) =
        crate::app::foreign_sessions::ForeignPickerSource::from_picker_source(&source)
    {
        let prompt = foreign_source.resume_prompt(&session_id);
        clear_startup_actions(app);
        if !app.session_startup_allowed() {
            app.deferred_startup.session = Some(
                crate::app::session_startup::DeferredSessionStartup::ForeignResume {
                    tool: foreign_source.tool(),
                    native_id: session_id,
                },
            );
            return vec![];
        }
        let mut effects = dispatch_new_session_inner(app, None);
        effects.extend(dispatch(Action::SendPrompt(prompt), app));
        return effects;
    }
    let chat_kind = source == "conversation";
    #[cfg(feature = "local-workspace")]
    if app.chat_mode && matches!(app.active_view, ActiveView::Welcome) {
        if app.local_workspace_startup_locked {
            crate::views::welcome::workspace_mode::log_cli_lock_wins(app.welcome_workspace_mode);
        } else {
            let mode = crate::views::welcome::WelcomeWorkspaceMode::from_history_source(&source);
            if app.welcome_workspace_mode != mode {
                crate::views::welcome::workspace_mode::log_history_source(
                    "history_auto_switch",
                    Some(mode),
                    None,
                    Some(source.as_str()),
                );
                app.welcome_workspace_mode = mode;
            }
            if chat_kind {
                app.welcome_session_local_workspace = None;
            }
        }
        if !chat_kind {
            app.welcome_history_load_as_build = true;
        }
    }
    if crate::app::is_daemon_or_remote_control_row(&source) {
        return dispatch_daemon_session_pick(app, session_id, cwd);
    }
    if chat_kind {
        return dispatch_load_session(app, session_id, None, true);
    }
    let local_cwd = app.cwd.to_string_lossy().to_string();
    if xai_grok_shell::session::resolve_local_session(&session_id, &local_cwd).is_some() {
        return dispatch_load_session(app, session_id, None, false);
    }
    if let Some(original_cwd) = xai_grok_shell::session::resolve_local_session_any_cwd(&session_id)
    {
        return dispatch_load_session(
            app,
            session_id,
            Some(std::path::PathBuf::from(original_cwd)),
            false,
        );
    }
    if source == "remote" || source == "both" {
        if focus_if_session_already_open(app, &session_id, false).is_some() {
            #[cfg(feature = "local-workspace")]
            {
                app.welcome_history_load_as_build = false;
            }
            return vec![];
        }
        app.show_toast("Restoring session from remote...");
        dispatch_load_session_with_restore(app, session_id, cwd)
    } else {
        #[cfg(feature = "local-workspace")]
        {
            app.welcome_history_load_as_build = false;
        }
        app.show_toast("Session not found locally");
        vec![]
    }
}
fn dispatch_daemon_session_pick(app: &mut AppView, session_id: String, cwd: String) -> Vec<Effect> {
    #[cfg(feature = "local-workspace")]
    {
        app.welcome_history_load_as_build = true;
    }
    let session_cwd = (!cwd.is_empty()).then(|| std::path::PathBuf::from(cwd));
    dispatch_load_session(app, session_id, session_cwd, false)
}
/// Pick a session from the picker and resume it in a new git worktree.
pub(in crate::app::dispatch) fn dispatch_pick_session_in_worktree(
    app: &mut AppView,
    index: usize,
) -> Vec<Effect> {
    use crate::views::modal::ActiveModal;
    if session_picker_external_filter_active(app) {
        return vec![];
    }
    let is_foreign = get_active_agent(app)
        .and_then(|agent| match agent.active_modal.as_ref() {
            Some(ActiveModal::SessionPicker {
                entries: Some(entries),
                ..
            }) => entries.get(index),
            _ => None,
        })
        .or_else(|| {
            app.session_picker_entries
                .as_ref()
                .and_then(|entries| entries.get(index))
        })
        .is_some_and(|entry| crate::app::foreign_sessions::is_foreign_picker_source(&entry.source));
    if is_foreign {
        app.show_toast("External sessions can't be resumed in a worktree");
        return vec![];
    }
    let mut picker_dismissed = false;
    let entry_data = if let Some(agent) = get_active_agent_mut(app) {
        if let Some(ActiveModal::SessionPicker { entries, .. }) = agent.active_modal.as_mut() {
            let data = entries
                .as_ref()
                .and_then(|s| s.get(index))
                .map(|e| (e.id.clone(), e.source.clone()));
            agent.active_modal = None;
            picker_dismissed = true;
            data
        } else {
            None
        }
    } else {
        None
    };
    if picker_dismissed {
        invalidate_picker_fetch_on_dismiss(app);
    }
    let (session_id, source) = match entry_data {
        Some(d) => d,
        None => {
            let sessions = match app.session_picker_entries.take() {
                Some(s) => s,
                None => return vec![],
            };
            if !picker_dismissed {
                invalidate_picker_fetch_on_dismiss(app);
            }
            let entry = match sessions.get(index) {
                Some(e) => e,
                None => return vec![],
            };
            let d = (entry.id.clone(), entry.source.clone());
            app.session_picker_loading = false;
            app.session_picker_state.set_query("");
            app.session_picker_state.search_active = false;
            app.session_picker_state.expanded.clear();
            d
        }
    };
    if source == "conversation" {
        app.show_toast("Chat conversations can't be resumed in a worktree");
        return vec![];
    }
    if crate::app::is_daemon_or_remote_control_row(&source) {
        app.show_toast(
            "Sessions from the daemon or another machine can't be resumed in a worktree",
        );
        return vec![];
    }
    #[cfg(feature = "local-workspace")]
    if app.chat_mode && matches!(app.active_view, ActiveView::Welcome) {
        if app.local_workspace_startup_locked {
            crate::views::welcome::workspace_mode::log_cli_lock_wins(app.welcome_workspace_mode);
        } else {
            let mode = crate::views::welcome::WelcomeWorkspaceMode::from_history_source(&source);
            if app.welcome_workspace_mode != mode {
                crate::views::welcome::workspace_mode::log_history_source(
                    "history_auto_switch",
                    Some(mode),
                    None,
                    Some(source.as_str()),
                );
                app.welcome_workspace_mode = mode;
            }
        }
        app.welcome_history_load_as_build = true;
    }
    dispatch_new_worktree_session(app, Some(session_id), None, None, None, None, None)
}
fn keep_picker_entry(
    entry: &crate::app::app_view::SessionPickerEntry,
    source: &str,
    session_id: &str,
    match_id_only: bool,
) -> bool {
    if match_id_only {
        entry.id != session_id
    } else {
        entry.source != source || entry.id != session_id
    }
}
/// Remove a deleted session identity from the modal session picker and the welcome-screen picker, then re-anchor the selection on a real row.
///
/// Called after [`crate::app::actions::TaskResult::DeleteSessionComplete`] so the just-deleted entry vanishes without a full refetch.
pub(in crate::app::dispatch) fn remove_session_from_pickers(
    app: &mut AppView,
    source: &str,
    session_id: &str,
    match_id_only: bool,
) {
    use crate::views::modal::ActiveModal;
    use crate::views::session_picker::build_entry_map;
    if let Some(agent) = get_active_agent_mut(app)
        && let Some(ActiveModal::SessionPicker {
            entries,
            content_results,
            state,
            source_filter,
            content_loading,
            entries_query,
            pending_delete,
            detail_seq,
            ..
        }) = agent.active_modal.as_mut()
    {
        *detail_seq += 1;
        if pending_delete
            .as_ref()
            .is_some_and(|pd| pd.source == source && pd.session_id == session_id)
        {
            *pending_delete = None;
        }
        if let Some(list) = entries.as_mut() {
            list.retain(|entry| keep_picker_entry(entry, source, session_id, match_id_only));
        }
        if let Some(hits) = content_results.as_mut() {
            hits.retain(|h| h.session_id != session_id);
        }
        let current_repo =
            crate::views::session_picker::repo_name_from_cwd(&agent.session.cwd.to_string_lossy());
        let map = build_entry_map(
            entries.as_deref(),
            content_results.as_deref(),
            crate::views::session_picker::effective_filter_query(
                state.query(),
                entries_query.as_deref(),
            ),
            true,
            *content_loading,
            *source_filter,
            Some(current_repo.as_str()),
        );
        reanchor_grouped_selection(state, &map);
    }
    app.session_picker_detail_seq += 1;
    if app
        .session_picker_pending_delete
        .as_ref()
        .is_some_and(|pd| pd.source == source && pd.session_id == session_id)
    {
        app.session_picker_pending_delete = None;
    }
    if let Some(list) = app.session_picker_entries.as_mut() {
        list.retain(|entry| keep_picker_entry(entry, source, session_id, match_id_only));
    }
    if let Some(hits) = app.session_picker_content_results.as_mut() {
        hits.retain(|h| h.session_id != session_id);
    }
    let welcome_current_repo =
        crate::views::session_picker::repo_name_from_cwd(&app.cwd.to_string_lossy());
    let welcome_map = build_entry_map(
        app.session_picker_entries.as_deref(),
        app.session_picker_content_results.as_deref(),
        crate::views::session_picker::effective_filter_query(
            app.session_picker_state.query(),
            app.session_picker_entries_query.as_deref(),
        ),
        app.session_picker_grouped,
        app.session_picker_content_loading,
        app.session_picker_source_filter,
        Some(welcome_current_repo.as_str()),
    );
    reanchor_grouped_selection(&mut app.session_picker_state, &welcome_map);
}
/// Clamp `state.selected` to a selectable slot in a grouped picker `map`, where `Some` is a selectable row and `None` a non-selectable header.
pub(in crate::app::dispatch) fn reanchor_grouped_selection<T>(
    state: &mut crate::views::picker::PickerState,
    map: &[Option<T>],
) {
    state.scroll_offset = None;
    if map.is_empty() {
        state.selected = 0;
        return;
    }
    let mut sel = state.selected.min(map.len() - 1);
    while sel > 0 && map.get(sel).is_none_or(Option::is_none) {
        sel -= 1;
    }
    if map.get(sel).is_none_or(Option::is_none) {
        sel = map.iter().position(|e| e.is_some()).unwrap_or(0);
    }
    state.selected = sel;
}
fn advance_session_source_filter(
    state: &mut crate::views::picker::PickerState,
    source_filter: &mut crate::views::session_picker::SourceFilter,
    pending_delete: &mut Option<crate::views::session_picker::PendingDelete>,
) -> bool {
    use crate::views::session_picker::SourceFilter;
    let previous = *source_filter;
    *source_filter = source_filter.next();
    state.selected = 0;
    state.scroll_offset = None;
    *pending_delete = None;
    previous == SourceFilter::Headless || *source_filter == SourceFilter::Headless
}
/// Drop natives cached under the previous Headless policy.
/// Keep `Some([])` on an active filter so `show_picker` stays up while the refetch loads.
fn drop_stale_natives_for_headless_cross(
    entries: &mut Option<Vec<crate::app::app_view::SessionPickerEntry>>,
    source_filter: crate::views::session_picker::SourceFilter,
) {
    crate::app::foreign_sessions::replace_native_entries(entries, Vec::new());
    if source_filter.is_active() && entries.is_none() {
        *entries = Some(Vec::new());
    }
}
pub(in crate::app::dispatch) fn dispatch_cycle_session_source_filter(
    app: &mut AppView,
) -> Vec<Effect> {
    use crate::views::modal::ActiveModal;
    let chat_mode = app.chat_mode;
    let mut has_crossed_headless = false;
    let mut is_handled_by_modal = false;
    let mut request_identity = (SessionPickerHost::Welcome, app.session_picker_generation);
    let mut restart_search = None;
    if let Some(agent) = get_active_agent_mut(app)
        && let Some(ActiveModal::SessionPicker {
            state,
            entries,
            loading,
            content_results,
            content_loading,
            deep_search_seq,
            generation,
            source_filter,
            pending_delete,
            detail_seq,
            ..
        }) = agent.active_modal.as_mut()
    {
        *detail_seq += 1;
        has_crossed_headless = advance_session_source_filter(state, source_filter, pending_delete);
        request_identity = (SessionPickerHost::AgentModal, *generation);
        if source_filter.is_content_search_disabled() || has_crossed_headless {
            *content_results = None;
            *content_loading = false;
            *deep_search_seq += 1;
            state.expanded.clear();
        }
        if has_crossed_headless {
            drop_stale_natives_for_headless_cross(entries, *source_filter);
            *loading = true;
            let query = state.query().trim().to_string();
            if !chat_mode && !source_filter.is_content_search_disabled() && query.len() >= 2 {
                *content_loading = true;
                restart_search = Some(Effect::DeepSearchSessions {
                    host: request_identity.0,
                    generation: request_identity.1,
                    query,
                    seq: *deep_search_seq,
                    headless_policy: source_filter.headless_policy(),
                });
            }
        }
        is_handled_by_modal = true;
    }
    if !is_handled_by_modal {
        app.session_picker_detail_seq += 1;
        has_crossed_headless = advance_session_source_filter(
            &mut app.session_picker_state,
            &mut app.session_picker_source_filter,
            &mut app.session_picker_pending_delete,
        );
        if app
            .session_picker_source_filter
            .is_content_search_disabled()
            || has_crossed_headless
        {
            app.session_picker_content_results = None;
            app.session_picker_content_loading = false;
            app.session_picker_deep_search_seq += 1;
            app.session_picker_state.expanded.clear();
        }
        if has_crossed_headless {
            drop_stale_natives_for_headless_cross(
                &mut app.session_picker_entries,
                app.session_picker_source_filter,
            );
            app.session_picker_loading = true;
            let query = app.session_picker_state.query().trim().to_string();
            if !chat_mode
                && !app
                    .session_picker_source_filter
                    .is_content_search_disabled()
                && query.len() >= 2
            {
                app.session_picker_content_loading = true;
                restart_search = Some(Effect::DeepSearchSessions {
                    host: request_identity.0,
                    generation: request_identity.1,
                    query,
                    seq: app.session_picker_deep_search_seq,
                    headless_policy: app.session_picker_source_filter.headless_policy(),
                });
            }
        }
    }
    if !has_crossed_headless {
        return vec![];
    }
    let seq = next_picker_list_generation(app);
    let mut effects = vec![Effect::FetchSessionList {
        host: request_identity.0,
        cwd_override: None,
        generation: request_identity.1,
        query: None,
        seq,
        kind_filter: super::foreign::welcome_history_kind_filter(app),
        headless_policy: super::foreign::active_picker_headless_policy(app),
    }];
    effects.extend(restart_search);
    effects
}
pub(in crate::app::dispatch) fn dispatch_trigger_deep_search(
    app: &mut AppView,
    force: bool,
) -> Vec<Effect> {
    use crate::views::modal::ActiveModal;
    if app.chat_mode {
        return dispatch_chat_search_refetch(app, force);
    }
    if let Some(agent) = get_active_agent_mut(app)
        && let Some(ActiveModal::SessionPicker {
            state,
            content_results,
            content_loading,
            deep_search_seq,
            generation,
            source_filter,
            ..
        }) = agent.active_modal.as_mut()
    {
        if source_filter.is_content_search_disabled() {
            *deep_search_seq += 1;
            *content_results = None;
            *content_loading = false;
            state.expanded.clear();
            return vec![];
        }
        let query = state.query().trim().to_string();
        *deep_search_seq += 1;
        let seq = *deep_search_seq;
        if query.len() < 2 {
            *content_results = None;
            *content_loading = false;
            return vec![];
        }
        *content_loading = true;
        let host = SessionPickerHost::AgentModal;
        let generation = *generation;
        if force {
            return vec![Effect::DeepSearchSessions {
                host,
                generation,
                query,
                seq,
                headless_policy: source_filter.headless_policy(),
            }];
        }
        return vec![Effect::DebounceSessionSearch {
            host,
            generation,
            query,
            seq,
            kind_filter: super::foreign::welcome_history_kind_filter(app),
        }];
    }
    if app
        .session_picker_source_filter
        .is_content_search_disabled()
    {
        app.session_picker_deep_search_seq += 1;
        app.session_picker_content_results = None;
        app.session_picker_content_loading = false;
        app.session_picker_state.expanded.clear();
        return vec![];
    }
    let query = app.session_picker_state.query().trim().to_string();
    app.session_picker_deep_search_seq += 1;
    let seq = app.session_picker_deep_search_seq;
    if query.len() < 2 {
        app.session_picker_content_results = None;
        app.session_picker_content_loading = false;
        return vec![];
    }
    app.session_picker_content_loading = true;
    let host = SessionPickerHost::Welcome;
    let generation = app.session_picker_generation;
    if force {
        vec![Effect::DeepSearchSessions {
            host,
            generation,
            query,
            seq,
            headless_policy: app.session_picker_source_filter.headless_policy(),
        }]
    } else {
        vec![Effect::DebounceSessionSearch {
            host,
            generation,
            query,
            seq,
            kind_filter: super::foreign::welcome_history_kind_filter(app),
        }]
    }
}
/// Chat-mode replacement for local deep search: refetch the session list with the picker query pushed down as `x.ai/session/list` `query`.
/// Keystrokes are coalesced through [`Effect::DebounceSessionSearch`]; a forced search (Ctrl+/) or a cleared query fetches immediately.
/// Every trigger bumps `session_picker_list_seq`, so stale in-flight debounces and fetches are dropped when they complete.
fn dispatch_chat_search_refetch(app: &mut AppView, force: bool) -> Vec<Effect> {
    use crate::views::modal::ActiveModal;
    let (host, generation, query) = if let Some(agent) = get_active_agent(app)
        && let Some(ActiveModal::SessionPicker {
            state, generation, ..
        }) = agent.active_modal.as_ref()
    {
        (
            SessionPickerHost::AgentModal,
            *generation,
            state.query().trim().to_string(),
        )
    } else {
        (
            SessionPickerHost::Welcome,
            app.session_picker_generation,
            app.session_picker_state.query().trim().to_string(),
        )
    };
    let seq = next_picker_list_generation(app);
    if query.is_empty() {
        set_chat_search_loading(app, host, false);
        return vec![Effect::FetchSessionList {
            host,
            cwd_override: None,
            generation,
            query: None,
            seq,
            kind_filter: super::foreign::welcome_history_kind_filter(app),
            headless_policy: super::foreign::active_picker_headless_policy(app),
        }];
    }
    set_chat_search_loading(app, host, true);
    if force {
        vec![Effect::FetchSessionList {
            host,
            cwd_override: None,
            generation,
            query: Some(query),
            seq,
            kind_filter: super::foreign::welcome_history_kind_filter(app),
            headless_policy: super::foreign::active_picker_headless_policy(app),
        }]
    } else {
        vec![Effect::DebounceSessionSearch {
            host,
            generation,
            query,
            seq,
            kind_filter: super::foreign::welcome_history_kind_filter(app),
        }]
    }
}
/// Flip the search in-flight flag on the picker host the caller already resolved as the search's requester.
fn set_chat_search_loading(app: &mut AppView, host: SessionPickerHost, loading: bool) {
    use crate::views::modal::ActiveModal;
    match host {
        SessionPickerHost::AgentModal => {
            if let Some(agent) = get_active_agent_mut(app)
                && let Some(ActiveModal::SessionPicker {
                    content_loading, ..
                }) = agent.active_modal.as_mut()
            {
                *content_loading = loading;
            }
        }
        SessionPickerHost::Welcome => app.session_picker_content_loading = loading,
        SessionPickerHost::Dashboard => {
            if let Some(surface) = app.dashboard_session_picker.as_mut() {
                surface.content_loading = loading;
            }
        }
    }
}
fn session_picker_entry_source<'a>(app: &'a AppView, session_id: &str) -> Option<&'a str> {
    use crate::views::modal::ActiveModal;
    if let Some(agent) = get_active_agent(app)
        && let Some(ActiveModal::SessionPicker {
            entries: Some(entries),
            ..
        }) = agent.active_modal.as_ref()
        && let Some(e) = entries.iter().find(|e| e.id == session_id)
    {
        return Some(e.source.as_str());
    }
    app.session_picker_entries
        .as_ref()
        .and_then(|entries| entries.iter().find(|e| e.id == session_id))
        .map(|entry| entry.source.as_str())
}
pub(in crate::app::dispatch) fn session_picker_external_filter_active(app: &AppView) -> bool {
    use crate::views::modal::ActiveModal;
    if let Some(agent) = get_active_agent(app)
        && let Some(ActiveModal::SessionPicker { source_filter, .. }) = agent.active_modal.as_ref()
    {
        return *source_filter == crate::views::session_picker::SourceFilter::External;
    }
    app.session_picker_source_filter == crate::views::session_picker::SourceFilter::External
}
/// Whether the picker row with `session_id` is a backend conversation.
pub(in crate::app::dispatch) fn session_picker_entry_is_conversation(
    app: &AppView,
    session_id: &str,
) -> bool {
    session_picker_entry_source(app, session_id) == Some("conversation")
}
pub(in crate::app::dispatch) fn session_picker_entry_matches(
    app: &AppView,
    source: &str,
    session_id: &str,
) -> bool {
    use crate::views::modal::ActiveModal;
    if let Some(agent) = get_active_agent(app)
        && let Some(ActiveModal::SessionPicker {
            entries,
            content_results,
            ..
        }) = agent.active_modal.as_ref()
    {
        return entries.as_ref().is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry.source == source && entry.id == session_id)
        }) || (source == "local"
            && content_results
                .as_ref()
                .is_some_and(|results| results.iter().any(|hit| hit.session_id == session_id)));
    }
    app.session_picker_entries.as_ref().is_some_and(|entries| {
        entries
            .iter()
            .any(|entry| entry.source == source && entry.id == session_id)
    }) || (source == "local"
        && app
            .session_picker_content_results
            .as_ref()
            .is_some_and(|results| results.iter().any(|hit| hit.session_id == session_id)))
}
/// Pick a session from deep content search results.
pub(in crate::app::dispatch) fn dispatch_pick_content_session(
    app: &mut AppView,
    session_id: String,
    cwd: String,
) -> Vec<Effect> {
    if session_picker_external_filter_active(app) {
        return vec![];
    }
    let chat_kind = session_picker_entry_is_conversation(app, &session_id);
    app.session_picker_entries = None;
    app.session_picker_loading = false;
    app.session_picker_state.reset();
    app.session_picker_content_results = None;
    app.session_picker_content_loading = false;
    invalidate_picker_fetch_on_dismiss(app);
    if chat_kind {
        return dispatch_load_session(app, session_id, None, true);
    }
    let local_cwd = app.cwd.to_string_lossy().to_string();
    if xai_grok_shell::session::resolve_local_session(&session_id, &local_cwd).is_some() {
        return dispatch_load_session(app, session_id, None, false);
    }
    if let Some(original_cwd) = xai_grok_shell::session::resolve_local_session_any_cwd(&session_id)
    {
        return dispatch_load_session(
            app,
            session_id,
            Some(std::path::PathBuf::from(original_cwd)),
            false,
        );
    }
    if focus_if_session_already_open(app, &session_id, false).is_some() {
        return vec![];
    }
    app.show_toast("Restoring session from remote...");
    dispatch_load_session_with_restore(app, session_id, cwd)
}
/// Create a placeholder agent and restore a remote session before loading.
/// Build rows only; conversation rows never reach the restore path.
pub(in crate::app::dispatch) fn dispatch_load_session_with_restore(
    app: &mut AppView,
    session_id: String,
    session_cwd: String,
) -> Vec<Effect> {
    #[cfg(feature = "local-workspace")]
    let bypass_chat_refusal = app.welcome_history_load_as_build;
    #[cfg(not(feature = "local-workspace"))]
    let bypass_chat_refusal = false;
    if !bypass_chat_refusal
        && crate::app::session_startup::chat_mode_refuses_local_build_load(
            app.chat_mode,
            false,
            &session_id,
            &app.cwd,
        )
    {
        #[cfg(feature = "local-workspace")]
        {
            app.welcome_history_load_as_build = false;
        }
        app.show_toast(crate::app::session_startup::CHAT_MODE_LOCAL_BUILD_REFUSAL);
        return vec![];
    }
    if focus_if_session_already_open(app, &session_id, false).is_some() {
        #[cfg(feature = "local-workspace")]
        {
            app.welcome_history_load_as_build = false;
        }
        return vec![];
    }
    let agent_id = AgentId(app.next_agent_id);
    app.next_agent_id += 1;
    let mut scrollback = ScrollbackState::new();
    scrollback.set_appearance(app.appearance.clone());
    scrollback.push_block(RenderBlock::system(format!(
        "Restoring session {session_id} from remote..."
    )));
    let agent = AgentView::from_app(
        app,
        AgentSession {
            id: agent_id,
            acp_tx: app.acp_tx.clone(),
            session_id: None,
            models: app.models.clone(),
            state: AgentState::Idle,
            tracker: AcpUpdateTracker::new(),
            cwd: app.cwd.clone(),
            is_worktree: crate::app::session_startup::parent_session_is_worktree(
                &session_id,
                &app.cwd,
            ),
            forked_from: None,
            pending_prompts: std::collections::VecDeque::new(),
            next_queue_id: 0,
            yolo_mode: app.default_yolo,
            auto_mode: inherit_auto_mode(app),
            prompt_history: Vec::new(),
            prompt_history_loading: true,
            loading_replay: true,
            restore_degree: None,
            rate_limited: false,
            model_incompatible: false,
            credit_limit_blocked: false,
            free_usage_blocked: false,
            available_commands: app.bootstrap_acp_commands.clone(),
            available_commands_generation: 1,
            available_tools: None,
            model_switch_pending: false,
            hook_block_hold: false,
            blocked_prompt: None,
            user_model_preference: None,
            deferred_model_switch: app.deferred_model_switch_from_cli(),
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
        scrollback,
    );
    app.agents.insert(agent_id, agent);
    let conversation_entry = session_opens_as_chat(app, false);
    {
        let agent = app.agents.get_mut(&agent_id).unwrap();
        agent.attached_as_viewer = true;
        agent.begin_replay_window();
        agent.prompt.set_compact(app.appearance.prompt.compact);
        agent.prompt.adopt_slash_mru(app.slash_mru.clone());
        agent.prompt.adopt_command_tags(app.command_tags.clone());
        agent
            .prompt
            .set_contextual_hints(app.contextual_hints.undo, app.contextual_hints.plan_mode);
        agent.set_session_recap_available(app.session_recap_available);
        agent.set_voice_mode_available(app.voice_mode_enabled);
        agent.apply_app_scoped_gates(
            app.sharing_enabled,
            app.usage_visible,
            !app.has_external_auth_provider,
            app.chat_mode,
            app.screen_mode,
            &app.active_announcements,
            &app.tier_restricted_commands,
        );
        agent.chat_kind = app.chat_mode;
        agent.conversation_entry = conversation_entry;
        #[cfg(feature = "local-workspace")]
        {
            let history_build = app.welcome_history_load_as_build;
            let local_intent = match &app.welcome_session_local_workspace {
                Some(Some(_)) => true,
                Some(None) => false,
                None => crate::app::session_startup::active_local_workspace()
                    .ok()
                    .flatten()
                    .is_some(),
            };
            let (mode, cli_locked) =
                crate::views::welcome::workspace_mode::indicator_for_opening_session(
                    false,
                    history_build,
                    app.local_workspace_startup_locked,
                    local_intent,
                );
            agent.workspace_mode = mode;
            agent.workspace_mode_cli_locked = cli_locked;
        }
        agent.apply_credit_balance(app.credit_balance.clone(), app.auto_topup.clone());
        agent
            .prompt
            .slash_controller
            .registry_mut()
            .set_plugins_visible(!app.appearance.disable_plugins);
    }
    switch_to_agent(app, agent_id, SwitchCause::Load);
    vec![Effect::RestoreAndLoadSession {
        agent_id,
        session_id,
        session_cwd,
    }]
}
/// True when every local queue row is an unsent `/rebuild` flush.
///
/// Session load must leave those rows queued. They are not a new Human
/// turn, and they are not a prompt the operator submitted while load was
/// still open.
fn session_load_keeps_rebuild_flushed_queue(agent: &AgentView) -> bool {
    if agent.session.pending_prompts.is_empty() {
        return false;
    }
    let Some(session_id) = agent.session.session_id.as_ref() else {
        return false;
    };
    let cwd = agent.session.cwd.to_string_lossy();
    let sid = session_id.0.as_ref();
    let Ok(rows) =
        xai_grok_shell::session::unsent_prompt_draft::pending_prompts::load_pending_prompts(
            &cwd, sid,
        )
    else {
        return false;
    };
    let Ok(wal) = xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd, sid) else {
        return false;
    };
    if rows.is_empty() || wal.is_empty() {
        return false;
    }
    let chat_blob = xai_grok_shell::session::prompt_wal::chat_history_path(&cwd, sid)
        .and_then(|path| std::fs::read_to_string(path).ok());
    agent.session.pending_prompts.iter().all(|prompt| {
        let text = prompt.text.trim();
        if text.is_empty() {
            return false;
        }
        let on_disk = rows.iter().any(|row| row.text.trim() == text);
        let flushed = wal.iter().any(|rec| {
            rec.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::RebuildFlush
                && rec.text.trim() == text
        });
        on_disk
            && flushed
            && !xai_grok_shell::session::prompt_wal::operator_text_already_recorded(
                text,
                &agent.session.prompt_history,
                &[],
                chat_blob.as_deref(),
            )
            && !scrollback_records_user_text(agent, text)
    })
}

fn scrollback_records_user_text(agent: &AgentView, text: &str) -> bool {
    let needle = text.trim();
    if needle.is_empty() {
        return false;
    }
    for idx in 0..agent.scrollback.len() {
        let Some(entry) = agent.scrollback.entry(idx) else {
            continue;
        };
        let RenderBlock::UserPrompt(block) = &entry.block else {
            continue;
        };
        if xai_grok_shell::session::prompt_wal::operator_text_matches_recorded(needle, &block.text)
        {
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(in crate::app::dispatch) fn handle_session_loaded(
    app: &mut AppView,
    agent_id: AgentId,
    session_id: acp::SessionId,
    new_models: Option<acp::SessionModeState>,
    modes: Option<acp::SessionModeState>,
    code_restored: bool,
    restore_summary: Option<String>,
    restore_degree: Option<xai_grok_workspace::session::git::RestoreDegree>,
    running_prompt_id: Option<String>,
    scheduler_background_loops: Option<bool>,
) -> Vec<Effect> {
    tracing::info!(
        "Session loaded for agent {:?} session {:?}",
        agent_id,
        session_id,
    );
    if app
        .agents
        .get_mut(&agent_id)
        .is_some_and(|agent| defer_to_open_reload_window(agent, agent_id, "SessionLoaded"))
    {
        return vec![];
    }
    let identity_rebind = super::super::dashboard::WorkspaceIdentityRebind::capture(app);
    crate::app::workspace_sync::allow_loaded_session(app, session_id.0.as_ref());
    if let Some(agent) = app.agents.get_mut(&agent_id) {
        let hydrate_sid = session_id.clone();
        agent.bind_session_id(session_id.clone());
        let marker_cwd = agent.session.cwd.to_string_lossy().into_owned();
        let marker_sid = session_id.0.to_string();
        // One-shot: the sidecar means the pane was open at the last
        // `/rebuild` persist. Later docks in this load rewrite the file.
        // The rewrite is consumed again after Approve is bound.
        let consumed_isolated_preview =
            crate::slash::commands::plan::take_isolated_preview_open(&marker_cwd, &marker_sid);
        // Issue #313: an already approved plan must not dock the plan review
        // screen again on resume.
        if consumed_isolated_preview
            && !crate::slash::commands::plan::load_plan_approved_implement(&marker_cwd, &marker_sid)
        {
            agent.view_plan_requested = true;
        }
        agent.scrollback.end_batch();
        apply_canceled_turn_resume_on_load(
            agent,
            app.current_ui.resume_canceled_turn_on_restart_enabled(),
        );
        drop_recorded_occupancy_when_no_cancel_marker(agent);
        agent.session.loading_replay = false;
        // Replayed spawn can leave unfinished rows when meta.json already
        // recorded a host exit and no matching subagent_finished was replayed.
        let parent_cwd = agent.session.cwd.clone();
        for info in agent.subagent_sessions.values_mut() {
            crate::app::subagent::mark_finished_from_meta_if_host_exited(
                info,
                &parent_cwd,
                session_id.0.as_ref(),
            );
        }
        agent.arm_late_replay_grace();
        agent.session.restore_degree = restore_degree;
        agent.session.finish_turn(&mut agent.scrollback);
        agent.mark_turn_finished(TurnEnd::Aborted);
        if let Some(placeholder_id) = agent.loading_placeholder_id.take() {
            agent.scrollback.remove_entry(placeholder_id);
        }
        if let Some(m) = new_models {
            let next = super::lifecycle::models_keeping_chosen_effort(
                &agent.session.models,
                &app.models,
                m,
            );
            app.models = next;
            agent.session.models = app.models.clone();
        }
        agent.apply_session_modes(modes);
        let deferred = crate::app::dispatch::session::lifecycle::apply_deferred_model_switch(
            agent,
            app.cli_effort_token.as_deref(),
        );
        match (code_restored, restore_summary.as_deref()) {
            (true, Some(s)) => {
                agent
                    .scrollback
                    .push_block(RenderBlock::system(format!("\u{2713} Code restored: {s}")));
            }
            (false, Some(s)) => {
                agent.scrollback.push_block(RenderBlock::system(format!(
                    "\u{26A0} Code restore failed: {s}"
                )));
            }
            _ => {}
        }
        if let Some(info) = agent.pending_fork_banner.take() {
            let sid = agent
                .session
                .session_id
                .as_ref()
                .map(|s| s.0.as_ref())
                .unwrap_or("???");
            let banner = build_child_fork_marker(
                sid,
                &info.parent_sid,
                info.worktree,
                crate::views::dashboard::session_switch_hint_command(app.screen_mode.is_minimal()),
            );
            agent.scrollback.push_block(RenderBlock::system(banner));
        }
        let adopting = running_prompt_id
            .as_deref()
            .is_some_and(|pid| agent.should_adopt_running_prompt(pid));
        let preserve = running_prompt_id.as_deref().filter(|_| adopting);
        agent.reset_follow_ups_for_reload_preserving(preserve);
        if adopting && let Some(running_pid) = running_prompt_id {
            agent.adopt_running_prompt(running_pid);
        } else {
            agent.scrollback.finish_all_running();
            for child in agent.subagent_views.values_mut() {
                child.scrollback.finish_all_running();
            }
        }
        let mut effects = Vec::new();
        if let Some(directive) = agent.pending_first_prompt.take() {
            agent.session.enqueue_prompt_front(directive);
        }
        crate::app::dispatch::rebuild::announce_rebuild_relaunch_identity(agent);
        crate::app::bus_arm::restore_rebuild_bus_after_announce(
            &mut agent.bus_arm,
            session_id.0.as_ref(),
        );
        agent.reconcile_restored_unsent_occupancy(adopting);
        agent.apply_persisted_plan_decision_on_load();
        // `/view-plan` during reconnect, a composer that still holds that
        // slash, or the persisted Isolated Preview marker. Capture before
        // open clears the slash. Flush parks a held restore after this
        // borrow ends, and that flush unmounts a local idle pane.
        let dock_plan = agent.view_plan_requested || agent.composer_holds_view_plan_slash();
        if dock_plan {
            agent.view_plan_requested = true;
            agent.open_plan_from_view_plan_or_status();
        }
        // A `/rebuild` flush writes the still-queued interject to
        // `pending_prompts.json` and a RebuildFlush WAL line. Bind already
        // restored that row. Draining it here paints a Human turn, and the
        // following queue restore then drops the same body as already issued.
        // Prompts that are not that flush (a submit while load was open, or
        // continue-interrupted-turn) still drain.
        let keep_rebuilt_queue = session_load_keeps_rebuild_flushed_queue(agent);
        let (page_flip_entry, drain_effects) = if keep_rebuilt_queue {
            (None, Vec::new())
        } else {
            let drain = maybe_drain_queue(agent, &mut app.pending_image_notices);
            (drain.page_flip_entry, drain.effects)
        };
        effects.extend(drain_effects);
        let cwd = agent.session.cwd.clone();
        effects.push(Effect::HydrateSessionMetaFromDisk {
            agent_id,
            session_id: hydrate_sid.clone(),
            cwd: cwd.clone(),
            last_turn_summary_gen: agent.last_turn_summary_gen,
        });
        agent.seed_prompt_history_from_scrollback();
        agent.session.prompt_history_loading = true;
        effects.push(Effect::FetchPromptHistory {
            agent_id,
            cwd,
            session_id: hydrate_sid.to_string(),
        });
        effects.push(Effect::FetchSessionAgentName {
            agent_id,
            session_id: hydrate_sid.clone(),
        });
        if app.plugin_cta_enabled {
            effects.push(Effect::FetchPluginCtaCatalog {
                agent_id,
                session_id: hydrate_sid.clone(),
            });
        }
        effects.push(Effect::FetchBilling {
            agent_id,
            silent: true,
            nonce: Default::default(),
            force_refresh: false,
        });
        if let Some(switch) = deferred {
            agent.session.model_switch_pending = true;
            effects.push(Effect::SwitchModel {
                agent_id,
                session_id: hydrate_sid.clone(),
                choice: ModelChoice {
                    effort: switch.effort,
                    ..ModelChoice::new(switch.model_id)
                },
                prev_model_id: switch.prev_model_id,
            });
        }
        if std::mem::take(&mut agent.pending_extensions_fetch)
            && let Some(modal) = agent.extensions_modal.as_mut()
        {
            effects.extend(extensions_modal_tab_fetches(
                modal,
                agent_id,
                hydrate_sid.clone(),
            ));
        }
        if let Some(effect) = crate::app::active_session_heartbeat::register_effect(agent) {
            effects.push(effect);
        }
        // Resume `exit_plan_mode` docks only when this flag is still set.
        // The open above clears it once a live waiter is bound, and the
        // waiter is not bound until the flush below.
        if dock_plan {
            agent.view_plan_requested = true;
        }
        notify_session_ready(&app.notification_service, agent);
        crate::memory_release::release_retained_memory("session-load-replay");
        note_peek_page_flip(app, agent_id, page_flip_entry);
        identity_rebind.apply(app);
        if let Some(mode) = scheduler_background_loops {
            app.session_loop_fire_detached.insert(agent_id, mode);
        }
        crate::app::acp_handler::flush_pending_exit_plan_mode(app);
        if dock_plan && let Some(agent) = app.agents.get_mut(&agent_id) {
            // The flush parks the held waiter and unmounts the local idle
            // pane. Bind Approve on that waiter when this load asked to dock.
            agent.view_plan_requested = true;
            agent.open_plan_from_view_plan_or_status();
        }
        if consumed_isolated_preview {
            let _ =
                crate::slash::commands::plan::take_isolated_preview_open(&marker_cwd, &marker_sid);
        }
        return effects;
    }
    vec![]
}

/// True when replay shows the last real user turn already finished
/// successfully (`TurnCompleted` after that prompt). A leftover
/// `canceled_turn_resume.json` is then stale: drop it, do not re-fire.
fn primary_user_turn_finished_successfully(scrollback: &ScrollbackState) -> bool {
    let len = scrollback.len();
    let mut last_user: Option<usize> = None;
    for idx in (0..len).rev() {
        let Some(entry) = scrollback.entry(idx) else {
            continue;
        };
        if let RenderBlock::UserPrompt(block) = &entry.block {
            if block.is_bash || block.is_cron {
                continue;
            }
            last_user = Some(idx);
            break;
        }
    }
    let Some(user_idx) = last_user else {
        return false;
    };
    let mut last_terminal: Option<&SessionEvent> = None;
    for idx in (user_idx + 1)..len {
        let Some(entry) = scrollback.entry(idx) else {
            continue;
        };
        if let RenderBlock::SessionEvent(block) = &entry.block
            && block.event.is_turn_terminal()
        {
            last_terminal = Some(&block.event);
        }
    }
    matches!(last_terminal, Some(SessionEvent::TurnCompleted { .. }))
}

/// Last-session bind with no `canceled_turn_resume.json`.
/// Disk pending is restored, then a `continue_prior_work` row that matches
/// chat history is dropped. The ordinary drop still spares that flag so
/// pause and compact can keep a row. This pass is only the bind that has
/// no cancel marker. It does not write a marker.
fn drop_recorded_occupancy_when_no_cancel_marker(agent: &mut AgentView) {
    let Some(sid) = agent.session.session_id.as_ref().map(|s| s.0.to_string()) else {
        return;
    };
    let cwd = agent.session.cwd.to_string_lossy().into_owned();
    let Ok(None) =
        xai_grok_shell::session::canceled_turn_resume::load_canceled_turn_resume(&cwd, &sid)
    else {
        return;
    };
    agent.restore_pending_prompts_from_disk();
    let needles = agent.committed_human_turn_texts(false, true);
    agent.session.pending_prompts.retain(|prompt| {
        prompt.kind != QueueEntryKind::Prompt
            || !prompt.continue_prior_work
            || !needles.iter().any(|recorded| {
                xai_grok_shell::session::prompt_wal::operator_text_matches_recorded(
                    &prompt.text,
                    recorded,
                )
            })
    });
    agent.sync_queue_pane();
}

/// Re-queue a canceled mid-turn once when the session marker is present and
/// continue-interrupted-turn is on. Toast is **Continuing interrupted turn**,
/// not `/resume` session pick. One-shot: the marker is cleared after enqueue.
/// A leftover marker after a successful primary-turn finish is dropped.
fn apply_canceled_turn_resume_on_load(agent: &mut AgentView, resume_enabled: bool) {
    use xai_grok_shell::session::canceled_turn_resume::{
        auto_resume_toast, clear_canceled_turn_resume, load_canceled_turn_resume,
        should_auto_resume_on_restart,
    };
    let Some(sid) = agent.session.session_id.as_ref().map(|s| s.0.to_string()) else {
        return;
    };
    let cwd = agent.session.cwd.to_string_lossy().into_owned();
    let Ok(Some(marker)) = load_canceled_turn_resume(&cwd, &sid) else {
        return;
    };
    if primary_user_turn_finished_successfully(&agent.scrollback) {
        let _ = clear_canceled_turn_resume(&cwd, &sid);
        return;
    }
    let chat_blob = xai_grok_shell::session::prompt_wal::chat_history_path(&cwd, &sid)
        .and_then(|p| std::fs::read_to_string(p).ok());
    if xai_grok_shell::session::prompt_wal::operator_text_already_recorded(
        &marker.prompt_text,
        &[],
        &[],
        chat_blob.as_deref(),
    ) {
        // Compact may have removed UserPrompt from live scrollback while
        // chat history still has the finished Human turn. Do not enqueue
        // that text as a queued Prompt.
        let _ = clear_canceled_turn_resume(&cwd, &sid);
        return;
    }
    if !resume_enabled {
        return;
    }
    if !should_auto_resume_on_restart(true, Some(&marker)) {
        return;
    }
    let text = marker.prompt_text;
    if text.trim().is_empty() {
        return;
    }
    agent.show_toast(auto_resume_toast());
    agent.session.enqueue_prompt_front(text);
    let _ = clear_canceled_turn_resume(&cwd, &sid);
}

pub(in crate::app::dispatch) fn handle_session_load_failed(
    app: &mut AppView,
    agent_id: AgentId,
    session_id: acp::SessionId,
    error: String,
) -> Vec<Effect> {
    tracing::error!(agent = ?agent_id, session = ?session_id, error = %error, "Session load failed");
    if let Some(agent) = app.agents.get_mut(&agent_id) {
        if defer_to_open_reload_window(agent, agent_id, "SessionLoadFailed") {
            return vec![];
        }
        if error.contains("timed out after") && error.contains("may still finish in the background")
        {
            agent.scrollback.push_block(RenderBlock::system(format!(
                "Couldn't load session: {error}"
            )));
            return vec![];
        }
        agent.pending_extensions_fetch = false;
        agent.session.prompt_history_loading = false;
        agent.session.finish_command();
        agent.mark_turn_finished(TurnEnd::Aborted);
        agent.scrollback.end_batch();
        agent.session.loading_replay = false;
        agent.pending_first_prompt = None;
        agent.pending_fork_banner = None;
        agent.unbind_session_id();
        agent.load_failed = true;
        restore_prompts_held_during_load(agent);
        agent
            .scrollback
            .push_block(RenderBlock::session_event(SessionEvent::TurnFailed {
                error: format!("Couldn't load session: {error}"),
                elapsed: None,
            }));
    }
    vec![]
}
/// A single row held during the load returns whole when the composer is empty, as a queue edit would.
/// Otherwise the draft stays, and the held rows are listed as not sent, since their image numbers would clash.
fn restore_prompts_held_during_load(agent: &mut AgentView) {
    if let crate::app::agent_view::PromptMode::EditingQueued {
        id,
        server_id: None,
        ..
    } = agent.prompt_mode
    {
        if agent.prompt.text().trim().is_empty() {
            agent.exit_editing_mode();
        } else {
            agent.save_local_queued_edit(id);
        }
    }
    let held: Vec<_> = agent.session.pending_prompts.drain(..).collect();
    if held.is_empty() {
        return;
    }
    if agent.prompt.text().is_empty()
        && let [row] = held.as_slice()
    {
        agent
            .prompt
            .restore(crate::views::prompt_widget::StashedPrompt::from_submission(
                row.text.clone(),
                row.images.clone(),
                row.chip_elements.clone(),
            ));
        agent.prompt_input_mode = if row.kind == QueueEntryKind::BashCommand {
            PromptInputMode::Bash
        } else {
            PromptInputMode::Normal
        };
        return;
    }
    let mut dropped_images = 0;
    let lines: Vec<String> = held
        .into_iter()
        .map(|mut row| {
            dropped_images += row.images.len();
            crate::prompt_images::drain_and_cleanup(
                crate::prompt_images::SessionPathPolicy::Preserve,
                &mut row.images,
            );
            match row.kind {
                QueueEntryKind::BashCommand => format!("!{}", row.text),
                _ => row.text,
            }
        })
        .collect();
    let images = match dropped_images {
        0 => String::new(),
        1 => " (1 image dropped)".to_owned(),
        n => format!(" ({n} images dropped)"),
    };
    agent.scrollback.push_block(RenderBlock::system(format!(
        "Not sent, since the session didn't open{images}:\n{}",
        lines.join("\n")
    )));
}
pub(in crate::app::dispatch) fn handle_session_search_debounce_expired(
    app: &mut AppView,
    request: PickerRequest,
    query: String,
) -> Vec<Effect> {
    let chat_mode = app.chat_mode;
    let welcome_view_live = matches!(app.active_view, crate::app::app_view::ActiveView::Welcome);
    let seq_kind = if chat_mode {
        PickerSeqKind::List
    } else {
        PickerSeqKind::DeepSearch
    };
    let Some(target) = accept_picker_result(app, request, seq_kind, "debounce expiry") else {
        return vec![];
    };
    let headless_policy = target.source_filter.headless_policy();
    if !chat_mode && request.host == SessionPickerHost::Welcome && !welcome_view_live {
        tracing::debug!(
            host = ?request.host,
            generation = request.generation,
            seq = request.seq,
            "debounce expiry for hidden welcome picker dropped"
        );
        return vec![];
    }
    if chat_mode {
        vec![Effect::FetchSessionList {
            host: request.host,
            cwd_override: None,
            generation: request.generation,
            query: (!query.is_empty()).then_some(query),
            seq: request.seq,
            kind_filter: super::foreign::welcome_history_kind_filter(app),
            headless_policy,
        }]
    } else {
        vec![Effect::DeepSearchSessions {
            host: request.host,
            generation: request.generation,
            query,
            seq: request.seq,
            headless_policy,
        }]
    }
}
pub(in crate::app::dispatch) fn handle_card_detail_loaded(
    app: &mut AppView,
    request: PickerRequest,
    source: String,
    session_id: String,
    detail: crate::app::app_view::CardDetail,
) -> Vec<Effect> {
    if crate::app::foreign_sessions::is_foreign_picker_source(&source) {
        return vec![];
    }
    let Some(target) = accept_picker_result(app, request, PickerSeqKind::Detail, "card detail")
    else {
        return vec![];
    };
    if let Some(entry) = target.entries.as_mut().and_then(|sessions| {
        sessions.iter_mut().find(|entry| {
            entry.source == source
                && entry.id == session_id
                && !crate::app::foreign_sessions::is_foreign_picker_source(&entry.source)
        })
    }) {
        entry.card_detail = Some(detail);
    }
    vec![]
}
pub(in crate::app::dispatch) fn handle_session_restored(
    app: &mut AppView,
    agent_id: AgentId,
    local_session_id: String,
) -> Vec<Effect> {
    #[cfg(feature = "local-workspace")]
    let bypass_chat_refusal = app.welcome_history_load_as_build;
    #[cfg(not(feature = "local-workspace"))]
    let bypass_chat_refusal = false;
    if !bypass_chat_refusal
        && crate::app::session_startup::chat_mode_refuses_local_build_load(
            app.chat_mode,
            false,
            &local_session_id,
            &app.cwd,
        )
    {
        #[cfg(feature = "local-workspace")]
        {
            app.welcome_history_load_as_build = false;
        }
        refuse_chat_mode_build_agent(app, agent_id);
        return vec![];
    }
    let identity_rebind = super::super::dashboard::WorkspaceIdentityRebind::capture(app);
    let sid = clear_stale_session_id(app, &local_session_id);
    let conversation_entry = session_opens_as_chat(app, false);
    if let Some(agent) = app.agents.get_mut(&agent_id) {
        supersede_open_reload_window(agent, agent_id, "SessionRestored");
        agent.bind_session_id(sid);
        agent.chat_kind = app.chat_mode;
        agent.conversation_entry = conversation_entry;
        #[cfg(feature = "local-workspace")]
        {
            let history_build = app.welcome_history_load_as_build;
            let local_intent = match &app.welcome_session_local_workspace {
                Some(Some(_)) => true,
                Some(None) => false,
                None => crate::app::session_startup::active_local_workspace()
                    .ok()
                    .flatten()
                    .is_some(),
            };
            let (mode, cli_locked) =
                crate::views::welcome::workspace_mode::indicator_for_opening_session(
                    false,
                    history_build,
                    app.local_workspace_startup_locked,
                    local_intent,
                );
            agent.workspace_mode = mode;
            agent.workspace_mode_cli_locked = cli_locked;
        }
        agent.apply_credit_balance(app.credit_balance.clone(), app.auto_topup.clone());
        agent.scrollback.push_block(RenderBlock::system(format!(
            "Session restored. Loading {local_session_id}..."
        )));
    }
    identity_rebind.apply(app);
    let cwd = app.cwd.clone();
    vec![Effect::LoadSession {
        agent_id,
        session_id: local_session_id,
        session_cwd: Some(cwd),
        // Never a conversation entry (effects OR SessionFlags.chat_mode).
        chat_kind: false,
    }]
}
pub(in crate::app::dispatch) fn handle_session_restore_failed(
    app: &mut AppView,
    agent_id: AgentId,
    error: String,
) -> Vec<Effect> {
    tracing::error!(agent = ?agent_id, error = %error, "Session restore failed");
    #[cfg(feature = "local-workspace")]
    {
        app.welcome_history_load_as_build = false;
    }
    if let Some(agent) = app.agents.get_mut(&agent_id) {
        if defer_to_open_reload_window(agent, agent_id, "SessionRestoreFailed") {
            return vec![];
        }
        agent.pending_extensions_fetch = false;
        agent.session.loading_replay = false;
        agent.session.prompt_history_loading = false;
        agent
            .scrollback
            .push_block(RenderBlock::session_event(SessionEvent::TurnFailed {
                error: format!("Couldn't restore session: {error}"),
                elapsed: None,
            }));
    }
    vec![]
}
pub(in crate::app::dispatch) fn handle_deep_search_results(
    app: &mut AppView,
    request: PickerRequest,
    results: Vec<xai_grok_shell::extensions::session_search::SearchSessionHit>,
) -> Vec<Effect> {
    let Some(target) = accept_picker_result(
        app,
        request,
        PickerSeqKind::DeepSearch,
        "deep search results",
    ) else {
        return vec![];
    };
    if target.source_filter.is_content_search_disabled() {
        tracing::debug!(
            host = ?request.host,
            generation = request.generation,
            seq = request.seq,
            "deep search results suppressed by the source filter"
        );
        return vec![];
    }
    *target.content_results = Some(results);
    *target.content_loading = false;
    vec![]
}
pub(in crate::app::dispatch) fn dispatch_show_session_picker(app: &mut AppView) -> Vec<Effect> {
    with_active_agent(app, |agent| {
        agent.active_modal = Some(crate::views::modal::session_picker_modal(None));
    });
    dispatch_fetch_session_list(app)
}
/// The picker (modal `/resume` or welcome screen) was dismissed without a pick.
/// A modal's fields (and generation) die with it, so its in-flight fetches are dropped by host liveness.
/// The welcome fields survive the close, so their in-flight fetches must be invalidated here.
pub(in crate::app::dispatch) fn dispatch_session_picker_closed(app: &mut AppView) -> Vec<Effect> {
    invalidate_picker_fetch_on_dismiss(app);
    vec![]
}
/// Fetch invalidation shared by every picker-dismissal path.
/// The welcome generation and shared list seq jointly orphan requests from the old host, incarnation, or Headless policy.
/// Welcome also drops the loading flag because the view survives dismissal.
fn invalidate_picker_fetch_on_dismiss(app: &mut AppView) {
    invalidate_foreign_picker(app);
    app.session_picker_generation = app.alloc_picker_generation();
    next_picker_list_generation(app);
    let is_welcome_dismissal = matches!(app.active_view, crate::app::app_view::ActiveView::Welcome);
    if is_welcome_dismissal {
        app.session_picker_loading = false;
    }
    app.session_picker_deep_search_seq += 1;
    app.session_picker_content_loading = false;
}
pub(in crate::app::dispatch) fn dispatch_pick_content_session_in_worktree(
    app: &mut AppView,
    session_id: String,
    _: String,
) -> Vec<Effect> {
    if session_picker_external_filter_active(app) {
        return vec![];
    }
    if session_picker_entry_is_conversation(app, &session_id) {
        app.show_toast("Chat conversations can't be resumed in a worktree");
        return vec![];
    }
    app.session_picker_entries = None;
    app.session_picker_loading = false;
    app.session_picker_state.reset();
    app.session_picker_content_results = None;
    app.session_picker_content_loading = false;
    if let Some(agent) = get_active_agent_mut(app) {
        agent.active_modal = None;
    }
    invalidate_picker_fetch_on_dismiss(app);
    dispatch_new_worktree_session(app, Some(session_id), None, None, None, None, None)
}
