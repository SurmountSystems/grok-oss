//! grok-build's L5 wiring onto the shared full-replace engine (`xai_grok_compaction::code_compaction`).
//!
//! The shared engine drives the loop: sample, retry, then classify the result as degenerate or failed.
//! The loop lives in [`sample_full_replace_summary`](xai_grok_compaction::sample_full_replace_summary).
//! This module adapts grok-build's transport and telemetry to the engine's two traits: [`ShellCompactionSampler`] and [`ShellFullReplaceObserver`].
//!
//! The **input ladder** (verbatim, then fitted, then lossy) and auto-compaction suppression stay in L5 (`compaction.rs`).
//! Both are driven by the `context_overflow` / `deterministic` flags on [`FullReplaceError`](xai_grok_compaction::FullReplaceError).

use std::sync::Mutex;
use std::time::Duration;

use agent_client_protocol::v1::schema as acp;
use async_trait::async_trait;
use xai_grok_compaction::{
    CompactionPrompt, CompactionSampleError, CompactionSampler, FullReplaceAttemptOutcome,
    FullReplaceObserver, LlmCompactionOutput,
};
use xai_grok_sampler::SamplerConfig as SamplingConfig;
use xai_grok_sampler::pool_failover::{PoolFailure, PooledStep};
use xai_grok_sampling_types::{ConversationItem, HostedTool, ReasoningEffort, ToolSpec};
use xai_grok_telemetry::events::{CompactionRetryDegraded, CompactionTrigger};

use xai_chat_state::compaction_utils::{
    CompactionAttempt, MAX_CAPTURED_SUMMARY_CHARS, bound_captured_output,
};

use crate::sampling::Client as OaiCompatClient;
use crate::sampling::error::acp_error_message;
use crate::session::helpers::prepared_compaction_history::{
    PreparedCompactionHistory, build_compaction_chat_history,
};
use crate::session::helpers::session_compact::{
    COMPACT_FAILED_PREFIX, CompactFailure, CompactOutput, generate_session_compact,
};

#[derive(Default)]
struct SamplerState {
    last_success: Option<CompactOutput>,
    last_attempted_items: Option<Vec<ConversationItem>>,
}

impl SamplerState {
    fn record_attempt(&mut self, history: &PreparedCompactionHistory) {
        self.last_attempted_items = Some(history.items.clone());
    }
}

/// Wraps `generate_session_compact` as the shared engine's [`CompactionSampler`] for grok-build's full-replace pass.
/// Holds the per-call request context the trait call does not carry (tools, client, session, config).
/// The engine's prompt equals what [`build_compaction_chat_history`] appends, and the short-prompt harness needs a variant the engine can't produce.
pub(crate) struct ShellCompactionSampler {
    use_short_prompt: bool,
    user_context: Option<String>,
    tools: Vec<ToolSpec>,
    hosted_tools: Vec<HostedTool>,
    compaction_tool_tokens: u64,
    session_id: acp::SessionId,
    /// Per-chunk idle timeout forwarded to `generate_session_compact`.
    /// A stalled summarizer stream (no model-output chunk for this long) fails instead of hanging.
    idle_timeout: Duration,
    /// Wall-clock budget (secs) forwarded to `generate_session_compact` as the cap on runaway reasoning; `0` disables it.
    wall_clock_budget_secs: u64,
    tool_choice: crate::util::config::CompactionToolChoice,
    cancel: tokio_util::sync::CancellationToken,
    client: Mutex<OaiCompatClient>,
    sampling_config: Mutex<SamplingConfig>,
    state: Mutex<SamplerState>,
}

impl ShellCompactionSampler {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        use_short_prompt: bool,
        user_context: Option<String>,
        tools: Vec<ToolSpec>,
        hosted_tools: Vec<HostedTool>,
        compaction_tool_tokens: u64,
        client: OaiCompatClient,
        session_id: acp::SessionId,
        sampling_config: SamplingConfig,
        idle_timeout: Duration,
        wall_clock_budget_secs: u64,
        tool_choice: crate::util::config::CompactionToolChoice,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Self {
        Self {
            use_short_prompt,
            user_context,
            tools,
            hosted_tools,
            compaction_tool_tokens,
            session_id,
            idle_timeout,
            wall_clock_budget_secs,
            tool_choice,
            cancel,
            client: Mutex::new(client),
            sampling_config: Mutex::new(sampling_config),
            state: Mutex::new(SamplerState::default()),
        }
    }

