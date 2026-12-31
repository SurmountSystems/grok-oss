//! Applies a model switch to a session, the ungated path.
//! `set_session_model` enforces the `allowed_models` gate before delegating here.
//! Internal callers (`new_session`, `load_session`) call `apply` directly.
use crate::agent::config;
use crate::agent::mvp_agent::{
    MvpAgent, agent_name_after_model_switch, harnesses_are_compatible, resolve_required_agent_type,
};
use crate::sampling::{ApiBackend, EffortTarget};
use crate::session::SessionCommand;
pub(crate) use crate::session::SwitchContextWindow;
use agent_client_protocol::v1::schema as acp;
use std::num::NonZeroU64;
use tokio::sync::oneshot;
use xai_grok_sampling_types::{AnthropicBlockedError, ReasoningEffort};
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigNotice {
    Send,
    Skip,
}
/// Catalog miss fallback used by `/model`, resume, retry, and apply.
/// Claude slugs must not seed Chat Completions.
pub(crate) fn fallback_model_entry_for_apply(
    slug: &str,
) -> Result<crate::agent::config::ModelEntry, AnthropicBlockedError> {
    config::reject_blocked_model_fields_for_send(Some(slug), None, None, None, None)?;
    Ok(crate::agent::config::ModelEntry::fallback(
        slug,
        &crate::agent::config::EndpointsConfig::default(),
    ))
}

/// Fail closed before switching to Messages, OpenCodeAcp, or OpenRouter.
/// Never hops to xAI Chat Completions or Gemini Neon.
fn require_non_spacexsi_before_switch(
    slug: &str,
    entry: Option<&crate::agent::config::ModelEntry>,
) -> Result<(), acp::Error> {
    require_non_spacexsi_for_openrouter_switch_slug(slug)?;
    let Some(entry) = entry else {
        return Ok(());
    };
    require_non_spacexsi_for_switch_backend(&entry.info().api_backend)?;
    if crate::auth::openrouter::is_openrouter_base_url(&entry.info().base_url)
        || entry
            .api_base_url
            .as_deref()
            .is_some_and(crate::auth::openrouter::is_openrouter_base_url)
    {
        require_non_spacexsi_for_openrouter_switch()?;
    }
    if let Some(id) = entry.info().id.as_deref() {
        require_non_spacexsi_for_openrouter_switch_slug(id)?;
    }
    require_non_spacexsi_for_openrouter_switch_slug(&entry.info().model)
}

fn require_non_spacexsi_for_switch_backend(backend: &ApiBackend) -> Result<(), acp::Error> {
    match backend {
        ApiBackend::ChatCompletions | ApiBackend::Responses => Ok(()),
        #[cfg(feature = "anthropic")]
        ApiBackend::Messages => xai_grok_config_types::require_non_spacexsi_feature(
            xai_grok_config_types::NonSpaceXsiFeature::Anthropic,
        )
        .map_err(config::non_spacexsi_disabled_to_acp),
        #[cfg(feature = "google")]
        ApiBackend::OpenCodeAcp => xai_grok_config_types::require_non_spacexsi_feature(
            xai_grok_config_types::NonSpaceXsiFeature::Google,
        )
        .map_err(config::non_spacexsi_disabled_to_acp),
    }
}

fn require_non_spacexsi_for_openrouter_switch_slug(slug: &str) -> Result<(), acp::Error> {
    let id = slug.trim();
    let is_openrouter = id
        .eq_ignore_ascii_case(crate::auth::openrouter::OPENROUTER_GROK_45_CATALOG_ID)
        || id.to_ascii_lowercase().starts_with("openrouter-");
    match is_openrouter {
        false => Ok(()),
        #[cfg(feature = "openrouter")]
        true => require_non_spacexsi_for_openrouter_switch(),
        #[cfg(not(feature = "openrouter"))]
        true => require_non_spacexsi_for_openrouter_switch(),
    }
}

