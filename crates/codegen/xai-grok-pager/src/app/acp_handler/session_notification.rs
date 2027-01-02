use super::goal_role_stop::{
    keep_l1_goal_role_as_l2, stop_goal_role_row_if_goal_already_complete,
    stop_live_goal_role_nested_rows,
};
use super::*;
use xai_grok_shell::extensions::notification::HookAnnotationKind;
use xai_grok_shell::sampling::error::format_rate_limited_user_message;
/// The one scrollback line a failed run gets; success gets none and a deny is already annotated by the shell.
/// "ignored" is literal (fail-open); a config-tier source has no name worth showing, so its line names only the event.
pub(super) fn failed_hook_line(
    event_name: &str,
    run: &xai_grok_shell::extensions::notification::HookRunEntryDto,
) -> Option<String> {
    use xai_grok_hooks::config::HookDisplayName;
    use xai_grok_shell::extensions::notification::HookRunStatusDto;
    let HookRunStatusDto::Failed {
        error,
        blocked: false,
        ..
    } = &run.status
    else {
        return None;
    };
    let subject = match xai_grok_hooks::config::hook_display_label(&run.name) {
        HookDisplayName::Named(name) => format!("{event_name} hook ({name})"),
        HookDisplayName::Tier(_) => format!("{event_name} hook"),
    };
    let error = error.lines().next().unwrap_or("").trim();
    Some(if error.is_empty() {
        format!("{subject} failed, ignored")
    } else {
        format!("{subject} failed, ignored: {error}")
    })
}