    pub(crate) fn take_last_success(&self) -> Option<CompactOutput> {
        self.state.lock().unwrap().last_success.take()
    }

    /// Take the exact image-budgeted items from the latest transport attempt.
    pub(crate) fn take_last_attempted_items(&self) -> Option<Vec<ConversationItem>> {
        self.state.lock().unwrap().last_attempted_items.take()
    }

    /// Test-visible live compact `reasoning_effort` (session Mutex).
    #[cfg(test)]
    pub(crate) fn test_reasoning_effort(&self) -> Option<xai_grok_sampling_types::ReasoningEffort> {
        self.sampling_config.lock().unwrap().reasoning_effort
    }

    /// Test-visible live compact `api_key` after pooled hop (session Mutex).
    #[cfg(test)]
    pub(crate) fn test_api_key(&self) -> Option<String> {
        self.sampling_config.lock().unwrap().api_key.clone()
    }
}

#[async_trait]
impl CompactionSampler for ShellCompactionSampler {
    type Item = ConversationItem;

    async fn sample_compaction(
        &self,
        turns: &[ConversationItem],
        _prompt: &CompactionPrompt,
        _timeout: Duration,
    ) -> Result<LlmCompactionOutput, CompactionSampleError> {
        // Append the harness-selected summarization prompt as the final user message (compat short vs structured grok-build)
        // The shared engine's `_prompt` is ignored (see the struct doc)
        let max_request_bytes = self.sampling_config.lock().unwrap().max_request_bytes;
        let chat_history = build_compaction_chat_history(
            turns.to_vec(),
            self.user_context.as_deref(),
            self.use_short_prompt,
            max_request_bytes,
            self.compaction_tool_tokens,
        );
        self.state.lock().unwrap().record_attempt(&chat_history);

        let (client, sampling_config) = {
            (
                self.client.lock().unwrap().clone(),
                self.sampling_config.lock().unwrap().clone(),
            )
        };
        match self
            .generate(chat_history, client.clone(), &sampling_config)
            .await
        {
            Ok(output) => {
                self.maybe_step_down_after_empty(output.content.chars().count() as u64, None);
                Ok(self.stash_success(output))
            }
            Err(failure) => {
                log_compact_attempt(
                    "compact attempt failure",
                    &self.session_id,
                    &sampling_config,
                );
                self.maybe_step_down_after_empty(0, Some(&failure));
                let mut cfg = sampling_config;
                let mut hopped = client;
                let next = if let Some(fresh) = self.try_pool_hop(&mut cfg, &failure).await {
                    Some(fresh)
                } else if self.try_credit_hop(&mut cfg, &mut hopped, &failure) {
                    Some(hopped)
                } else {
                    None
                };
                match next {
                    Some(next_client) => {
                        self.retry_compact_generate(turns, &cfg, next_client).await
                    }
                    None => Err(compact_failure_to_sample_error(failure)),
                }
            }
        }
    }
}

impl ShellCompactionSampler {
    fn stash_success(&self, output: CompactOutput) -> LlmCompactionOutput {
        let response = output.content.clone();
        self.state.lock().unwrap().last_success = Some(output);
        LlmCompactionOutput {
            response,
            thinking: String::new(),
        }
    }

    async fn generate(
        &self,
        chat_history: PreparedCompactionHistory,
        client: OaiCompatClient,
        sampling_config: &SamplingConfig,
    ) -> Result<CompactOutput, CompactFailure> {
        log_compact_attempt("compact attempt start", &self.session_id, sampling_config);
        generate_session_compact(
            chat_history,
            self.compaction_tool_tokens,
            self.tools.clone(),
            self.hosted_tools.clone(),
            client,
            self.session_id.clone(),
            sampling_config,
            self.idle_timeout,
            self.wall_clock_budget_secs,
            self.tool_choice,
            &self.cancel,
        )
        .await
    }

