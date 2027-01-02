use super::super::replay_buffer_send_update_tests::make_replay_send_update_fixture;
use super::*;
use std::sync::Arc;
use std::time::Duration;
use xai_grok_sampler::{RequestId, SamplingChannel, SamplingEvent};

fn own_request(actor: &SessionActor, request_id: &RequestId) {
    let (tx, _rx) = tokio::sync::oneshot::channel();
    actor.turn_stream_drained.lock().insert(
        request_id.clone(),
        crate::session::acp_session::StreamOwnership::with_waiter(Some(tx)),
    );
}

fn phase_changed_phases(jsonl: &str) -> Vec<String> {
    jsonl
        .lines()
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|row| row.get("type").and_then(|t| t.as_str()) == Some("phase_changed"))
        .map(|row| {
            row.get("phase")
                .and_then(|p| p.as_str())
                .unwrap_or("")
                .to_string()
        })
        .collect()
}

fn events_jsonl(events_dir: &tempfile::TempDir) -> String {
    std::fs::read_to_string(events_dir.path().join("events.jsonl")).expect("events.jsonl")
}

async fn emit_channel_token(
    actor: &Arc<SessionActor>,
    request_id: &RequestId,
    channel: SamplingChannel,
    text: &str,
    chunk_index: u64,
) {
    actor
        .handle_sampling_event(SamplingEvent::ChannelToken {
            request_id: request_id.clone(),
            channel,
            text: text.to_string(),
            chunk_index,
        })
        .await;
}

/// After partial streamed reasoning, while no new chunks arrive through the
/// 180s silent-reasoning idle window (GitHub #372), the session writer must
/// not keep appending `phase_changed: streaming_reasoning`. One phase entry
/// when the phase actually changes.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn phase_changed_streaming_reasoning_is_not_reemitted_during_silent_idle_after_partial_stream()
 {
    let silent_idle = xai_grok_sampler::stream::SILENT_REASONING_IDLE;
    assert_eq!(
        silent_idle,
        Duration::from_secs(180),
        "silent-reasoning idle is 180s (GitHub #372); do not weaken",
    );

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut fixture = make_replay_send_update_fixture().await;
            let events_dir = tempfile::tempdir().expect("events.jsonl tempdir");
            fixture.actor.events = crate::session::events::EventTracker::new(events_dir.path());
            let actor = Arc::new(fixture.actor);

            *actor
                .current_prompt_id
                .lock()
                .expect("current_prompt_id mutex poisoned") =
                Some("prompt-silent-idle-phase".to_string());
            actor.current_turn_number.set(1);

            let req = RequestId::random();
            own_request(&actor, &req);
            actor
                .handle_sampling_event(SamplingEvent::StreamStarted {
                    request_id: req.clone(),
                    timestamp_ms: 1_700_000_000_000,
                })
                .await;

            // Partial stream that then freezes: two reasoning chunks, no later tokens.
            emit_channel_token(&actor, &req, SamplingChannel::Reasoning, "Let me ", 0).await;
            emit_channel_token(&actor, &req, SamplingChannel::Reasoning, "think. ", 1).await;

            let jsonl_after_partial = events_jsonl(&events_dir);

            tokio::time::advance(silent_idle).await;

            drop(actor);
            let jsonl = events_jsonl(&events_dir);
            assert_eq!(
                jsonl, jsonl_after_partial,
                "the 180s silent-reasoning idle window with no new chunks must not append \
                 events.jsonl rows. after idle:\n{jsonl}",
            );
            let phases = phase_changed_phases(&jsonl);
            assert_eq!(
                phases,
                vec!["streaming_reasoning".to_string()],
                "after partial streamed reasoning, the session writer must not keep appending \
                 phase_changed: streaming_reasoning through the 180s silent idle window; \
                 one phase entry when the phase actually changes. events.jsonl:\n{jsonl}",
            );
        })
        .await;
}
