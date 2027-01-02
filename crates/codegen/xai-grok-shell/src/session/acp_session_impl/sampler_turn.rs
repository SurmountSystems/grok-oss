//! Sampler-turn pipeline for `SessionActor`: tool definitions, model auth facts/gates and retry, and sampler config reconstruction.
//! It also covers sampling-failure recovery and per-response usage recording.

use super::*;
use crate::session::persistence::{PersistedAgent, PersistenceMsg};
use xai_grok_login::backend::{ActiveAuthBackend, AuthBackend};
use xai_grok_sampler::MAX_RETRIES_AFTER_STREAMED_OUTPUT;
use xai_grok_telemetry::region;
use xai_grok_telemetry::region::Parent;

const CLASSIFIER_REQUEST_TOKEN_RESERVE: u64 = 16_384;

fn classifier_request_fits_context(input_tokens: u64, context_window: u64) -> bool {
    input_tokens <= context_window.saturating_sub(CLASSIFIER_REQUEST_TOKEN_RESERVE)
}

/// Per-prompt cap on the Length tool-call salvage streak. Matches the agent implementation's `MAX_RETRY_ITERATIONS`.
pub(super) const MAX_OUTPUT_TOKEN_LIMIT_RETRIES: u32 = 5;

/// Resubmits per sampling step: automates the manual "Continue" that revives dead sessions.
pub(super) const MAX_TRANSIENT_TURN_RETRIES: u32 = 3;

/// Cumulative resubmit cap for the whole prompt.
/// Long agentic prompts re-earn the per-step budget every successful sample, so without this a partial outage multiplies retries by round count.
/// Auto-recovery, stop-hook continuations, and the goal loop re-enter `process_conversation_turn` within one prompt and would reset a local.
pub(super) const MAX_TRANSIENT_RETRIES_PER_PROMPT: u32 = 10;

/// Floor of the per-episode wall clock; `transient_retry_window` is the effective bound.
pub(super) const TRANSIENT_RETRY_WINDOW_FLOOR: std::time::Duration =
    std::time::Duration::from_secs(10 * 60);

/// GitHub #360: a reasoning-only main L1 stall must end before sixteen minutes.
/// GitHub #372 hops at 180s inside this wall. Fifteen minutes absorbs capture Instant skew
/// versus the sixteen-minute named test's server Instant.
const REASONING_ONLY_STALL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Checked at each failure; a stalled retry burns a detector cycle, so `2 * idle_timeout` keeps at least two admissible.
pub(super) fn transient_retry_window(idle_timeout: std::time::Duration) -> std::time::Duration {
    TRANSIENT_RETRY_WINDOW_FLOOR.max(idle_timeout.saturating_mul(2))
}

/// Turn-loop retry state for the transient arm.
/// The window is evaluated at failure time (`tokio::time::Instant` so paused-clock tests can drive it).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TransientRetryState {
    /// Resubmits used this sampling step (resets on success/compaction).
    pub(crate) step_attempts: u32,
    /// Resubmits used across the whole prompt (never resets mid-prompt).
    pub(crate) prompt_attempts: u32,
    /// First transient failure of the current recovery episode (`None` until one happens; cleared on success).
    pub(crate) episode_start: Option<tokio::time::Instant>,
    pub(crate) enabled: bool,
    /// True once this prompt has streamed reasoning or assistant text.
    pub(crate) streamed_output: bool,
    /// Combined inner+outer mid-stream retries after streamed output (5-cap).
    pub(crate) mid_stream_retries: u32,
}

/// Ceiling shown to the user (`Retrying (N/M)`): attempts used this step plus whatever further attempts both remaining budgets allow.
pub(super) fn transient_display_ceiling(step_attempts: u32, prompt_attempts: u32) -> u32 {
    step_attempts
        + MAX_TRANSIENT_TURN_RETRIES
            .saturating_sub(step_attempts)
            .min(MAX_TRANSIENT_RETRIES_PER_PROMPT.saturating_sub(prompt_attempts))
}

impl TransientRetryState {
    fn post_output_cap_exhausted(&self) -> bool {
        self.streamed_output && self.mid_stream_retries >= MAX_RETRIES_AFTER_STREAMED_OUTPUT
    }

    fn budget_remaining(&self, window: std::time::Duration) -> bool {
        if !self.episode_start.is_none_or(|s| s.elapsed() < window) {
            return false;
        }
        if self.prompt_attempts >= MAX_TRANSIENT_RETRIES_PER_PROMPT {
            return false;
        }
        if self.streamed_output {
            return self.mid_stream_retries < MAX_RETRIES_AFTER_STREAMED_OUTPUT;
        }
        self.step_attempts < MAX_TRANSIENT_TURN_RETRIES
    }

    fn overlay_live_streamed(mut self, streamed_output: bool, mid_stream_retries: u32) -> Self {
        if streamed_output {
            self.streamed_output = true;
            self.mid_stream_retries = self.mid_stream_retries.max(mid_stream_retries);
        }
        self
    }
}

fn capture_slot_has_output(
    reasoning: &str,
    response: &str,
    reasoning_chunks: u32,
    text_chunks: u32,
) -> bool {
    !reasoning.is_empty() || !response.is_empty() || reasoning_chunks > 0 || text_chunks > 0
}

impl SessionActor {
    /// Streamed reasoning/text plus inner attempt count from the live capture.
    /// Combined mid-stream retries share [`MAX_RETRIES_AFTER_STREAMED_OUTPUT`].
    fn live_streamed_retry_fields(&self) -> (bool, u32) {
        let cap = self.streaming_turn_capture.lock();
        let streamed = capture_slot_has_output(
            &cap.reasoning_text,
            &cap.response_text,
            cap.reasoning_chunks,
            cap.text_chunks,
        ) || cap.segments.iter().any(|segment| {
            capture_slot_has_output(
                &segment.reasoning_text,
                &segment.response_text,
                segment.reasoning_chunks,
                segment.text_chunks,
            )
        });
        let mid_stream_retries = if streamed { cap.attempt_count } else { 0 };
        (streamed, mid_stream_retries)
    }

    /// Turn-loop retry state: prompt counters plus live streamed-output tracking.
    /// Callers must not fill `streamed_output` / `mid_stream_retries` with `Default`.
    pub(crate) fn transient_retry_state(
        &self,
        step_attempts: u32,
        enabled: bool,
    ) -> TransientRetryState {
        let (streamed_output, mid_stream_retries) = self.live_streamed_retry_fields();
        TransientRetryState {
            step_attempts,
            prompt_attempts: self.transient_retries_prompt_total.get(),
            episode_start: self.transient_episode_start.get(),
            enabled,
            streamed_output,
            mid_stream_retries,
        }
    }
}

/// Slower than the sampler's ladder (already spent).
/// Jittered at the sleep site: idle timeouts skip the sampler's jitter and fire in lockstep.
pub(super) const TRANSIENT_TURN_RETRY_BACKOFF: [std::time::Duration; 3] = [
    std::time::Duration::from_secs(2),
    std::time::Duration::from_secs(10),
    std::time::Duration::from_secs(30),
];

const _: () = assert!(MAX_TRANSIENT_TURN_RETRIES as usize == TRANSIENT_TURN_RETRY_BACKOFF.len());

/// Delay before resubmit `attempts_used + 1`, clamped to the last rung.
pub(super) fn transient_backoff_delay(attempts_used: u32) -> std::time::Duration {
    TRANSIENT_TURN_RETRY_BACKOFF
        .get(attempts_used as usize)
        .or(TRANSIENT_TURN_RETRY_BACKOFF.last())
        .copied()
        .unwrap_or(std::time::Duration::from_secs(30))
}

/// Stream stalls (never retried internally), transport errors, retryable 5xx.
/// Vetoes mirror `is_retry_vetoed`. Status-less `Api` fails closed; other kinds keep their dedicated recovery or terminal path.
/// GitHub #360 treated a 15-minute reasoning-only idle (`SILENT_REASONING_IDLE`) as
/// terminal. GitHub #372: the live cap is shorter and retry-eligible via
/// [`transient_retry_eligible`]; bounded retries hop another pool slot. Terminal
/// only after those retries are exhausted. 3600s text-stream idle is not this cap.
fn silent_reasoning_idle_timeout(error: &xai_grok_sampler::SamplingErrorInfo) -> bool {
    use xai_grok_sampler::SamplingErrorKind;
    if error.kind != SamplingErrorKind::IdleTimeout {
        return false;
    }
    let cap = xai_grok_sampler::stream::SILENT_REASONING_IDLE.as_secs();
    let message = error.message.as_str();
    let elapsed = message
        .strip_prefix("inference idle timeout after ")
        .and_then(|rest| rest.strip_suffix("s with no chunks"))
        .or_else(|| {
            message
                .strip_prefix("The model stopped responding after ")
                .and_then(|rest| rest.strip_suffix("s."))
        })
        .filter(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|value| value.parse::<u64>().ok());
    elapsed == Some(cap)
}

pub(super) fn transient_retry_eligible(error: &xai_grok_sampler::SamplingErrorInfo) -> bool {
    use xai_grok_sampler::SamplingErrorKind;
    // GitHub #372: silent mid-thinking idle is retry-eligible even when the
    // sampler stamps should_retry=false (cap-length or reasoning-only stall).
    // HTTP x-should-retry: false still vetoes. GitHub #360's 15-minute terminal
    // veto on `silent_reasoning_idle_timeout` is gone.
    if (error.should_retry == Some(false) && error.kind != SamplingErrorKind::IdleTimeout)
        || xai_grok_sampling_types::is_context_length_error(&error.message)
        // Deterministic rejection however the proxy wrapped it (400 or 500); the sampler's own classifier already stripped images and gave up
        || matches!(
            error.error_code,
            Some(xai_grok_sampling_types::ApiErrorCode::InvalidImage)
        )
    {
        return false;
    }
    match error.kind {
        // `clone_error` erases reqwest retryability, so all Http kinds retry here (bounded)
        SamplingErrorKind::IdleTimeout | SamplingErrorKind::Http => true,
        // The canonical retryable-status rule; 429 is excluded explicitly because it classifies as `RateLimited`
        SamplingErrorKind::Api => error.status_code.is_some_and(|status| {
            status != 429
                && reqwest::StatusCode::from_u16(status)
                    .is_ok_and(xai_grok_sampling_types::is_retryable_api_status)
        }),
        SamplingErrorKind::Auth
        | SamplingErrorKind::Serialization
        | SamplingErrorKind::RateLimited
        | SamplingErrorKind::EmptyResponse
        | SamplingErrorKind::MaxTokensTruncation
        | SamplingErrorKind::DoomLoopDetected
        | SamplingErrorKind::RepetitiveGeneration => false,
    }
}

/// Injected once per Length tool-call salvage streak so the model knows its output was cut mid-turn.
/// The text-continuation path injects `length_salvage::LENGTH_CONTINUE_REMINDER_BODY` instead.
pub(super) const OUTPUT_TOKEN_LIMIT_REMINDER: &str = "Your response was cut off because it exceeded the output token limit. \
     Please break your work into smaller pieces. Continue from where you left off.";

/// Consecutive Length-salvaged tool-call samples within one prompt.
/// Each salvage grows the context, so under a hard window cap an unbounded streak could loop forever once compaction stops freeing room.
/// Past the cap the turn fails like it did before salvage existed.
#[derive(Default)]
pub(super) struct LengthSalvageStreak {
    consecutive: u32,
}

/// What the turn loop does with a completed sample, per the salvage streak.
#[derive(Debug)]
pub(super) enum LengthSalvageAction {
    /// Not a Length-salvaged tool-call sample; the streak resets.
    NotSalvage,
    /// Execute the salvaged calls.
    /// `inject_reminder` is set on the first salvage of a streak (the reminder stays in context afterwards).
    Proceed { inject_reminder: bool },
    /// The streak exceeded [`MAX_OUTPUT_TOKEN_LIMIT_RETRIES`]; fail the turn.
    Exhausted,
}

impl LengthSalvageStreak {
    pub(super) fn on_sample(&mut self, length_with_tool_calls: bool) -> LengthSalvageAction {
        if !length_with_tool_calls {
            self.consecutive = 0;
            return LengthSalvageAction::NotSalvage;
        }
        self.consecutive += 1;
        if self.consecutive > MAX_OUTPUT_TOKEN_LIMIT_RETRIES {
            LengthSalvageAction::Exhausted
        } else {
            LengthSalvageAction::Proceed {
                inject_reminder: self.consecutive == 1,
            }
        }
    }
}

/// 403 is deliberately excluded because it means "authenticated but forbidden" (content-safety blocks, ZDR-gated requests, remote settings gates).
/// String fallbacks remain for tools that report auth failures without going through the structured `HttpFailure` path.
/// Examples: JSON-only `invalid_token` payloads, BYOK key-validation messages.
pub(super) fn is_auth_tool_error(err: &xai_tool_runtime::ToolError) -> bool {
    // When the error carries a structured HTTP status code in details, trust it as the authoritative signal
    // This replaces the legacy `HttpFailure { status, .. }` variant matching.
    if let Some(details) = &err.details
        && let Some(status) = details
            .get(HTTP_STATUS_DETAILS_KEY)
            .and_then(|s| s.as_u64())
    {
        return status == 401;
    }
    // String fallback for errors without structured status (e.g. BYOK key-validation messages, OAuth `invalid_token` payloads).
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("unauthorized")
        || lower.contains("invalid api key")
        || lower.contains("invalid_token")
}

/// Gate inputs bundled with the composed decision so the 401-recovery log can report the components.
#[derive(Clone, Copy)]
struct SessionTokenAuthGate {
    is_session_based: bool,
    model_byok: crate::agent::auth_method::ModelByok,
    /// Whether the request targets a first-party host.
    /// Lets an `Unknown` BYOK status still refresh against cli-chat-proxy / `*.x.ai` without risking a session-token leak to a third-party BYOK endpoint.
    endpoint_is_first_party: bool,
}

impl SessionTokenAuthGate {
    /// Single place `is_session_based` / `endpoint_is_first_party` are derived, so all call sites assemble the gate identically.
    fn new(
        auth_method_id: Option<&acp::AuthMethodId>,
        model_byok: crate::agent::auth_method::ModelByok,
        base_url: &str,
        live_session: bool,
    ) -> Self {
        Self {
            // Missing/`"default"` plus a live OIDC session is still session-based (nested spawn used to fill `"default"`).
            // Explicit `xai.api_key` stays a static key. Pre-authenticate with no session credential stays inactive.
            is_session_based:
                crate::agent::auth_method::is_session_based_method_or_inherited_live_session(
                    auth_method_id,
                    live_session,
                ),
            model_byok,
            endpoint_is_first_party: crate::util::is_xai_api_url(base_url),
        }
    }

    fn active(self) -> bool {
        crate::agent::auth_method::session_token_auth_gate(
            self.is_session_based,
            self.model_byok,
            self.endpoint_is_first_party,
        )
    }
}

/// Run a tool call; on an auth-shaped failure, attempt recovery via `AuthManager` and one retry.
/// When `shared_recovery` is `Some`, concurrent 401s in the same batch deduplicate via `OnceCell::get_or_init`.
pub(super) async fn call_with_auth_retry<F, Fut>(
    auth_manager: Option<&std::sync::Arc<xai_grok_login::AuthManager>>,
    shared_recovery: Option<&tokio::sync::OnceCell<bool>>,
    tool_name: &str,
    mut call: F,
) -> Result<xai_grok_tools::types::output::ToolRunResult, xai_tool_runtime::ToolError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<
            Output = Result<
                xai_grok_tools::types::output::ToolRunResult,
                xai_tool_runtime::ToolError,
            >,
        >,
{
    let result = call().await;
    let Err(ref err) = result else { return result };
    if !is_auth_tool_error(err) {
        return result;
    }
    let Some(am) = auth_manager else {
        return result;
    };
    // Tool-call 401s show up as tool errors, not the ReAuthRequired banner
    let src = xai_grok_login::recovery::RecoverySource::Background;
    let recovered = match shared_recovery {
        Some(cell) => *cell.get_or_init(|| am.try_recover_unauthorized(src)).await,
        None => am.try_recover_unauthorized(src).await,
    };
    if recovered {
        tracing::info!(
            tool = tool_name,
            "auth recovery: tool 401, recovered, retrying"
        );
        call().await
    } else {
        tracing::warn!(tool = tool_name, "auth recovery: tool 401, refresh failed");
        xai_grok_telemetry::unified_log::warn(
            "auth recovery: tool 401, refresh failed",
            None,
            Some(serde_json::json!({ "tool": tool_name })),
        );
        result
    }
}

const STREAM_DRAIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamDrainOutcome {
    Acknowledged,
    TimedOut,
    Revoked,
}

async fn stream_drain_outcome(rx: tokio::sync::oneshot::Receiver<()>) -> StreamDrainOutcome {
    match tokio::time::timeout(STREAM_DRAIN_TIMEOUT, rx).await {
        Ok(Ok(())) => StreamDrainOutcome::Acknowledged,
        Ok(Err(_)) => StreamDrainOutcome::Revoked,
        Err(_) => StreamDrainOutcome::TimedOut,
    }
}

fn error_after_stream_drain(
    outcome: StreamDrainOutcome,
    original: xai_grok_sampler::SamplingErrorInfo,
) -> xai_grok_sampler::SamplingErrorInfo {
    let original = coerce_rate_limited(original);
    // RateLimited + Retry-After must survive Revoked so the pacer can Wait.
    if outcome == StreamDrainOutcome::Revoked
        && original.kind != xai_grok_sampler::SamplingErrorKind::RateLimited
    {
        revoked_sampling_info()
    } else {
        original
    }
}

/// HTTP 429 must be `RateLimited` so `RateLimitWaitBudget::decide` can Wait.
fn coerce_rate_limited(
    mut info: xai_grok_sampler::SamplingErrorInfo,
) -> xai_grok_sampler::SamplingErrorInfo {
    if info.status_code == Some(429) {
        info.kind = xai_grok_sampler::SamplingErrorKind::RateLimited;
    }
    info
}

fn is_rate_limited_sampling_error(info: &xai_grok_sampler::SamplingErrorInfo) -> bool {
    info.kind == xai_grok_sampler::SamplingErrorKind::RateLimited || info.status_code == Some(429)
}

fn revoked_sampling_info() -> xai_grok_sampler::SamplingErrorInfo {
    xai_grok_sampler::SamplingErrorInfo {
        kind: xai_grok_sampler::SamplingErrorKind::Api,
        status_code: None,
        message: "sampling result revoked by turn cancellation or rewind".to_string(),
        is_retryable: false,
        retry_after_secs: None,
        should_retry: None,
        error_code: None,
        model_metadata: None,
        empty_response_context: None,
        doom_loop_triggers: None,
        doom_loop_aborted_at_chunk: None,
        credential: xai_grok_sampling_types::SentCredential::Unknown,
    }
}