    async fn retry_compact_generate(
        &self,
        turns: &[ConversationItem],
        cfg: &SamplingConfig,
        client: OaiCompatClient,
    ) -> Result<LlmCompactionOutput, CompactionSampleError> {
        let retry_history = build_compaction_chat_history(
            turns.to_vec(),
            self.user_context.as_deref(),
            self.use_short_prompt,
            cfg.max_request_bytes,
            self.compaction_tool_tokens,
        );
        self.state.lock().unwrap().record_attempt(&retry_history);
        match self.generate(retry_history, client, cfg).await {
            Ok(output) => {
                self.maybe_step_down_after_empty(output.content.chars().count() as u64, None);
                Ok(self.stash_success(output))
            }
            Err(second) => {
                log_compact_attempt("compact attempt failure", &self.session_id, cfg);
                self.maybe_step_down_after_empty(0, Some(&second));
                Err(compact_failure_to_sample_error(second))
            }
        }
    }

    /// HTTP 500 (`ServerError`), 429 (`RateLimited`), and 401 (`AuthRejected`).
    /// HTTP 502 is not hop-eligible. 402 stays on credit rotate.
    async fn try_pool_hop(
        &self,
        cfg: &mut SamplingConfig,
        failure: &CompactFailure,
    ) -> Option<OaiCompatClient> {
        let err = compact_failure_to_pool_sampling_error(failure)?;
        match xai_grok_sampler::pool_failover::classify_pool_failure(&err) {
            Some(PoolFailure::ServerError)
            | Some(PoolFailure::RateLimited)
            | Some(PoolFailure::AuthRejected) => {}
            _ => return None,
        }
        match xai_grok_sampler::pool_failover::handle_pooled_failure(cfg, &err).await {
            PooledStep::Retry { reason } => {
                match xai_grok_sampler::SamplingClient::new(cfg.clone()) {
                    Ok(fresh) => {
                        tracing::info!(
                            hop = %reason,
                            "compaction sampler hopped after pooled failure"
                        );
                        *self.client.lock().unwrap() = fresh.clone();
                        *self.sampling_config.lock().unwrap() = cfg.clone();
                        log_compact_hop(&self.session_id, cfg);
                        Some(fresh)
                    }
                    Err(e) => {
                        tracing::warn!(
                            error = %e,
                            "failed to rebuild sampling client after compact pool hop"
                        );
                        None
                    }
                }
            }
            _ => None,
        }
    }

    fn try_credit_hop(
        &self,
        cfg: &mut SamplingConfig,
        client: &mut OaiCompatClient,
        failure: &CompactFailure,
    ) -> bool {
        if !compact_failure_is_credit(failure) {
            return false;
        }
        match xai_grok_sampler::rotate_sampling_client_after_credit_exhaust(cfg, client) {
            Some(reason) => {
                tracing::info!(
                    hop = %reason,
                    "compaction sampler hopped after credit/payment-required response"
                );
                *self.client.lock().unwrap() = client.clone();
                *self.sampling_config.lock().unwrap() = cfg.clone();
                log_compact_hop(&self.session_id, cfg);
                true
            }
            None => false,
        }
    }

    /// Empty compact (`summary_chars == 0`) with a wall-clock runaway steps
    /// `Max -> Xhigh -> High -> Medium -> Low`. `Low`, `Minimal`, and `None` stay.
    fn maybe_step_down_after_empty(&self, summary_chars: u64, failure: Option<&CompactFailure>) {
        if summary_chars != 0 {
            return;
        }
        let runaway = failure.is_some_and(compact_failure_is_runaway);
        if !runaway && self.wall_clock_budget_secs == 0 {
            return;
        }
        let mut cfg = self.sampling_config.lock().unwrap();
        cfg.reasoning_effort = step_down_reasoning_effort(cfg.reasoning_effort);
    }
}

fn compact_failure_is_credit(failure: &CompactFailure) -> bool {
    match failure {
        CompactFailure::Cancelled => false,
        // Size overflow steps the input ladder. It is not a credit hop.
        CompactFailure::Overflow(_) => false,
        CompactFailure::Deterministic(err) | CompactFailure::Transient(err) => {
            // Fail-open: bare "Payment Required" without HTTP 402 (or 400/403/429
            // plus credit wording) must not hop. 5xx / Bad Gateway still does not.
            xai_grok_sampling_types::is_credit_exhausted_compact_wrap(&acp_error_message(err))
        }
    }
}