/// Nested child RetryState that must recoveredBearer while the parent talks.
/// Retrying `auth_transient` SelfHealing copy has no `reason=no auth context`
/// yet; that is the live 8-minute orange banner.
fn nested_child_inherit_miss_message(
    retry: &xai_grok_shell::extensions::notification::RetryState,
) -> Option<&str> {
    use xai_grok_shell::extensions::notification::{RetryState, is_nested_missing_auth_context};
    fn inherit_miss_text(text: &str) -> bool {
        is_nested_missing_auth_context(text)
            || text
                .to_ascii_lowercase()
                .contains("authentication is temporarily unavailable")
    }
    match retry {
        RetryState::Failed {
            message,
            error_type,
        } => {
            if inherit_miss_text(message)
                || matches!(
                    error_type.as_str(),
                    "auth_transient" | "auth" | "nested_auth"
                )
            {
                Some(message.as_str())
            } else {
                None
            }
        }
        RetryState::Exhausted { reason, .. } => {
            inherit_miss_text(reason).then_some(reason.as_str())
        }
        RetryState::Retrying {
            reason, error_type, ..
        } => {
            if inherit_miss_text(reason) || error_type.as_deref() == Some("auth_transient") {
                Some(reason.as_str())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Strip AuthTransient from nested Retrying so the overlay title is not
/// "Authentication temporarily unavailable". Tag Failed inherit miss
/// `nested_auth` so apply_retry_state does not paint /login.
fn rewrite_nested_child_retry_paint(
    retry: &mut xai_grok_shell::extensions::notification::RetryState,
) {
    use xai_grok_shell::extensions::notification::RetryState;
    match retry {
        RetryState::Retrying { error_type, .. } => {
            *error_type = None;
        }
        RetryState::Failed { error_type, .. }
            if matches!(
                error_type.as_str(),
                "auth_transient" | "auth" | "nested_auth"
            ) =>
        {
            error_type.clear();
            error_type.push_str("nested_auth");
        }
        _ => {}
    }
}

/// Nested overlay HTTP 500 mid-edit stays Retrying through attempt 3.
/// Production stop is Exhausted then Failed; that must not write a failed-request row.
fn rewrite_nested_child_http_500_retry(
    retry: &mut xai_grok_shell::extensions::notification::RetryState,
) {
    use xai_grok_shell::extensions::notification::RetryState;
    const MAX_RETRIES: u32 = 3;
    let next = match retry {
        RetryState::Failed {
            message,
            error_type,
        } if crate::app::error_display::parse_http_status(message) == Some(500) => {
            RetryState::Retrying {
                attempt: 1,
                max_retries: MAX_RETRIES,
                reason: message.clone(),
                error_type: (!error_type.is_empty()).then(|| error_type.clone()),
            }
        }
        RetryState::Exhausted {
            attempts, reason, ..
        } if crate::app::error_display::parse_http_status(reason) == Some(500) => {
            RetryState::Retrying {
                attempt: (*attempts).clamp(1, MAX_RETRIES),
                max_retries: MAX_RETRIES,
                reason: reason.clone(),
                error_type: Some("api".to_string()),
            }
        }
        _ => return,
    };
    *retry = next;
}

/// Stamp the nested child view with a real used/window pair. A 0/0 host
/// reading is not copied onto the overlay. The L1 sampling window is not
/// copied onto the nested session.
fn stamp_nested_child_context(agent: &mut AgentView, child_session_id: &str) {
    let stamp = agent
        .subagent_sessions
        .get(child_session_id)
        .and_then(|info| {
            match (
                info.attempt.tokens_used.filter(|&count| count > 0),
                info.attempt
                    .context_window_tokens
                    .filter(|&count| count > 0),
            ) {
                (Some(used), Some(window)) => Some((used, window)),
                _ => None,
            }
        });
    let Some(child_view) = agent.subagent_views.get_mut(child_session_id) else {
        return;
    };
    if let Some((used, window)) = stamp {
        child_view.context_state = Some(xai_grok_shell::session::ContextInfo::from_notification(
            used, window,
        ));
        child_view.session_sampling_window = Some(window);
        child_view.session.models.override_context_window(window);
        return;
    }
    if child_view
        .context_state
        .as_ref()
        .is_some_and(|ctx| ctx.used == 0)
    {
        child_view.context_state = None;
    }
}

fn stop_hook_runs(
    runs: &[xai_grok_shell::extensions::notification::HookRunEntryDto],
) -> Vec<crate::scrollback::blocks::tool::HookRunEntry> {
    use xai_grok_shell::extensions::notification::HookRunStatusDto;
    runs.iter()
        .map(|run| {
            let status = match &run.status {
                HookRunStatusDto::Success { elapsed_ms } => {
                    crate::scrollback::blocks::tool::HookRunStatus::Success {
                        elapsed: std::time::Duration::from_millis(*elapsed_ms),
                    }
                }
                HookRunStatusDto::Skipped => {
                    crate::scrollback::blocks::tool::HookRunStatus::Skipped
                }
                HookRunStatusDto::Failed {
                    error,
                    elapsed_ms,
                    blocked: true,
                } => crate::scrollback::blocks::tool::HookRunStatus::Blocked {
                    detail: error.clone(),
                    elapsed: std::time::Duration::from_millis(*elapsed_ms),
                },
                HookRunStatusDto::Failed {
                    error,
                    elapsed_ms,
                    blocked: false,
                } => crate::scrollback::blocks::tool::HookRunStatus::Failed {
                    error: error.clone(),
                    elapsed: std::time::Duration::from_millis(*elapsed_ms),
                },
            };
            crate::scrollback::blocks::tool::HookRunEntry {
                name: run.name.clone(),
                status,
                output: run.output.clone(),
            }
        })
        .collect()
}
/// A batch stamped with another turn's prompt id: a late `stop_cancelled` / `stop_failure` report can land after the next
/// queued prompt started and must not touch its phase. Unstamped batches always belong to the running turn.
fn is_foreign_hook_batch(agent: &AgentView, batch_prompt_id: Option<&str>) -> bool {
    matches!(
        (batch_prompt_id, agent.session.current_prompt_id.as_deref()),
        (Some(batch), Some(current)) if batch != current
    )
}
pub(super) fn refresh_context_used(view: &mut AgentView, used: u64) {
    // Do not copy `context_state.total` into `session_sampling_window`.
    // Token refresh totals come from the model-card catalog. Copying that
    // 500k into the session field makes the chip treat windows as equal
    // and paint unlabeled `201K / 500K`. Session sampling is set only by
    // GetSessionInfo (`apply_full_context_info`) or AutoCompactStarted.
    let total = view.session.models.get_context_window().unwrap_or(0);
    view.apply_context_used(used, total);
}
/// Context-bar refresh carried by a compaction lifecycle update, if any.
/// `AutoCompactStarted` carries the count the trigger fired on, and the banner percentage derives from it.
/// Without this refresh the bar shows the stale pre-turn number right next to the "N% full" banner.
pub(super) fn compaction_context_refresh(update: &XaiSessionUpdate) -> Option<u64> {
    match update {
        XaiSessionUpdate::AutoCompactStarted { tokens_used, .. } => Some(*tokens_used),
        XaiSessionUpdate::AutoCompactCompleted { tokens_after, .. } => Some(*tokens_after),
        _ => None,
    }
}
/// Refresh the bar and record `used` as the confirmed count for a pending compaction message; call only from the `meta.totalTokens` path.
pub(super) fn confirm_context_used(view: &mut AgentView, used: u64) {
    if let Some(ceiling) = view.session.tracker.compact_occupancy_ceiling()
        && used > ceiling
    {
        // Compact already dropped occupancy. A later ACP chunk that still
        // carries the pre-compact estimate must not paint 474K / 500K after
        // the transcript said 509.4k → 422.1k.
        return;
    }
    refresh_context_used(view, used);
    view.session.note_context_used(used);
}
/// Replay gate shared by the ACP and xAI session-update paths. Returns `true` when the update must be dropped.
/// Replay is only expected while a `session/load` is in flight for this agent (fresh-view load or reconnect reload window).
/// Applying a misrouted replay would append duplicated history below the live transcript.
pub(crate) fn drop_unexpected_replay(
    agent: &mut AgentView,
    meta: &NotificationMeta,
    session_id: &str,
    source: &'static str,
) -> bool {
    if !meta.is_replay {
        agent.late_replay_until = None;
        return false;
    }
    if agent.accepts_replayed_update() {
        agent.mark_reload_replay_seen();
        return false;
    }
    if agent.unexpected_replay_drops == 0 {
        tracing::warn!(
            session_id,
            source,
            event_id = meta.event_id.as_deref(),
            "Dropping unexpected replay update (no session load in flight); further drops logged at debug"
        );
    } else {
        tracing::debug!(
            session_id,
            source,
            event_id = meta.event_id.as_deref(),
            "Dropping unexpected replay update"
        );
    }
    agent.unexpected_replay_drops = agent.unexpected_replay_drops.saturating_add(1);
    true
}
/// Advance the reconnect cursor to an applied update's eventId.
/// Called from every applied arm (Plan, bg-stdout, tracker); dropped updates (dedup, promptId gate, unexpected replay) deliberately don't move it.
/// Forward-only via [`AgentView::advance_last_seen_event_id`].
pub(super) fn advance_reconnect_cursor(agent: &mut AgentView, meta: &mut NotificationMeta) {
    if let Some(id) = meta.event_id.take() {
        agent.advance_last_seen_event_id(id, meta.event_seq);
    }
}
/// A string field off a turn-terminal notification envelope's `_meta` (the cancel-qualifier keys; absent on older shells).
fn terminal_meta_str<'a>(meta: Option<&'a serde_json::Value>, key: &str) -> Option<&'a str> {
    meta.and_then(|v| v.get(key)).and_then(|v| v.as_str())
}
/// Decode the HTML entities that appear in generated session summaries.
fn decode_html_entities(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('&') {
        return std::borrow::Cow::Borrowed(s);
    }
    let mut out = s.to_string();
    out = out.replace("&amp;", "&");
    out = out.replace("&lt;", "<");
    out = out.replace("&gt;", ">");
    out = out.replace("&quot;", "\"");
    out = out.replace("&#39;", "'");
    out = out.replace("&#x27;", "'");
    out = out.replace("&apos;", "'");
    std::borrow::Cow::Owned(out)
}
/// Display-only end marker for a replayed `TurnCompleted`.
/// Reads cancel metadata once; chatty rate-limited wakes still paint `TurnFailed`.
fn synthesize_replay_turn_marker(
    agent: &mut AgentView,
    prompt_id: &str,
    stop_reason: &str,
    agent_result: Option<&str>,
    error_kind: Option<crate::app::error_display::WireErrorType>,
    elapsed_ms: Option<u64>,
    meta: Option<&serde_json::Value>,
) -> Option<crate::scrollback::blocks::SessionEvent> {
    use crate::app::turn_completion::{
        CANCEL_TRIGGER_KEY, CANCELLATION_CATEGORY_KEY, TerminalMarkerInput, TurnStopReason,
        terminal_marker,
    };
    let stop = TurnStopReason::from(stop_reason);
    let is_wake = is_wake_prompt(prompt_id);
    let visible = agent.replayed_visible_prompts.contains(prompt_id);
    let chatty_rate_limit = is_wake && stop == TurnStopReason::RateLimit && visible;
    if is_wake && (matches!(stop, TurnStopReason::Error) || chatty_rate_limit) {
        if stop == TurnStopReason::Error {
            super::prompt_origin::log_failed_wake(prompt_id, agent_result, "replay");
        }
        agent.failed_wake_marker_for = Some(prompt_id.to_string());
    }
    let suppress = super::prompt_origin::suppress_replay_marker_for_origin(
        agent.replayed_bash_prompts.contains(prompt_id),
        visible,
        prompt_id,
        stop,
    );
    let banner = crate::app::dispatch::scrollback_has_recent_error_banner(&agent.scrollback);
    let cancel_trigger = terminal_meta_str(meta, CANCEL_TRIGGER_KEY);
    let cancellation_category = terminal_meta_str(meta, CANCELLATION_CATEGORY_KEY);
    let paint_rate_limit_failure = chatty_rate_limit && !suppress && !banner;
    let marker = if suppress {
        None
    } else {
        terminal_marker(TerminalMarkerInput {
            stop,
            elapsed_ms,
            agent_result,
            send_now_cancel: cancel_trigger == Some("send_now"),
            cancel_trigger,
            cancellation_category,
            error_kind,
            error_banner_present: banner,
        })
    };
    marker.or_else(|| {
        paint_rate_limit_failure.then(|| {
            super::prompt_origin::rate_limited_wake_failure_event(
                agent_result,
                elapsed_ms.map(std::time::Duration::from_millis),
            )
        })
    })
}
/// Handle `x.ai/session_notification` and replay-path `x.ai/session/update`.
/// Routes by `session_id` so events for an inactive agent still mutate that agent's state.
/// The redraw decision is gated on whether the matched agent is the currently visible one.
pub(super) fn handle_session_notification(notif: &acp::ExtNotification, app: &mut AppView) -> bool {
    handle_session_notification_with_origin(notif, app, LifecycleOrigin::Stream)
}
pub(super) fn handle_session_notification_with_origin(
    notif: &acp::ExtNotification,
    app: &mut AppView,
    origin: LifecycleOrigin,
) -> bool {
    let Ok(session_notif) = serde_json::from_str::<SessionNotification>(notif.params.get()) else {
        tracing::warn!("Failed to parse {}", notif.method.as_ref());
        return false;
    };
    match &session_notif.update {
        XaiSessionUpdate::TaskBackgrounded { .. } => {
            return handle_task_backgrounded(notif, app);
        }
        XaiSessionUpdate::TaskCompleted { .. } => {
            return handle_task_completed(notif, app);
        }
        XaiSessionUpdate::ScheduledTaskCreated { .. } => {
            return handle_scheduled_task_created(notif, app);
        }
        XaiSessionUpdate::ScheduledTaskDeleted { .. } => {
            return handle_scheduled_task_deleted(notif, app);
        }
        _ => {}
    }
    let is_api_key_auth = app.is_api_key_auth;
    let matched = match find_session_match(app, &session_notif.session_id) {
        Some(m) => m,
        None => {
            // Overlay hydrate can lag `subagent_views`. `find_bound_session_match`
            // keys only that map. Nested RetryState still lives on
            // `subagent_sessions`. Dropping it left Waiting for the model with
            // no recoveredBearer POST. Do not change find_bound_session_match:
            // ACP SessionNotification Child panics if the view is missing.
            let child_key = session_notif.session_id.0.as_ref();
            match app.agents.iter().find_map(|(id, agent)| {
                agent
                    .subagent_sessions
                    .contains_key(child_key)
                    .then_some(*id)
            }) {
                Some(id) => SessionMatch::Child(id),
                None => {
                    tracing::debug!(
                        session_id = session_notif.session_id.0.as_ref(),
                        method = notif.method.as_ref(),
                        "load-race: x.ai/session_notification DROPPED — no agent matches session_id"
                    );
                    return false;
                }
            }
        }
    };
    let parent_id = matched.agent_id();
    let is_active = is_matched_agent_active(app, parent_id);
    if matches!(matched, SessionMatch::Child(_)) {
        let child_sid = session_notif.session_id.0.as_ref().to_string();
        let (changed, extra) = {
            let agent = app
                .agents
                .get_mut(&parent_id)
                .expect("find_session_match returned an existing AgentId");
            let changed = handle_child_session_notification(
                session_notif.update,
                &child_sid,
                agent,
                is_api_key_auth,
                session_notif.meta.as_ref(),
            );
            (changed, std::mem::take(&mut agent.pending_effects))
        };
        let queued_kill = !extra.is_empty();
        app.pending_effects.extend(extra);
        return (changed && is_active) || queued_kill;
    }
    let agent = app
        .agents
        .get_mut(&parent_id)
        .expect("find_session_match returned an existing AgentId");
    if matches!(matched, SessionMatch::Child(_)) {
        let child_sid: &str = session_notif.session_id.0.as_ref();
        let changed = handle_child_session_notification(
            session_notif.update,
            child_sid,
            agent,
            is_api_key_auth,
            session_notif.meta.as_ref(),
        );
        return changed && is_active;
    }
    let meta = NotificationMeta::from_json(session_notif.meta.as_ref().and_then(|v| v.as_object()));
    if drop_unexpected_replay(
        agent,
        &meta,
        session_notif.session_id.0.as_ref(),
        "x.ai/session/update",
    ) {
        return false;
    }
    let is_workflow_update = matches!(
        &session_notif.update,
        XaiSessionUpdate::WorkflowUpdated { .. }
    );
    let mut committed_subagent_lifecycle = None;
    let is_subagent_lifecycle =
        if let Some(lifecycle) = classify_subagent_lifecycle(&session_notif.update, origin) {
            let Some(action) = prepare_tui_subagent_lifecycle(
                agent,
                &lifecycle,
                meta.is_replay,
                meta.event_seq,
                &session_notif,
                std::time::Instant::now(),
            ) else {
                return false;
            };
            let should_render = action.should_render();
            committed_subagent_lifecycle = action.commit(agent, std::time::Instant::now());
            if !should_render {
                return false;
            }
            should_render
        } else {
            false
        };
    if !is_workflow_update
        && !is_subagent_lifecycle
        && !meta.is_replay
        && meta.event_seq.is_some_and(|seq| {
            agent
                .last_applied_xai_event_seq
                .is_some_and(|last| seq <= last)
        })
    {
        tracing::debug!(
            session_id = session_notif.session_id.0.as_ref(),
            event_seq = meta.event_seq,
            last_applied = agent.last_applied_xai_event_seq,
            "x.ai/session update DROPPED by dedup highwater (event_seq <= last_applied)"
        );
        return false;
    }
    let mut plugins_changed_needs_skills_refetch = false;
    let mut status_snapshot_applied = false;
    let mut terminal_outcome: Option<super::super::turn_completion::TerminalApply> = None;
    let mut queue_wake_turn_complete = false;
    let mut pending_finish_for_spawn = None;
    let mut ask_sibling_authorize = false;
    let root_session_id: &str = session_notif.session_id.0.as_ref();
    let changed = match session_notif.update {
        ref update @ (XaiSessionUpdate::AutoCompactStarted { .. }
        | XaiSessionUpdate::AutoCompactCompleted { .. }
        | XaiSessionUpdate::AutoCompactFailed { .. }
        | XaiSessionUpdate::AutoCompactCancelled { .. }
        | XaiSessionUpdate::AutoCompactSkippedTinySavings
        | XaiSessionUpdate::ImageDropped { .. }
        | XaiSessionUpdate::MemoryFlushCompleted { .. }
        | XaiSessionUpdate::MemoryCaptureActivity { .. }
        | XaiSessionUpdate::MemoryDreamCompleted { .. }
        | XaiSessionUpdate::MemorySessionSaved { .. }) => {
            // Auto-compact refreshes the context bar. It must not wipe the
            // painted todo board. A later Plan / todo_write still replaces it.
            apply_compaction_or_retry_update(agent, update, is_api_key_auth)
        }
        XaiSessionUpdate::RetryState(retry) => {
            apply_sampling_identity_from_retry(&retry, &mut agent.sampling_identity);
            let nested_implementers_running = agent
                .subagent_sessions
                .values()
                .any(|info| info.is_running());
            apply_retry_state_with_nested(
                &retry,
                &mut agent.session,
                &mut agent.scrollback,
                is_api_key_auth,
                nested_implementers_running,
            );
            let nested_missing_auth = match &retry {
                xai_grok_shell::extensions::notification::RetryState::Failed {
                    message, ..
                } => xai_grok_shell::extensions::notification::is_nested_missing_auth_context(
                    message,
                ),
                xai_grok_shell::extensions::notification::RetryState::Exhausted {
                    reason, ..
                } => {
                    xai_grok_shell::extensions::notification::is_nested_missing_auth_context(reason)
                }
                _ => false,
            };
            if nested_missing_auth {
                agent.nested_resume_prompt_ids.clear();
                let message = match &retry {
                    xai_grok_shell::extensions::notification::RetryState::Failed {
                        message,
                        ..
                    } => message.as_str(),
                    xai_grok_shell::extensions::notification::RetryState::Exhausted {
                        reason,
                        ..
                    } => reason.as_str(),
                    _ => "",
                };
                // Stamp only the L2 whose session_id emitted this 401. Child
                // RetryState is handled in handle_child_session_notification.
                // Stamping every unfinished depth-1 row made AuthComplete
                // resume L2s that never 401'd.
                if let Some(info) = agent.subagent_sessions.get_mut(root_session_id) {
                    let status = info.status.as_deref().or(info.attempt.status.as_deref());
                    if !matches!(status, Some("completed") | Some("cancelled")) {
                        info.attempt.error = Some(std::sync::Arc::from(message));
                    }
                }
            }
            // Idle L1s that already painted ReAuthRequired must keep polling so
            // a later sibling publish still applies. Do not ask on every
            // rate-limit RetryState just because a sibling already published.
            if crate::app::dispatch::scrollback_has_reauth_prompt(&agent.scrollback)
                || agent.reauth_stashed_prompt.is_some()
            {
                ask_sibling_authorize = true;
            }
            true
        }
        XaiSessionUpdate::ImageCompressed {
            ref images,
            ref message,
        } => apply_image_compressed(agent, images, message),
        XaiSessionUpdate::ToolCallDeltaChunk {
            ref name,
            tool_index,
            ..
        } => {
            if meta.is_replay || agent.session.loading_replay || agent.running_wake_turn.is_some() {
                false
            } else {
                let had_activity_before = agent.session.tracker.activity().is_some();
                let changed = agent
                    .session
                    .tracker
                    .note_tool_call_arguments_delta(name.as_deref(), tool_index);
                if !had_activity_before && agent.session.tracker.activity().is_some() {
                    note_first_turn_activity(agent);
                }
                changed
            }
        }
        XaiSessionUpdate::TurnCompleted {
            prompt_id,
            stop_reason,
            agent_result,
            error_kind,
            elapsed_ms,
            ..
        } => {
            let error_kind = crate::app::error_display::wire_error_kind(error_kind.as_deref());
            if agent.session.loading_replay {
                let first = agent.replayed_terminal_prompts.insert(prompt_id.clone());
                if first
                    && !prompt_id.is_empty()
                    && let Some(event) = synthesize_replay_turn_marker(
                        agent,
                        &prompt_id,
                        stop_reason.as_str(),
                        agent_result.as_deref(),
                        error_kind,
                        elapsed_ms,
                        session_notif.meta.as_ref(),
                    )
                {
                    agent.push_end_marker_block(event);
                }
                false
            } else if is_wake_prompt(&prompt_id) {
                if agent
                    .running_wake_turn
                    .as_ref()
                    .is_some_and(|wake| wake.prompt_id == prompt_id)
                {
                    agent.running_wake_turn = None;
                }
                agent.finished_wake_prompts.insert(prompt_id.to_string());
                if agent.session.state.is_busy() {
                    if agent.session.state.command_in_flight().is_some() {
                        agent.session.tracker.snapshot_output_epoch();
                    }
                    let errored = matches!(stop_reason.as_str(), "error" | "rate_limit");
                    if errored && agent.failed_wake_marker_for.as_deref() != Some(&*prompt_id) {
                        agent.failed_wake_marker_for = Some(prompt_id.clone());
                        if stop_reason == "error" {
                            super::prompt_origin::log_failed_wake(
                                &prompt_id,
                                agent_result.as_deref(),
                                "busy",
                            );
                            false
                        } else if crate::app::dispatch::scrollback_has_recent_error_banner(
                            &agent.scrollback,
                        ) {
                            false
                        } else {
                            agent.push_end_marker_block(
                                super::prompt_origin::rate_limited_wake_failure_event(
                                    agent_result.as_deref(),
                                    None,
                                ),
                            );
                            true
                        }
                    } else if agent.session.state.is_turn_running()
                        && matches!(
                            xai_grok_shell::session::PromptOrigin::from_prompt_id(&prompt_id),
                            xai_grok_shell::session::PromptOrigin::SubagentCompleted { .. }
                        )
                    {
                        // The busy guard used to drop this wake, clear the wake
                        // turn, and leave TurnRunning on Responding… or Waiting
                        // for the model… with the reply already on screen.
                        agent.session.finish_turn(&mut agent.scrollback);
                        true
                    } else {
                        false
                    }
                } else {
                    queue_wake_turn_complete = finish_wake_turn(
                        agent,
                        &prompt_id,
                        super::prompt_origin::WakeTerminal {
                            stop_reason: &stop_reason,
                            agent_result: agent_result.as_deref(),
                            cancel_trigger: terminal_meta_str(
                                session_notif.meta.as_ref(),
                                super::super::turn_completion::CANCEL_TRIGGER_KEY,
                            ),
                            cancellation_category: terminal_meta_str(
                                session_notif.meta.as_ref(),
                                super::super::turn_completion::CANCELLATION_CATEGORY_KEY,
                            ),
                        },
                    );
                    true
                }
            } else if is_server_initiated_prompt(&prompt_id)
                && !is_scheduler_fired_prompt(&prompt_id)
            {
                if agent.session.state.is_busy() {
                    if agent.session.state.command_in_flight().is_some() {
                        agent.session.tracker.snapshot_output_epoch();
                    }
                    false
                } else {
                    agent.session.tracker.finish_turn(&mut agent.scrollback);
                    true
                }
            } else {
                terminal_outcome =
                    Some(super::super::turn_completion::finalize_turn_from_terminal(
                        agent,
                        root_session_id,
                        super::super::turn_completion::TerminalSignal {
                            prompt_id: Some(&prompt_id),
                            stop_reason: Some(&stop_reason),
                            agent_result: agent_result.as_deref(),
                            cancel_trigger: terminal_meta_str(
                                session_notif.meta.as_ref(),
                                super::super::turn_completion::CANCEL_TRIGGER_KEY,
                            ),
                            cancellation_category: terminal_meta_str(
                                session_notif.meta.as_ref(),
                                super::super::turn_completion::CANCELLATION_CATEGORY_KEY,
                            ),
                            cancellation_context: session_notif.meta.as_ref().and_then(|m| {
                                m.get(super::super::turn_completion::CANCELLATION_CONTEXT_KEY)
                            }),
                            error_kind,
                        },
                    ));
                false
            }
        }
        XaiSessionUpdate::SubagentSpawned {
            subagent_id,
            attempt_id: _,
            child_session_id,
            subagent_type,
            description,
            persona,
            role,
            model,
            effective_context_source,
            resumed_from,
            capability_mode,
            context_normalized,
            parent_prompt_id,
            parent_session_id,
            workflow_run_id,
            agent_address,
            ..
        } => {
            tracing::info!(
                child_session_id = %child_session_id,
                subagent_type = %subagent_type,
                "Subagent spawned"
            );
            let committed_lifecycle = committed_subagent_lifecycle.take();
            let is_new_attempt = committed_lifecycle
                .as_ref()
                .is_some_and(|action| action.is_new_attempt);
            let is_wake = committed_lifecycle
                .as_ref()
                .is_some_and(|action| action.is_wake);
            let prior_background = (!is_new_attempt)
                .then(|| {
                    agent
                        .subagent_sessions
                        .get(&child_session_id)
                        .map(|info| info.attempt.is_background)
                })
                .flatten();
            let is_background = agent
                .session
                .tracker
                .task_tool_background
                .remove(&subagent_id)
                .or(prior_background)
                .unwrap_or(is_wake);
            let persona_display = persona.clone();
            let role_display = role.clone();
            let model_display = model.clone();
            let retained_terminal_finish = if meta.is_replay
                && committed_lifecycle
                    .as_ref()
                    .is_some_and(|action| action.rebuilt_current_attempt)
            {
                agent
                    .subagent_sessions
                    .get(&child_session_id)
                    .and_then(|info| {
                        info.is_finished().then(|| SessionNotification {
                            session_id: session_notif.session_id.clone(),
                            update: info.attempt.terminal_update(
                                &info.subagent_id,
                                &child_session_id,
                                "cancelled",
                            ),
                            meta: session_notif.meta.clone(),
                        })
                    })
            } else {
                None
            };
            let lifecycle = committed_lifecycle
                .as_ref()
                .map(|action| action.lifecycle.clone())
                .unwrap_or_default();
            let pending_finish = committed_lifecycle
                .as_ref()
                .and_then(|action| action.pending_finish.clone());
            let now = std::time::Instant::now();
            let prior_info = agent.subagent_sessions.remove(&child_session_id);
            let had_prior_info = prior_info.is_some();
            let terminal_entry_id = if is_new_attempt {
                None
            } else {
                prior_info
                    .as_ref()
                    .and_then(|info| info.attempt.terminal_entry_id)
                    .filter(|eid| agent.scrollback.get_by_id(*eid).is_some())
            };
            // Parent already in this registry is nested: that row's depth
            // saturating-add 1. An open L2 overlay whose wire parent is this
            // L1 session still stores L3 depth and that L2 as parent. Overlay
            // closed: spawn_depth_and_parent adopts the unique live L2 so a
            // resumed specialist still stores L3 depth. Zero or two-plus live
            // L2s stay an L1-spawned L2. Match apply_nested_subagent_update.
            let overlay_l2 = agent.active_subagent.as_deref().filter(|sid| {
                agent
                    .session
                    .session_id
                    .as_ref()
                    .is_some_and(|id| id.0.as_ref() == parent_session_id.as_str())
                    && crate::app::subagent::overlay_child_is_l2_coordinator(
                        &agent.subagent_sessions,
                        sid,
                    )
            });
            let (depth, effective_parent) = crate::app::subagent::spawn_depth_and_parent(
                &agent.subagent_sessions,
                parent_session_id.as_str(),
                overlay_l2,
            );
            let (depth, effective_parent) = keep_l1_goal_role_as_l2(
                &description,
                parent_session_id.as_str(),
                agent
                    .subagent_sessions
                    .contains_key(parent_session_id.as_str()),
                depth,
                effective_parent,
            );
            let attempt = crate::app::subagent::SubagentAttemptInfo {
                lifecycle,
                persona: persona.map(Arc::from),
                role: role.map(Arc::from),
                model: model.map(Arc::from),
                context_source: effective_context_source.map(Arc::from),
                resumed_from: resumed_from.map(Arc::from),
                capability_mode: capability_mode.map(Arc::from),
                workflow_run_id: workflow_run_id.clone().map(Arc::from),
                context_normalized,
                parent_prompt_id: parent_prompt_id.map(Arc::from),
                parent_session_id: Some(Arc::from(effective_parent.as_str())),
                depth,
                tokens_past: if is_new_attempt {
                    0
                } else {
                    prior_info
                        .as_ref()
                        .map(|info| info.attempt.tokens_past)
                        .unwrap_or(0)
                },
                started_at: now,
                last_progress_at: now,
                status: None,
                error: None,
                duration_ms: None,
                tool_calls: None,
                turns: None,
                turn_count: None,
                tool_call_count: None,
                tokens_used: None,
                context_window_tokens: None,
                context_usage_pct: None,
                tools_used: Vec::new(),
                error_count: None,
                activity_label: None,
                is_background,
                pending_kill: false,
                kill_requested_at: None,
                scrollback_entry_id: None,
                terminal_entry_id,
            };
            let mut info = SubagentInfo::from_spawn(
                prior_info,
                crate::app::subagent::SubagentChildInfo {
                    subagent_id,
                    child_session_id: child_session_id.clone(),
                    description: description.clone(),
                    subagent_type: subagent_type.clone(),
                },
                attempt,
                is_new_attempt,
            );
            agent.session.tracker.subagent_labels.borrow_mut().record(
                &info.subagent_id,
                crate::app::subagent::subagent_display_label(&info),
                info.child_session_id.clone(),
            );
            if meta.is_replay && agent.session.loading_replay {
                info.transcript.begin_parent_replay();
            }
            agent
                .subagent_sessions
                .insert(child_session_id.clone(), info);
            if !meta.is_replay && !agent.session.loading_replay {
                // Parent-channel spawn. A replay must not mint a second grok-oss ulid.
                crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(
                    &child_session_id,
                    &description,
                );
            }
            if !had_prior_info
                && let Some(ref sid) = agent.session.session_id
                && let Some(info) = agent.subagent_sessions.get_mut(&child_session_id)
            {
                crate::app::subagent::enrich_from_meta(info, &agent.session.cwd, sid.0.as_ref());
            }
            let host_exited = agent
                .subagent_sessions
                .get(&child_session_id)
                .is_some_and(|info| info.finished || info.is_finished());
            let child_state = if host_exited {
                AgentState::Idle
            } else {
                AgentState::TurnRunning
            };
            let (effective_child_cwd, effective_is_worktree) = derive_child_cwd(
                &agent.session.cwd,
                agent.subagent_sessions.get(&child_session_id),
            );
            let labels = &agent.session.tracker.subagent_labels;
            if let Some(child_view) = agent.subagent_views.get_mut(&child_session_id) {
                child_view.session.state = child_state;
                if is_new_attempt {
                    child_view.session.tracker = AcpUpdateTracker::sharing_labels(labels);
                }
            } else {
                let child_session = AgentSession {
                    id: AgentId(0),
                    acp_tx: agent.session.acp_tx.clone(),
                    session_id: Some(acp::SessionId::new(child_session_id.clone())),
                    models: agent.session.models.clone(),
                    state: child_state,
                    tracker: AcpUpdateTracker::sharing_labels(labels),
                    cwd: effective_child_cwd,
                    is_worktree: effective_is_worktree,
                    forked_from: None,
                    pending_prompts: std::collections::VecDeque::new(),
                    next_queue_id: 0,
                    yolo_mode: true,
                    auto_mode: false,
                    prompt_history: Vec::new(),
                    prompt_history_loading: false,
                    loading_replay: false,
                    restore_degree: None,
                    rate_limited: false,
                    model_incompatible: false,
                    credit_limit_blocked: false,
                    free_usage_blocked: false,
                    bg_tasks: std::collections::BTreeMap::new(),
                    bg_tool_call_to_task: std::collections::HashMap::new(),
                    scheduled_tasks: std::collections::HashMap::new(),
                    available_commands: Vec::new(),
                    available_commands_generation: 0,
                    available_tools: None,
                    model_switch_pending: false,
                    hook_block_hold: false,
                    blocked_prompt: None,
                    user_model_preference: None,
                    deferred_model_switch: None,
                    in_flight_prompt: None,
                    compact_held_prompt: None,
                    current_prompt_id: None,
                    last_prompt_id: None,
                    created_via_new: false,
                    session_notes: crate::app::agent::SessionNotes::default(),
                };
                let mut child_scrollback = crate::scrollback::state::ScrollbackState::new();
                child_scrollback.set_appearance(agent.scrollback.appearance().clone());
                let mut child_view = AgentView::new(child_session, child_scrollback);
                child_view.set_input_mode(InputMode::Vim);
                child_view.set_sharing_enabled(agent.sharing_enabled);
                child_view.set_billing_surface_visible(agent.billing_surface_visible);
                child_view.set_usage_command_visible(agent.usage_command_visible);
                child_view.set_has_session_announcements(
                    agent.prompt.slash_controller.has_session_announcements(),
                );
                child_view
                    .prompt
                    .set_screen_mode(agent.prompt.slash_controller.screen_mode());
                child_view.app_chat_mode = agent.app_chat_mode;
                let recap_visible = agent
                    .prompt
                    .slash_controller
                    .registry()
                    .get("recap")
                    .is_some();
                child_view.set_session_recap_available(recap_visible);
                let voice_visible = agent
                    .prompt
                    .slash_controller
                    .registry()
                    .get("voice")
                    .is_some();
                child_view.set_voice_mode_available(voice_visible);
                let restricted = agent
                    .prompt
                    .slash_controller
                    .registry()
                    .restricted_commands();
                child_view.set_restricted_commands(&restricted);
                let spawner_is_nested = agent
                    .subagent_sessions
                    .contains_key(effective_parent.as_str())
                    || depth.is_some_and(|d| d >= 2);
                let parent_sid = acp::SessionId::new(effective_parent.clone());
                // Wire parent session is always the link. Addressability needs
                // `agentAddress` on that spawn; workflow and nested spawners
                // stay unaddressable even when an address is present.
                let link =
                    if workflow_run_id.is_some() || spawner_is_nested || agent_address.is_none() {
                        crate::app::agent_view::ChildLink::unaddressable(parent_sid)
                    } else {
                        crate::app::agent_view::ChildLink::l2_coordinator(parent_sid)
                    };
                agent.insert_subagent_view(child_session_id.clone(), Box::new(child_view), link);
            }
            // Nested parent in the registry, or this row is already depth 2+,
            // is an L3 even when the wire parent string is L1. Do not push an
            // L3 Subagent block onto L1 scrollback.
            let is_l3 = depth.is_some_and(|d| d >= 2)
                || agent
                    .subagent_sessions
                    .contains_key(effective_parent.as_str());
            if is_l3 {
                // L3 specialists stay in the registry for the L2 count. They
                // do not get an L1 scrollback lifecycle row.
                stop_goal_role_row_if_goal_already_complete(
                    agent,
                    &child_session_id,
                    meta.is_replay,
                );
                if !agent.session.loading_replay && !meta.is_replay {
                    agent.persist_nested_occupancy_to_disk();
                }
                return true;
            }
            if workflow_run_id.is_none() {
                let block = crate::scrollback::blocks::SubagentBlock::started(
                    &description,
                    &child_session_id,
                    &subagent_type,
                    persona_display,
                    role_display,
                    model_display,
                    is_background,
                );
                let entry_id = agent.scrollback.push_block(RenderBlock::Subagent(block));
                agent.scrollback.set_last_running(true);
                if let Some(info) = agent.subagent_sessions.get_mut(&child_session_id) {
                    info.attempt.scrollback_entry_id = Some(entry_id);
                    info.attempt.is_background = is_background;
                }
            } else if let Some(info) = agent.subagent_sessions.get_mut(&child_session_id) {
                info.attempt.is_background = is_background;
            }
            pending_finish_for_spawn = retained_terminal_finish
                .or(pending_finish)
                .map(|payload| (payload, LifecycleOrigin::Reconciliation));
            stop_goal_role_row_if_goal_already_complete(agent, &child_session_id, meta.is_replay);
            if !agent.session.loading_replay && !meta.is_replay {
                agent.persist_nested_occupancy_to_disk();
            }
            true
        }
        XaiSessionUpdate::SubagentProgress {
            attempt_id: _,
            child_session_id,
            duration_ms,
            turn_count,
            tool_call_count,
            tokens_used,
            context_window_tokens,
            context_usage_pct,
            tools_used,
            error_count,
            ..
        } => {
            if let Some(info) = agent.subagent_sessions.get_mut(&child_session_id) {
                info.attempt.duration_ms = Some(duration_ms);
                info.attempt.turn_count = Some(turn_count);
                info.attempt.tool_call_count = Some(tool_call_count);
                if tokens_used > 0 {
                    info.attempt.tokens_used = Some(tokens_used);
                } else if info.attempt.tokens_used.is_none_or(|n| n == 0) {
                    info.attempt.tokens_used = None;
                }
                if context_window_tokens > 0 {
                    info.attempt.context_window_tokens = Some(context_window_tokens);
                }
                info.attempt.context_usage_pct = Some(context_usage_pct);
                info.attempt.tools_used = tools_used.into_iter().map(Arc::from).collect();
                info.attempt.error_count = Some(error_count);
                info.attempt.last_progress_at = std::time::Instant::now();
                crate::app::subagent::apply_usage_jsonl_context_fallback(info, &agent.session.cwd);
            }
            if !meta.is_replay && !agent.session.loading_replay {
                crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(
                    &child_session_id,
                    tokens_used,
                );
            }
            stamp_nested_child_context(agent, &child_session_id);
            let activity_label = agent
                .subagent_views
                .get(&child_session_id)
                .and_then(|cv| subagent_activity_label(cv));
            sync_subagent_activity(agent, &child_session_id, activity_label);
            if let Some(effect) = queue_kill_if_nested_write_capped(agent, &child_session_id) {
                agent.pending_effects.push(effect);
            }
            true
        }
        XaiSessionUpdate::SubagentFinished {
            subagent_id,
            attempt_id: _,
            child_session_id,
            status,
            error,
            tool_calls,
            turns,
            duration_ms,
            tokens_used,
            ..
        } => {
            tracing::info!(
                child_session_id = %child_session_id,
                status = %status,
                tool_calls = tool_calls,
                turns = turns,
                duration_ms = duration_ms,
                "Subagent finished"
            );
            let mill_completed = status == "completed";
            let elapsed_dur = std::time::Duration::from_millis(duration_ms);
            let info_ref = agent.subagent_sessions.get(&child_session_id);
            let entry_id = info_ref.and_then(|s| s.attempt.scrollback_entry_id);
            let is_background = info_ref.is_some_and(|s| s.attempt.is_background);
            let description = info_ref.map(|s| s.description.clone()).unwrap_or_default();
            let existing_terminal = info_ref.and_then(|info| info.attempt.terminal_entry_id);
            if let Some(eid) = entry_id {
                agent.scrollback.finish_running(eid);
            }
            sync_subagent_activity(agent, &child_session_id, None);
            if is_background {
                let terminal_entry_id = if let Some(eid) = existing_terminal
                    && let Some(entry) = agent.scrollback.get_by_id_mut(eid)
                {
                    if let RenderBlock::Subagent(ref mut sb) = entry.block {
                        sb.kind = match status.as_str() {
                            "completed" => {
                                crate::scrollback::blocks::SubagentBlockKind::Completed {
                                    elapsed: elapsed_dur,
                                }
                            }
                            "cancelled" => {
                                crate::scrollback::blocks::SubagentBlockKind::Cancelled {
                                    elapsed: elapsed_dur,
                                }
                            }
                            _ => crate::scrollback::blocks::SubagentBlockKind::Failed {
                                elapsed: elapsed_dur,
                                error: error.clone(),
                            },
                        };
                    }
                    entry.invalidate_cache();
                    Some(eid)
                } else {
                    let block = match status.as_str() {
                        "completed" => RenderBlock::Subagent(
                            crate::scrollback::blocks::SubagentBlock::completed(
                                description.as_ref(),
                                child_session_id.as_str(),
                                elapsed_dur,
                            ),
                        ),
                        "cancelled" => RenderBlock::Subagent(
                            crate::scrollback::blocks::SubagentBlock::cancelled(
                                description.as_ref(),
                                child_session_id.as_str(),
                                elapsed_dur,
                            ),
                        ),
                        _ => {
                            RenderBlock::Subagent(crate::scrollback::blocks::SubagentBlock::failed(
                                description.as_ref(),
                                child_session_id.as_str(),
                                elapsed_dur,
                                error.clone(),
                            ))
                        }
                    };
                    Some(agent.scrollback.push_block(block))
                };
                if let Some(info) = agent.subagent_sessions.get_mut(&child_session_id) {
                    info.attempt.terminal_entry_id = terminal_entry_id;
                }
            } else if let Some(eid) = entry_id
                && let Some(entry) = agent.scrollback.get_by_id_mut(eid)
            {
                if let RenderBlock::Subagent(ref mut sb) = entry.block {
                    match status.as_str() {
                        "completed" => {
                            sb.kind = crate::scrollback::blocks::SubagentBlockKind::Completed {
                                elapsed: elapsed_dur,
                            };
                        }
                        "cancelled" => {
                            sb.kind = crate::scrollback::blocks::SubagentBlockKind::Cancelled {
                                elapsed: elapsed_dur,
                            };
                        }
                        _ => {
                            sb.kind = crate::scrollback::blocks::SubagentBlockKind::Failed {
                                elapsed: elapsed_dur,
                                error: error.clone(),
                            };
                        }
                    }
                }
                entry.invalidate_cache();
            }
            if let Some(info) = agent.subagent_sessions.get_mut(&child_session_id) {
                info.finished = true;
                info.status = Some(Arc::from(status.as_str()));
                info.attempt.status = Some(Arc::from(status));
                info.attempt.error = error.map(Arc::from);
                info.attempt.duration_ms = Some(duration_ms);
                info.attempt.tool_calls = Some(tool_calls);
                info.attempt.turns = Some(turns);
                if tokens_used > 0 {
                    info.attempt.tokens_used = Some(tokens_used);
                }
                crate::app::subagent::apply_usage_jsonl_context_fallback(info, &agent.session.cwd);
                info.seal_current_attempt_tokens();
                if !meta.is_replay && !agent.session.loading_replay {
                    crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(
                        &child_session_id,
                        tokens_used,
                    );
                    crate::app::agent_view::l2_token_tracking::on_nested_l2_exit(&child_session_id);
                }
                info.attempt.pending_kill = false;
                info.attempt.kill_requested_at = None;
                info.attempt.last_progress_at = std::time::Instant::now();
                info.transcript.retry_disk_after_finish();
            }
            stamp_nested_child_context(agent, &child_session_id);
            agent.note_finished_nested_wait_ids(&child_session_id, &subagent_id);
            agent.complete_satisfied_task_output_wait_tools();
            agent.drop_satisfied_task_output_waits();
            let resuming = agent.session.loading_replay;
            if !resuming && !meta.is_replay {
                agent.persist_nested_occupancy_to_disk();
            }
            if let Some(child_view) = agent.subagent_views.get_mut(&child_session_id) {
                child_view.session.state = AgentState::Idle;
            }
            // Read the child scrollback before eviction. A finished mill L2
            // never gets PromptResponse. A trailing Next implement prompt is
            // the next parent turn. A failed finish does not auto-run, and
            // this enqueue does not Approve Isolated Preview.
            if mill_completed && !resuming {
                let _ = crate::app::auto_implement::enqueue_nested_l2_next_implement(
                    agent,
                    &child_session_id,
                );
            }
            if !resuming {
                let outcome =
                    crate::app::subagent::evict_finished_child_view(agent, &child_session_id);
                if outcome == crate::app::subagent::EvictOutcome::Retained
                    && let Some(child_view) =
                        agent.child_view_for_live_update_mut(&child_session_id)
                {
                    crate::app::subagent::finalize_finished_child_view(child_view, elapsed_dur);
                }
            }
            // Parent PromptResponse success keeps cancel-resume while children
            // still run (killall mid-child dogfood). When the **last** child
            // finishes and the parent is idle, drop that kept marker so a later
            // idle `/rebuild` / reopen does not re-fire the completed parent
            // prompt.
            if !resuming && agent.session.state.is_idle() && !has_live_background_subagents(agent) {
                if let Some(sid) = agent.session.session_id.as_ref().map(|s| s.0.to_string()) {
                    let cwd = agent.session.cwd.to_string_lossy().into_owned();
                    let _ =
                        xai_grok_shell::session::canceled_turn_resume::clear_canceled_turn_resume(
                            &cwd, &sid,
                        );
                    tracing::info!(
                        session = %sid,
                        "canceled_turn_resume: cleared after last background subagent finished"
                    );
                }
            }
            true
        }
        XaiSessionUpdate::HookAnnotation { message, kind } => {
            if app.appearance.disable_plugins {
                return false;
            }
            tracing::debug!("Hook annotation: {message}");
            let event = match kind {
                HookAnnotationKind::Note => SessionEvent::HookAnnotation { message },
                HookAnnotationKind::ToolOutcome => SessionEvent::HookOutcome { message },
            };
            agent
                .scrollback
                .push_block(RenderBlock::session_event(event));
            true
        }
        XaiSessionUpdate::HookRunStarted {
            event_name,
            tool_name,
            count,
            prompt_id,
        } => {
            if app.appearance.disable_plugins || is_foreign_hook_batch(agent, prompt_id.as_deref())
            {
                return false;
            }
            let batch = crate::acp::tracker::HookBatchId {
                event_name,
                tool_name,
            };
            agent
                .session
                .tracker
                .set_hooks_running(batch, count, meta.agent_timestamp_ms);
            false
        }
        XaiSessionUpdate::HookExecution {
            event_name,
            tool_name,
            runs,
            prompt_id,
        } => {
            let batch = crate::acp::tracker::HookBatchId {
                event_name: event_name.clone(),
                tool_name,
            };
            let mut redraw = !is_foreign_hook_batch(agent, prompt_id.as_deref())
                && agent.session.tracker.clear_hooks_running(&batch);
            if app.appearance.disable_plugins {
                return redraw;
            }
            for line in runs.iter().filter_map(|r| failed_hook_line(&event_name, r)) {
                agent.scrollback.push_block(RenderBlock::session_event(
                    SessionEvent::HookOutcome { message: line },
                ));
                redraw = true;
            }
            // Stash stop runs for the turn marker. Success and skip leave no
            // scrollback line, so they must not force a redraw by themselves.
            if event_name.eq_ignore_ascii_case("stop")
                && !is_foreign_hook_batch(agent, prompt_id.as_deref())
            {
                let pending = agent
                    .pending_stop_hooks
                    .get_or_insert_with(crate::app::agent_view::PendingStopHooks::default);
                pending
                    .groups
                    .push((event_name.clone(), stop_hook_runs(&runs)));
            }
            redraw
        }
        XaiSessionUpdate::HooksChanged {
            hooks,
            project_trusted,
            load_errors,
        } => {
            if let Some(ref mut modal) = agent.extensions_modal {
                use crate::views::extensions_modal::TabDataState;
                modal.seed_hook_groups_once(&hooks);
                modal.hooks_data =
                    TabDataState::Loaded(xai_hooks_plugins_types::HooksListResponse {
                        hooks,
                        project_trusted,
                        load_errors,
                    });
                true
            } else {
                false
            }
        }
        XaiSessionUpdate::PluginsChanged { plugins } => {
            if let Some(ref mut modal) = agent.extensions_modal {
                use crate::views::extensions_modal::TabDataState;
                modal.seed_plugin_groups_once(&plugins);
                modal.plugins_data =
                    TabDataState::Loaded(xai_hooks_plugins_types::PluginsListResponse { plugins });
                if !matches!(modal.skills_data, TabDataState::Loading) {
                    modal.skills_data = TabDataState::Loading;
                    plugins_changed_needs_skills_refetch = true;
                }
                true
            } else {
                false
            }
        }
        XaiSessionUpdate::SessionSummaryGenerated { session_summary } => {
            let title_is_manual = session_notif.meta.as_ref().and_then(|v| {
                v.get(xai_grok_shell::extensions::notification::TITLE_IS_MANUAL_META_KEY)
                    .and_then(|v| v.as_bool())
            });
            match title_is_manual {
                Some(true) => {
                    if let Some(clean) =
                        xai_grok_shell::session::persistence::sanitize_and_cap_title(
                            &session_summary,
                        )
                    {
                        agent.display_name = Some(clean.clone());
                        agent.generated_session_title = Some(clean);
                        agent.title_unpin_committed = false;
                    }
                }
                other => {
                    let pin = if other == Some(false) {
                        agent.title_unpin_committed = true;
                        agent.display_name.take()
                    } else {
                        None
                    };
                    let decoded = decode_html_entities(&session_summary);
                    if let Some(clean) =
                        xai_grok_shell::session::persistence::sanitize_and_cap_title(&decoded)
                    {
                        agent.generated_session_title = Some(clean);
                    } else if other == Some(false)
                        && agent.generated_session_title.as_deref() == pin.as_deref()
                    {
                        agent.generated_session_title = None;
                    }
                }
            }
            true
        }
        XaiSessionUpdate::LastTurnSummary {
            summary,
            prompt_id: _,
        } => {
            agent.set_last_turn_summary(Some(summary));
            true
        }
        XaiSessionUpdate::SessionRecap { summary, auto } => {
            use crate::scrollback::block::RenderBlock;
            use crate::scrollback::blocks::SessionEvent;
            if should_drop_late_auto_recap(auto, meta.is_replay, agent) {
                tracing::debug!("dropping late auto SessionRecap; CLI not idle for recap");
                false
            } else if should_drop_duplicate_auto_recap(auto, meta.is_replay, &agent.scrollback) {
                tracing::debug!(
                    "dropping duplicate live auto SessionRecap; recap already shown since last user turn"
                );
                app.notification_service.focus_tracker.mark_recap_shown();
                false
            } else {
                app.notification_service.focus_tracker.mark_recap_shown();
                let recap_block = RenderBlock::session_event(SessionEvent::Recap { summary, auto });
                apply_recap_block(agent, auto, recap_block);
                true
            }
        }
        XaiSessionUpdate::SessionRecapUnavailable => {
            if meta.is_replay {
                false
            } else if let Some(pending_id) = agent.pending_recap_entry.take() {
                agent.scrollback.remove_entry(pending_id);
                agent.show_toast(crate::app::dispatch::recap_unavailable_toast(
                    crate::app::dispatch::scrollback_has_user_messages(&agent.scrollback),
                ));
                true
            } else {
                false
            }
        }
        XaiSessionUpdate::ModelAutoSwitched {
            previous_model_id,
            new_model_id,
            reason,
        } => {
            use crate::scrollback::block::RenderBlock;
            use crate::scrollback::blocks::SessionEvent;
            let available_count = agent.session.models.available.len();
            let available_keys: Vec<&str> = agent
                .session
                .models
                .available
                .keys()
                .take(10)
                .map(|m| m.0.as_ref())
                .collect();
            tracing::warn!(
                session_id = session_notif.session_id.0.as_ref(),
                previous = %previous_model_id,
                new = %new_model_id,
                available_count,
                available_keys = ?available_keys,
                "Model auto-switched: previous model no longer available"
            );
            crate::unified_log::warn(
                "model auto-switched: previous model unavailable",
                Some(session_notif.session_id.0.as_ref()),
                Some(serde_json::json!({
                    "previous_model": previous_model_id.as_str(),
                    "new_model": new_model_id.as_str(),
                    "available_count": available_count,
                    "available_keys": available_keys,
                })),
            );
            agent.scrollback.push_block(RenderBlock::session_event(
                SessionEvent::ModelUnavailable {
                    previous_model_id,
                    new_model_id,
                    reason,
                },
            ));
            true
        }
        XaiSessionUpdate::ServedModel { display_name } => {
            agent
                .session
                .models
                .set_served_model_name(Some(display_name));
            true
        }
        XaiSessionUpdate::ModelChanged {
            model_id,
            reasoning_effort,
            context_window_selection,
        } => {
            if agent.session.model_switch_pending {
                tracing::debug!(
                    session_id = session_notif.session_id.0.as_ref(),
                    model_id = %model_id,
                    "ignoring ModelChanged broadcast — local switch is in flight"
                );
                let models = &mut agent.session.models;
                models.model_changed_during_switch = true;
                let selection_changed = models.context_window_selection != context_window_selection;
                models.context_window_selection = context_window_selection;
                if selection_changed {
                    agent.refresh_context_total();
                }
                return selection_changed;
            }
            use xai_grok_shell::sampling::types::ReasoningEffort;
            let new_model_id = acp::SessionModeId::new(model_id.clone());
            if !agent.session.models.available.contains_key(&new_model_id) {
                if xai_grok_shell::agent::chat_modes::process_chat_mode_enabled() {
                    agent.session.models.available.insert(
                        new_model_id.clone(),
                        acp::SessionMode::new(new_model_id.clone(), model_id.clone()),
                    );
                } else {
                    tracing::warn!(
                        session_id = session_notif.session_id.0.as_ref(),
                        model_id = %model_id,
                        "ignoring ModelChanged broadcast — model not in local catalog"
                    );
                    return false;
                }
            }
            let effort = reasoning_effort
                .as_deref()
                .and_then(|s| s.parse::<ReasoningEffort>().ok());
            let prev_model = agent.session.models.current.clone();
            let prev_effort = agent.session.models.reasoning_effort;
            let prev_selection = agent.session.models.context_window_selection;
            agent
                .session
                .models
                .set_current(new_model_id.clone(), effort);
            agent.session.models.context_window_selection = context_window_selection;
            agent.session.user_model_preference = Some(new_model_id.clone());
            let resolved_effort = agent.session.models.reasoning_effort;
            let actually_changed = prev_model.as_ref() != Some(&new_model_id)
                || prev_effort != resolved_effort
                || prev_selection != context_window_selection;
            if actually_changed {
                agent.refresh_context_total();
                tracing::info!(
                    session_id = session_notif.session_id.0.as_ref(),
                    model_id = %model_id,
                    effort = ?resolved_effort,
                    "ModelChanged broadcast applied (remote switch)"
                );
            }
            actually_changed
        }
        XaiSessionUpdate::MemoryFiles {
            files,
            enabled,
            disabled_reason,
            capture_enabled,
            dream_enabled,
        } => {
            let listing = xai_grok_shell::extensions::memory::MemoryListing {
                files,
                enabled,
                disabled_reason,
                capture_enabled,
                dream_enabled,
            };
            agent.active_modal = Some(crate::views::modal::ActiveModal::MemoryBrowser {
                state: Box::new(crate::views::memory_modal::MemoryModalState::from_listing(
                    listing,
                )),
            });
            true
        }
        update @ XaiSessionUpdate::WorkflowUpdated { .. } => ingest_workflow_update(agent, update),
        XaiSessionUpdate::GoalUpdated {
            goal_id,
            objective,
            status,
            phase,
            token_budget,
            tokens_used,
            elapsed_ms,
            total_deliverables,
            completed_deliverables,
            current_deliverable_id,
            current_deliverable_title,
            current_subagent_role,
            total_worker_rounds,
            total_verify_rounds,
            token_baseline,
            finished_subagent_tokens,
            live_subagent_tokens,
            live_tokens_by_model,
            live_context_pct,
            live_turn_count,
            live_tool_call_count,
            last_event,
            last_event_detail,
            last_event_timestamp,
            pause_message,
            classifier_runs_attempted,
            classifier_max_runs,
            last_classifier_verdict,
            last_classifier_details_path,
            verifying_completion,
            planning,
            ..
        } => {
            let new_status = GoalDisplayStatus::parse(&status);
            let just_completed = new_status == GoalDisplayStatus::Complete
                && agent
                    .goal_state
                    .as_ref()
                    .is_none_or(|g| g.status != GoalDisplayStatus::Complete);
            if status == "cleared" {
                if let Some(g) = agent.goal_state.take() {
                    agent.last_cleared_goal_id = Some(g.goal_id);
                }
                agent.show_goal_detail = false;
                true
            } else if agent.last_cleared_goal_id.as_deref() == Some(goal_id.as_str()) {
                false
            } else {
                let elapsed_floor_ms = agent
                    .goal_state
                    .as_ref()
                    .filter(|g| g.goal_id == goal_id)
                    .map(|g| g.live_elapsed_ms())
                    .unwrap_or(0)
                    .max(elapsed_ms);
                if just_completed {
                    agent.scrollback.push_block(RenderBlock::session_event(
                        SessionEvent::GoalCompleted {
                            elapsed: std::time::Duration::from_millis(elapsed_floor_ms),
                        },
                    ));
                }
                let last_classifier_details_exists = last_classifier_details_path
                    .as_deref()
                    .is_some_and(|p| std::path::Path::new(p).exists());
                let (progress_items, session_todos_at_goal_create) = match agent.goal_state.as_ref()
                {
                    Some(prev) if prev.goal_id == goal_id => (
                        prev.progress_items.clone(),
                        prev.session_todos_at_goal_create.clone(),
                    ),
                    _ => (
                        Vec::new(),
                        agent
                            .todo
                            .todos()
                            .iter()
                            .map(|item| item.content.clone())
                            .collect(),
                    ),
                };
                agent.goal_state = Some(GoalDisplayState {
                    goal_id,
                    objective,
                    status: new_status,
                    phase: GoalDisplayPhase::parse(&phase),
                    token_budget,
                    tokens_used,
                    elapsed_ms,
                    total_deliverables,
                    completed_deliverables,
                    current_deliverable_id,
                    current_deliverable_title,
                    current_subagent_role,
                    total_worker_rounds,
                    total_verify_rounds,
                    live_subagent_tokens,
                    live_tokens_by_model,
                    live_context_pct,
                    live_turn_count,
                    live_tool_call_count,
                    last_event,
                    last_event_detail,
                    last_event_timestamp,
                    token_baseline,
                    finished_subagent_tokens,
                    deliverables: Vec::new(),
                    pause_message,
                    classifier_runs_attempted,
                    classifier_max_runs,
                    last_classifier_verdict,
                    last_classifier_details_path,
                    last_classifier_details_exists,
                    verifying_completion: verifying_completion.unwrap_or(false),
                    planning: planning.unwrap_or(false),
                    received_at: std::time::Instant::now(),
                    elapsed_floor_ms,
                    progress_items,
                    session_todos_at_goal_create,
                });
                if new_status == GoalDisplayStatus::Complete {
                    stop_live_goal_role_nested_rows(agent, meta.is_replay);
                }
                true
            }
        }
        XaiSessionUpdate::InteractionResolved { tool_call_id } => {
            agent.dismiss_resolved_interaction(&tool_call_id)
        }
        XaiSessionUpdate::PlanKept { plan_uri, content } => {
            if meta.is_replay || agent.session.loading_replay {
                false
            } else {
                let next = crate::app::agent_view::KeptPlan::from_signal(&plan_uri, content);
                if next.is_kept() {
                    agent.kept_plan = next;
                    if agent.session.state.is_turn_running() {
                        agent.refresh_post_turn_plan_review();
                    } else {
                        agent.open_post_turn_plan_review();
                    }
                    true
                } else {
                    false
                }
            }
        }
        XaiSessionUpdate::PlanCleared => {
            if meta.is_replay
                || agent.session.loading_replay
                || agent.plan_mode_pending == Some(true)
            {
                false
            } else {
                agent.forget_waiting_plan();
                true
            }
        }
        XaiSessionUpdate::PlanExecuting => {
            if meta.is_replay || agent.session.loading_replay {
                false
            } else {
                agent.commit_post_turn_plan_approved();
                true
            }
        }
        XaiSessionUpdate::SessionStatus(status) => {
            agent.status_context = Some(*status);
            status_snapshot_applied = true;
            false
        }
        _ => {
            tracing::trace!(
                "Ignoring {}: {:?}",
                notif.method.as_ref(),
                std::mem::discriminant(&session_notif.update)
            );
            return false;
        }
    };
    let mut changed = changed;
    if status_snapshot_applied && is_active {
        app.refresh_status_line_now();
        changed |= app.status_line.take_changed();
    }
    if plugins_changed_needs_skills_refetch {
        if let Some(agent) = app.agents.get_mut(&parent_id)
            && let Some(ref mut modal) = agent.extensions_modal
        {
            match agent.session.session_id.clone() {
                Some(session_id) => app.pending_effects.push(Effect::FetchSkillsList {
                    agent_id: parent_id,
                    session_id,
                    refresh: false,
                    fetch: modal.next_skills_fetch(),
                }),
                None => {
                    modal.skills_data = crate::views::extensions_modal::TabDataState::Error(
                        "No active session".into(),
                    );
                }
            }
        } else {
            tracing::warn!("PluginsChanged: agent or modal disappeared before skills re-fetch");
        }
    }
    if let Some(agent) = app.agents.get_mut(&parent_id) {
        if let Some(seq) = meta.event_seq
            && !meta.is_replay
            && !is_workflow_update
        {
            agent.last_applied_xai_event_seq = Some(
                agent
                    .last_applied_xai_event_seq
                    .map_or(seq, |last| last.max(seq)),
            );
        }
        if let Some(id) = meta.event_id {
            agent.advance_last_seen_event_id(id, meta.event_seq);
        }
    }
    if let Some((payload, origin)) = pending_finish_for_spawn
        && let Ok(params) = serde_json::value::to_raw_value(&payload)
    {
        let deferred = acp::ExtNotification::new("x.ai/session/update", params.into());
        let _ = handle_session_notification_with_origin(&deferred, app, origin);
    }
    if queue_wake_turn_complete {
        queue_wake_turn_complete_notification(app, parent_id);
    }
    if !app.reconnect_pending
        && let Some(agent) = app.agents.get(&parent_id)
        && agent.running_wake_turn.is_none()
        && agent.session.state.is_idle()
        && !agent.session.pending_prompts.is_empty()
    {
        let effects = crate::app::dispatch::maybe_drain_queue_and_note_peek(app, parent_id);
        app.pending_effects.extend(effects);
    }
    if ask_sibling_authorize {
        app.pending_effects
            .push(crate::app::actions::Effect::AskSiblingAuthorize { delay_ms: 0 });
    }
    if let Some(outcome) = terminal_outcome {
        return super::super::turn_completion::apply_terminal_outcome(
            outcome, app, parent_id, is_active,
        );
    }
    changed && is_active
}
fn queue_wake_turn_complete_notification(app: &mut AppView, agent_id: AgentId) {
    let (session_name, session_id, model) = {
        let Some(agent) = app.agents.get(&agent_id) else {
            return;
        };
        if !agent.session.pending_prompts.is_empty() {
            return;
        }
        (
            agent
                .display_name
                .as_deref()
                .or(agent.generated_session_title.as_deref())
                .map(str::to_string),
            agent.session.session_id.as_ref().map(|s| s.0.to_string()),
            agent.session.models.current_model_name(),
        )
    };
    let cwd_str = app.cwd.to_string_lossy().into_owned();
    let idle_title = crate::notifications::TitleState {
        session_name: session_name.as_deref(),
        model: model.as_deref(),
        activity: None,
        has_pending_permissions: false,
        cwd: Some(cwd_str.as_str()),
        turn_elapsed: None,
        is_busy: false,
        focused: true,
        spawn_description: None,
    };
    app.pending_notification_escapes = app.notification_service.build_idle_escapes(&idle_title);
    app.deferred_notification = Some((
        NotificationEvent {
            kind: NotificationEventKind::TurnComplete,
            title: session_name.unwrap_or_else(|| "Grok".into()),
            body: String::from("Turn complete."),
            session_id,
        },
        3,
    ));
}
/// Handle an xAI session notification that targets a child (subagent) session.
/// Events like compaction, retry, and memory flush are emitted by the child's `acp_session` with the *child's* `session_id`.
/// This routes them to the correct child view and updates `SubagentInfo` where appropriate.
pub(super) fn handle_child_session_notification(
    update: XaiSessionUpdate,
    child_sid: &str,
    agent: &mut AgentView,
    is_api_key_auth: bool,
    meta: Option<&serde_json::Value>,
) -> bool {
    match update {
        XaiSessionUpdate::AutoCompactStarted { .. }
            if agent
                .subagent_sessions
                .get(child_sid)
                .is_some_and(|info| info.finished) =>
        {
            // A late compact on a finished nested session must not mark the
            // child AutoCompacting or busy.
            false
        }
        XaiSessionUpdate::RetryState(mut retry) => {
            let inherit_miss = nested_child_inherit_miss_message(&retry).map(str::to_owned);
            if let Some(message) = inherit_miss {
                if let Some(info) = agent.subagent_sessions.get_mut(child_sid) {
                    let status = info.status.as_deref().or(info.attempt.status.as_deref());
                    if !matches!(status, Some("completed") | Some("cancelled")) {
                        info.attempt.error = Some(std::sync::Arc::from(message.as_str()));
                    }
                }
                // Do not wait for /login. First nested 401 queues recoveredBearer
                // immediately, including Retrying auth_transient. Operator live:
                // Waiting for the model 8m 3s with orange AuthTransient chrome.
                let retry_effects =
                    crate::app::dispatch::retry_nested_resume_after_missing_auth(agent);
                agent.pending_effects.extend(retry_effects);
                rewrite_nested_child_retry_paint(&mut retry);
            } else {
                rewrite_nested_child_http_500_retry(&mut retry);
            }
            let update = XaiSessionUpdate::RetryState(retry);
            let mut changed = false;
            if let Some(child_view) = agent.child_view_for_live_update_mut(child_sid) {
                changed = apply_child_view_session_event(child_view, &update, is_api_key_auth);
            }
            changed
        }
        XaiSessionUpdate::AutoCompactStarted { .. }
        | XaiSessionUpdate::AutoCompactCompleted { .. }
        | XaiSessionUpdate::AutoCompactFailed { .. }
        | XaiSessionUpdate::AutoCompactCancelled { .. }
        | XaiSessionUpdate::MemoryFlushCompleted { .. }
        | XaiSessionUpdate::MemoryDreamCompleted { .. }
        | XaiSessionUpdate::MemorySessionSaved { .. }
        | XaiSessionUpdate::HookAnnotation { .. } => {
            // Nested compact chrome must not keep the parent fullscreen overlay.
            if matches!(update, XaiSessionUpdate::AutoCompactStarted { .. })
                && agent.active_subagent.as_deref() == Some(child_sid)
            {
                agent.close_subagent_fullscreen();
            }
            let mut changed = false;
            if let Some(child_view) = agent.child_view_for_live_update_mut(child_sid) {
                changed = apply_child_view_session_event(child_view, &update, is_api_key_auth);
            }
            if let XaiSessionUpdate::AutoCompactCompleted { tokens_after, .. } = update
                && let Some(info) = agent.subagent_sessions.get_mut(child_sid)
            {
                info.attempt.tokens_used = Some(tokens_after);
                if let Some(cw) = info.attempt.context_window_tokens.filter(|&cw| cw > 0) {
                    info.attempt.context_usage_pct =
                        Some(xai_token_estimation::usage_percentage_u8(tokens_after, cw));
                }
            }
            changed
        }
        XaiSessionUpdate::ToolCallDeltaChunk {
            ref name,
            tool_index,
            ..
        } => {
            let Some(child_view) = agent.subagent_views.get_mut(child_sid) else {
                return false;
            };
            if child_view.session.loading_replay {
                return false;
            }
            let row_live = agent
                .subagent_sessions
                .get(child_sid)
                .is_some_and(|info| info.is_running());
            if !row_live {
                return false;
            }
            let label_changed = child_view
                .session
                .tracker
                .note_tool_call_arguments_delta(name.as_deref(), tool_index);
            let capped = child_view.session.tracker.has_capped_tool_call_write();
            if !label_changed && !capped {
                return false;
            }
            let activity_label = subagent_activity_label(child_view);
            sync_subagent_activity(agent, child_sid, activity_label);
            if let Some(effect) = queue_kill_if_nested_write_capped(agent, child_sid) {
                agent.pending_effects.push(effect);
            }
            true
        }
        XaiSessionUpdate::TurnCompleted {
            prompt_id,
            stop_reason,
            agent_result,
            error_kind,
            elapsed_ms,
            ..
        } => {
            if NotificationMeta::from_json(meta.and_then(|v| v.as_object())).is_replay {
                return false;
            }
            let (finished, label) = {
                let Some(child_view) = agent.child_view_for_live_update_mut(child_sid) else {
                    return false;
                };
                let finished = super::super::turn_completion::finalize_child_view_turn(
                    child_view,
                    super::super::turn_completion::TerminalSignal {
                        prompt_id: Some(&prompt_id),
                        stop_reason: Some(&stop_reason),
                        agent_result: agent_result.as_deref(),
                        cancel_trigger: terminal_meta_str(
                            meta,
                            super::super::turn_completion::CANCEL_TRIGGER_KEY,
                        ),
                        cancellation_category: terminal_meta_str(
                            meta,
                            super::super::turn_completion::CANCELLATION_CATEGORY_KEY,
                        ),
                        cancellation_context: meta.and_then(|m| {
                            m.get(super::super::turn_completion::CANCELLATION_CONTEXT_KEY)
                        }),
                        error_kind: crate::app::error_display::wire_error_kind(
                            error_kind.as_deref(),
                        ),
                    },
                    elapsed_ms,
                );
                let label = finished.then(|| subagent_activity_label(child_view));
                (finished, label)
            };
            if let Some(label) = label {
                sync_subagent_activity(agent, child_sid, label);
            }
            finished
        }
        XaiSessionUpdate::SubagentSpawned { .. }
        | XaiSessionUpdate::SubagentProgress { .. }
        | XaiSessionUpdate::SubagentFinished { .. } => {
            let is_replay = NotificationMeta::from_json(meta.and_then(|v| v.as_object())).is_replay;
            apply_nested_subagent_update(agent, update, is_replay, child_sid)
        }
        _ => false,
    }
}

fn has_live_background_subagents(agent: &AgentView) -> bool {
    agent
        .subagent_sessions
        .values()
        .any(|info| info.attempt.is_background && info.is_running())
}

/// A nested write that has run past the stream cap is killed once.
fn queue_kill_if_nested_write_capped(
    agent: &mut AgentView,
    child_sid: &str,
) -> Option<crate::app::actions::Effect> {
    let capped = agent
        .subagent_views
        .get(child_sid)
        .is_some_and(|view| view.session.tracker.has_capped_tool_call_write());
    if !capped {
        return None;
    }
    let (subagent_id, attempt_id) = {
        let info = agent.subagent_sessions.get_mut(child_sid)?;
        if info.attempt.pending_kill || info.is_finished() {
            return None;
        }
        info.attempt.pending_kill = true;
        info.attempt.kill_requested_at = Some(std::time::Instant::now());
        (
            info.subagent_id.to_string(),
            info.attempt
                .lifecycle
                .current_attempt_id()
                .map(str::to_owned),
        )
    };
    let session_id = agent.session.session_id.clone()?;
    Some(crate::app::actions::Effect::KillSubagent {
        session_id,
        subagent_id,
        attempt_id,
    })
}

/// Open a child view when a nested spawn has a registry row and no view yet.
fn ensure_subagent_child_view(agent: &mut AgentView, child_sid: &str) {
    if agent.subagent_views.contains_key(child_sid) {
        return;
    }
    let parent_session_id = agent
        .session
        .session_id
        .clone()
        .unwrap_or_else(|| acp::SessionId::new(""));
    let tracker = AcpUpdateTracker::sharing_labels(&agent.session.tracker.subagent_labels);
    let child_session = AgentSession {
        id: AgentId(0),
        acp_tx: agent.session.acp_tx.clone(),
        session_id: Some(acp::SessionId::new(child_sid.to_string())),
        models: agent.session.models.clone(),
        state: AgentState::TurnRunning,
        tracker,
        cwd: agent.session.cwd.clone(),
        is_worktree: agent.session.is_worktree,
        forked_from: None,
        pending_prompts: std::collections::VecDeque::new(),
        next_queue_id: 0,
        yolo_mode: true,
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
    let mut child_scrollback = crate::scrollback::state::ScrollbackState::new();
    child_scrollback.set_appearance(agent.scrollback.appearance().clone());
    let child_view = AgentView::new(child_session, child_scrollback);
    let link = crate::app::agent_view::ChildLink::unaddressable(parent_session_id);
    agent.insert_subagent_view(child_sid.to_string(), Box::new(child_view), link);
}

/// Register L3 spawn/progress/finish on the L1 registry without L1 scrollback.
fn apply_nested_subagent_update(
    agent: &mut AgentView,
    update: XaiSessionUpdate,
    is_replay: bool,
    addressed_to: &str,
) -> bool {
    match update {
        XaiSessionUpdate::SubagentSpawned {
            subagent_id,
            attempt_id,
            child_session_id,
            subagent_type,
            description,
            persona,
            role,
            model,
            effective_context_source,
            resumed_from,
            capability_mode,
            context_normalized,
            parent_prompt_id,
            parent_session_id,
            workflow_run_id,
            ..
        } => {
            use crate::app::subagent::{
                SubagentAttemptInfo, SubagentChildInfo, SubagentLifecycleReduction,
                SubagentLifecycleState, SubagentLifecycleTransition,
            };
            let now = std::time::Instant::now();
            let prior_info = agent.subagent_sessions.remove(&child_session_id);
            // This notification is addressed to an L2 session. The row it
            // registers on the L1 session is an L3. Depth 2 is what keeps
            // operator text off that specialist. A parent depth, when the
            // L2 row has one, still wins so a deeper spawn stays deeper.
            // Wire parent L1 still stores L3 depth and that L2 as parent.
            // Overlay does not have to be open.
            let nested_l2 = agent
                .subagent_sessions
                .contains_key(addressed_to)
                .then_some(addressed_to);
            let (depth, effective_parent) = crate::app::subagent::spawn_depth_and_parent(
                &agent.subagent_sessions,
                parent_session_id.as_str(),
                nested_l2,
            );
            let depth = depth.or(Some(2));
            let lifecycle = match SubagentLifecycleState::default().reduce(
                SubagentLifecycleTransition::Spawned,
                attempt_id.as_deref(),
                None,
            ) {
                SubagentLifecycleReduction::Accepted(accepted) => accepted.into_state(),
                SubagentLifecycleReduction::Dropped => {
                    if let Some(prior_info) = prior_info {
                        agent
                            .subagent_sessions
                            .insert(child_session_id.clone(), prior_info);
                    }
                    return false;
                }
            };
            let attempt = SubagentAttemptInfo {
                lifecycle,
                persona: persona.map(Arc::from),
                role: role.map(Arc::from),
                model: model.map(Arc::from),
                context_source: effective_context_source.map(Arc::from),
                resumed_from: resumed_from.map(Arc::from),
                capability_mode: capability_mode.map(Arc::from),
                workflow_run_id: workflow_run_id.map(Arc::from),
                context_normalized,
                parent_prompt_id: parent_prompt_id.map(Arc::from),
                parent_session_id: Some(Arc::from(effective_parent.as_str())),
                depth,
                started_at: now,
                last_progress_at: now,
                status: None,
                error: None,
                duration_ms: None,
                tool_calls: None,
                turns: None,
                turn_count: None,
                tool_call_count: None,
                tokens_used: None,
                tokens_past: 0,
                context_window_tokens: None,
                context_usage_pct: None,
                tools_used: Vec::new(),
                error_count: None,
                activity_label: None,
                is_background: false,
                pending_kill: false,
                kill_requested_at: None,
                scrollback_entry_id: None,
                terminal_entry_id: None,
            };
            let info = SubagentInfo::from_spawn(
                prior_info,
                SubagentChildInfo {
                    subagent_id,
                    child_session_id: child_session_id.clone(),
                    description: description.clone(),
                    subagent_type,
                },
                attempt,
                true,
            );
            agent
                .subagent_sessions
                .insert(child_session_id.clone(), info);
            crate::app::agent_view::l2_token_tracking::on_nested_l2_spawn(
                &child_session_id,
                &description,
            );
            ensure_subagent_child_view(agent, &child_session_id);
            true
        }
        XaiSessionUpdate::SubagentProgress {
            child_session_id,
            duration_ms,
            turn_count,
            tool_call_count,
            tokens_used,
            context_window_tokens,
            context_usage_pct,
            tools_used,
            error_count,
            ..
        } => {
            let Some(info) = agent.subagent_sessions.get_mut(&child_session_id) else {
                return false;
            };
            if info.is_finished() {
                return true;
            }
            info.attempt.duration_ms = Some(duration_ms);
            info.attempt.turn_count = Some(turn_count);
            info.attempt.tool_call_count = Some(tool_call_count);
            info.attempt.tokens_used = Some(tokens_used);
            info.attempt.context_window_tokens = Some(context_window_tokens);
            info.attempt.context_usage_pct = Some(context_usage_pct);
            info.attempt.tools_used = tools_used.into_iter().map(Arc::from).collect();
            info.attempt.error_count = Some(error_count);
            info.attempt.last_progress_at = std::time::Instant::now();
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(
                &child_session_id,
                tokens_used,
            );
            true
        }
        XaiSessionUpdate::SubagentFinished {
            subagent_id,
            attempt_id,
            child_session_id,
            status,
            error,
            tool_calls,
            turns,
            duration_ms,
            tokens_used,
            ..
        } => {
            use crate::app::subagent::{SubagentLifecycleReduction, SubagentLifecycleTransition};
            let Some(info) = agent.subagent_sessions.get_mut(&child_session_id) else {
                return false;
            };
            if let SubagentLifecycleReduction::Accepted(accepted) = info.attempt.lifecycle.reduce(
                SubagentLifecycleTransition::Finished,
                attempt_id.as_deref(),
                None,
            ) {
                accepted.commit(&mut info.attempt.lifecycle);
            }
            let mill_success = !matches!(
                status.to_ascii_lowercase().as_str(),
                "failed" | "error" | "cancelled" | "canceled"
            );
            info.attempt.status = Some(Arc::from(status));
            info.attempt.error = error.map(Arc::from);
            info.attempt.tool_calls = Some(tool_calls);
            info.attempt.turns = Some(turns);
            info.attempt.duration_ms = Some(duration_ms);
            if tokens_used > 0 {
                info.attempt.tokens_used = Some(tokens_used);
            }
            info.seal_current_attempt_tokens();
            crate::app::agent_view::l2_token_tracking::on_nested_l2_usage(
                &child_session_id,
                tokens_used,
            );
            crate::app::agent_view::l2_token_tracking::on_nested_l2_exit(&child_session_id);
            info.attempt.activity_label = None;
            info.attempt.pending_kill = false;
            info.attempt.kill_requested_at = None;
            info.attempt.last_progress_at = std::time::Instant::now();
            info.transcript.retry_disk_after_finish();
            let elapsed = std::time::Duration::from_millis(duration_ms);
            let resuming = agent.session.loading_replay;
            if let Some(child_view) = agent.subagent_views.get_mut(&child_session_id) {
                child_view.session.state = AgentState::Idle;
                if !resuming {
                    crate::app::subagent::finalize_finished_child_view(child_view, elapsed);
                }
            }
            agent.note_finished_nested_wait_ids(&child_session_id, &subagent_id);
            agent.complete_satisfied_task_output_wait_tools();
            agent.drop_satisfied_task_output_waits();
            if !resuming && !is_replay {
                agent.persist_nested_occupancy_to_disk();
            }
            // A finished mill L2 never gets a prompt response. A trailing
            // Next implement prompt on that child is the next parent turn.
            // A failed finish does not auto-run. This does not Approve.
            if mill_success {
                let _ = crate::app::auto_implement::enqueue_nested_l2_next_implement(
                    agent,
                    &child_session_id,
                );
            }
            true
        }
        _ => false,
    }
}
/// Apply one xAI session event to a child view.
/// The live child routing above and the from-disk child replay (`crate::app::subagent::replay_inherited_updates`) share this rendering.
/// A rebuilt transcript therefore keeps the same compaction/retry markers the live one had.
pub(crate) fn apply_child_view_session_event(
    child_view: &mut AgentView,
    update: &XaiSessionUpdate,
    is_api_key_auth: bool,
) -> bool {
    if let XaiSessionUpdate::HookAnnotation { message, kind } = update {
        return apply_child_hook_annotation(child_view, message, kind);
    }
    apply_compaction_or_retry_update(child_view, update, is_api_key_auth)
}
/// Renders a hook's message, such as a PreCompact hook's note, in the child's scrollback.
fn apply_child_hook_annotation(
    child_view: &mut AgentView,
    message: &str,
    kind: &HookAnnotationKind,
) -> bool {
    if child_view.scrollback.appearance().disable_plugins {
        return false;
    }
    let event = match kind {
        HookAnnotationKind::Note => SessionEvent::HookAnnotation {
            message: message.to_owned(),
        },
        HookAnnotationKind::ToolOutcome => SessionEvent::HookOutcome {
            message: message.to_owned(),
        },
    };
    child_view
        .scrollback
        .push_block(RenderBlock::session_event(event));
    true
}
fn apply_compaction_or_retry_update(
    agent: &mut AgentView,
    update: &XaiSessionUpdate,
    is_api_key_auth: bool,
) -> bool {
    use crate::app::agent::AgentCommand;
    use crate::app::cancel_latency::TurnEnd;
    use std::time::Instant;
    use xai_grok_shell::extensions::notification::MODEL_FAMILY_SWITCH_COMPACT_BANNER;
    let changed = apply_session_event(
        update,
        &mut agent.session,
        &mut agent.scrollback,
        is_api_key_auth,
    );
    if let Some(used) = compaction_context_refresh(update) {
        refresh_context_used(agent, used);
    }
    match update {
        XaiSessionUpdate::AutoCompactStarted { reason, .. } => {
            if agent.session.state.is_idle()
                && !agent.session.loading_replay
                && reason == MODEL_FAMILY_SWITCH_COMPACT_BANNER
            {
                agent
                    .session
                    .start_command(AgentCommand::SwitchModelCompact);
                agent.running_wake_turn = None;
                agent.turn_started_at = Some(Instant::now());
            }
        }
        XaiSessionUpdate::AutoCompactCompleted { .. }
        | XaiSessionUpdate::AutoCompactFailed { .. }
        | XaiSessionUpdate::AutoCompactCancelled { .. }
            if agent.session.state.is_switch_model_compact() =>
        {
            agent.session.finish_command();
            agent.mark_turn_finished(TurnEnd::Completed);
            agent.activity_started_at = None;
            agent.last_activity = None;
        }
        _ => {}
    }
    changed
}
/// Apply a compaction or retry event to a session's activity state and scrollback.
/// A backend may report a manual `/compact`'s turn through the same notifications as an
/// auto-compaction; `handle_compact_complete` paints that outcome, so these arms stay quiet
fn manual_compact_in_flight(session: &AgentSession) -> bool {
    session
        .state
        .command_in_flight()
        .is_some_and(|command| command.is_compact())
        && !session.state.is_switch_model_compact()
}
/// Lets dispatch tests replay notification sequences (`RetryState::Retrying` then `Exhausted`) through `apply_session_event`.
/// A fixture that sets fields directly would skip the Retrying arm's clearing of `in_flight_prompt`.
#[cfg(test)]
pub(crate) fn apply_session_event_for_test(
    update: &XaiSessionUpdate,
    session: &mut AgentSession,
    scrollback: &mut crate::scrollback::state::ScrollbackState,
) -> bool {
    apply_session_event(update, session, scrollback, false)
}
fn memory_capture_system_message(
    activity: &str,
    from_turn: u32,
    through_turn: u32,
    attempt: u32,
) -> String {
    let activity = match activity {
        "queued" => "queued",
        "running" => "running",
        "completed" => "completed",
        "no_op" => "completed with no changes",
        "retry" => "scheduled for retry",
        "failed" => "failed",
        _ => "updated",
    };
    let attempt_suffix = if attempt > 1 {
        format!(" (attempt {attempt})")
    } else {
        String::new()
    };
    format!("Memory capture {activity} for turns {from_turn}-{through_turn}{attempt_suffix}")
}
pub(super) fn apply_session_event(
    update: &XaiSessionUpdate,
    session: &mut AgentSession,
    scrollback: &mut crate::scrollback::state::ScrollbackState,
    is_api_key_auth: bool,
) -> bool {
    match update {
        XaiSessionUpdate::AutoCompactStarted {
            percentage,
            threshold_percent,
            threshold_tokens,
            reason,
            context_window,
            tokens_used,
        } => {
            tracing::info!(
                "Auto-compact started: {percentage}% context used (threshold {threshold_percent:?}/{threshold_tokens:?})"
            );
            if session.compact_held_prompt.is_none() {
                session.compact_held_prompt = session.in_flight_prompt.clone();
            }
            session.in_flight_prompt = None;
            session.set_compaction_activity(Some(TurnActivity::AutoCompacting));
            scrollback.push_block(RenderBlock::session_event(
                SessionEvent::CompactionStarted {
                    percentage: *percentage,
                    trigger_tokens: Some(*tokens_used),
                    threshold_percent: *threshold_percent,
                    threshold_tokens: *threshold_tokens,
                    reason: reason.clone(),
                    // The shell sends the window the percentage was measured
                    // against. It does not send a separate catalog window.
                    sampling_window: (*context_window > 0).then_some(*context_window),
                    catalog_window: None,
                },
            ));
            true
        }
        XaiSessionUpdate::AutoCompactCompleted {
            tokens_before,
            tokens_after,
            elapsed_ms,
            saved_too_little,
            ..
        } => {
            tracing::info!("Auto-compact completed: {tokens_after} tokens after");
            session.set_compaction_activity(None);
            session.compact_held_prompt = None;
            if session.loading_replay
                || session.state.is_switch_model_compact()
                || !manual_compact_in_flight(session)
            {
                session.complete_compaction(
                    scrollback,
                    *tokens_before,
                    *tokens_after,
                    *elapsed_ms,
                    *saved_too_little,
                );
            }
            true
        }
        XaiSessionUpdate::AutoCompactSkippedTinySavings => {
            tracing::info!("Auto-compact skipped: last compact saved too little");
            session.set_compaction_activity(None);
            scrollback.push_block(RenderBlock::session_event(
                SessionEvent::CompactionSkippedTinySavings,
            ));
            true
        }
        XaiSessionUpdate::AutoCompactFailed { error } => {
            tracing::error!(error = %error, "Auto-compaction failed");
            session.set_compaction_activity(None);
            if !manual_compact_in_flight(session) {
                scrollback.push_block(RenderBlock::session_event(SessionEvent::CompactionFailed {
                    error: error.clone(),
                }));
            }
            true
        }
        XaiSessionUpdate::AutoCompactCancelled { .. } => {
            tracing::info!("Auto-compact cancelled");
            session.set_compaction_activity(None);
            session.compact_held_prompt = None;
            if !manual_compact_in_flight(session) {
                scrollback.push_block(RenderBlock::session_event(
                    SessionEvent::CompactionCancelled,
                ));
            }
            true
        }
        XaiSessionUpdate::RetryState(retry) => {
            tracing::debug!("Retry state: {retry:?}");
            apply_retry_state(retry, session, scrollback, is_api_key_auth);
            true
        }
        XaiSessionUpdate::ImageDropped { notes } => {
            let message = notes.join("\n");
            tracing::info!("Image dropped: {message}");
            scrollback.push_block(RenderBlock::system(message));
            true
        }
        XaiSessionUpdate::MemoryCaptureActivity {
            activity,
            from_turn,
            through_turn,
            attempt,
            detail: _,
            memories,
        } => {
            if activity == "completed" && !memories.is_empty() {
                scrollback.push_block(RenderBlock::memory_capture(
                    *from_turn,
                    *through_turn,
                    memories.clone(),
                ));
                return true;
            }
            scrollback.push_block(RenderBlock::system(memory_capture_system_message(
                activity,
                *from_turn,
                *through_turn,
                *attempt,
            )));
            true
        }
        _ => false,
    }
}
/// True if the trailing run of session/system blocks contains a [`SessionEvent::CompactionFailed`].
/// Used so we don't stack a [`SessionEvent::ContextTooLarge`] prompt on top of the compaction handler's "too large to compact" message.
pub(super) fn scrollback_has_recent_compaction_failed(
    scrollback: &crate::scrollback::state::ScrollbackState,
) -> bool {
    use crate::scrollback::block::RenderBlock;
    for idx in (0..scrollback.len()).rev() {
        match scrollback.entry(idx).map(|e| &e.block) {
            Some(RenderBlock::SessionEvent(ev)) => {
                if matches!(ev.event, SessionEvent::CompactionFailed { .. }) {
                    return true;
                }
            }
            Some(RenderBlock::System(_)) => {}
            _ => break,
        }
    }
    false
}
/// Handle an `ImageCompressed` notification.
/// A successful compression is deliberately invisible in the TUI (log-only): it needs no user action.
/// Only the re-encode *fallback* (the oversized original was kept) shows, as a persistent scrollback warning that is rebuilt on session replay.
pub(super) fn apply_image_compressed(
    agent: &mut AgentView,
    images: &[xai_grok_shell::extensions::notification::ImageCompressedEntry],
    message: &str,
) -> bool {
    if images.is_empty() {
        tracing::warn!("Image re-encode fallback: {message}");
        agent
            .scrollback
            .push_block(RenderBlock::system(message.to_owned()));
        return true;
    }
    tracing::info!("Image compressed: {message}");
    false
}
/// Flip tracked sampling identity when a retry toast names a dual-auth hop.
///
/// Compact status and `/limits` Active read `AgentView.sampling_identity`.
/// Hop copy is the destination identity; unknown reasons leave the field
/// unchanged.
pub(super) fn apply_sampling_identity_from_retry(
    retry: &xai_grok_shell::extensions::notification::RetryState,
    sampling_identity: &mut crate::views::credit_bar::SamplingIdentityKind,
) {
    use xai_grok_shell::extensions::notification::RetryState;
    let RetryState::Retrying { reason, .. } = retry else {
        return;
    };
    if let Some(next) = crate::views::credit_bar::sampling_identity_from_hop_reason(reason) {
        *sampling_identity = next;
    }
}

/// One `/login` sentence per expiry. A later failed nested run in the same expired session must not stack the same yellow paragraph.
/// A live sibling that already authorized must not paint Run /login at all.
fn push_reauth_required_once(scrollback: &mut crate::scrollback::state::ScrollbackState) {
    if crate::app::dispatch::scrollback_has_reauth_prompt(scrollback) {
        return;
    }
    if xai_grok_shell::util::config::ask_live_authorized_session(xai_grok_config::grok_home())
        .is_some_and(|doc| doc.authorized)
    {
        return;
    }
    scrollback.push_block(RenderBlock::session_event(SessionEvent::ReAuthRequired));
}

/// Same HTTP send miss the operator sees as `error sending request for url`.
/// Image transcription has its own banner and is not this row.
fn is_same_send_network_failure(reason: &str) -> bool {
    crate::app::error_display::is_transport_send_miss(reason)
        && !crate::app::error_display::is_image_transcription_transport_miss(reason)
}

fn session_event_is_network_request_retry_notice(event: &SessionEvent) -> bool {
    let text = event.message();
    text.contains("Network request failed") && text.contains("retrying")
}

fn same_send_network_retry_notice_present(
    scrollback: &crate::scrollback::state::ScrollbackState,
) -> bool {
    (0..scrollback.len()).any(|i| match scrollback.get(i).map(|entry| &entry.block) {
        Some(RenderBlock::SessionEvent(block)) => {
            session_event_is_network_request_retry_notice(&block.event)
        }
        _ => false,
    })
}

/// One scrollback row for repeated retries of the same send. Later attempts
/// must not append another copy.
fn push_same_send_network_retry_notice_once(
    scrollback: &mut crate::scrollback::state::ScrollbackState,
) {
    if same_send_network_retry_notice_present(scrollback) {
        return;
    }
    scrollback.push_block(RenderBlock::session_event(SessionEvent::RequestFailed {
        status: None,
        headline: "Network request failed".to_string(),
        detail: "retrying".to_string(),
    }));
}

pub(super) fn apply_retry_state(
    retry: &xai_grok_shell::extensions::notification::RetryState,
    session: &mut AgentSession,
    scrollback: &mut crate::scrollback::state::ScrollbackState,
    is_api_key_auth: bool,
) {
    apply_retry_state_with_nested(retry, session, scrollback, is_api_key_auth, false);
}

/// Same as [`apply_retry_state`], with whether nested implementers are still
/// running. Dest-complete output-cap, token-generation 500, or a safety
/// refusal after this turn already wrote a dest/resume report is not a
/// failed request overlay.
pub(super) fn apply_retry_state_with_nested(
    retry: &xai_grok_shell::extensions::notification::RetryState,
    session: &mut AgentSession,
    scrollback: &mut crate::scrollback::state::ScrollbackState,
    is_api_key_auth: bool,
    nested_implementers_running: bool,
) {
    let mut is_credit_limit = false;
    let mut is_reauth = false;
    let mut nested_missing_auth = false;
    use xai_grok_shell::extensions::notification::RetryState;
    match retry {
        RetryState::Retrying {
            attempt,
            max_retries,
            reason,
            error_type,
        } => {
            session.set_retry_activity_on_scrollback(
                scrollback,
                Some(TurnActivity::Retrying {
                    attempt: *attempt,
                    max_retries: *max_retries,
                    reason: reason.clone(),
                    error_type: error_type.clone(),
                }),
            );
            if is_same_send_network_failure(reason) {
                push_same_send_network_retry_notice_once(scrollback);
            }
        }
        // Live stream after a retry: keep Retrying chrome, not a hard clear.
        // Hard clear made the footer fall through to zombie "Waiting for
        // response..." for the entire headers/TTFB window (up to ~120s) when the
        // network was still bad after a timeout retry. StreamStarted fires
        // before the first token, so the wait is first token, not reconnect.
        // Keep attempt N until real stream content arrives (`handle_update`
        // clears `retry_activity`) or the next Retrying/Exhausted/Failed.
        // First stream (no prior Retrying) stays clear. The number next to
        // this label is the phase timer, not a reconnect countdown.
        RetryState::StreamResumed => match session.tracker.activity() {
            Some(TurnActivity::Retrying {
                attempt,
                max_retries,
                ..
            }) => {
                session.set_retry_activity(Some(TurnActivity::Retrying {
                    attempt,
                    max_retries,
                    reason: "waiting for first token".into(),
                    error_type: None,
                }));
            }
            _ => {
                session.set_retry_activity(None);
            }
        },
        RetryState::Exhausted {
            attempts,
            reason,
            is_rate_limited: rate_limited,
        } => {
            if xai_grok_shell::extensions::notification::is_nested_missing_auth_context(reason) {
                crate::app::dispatch::strip_resuming_nested_work_copy(scrollback);
                nested_missing_auth = true;
            }
            session.set_retry_activity(None);
            session.rate_limited = *rate_limited;
            if *rate_limited {
                xai_grok_telemetry::session_ctx::log_event(
                    xai_grok_telemetry::events::RateLimitHit {
                        model_id: session
                            .models
                            .current
                            .as_ref()
                            .map(|m| m.0.to_string())
                            .unwrap_or_default(),
                        attempts: *attempts,
                    },
                );
            }
            is_credit_limit = super::super::dispatch::is_credit_limit_error(None, reason);
            let is_free_usage = *rate_limited
                && xai_grok_shell::sampling::error::is_free_usage_exhausted_error(reason);
            if is_credit_limit {
                session.credit_limit_blocked = true;
            } else if is_free_usage {
                session.free_usage_blocked = true;
            } else if !*rate_limited && is_reauthable_failure(None, reason) {
                is_reauth = true;
                push_reauth_required_once(scrollback);
            } else if nested_missing_auth {
                scrollback.push_block(RenderBlock::session_event(
                    crate::app::error_display::format_request_failure(None, None, reason)
                        .into_session_event(),
                ));
            } else if *rate_limited {
                let error = crate::app::effects::sanitize_user_error(
                    &format_rate_limited_user_message(Some(reason.as_str()), is_api_key_auth),
                );
                scrollback.push_block(RenderBlock::session_event(SessionEvent::RetryFailed {
                    error,
                    error_type: None,
                }));
            } else if is_same_send_network_failure(reason)
                && same_send_network_retry_notice_present(scrollback)
            {
                // The retrying row already names this send. Leave that sentence.
                // Do not append another copy when retries stop.
            } else {
                scrollback.push_block(RenderBlock::session_event(
                    crate::app::error_display::format_request_failure(None, None, reason)
                        .into_session_event(),
                ));
            }
        }
        RetryState::Failed {
            error_type,
            message,
        } => {
            if xai_grok_shell::extensions::notification::is_nested_missing_auth_context(message) {
                crate::app::dispatch::strip_resuming_nested_work_copy(scrollback);
                nested_missing_auth = true;
            }
            session.set_retry_activity(None);
            let wire = crate::app::error_display::WireErrorType::parse(Some(error_type.as_str()));
            if wire == crate::app::error_display::WireErrorType::EncryptedContentMismatch {
                session.model_incompatible = true;
            }
            is_credit_limit = super::super::dispatch::is_credit_limit_error(None, message);
            if is_credit_limit {
                session.credit_limit_blocked = true;
            } else if is_reauthable_failure(Some(error_type.as_str()), message) {
                is_reauth = true;
                push_reauth_required_once(scrollback);
            } else if nested_missing_auth {
                // Operator live: orange "Authentication temporarily unavailable …
                // Try sending again in a moment." then Logging in... then the same
                // 401. Nested bearer + xai-grok-cli + no auth context is not a
                // self-heal blip. Keep the 401 visible. Retry with the live Bearer.
                scrollback.push_block(RenderBlock::session_event(
                    crate::app::error_display::format_request_failure(
                        None,
                        Some(crate::app::error_display::WireErrorType::Other),
                        message,
                    )
                    .into_session_event(),
                ));
            } else if wire == crate::app::error_display::WireErrorType::DiskFull {
                if !crate::app::dispatch::scrollback_has_recent_disk_full(scrollback) {
                    scrollback.push_block(RenderBlock::session_event(SessionEvent::DiskFull));
                }
            } else if wire == crate::app::error_display::WireErrorType::ContextLength {
                if !scrollback_has_recent_compaction_failed(scrollback) {
                    scrollback.push_block(RenderBlock::session_event(
                        SessionEvent::context_too_large_from_message(message),
                    ));
                }
            } else if wire == crate::app::error_display::WireErrorType::EncryptedContentMismatch
                || wire == crate::app::error_display::WireErrorType::LegacyAuth
            {
                scrollback.push_block(RenderBlock::session_event(SessionEvent::RetryFailed {
                    error: message.clone(),
                    error_type: Some(error_type.clone()),
                }));
            } else if crate::app::error_display::written_report_with_nested_running_is_not_turn_failure(
                nested_implementers_running,
                session.tracker.output_since_last_finish(),
                Some(error_type.as_str()),
                message,
            ) {
                // Dest already wrote, or nested implementors still running:
                // do not paint RequestFailed (dest-complete output-cap,
                // token-generation 500, or safety refusal) as if the whole
                // turn failed.
            } else {
                scrollback.push_block(RenderBlock::session_event(
                    crate::app::error_display::format_request_failure(None, Some(wire), message)
                        .into_session_event(),
                ));
            }
        }
    }
    if is_credit_limit {
        xai_grok_telemetry::session_ctx::log_event(xai_grok_telemetry::events::CreditLimitHit {
            model_id: session
                .models
                .current
                .as_ref()
                .map(|m| m.0.to_string())
                .unwrap_or_default(),
        });
    } else if !is_reauth && !nested_missing_auth {
        session.in_flight_prompt = None;
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlanModeTransition {
    Unchanged,
    /// Also claims another attached client's `session/set_mode`: the wire has no trigger field, and that misattribution is accepted.
    EnteredByAgent,
    EnteredByUser,
    /// No scrollback row here: exit rows carry the review verdict, which only the local `close_plan_review` knows; Shift+Tab and `/plan` exits already show a banner.
    Exited,
}
/// Do not be tempted to infer mode from tool-call titles.
/// A substring match would silently brick sessions whenever any tool happens to mention `enter_plan_mode`.
/// Entries are attributed locally: every pager-side path stages `plan_mode_pending` before its `session/set_mode`, and the agent's tool call never does.
/// Mode bits still apply on replay; keep/review side effects do not. PlanKept
/// and post-turn open already skip historical updates.
pub(crate) fn detect_plan_mode_change_replayed(
    update: &acp::SessionUpdate,
    agent: &mut AgentView,
    is_replay: bool,
) -> Option<PlanModeTransition> {
    use xai_grok_tools::types::SessionMode;
    let acp::SessionUpdate::CurrentModeUpdate(cmu) = update else {
        return None;
    };
    let mode = SessionMode::from_id(cmu.current_mode_id.0.as_ref());
    let was_active = agent.plan_mode_active;
    let now_active = mode.is_plan();
    let staged = agent.plan_mode_pending;
    let user_requested = staged.is_some();
    let user_left = staged == Some(false);
    agent.plan_mode_active = now_active;
    agent.plan_mode_pending = None;
    agent.session_mode = mode;
    agent.session_mode_pending = None;
    let historical = is_replay || agent.session.loading_replay;
    if !historical && (!now_active && (was_active || agent.session_mode == SessionMode::Default)) {
        if staged == Some(true) {
            agent.plan_mode_pending = Some(true);
        } else {
            if let Some(commit) = agent.pending_post_turn_commit.take() {
                agent.commit_post_turn_plan_review(commit);
            } else if agent.session_mode == SessionMode::Default && user_left {
                agent.commit_post_turn_plan_abandoned();
            }
            agent.forget_waiting_plan();
        }
    }
    if !historical && !was_active && now_active {
        agent.open_post_turn_plan_review();
    }
    if was_active != now_active {
        tracing::info!(
            mode_id = %cmu.current_mode_id.0,
            plan_active = now_active,
            "Plan mode state updated (from CurrentModeUpdate)"
        );
    }
    Some(match (was_active, now_active) {
        (false, true) if user_requested => PlanModeTransition::EnteredByUser,
        (false, true) => PlanModeTransition::EnteredByAgent,
        (true, false) => PlanModeTransition::Exited,
        (false, false) | (true, true) => PlanModeTransition::Unchanged,
    })
}
#[cfg(test)]
mod memory_capture_privacy_tests {
    use super::memory_capture_system_message;
    #[test]
    fn trusted_capture_copy_only_accepts_typed_status_values() {
        let untrusted = "failed: /Users/alice/private\nhttps://untrusted.example";
        let message = memory_capture_system_message(untrusted, 2, 4, 3);
        assert_eq!(message, "Memory capture updated for turns 2-4 (attempt 3)");
        assert!(!message.contains(untrusted));
    }
}

#[cfg(test)]
mod live_l3_depth_tests {
    use super::super::handle;
    use super::super::tests::{
        make_app_with_agent, make_ext_session_notification, test_subagent_spawned,
    };
    use crate::app::agent::AgentId;

    /// A live SubagentSpawned for an L3 writes depth 2.
    /// The notification is addressed to the L2 session, which is the live path that registers the L3 on the L1 registry.
    #[test]
    fn live_spawn_marks_l3_depth_so_the_overlay_stays_unaddressable() {
        const OWED: &str = "A live SubagentSpawned for an L3 writes depth 2.";
        let mut app = make_app_with_agent("l1-sess");
        assert!(handle(
            make_ext_session_notification("l1-sess", test_subagent_spawned("l1-sess", "l2-coord"),),
            &mut app,
        ));
        {
            let l1 = app.agents.get(&AgentId(0)).expect("L1 session");
            assert!(
                l1.subagent_view("l2-coord").is_some(),
                "{OWED} The L2 session view must exist before the L3 spawn is delivered to that session."
            );
        }
        let _ = handle(
            make_ext_session_notification("l2-coord", test_subagent_spawned("l2-coord", "l3-spec")),
            &mut app,
        );
        let l1 = app.agents.get(&AgentId(0)).expect("L1 session");
        let attempt = &l1
            .subagent_sessions
            .get("l3-spec")
            .expect("the live L3 spawn must register a row on the L1 session")
            .attempt;
        assert_eq!(
            attempt.depth,
            Some(2),
            "{OWED} This path leaves depth as {:?}.",
            attempt.depth
        );
        assert!(
            !crate::app::subagent::overlay_child_is_l2_coordinator(
                &l1.subagent_sessions,
                "l3-spec",
            ),
            "{OWED} Depth 2 keeps the L3 overlay unaddressable."
        );
    }

    const L3_A_TRANSCRIPT: &str = "L3_A_TRANSCRIPT";

    fn spawned(
        parent: &str,
        child: &str,
        description: &str,
    ) -> xai_grok_shell::extensions::notification::SessionUpdate {
        use xai_grok_shell::extensions::notification::SessionUpdate as XaiSessionUpdate;
        let mut update = test_subagent_spawned(parent, child);
        match &mut update {
            XaiSessionUpdate::SubagentSpawned { description: d, .. } => {
                *d = description.to_string();
            }
            _ => unreachable!("test_subagent_spawned is SubagentSpawned"),
        }
        update
    }

    fn l1_scrollback_has_subagent_child(
        l1: &crate::app::agent_view::AgentView,
        child: &str,
    ) -> bool {
        (0..l1.scrollback.len()).any(|i| {
            l1.scrollback
                .get(i)
                .is_some_and(|entry| entry.block.child_session_id() == Some(child))
        })
    }

    fn l1_scrollback_contains(l1: &crate::app::agent_view::AgentView, needle: &str) -> bool {
        use crate::scrollback::block::RenderBlock;
        (0..l1.scrollback.len()).any(|i| {
            let Some(entry) = l1.scrollback.get(i) else {
                return false;
            };
            match &entry.block {
                RenderBlock::UserPrompt(block) => block.text.contains(needle),
                RenderBlock::Subagent(block) => {
                    block.description.contains(needle) || block.child_session_id.contains(needle)
                }
                other => format!("{other:?}").contains(needle),
            }
        })
    }

    fn seed_l1_context(app: &mut crate::app::app_view::AppView) {
        let l1 = app.agents.get_mut(&AgentId(0)).expect("L1 session");
        l1.session.models.override_context_window(500_000);
        l1.session_sampling_window = Some(500_000);
        l1.context_state = Some(xai_grok_shell::session::ContextInfo::from_notification(
            152_000, 500_000,
        ));
    }

    /// L1 does not leak L3 context into L1 transcript or L1 context scoping.
    #[test]
    fn l1_does_not_leak_l3_context_into_l1_transcript_or_context_scoping() {
        const OWED: &str = "L1 does not leak L3 context into L1 transcript/context scoping.";
        let mut app = make_app_with_agent("l1-session");
        seed_l1_context(&mut app);
        assert!(handle(
            make_ext_session_notification(
                "l1-session",
                spawned("l1-session", "l2-a", "Coordinate A"),
            ),
            &mut app,
        ));
        {
            let l1 = app.agents.get(&AgentId(0)).expect("L1 session");
            assert!(
                l1.subagent_view("l2-a").is_some(),
                "{OWED} L2-A must exist before the L3 spawn is delivered to that session."
            );
        }
        let _ = handle(
            make_ext_session_notification("l2-a", spawned("l2-a", "l3-a", "Prove A")),
            &mut app,
        );
        {
            let l1 = app.agents.get_mut(&AgentId(0)).expect("L1 session");
            if let Some(l3) = l1.subagent_views.get_mut("l3-a") {
                l3.scrollback
                    .push_block(crate::scrollback::block::RenderBlock::user_prompt(
                        L3_A_TRANSCRIPT,
                    ));
            }
            assert!(
                !l1_scrollback_has_subagent_child(l1, "l3-a"),
                "{OWED} L1 scrollback has a Subagent block for l3-a."
            );
            assert!(
                !l1_scrollback_contains(l1, L3_A_TRANSCRIPT),
                "{OWED} L1 scrollback contains L3_A_TRANSCRIPT."
            );
            assert_eq!(
                l1.context_state.as_ref().map(|ctx| ctx.used),
                Some(152_000),
                "{OWED} L1 context_state.used must stay the L1 figure."
            );
            assert_eq!(
                l1.context_state.as_ref().map(|ctx| ctx.total),
                Some(500_000),
                "{OWED} L1 context_state.total must stay the L1 figure."
            );
        }

        let mut addressed_to_l1 = make_app_with_agent("l1-session");
        seed_l1_context(&mut addressed_to_l1);
        assert!(handle(
            make_ext_session_notification(
                "l1-session",
                spawned("l1-session", "l2-a", "Coordinate A"),
            ),
            &mut addressed_to_l1,
        ));
        let _ = handle(
            make_ext_session_notification("l1-session", spawned("l2-a", "l3-a", "Prove A")),
            &mut addressed_to_l1,
        );
        let l1 = addressed_to_l1.agents.get(&AgentId(0)).expect("L1 session");
        assert!(
            !l1_scrollback_has_subagent_child(l1, "l3-a"),
            "{OWED} L1-addressed L3 spawn still must not push an L1 Subagent block for l3-a."
        );
        assert!(
            !l1_scrollback_contains(l1, L3_A_TRANSCRIPT),
            "{OWED} L1-addressed L3 spawn must not put L3_A_TRANSCRIPT on L1 scrollback."
        );
        assert_eq!(
            l1.context_state.as_ref().map(|ctx| ctx.used),
            Some(152_000),
            "{OWED} L1 context_state.used must stay the L1 figure after the L1-addressed spawn."
        );
        assert_eq!(
            l1.context_state.as_ref().map(|ctx| ctx.total),
            Some(500_000),
            "{OWED} L1 context_state.total must stay the L1 figure after the L1-addressed spawn."
        );
        let attempt = &l1
            .subagent_sessions
            .get("l3-a")
            .expect("the L1-addressed L3 spawn must register a row on the L1 session")
            .attempt;
        assert_eq!(
            attempt.depth,
            Some(2),
            "{OWED} L1-addressed spawn with wire parent l2-a left depth {:?}.",
            attempt.depth
        );
    }

    /// L1-addressed spawn whose wire parent is the L1 session id must still
    /// write L3 depth 2 when that spawn lands while the L2 overlay is open.
    /// Parallel L2 coordinators keep depth 1 when the overlay is closed.
    #[test]
    fn l1_addressed_spawn_with_wire_parent_equal_to_l1_session_id_writes_l3_depth() {
        const OWED: &str = "L1-addressed spawn with wire parent equal to the L1 session id writes L3 depth 2 and does not push an L1 Subagent block.";
        let mut app = make_app_with_agent("l1-session");
        seed_l1_context(&mut app);
        assert!(handle(
            make_ext_session_notification(
                "l1-session",
                spawned("l1-session", "l2-a", "Coordinate A"),
            ),
            &mut app,
        ));
        {
            let l1 = app.agents.get_mut(&AgentId(0)).expect("L1 session");
            let l2 = l1
                .subagent_sessions
                .get("l2-a")
                .expect("L2-A must exist before the L1-parented L3 spawn");
            assert_eq!(
                l2.attempt.depth,
                Some(1),
                "{OWED} L2-A spawn with parent l1-session must stay depth 1, got {:?}.",
                l2.attempt.depth
            );
            assert!(
                l1_scrollback_has_subagent_child(l1, "l2-a"),
                "{OWED} L2-A must still get an L1 Subagent block."
            );
            l1.open_subagent_fullscreen("l2-a".to_owned());
            assert_eq!(
                l1.active_subagent.as_deref(),
                Some("l2-a"),
                "{OWED} L2 overlay must be open so the L1-parented spawn is the L3 of that L2."
            );
        }
        let _ = handle(
            make_ext_session_notification("l1-session", spawned("l1-session", "l3-a", "Prove A")),
            &mut app,
        );
        let l1 = app.agents.get(&AgentId(0)).expect("L1 session");
        assert!(
            !l1_scrollback_has_subagent_child(l1, "l3-a"),
            "{OWED} L1-addressed L3 spawn with wire parent l1-session still pushed an L1 Subagent block for l3-a."
        );
        let attempt = &l1
            .subagent_sessions
            .get("l3-a")
            .expect("the L1-addressed L3 spawn must register a row on the L1 session")
            .attempt;
        assert_eq!(
            attempt.depth,
            Some(2),
            "{OWED} L1-addressed spawn with wire parent l1-session left depth {:?}.",
            attempt.depth
        );
        assert_eq!(
            attempt.parent_session_id.as_deref(),
            Some("l2-a"),
            "{OWED} L3 parent must be the open L2, got {:?}.",
            attempt.parent_session_id
        );
    }
}

#[cfg(test)]
mod pooled_auth_p0_376_tests {
    use super::super::tests::make_session;
    use super::apply_retry_state;
    use crate::scrollback::block::RenderBlock;
    use crate::scrollback::blocks::SessionEvent;
    use crate::scrollback::state::ScrollbackState;
    use xai_grok_shell::extensions::notification::RetryState;

    const POOL_OUT: &str = "Every pool slot is out (7 of 7; last: exhausted). Wait for a limit to reset, or sign in to a pool slot again with grok-oss login --pool.";

    /// GitHub #376: RetryState::Failed { error_type: api, pool-out } must not
    /// push a Server error session event.
    #[test]
    fn apply_retry_state_pooled_auth_p0_376_pool_out_failed_does_not_push_server_error() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".to_string(),
                message: POOL_OUT.to_string(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        let dump: String = (0..scrollback.len())
            .filter_map(|i| {
                let entry = scrollback.get(i)?;
                match &entry.block {
                    RenderBlock::SessionEvent(ev) => Some(format!("{:?}", ev.event)),
                    other => Some(format!("{other:?}")),
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !dump.contains("Server error"),
            "RetryState::Failed pool-out must not push a Server error session event, got: {dump}"
        );
        assert!(
            !dump.contains("Something went wrong on our side"),
            "RetryState::Failed pool-out must not mask as a 5xx server error, got: {dump}"
        );
        assert!(
            !dump.contains("/login"),
            "must not tell Operator to /login: {dump}"
        );
        for i in 0..scrollback.len() {
            if let Some(RenderBlock::SessionEvent(ev)) = scrollback.get(i).map(|e| &e.block)
                && let SessionEvent::RequestFailed {
                    headline, detail, ..
                } = &ev.event
            {
                assert!(
                    !headline.contains("Server error"),
                    "headline must not be Server error: {headline}"
                );
                assert!(
                    !detail.contains("Something went wrong on our side"),
                    "detail must not be 5xx copy: {detail}"
                );
            }
        }
    }
}