fn require_non_spacexsi_for_openrouter_switch() -> Result<(), acp::Error> {
    // Compiled-in still needs grok-oss.toml on. Compiled-out returns CompiledOut.
    xai_grok_config_types::require_non_spacexsi_feature(
        xai_grok_config_types::NonSpaceXsiFeature::OpenRouter,
    )
    .map_err(config::non_spacexsi_disabled_to_acp)
}

/// Catalog hit, a requested grok-4.7 id kept when the catalog omits it, or a
/// seeded non-`grok-*` slug kept on Chat Completions.
/// Other missing `grok-*` slugs do not take that seeded fallback.
pub(crate) fn model_entry_for_apply(
    agent: &MvpAgent,
    model_id: &acp::SessionModeId,
) -> Result<crate::agent::config::ModelEntry, acp::Error> {
    let raw = model_id.0.as_ref();
    config::reject_blocked_model_fields_for_send(Some(raw), None, None, None, None)
        .map_err(config::anthropic_blocked_to_acp)?;
    require_non_spacexsi_before_switch(raw, None)?;
    if let Ok(entry) = agent.resolve_model_id(model_id) {
        config::reject_blocked_model_entry_for_send(Some(raw), &entry)
            .map_err(config::anthropic_blocked_to_acp)?;
        require_non_spacexsi_before_switch(raw, Some(&entry))?;
        return Ok(entry);
    }
    if raw == "grok-4.7" {
        return Ok(crate::agent::config::ModelEntry::fallback(
            raw,
            &crate::agent::config::EndpointsConfig::default(),
        ));
    }
    if raw.starts_with("grok-") {
        return Err(acp::Error::invalid_params().data("unknown model id"));
    }
    fallback_model_entry_for_apply(raw).map_err(config::anthropic_blocked_to_acp)
}