fn compact_failure_message(failure: &CompactFailure) -> Option<String> {
    match failure {
        CompactFailure::Cancelled => None,
        CompactFailure::Overflow(err)
        | CompactFailure::Deterministic(err)
        | CompactFailure::Transient(err) => Some(acp_error_message(err)),
    }
}

fn compact_failure_is_runaway(failure: &CompactFailure) -> bool {
    compact_failure_message(failure).is_some_and(|msg| {
        msg.contains("runaway generation") || msg.contains("exceeded wall-clock budget")
    })
}

/// Reconstruct a `SamplingError` so `classify_pool_failure` can see 500/429/401.
/// HTTP 502 parses as 502 and is not hop-eligible.
fn compact_failure_to_pool_sampling_error(
    failure: &CompactFailure,
) -> Option<crate::sampling::SamplingError> {
    let message = compact_failure_message(failure)?;
    let code = compact_wrap_http_status(&message)?;
    let status = reqwest::StatusCode::from_u16(code).ok()?;
    Some(crate::sampling::SamplingError::Api {
        status,
        message,
        model_metadata: None,
        retry_after_secs: None,
        should_retry: None,
        error_code: None,
    })
}

fn compact_wrap_http_status(message: &str) -> Option<u16> {
    let lower = message.to_ascii_lowercase();
    for needle in ["status ", "unauthorized (", "http "] {
        if let Some(idx) = lower.find(needle)
            && let Some(code) = lower
                .get(idx + needle.len()..)
                .and_then(leading_http_status)
        {
            return Some(code);
        }
    }
    None
}

fn leading_http_status(s: &str) -> Option<u16> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let code = s.get(..end)?.parse::<u16>().ok()?;
    (400..600).contains(&code).then_some(code)
}

fn step_down_reasoning_effort(effort: Option<ReasoningEffort>) -> Option<ReasoningEffort> {
    match effort {
        Some(ReasoningEffort::Max) => Some(ReasoningEffort::Xhigh),
        Some(ReasoningEffort::Xhigh) => Some(ReasoningEffort::High),
        Some(ReasoningEffort::High) => Some(ReasoningEffort::Medium),
        Some(ReasoningEffort::Medium) => Some(ReasoningEffort::Low),
        other => other,
    }
}

fn compact_pool_log_ctx(config: &SamplingConfig) -> serde_json::Value {
    let active = config.api_key.as_deref().unwrap_or("").trim();
    let slots = config.auth_pool.len() as u64;
    let pool_slot = config
        .auth_pool
        .iter()
        .position(|entry| !active.is_empty() && entry.api_key.trim() == active)
        .map(|i| (i + 1) as u64);
    match pool_slot {
        Some(pool_slot) => serde_json::json!({
            "pool_slot": pool_slot,
            "slots": slots,
        }),
        None => serde_json::json!({ "slots": slots }),
    }
}

fn compact_hop_log_ctx(config: &SamplingConfig) -> serde_json::Value {
    let mut ctx = compact_pool_log_ctx(config);
    if let Some(obj) = ctx.as_object_mut()
        && let Some(slot) = obj.get("pool_slot").cloned()
    {
        obj.insert("to_slot".into(), slot);
    }
    ctx
}

fn log_compact_attempt(msg: &str, session_id: &acp::SessionId, config: &SamplingConfig) {
    xai_grok_telemetry::unified_log::info(
        msg,
        Some(session_id.0.as_ref()),
        Some(compact_pool_log_ctx(config)),
    );
}

fn log_compact_hop(session_id: &acp::SessionId, config: &SamplingConfig) {
    xai_grok_telemetry::unified_log::info(
        "compact hop",
        Some(session_id.0.as_ref()),
        Some(compact_hop_log_ctx(config)),
    );
}