impl SessionActor {
    pub(super) async fn prepare_tool_definitions_timed(&self) -> (Vec<ToolDefinition>, u64) {
        let prep_span = region::Region::from_span(tracing::info_span!(
            "turn.tool_prep",
            mcp_wait_ms = tracing::field::Empty,
            total_prep_ms = tracing::field::Empty,
            tool_count = tracing::field::Empty,
        ));
        let mcp_wait_start = tokio::time::Instant::now();
        let full_wait = self.requires_full_mcp_wait();
        if (full_wait || matches!(self.mcp_strategy.get(), McpInitStrategy::Blocking))
            && !self.mcp_state.lock().await.is_initialized()
        {
            if full_wait {
                tracing::info!(
                    "delivery tools: waiting for MCP initialization before first prompt..."
                );
                self.wait_for_mcp_initialized_bounded_once().await;
            } else {
                self.wait_for_mcp_startup_grace().await;
            }
        }
        let mcp_wait_ms = mcp_wait_start.elapsed().as_millis() as u64;

        let defs = self.prepare_tool_definitions_inner().await;
        prep_span.span().record("mcp_wait_ms", mcp_wait_ms as i64);
        prep_span
            .span()
            .record("total_prep_ms", mcp_wait_start.elapsed().as_millis() as i64);
        prep_span.span().record("tool_count", defs.len() as i64);
        prep_span.close();
        (defs, mcp_wait_ms)
    }

    pub(super) async fn prepare_tool_definitions(&self) -> Vec<ToolDefinition> {
        self.prepare_tool_definitions_timed().await.0
    }

    /// The exact tool specs a turn sends before its structured-output append.
    /// Shared with `SnapshotToolDefinitions` so verbatim mirrors preserve the parent schema.
    pub(crate) fn turn_base_tool_specs(&self, defs: &[ToolDefinition]) -> Vec<ToolSpec> {
        let backend_search_active = self.backend_search_active();
        defs.iter()
            .filter(|td| !backend_search_active || td.function.name != "web_search")
            .cloned()
            .map(ToolSpec::from)
            .collect()
    }

    /// Hosted tools with overrides applied, plus the applied overrides to echo, in one pass.
    fn resolve_hosted(
        &self,
    ) -> (
        Vec<xai_grok_sampling_types::HostedTool>,
        xai_grok_sampling_types::ToolOverrides,
    ) {
        let mut tools = self.agent.borrow().hosted_tools().to_vec();
        let applied = xai_grok_sampling_types::apply_tool_overrides(
            &mut tools,
            self.tool_overrides.borrow().as_ref(),
        );
        (tools, applied)
    }

    /// Ungated. Prefer [`Self::hosted_tools_for_turn`], which folds in the backend-search gate.
    pub(crate) fn effective_hosted_tools(&self) -> Vec<xai_grok_sampling_types::HostedTool> {
        self.resolve_hosted().0
    }

