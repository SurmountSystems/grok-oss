use super::*;
use crate::session::helpers::prepared_compaction_history::build_compaction_chat_history;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use futures_util::stream;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use xai_grok_sampler::auth::AuthEntry;
use xai_grok_sampling_types::ReasoningEffort;

#[test]
fn compact_failure_maps_onto_engine_error_classes() {
    let err = |msg: &str| acp::Error::internal_error().data(msg.to_string());

    // Overflow → ContextOverflow with the message preserved, so the flag
    // doesn't depend on message text.
    let mapped = compact_failure_to_sample_error(CompactFailure::Overflow(err(
        "compact failed: API error (status 413 Payload Too Large): Request failed (HTTP 413).",
    )));
    assert!(matches!(&mapped, CompactionSampleError::ContextOverflow(m)
        if m.contains("HTTP 413")));
    assert!(mapped.is_deterministic());

    let mapped =
        compact_failure_to_sample_error(CompactFailure::Deterministic(err("compact failed: 400")));
    assert!(matches!(&mapped, CompactionSampleError::Build(_)));

    let mapped =
        compact_failure_to_sample_error(CompactFailure::Transient(err("compact failed: blip")));
    assert!(matches!(&mapped, CompactionSampleError::Other(_)));
    assert!(!mapped.is_deterministic());
}

#[test]
fn sampler_state_keeps_exact_latest_prepared_items() {
    let mut state = SamplerState::default();
    let first =
        build_compaction_chat_history(vec![ConversationItem::user("first")], None, true, None, 0);
    let second =
        build_compaction_chat_history(vec![ConversationItem::user("second")], None, true, None, 0);
    state.record_attempt(&first);
    state.record_attempt(&second);

    assert_eq!(
        serde_json::to_value(state.last_attempted_items.unwrap()).unwrap(),
        serde_json::to_value(second.items).unwrap()
    );
}

#[test]
fn compact_failure_credit_402_is_hop_eligible() {
    let err = acp::Error::internal_error()
        .data("compact failed: API error (status 402 Payment Required): Payment Required");
    assert!(compact_failure_is_credit(&CompactFailure::Deterministic(
        err
    )));
    let size = acp::Error::internal_error()
        .data("compact failed: The prompt is too long for this model's context window.");
    assert!(!compact_failure_is_credit(&CompactFailure::Deterministic(
        size
    )));
}

/// Named contract: fail-open. Ambiguous "Payment Required" without HTTP 402
/// (or 400/403/429 plus credit wording) must not hop compact. A wrap that
/// names status 402 still hops (`compact_failure_credit_402_is_hop_eligible`).
#[test]
fn compact_failure_payment_required_without_status_is_not_credit_hop() {
    let err = acp::Error::internal_error().data("compact failed: Payment Required");
    assert!(
        !compact_failure_is_credit(&CompactFailure::Deterministic(err)),
        "bare Payment Required without a 402 must not hop compact"
    );
    let credits = acp::Error::internal_error().data("compact failed: out of credits");
    assert!(
        !compact_failure_is_credit(&CompactFailure::Deterministic(credits)),
        "out of credits without a 402 must not hop compact"
    );
    let forbidden = acp::Error::internal_error()
        .data("compact failed: API error (status 403 Forbidden): run out of credits");
    assert!(
        compact_failure_is_credit(&CompactFailure::Deterministic(forbidden)),
        "status 403 plus credit wording still hops"
    );
}

#[test]
fn acp_error_message_reads_string_and_object_shaped_data() {
    let string_err = acp::Error::internal_error().data("compact failed: boom");
    assert_eq!(
        crate::sampling::error::acp_error_message(&string_err),
        "compact failed: boom"
    );
    let object_err = acp::Error::internal_error()
        .data(serde_json::json!({"kind": "compact_cancelled", "message": "compact cancelled"}));
    assert_eq!(
        crate::sampling::error::acp_error_message(&object_err),
        "compact cancelled"
    );
    let no_data = acp::Error::internal_error();
    assert_eq!(
        crate::sampling::error::acp_error_message(&no_data),
        "Internal error"
    );
}