/// Map grok-build's [`CompactFailure`] onto the shared engine's [`CompactionSampleError`].
/// `Overflow` maps to [`CompactionSampleError::ContextOverflow`] and sets
/// `context_overflow`. Transient (`Other`) is not overflow, so the engine
/// retries it.
/// Token-generation internals (`Internal error during token generation`)
/// stay `Other`; the sampler loop treats them as overflow-like for this
/// input so the L5 verbatim -> fitted -> lossy ladder can shrink instead of
/// retrying the same payload.
fn compact_failure_to_sample_error(failure: CompactFailure) -> CompactionSampleError {
    match failure {
        CompactFailure::Overflow(err) => {
            CompactionSampleError::ContextOverflow(acp_error_message(&err))
        }
        CompactFailure::Deterministic(err) => CompactionSampleError::Build(acp_error_message(&err)),
        CompactFailure::Transient(err) => {
            CompactionSampleError::Other(anyhow::anyhow!(acp_error_message(&err)))
        }
        CompactFailure::Cancelled => {
            CompactionSampleError::Build(acp_error_message(&CompactFailure::cancelled_error()))
        }
    }
}

#[cfg(test)]
#[path = "full_replace_compaction_tests.rs"]
mod tests;

/// Collected telemetry from a full-replace pass, drained by the L5 loop after the shared engine returns.
pub(crate) struct FullReplaceTelemetry {
    pub attempts: u32,
    pub attempt_details: Vec<CompactionAttempt>,
    pub degenerate_rejections: u32,
    pub transient_rejections: u32,
    pub deterministic_rejections: u32,
    /// Raw text of the last degenerate (rejected) summary, for the artifact.
    pub last_rejected_summary: Option<String>,
}

#[derive(Default)]
struct ObserverState {
    attempts: u32,
    attempt_details: Vec<CompactionAttempt>,
    degenerate_rejections: u32,
    transient_rejections: u32,
    deterministic_rejections: u32,
    last_rejected_summary: Option<String>,
    last_error_msg: Option<String>,
}

/// [`FullReplaceObserver`] that reproduces grok-build's per-attempt telemetry without the shared engine depending on a telemetry backend.
/// It records `CompactionAttempt` rows, rejection counters, the `CompactionRetryDegraded` event, and the warn/error tracing.
pub(crate) struct ShellFullReplaceObserver {
    trigger: CompactionTrigger,
    context_window: u64,
    compaction_id: String,
    session_id: String,
    estimated_input_tokens: u64,
    retry_delay_secs: u64,
    state: Mutex<ObserverState>,
}

impl ShellFullReplaceObserver {
    pub(crate) fn new(
        trigger: CompactionTrigger,
        context_window: u64,
        compaction_id: String,
        session_id: String,
        estimated_input_tokens: u64,
        retry_delay_secs: u64,
    ) -> Self {
        Self {
            trigger,
            context_window,
            compaction_id,
            session_id,
            estimated_input_tokens,
            retry_delay_secs,
            state: Mutex::new(ObserverState::default()),
        }
    }

    /// Cumulative number of attempts so far (across all input-ladder stages).
    /// Read mid-loop to label the `input_overflow` retry event.
    pub(crate) fn attempt_count(&self) -> u32 {
        self.state.lock().unwrap().attempts
    }

    /// Lets the L5 loop tell retries exhausted on degenerate summaries apart from retries exhausted on empty output.
    pub(crate) fn degenerate_seen(&self) -> bool {
        self.state.lock().unwrap().degenerate_rejections > 0
    }

    /// The most recent rendered error/diagnostic detail, for `last_error`.
    pub(crate) fn last_error_message(&self) -> Option<String> {
        self.state.lock().unwrap().last_error_msg.clone()
    }

    /// The cumulative attempt count spans all input-ladder stages because the same observer instance is shared across every per-stage call.
    pub(crate) fn into_telemetry(self) -> FullReplaceTelemetry {
        let s = self.state.into_inner().unwrap();
        FullReplaceTelemetry {
            attempts: s.attempts,
            attempt_details: s.attempt_details,
            degenerate_rejections: s.degenerate_rejections,
            transient_rejections: s.transient_rejections,
            deterministic_rejections: s.deterministic_rejections,
            last_rejected_summary: s.last_rejected_summary,
        }
    }
}