/// How a model switch resolves the session's reasoning effort.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwitchEffort {
    /// Keep the session's current effort, revalidated for the new model (a plain user switch).
    Preserve,
    /// Use this effort; `None` falls back to the new model's default (session setup and restore).
    Set(Option<ReasoningEffort>),
}
/// Apply a model switch to a session (no gate; `set_session_model` gates first).
pub(crate) async fn apply(
    agent: &MvpAgent,
    args: acp::SetSessionModeRequest,
    effort: SwitchEffort,
    context_window: SwitchContextWindow,
    config_notice: ConfigNotice,
) -> Result<acp::SetSessionModeResponse, acp::Error> {
    tracing::info!("Received set session model request {args:?}");
    xai_grok_telemetry::unified_log::info(
        "model changed",
        Some(args.session_id.0.as_ref()),
        Some(serde_json::json!({"model": args.mode_id.0.as_ref()})),
    );
    tracing::debug!("session_session_model::mvp_agent: {:?}", &args);
    let acp::SetSessionModeRequest {
        session_id,
        mode_id,
        ..
    } = args;
    let model_id = mode_id;
    let handle = agent
        .session_handle_waiting_for_load(&session_id)
        .await
        .ok_or_else(|| acp::Error::invalid_params().data("unknown session id"))?;
    let _config_guard = agent.config_mutation_lock(&session_id).lock_owned().await;
    let handle = agent.resident_handle(&session_id).unwrap_or(handle);
    config::reject_blocked_model_fields_for_send(Some(model_id.0.as_ref()), None, None, None, None)
        .map_err(config::anthropic_blocked_to_acp)?;
    let model = model_entry_for_apply(agent, &model_id)?;
    config::reject_blocked_model_entry_for_send(Some(model_id.0.as_ref()), &model)
        .map_err(config::anthropic_blocked_to_acp)?;
    require_non_spacexsi_before_switch(model_id.0.as_ref(), Some(&model))?;
    let use_concise = model.info().use_concise;
    let session_default = handle
        .session_default_agent_profile
        .as_deref()
        .unwrap_or(&handle.agent_name);
    let required_agent_type =
        resolve_required_agent_type(Some(model.info().agent_type.as_str()), session_default);
    let previous_model_id = handle.model_id.0.clone();
    let is_family_switch = {
        let models = agent.models_manager.models();
        let old_family = config::find_model_by_id(&models, &previous_model_id)
            .and_then(|e| e.info.model_family.as_deref());
        matches!(
            (old_family, model.info().model_family.as_deref()),
            (Some(a), Some(b)) if a != b
        )
    };
    let mut pending_rebuild_definition: Option<xai_grok_agent::AgentDefinition> = None;
    {
        let required = &required_agent_type;
        let turn_count = handle
            .signals_handle
            .snapshot()
            .await
            .map(|s| s.turn_count)
            .unwrap_or(0);
        let (agent_tx, agent_rx) = oneshot::channel();
        let _ = handle.cmd_tx.send(SessionCommand::GetActiveAgent {
            responds_to: agent_tx,
        });
        let active_agent_type = agent_rx.await.ok().flatten();
        let is_mismatch = active_agent_type
            .as_ref()
            .is_some_and(|active| !harnesses_are_compatible(active, required));
        tracing::info!(
            session_id = %session_id.0,
            model_id = %model_id.0,
            ?required_agent_type,
            ?active_agent_type,
            turn_count,
            is_mismatch,
            "set_session_model: agent type compatibility check"
        );
        if is_mismatch && turn_count > 0 {
            tracing::warn!(
                session_id = %session_id.0,
                model_id = %model_id.0,
                active_agent = ?active_agent_type,
                required_agent = %required,
                turn_count,
                "set_session_model: agent type mismatch rejected"
            );
            xai_grok_telemetry::session_ctx::log_event(xai_grok_telemetry::events::ModelSwitched {
                session_id: session_id.0.to_string(),
                previous_model_id: previous_model_id.to_string(),
                new_model_id: model_id.0.to_string(),
                success: false,
                error_code: Some(config::MODEL_SWITCH_INCOMPATIBLE_AGENT.to_string()),
                required_agent_type: Some(required.clone()),
                current_agent_type: active_agent_type.clone(),
            });
            let err_payload = config::ModelSwitchIncompatibleAgentError {
                code: config::MODEL_SWITCH_INCOMPATIBLE_AGENT.to_string(),
                active_agent_type: active_agent_type.unwrap_or_else(|| "unknown".to_owned()),
                required_agent_type: required.clone(),
                model_id: model_id.0.to_string(),
                suggestion: "start_new_session".to_string(),
            };
            return Err(err_payload.into_acp_error());
        }
        if is_mismatch && turn_count == 0 {
            let cwd = handle.tool_context.cwd.as_path();
            let resolved = xai_grok_agent::discovery::by_name_in_cwd_with_plugins(
                required,
                cwd,
                agent.plugin_registry_handle.snapshot().as_deref(),
            );
            match resolved {
                Some(def) => {
                    tracing::info!(
                        session_id = %session_id.0,
                        model_id = %model_id.0,
                        required_agent_type = %required,
                        agent_def_name = %def.name,
                        "set_session_model: zero-turn harness switch — queued agent rebuild"
                    );
                    pending_rebuild_definition = Some(def);
                }
                None => {
                    tracing::warn!(
                        session_id = %session_id.0,
                        model_id = %model_id.0,
                        required_agent_type = %required,
                        "set_session_model: zero-turn harness switch — could not resolve agent definition; proceeding with stale harness"
                    );
                }
            }
        }
    }
    let effective_effort = match effort {
        SwitchEffort::Set(explicit) => explicit,
        SwitchEffort::Preserve => handle
            .chat_state_handle
            .get_sampling_config()
            .await
            .and_then(|cfg| cfg.reasoning_effort),
    };
    let mut model_sampling =
        agent.prepare_sampling_config_for_model(&model, handle.origin_client.clone());
    agent.models_manager.apply_supported_effort(
        &mut model_sampling,
        effective_effort,
        &session_id,
        EffortTarget::ModelSwitch,
    );
    let applied_effort = model_sampling.reasoning_effort;
    let supported_context_windows: Vec<NonZeroU64> = std::iter::once(model.info().context_window)
        .chain(model.info().context_windows.iter().copied())
        .collect();
    let (new_threshold, new_threshold_tokens, system_prompt_label) = {
        let cfg = agent.cfg.borrow();
        (
            crate::util::config::resolve_auto_compact_threshold_percent(
                &cfg,
                model_sampling.model.as_str(),
                Some(model.info()),
            ),
            cfg.session.auto_compact_threshold_tokens,
            crate::util::config::resolve_system_prompt_label(
                &cfg,
                model_id.0.as_ref(),
                Some(model.info()),
            ),
        )
    };
    let gate_closed = !handle
        .gateway_enabled
        .load(std::sync::atomic::Ordering::Relaxed);
    let apply_prompt_override = !gate_closed;
    if gate_closed {
        tracing::info!(
            session_id = %session_id.0,
            model_id = %model_id.0,
            "set_session_model: gateway gate closed, prompt override suppressed"
        );
        pending_rebuild_definition = None;
    }
    let did_rebuild = if let Some(def) = pending_rebuild_definition {
        let (rebuild_tx, rebuild_rx) = oneshot::channel();
        let _ = handle
            .cmd_tx
            .send(SessionCommand::RebuildAgentForDefinition {
                definition: def,
                system_prompt_label: system_prompt_label.clone(),
                responds_to: rebuild_tx,
            });
        let rebuild_result = rebuild_rx
            .await
            .map_err(|_| acp::Error::internal_error().data("rebuild_agent: actor closed"))?;
        match rebuild_result {
            Ok(()) => true,
            Err(e) => {
                tracing::error!(
                    session_id = %session_id.0,
                    model_id = %model_id.0,
                    error = ?e,
                    "set_session_model: zero-turn harness rebuild failed; aborting model switch"
                );
                xai_grok_telemetry::session_ctx::log_event(
                    xai_grok_telemetry::events::ModelSwitched {
                        session_id: session_id.0.to_string(),
                        previous_model_id: previous_model_id.to_string(),
                        new_model_id: model_id.0.to_string(),
                        success: false,
                        error_code: Some(config::MODEL_SWITCH_REBUILD_FAILED.to_string()),
                        required_agent_type: Some(required_agent_type.clone()),
                        current_agent_type: None,
                    },
                );
                return Err(e);
            }
        }
    } else {
        false
    };
    let model_unchanged = previous_model_id == model_id.0;
    if let SwitchContextWindow::Set(Some(window)) = context_window {
        if supported_context_windows.contains(&window) {
            model_sampling.context_window = window.get();
        }
    }
    let _ = is_family_switch;
    let (tx, rx) = oneshot::channel();
    let _ = handle.cmd_tx.send(SessionCommand::SetSessionModel {
        sampling_config: Box::new(model_sampling),
        use_concise,
        apply_prompt_override,
        skip_prompt_rewrite: did_rebuild || model_unchanged,
        auto_compact_threshold_percent: new_threshold,
        auto_compact_threshold_tokens: new_threshold_tokens,
        responds_to: tx,
    });
    let updated_model = rx
        .await
        .map_err(|_| acp::Error::internal_error().data("failed to set session model"))?;
    agent.with_resident_mut(&session_id, |handle| {
        handle.model_id = model_id.clone();
        handle.reasoning_effort = applied_effort;
        handle.agent_name =
            agent_name_after_model_switch(did_rebuild, &required_agent_type, &handle.agent_name);
    });
    notify_model_changed(
        agent,
        &session_id,
        model_id.0.as_ref(),
        applied_effort.map(|eff| eff.to_string()),
        crate::session::handle::load_context_window_selection(&handle.context_window_selection)
            .map(NonZeroU64::get),
    );
    if config_notice == ConfigNotice::Send {
        notify_config_options(agent, &session_id).await;
    }
    xai_grok_telemetry::session_ctx::log_event(xai_grok_telemetry::events::ModelSwitched {
        session_id: session_id.0.to_string(),
        previous_model_id: previous_model_id.to_string(),
        new_model_id: model_id.0.to_string(),
        success: true,
        error_code: None,
        required_agent_type: Some(required_agent_type.clone()),
        current_agent_type: None,
    });
    if agent.cfg.borrow().mode != config::AgentMode::Leader {
        agent.models_manager.set_current_model_id(model_id.clone());
        agent
            .models_manager
            .set_current_reasoning_effort(applied_effort);
    }
    agent.sync_process_static_api_key(Some(model_id.0.as_ref()));
    Ok(acp::SetSessionModeResponse::new().meta(
        serde_json::json!({
            "model": updated_model,
        })
        .as_object()
        .cloned(),
    ))
}
/// Apply a reasoning-effort change to a session's current model, without a model switch (see [`SessionCommand::SetReasoningEffort`]).
/// `value_id` is the selector the client picked; it is resolved under the config lock so the level is validated against the model the effort will actually run on, and the command goes to that model's live actor even if a switch or reload landed while this request was blocked.
pub(crate) async fn apply_reasoning_effort(
    agent: &MvpAgent,
    session_id: acp::SessionId,
    value_id: &str,
    config_notice: ConfigNotice,
) -> Result<acp::SetSessionModeResponse, acp::Error> {
    let handle = agent
        .session_handle_waiting_for_load(&session_id)
        .await
        .ok_or_else(|| acp::Error::invalid_params().data("unknown session id"))?;
    let _config_guard = agent.config_mutation_lock(&session_id).lock_owned().await;
    let handle = agent.resident_handle(&session_id).unwrap_or(handle);
    let model_id = handle.model_id.clone();
    let effort = agent
        .resolve_reasoning_effort_value(&session_id, &model_id, value_id)
        .ok_or_else(|| acp::Error::invalid_params().data("unknown reasoning_effort value"))?;
    let (tx, rx) = oneshot::channel();
    let _ = handle.cmd_tx.send(SessionCommand::SetReasoningEffort {
        effort,
        responds_to: tx,
    });
    rx.await
        .map_err(|_| acp::Error::internal_error().data("failed to set reasoning effort"))??;
    agent.with_resident_mut(&session_id, |handle| {
        handle.reasoning_effort = Some(effort);
    });
    notify_model_changed(
        agent,
        &session_id,
        model_id.0.as_ref(),
        Some(effort.to_string()),
        crate::session::handle::load_context_window_selection(&handle.context_window_selection)
            .map(NonZeroU64::get),
    );
    if config_notice == ConfigNotice::Send {
        notify_config_options(agent, &session_id).await;
    }
    if agent.cfg.borrow().mode != config::AgentMode::Leader {
        agent
            .models_manager
            .set_current_reasoning_effort(Some(effort));
    }
    Ok(acp::SetSessionModeResponse::new().meta(
        serde_json::json!({ "model" : model_id.0.as_ref() })
            .as_object()
            .cloned(),
    ))
}
fn notify_model_changed(
    agent: &MvpAgent,
    session_id: &acp::SessionId,
    model_id: &str,
    reasoning_effort: Option<String>,
    context_window_selection: Option<u64>,
) {
    let notification = crate::extensions::notification::SessionNotification {
        session_id: session_id.clone(),
        update: crate::extensions::notification::SessionUpdate::model_changed(
            model_id,
            reasoning_effort,
            context_window_selection,
        ),
        meta: None,
    };
    if let Ok(params) = serde_json::value::to_raw_value(&notification) {
        agent
            .gateway
            .forward_fire_and_forget(acp::ExtNotification::new(
                "x.ai/session_notification",
                params.into(),
            ));
    }
}
async fn notify_config_options(agent: &MvpAgent, session_id: &acp::SessionId) {
    let options = agent.acp_config_options_for_session(session_id).await;
    agent
        .gateway
        .forward_fire_and_forget(acp::SessionNotification::new(
            session_id.clone(),
            acp::SessionUpdate::ConfigOptionUpdate(acp::ConfigOptionUpdate::new(options)),
        ));
}

#[cfg(test)]
#[path = "model_switch_anthropic_block_tests.rs"]
mod anthropic_block_send_tests;