/// Compact HTTP 500 is `PoolFailure::ServerError` and hops through `handle_pooled_failure`.
#[tokio::test]
async fn compact_http_500_hops_to_next_pool_slot() {
    let err = crate::sampling::SamplingError::Api {
        status: reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        message: "Internal Server Error".into(),
        model_metadata: None,
        retry_after_secs: None,
        should_retry: None,
        error_code: None,
    };
    assert_eq!(
        xai_grok_sampler::pool_failover::classify_pool_failure(&err),
        Some(xai_grok_sampler::pool_failover::PoolFailure::ServerError),
        "compact HTTP 500 hops as PoolFailure::ServerError, not credit rotate"
    );
    assert_compact_http_status_hops_to_next_pool_slot(StatusCode::INTERNAL_SERVER_ERROR).await;
}

/// Compact HTTP 429 hops through `handle_pooled_failure` (`PoolFailure::RateLimited`).
#[tokio::test]
async fn compact_http_429_hops_to_next_pool_slot() {
    assert_compact_http_status_hops_to_next_pool_slot(StatusCode::TOO_MANY_REQUESTS).await;
}

/// Compact HTTP 401 hops through `handle_pooled_failure` (`PoolFailure::AuthRejected`).
/// Tests do not set `pool_token_refresher`, so AuthRejected hops instead of refresh.
#[tokio::test]
async fn compact_http_401_hops_to_next_pool_slot() {
    assert_compact_http_status_hops_to_next_pool_slot(StatusCode::UNAUTHORIZED).await;
}

/// After a wall-clock runaway (`summary_chars == 0`), the next compact attempt steps
/// `Max -> Xhigh -> High -> Medium -> Low`. `Low`, `Minimal`, and `None` stay.
#[tokio::test]
async fn compact_runaway_timeout_steps_down_reasoning_effort() {
    let (xhigh, max, high, medium, low, minimal, unset) = tokio::join!(
        runaway_compact_live_effort(Some(ReasoningEffort::Xhigh)),
        runaway_compact_live_effort(Some(ReasoningEffort::Max)),
        runaway_compact_live_effort(Some(ReasoningEffort::High)),
        runaway_compact_live_effort(Some(ReasoningEffort::Medium)),
        runaway_compact_live_effort(Some(ReasoningEffort::Low)),
        runaway_compact_live_effort(Some(ReasoningEffort::Minimal)),
        runaway_compact_live_effort(None),
    );
    assert_eq!(
        xhigh.live,
        Some(ReasoningEffort::High),
        "Xhigh steps down to High after compact runaway timeout; attempt 1 sent {:?}",
        xhigh.first_effort
    );
    assert_eq!(
        xhigh.first_effort.as_deref(),
        Some("xhigh"),
        "attempt 1 still forwards session reasoning_effort"
    );
    assert_eq!(max.live, Some(ReasoningEffort::Xhigh));
    assert_eq!(high.live, Some(ReasoningEffort::Medium));
    assert_eq!(medium.live, Some(ReasoningEffort::Low));
    assert_eq!(low.live, Some(ReasoningEffort::Low));
    assert_eq!(minimal.live, Some(ReasoningEffort::Minimal));
    assert_eq!(unset.live, None);
}

/// Structured unified_log covers compact attempt start, attempt failure, hop, and
/// 1-based `pool_slot` plus `slots`. Never keys or emails.
#[tokio::test]
async fn compact_attempt_logs_start_and_failure_with_pool_slot() {
    let log_dir = tempfile::tempdir().expect("temp unified log dir");
    let log_path = log_dir.path().join("unified.jsonl");
    let _thread_log =
        xai_grok_telemetry::unified_log::redirect_this_thread_for_tests(log_path.clone());

    let outcome = run_compact_two_slot_http(StatusCode::INTERNAL_SERVER_ERROR).await;
    let snapshot = xai_grok_telemetry::unified_log::snapshot_log().unwrap_or_default();
    let text = String::from_utf8_lossy(&snapshot);
    for secret in [
        &outcome.slot1_key,
        &outcome.slot2_key,
        &outcome.user1,
        &outcome.user2,
    ] {
        assert!(
            !text.contains(secret),
            "unified JSONL must not contain pool secrets"
        );
    }

    let entries: Vec<Value> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("unified JSONL line"))
        .collect();

    let start = entries
        .iter()
        .find(|entry| entry_msg(entry).contains("compact attempt start"))
        .expect("unified_log compact attempt start");
    assert_eq!(
        ctx_u64(start, "pool_slot"),
        Some(1),
        "start pool_slot is 1-based"
    );
    assert_eq!(ctx_u64(start, "slots"), Some(2));

    let failure = entries
        .iter()
        .find(|entry| entry_msg(entry).contains("compact attempt failure"))
        .expect("unified_log compact attempt failure");
    assert_eq!(
        ctx_u64(failure, "pool_slot"),
        Some(1),
        "failure pool_slot is 1-based"
    );
    assert_eq!(ctx_u64(failure, "slots"), Some(2));

    let hop = entries
        .iter()
        .find(|entry| {
            let msg = entry_msg(entry);
            msg.contains("compact hop") || msg.contains("failed_over")
        })
        .expect("unified_log compact hop");
    let hop_slot = ctx_u64(hop, "pool_slot")
        .or_else(|| ctx_u64(hop, "to_slot"))
        .expect("hop 1-based pool_slot or to_slot");
    assert_eq!(hop_slot, 2);
    assert_eq!(ctx_u64(hop, "slots"), Some(2));
}