    pub(crate) fn hosted_tools_for_turn(&self) -> Vec<xai_grok_sampling_types::HostedTool> {
        advertise_hosted_tools_for_turn(
            if self.backend_search_active() {
                self.effective_hosted_tools()
            } else {
                Vec::new()
            },
            self.context_only.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// The applied overrides to echo, or `None` when backend search is off.
    pub(crate) fn effective_tool_overrides(
        &self,
    ) -> Option<xai_grok_sampling_types::ToolOverrides> {
        if !self.backend_search_active() {
            return None;
        }
        let applied = self.resolve_hosted().1;
        (!applied.is_empty()).then_some(applied)
    }

    pub(crate) fn backend_search_active(&self) -> bool {
        self.agent.borrow().backend_search_enabled() && self.supports_backend_search.get()
    }

    /// Set the per-turn override and emit it before any turn runs, so a subagent spawned this turn inherits it.
    pub(crate) fn set_tool_overrides(&self, overrides: xai_grok_sampling_types::ToolOverrides) {
        *self.tool_overrides.borrow_mut() = Some(overrides);
        self.emit_resolved_tool_overrides();
    }

    /// Fold a per-turn update at promotion: an object sets, `null` clears to the seed, absent leaves.
    pub(crate) fn apply_tool_overrides_update(
        &self,
        update: Option<xai_grok_sampling_types::ToolOverridesUpdate>,
    ) {
        let Some(update) = update else { return };
        {
            let mut slot = self.tool_overrides.borrow_mut();
            *slot = update.apply(slot.take());
        }
        self.emit_resolved_tool_overrides();
    }

    /// Store this session's cutoff in the cell a subagent spawn reads.
    /// Not gated on backend search, so a bounded parent bounds a searching child even if it isn't searching.
    pub(crate) fn emit_resolved_tool_overrides(&self) {
        let seed = self.agent.borrow().definition().tool_overrides.clone();
        let effective = resolve_configured_cutoff(seed, self.tool_overrides.borrow().as_ref());
        self.resolved_tool_overrides
            .store((!effective.is_empty()).then(|| std::sync::Arc::new(effective)));
    }

    pub(super) async fn prepare_tool_definitions_inner(&self) -> Vec<ToolDefinition> {
        // Clone `ToolBridge` under a *short* `agent` RefCell borrow, then await on the Arc
        // Never hold `self.agent.borrow()` across `.await`
        // Prefire runs `spawn_local` on the same LocalSet as the turn loop, so a parked borrow here would panic if turn/compact/cancel also borrowed it
        let bridge = self.agent.borrow().tool_bridge().clone();

        // Local mode: tool search is always enabled
        let defs = if self.mcp_file_forms_hidden().await {
            bridge.tool_definitions_builtins_only_inline_mcp().await
        } else {
            bridge.tool_definitions_builtins_only().await
        };

        let plan_active = self.plan_mode.lock().is_active();
        advertise_tools_for_turn(
            defs,
            plan_active,
            self.context_only.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// Messages-backed models never see `use_tool`'s file forms: the Anthropic Messages API rejects the schema's
    /// root-level union (`oneOf`) with HTTP 400, which fails every turn. Checked per request because a model switch
    /// mid-session keeps the finalized toolset.
    pub(crate) async fn mcp_file_forms_hidden(&self) -> bool {
        self.chat_state_handle
            .get_sampling_config()
            .await
            .is_some_and(|config| config.api_backend.is_messages())
    }

    pub(super) fn model_auth_facts(&self, model_id: &str) -> crate::agent::config::ModelAuthFacts {
        self.model_auth_state(model_id).0
    }

    pub(super) fn model_auth_provider(
        &self,
        model_id: &str,
    ) -> Option<xai_grok_login::AuthProviderRef> {
        self.model_auth_state(model_id).1
    }

    /// Drop the memoized per-model auth state; see [`Self::model_auth_memo`] for why each model/credential chokepoint must call this.
    pub(crate) fn invalidate_model_auth_memo(&self) {
        self.model_auth_memo.replace(None);
    }

    /// Reads and populates [`Self::model_auth_memo`]; a fresh `Unknown` falls back to the last definite entry (see the field's contract).
    fn model_auth_state(
        &self,
        model_id: &str,
    ) -> (
        crate::agent::config::ModelAuthFacts,
        Option<xai_grok_login::AuthProviderRef>,
    ) {
        use crate::agent::auth_method::ModelByok;
        use crate::session::acp_session::ModelAuthMemo;
        if let Some(memo) = self.model_auth_memo.borrow().as_ref()
            && memo.model_id == model_id
            && memo.facts.byok != ModelByok::Unknown
        {
            return (memo.facts, memo.provider.clone());
        }
        let (fresh, provider) =
            crate::agent::config::resolve_model_auth_facts_and_provider(model_id);
        if fresh.byok == ModelByok::Unknown {
            if let Some(memo) = self.model_auth_memo.borrow().as_ref()
                && memo.model_id == model_id
            {
                return (memo.facts, memo.provider.clone());
            }
            return (fresh, provider);
        }
        *self.model_auth_memo.borrow_mut() = Some(ModelAuthMemo {
            model_id: model_id.to_string(),
            facts: fresh,
            provider: provider.clone(),
        });
        (fresh, provider)
    }

    /// The single writer of a provider mint/rotation into chat-state credentials.
    async fn set_chat_api_key(&self, new_key: String) {
        let mut creds = self.chat_state_handle.get_credentials().await;
        creds.api_key = Some(new_key);
        self.chat_state_handle.update_credentials(creds);
    }

    /// Pre-turn arm for a provider-backed model: mint on a cold cache, re-mint near expiry, and adopt a rotation that chat state missed.
    /// No-op when `current_key` is already the fresh cached token.
    async fn refresh_provider_token_pre_turn(
        &self,
        provider: &xai_grok_login::AuthProviderRef,
        current_key: Option<&str>,
        model_id: &str,
    ) {
        match provider.ensure_fresh_token(current_key).await {
            xai_grok_login::ProviderRefreshOutcome::Rotated(new_key) => {
                tracing::info!(
                    model = %model_id,
                    provider = %provider.name,
                    cold = current_key.is_none(),
                    "auth provider token rotated pre-turn"
                );
                self.set_chat_api_key(new_key).await;
            }
            xai_grok_login::ProviderRefreshOutcome::Unchanged => {}
            // A genuine mint failure; the 401 arm handles the rejection.
            xai_grok_login::ProviderRefreshOutcome::MintFailed => {
                tracing::warn!(
                    session_id = %self.session_info.id.0,
                    provider = %provider.name,
                    model = %model_id,
                    "auth provider pre-turn refresh failed"
                );
                xai_grok_telemetry::unified_log::warn(
                    "auth provider pre-turn refresh failed",
                    Some(self.session_info.id.0.as_ref()),
                    Some(serde_json::json!({
                        "provider": provider.name,
                        "model": model_id,
                        "cold": current_key.is_none(),
                    })),
                );
            }
            // Unusable provider: already warned once, no per-turn breadcrumb.
            xai_grok_login::ProviderRefreshOutcome::Unusable => {}
        }
    }

    /// 401 arm for a provider-backed model: re-run the helper once and resubmit.
    /// A missing key means the cold mint failed and the request went out unauthenticated, so mint instead.
    /// Returns `None` when the fresh-mint guard blocked the re-run or the helper failed; the 401 then becomes a terminal error.
    /// The pair is the rejected bearer (missing when the request had none) and the bearer recovery stored.
    async fn try_provider_401_recovery(
        &self,
        provider: &xai_grok_login::AuthProviderRef,
    ) -> Option<(Option<String>, String)> {
        let rejected_key = self.chat_state_handle.get_credentials().await.api_key;
        let recovered = match rejected_key {
            Some(ref rejected_key) => provider.recover_rejected_token(rejected_key).await,
            None => provider.ensure_fresh_token(None).await.rotated(),
        };
        let Some(new_key) = recovered else {
            tracing::warn!(
                session_id = %self.session_info.id.0,
                provider = %provider.name,
                "auth recovery: sampler 401, provider re-mint declined or failed"
            );
            xai_grok_telemetry::unified_log::warn(
                "auth recovery: sampler 401, provider re-mint declined or failed",
                Some(self.session_info.id.0.as_ref()),
                Some(serde_json::json!({ "provider": provider.name })),
            );
            return None;
        };
        tracing::info!(
            session_id = %self.session_info.id.0,
            provider = %provider.name,
            "auth recovery: sampler 401, auth provider re-mint, retrying"
        );
        xai_grok_telemetry::unified_log::info(
            "auth recovery: sampler 401, auth provider re-mint, retrying",
            Some(self.session_info.id.0.as_ref()),
            None,
        );
        let rejected_bearer = rejected_key.filter(|key| !key.trim().is_empty());
        self.set_chat_api_key(new_key.clone()).await;
        Some((rejected_bearer, new_key))
    }

    /// Gate inputs for `model_id` routed to `base_url`.
    /// See [`crate::agent::auth_method::session_token_auth_gate`] for the rationale.
    /// `base_url` keeps an `Unknown` BYOK status refreshable only against first-party xAI hosts.
    fn auth_gate(&self, model_id: &str, base_url: &str) -> SessionTokenAuthGate {
        let byok = self.model_auth_facts(model_id).byok;
        let auth_method = self.auth_method_id.load();
        SessionTokenAuthGate::new(
            auth_method.as_deref(),
            byok,
            base_url,
            self.live_session_auth(),
        )
    }

    /// Parent still holds a refreshable OIDC / grok.com / external session.
    fn live_session_auth(&self) -> bool {
        crate::agent::auth_method::auth_mode_is_refreshable_session(
            self.auth_manager
                .as_ref()
                .and_then(|am| am.current_or_expired())
                .map(|auth| auth.auth_mode),
        )
    }

    /// Emit a unified-log breadcrumb whenever the session-token refresh gate sees an `Unknown` per-model BYOK status on a session-based method.
    /// The uploaded per-turn unified log then shows whether the first-party-endpoint fallback kept refresh active or withheld it.
    /// A burst of these is itself the signal that `Unknown` is being hit in the field.
    fn log_auth_gate_unknown(&self, site: &str, gate: SessionTokenAuthGate, base_url: &str) {
        use crate::agent::auth_method::ModelByok;
        if gate.model_byok != ModelByok::Unknown || !gate.is_session_based {
            return;
        }
        let refresh_active = gate.active();
        let ctx = serde_json::json!({
            "site": site,
            "model_byok": gate.model_byok.as_ref(),
            "is_session_based": gate.is_session_based,
            "endpoint_is_first_party": gate.endpoint_is_first_party,
            "refresh_active": refresh_active,
            "base_url": base_url,
        });
        let sid = Some(self.session_info.id.0.as_ref());
        if refresh_active {
            xai_grok_telemetry::unified_log::info(
                "auth gate: Unknown BYOK on first-party endpoint — session-token refresh kept active",
                sid,
                Some(ctx),
            );
        } else {
            xai_grok_telemetry::unified_log::warn(
                "auth gate: Unknown BYOK on non-first-party endpoint — refresh withheld (may surface stale-token 401)",
                sid,
                Some(ctx),
            );
        }
    }

    /// Reconstruct a full `SamplerConfig` (with credentials) by combining the actor's `SamplingConfig` and `Credentials`.
    /// Folds in the URL-derived headers (cli-chat-proxy auth, the staging auth header) so the sampler crate stays URL-agnostic.
    /// Nested L2/L3 sample against the 200k window even when chat-state still stores the catalog 500k.
    pub(crate) async fn reconstruct_full_config(&self) -> SamplingConfig {
        self.reconstruct_sampling_config(true).await
    }

    /// `refresh_credentials` is the preflight `auth()` + ranked align.
    /// The 429 pacer overlay must not drive that refresh: parked cycles pin
    /// preflight counts, and parked 429s must not refresh.
    async fn reconstruct_sampling_config(&self, refresh_credentials: bool) -> SamplingConfig {
        #[allow(clippy::items_after_statements)]
        #[derive(Debug)]
        struct TraceContextInjector;
        impl xai_grok_sampler::HeaderInjector for TraceContextInjector {
            fn inject(&self, headers: &mut reqwest::header::HeaderMap) {
                if let Some(tp) = xai_grok_otel::current_traceparent()
                    && let Ok(v) = reqwest::header::HeaderValue::from_str(&tp)
                {
                    headers.insert("traceparent", v);
                }
            }

            fn set_span_parent(&self, span: &tracing::Span, traceparent: &str) {
                if !xai_grok_otel::set_parent_from_traceparent(span, traceparent) {
                    tracing::debug!(
                        traceparent = %traceparent,
                        "HTTP span did not adopt its trace parent"
                    );
                }
            }
        }

        let cfg = self
            .chat_state_handle
            .get_sampling_config()
            .await
            .unwrap_or_else(|| xai_grok_sampling_types::SamplingConfig {
                base_url: String::new(),
                mtls_cert_dir: None,
                model: String::new(),
                max_completion_tokens: None,
                temperature: None,
                top_p: None,
                max_retries: None,
                rate_limit_retry_threshold: None,
                api_backend: Default::default(),
                extra_headers: Default::default(),
                conversation_group_id: None,
                query_params: Default::default(),
                env_http_headers: Default::default(),
                context_window: std::num::NonZeroU64::new(256_000).unwrap(),
                max_request_bytes: None,
                reasoning_effort: None,
                reasoning_summary: None,
                stream_tool_calls: None,
            });
        // Stored chat-state may still be the catalog 500k. The next sample must not use that for L2/L3.
        let sampling_window = crate::util::config::session_sampling_window(
            cfg.context_window.get(),
            self.startup_hints.is_subagent,
        );
        let creds = self.chat_state_handle.get_credentials().await;
        let model_facts = self.model_auth_facts(cfg.model.as_str());
        // Gate on the stable session classifier, not `creds.auth_type`; see `crate::agent::auth_method::session_token_auth_gate`
        // `cfg.base_url` keeps an `Unknown` BYOK status refreshable against first-party xAI hosts
        // That avoids leaking the session token to a third-party endpoint
        let auth_method = self.auth_method_id.load();
        let gate = SessionTokenAuthGate::new(
            auth_method.as_deref(),
            model_facts.byok,
            &cfg.base_url,
            self.live_session_auth(),
        );
        let use_bearer_resolver = gate.active();
        self.log_auth_gate_unknown("reconstruct_full_config", gate, &cfg.base_url);
        // Refresh the session token before the sampler reads it; gated to sessions that use it.
        // Nested reconstruct must not rotate the parent CLI session. That rotation leaves the
        // spawn-time JWT as Authorization while the parent talks with the new one, which is
        // cli-chat-proxy `auth_kind=bearer` … `reason=no auth context`.
        if refresh_credentials
            && crate::agent::inference_override::reconstruct_installs_inherited_session_bearer_resolver(
                use_bearer_resolver,
            )
            && !self.startup_hints.is_subagent
            && let Some(am) = self.auth_manager.as_ref()
        {
            let _ = am.auth().await;
            // SamplingClient::post stamps bearer_resolver, not the ranked api_key.
            // When limits mode is on, align that bearer to the included
            // SuperGrok period primary before the request is built.
            if crate::agent::inference_override::reconstruct_aligns_ranked_free_period_primary(
                use_bearer_resolver,
                am.grok_com_config().auto_use_included_limits,
                am.grok_com_config().preferred_method
                    == Some(xai_grok_login::PreferredAuthMethod::ApiKey),
            ) {
                use crate::auth::supergrok_identity_rank::AuthManagerRankAlign;
                let _ = am.align_to_ranked_free_period_primary();
            }
        }
        // Session path: prefer a wire-valid access token when the live sampler
        // key is the one a 401 already rejected. When chat credentials already
        // hold that live sampler JWT, login restamp won. The waiting parent
        // POST must use it. A different AuthManager token must not replace it.
        // Nested turns (`startup_hints.is_subagent`), and a live sampler JWT that
        // already equals the stored bearer, keep that live JWT.
        // A noop sampler (no live JWT) still falls through to AuthManager so
        // limits-mode ranked hop can seed the session JWT.
        let live_sampler_jwt = match self.sampler_handle.live_api_key() {
            Some(key) => Some(key),
            None => self
                .sampler_handle
                .current_api_key()
                .await
                .filter(|key| !key.trim().is_empty()),
        };
        let wire_valid_key = self
            .auth_manager
            .as_ref()
            .and_then(|am| am.current_wire_valid().map(|a| a.key))
            .filter(|key| !key.trim().is_empty());
        // Login restamp writes the live sampler JWT into chat credentials before
        // this reconstruct. That key is not the rejected bearer.
        let chat_holds_live_sampler_jwt = live_sampler_jwt.as_deref().is_some_and(|live| {
            let live = live.trim();
            !live.is_empty() && creds.api_key.as_deref().map(str::trim) == Some(live)
        });
        // Resolver fallback only. A resolved `[inference]` key stays on today's path.
        // When chat does not hold the live key, a different wire-valid bearer is
        // the recovery store. The live key is the one a 401 already rejected.
        let recovered_bearer = if !chat_holds_live_sampler_jwt
            && !self.startup_hints.is_subagent
            && crate::agent::inference_override::reconstruct_installs_inherited_session_bearer_resolver(
                use_bearer_resolver,
            )
        {
            wire_valid_key.as_ref().and_then(|wire| {
                let live = live_sampler_jwt.as_deref()?;
                if live.trim().is_empty() || wire == live {
                    None
                } else {
                    Some(wire.clone())
                }
            })
        } else {
            None
        };
        let mut api_key = if let Some(recovered) = recovered_bearer.clone() {
            Some(recovered)
        } else if let Some(live) = live_sampler_jwt.clone() {
            Some(live)
        } else {
            // Session gate still prefers a wire-valid AT when `[inference]` is
            // unset. A resolved inference request keeps `creds.api_key` (the
            // custom Bearer key) even when `use_bearer_resolver` is true for
            // catalog NotByok on a third-party host.
            crate::agent::inference_override::reconstruct_turn_api_key(
                use_bearer_resolver && ActiveAuthBackend::default().is_xai_authority(),
                wire_valid_key,
                creds.api_key.clone(),
            )
        };
        if api_key.as_ref().is_none_or(|key| key.trim().is_empty()) {
            api_key = self.sampler_handle.current_api_key().await;
        }
        let auth_scheme = model_facts.auth_scheme;
        let mut extra_headers = cfg.extra_headers;
        crate::agent::config::inject_url_derived_headers(
            &mut extra_headers,
            creds.alpha_test_key.as_deref(),
            &cfg.base_url,
        );
        if self.startup_hints.is_subagent {
            let live_headers = self.sampler_handle.current_extra_headers().await;
            crate::agent::config::match_cli_chat_proxy_identity_headers_to_parent(
                &mut extra_headers,
                Some(&live_headers),
            );
        }
        let compaction_at_tokens = self.compaction_at_tokens.get();
        let compactions_remaining = self.compactions_remaining.get();
        if compactions_remaining.is_some() || compaction_at_tokens.is_some() {
            let has_compaction_summary = self
                .chat_state_handle
                .get_last_compaction_prompt_index()
                .await
                .is_some();
            if let Some(value) =
                compactions_remaining.and_then(|c| c.resolve(has_compaction_summary))
            {
                extra_headers.insert("x-compactions-remaining".to_string(), value.to_string());
            }
            // Send on the uncompacted prefix; drop the header once the session compacts.
            if !has_compaction_summary
                && let Some(value) = compaction_at_tokens.and_then(|c| {
                    c.resolve(sampling_window, self.compaction.threshold_percent.get())
                })
            {
                extra_headers.insert("x-compaction-at".to_string(), value.to_string());
            }
        }
        let extra_response_includes = crate::agent::config::response_include_extensions(
            self.supports_backend_search.get(),
            &cfg.api_backend,
            &cfg.base_url,
        );
        let request_compression = crate::util::config::request_compression_for_url(&cfg.base_url);
        let mut sampling = SamplingConfig {
            api_key,
            base_url: cfg.base_url,
            mtls_cert_dir: cfg.mtls_cert_dir,
            model: cfg.model,
            max_completion_tokens: cfg.max_completion_tokens,
            temperature: cfg.temperature,
            top_p: cfg.top_p,
            api_backend: cfg.api_backend,
            auth_scheme,
            request_compression,
            extra_headers,
            conversation_group_id: cfg.conversation_group_id,
            extra_response_includes,
            query_params: cfg.query_params.clone(),
            env_http_headers: cfg.env_http_headers.clone(),
            context_window: sampling_window,
            max_request_bytes: cfg.max_request_bytes,
            client_version: creds.client_version,
            reasoning_effort: cfg.reasoning_effort,
            reasoning_summary: cfg.reasoning_summary,
            force_http1: false,
            max_retries: cfg.max_retries.or(Some(self.max_retries)),
            rate_limit_retry_threshold: cfg.rate_limit_retry_threshold,
            stream_tool_calls: cfg.stream_tool_calls.unwrap_or(false),
            idle_timeout_secs: Some(self.inference_idle_timeout.as_secs()),
            client_identifier: self.client_identifier.clone(),
            deployment_id: xai_grok_cloud_config::managed_config::resolve_deployment_id(
                xai_grok_cloud_config::managed_config::resolve_deployment_key().as_deref(),
            ),
            user_id: self
                .auth_manager
                .as_ref()
                .and_then(|am| am.current_or_expired())
                .filter(|a| a.is_xai_auth())
                .map(|a| a.user_id),
            origin_client: self.origin_client.clone(),
            // Attribute sampler 401s against the bearer sent on the wire.
            // `None` for sessions spawned without an `AuthManager` (BYOK direct, certain test fixtures)
            attribution_callback: self.attribution_callback.clone(),
            // Assigned after ranked pins so the inherited fallback matches the key that reconstruct kept.
            bearer_resolver: None,
            supports_backend_search: self.supports_backend_search.get(),
            compactions_remaining: self.compactions_remaining.get(),
            compaction_at_tokens: self.compaction_at_tokens.get(),
            // The sampler sends the opt-in header itself when this is set.
            doom_loop_recovery: self.doom_loop_recovery,
            header_injector: Some(std::sync::Arc::new(TraceContextInjector)),
            failover_api_keys: creds.failover_api_keys.clone(),
            failover_base_url: creds.failover_base_url.clone(),
            session_base_url: creds.session_base_url.clone(),
            session_identity_key: creds.session_identity_key.clone(),
            stashed_bearer_resolver: None,
            session_bearer_resolver: None,
            auth_pool: Vec::new(),
            console_api_key: None,
            rate_limit_home: None,
            pool_limited_wait_observer: None,
            pool_token_refresher: None,
            pool_event_observer: None,
            pool_health_probe: None,
            pool_cooldown_probe: None,
            pool_headroom_order: None,
        };
        let ranked_auto_home = if use_bearer_resolver
            && !self.startup_hints.is_subagent
            && let Some(am) = self.auth_manager.as_ref()
            && am.grok_com_config().auto_use_included_limits
            && am.grok_com_config().preferred_method
                != Some(xai_grok_login::PreferredAuthMethod::ApiKey)
        {
            am.auth_json_path()
                .parent()
                .map(std::path::Path::to_path_buf)
        } else {
            None
        };
        crate::agent::inference_override::apply_reconstruct_turn_credentials_keeping_recovered(
            &mut sampling,
            ranked_auto_home.as_deref(),
            recovered_bearer.as_deref().and(live_sampler_jwt.as_deref()),
        );
        // The current pool on disk wins: a subagent's spawn-time snapshot can
        // hold tokens that have since been refreshed. Use that snapshot only
        // when this reconstruct did not load a pool.
        if self.startup_hints.is_subagent && sampling.auth_pool.is_empty() {
            self.inherit_pool_snapshot.apply_to(&mut sampling);
        }
        // Reconstruct zeros pool_token_refresher. Restore the inherit hook when
        // pins did not reinstall it (disk pool present, apply_to skipped).
        if sampling.pool_token_refresher.is_none() {
            sampling.pool_token_refresher = self.inherit_pool_snapshot.pool_token_refresher.clone();
        }
        if sampling
            .api_key
            .as_ref()
            .is_none_or(|key| key.trim().is_empty())
        {
            sampling.api_key = self.sampler_handle.current_api_key().await;
        }
        // Ranked overlay must not replace the login JWT chat credentials already hold.
        // Pooled mode owns its live slot key; never clobber it with auth.json's JWT.
        let pooled_live = xai_grok_sampler::pool_failover::active_key_is_pool_slot(&sampling);
        if chat_holds_live_sampler_jwt && !pooled_live {
            sampling.api_key = live_sampler_jwt.clone();
        }
        if sampling.api_key.as_ref().is_none_or(|key| key.is_empty()) {
            crate::agent::config::match_cli_chat_proxy_identity_headers_to_parent(
                &mut sampling.extra_headers,
                None,
            );
        }
        if !pooled_live
            && crate::agent::inference_override::reconstruct_installs_inherited_session_bearer_resolver(
                use_bearer_resolver,
            )
            && let Some(am) = self.auth_manager.as_ref()
        {
            sampling.bearer_resolver = Some(
                xai_grok_login::credential_provider::InheritedSessionBearerResolver::shared(
                    am.clone(),
                    sampling.api_key.clone(),
                ),
            );
        }
        sampling
    }

    /// GitHub #372: silent mid-thinking idle hops to another SuperGrok pool slot
    /// so bounded `RetryTransient` does not reuse the hung slot. Walks `auth_pool`
    /// like sampler `fail_over_to_healthy_slot` (IdleTimeout is not a
    /// `classify_pool_failure` hop). Does not hop to a console key. Marks the hung
    /// slot limited so reconstruct does not send it again. No-op when the pool
    /// has fewer than two slots, or when idle/thinking has no streamed output,
    /// no limited wait, and is not all-slots-out. After streamed output, hop even
    /// if the hung slot is not yet limited. Live sampler key is `from`; reconstruct
    /// must not keep resolving slot 1 and rotating 1→2.
    async fn hop_pooled_slot_after_idle_timeout(&self) {
        let mut config = self.reconstruct_sampling_config(false).await;
        if config.auth_pool.len() < 2 {
            return;
        }
        // Reconstruct ranked overlay can put slot 1 in `api_key` even after a hop.
        let live = self
            .sampler_handle
            .live_api_key()
            .filter(|key| !key.trim().is_empty());
        let active = live
            .or_else(|| {
                config
                    .api_key
                    .as_ref()
                    .filter(|key| !key.trim().is_empty())
                    .cloned()
            })
            .unwrap_or_default();
        let active = active.trim().to_owned();
        if active.is_empty() {
            return;
        }
        let Some(from) = config
            .auth_pool
            .iter()
            .position(|entry| entry.api_key.trim() == active)
        else {
            return;
        };
        let pool = xai_grok_login::pool::SuperGrokPool::open(xai_dirs::grok_home());
        let now = jiff::Timestamp::now();
        let slots = match pool.load_slots() {
            Ok(slots) => slots,
            Err(_) => return,
        };
        let limited: std::collections::HashSet<String> = slots
            .iter()
            .filter(|slot| slot.reset_time.is_some_and(|reset| reset > now))
            .map(|slot| slot.user_id.clone())
            .collect();
        if limited.is_empty() {
            let (streamed_output, _) = self.live_streamed_retry_fields();
            if !streamed_output {
                match pool.pick_failover(&[], now, |_| std::time::Duration::ZERO) {
                    Err(xai_grok_login::pool::PoolError::AllLimited { .. }) => {}
                    _ => return,
                }
            }
        }
        let n = config.auth_pool.len();
        let next = (from + 1..n).chain(0..from).find(|&idx| {
            config.auth_pool.get(idx).is_some_and(|entry| {
                !entry.api_key.trim().is_empty() && !limited.contains(&entry.user_id)
            })
        });
        let Some(idx) = next else {
            return;
        };
        let Some(next_key) = config.auth_pool.get(idx).map(|entry| entry.api_key.clone()) else {
            return;
        };
        if let Some(user_id) = config
            .auth_pool
            .get(from)
            .map(|entry| entry.user_id.clone())
            .filter(|id| !id.trim().is_empty())
        {
            if let Err(err) = pool.observe_limited_wait(
                &user_id,
                xai_grok_sampler::pool_failover::SERVER_ERROR_COOLDOWN,
            ) {
                xai_grok_telemetry::unified_log::warn(
                    "shell.turn.silent_idle_pool_hop.observe_limited_wait",
                    Some(self.session_info.id.0.as_ref()),
                    Some(serde_json::json!({
                        "error": err.to_string(),
                        "from_slot": from + 1,
                    })),
                );
            }
        }
        config
            .failover_api_keys
            .retain(|key| key.trim() != next_key.trim());
        config.api_key = Some(next_key);
        if let Some(resolver) = config.bearer_resolver.take()
            && config.stashed_bearer_resolver.is_none()
        {
            config.stashed_bearer_resolver = Some(resolver);
        }
        xai_grok_telemetry::unified_log::info(
            "shell.turn.silent_idle_pool_hop",
            Some(self.session_info.id.0.as_ref()),
            Some(serde_json::json!({
                "from_slot": from + 1,
                "to_slot": idx + 1,
                "slots": n,
            })),
        );
        self.sampler_handle.update_config(config);
        let _ = self.sampler_handle.active_count().await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    /// 1-based live slot in `auth_pool`, plus pool length. Slot numbers only.
    pub(crate) fn pooled_slot_log_fields(
        config: &xai_grok_sampler::SamplerConfig,
    ) -> (Option<u64>, u64) {
        let slots = config.auth_pool.len() as u64;
        let active = config.api_key.as_deref().unwrap_or("").trim();
        let pool_slot = config
            .auth_pool
            .iter()
            .position(|entry| !active.is_empty() && entry.api_key.trim() == active)
            .map(|i| i as u64 + 1);
        (pool_slot, slots)
    }

    /// Merge 1-based `pool_slot` and `slots` into a unified_log context. Never keys or emails.
    pub(crate) fn merge_pooled_slot_log_ctx(
        mut ctx: serde_json::Value,
        config: &xai_grok_sampler::SamplerConfig,
    ) -> serde_json::Value {
        let (pool_slot, slots) = Self::pooled_slot_log_fields(config);
        if let Some(obj) = ctx.as_object_mut() {
            if let Some(slot) = pool_slot {
                obj.insert("pool_slot".into(), serde_json::json!(slot));
            }
            obj.insert("slots".into(), serde_json::json!(slots));
        }
        ctx
    }

    /// Reconstruct without credential refresh, then stamp pool_slot onto a log context.
    pub(crate) async fn with_pooled_slot_log_ctx(
        &self,
        ctx: serde_json::Value,
    ) -> serde_json::Value {
        let config = self.reconstruct_sampling_config(false).await;
        Self::merge_pooled_slot_log_ctx(ctx, &config)
    }

    /// Install the auto-mode permission classifier with a live LLM side-query.
    /// A channel bridges the `Send` permission actor.
    /// The heuristic runs only when the side-query errors or returns unparseable text.
    pub(crate) async fn wire_permission_auto_llm_classifier(self: &Arc<Self>) {
        // `is_auto_mode()` is only true when the gated `set_auto_mode` call sites (spawn and SetAutoMode) flipped the permission manager to auto
        // This guard already prevents wiring whenever the feature gate is off
        if !self.permissions.is_auto_mode() {
            return;
        }
        // Idempotency: if a side-query worker is already wired, don't spawn another.
        // Reconnect (load_session) and repeated SetAutoMode { enabled: true } can call this again
        // Re-wiring would leak the prior spawn_local worker blocked on a dropped receiver while a new task handles requests
        if self.permissions.has_llm_side_query() {
            return;
        }
        // Resolve the `[auto_mode]` config (local config, then remote, then the built-in default)
        // When auto mode is enabled and unconfigured, the classifier uses the current model at low reasoning effort (if the model supports it)
        // It uses the `just_command` prompt; local config and remote settings override these
        let auto_cfg = crate::util::config::resolve_auto_mode_config_from_disk();
        let session_model = self
            .chat_state_handle
            .get_sampling_config()
            .await
            .map(|c| c.model)
            .unwrap_or_default();
        // Route the classifier to a dedicated model when a slug is configured
        // A None or unresolvable slug falls back to the session client and model
        let aux_classifier_sampler = match auto_cfg.classifier_model.as_deref() {
            Some(slug) => self.resolve_auto_classifier_sampler(slug).await,
            None => None,
        };
        // Built-in defaults: the just_command prompt, and low effort if the model ACTUALLY used supports it
        // That model is the resolved aux model, else the session model we fall back to when the slug is unset/unresolvable
        // Explicit config overrides
        let models = self.models_manager.models();
        let effective_supports_re = crate::agent::config::effective_classifier_supports_re(
            aux_classifier_sampler
                .as_ref()
                .map(|(_, model, _)| model.as_str()),
            &session_model,
            &models,
        );
        let (prompt_type, classifier_reasoning_effort) =
            crate::util::config::auto_mode_classifier_defaults(&auto_cfg, effective_supports_re);
        let classify_timeout = crate::util::config::auto_mode_classify_timeout(&auto_cfg);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(
            Vec<xai_grok_workspace::permission::ClassifierMessage>,
            tokio::sync::oneshot::Sender<
                Result<String, xai_grok_workspace::permission::ClassifierFailure>,
            >,
        )>();
        let session = Arc::clone(self);
        // One shared worker serializes parent and subagent classifier requests.
        tokio::task::spawn_local(async move {
            while let Some((messages, respond_to)) = rx.recv().await {
                let request_span = region!("permission.classifier_request", Parent::Root);
                let result = async {
                    let (sampling_client, model, context_window) = match &aux_classifier_sampler {
                        Some((client, model, context_window)) => {
                            (client.clone(), model.clone(), *context_window)
                        }
                        None => {
                            session.refresh_token_if_expired().await;
                            let config = session.reconstruct_full_config().await;
                            let context_window = config.context_window;
                            let model = config.model.clone();
                            let client = xai_grok_sampler::SamplingClient::new(config).map_err(|e| {
                                xai_grok_workspace::permission::ClassifierFailure::TransportError(
                                    e.to_string(),
                                )
                            })?;
                            (client, model, context_window)
                        }
                    };
                    let session_id = session.session_info.id.to_string();
                    let items = messages
                        .into_iter()
                        .map(|m| match m.role {
                            xai_grok_workspace::permission::ClassifierMessageRole::System => {
                                ConversationItem::system(m.text)
                            }
                            xai_grok_workspace::permission::ClassifierMessageRole::User => {
                                ConversationItem::user(m.text)
                            }
                        })
                        .collect::<Vec<_>>();
                    let input_tokens = xai_chat_state::estimate_conversation_tokens(&items);
                    if !classifier_request_fits_context(input_tokens, context_window) {
                        return Err(
                            xai_grok_workspace::permission::ClassifierFailure::TransportError(
                                "permission auto classifier request exceeds context window"
                                    .to_owned(),
                            ),
                        );
                    }
                    let request = ConversationRequest {
                        items,
                        tools: vec![],
                        hosted_tools: vec![],
                        tool_choice: None,
                        model: Some(model),
                        // Thinking modes can reject explicit temperature or output limits, so retain provider defaults; the schema bounds output
                        temperature: None,
                        max_output_tokens: None,
                        // Structured output: constrain the model to the {thinking, shouldBlock, reason} schema
                        // The response is then guaranteed parseable (parity with forced-classify tooling)
                        json_schema: Some(
                            xai_grok_workspace::permission::classifier_output_json_schema(),
                        ),
                        // Resolved `[auto_mode]` effort: explicit config/remote, else the built-in `Low` default when the model supports it
                        // None means the provider default
                        reasoning_effort: classifier_reasoning_effort,
                        x_grok_conv_id: Some(format!("perm-classifier-{}", uuid::Uuid::new_v4())),
                        x_grok_req_id: Some(format!("xai-perm-auto-{}", uuid::Uuid::new_v4())),
                        x_grok_session_id: Some(session_id),
                        x_grok_agent_id: Some(xai_grok_telemetry::id::agent_id()),
                        ..ConversationRequest::default()
                    };
                    let fut = sampling_client.conversation_collect(request);
                    let response = tokio::time::timeout(classify_timeout, fut)
                        .await
                        .map_err(|_| xai_grok_workspace::permission::ClassifierFailure::Timeout)?
                        .map_err(|e| {
                            xai_grok_workspace::permission::ClassifierFailure::TransportError(
                                e.to_string(),
                            )
                        })?;
                    Ok(response.assistant_text())
                }
                .await;
                if let Err(error) = &result {
                    tracing::warn!(%error, "permission auto classifier side-query failed");
                }
                request_span.close();
                let _ = respond_to.send(result);
            }
        });
        let clf =
            xai_grok_workspace::permission::LlmPermissionClassifier::with_channel(tx, prompt_type);
        debug_assert!(
            clf.has_side_query(),
            "channel-wired classifier must report has_side_query"
        );
        self.permissions.set_classifier_with_side_query(clf, true);
        tracing::info!(
            session_id = %self.session_info.id,
            "Wired live LLM permission auto-mode classifier (session sampling channel)"
        );
    }

    /// Resolve a standalone aux-model `SamplerConfig` for `slug` via the shared catalog routing, gathering the session-local auth context once.
    /// The routing is Tier-1 catalog creds / Tier-2 xAI-proxy via session token / `XAI_API_KEY` / deployment key.
    /// Shared by image-describe and the classifier so the gather can't drift.
    pub(super) async fn resolve_aux_sampler_config(
        &self,
        slug: &str,
    ) -> Option<xai_grok_sampler::SamplerConfig> {
        let creds = self.chat_state_handle.get_credentials().await;
        let session_key = self
            .auth_manager
            .as_ref()
            .and_then(|am| am.current_or_expired().map(|a| a.key.clone()));
        let models = self.models_manager.models();
        let endpoints = self.models_manager.endpoints();
        let disable_api_key_auth = self
            .auth_manager
            .as_ref()
            .map(|am| am.grok_com_config().api_key_auth_disabled())
            .unwrap_or(false);
        crate::agent::config::resolve_aux_model_sampling_config(
            slug,
            &models,
            &endpoints,
            session_key.as_deref(),
            disable_api_key_auth,
            creds.alpha_test_key.clone(),
            creds.client_version.clone(),
        )
    }

    /// Resolve a dedicated sampler for the Auto-mode classifier model `slug`, stamping session-local auth/attribution like image-describe.
    /// Image-describe relies on the resolver, not a config override, for `base_url`/`api_backend` so credentials stay consistent.
    /// `None` means the caller falls back to the session client and model.
    async fn resolve_auto_classifier_sampler(
        &self,
        slug: &str,
    ) -> Option<(xai_grok_sampler::SamplingClient, String, u64)> {
        let active_session_config = self.reconstruct_full_config().await;
        let mut cfg = self.resolve_aux_sampler_config(slug).await?;
        crate::agent::config::stamp_session_local_sampler_fields(
            &mut cfg,
            &active_session_config,
            self.client_identifier.clone(),
            active_session_config.max_retries,
        );
        let model = cfg.model.clone();
        let context_window = cfg.context_window;
        let client = xai_grok_sampler::SamplingClient::new(cfg)
            .map_err(
                |e| tracing::warn!(error = %e, "auto classifier aux sampler build failed; using session model"),
            )
            .ok()?;
        Some((client, model, context_window))
    }

    #[tracing::instrument(
        name = "session.prepare_chat_completion",
        skip_all,
        fields(force_http1)
    )]
    pub(super) async fn prepare_chat_completion(
        &self,
        force_http1: bool,
    ) -> Result<xai_grok_sampler::SamplingClient, acp::Error> {
        // Check if the JWT token is expired/near-expiration and refresh from config if needed
        self.refresh_token_if_expired().await;

        let mut full_config = self.reconstruct_full_config().await;
        full_config.force_http1 = force_http1;
        let sampling_client =
            xai_grok_sampler::SamplingClient::new(full_config).map_err(|e| self.to_acp_error(e))?;

        Ok(sampling_client)
    }

    // -----------------------------------------------------------------
    // Sampler-driven turn: per-turn config refresh and failure recovery
    // -----------------------------------------------------------------

    // (See `SamplerFailureRecovery` enum near the bottom of the impl block.)

    /// Refresh auth and push a fresh `SamplerConfig` before each turn.
    pub(crate) async fn prepare_sampler_for_turn(&self) {
        self.refresh_token_if_expired().await;
        crate::auth::limits_pins::begin_pool_turn();
        let mut sampler_config = self.reconstruct_full_config().await;
        if self.tool_context.task_output_token_budget.is_some()
            || self.tool_context.sampler_retry_only_before_output
        {
            sampler_config.doom_loop_recovery = None;
        }
        // Carry over the session's per-chunk idle timeout via `SamplerConfig.idle_timeout_secs`
        sampler_config.idle_timeout_secs = Some(self.inference_idle_timeout.as_secs());
        if sampler_config
            .api_key
            .as_ref()
            .is_none_or(|key| key.trim().is_empty())
        {
            sampler_config.api_key = self.sampler_handle.current_api_key().await;
        }
        self.sampler_handle.update_config(sampler_config);
        // Mailbox is FIFO. Wait until UpdateConfig is applied so Submit
        // does not inherit spawn-time THRESHOLD (paused LocalSet Elapsed).
        let _ = self.sampler_handle.active_count().await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    /// Fold an auth remedy into a turn failure: its advice becomes the tail of the message.
    /// Its `turn_error_type` becomes the classification the client keys its re-auth prompt off.
    fn apply_auth_remedy(
        &self,
        remedy: &xai_grok_login::AuthRemedy,
        message: String,
        status_code: Option<u16>,
    ) -> (&'static str, String) {
        xai_grok_telemetry::unified_log::info(
            "auth: turn failure classified",
            Some(self.session_info.id.0.as_ref()),
            Some(serde_json::json!({
                "status_code": status_code,
                "remedy": format!("{remedy:?}"),
            })),
        );
        let message = match remedy.advice() {
            Some(advice) => format!("{message}\n\n{advice}"),
            None => message,
        };
        (remedy.turn_error_type(), message)
    }

    /// Terminal failure when consecutive Length salvages exceed the cap: executing more calls is not converging, so surface the pre-salvage `MaxTokensTruncation` failure.
    /// The sampler emitted only Completed events for these samples, so the error signal is recorded here.
    pub(crate) async fn fail_turn_length_salvage_exhausted(&self) -> acp::Error {
        let kind = xai_grok_sampler::SamplingErrorKind::MaxTokensTruncation;
        let message = xai_grok_sampling_types::SamplingError::MaxTokensTruncation.to_string();
        self.signals_handle().record_error_typed(kind.as_ref());
        self.log_terminal_failure(kind.as_ref(), None, &message);
        self.send_xai_notification(XaiSessionUpdate::RetryState(
            crate::extensions::notification::RetryState::Failed {
                error_type: kind.as_ref().to_owned(),
                message: message.clone(),
            },
        ))
        .await;
        acp::Error::internal_error().data(crate::sampling::error::terminal_error_data(
            message, None, kind,
        ))
    }

    /// Terminal failure for a turn the auth-retry budget gave up on — outside
    /// [`Self::handle_sampling_failure`], so it owes the client its own
    /// `RetryState::Failed` (the pager's re-auth prompt keys off it).
    pub(crate) async fn fail_turn_auth_budget_exhausted(&self, message: String) -> acp::Error {
        const STATUS: Option<u16> = Some(401);
        // Nested give-up while the parent sampler still talks is an inherit miss, not Operator /login.
        let (error_type, message) = if self.startup_hints.is_subagent {
            ("nested_auth", message)
        } else {
            match self.auth_manager.as_ref() {
                Some(auth_manager) => self.apply_auth_remedy(
                    &auth_manager.auth_remedy().after_retries_exhausted(),
                    message,
                    STATUS,
                ),
                None => ("auth", message),
            }
        };
        self.log_terminal_failure(error_type, STATUS, &message);
        self.send_xai_notification(XaiSessionUpdate::RetryState(
            crate::extensions::notification::RetryState::Failed {
                error_type: error_type.to_owned(),
                message: message.clone(),
            },
        ))
        .await;
        acp::Error::internal_error().data(crate::sampling::error::error_data_with_status(
            message, STATUS,
        ))
    }

    fn log_terminal_failure(&self, error_type: &str, status_code: Option<u16>, message: &str) {
        let auth = self
            .auth_manager
            .as_ref()
            .and_then(|am| am.current_or_expired());
        let reauthable = is_reauthable_failure(Some(error_type), message);
        xai_grok_telemetry::unified_log::warn(
            "turn.terminal_failure",
            Some(self.session_info.id.0.as_ref()),
            Some(serde_json::json!({
                "error_type": error_type,
                "status_code": status_code,
                "reauthable": reauthable,
                "auth_mode": auth.as_ref().map(|a| format!("{:?}", a.auth_mode)),
                "key_prefix": auth.as_ref().map(|a| xai_grok_auth::bearer_suffix(&a.key).to_owned()),
                "expires_at": auth
                    .as_ref()
                    .and_then(|a| a.expires_at.map(|e| e.to_string())),
                "message": crate::util::truncate(message, 300),
            })),
        );
    }

    /// The failed request's usage never arrived: fail the task budget closed (budgeted children) or mark the session totals incomplete.
    /// Send-only, not spawned: the mark must be in the actor's mailbox before the completing turn's billing epilogue reads the ledger.
    /// It must also land before a queued prompt promotes and resets the ledger.
    fn mark_turn_usage_unaccounted(self: &Arc<Self>) {
        if self.tool_context.task_output_token_budget.is_some() {
            self.tool_context.fail_task_output_usage_closed();
        } else {
            self.chat_state_handle
                .mark_usage_incomplete_nowait(true, true);
        }
    }

    /// Parent JWT that a missing-auth 401 can stamp.
    /// Nested turns prefer the JWT the live sampler is already talking with. AuthManager recovery
    /// can mint a different token that cli-chat-proxy still rejects.
    async fn stampable_nested_parent_bearer(&self) -> Option<String> {
        if self.startup_hints.is_subagent {
            // After login restamp, `live_api_key()` is the login JWT the waiting
            // parent conversation POSTs with. Returning None left nested
            // `reason=no auth context` without a retry, so chrome stayed on
            // Waiting for the model and nested still 401'd xai-grok-cli.
            if let Some(key) = self.sampler_handle.live_api_key() {
                return Some(key);
            }
            return self
                .sampler_handle
                .current_api_key()
                .await
                .filter(|key| !key.trim().is_empty());
        }
        if let Some(am) = self.auth_manager.as_ref()
            && let Some(key) = am
                .current_wire_valid()
                .or_else(|| am.current_or_expired())
                .map(|auth| auth.key)
                .filter(|key| !key.is_empty())
        {
            return Some(key);
        }
        if let Some(key) = self
            .chat_state_handle
            .get_credentials()
            .await
            .api_key
            .filter(|key| !key.is_empty())
        {
            return Some(key);
        }
        self.sampler_handle.current_api_key().await
    }

    /// Copy the live sampler JWT into chat credentials so compact reconstruct can stamp Authorization.
    /// Returns false when that key is already on chat credentials, so a retry does not repeat the same send.
    pub(crate) async fn stamp_live_sampler_jwt_into_chat(&self) -> bool {
        let Some(key) = self.stampable_nested_parent_bearer().await else {
            return false;
        };
        let already = self.chat_state_handle.get_credentials().await.api_key;
        if already.as_deref() == Some(key.as_str()) {
            return false;
        }
        self.set_chat_api_key(key).await;
        true
    }

    /// Nested send reached cli-chat-proxy with Token-Auth and no Bearer. Stamp the live
    /// sampler JWT and resubmit. A nested 401 after recovery (plain Unauthorized) resumes
    /// with the live sampler JWT in [`Self::try_resume_nested_401_with_live_sampler_jwt`].
    /// A parent (not nested) missing-auth stamp still fails closed on the same key.
    /// Parent `auth_kind=bearer` plus `reason=no auth context` does not stamp; that 401 keeps
    /// the WebLogin and OIDC hints. Nested still stamps. Empty-Bearer parent still stamps.
    /// Nested same-key 401 prepares the sampler again (reconstruct can drop Authorization) and
    /// resubmits as Sent so the charged budget can still exhaust.
    async fn try_stamp_parent_bearer_on_missing_auth(
        &self,
        message: &str,
        _credential: xai_grok_sampling_types::SentCredential,
    ) -> Option<SamplerFailureRecovery> {
        let nested = self.startup_hints.is_subagent;
        if !crate::extensions::notification::should_stamp_parent_bearer_on_missing_auth(
            message, nested,
        ) {
            return None;
        }
        let bearer = self.stampable_nested_parent_bearer().await?;
        let already = self.chat_state_handle.get_credentials().await.api_key;
        if already.as_deref() == Some(bearer.as_str()) {
            if nested {
                self.prepare_sampler_for_turn().await;
                return Some(SamplerFailureRecovery::RefreshAuthAndResubmit {
                    credential: xai_grok_sampling_types::SentCredential::Sent,
                    store: RecoveredStore::SessionToken,
                    rejected_bearer: already.clone().filter(|key| !key.trim().is_empty()),
                    recovered_bearer: already.filter(|key| !key.trim().is_empty()),
                });
            }
            return None;
        }
        tracing::info!(
            session_id = %self.session_info.id.0,
            "auth recovery: missing auth context, stamping parent bearer, retrying once"
        );
        xai_grok_telemetry::unified_log::info(
            "auth recovery: missing auth context, stamping parent bearer, retrying once",
            Some(self.session_info.id.0.as_ref()),
            None,
        );
        let rejected_bearer = already.filter(|key| !key.trim().is_empty());
        let recovered_bearer = Some(bearer.clone()).filter(|key| !key.trim().is_empty());
        self.set_chat_api_key(bearer).await;
        self.prepare_sampler_for_turn().await;
        Some(SamplerFailureRecovery::RefreshAuthAndResubmit {
            credential: xai_grok_sampling_types::SentCredential::Sent,
            store: RecoveredStore::SessionToken,
            rejected_bearer,
            recovered_bearer,
        })
    }

    /// Nested 401 after recovery, and the waiting **parent** 401 after login restamp:
    /// resume with the JWT the live sampler is talking with. That includes parent
    /// 401s that lack `reason=no auth context` (screenshot toast: Invalid or expired
    /// credentials. Please run grok-oss /login to re-authenticate).
    /// Called from `handle_sampling_failure` before compact / EndChildWithoutCompact.
    /// Nested skips AuthManager `try_recover_unauthorized` (Unlock/Prompt) and auth_transient.
    /// Same live JWT already on chat credentials is the string that 401'd: do not
    /// stamp it again as a fresh resume. Parent keeps WebLogin / OIDC. Nested
    /// does not loop. A later restamp (different `live_api_key`) may resume once.
    /// `current_api_key()` mailbox can be empty on current_thread before the actor
    /// runs; stamp the spawn / last-restamp JWT in that case.
    async fn try_resume_nested_401_with_live_sampler_jwt(
        &self,
        _credential: xai_grok_sampling_types::SentCredential,
    ) -> Option<SamplerFailureRecovery> {
        let key = if let Some(key) = self.sampler_handle.live_api_key() {
            key
        } else {
            self.sampler_handle
                .current_api_key()
                .await
                .filter(|key| !key.trim().is_empty())?
        };
        let already = self.chat_state_handle.get_credentials().await.api_key;
        if already.as_deref() == Some(key.as_str()) {
            return None;
        }
        tracing::info!(
            session_id = %self.session_info.id.0,
            "auth recovery: nested 401, stamping live sampler JWT, retrying"
        );
        xai_grok_telemetry::unified_log::info(
            "auth recovery: nested 401, stamping live sampler JWT, retrying",
            Some(self.session_info.id.0.as_ref()),
            None,
        );
        let rejected_bearer = already.filter(|key| !key.trim().is_empty());
        let recovered_bearer = Some(key.clone()).filter(|bearer| !bearer.trim().is_empty());
        self.set_chat_api_key(key).await;
        if self.startup_hints.is_subagent {
            self.prepare_sampler_for_turn().await;
        }
        // Parent prepare's refresh_token_if_expired overwrites chat credentials
        // with AuthManager recovered token. Reconstruct copies live_api_key.
        // The resubmit sends that live JWT, so provenance is Sent.
        Some(SamplerFailureRecovery::RefreshAuthAndResubmit {
            credential: xai_grok_sampling_types::SentCredential::Sent,
            store: RecoveredStore::SessionToken,
            rejected_bearer,
            recovered_bearer,
        })
    }

    /// Park eligibility for a credential-less 401: kill switch on, provably no credential on the
    /// wire, a self-healing remedy (manual-login stays terminal). One predicate so the two
    /// fail-closed gates cannot drift.
    /// Token-Auth without Bearer (`auth_kind=other`) is a stamp miss, not a wait for a token to land.
    fn uncharged_401_park_eligible(
        &self,
        am: &xai_grok_login::AuthManager,
        credential: xai_grok_sampling_types::SentCredential,
        message: &str,
    ) -> bool {
        self.uncharged_401_park_enabled
            && credential.is_missing()
            && am.auth_remedy().is_self_healing()
            && !crate::extensions::notification::is_nested_missing_auth_context(message)
    }

    /// Park outcome plus its log line; `dispatch_skipped` marks the already-parked arm.
    fn park_uncharged_401(
        &self,
        credential: xai_grok_sampling_types::SentCredential,
        dispatch_skipped: bool,
    ) -> SamplerFailureRecovery {
        tracing::warn!(
            session_id = %self.session_info.id.0,
            dispatch_skipped,
            "auth recovery: credential-less 401, parking on uncharged resubmit"
        );
        xai_grok_telemetry::unified_log::warn(
            "auth recovery: credential-less 401, parking on uncharged resubmit",
            Some(self.session_info.id.0.as_ref()),
            dispatch_skipped.then(|| serde_json::json!({ "dispatch": "skipped_already_parked" })),
        );
        SamplerFailureRecovery::RefreshAuthAndResubmit {
            credential,
            store: RecoveredStore::SessionToken,
            rejected_bearer: None,
            recovered_bearer: None,
        }
    }

    /// Classify a terminal sampler failure and decide recovery.
    /// `transient`: turn-loop retry state (the loop owns the counters).
    /// `park`: already parked — a still-credential-less 401 re-parks without a recovery dispatch.
    /// Tools recorded this session, plus assistant and tool-result text.
    /// User prompt text is not a blocker report.
    async fn owed_l2_work_now(
        &self,
    ) -> xai_grok_tools::implementations::grok_build::task::repetitive_l2_session_end::OwedL2Work
    {
        use xai_grok_sampling_types::ConversationItem;
        use xai_grok_tools::implementations::grok_build::task::repetitive_l2_session_end::owed_l2_work_from_session_record;

        let mut names = self
            .signals_handle()
            .snapshot()
            .await
            .map(|signals| signals.tools_used)
            .unwrap_or_default();
        let conversation = self.chat_state_handle.get_conversation().await;
        let mut transcript = String::new();
        for item in &conversation {
            match item {
                ConversationItem::Assistant(assistant) => {
                    if !assistant.content.is_empty() {
                        transcript.push_str(&assistant.content);
                        transcript.push('\n');
                    }
                    for call in &assistant.tool_calls {
                        names.push(call.name.clone());
                    }
                }
                ConversationItem::ToolResult(result) if !result.content.is_empty() => {
                    transcript.push_str(&result.content);
                    transcript.push('\n');
                }
                _ => {}
            }
        }
        owed_l2_work_from_session_record(&names, &transcript)
    }

    /// Unfinished ordinary L2 (depth 1, not once-run) must not end on this stop.
    /// Other depths stay on the fatal internal-error path.
    async fn unfinished_ordinary_l2_must_stay_up(
        &self,
        error: &xai_grok_sampler::SamplingErrorInfo,
    ) -> bool {
        use xai_grok_tools::implementations::grok_build::task::repetitive_l2_session_end::{
            RepetitiveGenerationSessionEnd, repetitive_generation_session_end,
        };

        if error.kind != xai_grok_sampler::SamplingErrorKind::RepetitiveGeneration {
            return false;
        }
        if !self.is_ordinary_l2_coordinator() {
            return false;
        }
        let owed = self.owed_l2_work_now().await;
        repetitive_generation_session_end(true, owed) == RepetitiveGenerationSessionEnd::StayUp
    }

    /// Main-session 429s belong to the sampler. Exhaust; do not RefreshAuthAndResubmit.
    async fn rate_limited_exhausted(
        &self,
        status_code: Option<u16>,
        detailed_message: String,
        rate_limit_waits: u32,
    ) -> acp::Error {
        self.log_terminal_failure("rate_limited", status_code, &detailed_message);
        self.send_xai_notification(XaiSessionUpdate::RetryState(
            crate::extensions::notification::RetryState::Exhausted {
                attempts: rate_limit_waits,
                reason: detailed_message.clone(),
                is_rate_limited: true,
            },
        ))
        .await;
        acp::Error::new(
            crate::sampling::error::RATE_LIMITED_ERROR_CODE,
            "Rate limited".to_string(),
        )
        .data(detailed_message)
    }

    pub(crate) async fn handle_sampling_failure(
        self: &Arc<Self>,
        error: xai_grok_sampler::SamplingErrorInfo,
        rate_limit_waits: u32,
        transient: TransientRetryState,
        mid_salvage_continuation: bool,
        park: TurnParkState,
    ) -> Result<SamplerFailureRecovery, acp::Error> {
        use xai_grok_sampler::SamplingErrorKind;
        let (streamed_output, mid_stream_retries) = self.live_streamed_retry_fields();
        let transient = transient.overlay_live_streamed(streamed_output, mid_stream_retries);

        // Every pool slot already returned an exhausted-limit error. This is
        // not a rejected login: do not refresh auth.json or resubmit the turn.
        // Class 1 may emit Auth or Api; RetryState::Failed still has no status
        // field, so the pager matches this message as a usage/credit limit.
        if matches!(error.kind, SamplingErrorKind::Auth | SamplingErrorKind::Api)
            && error.message.starts_with("Every pool slot is out (")
            && error.message.contains("; last: exhausted)")
        {
            self.mark_turn_usage_unaccounted();
            self.log_terminal_failure("api", Some(402), &error.message);
            self.send_xai_notification(XaiSessionUpdate::RetryState(
                crate::extensions::notification::RetryState::Failed {
                    error_type: "api".to_string(),
                    message: error.message.clone(),
                },
            ))
            .await;
            let data = crate::sampling::error::terminal_error_data(
                error.message,
                Some(402),
                SamplingErrorKind::Api,
            );
            return Err(acp::Error::internal_error().data(data));
        }

        // On an in-flight salvage continuation, a max-tokens failure or a probable context overflow is not terminal.
        // Return before the budgeted-child rewrites so the marker survives for workflow children.
        // The request's usage never arrived; account for it fail-closed.
        let encrypted_content_mismatch = matches!(error.kind, SamplingErrorKind::Api)
            && error.status_code == Some(400)
            && error.message.contains("encrypted_content");
        let quiet_mid_salvage = mid_salvage_continuation
            && (error.kind == SamplingErrorKind::MaxTokensTruncation
                || xai_grok_sampling_types::is_context_length_error(&error.message)
                || (!matches!(
                    error.kind,
                    SamplingErrorKind::Auth | SamplingErrorKind::RateLimited
                ) && !encrypted_content_mismatch
                    && self.estimate_exceeds_error_context_window(&error).await));
        if quiet_mid_salvage {
            self.mark_turn_usage_unaccounted();
            let mut data = crate::sampling::error::terminal_error_data(
                error.message,
                error.status_code,
                SamplingErrorKind::MaxTokensTruncation,
            );
            // Two populations for rollout sizing: either the continuation was unsalvageable at the cap, or the request no longer fit.
            // Unsalvageable means empty or a truncated tool-call tail; the sampler folds both into `MaxTokensTruncation` `terminal_error_data` returns the object shape for `MaxTokensTruncation`.
            // Guard rather than index-assign so a shape change cannot panic here.
            if let Some(obj) = data.as_object_mut() {
                obj.insert(
                    crate::sampling::error::SALVAGE_CAUSE_KEY.to_owned(),
                    serde_json::json!(if error.kind == SamplingErrorKind::MaxTokensTruncation {
                        crate::sampling::error::SALVAGE_CAUSE_EMPTY
                    } else {
                        crate::sampling::error::SALVAGE_CAUSE_OVERFLOW
                    }),
                );
            }
            return Err(acp::Error::internal_error().data(data));
        }

        if self.tool_context.task_output_token_budget.is_some() {
            self.tool_context.fail_task_output_usage_closed();
            let message = format!(
                "budgeted workflow child model request failed; output grant exhausted: {}",
                error.message
            );
            self.log_terminal_failure("output_budget_usage_unknown", error.status_code, &message);
            return Err(acp::Error::internal_error().data(message));
        }
        if self.tool_context.sampler_retry_only_before_output {
            self.mark_turn_usage_unaccounted();
            let message = format!(
                "workflow child model request failed; usage may understate real spend: {}",
                error.message
            );
            self.log_terminal_failure(
                "workflow_child_sampling_failed",
                error.status_code,
                &message,
            );
            return Err(acp::Error::internal_error().data(message));
        }
        // Nested 401 after recovery, waiting parent `reason=no auth context`,
        // and waiting parent 401s that lack that reason (screenshot toast:
        // Invalid or expired credentials. Please run grok-oss /login). Resume
        // with the live sampler JWT BEFORE compact / EndChildWithoutCompact.
        // Nested skips Unlock. After login restamp, that JWT is the login JWT
        // the waiting parent conversation POSTs with, not spawn-time xai-grok-cli.
        // Same live JWT already on chat credentials returns None inside the
        // helper: parent keeps Unlock / OIDC, nested does not resume forever.
        if (matches!(error.kind, SamplingErrorKind::Auth) || error.status_code == Some(401))
            && let Some(recovery) = self
                .try_resume_nested_401_with_live_sampler_jwt(error.credential)
                .await
        {
            return Ok(recovery);
        }
        // An L3 specialist, and a once-run nested role, does not auto-compact.
        // `never_auto_compact` is that gate (not `is_l3_session` alone).
        // Full is the session sampling window at or over (`>=`). A catalog
        // window on the error must not replace it. Missing model metadata
        // still uses the session window. An ordinary L2 skips this arm.
        if self.never_auto_compact() {
            let session_cw = self
                .effective_sampling_window()
                .await
                .map(|cw| cw.get())
                .filter(|cw| *cw > 0);
            let error_cw = error
                .model_metadata
                .as_ref()
                .and_then(|m| m.context_window)
                .filter(|cw| *cw > 0);
            if let Some(cw) = session_cw.or(error_cw) {
                let estimated_total = self.chat_state_handle.get_estimated_total_tokens().await;
                if estimated_total >= cw {
                    tracing::info!(
                        session_id = %self.session_info.id,
                        estimated_total,
                        context_window = cw,
                        "nested window is full; ending child without compact"
                    );
                    return Ok(SamplerFailureRecovery::EndChildWithoutCompact);
                }
            }
        }

        // Never compact mid-salvage: the rewrite would drop the continue reminder and split the joined report
        // Genuine overflows already completed truncated in the quiet arm above
        // The remaining mid-salvage kinds (rate limit) take their terminal arms below
        if !mid_salvage_continuation && self.should_compact_on_error(&error).await {
            // Compact against the session sampling window already in chat-state
            // (catalog on L1, nested 200k on L2). Http/timeout errors have
            // `model_metadata: None`; catalog 500k on a 5xx must not replace
            // a nested 200k session window.
            let session_cw = self
                .effective_sampling_window()
                .await
                .map(|cw| cw.get())
                .filter(|cw| *cw > 0);
            let error_cw = error
                .model_metadata
                .as_ref()
                .and_then(|m| m.context_window)
                .filter(|cw| *cw > 0);
            let Some(cw) = session_cw.or(error_cw) else {
                let message = "Context overflow recovery has no sampling window".to_string();
                self.log_terminal_failure("context_length", error.status_code, &message);
                return Err(acp::Error::internal_error().data(message));
            };
            {
                let total_tokens = self.chat_state_handle.get_estimated_total_tokens().await;
                let percentage = xai_token_estimation::usage_percentage_u8(total_tokens, cw);

                // Update the in-memory sampling config's `context_window` if the model reported a different value (mirror the legacy path's bookkeeping)
                if let Some(mut cfg) = self.chat_state_handle.get_sampling_config().await
                    && let Some(new_cw) = std::num::NonZeroU64::new(cw)
                    && self.compaction.context_window_override.is_none()
                {
                    if new_cw.get() > self.compaction.model_context_window.get() {
                        self.compaction.model_context_window.set(new_cw.get());
                    }
                    let economic = crate::util::config::apply_economic_context_cap(
                        self.compaction.model_context_window.get().max(new_cw.get()),
                        self.compaction.economic_mode.get(),
                    );
                    let effective = crate::util::config::session_catalog_window(
                        economic,
                        self.startup_hints.is_subagent,
                    );
                    cfg.context_window = std::num::NonZeroU64::new(effective).unwrap_or(new_cw);
                    self.chat_state_handle.update_sampling_config(cfg);
                }

                let trigger_info = compaction::AutoCompactTriggerInfo {
                    tokens_used: total_tokens,
                    context_window: cw,
                    percentage,
                    reason_override: None,
                };
                if let Err(e) = Box::pin(self.run_compact_only(trigger_info, false)).await {
                    if Self::is_auth_compact_error(&e) {
                        return Err(self.surface_compact_auth_failure(e).await);
                    }
                    // Cancelled compact must not CompactAndResubmit (that
                    // re-arms AUTO while the operator is trying to type).
                    return Err(e);
                }
                return Ok(SamplerFailureRecovery::CompactAndResubmit);
            }
        }

        // Telemetry and notification for terminal failures
        // The drainer already recorded `record_error_typed` from the `SamplingEvent::Failed` event
        // Here we send the `RetryState::Failed` notification, which the drainer intentionally skips because it would fire mid-retry
        let detailed_message = if error.kind == SamplingErrorKind::IdleTimeout {
            crate::sampling::error::idle_timeout_info_user_message(
                &error,
                self.inference_idle_timeout.as_secs(),
            )
        } else {
            error.message.clone()
        };

        // Nested missing-auth, or parent empty-Bearer missing-auth. Stamp the live sampler JWT.
        // Do not park 50 uncharged resubmits. Do not stamp a parent `auth_kind=bearer` 401.
        // Nested missing-auth that does not stamp still uses recoveredBearer (pager), not this arm.
        // Plain nested 401 already resumed with the live sampler JWT before compact.
        if crate::extensions::notification::should_stamp_parent_bearer_on_missing_auth(
            &detailed_message,
            self.startup_hints.is_subagent,
        ) {
            if let Some(recovery) = self
                .try_stamp_parent_bearer_on_missing_auth(&detailed_message, error.credential)
                .await
            {
                return Ok(recovery);
            }
        }

        // 2. Encrypted-content mismatch: friendly error, no retry.
        //    Detect via the BadRequest and "encrypted_content" message pattern that `SamplingError::is_encrypted_content_error` used in the legacy path
        if encrypted_content_mismatch {
            self.signals_handle()
                .record_error_typed("encrypted_content_mismatch");
            let friendly = "This session's conversation history is incompatible \
                            with the current model. Please start a new session."
                .to_string();
            self.log_terminal_failure("encrypted_content_mismatch", error.status_code, &friendly);
            self.send_xai_notification(XaiSessionUpdate::RetryState(
                crate::extensions::notification::RetryState::Failed {
                    error_type: "encrypted_content_mismatch".to_string(),
                    message: friendly.clone(),
                },
            ))
            .await;
            return Err(acp::Error::invalid_params().data(friendly));
        }

        if matches!(error.kind, SamplingErrorKind::RateLimited) {
            return Err(self
                .rate_limited_exhausted(error.status_code, detailed_message, rate_limit_waits)
                .await);
        }

        // Auth-401 recovery only applies to refreshable session-token auth (the stable gate, not `creds.auth_type`).
        // A static api-key isn't refreshable, so retrying re-sends the same rejected bearer and 401-loops the turn See `crate::agent::auth_method::session_token_auth_gate`.
        // One sampling-config snapshot drives every arm-4 decision, so the provider resolution and the gate can't disagree mid-model-switch.
        let (failed_model_id, failed_base_url) = self
            .chat_state_handle
            .get_sampling_config()
            .await
            .map(|c| (c.model, c.base_url))
            .unwrap_or_default();

        // Provider-backed models recover via arm 4c below
        // The provider is resolved before the eligibility check so its warnings stay quiet for a 401 that 4c handles
        let auth_provider =
            if matches!(error.kind, SamplingErrorKind::Auth) || error.status_code == Some(401) {
                self.model_auth_provider(&failed_model_id)
            } else {
                None
            };

        let auth_recovery_eligible = matches!(error.kind, SamplingErrorKind::Auth) && {
            let gate = self.auth_gate(&failed_model_id, &failed_base_url);
            let eligible = gate.active();
            // Log the Unknown-BYOK decision (eligible or not) so a session still 401ing shows whether refresh fired
            self.log_auth_gate_unknown("handle_sampling_failure", gate, &failed_base_url);
            if !eligible && auth_provider.is_none() {
                tracing::warn!(
                    session_id = %self.session_info.id.0,
                    is_session_based = gate.is_session_based,
                    model_byok = gate.model_byok.as_ref(),
                    endpoint_is_first_party = gate.endpoint_is_first_party,
                    "auth recovery: sampler 401 not refreshable (api-key auth) — surfacing 401",
                );
                xai_grok_telemetry::unified_log::warn(
                    "auth recovery: sampler 401 not eligible (api-key auth)",
                    Some(self.session_info.id.0.as_ref()),
                    Some(serde_json::json!({
                        "kind": error.kind.as_ref(),
                        "status_code": error.status_code,
                        "is_session_based": gate.is_session_based,
                        "model_byok": gate.model_byok.as_ref(),
                        "endpoint_is_first_party": gate.endpoint_is_first_party,
                    })),
                );
            }
            eligible
        };

        // A provider-backed model is BYOK, so its gate is inactive and the session arm (4b) can't fire; provider recovery (4c) is exclusive
        // Assert it so a future gate change trips here, not double-recovers.
        debug_assert!(
            !(auth_recovery_eligible && auth_provider.is_some()),
            "a provider-backed model must not be session-recovery-eligible"
        );

        // Observability: a 401 that did NOT classify as `Auth` kind bypasses the session arm 4b; only provider-backed models recover (4c)
        // Make that decision visible; it is otherwise indistinguishable from a failed refresh in the unified log
        if !matches!(error.kind, SamplingErrorKind::Auth)
            && error.status_code == Some(401)
            && auth_provider.is_none()
        {
            xai_grok_telemetry::unified_log::warn(
                "auth recovery: sampler 401 not eligible (non-auth error kind)",
                Some(self.session_info.id.0.as_ref()),
                Some(serde_json::json!({
                    "kind": error.kind.as_ref(),
                    "status_code": error.status_code,
                })),
            );
        }

        // Nested 401 already resumed with the live sampler JWT above (no Unlock).
        // Last-resort recovery used to short-circuit on whatever is in memory, so it reported success with the bearer the server had just rejected.
        // That bearer was resubmitted until the turn's retry budget ran out. Recovery already walks disk adoption and the authority first.
        // Missing-auth-context already tried a one-shot stamp above. Do not park it.
        if !self.startup_hints.is_subagent
            && !crate::extensions::notification::is_nested_missing_auth_context(&detailed_message)
            && auth_recovery_eligible
            && let Some(ref am) = self.auth_manager
        {
            // Already parked and still credential-less: re-park without a recovery dispatch.
            // A parked turn makes at most one recovery attempt (the pre-park one): each dispatch is up to two counted.
            // IdP attempts and `OidcRefresher` escalates five into a process-wide permanent verdict, so 50 parked cycles must not drive refreshes — the escalation-aware proactive loop owns refresh while parked.
            if park.is_parked()
                && self.uncharged_401_park_eligible(am, error.credential, &detailed_message)
            {
                return Ok(self.park_uncharged_401(error.credential, true));
            }
            let rejected_bearer = self
                .sampler_handle
                .live_api_key()
                .filter(|key| !key.trim().is_empty())
                .or_else(|| {
                    am.current_wire_valid()
                        .or_else(|| am.current_or_expired())
                        .map(|auth| auth.key)
                        .filter(|key| !key.trim().is_empty())
                });
            if am
                .try_recover_unauthorized(xai_grok_login::recovery::RecoverySource::Turn)
                .await
            {
                tracing::info!(session_id = %self.session_info.id.0, "auth recovery: sampler 401, recovered, retrying");
                xai_grok_telemetry::unified_log::info(
                    "auth recovery: sampler 401, recovered, retrying",
                    Some(self.session_info.id.0.as_ref()),
                    None,
                );
                if !park.is_parked() {
                    self.prepare_sampler_for_turn().await;
                }
                let recovered_bearer = self
                    .sampler_handle
                    .live_api_key()
                    .filter(|key| !key.trim().is_empty())
                    .or_else(|| {
                        am.current_wire_valid()
                            .map(|auth| auth.key)
                            .filter(|key| !key.trim().is_empty())
                    });
                if matches!(error.kind, SamplingErrorKind::RateLimited)
                    && !self.startup_hints.is_subagent
                {
                    return Err(self
                        .rate_limited_exhausted(
                            error.status_code,
                            detailed_message,
                            rate_limit_waits,
                        )
                        .await);
                }
                return Ok(SamplerFailureRecovery::RefreshAuthAndResubmit {
                    credential: error.credential,
                    store: RecoveredStore::SessionToken,
                    rejected_bearer,
                    recovered_bearer,
                });
            }
            tracing::warn!(session_id = %self.session_info.id.0, "auth recovery: sampler 401, refresh failed");
            // `park_enabled` makes a kill-switch flip observable; `credential`
            // distinguishes a Sent/Unknown refusal from a remedy refusal.
            xai_grok_telemetry::unified_log::warn(
                "auth recovery: sampler 401, refresh failed",
                Some(self.session_info.id.0.as_ref()),
                Some(serde_json::json!({
                    "park_enabled": self.uncharged_401_park_enabled,
                    "credential": error.credential,
                })),
            );
            if !park.is_parked()
                && let Some(recovery) = self
                    .try_stamp_parent_bearer_on_missing_auth(&detailed_message, error.credential)
                    .await
            {
                return Ok(recovery);
            }
            // The 401 says nothing about the missing credential: park instead of failing the turn.
            // Do not add `prepare_sampler_for_turn` here — a prepare's refresh would count against the shared escalation budget.
            // Missing-auth-context is a stamp miss: one stamp, then stop. Do not park 50 times.
            if self.uncharged_401_park_eligible(am, error.credential, &detailed_message) {
                return Ok(self.park_uncharged_401(error.credential, false));
            }
        }

        // 4c. Auth failure or bare 401 on a provider-backed model (gateway 401s can classify under other error kinds).
        if let Some(ref provider) = auth_provider
            && let Some((rejected_bearer, recovered_bearer)) =
                self.try_provider_401_recovery(provider).await
        {
            if !park.is_parked() {
                self.prepare_sampler_for_turn().await;
            }
            let recovered_bearer = Some(recovered_bearer).filter(|key| !key.trim().is_empty());
            if matches!(error.kind, SamplingErrorKind::RateLimited)
                && !self.startup_hints.is_subagent
            {
                return Err(self
                    .rate_limited_exhausted(error.status_code, detailed_message, rate_limit_waits)
                    .await);
            }
            return Ok(SamplerFailureRecovery::RefreshAuthAndResubmit {
                credential: error.credential,
                store: RecoveredStore::AuthProvider,
                rejected_bearer,
                recovered_bearer,
            });
        }

        if !park.is_parked()
            && let Some(recovery) = self
                .try_stamp_parent_bearer_on_missing_auth(&detailed_message, error.credential)
                .await
        {
            return Ok(recovery);
        }

        // Parked 5xx stays parked. RetryTransient unparks; a skipped retry is Internal error.
        if park.is_parked() && transient_retry_eligible(&error) {
            return Ok(self.park_uncharged_401(error.credential, true));
        }

        // 4d. Bounded resubmit, after the auth arms, before the terminal paths.
        //     Budgeted workflow children stay terminal (guards above)
        if transient_retry_eligible(&error)
            && if self.startup_hints.is_subagent {
                self.transient_retry_enabled && error.status_code == Some(500)
            } else {
                transient.enabled
            }
        {
            let reasoning_only_stall_deadline_hit =
                matches!(error.kind, SamplingErrorKind::IdleTimeout) && {
                    let cap = self.streaming_turn_capture.lock();
                    let no_text = cap.response_text.is_empty()
                        && cap.text_chunks == 0
                        && cap.segments.iter().all(|segment| {
                            segment.response_text.is_empty() && segment.text_chunks == 0
                        });
                    no_text
                        && cap.first_reasoning_at.is_some_and(|started| {
                            started.elapsed() >= REASONING_ONLY_STALL_DEADLINE
                        })
                };
            if transient.budget_remaining(transient_retry_window(self.inference_idle_timeout))
                && !reasoning_only_stall_deadline_hit
            {
                // Count intercepted attempts; section 5 sees only the final one.
                if matches!(error.kind, SamplingErrorKind::IdleTimeout) {
                    self.signals_handle().record_idle_timeout();
                    // GitHub #372: hop before RetryTransient so the next sample
                    // is not the hung slot. Nested IdleTimeout never reaches
                    // here (500-only gate). Exhausted budget stays terminal.
                    self.hop_pooled_slot_after_idle_timeout().await;
                }
                return Ok(SamplerFailureRecovery::RetryTransient {
                    kind: error.kind,
                    status_code: error.status_code,
                });
            }
            xai_grok_telemetry::unified_log::error(
                "shell.turn.transient_retry_exhausted",
                Some(self.session_info.id.0.as_ref()),
                Some(serde_json::json!({
                    "kind": error.kind.as_ref(),
                    "status_code": error.status_code,
                    "step_retries_used": transient.step_attempts,
                    "prompt_retries_used": transient.prompt_attempts,
                    "episode_elapsed_ms": transient
                        .episode_start
                        .map_or(0, |s| s.elapsed().as_millis() as u64),
                    "max_retries": if transient.streamed_output {
                        MAX_RETRIES_AFTER_STREAMED_OUTPUT
                    } else {
                        transient_display_ceiling(transient.step_attempts, transient.prompt_attempts)
                    },
                    "streamed_output": transient.streamed_output,
                    "mid_stream_retries": transient.mid_stream_retries,
                })),
            );
        }

        let detailed_message = if transient.enabled
            && transient.post_output_cap_exhausted()
            && transient_retry_eligible(&error)
        {
            let suffix = match error.kind {
                SamplingErrorKind::IdleTimeout => "idle timeout after streamed output".to_string(),
                _ => match error.status_code {
                    Some(status) => {
                        format!("HTTP status {status}, error.kind {}", error.kind.as_ref())
                    }
                    None => format!("error.kind {}", error.kind.as_ref()),
                },
            };
            format!(
                "{detailed_message} Stopped after {} retries ({suffix}).",
                transient.mid_stream_retries
            )
        } else {
            detailed_message
        };

        // 5. Idle timeout: record it; the generic notification and the fatal error follow.
        if matches!(error.kind, SamplingErrorKind::IdleTimeout) {
            self.signals_handle().record_idle_timeout();
        }

        // 5b.
        // Empty response: log structured context for debugging.
        // The model completed the stream but produced no visible content This is common with reasoning-heavy models after a successful tool call Log the full context so this is diagnosable from telemetry.
        if matches!(error.kind, SamplingErrorKind::EmptyResponse) {
            if let Some(ref ctx) = error.empty_response_context {
                tracing::warn!(
                    empty_response = true,
                    empty_reason = ctx.reason.as_ref(),
                    had_reasoning = ctx.had_reasoning,
                    content_len = ctx.content_len,
                    tool_call_count = ctx.tool_call_count,
                    completion_tokens = ctx.completion_tokens.unwrap_or(0),
                    reasoning_tokens = ctx.reasoning_tokens.unwrap_or(0),
                    finish_reason = ctx.finish_reason_str(),
                    first_choice_seen = ctx.first_choice_seen,
                    model = %ctx.model,
                    "empty response after retries exhausted: {reason}",
                    reason = ctx.reason,
                );
                // Stamp the doomloop magnitude onto the out-of-band capture
                // `streaming_partial.json` then records reasoning-token volume even when the reasoning text itself was clipped at the byte cap
                // This runs on the turn loop before the turn-end take, so the counts are included when the capture is uploaded
                {
                    let mut cap = self.streaming_turn_capture.lock();
                    cap.reasoning_tokens = ctx.reasoning_tokens;
                    cap.completion_tokens = ctx.completion_tokens;
                    cap.finish_reason = ctx.finish_reason.clone();
                    cap.empty_reason = Some(ctx.reason.as_ref().to_owned());
                }
            }
            self.signals_handle().record_error_typed("empty_response");
        }

        // 5c and 5d. Auth diagnostics for sampling failures.
        let auth_mode = self
            .auth_manager
            .as_ref()
            .and_then(|am| am.current_or_expired())
            .map(|a| a.auth_mode)
            .unwrap_or(xai_grok_login::AuthMode::ApiKey);
        let auth_mode_str = format!("{auth_mode:?}");
        let client_version = xai_grok_version::VERSION;

        // 5c. Legacy WebLogin auth: always show a deprecation message regardless of error type.
        if auth_mode == xai_grok_login::AuthMode::WebLogin {
            let msg = format!(
                "{detailed_message}\n\n\
                 You are using a deprecated authentication method (WebLogin).\n\
                 This auth method is no longer supported and will cause errors.\n\n\
                 To fix: run `grok update`, then `grok logout`, then `grok login` to re-authenticate with OAuth2.\n\n\
                 Version: {client_version}"
            );
            self.log_terminal_failure("legacy_auth", error.status_code, &msg);
            self.send_xai_notification(XaiSessionUpdate::RetryState(
                crate::extensions::notification::RetryState::Failed {
                    error_type: "legacy_auth".to_string(),
                    message: msg.clone(),
                },
            ))
            .await;
            return Err(acp::Error::internal_error().data(msg));
        }

        // 5d. Enriched error for 404 model-not-found and 401 auth errors.
        //     Includes auth mode, client version, and available models.
        let is_model_404 =
            error.status_code == Some(404) && detailed_message.contains("does not exist");
        let is_auth_401 =
            error.status_code == Some(401) || matches!(error.kind, SamplingErrorKind::Auth);

        let detailed_message = if is_model_404 || is_auth_401 {
            let current_model = self
                .chat_state_handle
                .get_sampling_config()
                .await
                .map(|c| c.model)
                .unwrap_or_else(|| "unknown".to_string());

            let available: Vec<String> = self
                .models_manager
                .models()
                .values()
                .map(|m| m.model.clone())
                .collect();

            let mut msg = format!("{detailed_message}\n");
            msg.push_str(&format!("\n  Model:     {current_model}"));
            msg.push_str(&format!("\n  Auth:      {auth_mode_str}"));
            if let Some(ref provider) = auth_provider {
                msg.push_str(&format!(
                    "\n  Provider:  [auth_provider.{}] (check the provider command and the debug log)",
                    provider.name
                ));
            }
            msg.push_str(&format!("\n  Version:   {client_version}"));
            if available.is_empty() {
                msg.push_str("\n  Available: (none)");
            } else {
                msg.push_str(&format!("\n  Available: {}", available.join(", ")));
            }

            if is_model_404 && !available.iter().any(|m| m == &current_model) {
                msg.push_str(&format!(
                    "\n\n  '{}' is not in your available models.",
                    current_model
                ));
                msg.push_str("\n  Switch models with /model or start a new session.");
            }

            msg
        } else {
            detailed_message
        };

        // Generic terminal error.
        // Tag context-window overflow distinctly so the pager can collapse it into one actionable prompt.
        // Structured size code first, message text as fallback — same order as the compaction classifiers.
        let error_type = if error
            .error_code
            .as_ref()
            .is_some_and(xai_grok_sampling_types::ApiErrorCode::is_size_overflow)
            || xai_grok_sampling_types::is_context_length_error(&error.message)
        {
            crate::extensions::notification::CONTEXT_LENGTH_ERROR_TYPE
        } else {
            error.kind.as_ref()
        };
        let (error_type, detailed_message) =
            if crate::extensions::notification::is_nested_missing_auth_context(&error.message) {
                // Nested bearer + xai-grok-cli + no auth context is an inherit
                // miss. Tagging it `auth_transient` painted "Authentication
                // temporarily unavailable" and replaced resume. Keep `auth` so
                // is_reauthable_failure (nested check) still skips /login and
                // the pager retries with the live parent sampler JWT.
                ("auth", detailed_message)
            } else if self.startup_hints.is_subagent {
                // Nested 401 while the parent still talks is recoveredBearer,
                // not AuthManager Unlock / SelfHealing auth_transient chrome.
                (error_type, detailed_message)
            } else {
                match self.auth_manager.as_ref() {
                    Some(auth_manager) if error_type == "auth" => self.apply_auth_remedy(
                        &auth_manager.auth_remedy(),
                        detailed_message,
                        error.status_code,
                    ),
                    _ => (error_type, detailed_message),
                }
            };
        let detailed_message =
            if xai_grok_sampling_types::is_console_team_prepaid_message(&detailed_message) {
                xai_grok_sampling_types::error::credit_exhausted_user_message(&detailed_message)
            } else {
                detailed_message
            };
        if self.unfinished_ordinary_l2_must_stay_up(&error).await {
            tracing::info!(
                session_id = %self.session_info.id,
                "unfinished ordinary L2 repeated the same sentence; session stays up"
            );
            return Ok(SamplerFailureRecovery::StayUpUnfinishedL2);
        }
        self.log_terminal_failure(error_type, error.status_code, &detailed_message);
        self.send_xai_notification(XaiSessionUpdate::RetryState(
            crate::extensions::notification::RetryState::Failed {
                error_type: error_type.to_string(),
                message: detailed_message.clone(),
            },
        ))
        .await;
        Err(
            acp::Error::internal_error().data(crate::sampling::error::terminal_error_data(
                detailed_message,
                error.status_code,
                error.kind,
            )),
        )
    }

    /// The window after a server overflow at `server_window`: a selection that fits stays, a larger one is cleared.
    pub(in crate::session) fn context_window_after_overflow(
        &self,
        cfg: &xai_grok_sampling_types::SamplingConfig,
        server_window: std::num::NonZeroU64,
    ) -> std::num::NonZeroU64 {
        let selection = crate::session::handle::load_context_window_selection(
            &self.compaction.context_window_selection,
        );
        let Some(selection) = selection.filter(|selection| *selection == cfg.context_window) else {
            return server_window;
        };
        if selection <= server_window {
            return selection;
        }

        self.compaction
            .context_window_selection
            .store(0, std::sync::atomic::Ordering::Relaxed);

        // The summary and clients key models by catalog id, not by the routing slug `cfg.model` may hold
        let model_id = self
            .models_manager
            .catalog_key(&cfg.model)
            .unwrap_or_else(|| acp::SessionModeId::new(cfg.model.clone()));
        let agent_name = self.agent.borrow().definition().name.clone();
        let _ = self
            .notifications
            .persistence_tx
            .send(PersistenceMsg::CurrentModel {
                model_id: model_id.clone(),
                agent: PersistedAgent::Named(agent_name),
                reasoning_effort: None,
                context_window: Some(None),
            });

        self.send_xai_notification_transient(XaiSessionUpdate::model_changed(
            model_id.0.to_string(),
            cfg.reasoning_effort.map(|effort| effort.to_string()),
            None,
        ));
        server_window
    }

    async fn wait_for_stream_drain(
        &self,
        request_id: &xai_grok_sampler::RequestId,
        stream_drained_rx: tokio::sync::oneshot::Receiver<()>,
        timeout_message: &'static str,
    ) -> StreamDrainOutcome {
        let outcome = stream_drain_outcome(stream_drained_rx).await;
        if outcome == StreamDrainOutcome::TimedOut {
            self.mark_stream_drain_timed_out(request_id);
            tracing::warn!("{timeout_message}");
        }
        outcome
    }

    /// Drive one turn through the sampler, pacing a subagent's 429s via `budget`.
    /// `Parked` resubmits skip every refresh-driving prepare (see the re-park arm);
    /// the wire bearer comes from the live resolver at send time.
    pub(crate) async fn run_turn_via_sampler(
        self: &Arc<Self>,
        request: ConversationRequest,
        budget: &mut RateLimitWaitBudget,
        transient: TransientRetryState,
        mid_salvage_continuation: bool,
        park: TurnParkState,
    ) -> Result<SamplerTurnOutcome, acp::Error> {
        // Per-turn auth refresh + sampler config push. Mirrors
        // `prepare_chat_completion(false)` from the legacy path.
        if !park.is_parked() {
            self.prepare_sampler_for_turn().await;
        }
        // Isolate from process-default SystemTime waits. Parked 429s must not
        // install a refresh resolver. Subagent pacers own the first 429.
        self.surface_rate_limits_to_pacer(0, budget.can_wait())
            .await;

        if !budget.can_wait() {
            // Main-session 429s belong here, never the pacer. The sampler surfaces
            // the first 429 immediately (DISABLED). One immediate resubmit is the
            // owned retry; a second 429 Exhausts (not RefreshAuthAndResubmit).
            if !self.startup_hints.is_subagent {
                return match Box::pin(self.submit_turn_request(request.clone())).await {
                    Ok(outcome) => Ok(outcome),
                    Err(info) => {
                        let info = coerce_rate_limited(*info);
                        let info = if is_rate_limited_sampling_error(&info) {
                            // First 429 already observed Retry-After onto this
                            // turn's rate_limit_home. A second submit on that
                            // home waits SystemTime while paused tests
                            // auto-advance the tokio timeout.
                            self.surface_rate_limits_to_pacer(1, false).await;
                            match Box::pin(self.submit_turn_request(request)).await {
                                Ok(outcome) => return Ok(outcome),
                                Err(info2) => coerce_rate_limited(*info2),
                            }
                        } else {
                            info
                        };
                        Box::pin(self.recover_from_sampling_failure(
                            info,
                            budget,
                            transient,
                            mid_salvage_continuation,
                            park,
                        ))
                        .await
                    }
                };
            }
            // Subagent with pacer disabled / explicit threshold: one submit.
            return match Box::pin(self.submit_turn_request(request)).await {
                Ok(outcome) => Ok(outcome),
                Err(info) => {
                    let info = coerce_rate_limited(*info);
                    Box::pin(self.recover_from_sampling_failure(
                        info,
                        budget,
                        transient,
                        mid_salvage_continuation,
                        park,
                    ))
                    .await
                }
            };
        }

        loop {
            match Box::pin(self.submit_turn_request(request.clone())).await {
                Ok(outcome) => {
                    budget.record_submission_accepted();
                    return Ok(outcome);
                }
                Err(info) => {
                    let info = coerce_rate_limited(*info);
                    let decision = budget.decide(&info);
                    let RateLimitWaitDecision::Wait { attempt, backoff } = decision else {
                        self.log_rate_limit_budget_spent(decision, &info);
                        return Box::pin(self.recover_from_sampling_failure(
                            info,
                            budget,
                            transient,
                            mid_salvage_continuation,
                            park,
                        ))
                        .await;
                    };
                    self.notify_rate_limit_wait(attempt, budget, backoff).await;
                    // Esc cancels a turn by aborting its task, so this await point is itself the cancellation point; no select needed
                    sleep(backoff).await;
                    // A token can expire across minutes of accumulated waits
                    // (parked turns skip it — see `run_turn_via_sampler`).
                    if !park.is_parked() {
                        self.prepare_sampler_for_turn().await;
                    }
                    self.surface_rate_limits_to_pacer(budget.attempts_used(), budget.can_wait())
                        .await;
                    self.turn_phases.record_sampling_retries(1);
                }
            }
        }
    }

    async fn submit_turn_request(
        self: &Arc<Self>,
        mut request: ConversationRequest,
    ) -> Result<SamplerTurnOutcome, Box<xai_grok_sampler::SamplingErrorInfo>> {
        let request_id = xai_grok_sampler::RequestId::random();
        self.turn_phases.record_sampling_request();
        let _sampling_phase = self.turn_phases.begin_sampling();
        let stream_drained_rx = {
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.turn_stream_drained.lock().insert(
                request_id.clone(),
                crate::session::acp_session::StreamOwnership {
                    generation: self.turn_phases.current_generation(),
                    waiter: Some(tx),
                },
            );
            rx
        };

        let request_id_str = request_id.as_str().to_string();
        let collected = {
            let gate_span = region!("turn.sampling_gate", Parent::Inherit);
            let _permit = acquire_subagent_sampling_permit(&self.sampling_gate).await;
            gate_span.close();
            let sampling_span = region!("turn.sampling", Parent::Inherit);
            // The sampler task has no tracing ancestor; this parents its HTTP span under the region
            // without holding it open.
            request.traceparent = xai_grok_otel::span_traceparent(sampling_span.span());
            self.sampler_handle
                .submit_and_collect_with_metadata(request_id.clone(), request)
                .await
        };
        let terminal_event_queued = collected.terminal_event_queued;
        let recovery_attempts = collected.doom_loop_recovery_attempts;
        let recovery_attempt_count = u32::try_from(recovery_attempts.len()).unwrap_or(u32::MAX);
        {
            // Cancel clears ownership before resetting the tally
            // Holding the ownership lock through reconciliation makes that boundary atomic
            // Either metadata lands before cancel and is then cleared, or cancel wins and this stale result cannot rebook the next turn
            let ownership = self.turn_stream_drained.lock();
            let counted = crate::session::doom_loop_telemetry::reconcile_request_metadata(
                &mut self.doom_loop_turn_tally.lock(),
                ownership.contains_key(&request_id),
                &request_id_str,
                &collected.doom_loop_signals,
                &recovery_attempts,
            );
            for (triggers, aborted_at_chunk) in counted {
                self.signals_handle()
                    .record_doom_loop_recovery_attempt(triggers, aborted_at_chunk);
            }
        }
        match collected.result {
            Ok((response, metrics)) => {
                // Current span is the turn span (this fn is inline-awaited from process_conversation_turn, no own #[instrument])
                let span = tracing::Span::current();
                span.record("request_id", request_id_str.as_str());
                if let Some(ttft) = metrics.time_to_first_token_ms {
                    span.record("ttft_ms", ttft as i64);
                }
                if metrics.attempts > 0 {
                    span.record("attempt", i64::from(metrics.attempts));
                }
                // A rewind/cancel clears ownership and drops the waiter
                // Do not commit that pre-boundary success or its metrics onto the restored turn
                // A real timeout remains fail-open
                if terminal_event_queued {
                    let _drain_span = region!("turn.stream_drain_barrier", Parent::Inherit);
                    if self
                        .wait_for_stream_drain(
                            &request_id,
                            stream_drained_rx,
                            "stream-drain barrier timed out; proceeding to emit tool calls",
                        )
                        .await
                        == StreamDrainOutcome::Revoked
                    {
                        return Err(Box::new(revoked_sampling_info()));
                    }
                } else if !self.turn_stream_drained.lock().contains_key(&request_id) {
                    return Err(Box::new(revoked_sampling_info()));
                }

                // The awaited result is authoritative for successful-request accounting once the request survives the turn boundary
                self.record_api_request_time();
                self.signals_handle()
                    .record_inference_metrics(metrics.clone());
                let confident_triggers = self
                    .doom_loop_recovery
                    .map(|policy| policy.confident_triggers(&response.doom_loop_signals))
                    .unwrap_or_default();
                if recovery_attempt_count > 0 && !confident_triggers.is_empty() {
                    let should_record = {
                        // Take the ownership lock, then the tally lock, the same order cancel uses to clear ownership and reset the tally
                        let ownership = self.turn_stream_drained.lock();
                        if ownership.contains_key(&request_id) {
                            let mut tally = self.doom_loop_turn_tally.lock();
                            let inserted = tally.mark_accepted_request(&request_id_str);
                            if inserted {
                                tally.merge_recovery_triggers(&confident_triggers);
                            }
                            inserted
                        } else {
                            false
                        }
                    };
                    if should_record {
                        self.signals_handle()
                            .record_doom_loop_accepted_after_budget(confident_triggers);
                    }
                }
                // A queued terminal event already released ownership when it was acknowledged above
                // Without one, release ownership after authoritative metadata accounting
                if !terminal_event_queued {
                    self.turn_stream_drained.lock().remove(&request_id);
                }
                Ok(SamplerTurnOutcome::Response(
                    Box::new(response),
                    Box::new(metrics),
                ))
            }
            Err(rich_err) => {
                // Detector labels are already merged from the awaited result.
                // Wait briefly for the UI/error event rail, then fail open so a stuck drainer cannot prevent recovery or turn teardown
                let original =
                    coerce_rate_limited(xai_grok_sampler::SamplingErrorInfo::from(&rich_err));
                if is_rate_limited_sampling_error(&original) {
                    // 429 waits belong to the pacer. Drain Revoked must not
                    // rewrite RateLimited, and the 5s barrier must not stack.
                    self.turn_stream_drained.lock().remove(&request_id);
                    return Err(Box::new(original));
                }
                let outcome = if terminal_event_queued {
                    self.wait_for_stream_drain(
                        &request_id,
                        stream_drained_rx,
                        "failed-event drain barrier timed out; continuing recovery",
                    )
                    .await
                } else if self
                    .turn_stream_drained
                    .lock()
                    .remove(&request_id)
                    .is_some()
                {
                    StreamDrainOutcome::Acknowledged
                } else {
                    StreamDrainOutcome::Revoked
                };
                Err(Box::new(error_after_stream_drain(outcome, original)))
            }
        }
    }

    /// Isolate this turn from a stacked shared SystemTime wait.
    /// Does not refresh credentials and does not install a bearer resolver
    /// (parked 429s must not drive a refresh).
    async fn surface_rate_limits_to_pacer(&self, generation: u32, pacer_owns_429: bool) {
        let mut sampler_config = self.reconstruct_sampling_config(false).await;
        if !self.startup_hints.is_subagent
            && let Some(live) = self.chat_state_handle.get_sampling_config().await
        {
            // Keep reconstruct credentials and TraceContextInjector. Overlay the
            // live mock host so ranked reconstruct does not retarget or hop
            // failover before classify under a paused LocalSet.
            sampler_config.base_url = live.base_url;
            sampler_config.model = live.model;
            sampler_config.api_backend = live.api_backend;
            sampler_config.context_window = live.context_window.get();
            sampler_config.extra_headers = live.extra_headers;
            sampler_config.query_params = live.query_params;
            sampler_config.env_http_headers = live.env_http_headers;
            sampler_config.max_completion_tokens = live.max_completion_tokens;
            sampler_config.temperature = live.temperature;
            sampler_config.top_p = live.top_p;
            sampler_config.mtls_cert_dir = live.mtls_cert_dir;
            sampler_config.max_request_bytes = live.max_request_bytes;
            sampler_config.reasoning_effort = live.reasoning_effort;
            sampler_config.reasoning_summary = live.reasoning_summary;
            sampler_config.stream_tool_calls = live.stream_tool_calls.unwrap_or(false);
            sampler_config.conversation_group_id = live.conversation_group_id;
        }
        if sampler_config
            .api_key
            .as_ref()
            .is_none_or(|key| key.trim().is_empty())
        {
            sampler_config.api_key = self.sampler_handle.current_api_key().await;
        }
        sampler_config.bearer_resolver = None;
        sampler_config.session_bearer_resolver = None;
        sampler_config.stashed_bearer_resolver = None;
        sampler_config.failover_api_keys.clear();
        sampler_config.failover_base_url = None;
        // Pooled mode keeps its pool slots: the sampler's pool failover moves
        // a rejected, rate-limited or used-up slot to the next healthy slot
        // (#304). Clearing auth_pool here left every main-session turn on the
        // first slot only, so one dead slot failed the turn with "run grok
        // login" while the other slots were never tried.
        if !pooled_reconstruct(&sampler_config) {
            sampler_config.auth_pool.clear();
        }
        sampler_config.console_api_key = None;
        if pacer_owns_429 {
            sampler_config.rate_limit_retry_threshold =
                Some(xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED);
        } else if !self.startup_hints.is_subagent {
            // Main session: surface 429 immediately. run_turn_via_sampler retries
            // once, then Exhausts. Do not RefreshAuthAndResubmit.
            sampler_config.rate_limit_retry_threshold =
                Some(xai_grok_sampler::RATE_LIMIT_RETRY_DISABLED);
        } else if sampler_config.rate_limit_retry_threshold.is_none() {
            sampler_config.rate_limit_retry_threshold =
                Some(xai_grok_sampler::RATE_LIMIT_RETRY_THRESHOLD);
        }
        let sid = self.session_info.id.0.as_ref().replace(['/', ':'], "_");
        let home = std::env::temp_dir()
            .join("grok-paced-429")
            .join(std::process::id().to_string())
            .join(sid)
            .join(generation.to_string());
        let _ = std::fs::create_dir_all(&home);
        sampler_config.rate_limit_home = Some(home);
        self.sampler_handle.update_config(sampler_config);
        // Mailbox is FIFO. Wait until UpdateConfig is applied so Submit
        // does not inherit spawn-time THRESHOLD (paused LocalSet Elapsed).
        let _ = self.sampler_handle.active_count().await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    async fn recover_from_sampling_failure(
        self: &Arc<Self>,
        info: xai_grok_sampler::SamplingErrorInfo,
        budget: &RateLimitWaitBudget,
        transient: TransientRetryState,
        mid_salvage_continuation: bool,
        park: TurnParkState,
    ) -> Result<SamplerTurnOutcome, acp::Error> {
        // Single funnel for every sampler-call failure.
        super::turn::record_failed_sample_on_turn_span(&tracing::Span::current(), info.kind);
        match Box::pin(self.handle_sampling_failure(
            info,
            budget.attempts_used(),
            transient,
            mid_salvage_continuation,
            park,
        ))
        .await?
        {
            SamplerFailureRecovery::CompactAndResubmit => {
                Ok(SamplerTurnOutcome::CompactAndResubmit)
            }
            SamplerFailureRecovery::RefreshAuthAndResubmit {
                credential,
                store,
                rejected_bearer,
                recovered_bearer,
            } => Ok(SamplerTurnOutcome::RefreshAuthAndResubmit {
                credential,
                store,
                rejected_bearer,
                recovered_bearer,
            }),
            SamplerFailureRecovery::EndChildWithoutCompact => {
                Ok(SamplerTurnOutcome::EndChildWithoutCompact)
            }
            SamplerFailureRecovery::RetryTransient { kind, status_code } => {
                Ok(SamplerTurnOutcome::RetryTransient { kind, status_code })
            }
            SamplerFailureRecovery::StayUpUnfinishedL2 => {
                Ok(SamplerTurnOutcome::StayUpUnfinishedL2)
            }
        }
    }

    /// Mirror the auth-retry path's `RetryState::Retrying` marker so the paced wait is observable to the client.
    async fn notify_rate_limit_wait(
        &self,
        attempt: u32,
        budget: &RateLimitWaitBudget,
        backoff: Duration,
    ) {
        // Debug, not warn: a burst of subagents would otherwise flood the log.
        tracing::debug!(
            attempt,
            delay_ms = backoff.as_millis() as u64,
            "subagent turn rate limited; waiting for sampling capacity"
        );
        // Per-wait unified-log marker so each pause is visible in session logs like auth backoff
        // The terminal give-up alone (the `subagent_rate_limit_exhausted` marker) is not enough
        xai_grok_telemetry::unified_log::info(
            "shell.turn.subagent_rate_limit_backoff",
            Some(self.session_info.id.0.as_ref()),
            Some(serde_json::json!({
                "attempt": attempt,
                "max_attempts": budget.max_attempts(),
                "delay_ms": backoff.as_millis() as u64,
            })),
        );
        // Whole seconds with a one-second floor: a sub-second jittered wait would otherwise render as "waiting 0s"
        let announced = Duration::from_secs(backoff.as_secs_f64().round().max(1.0) as u64);
        self.send_xai_notification(XaiSessionUpdate::RetryState(
            crate::extensions::notification::RetryState::Retrying {
                attempt,
                max_retries: budget.max_attempts(),
                reason: format!(
                    "Too many requests in flight; waiting {} before trying again",
                    human_duration(announced)
                ),
                error_type: None,
            },
        ))
        .await;
    }

    fn log_rate_limit_budget_spent(
        &self,
        decision: RateLimitWaitDecision,
        error: &xai_grok_sampler::SamplingErrorInfo,
    ) {
        let RateLimitWaitDecision::BudgetSpent { attempts, limit } = decision else {
            return;
        };
        tracing::warn!(
            attempts,
            cause = limit.as_ref(),
            retry_after_secs = ?error.retry_after_secs,
            "subagent stopped waiting out rate limits; failing the turn"
        );
        xai_grok_telemetry::unified_log::warn(
            "shell.turn.subagent_rate_limit_exhausted",
            Some(self.session_info.id.0.as_ref()),
            Some(serde_json::json!({
                "attempts": attempts,
                "cause": limit.as_ref(),
                "retry_after_secs": error.retry_after_secs,
                "status_code": error.status_code,
            })),
        );
    }

    /// Proactively refresh the auth token if near expiry.
    /// Session-token path is best-effort: on success, update credentials and return.
    /// On failure, do not fall through to the JWT/config.toml branch when the session gate was active; that path is for BYOK JWTs only.
    pub(crate) async fn refresh_token_if_expired(&self) {
        if self.startup_hints.is_subagent {
            let live = match self.sampler_handle.live_api_key() {
                Some(key) => Some(key),
                None => self.sampler_handle.current_api_key().await,
            };
            if let Some(live) = live {
                let creds = self.chat_state_handle.get_credentials().await;
                if creds.api_key.as_deref() != Some(live.as_str()) {
                    self.set_chat_api_key(live).await;
                }
                return;
            }
        }
        // Client-wide `[inference]` / GROK_API_* already chose a custom host and
        // Bearer key. Do not write a SuperGrok JWT into chat-state, and do not
        // fall through to the BYOK config.toml JWT branch.
        if !crate::agent::inference_override::refresh_token_applies_session_jwt(true) {
            return;
        }
        if let Some(ref am) = self.auth_manager {
            let creds = self.chat_state_handle.get_credentials().await;
            // Gate on the stable classifier, not `creds.auth_type`; this also heals a transient `ApiKey` flip by writing the refreshed token into `creds.api_key` below
            // See `crate::agent::auth_method::session_token_auth_gate`
            let (model_id, base_url) = self
                .chat_state_handle
                .get_sampling_config()
                .await
                .map(|c| (c.model, c.base_url))
                .unwrap_or_default();
            // Same condition as the seed guard above, so without this the re-seed puts the key back.
            let session_gate = self.auth_gate(&model_id, &base_url).active()
                && ActiveAuthBackend::default().is_xai_authority();
            if crate::agent::inference_override::refresh_token_applies_session_jwt(session_gate) {
                match am.get_valid_token().await {
                    Ok(key) => {
                        if let Some(new_key) =
                            crate::agent::inference_override::refresh_token_overwrite_chat_api_key(
                                session_gate,
                                creds.api_key.as_deref(),
                                &key,
                            )
                        {
                            let mut creds = creds;
                            creds.api_key = Some(new_key);
                            self.chat_state_handle.update_credentials(creds);
                        }
                        // Re-enable auth-suppressed compact; waiting for a 200 deadlocks over-window
                        self.clear_auth_compact_suppression();
                        return;
                    }
                    Err(e) => {
                        // Session path applied and failed
                        // Never fall through to JWT/config.toml reload (that branch is BYOK-only)
                        // Hard-expired: strip the chat-state seed so default headers cannot carry a dead AT (resolver is wire-valid only)
                        let hard_expired = !am.has_usable_token();
                        if hard_expired && creds.api_key.is_some() {
                            let mut cleared = creds;
                            cleared.api_key = None;
                            self.chat_state_handle.update_credentials(cleared);
                        }
                        tracing::warn!(
                            error = %e,
                            hard_expired,
                            model = %model_id,
                            "auth: preflight get_valid_token failed"
                        );
                        xai_grok_telemetry::unified_log::warn(
                            "auth.preflight.refresh_failed",
                            Some(self.session_info.id.0.as_ref()),
                            Some(serde_json::json!({
                                "error": format!("{e}"),
                                "hard_expired": hard_expired,
                                "model": model_id,
                            })),
                        );
                        return;
                    }
                }
            }
        } else {
            xai_grok_telemetry::unified_log::debug(
                "token refresh skipped: no auth manager",
                Some(self.session_info.id.0.as_ref()),
                None,
            );
        }

        // JWT from config.toml: a separate mechanism for BYOK tokens
        use xai_grok_login::{is_jwt_expired_or_near, parse_jwt_expiration};

        const REFRESH_THRESHOLD: jiff::SignedDuration = jiff::SignedDuration::from_mins(5);

        let creds = self.chat_state_handle.get_credentials().await;
        let current_key = creds.api_key;
        let current_model_id = self
            .chat_state_handle
            .get_sampling_config()
            .await
            .map(|c| c.model)
            .unwrap_or_default();

        // Provider-backed models mint and refresh here so `resolve_credentials` stays cache-only
        if let Some(provider) = self.model_auth_provider(&current_model_id) {
            self.refresh_provider_token_pre_turn(
                &provider,
                current_key.as_deref(),
                &current_model_id,
            )
            .await;
            // Provider models carry no session JWT, so skip the JWT refresh below.
            return;
        }

        let Some(ref key) = current_key else { return };

        if !is_jwt_expired_or_near(key, REFRESH_THRESHOLD) {
            if let Some(exp) = parse_jwt_expiration(key) {
                let remaining_secs = (exp - jiff::Timestamp::now()).as_secs();
                tracing::debug!(
                    model = %current_model_id,
                    remaining_secs,
                    "JWT token valid, no refresh needed"
                );
            } else {
                tracing::debug!(
                    model = %current_model_id,
                    key_len = key.len(),
                    "Token is not a JWT, expiry-based refresh not applicable"
                );
            }
            return;
        }

        // is_jwt_expired_or_near(true) guarantees parse_jwt_expiration is Some
        let remaining_secs =
            parse_jwt_expiration(key).map_or(0, |exp| (exp - jiff::Timestamp::now()).as_secs());
        tracing::info!(
            model = %current_model_id,
            remaining_secs,
            "JWT near expiry, refreshing from config.toml"
        );

        let Some(new_key) = self.reload_api_key_from_config(&current_model_id) else {
            return; // specific failure already logged
        };

        if key == &new_key {
            tracing::warn!(
                model = %current_model_id,
                "Config.toml returned same token (not yet rotated by external process?)"
            );
            return;
        }

        let new_remaining_secs = parse_jwt_expiration(&new_key)
            .map_or(0, |exp| (exp - jiff::Timestamp::now()).as_secs());
        tracing::info!(
            model = %current_model_id,
            new_remaining_secs,
            key_len = new_key.len(),
            "Refreshed API token from config.toml"
        );

        let mut creds = self.chat_state_handle.get_credentials().await;
        creds.api_key = Some(new_key);
        self.chat_state_handle.update_credentials(creds);
    }

    fn reload_api_key_from_config(&self, current_model_id: &str) -> Option<String> {
        let raw_config = crate::config::load_effective_config()
            .map_err(|e| tracing::warn!(error = %e, "Failed to reload config"))
            .ok()?;

        let config = crate::agent::config::Config::new_from_toml_cfg(&raw_config)
            .map_err(|e| tracing::warn!(error = %e, "Failed to parse reloaded config.toml"))
            .ok()?;

        let config_model = config
            .config_models
            .iter()
            .find(|(k, v)| v.model.as_deref().unwrap_or(k.as_str()) == current_model_id)
            .map(|(_, v)| v);

        let Some(model) = config_model else {
            tracing::warn!(
                model = %current_model_id,
                available = ?config.config_models.keys().collect::<Vec<_>>(),
                "Model not found in config.toml [model.*]"
            );
            return None;
        };

        let key = crate::agent::config::first_own_credential(
            model.api_key.as_deref(),
            model.env_key.as_ref(),
        );

        if key.is_none() {
            tracing::warn!(
                model = %current_model_id,
                env_key = ?model.env_key,
                "No api_key or env_key resolved for model"
            );
        }

        key
    }

    /// Propagate the model-reported token usage from a turn response into chat state, the per-prompt usage ledger, and per-turn signals.
    /// Without it `state.total_tokens` would stay frozen at the `estimate_conversation_tokens` seed from `ChatState::new`.
    /// Resetting `estimated_tokens_since_model = 0` here also keeps the preflight-overflow guard accurate against the next turn's tool-result deltas.
    pub(crate) fn record_response_token_usage(
        &self,
        response: &ConversationResponse,
        api_duration_ms: Option<u64>,
    ) {
        if let Some(ref u) = response.usage {
            self.tool_context
                .record_task_model_output(u64::from(u.completion_tokens));
            self.chat_state_handle
                .record_token_usage(u64::from(u.total_tokens));
            self.chat_state_handle.record_last_turn_usage(u.clone());
            self.chat_state_handle.record_model_call_usage(
                response.assistant().and_then(|a| a.model_id.clone()),
                u.clone(),
                api_duration_ms,
                response.cost_usd_ticks,
            );
            self.signals_handle()
                .record_token_usage(u.completion_tokens, u.reasoning_tokens);
            crate::session::nested_output::record_own_model_response(
                self.session_info.id.0.as_ref(),
                u64::from(u.completion_tokens),
                u64::from(u.reasoning_tokens),
            );
            let identity = if self.startup_hints.is_subagent {
                crate::session::usage_log::UsageIdentity::agent_turn(
                    self.startup_hints.subagent_type.clone().unwrap_or_default(),
                    None,
                )
            } else {
                crate::session::usage_log::UsageIdentity::main()
            };
            let prompt_id = self.current_prompt_id.lock().ok().and_then(|g| g.clone());
            crate::session::usage_log::record_model_call(
                &crate::session::persistence::session_dir(&self.session_info),
                identity,
                self.session_info.id.0.as_ref(),
                prompt_id,
                response.assistant().and_then(|a| a.model_id.clone()),
                u,
                api_duration_ms,
                response.cost_usd_ticks,
            );
        } else if self.tool_context.task_output_token_budget.is_some() {
            self.tool_context.fail_task_output_usage_closed();
            self.chat_state_handle
                .mark_usage_incomplete_nowait(true, true);
        } else if self.tool_context.sampler_retry_only_before_output {
            self.chat_state_handle
                .mark_usage_incomplete_nowait(true, true);
        }
        // TODO: a `None` usage outside these contexts is left unmarked, so a genuine mid-turn omission understates spend with no incomplete flag
    }

    /// Persist one response's items without re-estimating model output when provider usage already includes it.
    pub(super) async fn record_response_items(
        &self,
        items: Vec<ConversationItem>,
        usage_reported: bool,
    ) {
        for item in items {
            match item {
                ConversationItem::Assistant(_) => {
                    self.record_assistant_response(item, usage_reported).await;
                }
                _ if usage_reported => self.chat_state_handle.push_model_output(item),
                _ => self.chat_state_handle.push_tool_result(item),
            }
        }
    }

    pub(super) async fn record_assistant_response(
        &self,
        assistant_item: ConversationItem,
        usage_reported: bool,
    ) {
        self.signals_handle().record_assistant_message();

        // DEBUG: Log the model_id on the assistant item being recorded
        if let ConversationItem::Assistant(ref a) = assistant_item {
            tracing::info!(model_id = ?a.model_id, "DEBUG record_assistant_response model_id");
        }

        if let ConversationItem::Assistant(ref a) = assistant_item
            && let Some(first_call) = a.tool_calls.first()
        {
            tracing::info!("Assistant requested tool call: {}", first_call.id);
        }

        if usage_reported {
            self.chat_state_handle
                .push_assistant_response(assistant_item);
        } else {
            self.chat_state_handle
                .push_unreported_model_output(assistant_item);
        }
    }
}

/// Per-tool precedence: a non-empty `over` wins, else the non-empty `seed`.
fn prefer_non_empty<T>(
    over: Option<T>,
    seed: Option<T>,
    is_empty: impl Fn(&T) -> bool,
) -> Option<T> {
    over.filter(|o| !is_empty(o))
        .or_else(|| seed.filter(|s| !is_empty(s)))
}

/// Acquire the turn-sampling permit for this session, or `None` when the gate is `None` (ungated).
/// A subagent's excess turns queue on `acquire_owned`; the permit releases on drop.
/// The semaphore is never closed, so `.ok()` fails open to ungated for this turn.
async fn acquire_subagent_sampling_permit(
    gate: &Option<Arc<tokio::sync::Semaphore>>,
) -> Option<tokio::sync::OwnedSemaphorePermit> {
    let semaphore = gate.as_ref()?;
    semaphore.clone().acquire_owned().await.ok()
}

/// The cutoff a subagent inherits: a non-empty per-turn `base` wins per tool, else the `seed`.
fn resolve_configured_cutoff(
    seed: Option<xai_grok_sampling_types::ToolOverrides>,
    base: Option<&xai_grok_sampling_types::ToolOverrides>,
) -> xai_grok_sampling_types::ToolOverrides {
    use xai_grok_sampling_types::{ToolOverrides, WebSearchOptions, XSearchOptions};
    let ToolOverrides {
        x_search: seed_x,
        web_search: seed_w,
    } = seed.unwrap_or_default();
    let (over_x, over_w) =
        base.map_or((None, None), |b| (b.x_search.clone(), b.web_search.clone()));
    ToolOverrides {
        x_search: prefer_non_empty(over_x, seed_x, XSearchOptions::is_empty),
        web_search: prefer_non_empty(over_w, seed_w, WebSearchOptions::is_empty),
    }
}

#[cfg(test)]
#[path = "sampler_turn_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../acp_session_tests/turn/nested_http_500_mid_edit_retry_tests.rs"]
mod nested_http_500_mid_edit_retry_tests;

#[cfg(test)]
#[path = "../acp_session_tests/turn/nested_edit_plus_l2_thought_only_turn_does_not_wedge_tests.rs"]
mod nested_edit_plus_l2_thought_only_turn_does_not_wedge_tests;

#[cfg(test)]
#[path = "../acp_session_tests/turn/silent_mid_thinking_idle_retry_tests.rs"]
mod silent_mid_thinking_idle_retry_tests;

#[cfg(test)]
#[path = "../acp_session_tests/turn/hop_pooled_slot_idle_no_wait_tests.rs"]
mod hop_pooled_slot_idle_no_wait_tests;

#[cfg(test)]
mod stream_drain_tests {
    use super::{StreamDrainOutcome, error_after_stream_drain, stream_drain_outcome};

    #[tokio::test(start_paused = true)]
    async fn acknowledged_barrier_is_distinct_from_revocation() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tx.send(()).expect("receiver stays live");
        assert_eq!(
            stream_drain_outcome(rx).await,
            StreamDrainOutcome::Acknowledged
        );

        let (tx, rx) = tokio::sync::oneshot::channel();
        drop(tx);
        assert_eq!(stream_drain_outcome(rx).await, StreamDrainOutcome::Revoked);
    }

    #[tokio::test(start_paused = true)]
    async fn live_stalled_barrier_times_out() {
        let (_tx, rx) = tokio::sync::oneshot::channel();
        assert_eq!(stream_drain_outcome(rx).await, StreamDrainOutcome::TimedOut);
    }

    #[test]
    fn failed_drain_revocation_supersedes_original_error() {
        let original = xai_grok_sampler::SamplingErrorInfo {
            kind: xai_grok_sampler::SamplingErrorKind::Api,
            status_code: Some(500),
            message: "original sampling failure".to_string(),
            is_retryable: true,
            retry_after_secs: Some(1),
            should_retry: None,
            error_code: None,
            model_metadata: None,
            empty_response_context: None,
            doom_loop_triggers: None,
            doom_loop_aborted_at_chunk: None,
            credential: xai_grok_sampling_types::SentCredential::Unknown,
        };
        let result = error_after_stream_drain(StreamDrainOutcome::Revoked, original);
        assert_eq!(
            result.message,
            "sampling result revoked by turn cancellation or rewind"
        );
        assert!(!result.is_retryable);
    }

    #[test]
    fn failed_drain_revocation_preserves_rate_limited() {
        let original = xai_grok_sampler::SamplingErrorInfo {
            kind: xai_grok_sampler::SamplingErrorKind::RateLimited,
            status_code: Some(429),
            message: "original sampling failure".to_string(),
            is_retryable: true,
            retry_after_secs: Some(1),
            should_retry: None,
            error_code: None,
            model_metadata: None,
            empty_response_context: None,
            doom_loop_triggers: None,
            doom_loop_aborted_at_chunk: None,
            credential: xai_grok_sampling_types::SentCredential::Unknown,
        };
        let result = error_after_stream_drain(StreamDrainOutcome::Revoked, original);
        assert_eq!(
            result.kind,
            xai_grok_sampler::SamplingErrorKind::RateLimited
        );
        assert_eq!(result.retry_after_secs, Some(1));
        assert!(result.is_retryable);
    }
}

/// Hermetic: per-turn reconstruct must align to ranked included SuperGrok
/// period primary (Business sibling) before SuperGrok dollar credits on a
/// full personal login. No live network.
#[cfg(test)]
mod ranked_auto_turn_tests {
    use crate::agent::inference_override::apply_ranked_auto_turn_credentials;
    use crate::auth::credentials_store::{CredentialsStore, FORCE_FILE_ENV};
    use crate::auth::xai_console::add_console_api_key;
    use crate::auth::{
        AuthMode, GrokAuth, clear_included_billing_cache, remember_supergrok_dollar_credits,
        remember_supergrok_included_billing, upsert_supergrok_session,
    };
    use xai_grok_test_support::EnvGuard;

    #[test]
    #[serial_test::serial]
    // Grok OSS: hop-neighbor. prepare_sampler_for_turn aligns to ranked included primary. Rank helpers are not hop proof. SuperGrok is paid.
    fn prepare_sampler_for_turn_aligns_to_ranked_included_primary() {
        clear_included_billing_cache();
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set("GROK_HOME", dir.path());
        let _force = EnvGuard::set(FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        let base = "https://auth.x.ai::test-client";
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-business-included".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-b".into(),
                principal_type: Some("Team".into()),
                team_id: Some("team-biz".into()),
                ..Default::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-personal-full-extras".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-p".into(),
                ..Default::default()
            },
        );
        std::fs::write(
            dir.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
        let store = CredentialsStore::at_grok_home(dir.path());
        assert!(add_console_api_key(&store, "console-must-wait").unwrap());

        remember_supergrok_included_billing(
            "user-p",
            100.0,
            Some("2026-08-20T00:00:00Z"),
            Some("USAGE_PERIOD_TYPE_WEEKLY"),
        );
        remember_supergrok_dollar_credits("user-p", 10_029);
        remember_supergrok_included_billing(
            "team-biz",
            40.0,
            Some("2026-08-21T00:00:00Z"),
            Some("USAGE_PERIOD_TYPE_WEEKLY"),
        );

        let mut api_key = Some("tok-personal-full-extras".into());
        let mut failover = vec!["console-must-wait".into()];
        let mut session_identity = Some("tok-personal-full-extras".into());
        apply_ranked_auto_turn_credentials(
            dir.path(),
            &mut api_key,
            &mut failover,
            &mut session_identity,
        );
        assert_eq!(
            api_key.as_deref(),
            Some("tok-personal-full-extras"),
            "per-turn reconstruct must stay on the personal SuperGrok paying JWT; Team JWT omitted"
        );
        assert!(
            !failover.iter().any(|k| k == "tok-business-included"),
            "Team JWT omitted while a personal SuperGrok login exists: {failover:?}"
        );
        assert_eq!(
            session_identity.as_deref(),
            Some("tok-personal-full-extras")
        );
        clear_included_billing_cache();
    }

    /// False 100% / missing SuperGrok Heavy on both stored logins must not
    /// flatten Team included remaining to zero and keep the personal SuperGrok
    /// dollar-credit JWT. SuperGrok Heavy is a distinct weekly pool.
    #[test]
    #[serial_test::serial]
    // Grok OSS: hop-neighbor. False 100% plus missing SuperGrok Heavy must not flatten sibling included remaining. Rank helpers are not hop proof. SuperGrok is paid.
    fn prepare_sampler_for_turn_does_not_flatten_missing_heavy_100_off_sibling() {
        clear_included_billing_cache();
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set("GROK_HOME", dir.path());
        let _force = EnvGuard::set(FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        let base = "https://auth.x.ai::test-client";
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-team-included".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-b".into(),
                principal_type: Some("Team".into()),
                team_id: Some("team-biz".into()),
                ..Default::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-personal-false-100".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-p".into(),
                ..Default::default()
            },
        );
        std::fs::write(
            dir.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
        let store = CredentialsStore::at_grok_home(dir.path());
        assert!(add_console_api_key(&store, "console-must-not-win").unwrap());

        // Snapshot shape: both usagePct 100.0, no Heavy field.
        remember_supergrok_included_billing(
            "user-p",
            100.0,
            Some("2026-08-20T00:00:00Z"),
            Some("USAGE_PERIOD_TYPE_WEEKLY"),
        );
        remember_supergrok_dollar_credits("user-p", 10_029);
        remember_supergrok_included_billing(
            "team-biz",
            100.0,
            Some("2026-08-21T00:00:00Z"),
            Some("USAGE_PERIOD_TYPE_WEEKLY"),
        );

        let mut api_key = Some("tok-personal-false-100".into());
        let mut failover = vec!["console-must-not-win".into()];
        let mut session_identity = Some("tok-personal-false-100".into());
        apply_ranked_auto_turn_credentials(
            dir.path(),
            &mut api_key,
            &mut failover,
            &mut session_identity,
        );
        assert_eq!(
            api_key.as_deref(),
            Some("tok-personal-false-100"),
            "missing Heavy / false 100% keeps personal SuperGrok paying JWT; primary={api_key:?} failover={failover:?}"
        );
        assert!(
            !failover.iter().any(|k| k == "tok-team-included"),
            "Team JWT omitted while personal SuperGrok can pay: {failover:?}"
        );
        assert_eq!(session_identity.as_deref(), Some("tok-personal-false-100"));
        clear_included_billing_cache();
    }

    /// Sister snapshot shape: SuperGrok dollar credits remembered on both
    /// stored logins, `creditUsagePercent` 100.0, SuperGrok Heavy missing.
    /// Next model turn must hop to Team included remaining, not SuperGrok
    /// dollar credits.
    #[test]
    #[serial_test::serial]
    // Grok OSS: hop-neighbor. SuperGrok dollar credits on both plus missing SuperGrok Heavy must hop to Team included remaining. Rank helpers are not hop proof. SuperGrok is paid.
    fn prepare_sampler_for_turn_does_not_flatten_dollar_credits_on_both() {
        clear_included_billing_cache();
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvGuard::set("GROK_HOME", dir.path());
        let _force = EnvGuard::set(FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        let base = "https://auth.x.ai::test-client";
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-team-included".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-b".into(),
                principal_type: Some("Team".into()),
                team_id: Some("team-biz".into()),
                ..Default::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-personal-dollars".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-p".into(),
                ..Default::default()
            },
        );
        std::fs::write(
            dir.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
        let store = CredentialsStore::at_grok_home(dir.path());
        assert!(add_console_api_key(&store, "console-must-not-win").unwrap());

        remember_supergrok_included_billing(
            "user-p",
            100.0,
            Some("2026-08-20T00:00:00Z"),
            Some("USAGE_PERIOD_TYPE_WEEKLY"),
        );
        remember_supergrok_dollar_credits("user-p", 10_029);
        remember_supergrok_included_billing(
            "team-biz",
            100.0,
            Some("2026-08-21T00:00:00Z"),
            Some("USAGE_PERIOD_TYPE_WEEKLY"),
        );
        remember_supergrok_dollar_credits("team-biz", 10_029);

        let mut api_key = Some("tok-personal-dollars".into());
        let mut failover = vec!["console-must-not-win".into()];
        let mut session_identity = Some("tok-personal-dollars".into());
        apply_ranked_auto_turn_credentials(
            dir.path(),
            &mut api_key,
            &mut failover,
            &mut session_identity,
        );
        assert_eq!(
            api_key.as_deref(),
            Some("tok-personal-dollars"),
            "100% + SuperGrok dollar credits on both + missing Heavy keeps personal SuperGrok paying JWT; primary={api_key:?} failover={failover:?}"
        );
        assert!(
            !failover.iter().any(|k| k == "tok-team-included"),
            "Team JWT omitted while personal SuperGrok can pay: {failover:?}"
        );
        assert!(
            !failover.iter().any(|k| k == "console-must-not-win"),
            "must not hop to console while any stored SuperGrok identity has included remaining"
        );
        assert_eq!(session_identity.as_deref(), Some("tok-personal-dollars"));
        clear_included_billing_cache();
    }
}

/// True when reconstruct installed pooled live failover: the live key is one
/// of the pool slots in auth_pool.
fn pooled_reconstruct(config: &xai_grok_sampler::SamplerConfig) -> bool {
    xai_grok_sampler::pool_failover::active_key_is_pool_slot(config)
}
