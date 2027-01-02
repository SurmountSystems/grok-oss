use super::super::replay_buffer_send_update_tests::make_replay_send_update_fixture;
use super::*;
use std::sync::Arc;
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

/// Consecutive identical `PhaseChanged` rows (same phase, no real transition)
/// must not append a second `phase_changed` line to `events.jsonl`.
/// A real transition (reasoning to text) still appends one new row.
#[tokio::test(flavor = "current_thread")]
async fn consecutive_identical_phase_changed_does_not_append_second_event() {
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
                Some("prompt-phase-dedupe".to_string());
            actor.current_turn_number.set(1);

            let req = RequestId::random();
            own_request(&actor, &req);
            actor
                .handle_sampling_event(SamplingEvent::StreamStarted {
                    request_id: req.clone(),
                    timestamp_ms: 1_700_000_000_000,
                })
                .await;

            // Two reasoning chunks: one real enter of streaming_reasoning, then a no-op same-phase emit.
            emit_channel_token(&actor, &req, SamplingChannel::Reasoning, "Let me ", 0).await;
            emit_channel_token(&actor, &req, SamplingChannel::Reasoning, "think. ", 1).await;
            // Text is a real phase transition; a second text chunk and a narration
            // stay in streaming_text and must not append again.
            emit_channel_token(&actor, &req, SamplingChannel::Text, "Answer.", 2).await;
            emit_channel_token(&actor, &req, SamplingChannel::Text, " More.", 3).await;
            emit_channel_token(&actor, &req, SamplingChannel::Narration, "Answer.", 4).await;

            drop(actor);
            let jsonl = std::fs::read_to_string(events_dir.path().join("events.jsonl"))
                .expect("events.jsonl");
            let phases = phase_changed_phases(&jsonl);
            assert_eq!(
                phases,
                vec![
                    "streaming_reasoning".to_string(),
                    "streaming_text".to_string(),
                ],
                "emitting the same phase twice in a row without a real phase transition \
                 must not append a second phase_changed event; a real transition still \
                 appends once. events.jsonl:\n{jsonl}",
            );
            for pair in phases.windows(2) {
                assert_ne!(
                    pair[0], pair[1],
                    "consecutive identical PhaseChanged rows are spam; events.jsonl:\n{jsonl}",
                );
            }
        })
        .await;
}