struct CompactHopOutcome {
    result: Result<
        xai_grok_compaction::LlmCompactionOutput,
        xai_grok_compaction::CompactionSampleError,
    >,
    seen_keys: Vec<String>,
    live_key: Option<String>,
    slot1_key: String,
    slot2_key: String,
    user1: String,
    user2: String,
}

struct RunawayOutcome {
    live: Option<ReasoningEffort>,
    first_effort: Option<String>,
}

async fn assert_compact_http_status_hops_to_next_pool_slot(status: StatusCode) {
    let outcome = run_compact_two_slot_http(status).await;
    assert!(
        outcome.result.is_ok(),
        "compact HTTP {status} must hop to the next pool slot through handle_pooled_failure, got {:?}",
        outcome.result.err()
    );
    assert_eq!(
        outcome.seen_keys.as_slice(),
        [outcome.slot1_key.as_str(), outcome.slot2_key.as_str()],
        "next pool slot must be used after compact HTTP {status}"
    );
    assert_eq!(
        outcome.live_key.as_deref(),
        Some(outcome.slot2_key.as_str()),
        "live compact api_key must be the next pool slot after HTTP {status}"
    );
}

async fn run_compact_two_slot_http(fail_status: StatusCode) -> CompactHopOutcome {
    let tag = uuid::Uuid::new_v4();
    let slot1_key = format!("compact-hop-slot1-{tag}");
    let slot2_key = format!("compact-hop-slot2-{tag}");
    let user1 = format!("compact-hop-user1-{tag}");
    let user2 = format!("compact-hop-user2-{tag}");
    let seen_keys = Arc::new(Mutex::new(Vec::<String>::new()));
    let slot1 = slot1_key.clone();
    let slot2 = slot2_key.clone();
    let seen = seen_keys.clone();

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind compact hop mock");
    let addr = listener.local_addr().expect("compact hop mock addr");
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap, _body: Bytes| {
            let slot1 = slot1.clone();
            let slot2 = slot2.clone();
            let seen = seen.clone();
            async move {
                let key = bearer_key(&headers);
                seen.lock().unwrap().push(key.clone());
                if key == slot1 {
                    return json_status(fail_status);
                }
                if key == slot2 {
                    return sse_content("SUMMARY");
                }
                StatusCode::FORBIDDEN.into_response()
            }
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("compact hop mock serve");
    });

    let (sampler, _) = two_slot_compaction_sampler(
        addr,
        slot1_key.clone(),
        slot2_key.clone(),
        user1.clone(),
        user2.clone(),
        Some(ReasoningEffort::Xhigh),
        0,
    )
    .await;
    let prompt = CompactionPrompt {
        system: String::new(),
        user: String::new(),
    };
    let turns = compact_turns();
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        sampler.sample_compaction(&turns, &prompt, Duration::from_secs(8)),
    )
    .await
    .expect("compact hop should finish");

    CompactHopOutcome {
        result,
        seen_keys: seen_keys.lock().unwrap().clone(),
        live_key: sampler.test_api_key(),
        slot1_key,
        slot2_key,
        user1,
        user2,
    }
}