impl FullReplaceObserver for ShellFullReplaceObserver {
    fn on_attempt(&self, _attempt: u32, outcome: &FullReplaceAttemptOutcome<'_>) {
        let mut s = self.state.lock().unwrap();
        // The shared `attempt` resets per ladder stage; keep a cumulative count so artifact rows match the pre-migration numbering
        s.attempts += 1;
        let attempt = s.attempts;

        match outcome {
            FullReplaceAttemptOutcome::Success { summary } => {
                s.attempt_details.push(CompactionAttempt {
                    attempt,
                    outcome: "success".to_string(),
                    summary_chars: summary.chars().count() as u64,
                    summary: None,
                    error: None,
                });
            }
            FullReplaceAttemptOutcome::Degenerate {
                summary,
                will_retry,
            } => {
                s.degenerate_rejections += 1;
                let summary_chars = summary.chars().count();
                s.attempt_details.push(CompactionAttempt {
                    attempt,
                    outcome: "degenerate".to_string(),
                    summary_chars: summary_chars as u64,
                    summary: Some(bound_captured_output(summary, MAX_CAPTURED_SUMMARY_CHARS)),
                    error: None,
                });
                s.last_rejected_summary = Some((*summary).to_string());
                s.last_error_msg = Some(format!(
                    "{COMPACT_FAILED_PREFIX}degenerate summary \
                     ({summary_chars} chars for ~{} input tokens)",
                    self.estimated_input_tokens
                ));
                if *will_retry {
                    xai_grok_telemetry::session_ctx::log_event(CompactionRetryDegraded {
                        trigger: self.trigger,
                        reason: "degenerate_summary",
                        from_stage: None,
                        to_stage: None,
                        summary_chars: Some(summary_chars as u64),
                        attempt,
                        context_window: self.context_window,
                        compaction_id: self.compaction_id.clone(),
                    });
                    tracing::warn!(
                        session_id = %self.session_id,
                        attempt,
                        summary_chars,
                        estimated_input_tokens = self.estimated_input_tokens,
                        retry_delay_secs = self.retry_delay_secs,
                        "Compaction produced a degenerate summary, retrying in {} seconds...",
                        self.retry_delay_secs
                    );
                } else {
                    tracing::error!(
                        session_id = %self.session_id,
                        attempt,
                        summary_chars,
                        estimated_input_tokens = self.estimated_input_tokens,
                        "Compaction produced only degenerate summaries after max retries"
                    );
                }
            }
            FullReplaceAttemptOutcome::EmptyResponse { .. } => {
                // The shell reports an empty response as a transient error (`generate_session_compact` returns `Transient`)
                // It never reaches the shared `Ok("")` branch; handle defensively
                s.transient_rejections += 1;
                let msg = format!("{COMPACT_FAILED_PREFIX}model returned empty response");
                s.attempt_details.push(CompactionAttempt {
                    attempt,
                    outcome: "transient".to_string(),
                    summary_chars: 0,
                    summary: None,
                    error: Some(msg.clone()),
                });
                s.last_error_msg = Some(msg);
            }
            FullReplaceAttemptOutcome::Failure {
                message,
                deterministic,
                context_overflow,
                will_retry,
            } => {
                // A context overflow is recorded as a `deterministic` attempt (matching the pre-migration row)
                // It does NOT count toward `deterministic_rejections`; the L5 ladder steps down on it and tracks its `input_overflow_rejections`
                if *deterministic {
                    if !*context_overflow {
                        s.deterministic_rejections += 1;
                        tracing::error!(
                            session_id = %self.session_id,
                            attempt,
                            error = %message,
                            "Compaction failed (deterministic error class, no further retries)"
                        );
                    }
                    s.attempt_details.push(CompactionAttempt {
                        attempt,
                        outcome: "deterministic".to_string(),
                        summary_chars: 0,
                        summary: None,
                        error: Some((*message).to_string()),
                    });
                } else {
                    s.transient_rejections += 1;
                    s.attempt_details.push(CompactionAttempt {
                        attempt,
                        outcome: "transient".to_string(),
                        summary_chars: 0,
                        summary: None,
                        error: Some((*message).to_string()),
                    });
                    if *will_retry {
                        tracing::warn!(
                            session_id = %self.session_id,
                            attempt,
                            retry_delay_secs = self.retry_delay_secs,
                            error = %message,
                            "Compaction attempt {} failed, retrying in {} seconds...",
                            attempt,
                            self.retry_delay_secs
                        );
                    } else {
                        tracing::error!(
                            session_id = %self.session_id,
                            attempt,
                            error = %message,
                            "Compaction failed after max retries"
                        );
                    }
                }
                s.last_error_msg = Some((*message).to_string());
            }
        }
    }
}