async fn runaway_compact_live_effort(start: Option<ReasoningEffort>) -> RunawayOutcome {
    let tag = uuid::Uuid::new_v4();
    let slot1_key = format!("compact-runaway-slot1-{tag}");
    let slot2_key = format!("compact-runaway-slot2-{tag}");
    let user1 = format!("compact-runaway-user1-{tag}");
    let user2 = format!("compact-runaway-user2-{tag}");
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = bodies.clone();

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind compact runaway mock");
    let addr = listener.local_addr().expect("compact runaway mock addr");
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap, body: Bytes| {
            let captured = captured.clone();
            async move {
                let _ = headers;
                if let Ok(value) = serde_json::from_slice::<Value>(&body) {
                    captured.lock().unwrap().push(value);
                }
                sse_reasoning_only("thinking")
            }
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("compact runaway mock serve");
    });

    let (sampler, _) =
        two_slot_compaction_sampler(addr, slot1_key, slot2_key, user1, user2, start, 1).await;
    let prompt = CompactionPrompt {
        system: String::new(),
        user: String::new(),
    };
    let turns = compact_turns();
    let _ = tokio::time::timeout(
        Duration::from_secs(8),
        sampler.sample_compaction(&turns, &prompt, Duration::from_secs(8)),
    )
    .await
    .expect("compact runaway should finish");

    let first_effort = bodies.lock().unwrap().first().and_then(|body| {
        body.get("reasoning_effort")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    RunawayOutcome {
        live: sampler.test_reasoning_effort(),
        first_effort,
    }
}

async fn two_slot_compaction_sampler(
    addr: SocketAddr,
    slot1_key: String,
    slot2_key: String,
    user1: String,
    user2: String,
    reasoning_effort: Option<ReasoningEffort>,
    wall_clock_budget_secs: u64,
) -> (ShellCompactionSampler, SamplingConfig) {
    let mut sampling_config = SamplingConfig::test_defaults(format!("http://{addr}/v1"));
    sampling_config.api_key = Some(slot1_key.clone());
    sampling_config.auth_pool = vec![
        AuthEntry {
            user_id: user1,
            api_key: slot1_key,
            email: String::new(),
        },
        AuthEntry {
            user_id: user2,
            api_key: slot2_key,
            email: String::new(),
        },
    ];
    sampling_config.reasoning_effort = reasoning_effort;
    sampling_config.api_backend = crate::sampling::ApiBackend::ChatCompletions;
    sampling_config.model = "test-model".into();
    // Compact hop is `handle_pooled_failure`, not actor retries or credit rotate.
    sampling_config.max_retries = Some(0);
    sampling_config.pool_token_refresher = None;

    let sampling_client =
        crate::sampling::Client::new(sampling_config.clone()).expect("compact hop SamplingClient");
    let sampler = ShellCompactionSampler::new(
        false,
        None,
        Vec::new(),
        Vec::new(),
        0,
        sampling_client,
        acp::SessionId::new("compact-hop-test"),
        sampling_config.clone(),
        Duration::from_secs(30),
        wall_clock_budget_secs,
        crate::util::config::CompactionToolChoice::Auto,
        tokio_util::sync::CancellationToken::new(),
    );
    (sampler, sampling_config)
}

fn compact_turns() -> Vec<ConversationItem> {
    vec![
        ConversationItem::system("You are a helpful assistant."),
        ConversationItem::user("<user_query>\nfix the bug\n</user_query>"),
        ConversationItem::assistant("I fixed it."),
        ConversationItem::user("Summarize the conversation so far."),
    ]
}

fn bearer_key(headers: &HeaderMap) -> String {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim()
        .strip_prefix("Bearer ")
        .unwrap_or("")
        .to_string()
}

fn json_status(status: StatusCode) -> Response {
    (
        status,
        Json(json!({"error": {"message": status.canonical_reason().unwrap_or("error")}})),
    )
        .into_response()
}

fn sse_content(content: &str) -> Response {
    let payload = json!({
        "id": "chatcmpl-compact-hop",
        "object": "chat.completion.chunk",
        "created": 1_234_567_890,
        "model": "test-model",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }]
    });
    Sse::new(stream::iter(vec![Ok::<_, std::convert::Infallible>(
        Event::default().data(payload.to_string()),
    )]))
    .into_response()
}

fn sse_reasoning_only(reasoning: &str) -> Response {
    let payload = json!({
        "id": "chatcmpl-compact-runaway",
        "object": "chat.completion.chunk",
        "created": 1_234_567_890,
        "model": "test-model",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "reasoning_content": reasoning },
            "finish_reason": null
        }]
    });
    Sse::new(stream::iter(vec![Ok::<_, std::convert::Infallible>(
        Event::default().data(payload.to_string()),
    )]))
    .into_response()
}

fn entry_msg(entry: &Value) -> String {
    entry
        .get("msg")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn ctx_u64(entry: &Value, key: &str) -> Option<u64> {
    entry.get("ctx")?.get(key)?.as_u64()
}
