#![cfg_attr(rustfmt, rustfmt::skip)]
    use super::*;

    // ── apply_session_event ────────────────────────────────────────────

    #[test]
    fn apply_compaction_started_sets_activity() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "hi".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(1),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 90000,
            context_window: 131072,
            percentage: 85,
            threshold_percent: None,
            threshold_tokens: None,
            reason: "threshold".into(),
        };
        assert!(apply_session_event(&update, &mut session, &mut scrollback, false));
        assert!(
            session.in_flight_prompt.is_none(),
            "compaction start implies server activity — cancel must not rewind prompt"
        );
        assert_eq!(
            session.compact_held_prompt.as_ref().map(|p| p.text.as_str()),
            Some("hi"),
            "hold prompt text for re-auth auto-resubmit if compact fails with auth"
        );
        match last_session_event(&scrollback) {
            Some(SessionEvent::CompactionStarted { percentage, reason, .. }) => {
                assert_eq!(percentage, 85);
                assert_eq!(reason, "threshold", "threshold compact keeps its reason");
            }
            other => panic!("expected CompactionStarted, got {other:?}"),
        }
    }

    #[test]
    fn family_switch_compact_banner_and_idle_loader() {
        use crate::app::agent::AgentCommand;
        use xai_grok_shell::extensions::notification::MODEL_FAMILY_SWITCH_COMPACT_BANNER;

        let mut agent = make_agent(Some("s1"));
        agent.running_wake_turn = Some(crate::app::agent_view::RunningWakeTurn {
            prompt_id: "task-completed-wake".into(),
            cancel_sent: false,
        });
        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 12_000,
            context_window: 200_000,
            percentage: 6,
            threshold_percent: None,
            threshold_tokens: None,
            reason: MODEL_FAMILY_SWITCH_COMPACT_BANNER.into(),
        };
        assert!(apply_child_view_session_event(&mut agent, &update, false));
        match last_session_event(&agent.scrollback) {
            Some(SessionEvent::CompactionStarted { percentage, reason, .. }) => {
                assert_eq!(percentage, 6);
                assert_eq!(reason, MODEL_FAMILY_SWITCH_COMPACT_BANNER);
            }
            other => panic!("expected family-switch CompactionStarted, got {other:?}"),
        }
        assert!(
            agent.session.state.is_compact_running(),
            "idle family-switch compact must own the turn-status command so the loader shows"
        );
        assert!(
            matches!(
                agent.session.state,
                crate::app::agent::AgentState::CommandRunning {
                    command: AgentCommand::SwitchModelCompact,
                    ..
                }
            ),
            "got {:?}",
            agent.session.state
        );
        assert!(
            agent.turn_started_at.is_some(),
            "turn timer needs turn_started_at, same as /compact"
        );
        assert!(
            agent.running_wake_turn.is_none(),
            "family-switch compact must drop a leftover wake marker like /compact"
        );

        let completed = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(12_000),
            tokens_after: 4_000,
            elapsed_ms: Some(1_500),
            summary_preview: None,
            saved_too_little: false,
        };
        assert!(apply_child_view_session_event(&mut agent, &completed, false));
        assert!(
            agent.session.state.is_idle(),
            "family-switch compact must return to idle when it finishes"
        );
        assert!(agent.turn_started_at.is_none());
        match last_session_event(&agent.scrollback) {
            Some(SessionEvent::CompactionCompleted {
                tokens_before,
                tokens_after,
                elapsed_ms,
                saved_too_little: _,
            }) => {
                assert_eq!(tokens_before, Some(12_000));
                assert_eq!(tokens_after, 4_000);
                assert_eq!(elapsed_ms, Some(1_500));
            }
            other => panic!("idle family-switch compact must flush the outcome immediately, got {other:?}"),
        }
    }

    #[test]
    fn family_switch_compact_failed_returns_to_idle() {
        use crate::app::agent::AgentCommand;
        use xai_grok_shell::extensions::notification::MODEL_FAMILY_SWITCH_COMPACT_BANNER;

        let mut agent = make_agent(Some("s1"));
        let started = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 12_000,
            context_window: 200_000,
            percentage: 6,
            threshold_percent: None,
            threshold_tokens: None,
            reason: MODEL_FAMILY_SWITCH_COMPACT_BANNER.into(),
        };
        assert!(apply_child_view_session_event(&mut agent, &started, false));
        assert!(matches!(
            agent.session.state,
            crate::app::agent::AgentState::CommandRunning {
                command: AgentCommand::SwitchModelCompact,
                ..
            }
        ));

        let failed = XaiSessionUpdate::AutoCompactFailed {
            error: "compaction failed".into(),
        };
        assert!(apply_child_view_session_event(&mut agent, &failed, false));
        assert!(
            agent.session.state.is_idle(),
            "family-switch compact must return to idle on failure"
        );
        assert!(agent.turn_started_at.is_none());
    }

    #[test]
    fn family_switch_compact_replay_does_not_start_command() {
        use xai_grok_shell::extensions::notification::MODEL_FAMILY_SWITCH_COMPACT_BANNER;

        let mut agent = make_agent(Some("s1"));
        agent.session.loading_replay = true;
        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 12_000,
            context_window: 200_000,
            percentage: 6,
            threshold_percent: None,
            threshold_tokens: None,
            reason: MODEL_FAMILY_SWITCH_COMPACT_BANNER.into(),
        };
        assert!(apply_child_view_session_event(&mut agent, &update, false));
        match last_session_event(&agent.scrollback) {
            Some(SessionEvent::CompactionStarted { reason, .. }) => {
                assert_eq!(reason, MODEL_FAMILY_SWITCH_COMPACT_BANNER);
            }
            other => panic!("replay must still paint the banner, got {other:?}"),
        }
        assert!(
            agent.session.state.is_idle(),
            "replayed family-switch compact must not own CommandRunning, got {:?}",
            agent.session.state
        );
        assert!(agent.turn_started_at.is_none());

        let completed = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(12_000),
            tokens_after: 4_000,
            elapsed_ms: Some(1_500),
            summary_preview: None,
            saved_too_little: false,
        };
        assert!(apply_child_view_session_event(&mut agent, &completed, false));
        assert!(
            agent.session.state.is_idle(),
            "replay completed must leave the pane idle"
        );
        match last_session_event(&agent.scrollback) {
            Some(SessionEvent::CompactionCompleted { tokens_after, .. }) => {
                assert_eq!(tokens_after, 4_000);
            }
            other => panic!("replay must flush the compact outcome immediately, got {other:?}"),
        }
    }

    #[test]
    fn threshold_compact_while_idle_does_not_start_switch_model_command() {
        let mut agent = make_agent(Some("s1"));
        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 90_000,
            context_window: 131_072,
            percentage: 85,
            threshold_percent: None,
            threshold_tokens: None,
            reason: "threshold".into(),
        };
        assert!(apply_child_view_session_event(&mut agent, &update, false));
        assert!(
            agent.session.state.is_idle(),
            "threshold compact must not steal the /model compact command, got {:?}",
            agent.session.state
        );
        assert!(agent.turn_started_at.is_none());
    }

    /// Compact failure keeps the hold; the reauth gate in the PromptResponse handler decides whether to stash it.
    #[test]
    fn apply_compaction_failed_keeps_held_prompt() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.compact_held_prompt = Some(InFlightPrompt {
            text: "retry after login".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(1),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        for error in [
            "authentication problem — re-authenticate using /login and retry.",
            "this conversation is too large to compact.",
        ] {
            let update = XaiSessionUpdate::AutoCompactFailed {
                error: error.into(),
            };
            assert!(apply_session_event(&update, &mut session, &mut scrollback, false));
            assert_eq!(
                session.compact_held_prompt.as_ref().map(|p| p.text.as_str()),
                Some("retry after login"),
            );
        }
    }

    /// `ImageDropped` joins notes with `\n` and pushes a system block.
    /// Pin the `\n` separator so a `notes.join(" ")` regression is caught.
    #[test]
    fn apply_image_dropped_pushes_scrollback_block() {
        use crate::scrollback::block::RenderBlock;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        let before = scrollback.len();
        let notes = vec![
            "Image 1 was dropped: corrupt.".to_string(),
            "Image 2 was dropped: too small (4×3).".to_string(),
        ];
        let update = XaiSessionUpdate::ImageDropped {
            notes: notes.clone(),
        };
        let changed = apply_session_event(&update, &mut session, &mut scrollback, false);
        assert!(changed);
        assert_eq!(scrollback.len(), before + 1);
        let entry = scrollback.entries_mut().last().expect("entry pushed");
        match &entry.block {
            RenderBlock::System(b) => {
                assert!(b.text.contains(
                    notes
                        .first()
                        .unwrap_or_else(|| panic!("missing note"))
                        .as_str()
                ));
                assert!(b.text.contains(
                    notes
                        .get(1)
                        .unwrap_or_else(|| panic!("missing note"))
                        .as_str()
                ));
                assert!(
                    b.text.contains('\n'),
                    "expected \\n separator between dropped notes, got: {:?}",
                    b.text
                );
            }
            other => panic!("expected System block, got {other:?}"),
        }
    }

    /// A successful compression needs no user action: log-only, no toast, no scrollback block, no redraw.
    /// The same holds live and on session replay.
    #[test]
    fn image_compressed_is_invisible_in_tui() {
        for replay in [false, true] {
            let mut agent = make_agent(Some("s1"));
            agent.session.loading_replay = replay;
            assert!(!apply_image_compressed(
                &mut agent,
                &[compressed_entry(1), compressed_entry(2)],
                "Compressed Image 1: 4.2 MB (3024x1964) \u{2192} 780 KB (1568x1018)",
            ));
            assert!(agent.toast.is_none(), "no toast (replay={replay})");
            assert_eq!(agent.scrollback.len(), 0, "no block (replay={replay})");
        }
    }

    /// The re-encode fallback (empty `images`) means the oversized original was kept.
    /// That warrants a persistent warning line, not a transient toast.
    #[test]
    fn image_compressed_fallback_warning_stays_in_scrollback() {
        use crate::scrollback::block::RenderBlock;
        let mut agent = make_agent(Some("s1"));
        let msg = "Image 1 could not be re-encoded under the 1.5 MB limit; the original attachment was kept.";
        assert!(apply_image_compressed(&mut agent, &[], msg));
        assert!(agent.toast.is_none(), "warning must not be transient");
        let entry = agent.scrollback.entries_mut().last().expect("block pushed");
        match &entry.block {
            RenderBlock::System(b) => assert_eq!(b.text, msg),
            other => panic!("expected System block, got {other:?}"),
        }
    }

    #[test]
    fn apply_retry_state_retrying_clears_in_flight_prompt() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "retry me".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(2),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        let retry = RetryState::Retrying {
            attempt: 1,
            max_retries: 3,
            reason: "rate limited".into(),
            error_type: None,
        };
        apply_retry_state(&retry, &mut session, &mut scrollback, false);
        assert!(
            session.in_flight_prompt.is_none(),
            "RetryState bypasses session/update in_flight hook"
        );
    }

    fn thought_chunk_update(text: &str) -> acp::SessionUpdate {
        acp::SessionUpdate::AgentThoughtChunk(acp::ContentChunk::new(acp::ContentBlock::Text(
            acp::TextContent::new(text.to_string()),
        )))
    }

    fn running_thinking_header(scrollback: &ScrollbackState) -> String {
        use crate::appearance::AppearanceConfig;
        use crate::scrollback::block::BlockContent;
        use crate::scrollback::types::{BlockContext, DisplayMode};
        for i in 0..scrollback.len() {
            let Some(entry) = scrollback.get(i) else {
                continue;
            };
            if !entry.is_running {
                continue;
            }
            let RenderBlock::Thinking(t) = &entry.block else {
                continue;
            };
            let output = t.output(&BlockContext {
                mode: DisplayMode::Collapsed,
                is_running: true,
                width: 80,
                raw: false,
                max_lines: None,
                appearance: AppearanceConfig::default(),
                is_selected: false,
                cwd: None,
            });
            return output
                .lines
                .iter()
                .map(|l| crate::scrollback::types::line_plain_text(&l.content))
                .collect::<Vec<_>>()
                .join("\n");
        }
        panic!("no running thinking block");
    }

    #[test]
    fn retrying_after_thought_chunks_resets_live_thinking_block() {
        crate::appearance::cache::set_show_thinking_blocks(true);
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        let first = "first-attempt-thought-UNIQUE-alpha";
        let second = "second-attempt-thought-UNIQUE-beta";
        assert!(session.tracker.handle_update(
            thought_chunk_update(first),
            &NotificationMeta::default(),
            &mut scrollback,
        ));
        apply_retry_state(
            &RetryState::Retrying {
                attempt: 2,
                max_retries: 5,
                reason: "API error (status 500 Internal Server Error)".into(),
                error_type: Some("api".into()),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        assert!(session.tracker.handle_update(
            thought_chunk_update(second),
            &NotificationMeta::default(),
            &mut scrollback,
        ));
        let mut live = None;
        let mut aborted_first = false;
        for i in 0..scrollback.len() {
            let Some(entry) = scrollback.get(i) else {
                continue;
            };
            let RenderBlock::Thinking(t) = &entry.block else {
                continue;
            };
            if entry.is_running {
                live = Some(t.text().to_string());
            } else if t.is_aborted() {
                assert!(
                    t.text().contains(first),
                    "aborted thinking should keep first-attempt text, got {:?}",
                    t.text()
                );
                assert!(
                    !t.text().contains(second),
                    "aborted thinking should not include second-attempt text, got {:?}",
                    t.text()
                );
                aborted_first = true;
            }
        }
        let live = live.expect("live thinking block after retry");
        assert!(
            live.contains(second),
            "live thinking should be the second attempt, got {live:?}"
        );
        assert!(
            !live.contains(first),
            "live thinking must not keep first-attempt text, got {live:?}"
        );
        assert!(aborted_first, "prior thinking block should be mark_aborted()");
    }

    #[test]
    fn thinking_header_shows_retrying_attempt_and_reason() {
        crate::appearance::cache::set_show_thinking_blocks(true);
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        assert!(session.tracker.handle_update(
            thought_chunk_update("first-attempt-thought-UNIQUE-alpha"),
            &NotificationMeta::default(),
            &mut scrollback,
        ));
        apply_retry_state(
            &RetryState::Retrying {
                attempt: 2,
                max_retries: 5,
                reason: "API error (status 500 Internal Server Error)".into(),
                error_type: Some("api".into()),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        match session.tracker.activity() {
            Some(TurnActivity::Retrying { attempt, max_retries, .. }) => {
                assert_eq!(attempt, 2);
                assert_eq!(max_retries, 5);
            }
            other => panic!("expected Retrying activity, got {other:?}"),
        }
        let header = running_thinking_header(&scrollback);
        assert!(
            header.contains("Retrying 2/5"),
            "thinking header should include retry attempt, got {header:?}"
        );
        assert!(
            header.contains("HTTP 500"),
            "thinking header should include HTTP 500, got {header:?}"
        );
        assert!(session.tracker.handle_update(
            thought_chunk_update("second-attempt-thought-UNIQUE-beta"),
            &NotificationMeta::default(),
            &mut scrollback,
        ));
        let header = running_thinking_header(&scrollback);
        assert!(
            !header.contains("Retrying 2/5"),
            "retry chrome should clear after the next thought chunk, got {header:?}"
        );
        assert!(
            !header.contains("HTTP 500"),
            "retry chrome should clear after the next thought chunk, got {header:?}"
        );
    }

    /// Same send failure must not append a new identical yellow row per attempt.
    /// One notice while retries continue. After they stop, that sentence stays.
    #[test]
    fn same_send_failure_retries_keep_one_network_request_notice() {
        let raw = "error sending request for url (https://api.x.ai/v1/responses)";
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        let notice_rows = |scrollback: &ScrollbackState| -> Vec<String> {
            (0..scrollback.len())
                .filter_map(|i| match scrollback.get(i).map(|entry| &entry.block) {
                    Some(RenderBlock::SessionEvent(block)) => Some(block.event.message()),
                    _ => None,
                })
                .filter(|text| {
                    text.contains("Network request failed") && text.contains("retrying")
                })
                .collect()
        };
        for attempt in 1..=4 {
            apply_retry_state(
                &RetryState::Retrying {
                    attempt,
                    max_retries: 5,
                    reason: raw.into(),
                    error_type: Some("http".into()),
                },
                &mut session,
                &mut scrollback,
                false,
            );
        }
        let during = notice_rows(&scrollback);
        assert_eq!(
            during.len(),
            1,
            "several retries of the same send failure must leave one notice, got {during:?}"
        );
        assert!(
            during[0].contains("Network request failed"),
            "notice must name the network request failure, got {}",
            during[0]
        );
        assert!(
            during[0].contains("retrying"),
            "notice must say retrying while attempts continue, got {}",
            during[0]
        );
        apply_retry_state(
            &RetryState::Exhausted {
                attempts: 4,
                reason: raw.into(),
                is_rate_limited: false,
            },
            &mut session,
            &mut scrollback,
            false,
        );
        let after = notice_rows(&scrollback);
        assert_eq!(
            after.len(),
            1,
            "exhausted retries must not stack another copy and must not delete the notice, got {after:?}"
        );
        assert!(
            after[0].contains("Network request failed") && after[0].contains("retrying"),
            "the failure the operator can read must keep the sentence, got {}",
            after[0]
        );
    }

    /// Live hang: StreamResumed after attempt 1 painted leftover
    /// "reconnecting" plus the phase timer. After headers, the wait is
    /// first token. Do not call that reconnecting.
    #[test]
    fn apply_retry_state_stream_resumed_names_first_token_wait_not_reconnecting() {
        use crate::acp::tracker::TurnActivity;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.set_retry_activity(Some(TurnActivity::Retrying {
            attempt: 1,
            max_retries: u32::MAX,
            reason: "first token timed out · next try in 2s".into(),
            error_type: None,
        }));
        apply_retry_state(&RetryState::StreamResumed, &mut session, &mut scrollback, false);
        match session.tracker.activity() {
            Some(TurnActivity::Retrying {
                attempt: 1,
                reason,
                ..
            }) => {
                let lower = reason.to_ascii_lowercase();
                assert!(
                    lower.contains("first token"),
                    "StreamResumed must name the first-token wait, got {reason}"
                );
                assert!(
                    !lower.contains("reconnect"),
                    "reconnecting is the wrong label for first-token wait, got {reason}"
                );
            }
            other => panic!("expected Retrying first-token wait, got {other:?}"),
        }
    }

    /// Attempt 2 after StreamResumed must keep `waiting for first token`
    /// so leftover chrome matches `Retrying the model request (attempt 2):
    /// waiting for first token`. Nested implementors stay running; this
    /// is not a failed request.
    #[test]
    fn apply_retry_state_stream_resumed_attempt_two_keeps_first_token_wait() {
        use crate::acp::tracker::TurnActivity;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.set_retry_activity(Some(TurnActivity::Retrying {
            attempt: 2,
            max_retries: u32::MAX,
            reason: "first token timed out · next try in 2s".into(),
            error_type: None,
        }));
        apply_retry_state(&RetryState::StreamResumed, &mut session, &mut scrollback, false);
        match session.tracker.activity() {
            Some(TurnActivity::Retrying {
                attempt: 2,
                reason,
                ..
            }) => {
                assert_eq!(reason, "waiting for first token");
                let chrome = format!("Retrying the model request (attempt 2): {reason}");
                assert!(chrome.contains("Retrying the model request"));
                assert!(chrome.contains("waiting for first token"));
            }
            other => panic!("expected Retrying attempt 2 first-token wait, got {other:?}"),
        }
        assert!(
            session.in_flight_prompt.is_none(),
            "/compact queued on L1 must not be treated as a failed in-flight prompt"
        );
    }

    #[test]
    fn retry_exhausted_rate_limited_sets_flag() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();

        assert!(!session.rate_limited);
        apply_retry_state(
            &RetryState::Exhausted {
                attempts: 3,
                reason: "rate limited".into(),
                is_rate_limited: true,
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            session.rate_limited,
            "rate_limited flag must be set when is_rate_limited is true"
        );
    }

    #[test]
    fn retry_exhausted_rate_limited_empty_reason_uses_oauth_fallback() {
        use xai_grok_shell::sampling::error::RATE_LIMITED_USER_MESSAGE_OAUTH;

        let empty = RetryState::Exhausted {
            attempts: 3,
            reason: "".into(),
            is_rate_limited: true,
        };

        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(&empty, &mut session, &mut scrollback, false);
        match last_session_event(&scrollback) {
            Some(SessionEvent::RetryFailed { error, .. }) => {
                assert_eq!(error, RATE_LIMITED_USER_MESSAGE_OAUTH);
            }
            other => panic!("expected empty-rate-limit RetryFailed, got {other:?}"),
        }
    }

    /// Production `RetryState::Exhausted.reason` is `SamplingError::Api`'s Display: `API error (status 429 Too Many Requests): …`.
    #[test]
    fn retry_exhausted_rate_limited_surfaces_server_detail() {
        let body = "The model is currently at capacity due to high demand. Please try again.";
        let reason = format!("API error (status 429 Too Many Requests): {body}");
        let exhausted = RetryState::Exhausted {
            attempts: 3,
            reason: reason.clone(),
            is_rate_limited: true,
        };

        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(&exhausted, &mut session, &mut scrollback, false);
        match last_session_event(&scrollback) {
            Some(SessionEvent::RetryFailed { error, .. }) => {
                assert_eq!(error, body);
                assert!(!error.contains("API error (status"));
            }
            other => panic!("expected detail RetryFailed, got {other:?}"),
        }
    }

    #[test]
    fn retry_exhausted_api_key_rewrites_consumer_subscription_upsell() {
        use xai_grok_shell::sampling::error::RATE_LIMITED_USER_MESSAGE_API_KEY;

        let rpm = RetryState::Exhausted {
            attempts: 2,
            reason: "API error (status 429 Too Many Requests): \
                     Some resource has been exhausted: You are sending requests too quickly. \
                     Please slow down, or upgrade to a Grok subscription for higher limits: \
                     https://grok.com/supergrok"
                .into(),
            is_rate_limited: true,
        };

        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(&rpm, &mut session, &mut scrollback, true);
        match last_session_event(&scrollback) {
            Some(SessionEvent::RetryFailed { error, .. }) => {
                assert_eq!(error, RATE_LIMITED_USER_MESSAGE_API_KEY);
                assert!(!error.contains("grok.com/supergrok"));
            }
            other => panic!("expected API-key rate-limit RetryFailed, got {other:?}"),
        }
    }

    #[test]
    fn retry_exhausted_non_rate_limited_does_not_set_flag() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();

        apply_retry_state(
            &RetryState::Exhausted {
                attempts: 3,
                reason: "server error".into(),
                is_rate_limited: false,
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            !session.rate_limited,
            "rate_limited flag must not be set when is_rate_limited is false"
        );
    }

    /// A rate-limit exhaustion whose flattened reason carries the free-usage code sets both flags and pushes NO generic block.
    /// The driver shows the paywall modal on PromptResponse; viewers keep no marker.
    #[test]
    fn retry_exhausted_free_usage_sets_paywall_flag_without_marker() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "try me again".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(2),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });

        apply_retry_state(
            &RetryState::Exhausted {
                attempts: 0,
                reason: "API error (status 429 Too Many Requests): \
                         subscription:free-usage-exhausted: You have used all your free usage."
                    .into(),
                is_rate_limited: true,
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            session.rate_limited,
            "free-usage keeps rate_limited (TurnFailed/toast suppression)"
        );
        assert!(session.free_usage_blocked);
        assert_eq!(
            scrollback.len(),
            0,
            "no RetryFailed marker — the paywall modal shows instead"
        );
        assert!(
            session.in_flight_prompt.is_none(),
            "free-usage exhaustion clears in_flight_prompt like other failures"
        );
    }

    #[test]
    fn apply_retry_state_disk_full_pushes_session_event() {
        use xai_grok_shell::extensions::notification::{
            DISK_FULL_ERROR_TYPE, DISK_FULL_USER_MESSAGE,
        };
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: DISK_FULL_ERROR_TYPE.into(),
                message: DISK_FULL_USER_MESSAGE.into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        match scrollback.last().map(|e| &e.block) {
            Some(RenderBlock::SessionEvent(ev)) => {
                assert!(matches!(ev.event, SessionEvent::DiskFull));
                assert_eq!(ev.event.message(), DISK_FULL_USER_MESSAGE);
            }
            other => panic!("expected DiskFull session event, got {other:?}"),
        }
    }

    #[test]
    fn apply_retry_state_credit_limit_exhausted_preserves_in_flight_prompt() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "stash me".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(2),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        apply_retry_state(
            &RetryState::Exhausted {
                attempts: 3,
                reason: "status 403: run out of credits".into(),
                is_rate_limited: false,
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            session.credit_limit_blocked,
            "credit_limit_blocked must be set for credit-limit 403"
        );
        assert!(
            session.in_flight_prompt.is_some(),
            "in_flight_prompt must be preserved so PromptResponse handler can stash it"
        );
        assert_eq!(session.in_flight_prompt.unwrap().text, "stash me");
    }

    #[test]
    fn apply_retry_state_credit_limit_failed_preserves_in_flight_prompt() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "stash me too".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(3),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".into(),
                message: "status 403: run out of credits".into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            session.credit_limit_blocked,
            "credit_limit_blocked must be set for credit-limit 403"
        );
        assert!(
            session.in_flight_prompt.is_some(),
            "in_flight_prompt must be preserved so PromptResponse handler can stash it"
        );
        assert_eq!(session.in_flight_prompt.unwrap().text, "stash me too");
    }

    #[test]
    fn apply_retry_state_pool_402_sets_credit_limit_blocked() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "pool blocked".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(5),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".into(),
                message:
                    "API error (status 402 Payment Required): Grok Build usage balance exhausted"
                        .into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            session.credit_limit_blocked,
            "credit_limit_blocked must be set for pool 402 balance exhausted"
        );
        assert!(session.in_flight_prompt.is_some());
    }

    #[test]
    fn apply_retry_state_non_credit_limit_failed_clears_in_flight_prompt() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "gone".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(4),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".into(),
                message: "internal server error".into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            !session.credit_limit_blocked,
            "credit_limit_blocked must NOT be set for non-credit-limit errors"
        );
        assert!(
            session.in_flight_prompt.is_none(),
            "in_flight_prompt must be cleared for non-credit-limit errors"
        );
    }

    #[test]
    fn is_reauthable_failure_matrix() {
        assert!(is_reauthable_failure(Some("auth"), "Unauthorized (401)"));
        assert!(is_reauthable_failure(
            Some("api"),
            "Unauthorized (401) from https://proxy/v1/responses"
        ));
        assert!(is_reauthable_failure(None, "Unauthorized (401)"));
        // legacy_auth carries its own migration guidance, so it is excluded
        assert!(!is_reauthable_failure(
            Some("legacy_auth"),
            "Unauthorized (401) ... deprecated authentication method"
        ));
        // auth_transient means the shell says the failure self-heals (refreshable credential, no sticky verdict, e.g. a post-wake network gap).
        // Even with a 401 in the message, the `/login` banner must not fire
        assert!(!is_reauthable_failure(
            Some("auth_transient"),
            "Unauthorized (401)\n\nAuthentication is temporarily unavailable"
        ));
        // Nested spawn that sent no Bearer. Parent still talks. Do not paint /login.
        assert!(!is_reauthable_failure(
            Some("auth"),
            "Unauthorized (401) from https://cli-chat-proxy.grok.com/v1/responses: Invalid or expired credentials (auth_kind=other, x_xai_token_auth=xai-grok-cli, upstream=Unauthenticated, reason=no auth context)"
        ));
        // Live nested 401 (Operator 2026-10-16). A Bearer rode the wire. The proxy still has no session. Parent talks.
        assert!(!is_reauthable_failure(
            Some("auth"),
            "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)"
        ));
        // Compact wrappers sometimes drop `reason=no auth context` and keep `auth_kind=other`.
        assert!(!is_reauthable_failure(
            Some("auth"),
            "Unauthorized (401): Invalid or expired credentials (auth_kind=other, x_xai_token_auth=xai-grok-cli)"
        ));
        // A parent JWT that actually expired still is re-authable.
        assert!(is_reauthable_failure(
            Some("auth"),
            "Unauthorized (401) from https://cli-chat-proxy.grok.com/v1/responses: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=Unauthenticated)"
        ));
        // Unrelated failures must not be treated as re-authable.
        assert!(!is_reauthable_failure(
            Some("api"),
            "internal server error"
        ));
        // Unrelated failures must not be treated as re-authable.
        assert!(!is_reauthable_failure(
            Some("api"),
            "internal server error"
        ));
        assert!(!is_reauthable_failure(Some("api"), "model not found"));
    }

    /// A 401 with `error_type == "auth"` and an expired Bearer shows the actionable re-auth prompt instead of the raw "Retry failed: Unauthorized (401) …" dump.
    #[test]
    fn apply_retry_state_auth_failure_pushes_reauth_prompt() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth".into(),
                message: "Unauthorized (401) from https://cli-chat-proxy.grok.com/v1/responses: \
                          Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, \
                          upstream=Unauthenticated)"
                    .into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            matches!(
                last_session_event(&scrollback),
                Some(SessionEvent::ReAuthRequired)
            ),
            "expired bearer 401 must surface the actionable re-auth prompt"
        );
        assert!(!session.credit_limit_blocked);
    }

    /// Nested L2 401 `reason=no auth context` while the parent session still talks must not paint `/login`.
    /// Operator: "Authentication required: your session has expired or your credentials were rejected. Run /login to re-authenticate, then resend your message. It's all so obnoxious."
    #[test]
    fn apply_retry_state_nested_no_auth_context_does_not_paint_login_while_parent_talks() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth".into(),
                message: "Unauthorized (401) from https://cli-chat-proxy.grok.com/v1/responses: Invalid or expired credentials (auth_kind=other, x_xai_token_auth=xai-grok-cli, upstream=Unauthenticated, reason=no auth context)".into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        assert!(
            !matches!(
                last_session_event(&scrollback),
                Some(SessionEvent::ReAuthRequired)
            ),
            "nested spawn 401 with no auth context must not tell the Operator to /login while the parent turn still works"
        );
        assert_eq!(count_reauth_required(&scrollback), 0);
        let painted = painted_session_and_system_text(&scrollback);
        assert_eq!(
            painted.matches("Authentication required:").count(),
            0,
            "nested 401 while parent talks must not paint Authentication required. painted={painted}"
        );
        assert_eq!(
            painted
                .matches("Run /login to re-authenticate, then resend your message.")
                .count(),
            0,
            "nested 401 while parent talks must not paint Run /login. painted={painted}"
        );
    }

    /// Live nested 401: auth_kind=bearer, PermissionDenied, reason=no auth context.
    /// Operator: Authentication required /login painted while the parent still talks.
    #[test]
    fn apply_retry_state_nested_bearer_no_auth_context_does_not_paint_login_while_parent_talks() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth".into(),
                message: "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)".into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        assert!(
            !matches!(
                last_session_event(&scrollback),
                Some(SessionEvent::ReAuthRequired)
            ),
            "live nested 401 with a Bearer and no auth context must not tell the Operator to /login while the parent turn still works"
        );
        assert_eq!(count_reauth_required(&scrollback), 0);
        let painted = painted_session_and_system_text(&scrollback);
        assert_eq!(
            painted.matches("Authentication required:").count(),
            0,
            "live nested bearer 401 while parent talks must not paint Authentication required. painted={painted}"
        );
        assert_eq!(
            painted
                .matches("Run /login to re-authenticate, then resend your message.")
                .count(),
            0,
            "live nested bearer 401 while parent talks must not paint Run /login. painted={painted}"
        );
    }

    /// Operator: "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)"
    /// "And also you don't resume after login. You just sit there as if I've done nothing, which is not useful."
    /// Nested bearer 401 must keep the parent in-flight prompt so login can resume.
    #[test]
    fn apply_retry_state_nested_bearer_no_auth_context_does_not_leave_parent_sitting_idle() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "parent still talking".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(7),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth".into(),
                message: "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)".into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        assert!(
            session.in_flight_prompt.is_some(),
            "nested bearer+xai-grok-cli+no auth context 401 must not leave the parent sitting idle"
        );
        assert_eq!(
            session.in_flight_prompt.as_ref().map(|p| p.text.as_str()),
            Some("parent still talking")
        );
        assert_eq!(count_reauth_required(&scrollback), 0);
    }

    /// Operator live after grok-oss 1.0.45: 401, then orange
    /// "Authentication temporarily unavailable … Try sending again in a moment."
    /// Tagging nested missing-auth as `auth_transient` must not paint that banner.
    #[test]
    fn apply_retry_state_nested_bearer_no_auth_context_does_not_paint_authentication_temporarily_unavailable()
    {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth_transient".into(),
                message: "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)".into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        assert_eq!(count_reauth_required(&scrollback), 0);
        match last_session_event(&scrollback) {
            Some(SessionEvent::RequestFailed { headline, detail, .. }) => {
                assert_ne!(
                    headline, "Authentication temporarily unavailable",
                    "Operator: Authentication temporarily unavailable must not replace resume. Retry with the live Bearer."
                );
                assert!(
                    !detail.contains("Try sending again in a moment"),
                    "AuthTransient action copy must not replace the nested 401, got {detail}"
                );
                assert!(
                    detail.contains("reason=no auth context"),
                    "keep the nested 401 visible, got {detail}"
                );
            }
            other => panic!("keep the nested 401 visible as RequestFailed, got {other:?}"),
        }
    }

    /// Operator: "This is a fucking lie btw: Re-authenticated. Resuming nested work…"
    /// A nested retry that still 401s with auth_kind=bearer plus reason=no auth context
    /// must strip that success sentence and keep the 401 visible.
    #[test]
    fn apply_retry_state_nested_bearer_no_auth_context_does_not_leave_resuming_nested_work_copy() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        scrollback.push_block(RenderBlock::system(
            "Re-authenticated. Resuming nested work\u{2026}".to_string(),
        ));
        scrollback.push_block(RenderBlock::system(
            "Re-authenticated. Resuming nested work...".to_string(),
        ));
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth".into(),
                message: "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)".into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        let still_painted = (0..scrollback.len()).any(|i| {
            matches!(
                scrollback.entry(i).map(|e| &e.block),
                Some(RenderBlock::System(sys))
                    if crate::app::dispatch::is_resuming_nested_work_copy(&sys.text)
            )
        });
        assert!(
            !still_painted,
            "owed outcome: the product does not paint Re-authenticated. Resuming nested work when the nested retry still 401s with auth_kind=bearer plus reason=no auth context"
        );
        assert_eq!(count_reauth_required(&scrollback), 0);
        assert!(
            matches!(
                last_session_event(&scrollback),
                Some(SessionEvent::RequestFailed { .. })
            ),
            "keep the nested 401 visible"
        );
    }

    /// Nested give-up after recovery claimed success must not paint `/login` while the parent talks.
    #[test]
    fn apply_retry_state_nested_auth_give_up_does_not_paint_login() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "nested_auth".into(),
                message: "Auth recovery succeeded but 4 authenticated inference requests were still rejected (401); giving up after 3 retries. Turn ran 36m57s wall-clock.".into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        assert_eq!(
            count_reauth_required(&scrollback),
            0,
            "nested give-up after recovery must not tell the Operator to /login while the parent turn still works"
        );
    }

    #[test]
    fn apply_retry_state_auth_kind_other_does_not_paint_login() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth".into(),
                message: "Unauthorized (401): Invalid or expired credentials (auth_kind=other, x_xai_token_auth=xai-grok-cli)".into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        assert_eq!(count_reauth_required(&scrollback), 0);
    }

    fn count_reauth_required(scrollback: &ScrollbackState) -> usize {
        (0..scrollback.len())
            .filter(|&i| {
                matches!(
                    scrollback.get(i).map(|e| &e.block),
                    Some(RenderBlock::SessionEvent(ev))
                        if matches!(ev.event, SessionEvent::ReAuthRequired)
                )
            })
            .count()
    }

    fn painted_session_and_system_text(scrollback: &ScrollbackState) -> String {
        (0..scrollback.len())
            .filter_map(|i| {
                let block = &scrollback.get(i)?.block;
                match block {
                    RenderBlock::SessionEvent(ev) => Some(ev.event.message()),
                    RenderBlock::System(sys) => Some(sys.text.clone()),
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn auth_failed_retry() -> RetryState {
        RetryState::Failed {
            error_type: "auth".into(),
            message: "Unauthorized (401) from https://cli-chat-proxy.grok.com/v1/responses: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=Unauthenticated)".into(),
        }
    }

    /// After one Authentication required expiry line, a second failed nested run in the same expired session does not paint that sentence again.
    #[test]
    fn apply_retry_state_auth_expiry_is_shown_once_for_a_later_failed_nested_run() {
        use crate::scrollback::blocks::SubagentBlock;
        use std::time::Duration;

        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Exhausted {
                attempts: 1,
                reason: "Unauthorized (401)".into(),
                is_rate_limited: false,
            },
            &mut session,
            &mut scrollback,
            false,
        );
        apply_retry_state(&auth_failed_retry(), &mut session, &mut scrollback, false);
        assert_eq!(
            count_reauth_required(&scrollback),
            1,
            "the first expiry must still paint the /login sentence"
        );
        let first = SessionEvent::ReAuthRequired.message();
        assert!(
            first.contains("/login"),
            "the Operator still sees that they need /login: {first}"
        );

        scrollback.push_block(RenderBlock::Subagent(SubagentBlock::failed(
            "nested run",
            "child-1",
            Duration::from_secs(1),
            Some("Unauthorized (401)".into()),
        )));
        apply_retry_state(&auth_failed_retry(), &mut session, &mut scrollback, false);
        assert_eq!(
            count_reauth_required(&scrollback),
            1,
            "a later failed nested run in the same expired session must not stack the expiry sentence"
        );
        assert!(
            SessionEvent::ReAuthRequired.message().contains("/login"),
            "the Operator still sees that they need /login"
        );
    }

    /// Single expiry does not paint Authentication required / Run /login twice.
    #[test]
    fn single_expiry_does_not_paint_authentication_required_login_nag_twice() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(&auth_failed_retry(), &mut session, &mut scrollback, false);
        apply_retry_state(&auth_failed_retry(), &mut session, &mut scrollback, false);
        assert_eq!(
            count_reauth_required(&scrollback),
            1,
            "one expiry must paint Authentication required once, not twice"
        );
        let painted = (0..scrollback.len())
            .filter_map(|i| {
                let block = &scrollback.get(i)?.block;
                match block {
                    RenderBlock::SessionEvent(ev) => Some(ev.event.message()),
                    RenderBlock::System(sys) => Some(sys.text.clone()),
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            painted.matches("Authentication required:").count(),
            1,
            "single expiry must not paint Authentication required twice. painted={painted}"
        );
        assert_eq!(
            painted
                .matches("Run /login to re-authenticate, then resend your message.")
                .count(),
            1,
            "single expiry must not paint Run /login twice. painted={painted}"
        );
    }

    /// Login strips the stale banner. A later real expiry in that session must still paint once.
    #[test]
    fn apply_retry_state_auth_expiry_shows_again_after_the_banner_is_stripped() {
        use crate::scrollback::blocks::SubagentBlock;
        use std::time::Duration;

        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(&auth_failed_retry(), &mut session, &mut scrollback, false);
        scrollback.push_block(RenderBlock::Subagent(SubagentBlock::failed(
            "nested run",
            "child-1",
            Duration::from_secs(1),
            None,
        )));
        apply_retry_state(&auth_failed_retry(), &mut session, &mut scrollback, false);
        assert_eq!(count_reauth_required(&scrollback), 1);

        let reauth_id = (0..scrollback.len()).find_map(|i| {
            let entry = scrollback.get(i)?;
            match &entry.block {
                RenderBlock::SessionEvent(ev)
                    if matches!(ev.event, SessionEvent::ReAuthRequired) =>
                {
                    Some(entry.id)
                }
                _ => None,
            }
        });
        let Some(reauth_id) = reauth_id else {
            panic!("expected the first expiry banner");
        };
        assert!(scrollback.remove_entry(reauth_id));
        assert_eq!(count_reauth_required(&scrollback), 0);

        apply_retry_state(&auth_failed_retry(), &mut session, &mut scrollback, false);
        assert_eq!(
            count_reauth_required(&scrollback),
            1,
            "a later real expiry after /login must still paint the sentence"
        );
        let msg = SessionEvent::ReAuthRequired.message();
        assert!(msg.contains("/login"), "must still point at /login: {msg}");
    }

    /// A recoverable auth failure preserves `in_flight_prompt` so the PromptResponse handler can stash it for auto-resubmit after re-auth.
    #[test]
    fn apply_retry_state_auth_failure_preserves_in_flight_prompt() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.in_flight_prompt = Some(InFlightPrompt {
            text: "retry after login".into(),
            images: Vec::new(),
            scrollback_entry: EntryId::new(5),
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        apply_retry_state(
            &RetryState::Failed {
                error_type: "auth".into(),
                message: "Unauthorized (401) from https://proxy/v1/messages".into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            session.in_flight_prompt.is_some(),
            "in_flight_prompt must be preserved on a recoverable auth failure"
        );
        assert_eq!(session.in_flight_prompt.unwrap().text, "retry after login");
    }

    /// A 401 reported with a non-auth `error_type` but an "Unauthorized (401)" message (the `SamplingErrorKind::Api` path) also prompts.
    #[test]
    fn apply_retry_state_401_message_without_auth_type_prompts_reauth() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".into(),
                message: "Unauthorized (401) from https://proxy/v1/responses: invalid credentials"
                    .into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(matches!(
            last_session_event(&scrollback),
            Some(SessionEvent::ReAuthRequired)
        ));
    }

    /// Legacy WebLogin auth keeps its verbose message (with `grok logout` / `grok login` guidance), not the generic re-auth prompt.
    #[test]
    fn apply_retry_state_legacy_auth_keeps_detailed_message() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "legacy_auth".into(),
                message: "Unauthorized (401) ... deprecated authentication method (WebLogin) ... \
                          run `grok logout` then `grok login`"
                    .into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(matches!(
            last_session_event(&scrollback),
            Some(SessionEvent::RetryFailed { .. })
        ));
    }

    /// Non-auth terminal failures render the formatted RequestFailed banner (same visual treatment as 401 re-auth), not a raw RetryFailed dump.
    #[test]
    fn apply_retry_state_generic_failure_shows_request_failed_banner() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".into(),
                message: r#"API error (status 500 Internal Server Error): {"error":"upstream exploded"}"#.into(),
            },
            &mut session,
            &mut scrollback, false);
        match last_session_event(&scrollback) {
            Some(SessionEvent::RequestFailed {
                status,
                headline,
                detail,
            }) => {
                assert_eq!(status, Some(500));
                assert_eq!(headline, "Server error (500)");
                assert_eq!(
                    detail,
                    "Something went wrong on our side. Wait a minute and send again."
                );
            }
            other => panic!("expected RequestFailed, got {other:?}"),
        }
    }

    #[test]
    fn apply_retry_state_403_shows_clean_denied_banner() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".into(),
                message: "API error (status 403 Forbidden): Access to the chat endpoint is denied"
                    .into(),
            },
            &mut session,
            &mut scrollback,
            false,
        );
        match last_session_event(&scrollback) {
            Some(SessionEvent::RequestFailed {
                status,
                headline,
                detail,
            }) => {
                assert_eq!(status, Some(403));
                assert_eq!(headline, "Request denied (403)");
                assert_eq!(detail, "Access to the chat endpoint is denied");
            }
            other => panic!("expected RequestFailed, got {other:?}"),
        }
    }

    /// A context overflow shows the actionable `ContextTooLarge` prompt (not the raw `RetryFailed`).
    /// `PromptResponse` then suppresses the redundant `TurnFailed`.
    #[test]
    fn apply_retry_state_context_length_shows_context_too_large() {
        use xai_grok_shell::extensions::notification::CONTEXT_LENGTH_ERROR_TYPE;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: CONTEXT_LENGTH_ERROR_TYPE.into(),
                message: "API error (status 500): the prompt is too long for this model's \
                          context window"
                    .into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            matches!(
                last_session_event(&scrollback),
                Some(SessionEvent::ContextTooLarge { .. })
            ),
            "context overflow must surface the actionable ContextTooLarge prompt"
        );
    }

    /// GitHub #233. Nested death chrome must name used/live token counts from
    /// the shell over-window line (47689/12800), not a generic too-large banner.
    #[test]
    fn apply_retry_state_context_length_death_chrome_names_used_and_live_counts() {
        use xai_grok_shell::extensions::notification::CONTEXT_LENGTH_ERROR_TYPE;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: CONTEXT_LENGTH_ERROR_TYPE.into(),
                message: "Context is over this session's sampling window (47689/12800 tokens). \
                          Not retrying the same oversized model request. Compact once or start a new session."
                    .into(),
            },
            &mut session,
            &mut scrollback, false);
        match last_session_event(&scrollback) {
            Some(SessionEvent::ContextTooLarge { used, live }) => {
                assert_eq!(used, Some(47_689), "death chrome must name used tokens");
                assert_eq!(live, Some(12_800), "death chrome must name the live sampling window");
                let msg = SessionEvent::ContextTooLarge { used, live }.message();
                assert!(
                    msg.contains("47689/12800"),
                    "Operator-visible chrome must paint used/live: {msg}"
                );
            }
            other => panic!("expected ContextTooLarge with used/live counts, got {other:?}"),
        }
    }

    /// A message worded like an overflow but without `error_type=context_length` must not take the ContextTooLarge path.
    /// The shell is what tags overflow.
    #[test]
    fn apply_retry_state_overflow_copy_without_type_is_not_context_too_large() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        apply_retry_state(
            &RetryState::Failed {
                error_type: "api".into(),
                message: "API error (status 500): the prompt is too long for this model's \
                          context window"
                    .into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            matches!(
                last_session_event(&scrollback),
                Some(SessionEvent::RequestFailed { .. })
            ),
            "without error_type=context_length this is a generic banner, not overflow UX"
        );
    }

    /// The compaction handler may already have shown its "too large to compact" message.
    /// The overflow path then does NOT stack a second `ContextTooLarge` prompt on top.
    #[test]
    fn apply_retry_state_context_length_does_not_duplicate_compaction_failed() {
        use xai_grok_shell::extensions::notification::CONTEXT_LENGTH_ERROR_TYPE;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        scrollback.push_block(RenderBlock::session_event(SessionEvent::CompactionFailed {
            error: "this conversation is too large to compact.".into(),
        }));
        apply_retry_state(
            &RetryState::Failed {
                error_type: CONTEXT_LENGTH_ERROR_TYPE.into(),
                message: "the prompt is too long for this model's context window".into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            matches!(
                last_session_event(&scrollback),
                Some(SessionEvent::CompactionFailed { .. })
            ),
            "must not push a duplicate prompt on top of CompactionFailed"
        );
    }

    #[test]
    fn apply_compaction_completed_defers_message_until_turn_end() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        session.set_compaction_activity(Some(TurnActivity::AutoCompacting));
        let update = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(858_000),
            tokens_after: 66_000,
            elapsed_ms: Some(500),
            summary_preview: None,
            saved_too_little: false,
        };
        assert!(apply_session_event(&update, &mut session, &mut scrollback, false));
        match last_session_event(&scrollback) {
            Some(SessionEvent::CompactionCompleted {
                tokens_before,
                tokens_after,
                ..
            }) => {
                assert_eq!(tokens_before, Some(858_000));
                assert_eq!(
                    tokens_after, 66_000,
                    "live compact completion must push the compact remainder, not wait for finish_turn"
                );
            }
            other => panic!("expected CompactionCompleted on auto compact completed, got {other:?}"),
        }
        let n = scrollback.len();
        session.note_context_used(43_000);
        assert_eq!(
            session.tracker.compact_occupancy_ceiling(),
            Some(43_000),
            "note_context_used occupancy ceiling still tracks confirmed occupancy"
        );

        session.finish_turn(&mut scrollback,
        );
        assert_eq!(
            scrollback.len(),
            n,
            "finish_turn must not push a second CompactionCompleted"
        );
        match last_session_event(&scrollback) {
            Some(SessionEvent::CompactionCompleted {
                tokens_before,
                tokens_after,
                ..
            }) => {
                assert_eq!(tokens_before, Some(858_000));
                assert_eq!(
                    tokens_after, 66_000,
                    "banner keeps trigger remainder, not a later occupancy note"
                );
            }
            other => panic!("expected CompactionCompleted, got {other:?}"),
        }
    }

    #[test]
    fn apply_compaction_completed_falls_back_to_estimate_without_confirmation() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        let update = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(90_000),
            tokens_after: 20_000,
            elapsed_ms: Some(500),
            summary_preview: None,
            saved_too_little: false,
        };
        assert!(apply_session_event(&update, &mut session, &mut scrollback, false));
        match last_session_event(&scrollback) {
            Some(SessionEvent::CompactionCompleted { tokens_after, .. }) => {
                assert_eq!(
                    tokens_after, 20_000,
                    "completed banner uses compact tokens_after immediately"
                );
            }
            other => panic!("expected CompactionCompleted, got {other:?}"),
        }
        let n = scrollback.len();
        session.finish_turn(&mut scrollback,
        );
        assert_eq!(scrollback.len(), n, "finish_turn must not duplicate the banner");
    }

    #[test]
    fn apply_compaction_completed_renders_immediately_during_replay() {
        let mut session = make_session(Some("s1"));
        session.loading_replay = true;
        let mut scrollback = ScrollbackState::new();
        let update = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(90_000),
            tokens_after: 20_000,
            elapsed_ms: Some(500),
            summary_preview: None,
            saved_too_little: false,
        };
        assert!(apply_session_event(&update, &mut session, &mut scrollback, false));
        match last_session_event(&scrollback) {
            Some(SessionEvent::CompactionCompleted { tokens_after, .. }) => {
                assert_eq!(
                    tokens_after, 20_000,
                    "replay renders the recorded count immediately"
                );
            }
            other => panic!("expected immediate CompactionCompleted on replay, got {other:?}"),
        }
    }

    #[test]
    fn deferred_compaction_flushes_confirmed_count_over_estimate_refresh() {
        let mut agent = make_agent(Some("s1"));
        agent
            .session
            .set_compaction_activity(Some(TurnActivity::AutoCompacting));

        let update = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(858_000),
            tokens_after: 66_000,
            elapsed_ms: Some(500),
            summary_preview: None,
            saved_too_little: false,
        };
        assert!(apply_session_event(
            &update,
            &mut agent.session,
            &mut agent.scrollback, false));

        match last_session_event(&agent.scrollback) {
            Some(SessionEvent::CompactionCompleted {
                tokens_before,
                tokens_after,
                ..
            }) => {
                assert_eq!(tokens_before, Some(858_000));
                assert_eq!(
                    tokens_after, 66_000,
                    "banner uses compact tokens_after, not a later occupancy confirm"
                );
            }
            other => panic!("expected CompactionCompleted on auto compact completed, got {other:?}"),
        }

        refresh_context_used(&mut agent, 66_000);
        confirm_context_used(&mut agent, 43_000);
        assert_eq!(
            agent.session.tracker.compact_occupancy_ceiling(),
            Some(43_000),
            "occupancy ceiling still takes the confirmed count"
        );

        let n = agent.scrollback.len();
        agent.session.finish_turn(&mut agent.scrollback,
        );
        assert_eq!(
            agent.scrollback.len(),
            n,
            "finish_turn must not push a second CompactionCompleted"
        );
        match last_session_event(&agent.scrollback) {
            Some(SessionEvent::CompactionCompleted {
                tokens_before,
                tokens_after,
                ..
            }) => {
                assert_eq!(tokens_before, Some(858_000));
                assert_eq!(tokens_after, 66_000);
            }
            other => panic!("expected CompactionCompleted, got {other:?}"),
        }
    }

    /// Occupancy chip must drop to compact `tokens_after`. A later ACP
    /// `totalTokens` that still carries the pre-compact estimate (474K while
    /// compact reported 509.4k → 422.1k) must not raise the chip again.
    #[test]
    fn compact_completed_chip_ignores_stale_pre_compact_total_tokens() {
        let mut app = make_app_with_agent("sess-compact");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.models.override_context_window(500_000);
            agent.apply_context_used(474_000, 500_000);
            agent.session_sampling_window = Some(500_000);
        }

        let _ = handle(
            make_ext_session_notification(
                "sess-compact",
                XaiSessionUpdate::AutoCompactCompleted {
                    tokens_before: Some(509_400),
                    tokens_after: 422_100,
                    elapsed_ms: Some(133_000),
                    summary_preview: None,
                    saved_too_little: false,
                },
            ),
            &mut app,
        );

        assert_eq!(
            app.agents[&AgentId(0)]
                .context_state
                .as_ref()
                .map(|c| c.used),
            Some(422_100),
            "AutoCompactCompleted must drop the occupancy chip to tokens_after"
        );

        let _ = handle(
            make_token_notification_with_event("sess-compact", 474_000, "sess-compact-99"),
            &mut app,
        );

        assert_eq!(
            app.agents[&AgentId(0)]
                .context_state
                .as_ref()
                .map(|c| c.used),
            Some(422_100),
            "stale pre-compact totalTokens 474k must not raise the chip after compact to 422.1k"
        );

        match last_session_event(&app.agents[&AgentId(0)].scrollback) {
            Some(SessionEvent::CompactionCompleted { tokens_after, .. }) => {
                assert_eq!(
                    tokens_after, 422_100,
                    "transcript must keep compact tokens_after, not the stale 474k estimate"
                );
            }
            other => panic!("expected CompactionCompleted on auto compact completed, got {other:?}"),
        }
        let n = app.agents[&AgentId(0)].scrollback.len();
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.finish_turn(&mut agent.scrollback);
        }
        assert_eq!(
            app.agents[&AgentId(0)].scrollback.len(),
            n,
            "finish_turn must not push a second CompactionCompleted"
        );
    }

    /// Named contract: AUTO compact must not re-enqueue the occupancy
    /// operator prompt, or any operator prompt. Compact-held occupancy
    /// is for re-auth resubmit, not a second waiting `/implement`.
    #[test]
    fn auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt() {
        use crate::scrollback::block::RenderBlock;

        crate::appearance::cache::set_auto_run_implement(true);
        crate::appearance::cache::set_economic_mode(false);

        let occupancy =
            "/implement --effort 3 occupancy leftover that compact must not re-queue";
        let mut app = make_app_with_agent("sess-compact-no-requeue");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("occ-1".into());
            agent.session.in_flight_prompt = None;
            agent.session.pending_prompts.clear();
            agent.session.compact_held_prompt = Some(InFlightPrompt {
                text: occupancy.into(),
                images: Vec::new(),
                scrollback_entry: EntryId::new(1),
                combined_scrollback_entries: Vec::new(),
                chip_elements: Vec::new(),
            });
            agent.session.prompt_history = vec![occupancy.into()];
            agent
                .scrollback
                .push_block(RenderBlock::user_prompt(occupancy));
            agent.scrollback.push_block(RenderBlock::agent_message(
                "## Next implement prompt\n\
                 /implement leftover from assistant residual after compact\n\
                 1) this is not a new operator turn",
            ));
        }

        let _ = handle(
            make_ext_session_notification(
                "sess-compact-no-requeue",
                XaiSessionUpdate::AutoCompactCompleted {
                    tokens_before: Some(509_400),
                    tokens_after: 422_100,
                    elapsed_ms: Some(133_000),
                    summary_preview: None,
                    saved_too_little: false,
                },
            ),
            &mut app,
        );

        let agent = &app.agents[&AgentId(0)];
        let queue: Vec<&str> = agent
            .session
            .pending_prompts
            .iter()
            .map(|p| p.text.as_str())
            .collect();
        assert!(
            queue.is_empty(),
            "AUTO compact must not enqueue occupancy or any operator prompt; queue={queue:?}"
        );
        assert!(
            agent.session.compact_held_prompt.is_none(),
            "successful AUTO compact must drop the hold, not queue it"
        );
        assert!(
            !agent.has_held_user_queue(),
            "occupancy must not become held queue after compact"
        );
    }

    /// Token refreshes must not copy the model-card catalog into
    /// `session_sampling_window`. After that poison the chip treats windows
    /// as equal and paints unlabeled `201K / 500K`.
    #[test]
    fn refresh_context_used_does_not_copy_catalog_into_session_sampling() {
        let mut agent = make_agent(Some("s1"));
        agent.session.models.override_context_window(500_000);
        assert!(
            agent.session_sampling_window.is_none(),
            "fixture starts with no GetSessionInfo window"
        );

        refresh_context_used(&mut agent, 201_000);
        refresh_context_used(&mut agent, 201_000);

        let window = agent.session_sampling_window;
        assert!(
            window.is_none() || window.filter(|&w| w != 500_000).is_some(),
            "two catalog-only token refreshes must leave session_sampling_window \
             empty or a real session window, not catalog 500k, got {window:?}"
        );
        assert_ne!(
            window,
            Some(500_000),
            "must not copy catalog 500k into session_sampling_window"
        );

        let nested_sampling = crate::views::context_bar::footer_sampling_window(
            window,
            Some(500_000),
            true,
        );
        let nested_text = crate::views::context_bar::context_chip_token_text(
            201_000,
            nested_sampling,
            Some(500_000),
        )
        .expect("token data");
        assert!(
            !nested_text.starts_with("201K / 500K"),
            "nested chrome must not paint unlabeled catalog 500K as the AUTO gate after two refreshes: {nested_text}"
        );
        let l1_sampling = crate::views::context_bar::footer_sampling_window(
            window,
            Some(500_000),
            false,
        );
        assert_eq!(
            l1_sampling,
            Some(500_000),
            "L1 fallback uses catalog 500k when session sampling is empty"
        );
    }

    #[test]
    fn compaction_lifecycle_refreshes_context_bar_from_trigger_counts() {
        // Started refreshes with the count the trigger fired on; the banner percentage derives from it
        // Completed refreshes with the post-compact count
        // Failed/Cancelled carry no count; the next meta.totalTokens restamps
        let started = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 460_231,
            context_window: 500_000,
            percentage: 92,
            threshold_percent: None,
            threshold_tokens: None,
            reason: "threshold".into(),
        };
        assert_eq!(compaction_context_refresh(&started), Some(460_231));
        let completed = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(460_231),
            tokens_after: 21_502,
            elapsed_ms: Some(500),
            summary_preview: None,
            saved_too_little: false,
        };
        assert_eq!(compaction_context_refresh(&completed), Some(21_502));
        let failed = XaiSessionUpdate::AutoCompactFailed { error: "e".into() };
        assert_eq!(compaction_context_refresh(&failed), None);
        let cancelled = XaiSessionUpdate::AutoCompactCancelled {
            reason: xai_grok_shell::extensions::notification::AutoCompactCancelReason::UserCancelled,
        };
        assert_eq!(compaction_context_refresh(&cancelled), None);
    }

    #[test]
    fn apply_unhandled_event_returns_false() {
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();
        let update = XaiSessionUpdate::MemoryFlushStarted;
        assert!(!apply_session_event(&update, &mut session, &mut scrollback, false));
    }

    // ── handle_child_session_notification ──────────────────────────────

    /// A hook's note for a child (a PreCompact hook's message, for one) lands in the child's view
    #[test]
    fn child_hook_note_shows_in_child_view() {
        use crate::scrollback::block::RenderBlock;
        use crate::scrollback::blocks::SessionEvent;
        use xai_grok_shell::extensions::notification::HookAnnotationKind;

        for (kind, expected) in [
            (HookAnnotationKind::Note, "note"),
            (HookAnnotationKind::ToolOutcome, "outcome"),
        ] {
            let mut agent = make_agent(Some("root-sess"));
            let child_sid = "child-sess-1";
            agent
                .insert_test_child(child_sid.into(), Box::new(make_agent(Some(child_sid))));
            let root_len = agent.scrollback.len();

            let update = XaiSessionUpdate::HookAnnotation {
                message: "Saved 3 working notes to memory".into(),
                kind,
            };
            assert!(handle_child_session_notification(update, child_sid, &mut agent, false, None));

            assert_eq!(agent.scrollback.len(), root_len, "the root transcript is untouched");
            let child_view = agent.subagent_views.get_mut(child_sid).unwrap();
            let entry = child_view.scrollback.entries_mut().last().expect("note pushed");
            match (&entry.block, expected) {
                (RenderBlock::SessionEvent(b), "note") => {
                    assert!(matches!(&b.event, SessionEvent::HookAnnotation { message } if message == "Saved 3 working notes to memory"));
                }
                (RenderBlock::SessionEvent(b), _) => {
                    assert!(matches!(&b.event, SessionEvent::HookOutcome { message } if message == "Saved 3 working notes to memory"));
                }
                (other, _) => panic!("expected a session event block, got {other:?}"),
            }
        }
    }

    /// The from-disk child replay renders through `apply_child_view_session_event`, so a rebuilt
    /// child transcript keeps the note the live one showed
    #[test]
    fn child_hook_note_kept_on_replay() {
        use crate::scrollback::block::RenderBlock;
        use crate::scrollback::blocks::SessionEvent;
        use xai_grok_shell::extensions::notification::HookAnnotationKind;

        let mut child_view = make_agent(Some("child-sess-1"));
        child_view.session.loading_replay = true;
        let update = XaiSessionUpdate::HookAnnotation {
            message: "Saved 3 working notes to memory".into(),
            kind: HookAnnotationKind::Note,
        };

        assert!(apply_child_view_session_event(&mut child_view, &update, false));

        let entry = child_view.scrollback.entries_mut().last().expect("note pushed");
        match &entry.block {
            RenderBlock::SessionEvent(b) => {
                assert!(matches!(&b.event, SessionEvent::HookAnnotation { message } if message == "Saved 3 working notes to memory"));
            }
            other => panic!("expected a session event block, got {other:?}"),
        }
    }

    #[test]
    fn child_hook_note_without_child_view_is_ignored() {
        let mut agent = make_agent(Some("root-sess"));
        let update = XaiSessionUpdate::HookAnnotation {
            message: "Saved 3 working notes to memory".into(),
            kind: xai_grok_shell::extensions::notification::HookAnnotationKind::Note,
        };
        assert!(!handle_child_session_notification(update, "child-gone", &mut agent, false, None));
        assert_eq!(agent.scrollback.len(), 0);
    }

    #[test]
    fn child_compact_completed_updates_subagent_info() {
        let mut agent = make_agent(Some("root-sess"));
        let child_sid = "child-sess-1";
        agent
            .subagent_sessions
            .insert(child_sid.into(), make_subagent_info(child_sid));
        let child_view = make_agent(Some(child_sid));
        agent
            .insert_test_child(child_sid.into(), Box::new(child_view));

        let update = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(90000),
            tokens_after: 25000,
            elapsed_ms: Some(300),
            summary_preview: None,
            saved_too_little: false,
        };
        let changed = handle_child_session_notification(update, child_sid, &mut agent, false, None);
        assert!(changed);

        let info = agent.subagent_sessions.get(child_sid).unwrap();
        assert_eq!(info.attempt.tokens_used, Some(25000));
        // 25000 tokens of the default 131072 window rounds to 19 percent
        assert_eq!(info.attempt.context_usage_pct, Some(19));

        // The child view's context_state.used (context-bar numerator) must also be reset; see handle_child_session_notification
        let child_view = agent.subagent_views.get(child_sid).unwrap();
        assert_eq!(
            child_view.context_state.as_ref().map(|c| c.used),
            Some(25000)
        );
    }

    /// Surmount / grok-oss fork: after `SubagentFinished`, `AutoCompactStarted`
    /// on that child must not set AutoCompacting / live compact activity.
    #[test]
    fn auto_compact_started_after_subagent_finished_does_not_set_live_compact_activity() {
        use crate::acp::tracker::TurnActivity;
        let mut agent = make_agent(Some("root-sess"));
        let child_sid = "child-finished-compact";
        let mut info = make_subagent_info(child_sid);
        info.finished = true;
        info.status = Some(std::sync::Arc::from("completed"));
        info.attempt.duration_ms = Some(3_274_000);
        agent.subagent_sessions.insert(child_sid.into(), info);
        let mut child_view = make_agent(Some(child_sid));
        child_view.session.state = crate::app::agent::AgentState::Idle;
        agent
            .subagent_views
            .insert(child_sid.into(), Box::new(child_view));

        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 203_300,
            context_window: 200_000,
            percentage: 100,
            threshold_percent: Some(95),
            threshold_tokens: None,
            reason: "auto-compact at 95%".into(),
        };
        let changed = handle_child_session_notification(update, child_sid, &mut agent, false, None);
        assert!(
            !changed,
            "finished nested session must not apply a new AutoCompactStarted"
        );
        let child_view = agent.subagent_views.get(child_sid).unwrap();
        assert_ne!(
            child_view.session.tracker.activity(),
            Some(TurnActivity::AutoCompacting),
            "AutoCompactStarted after SubagentFinished must not set live compact activity"
        );
        assert!(
            !child_view.session.state.is_busy(),
            "finished nested child must not go busy for a late compact"
        );
    }

    /// Nested compact chrome must not steal the parent TUI. AutoCompactStarted
    /// on a live L2 child dismisses the fullscreen overlay so the parent still
    /// scrolls.
    #[test]
    fn nested_compact_chrome_does_not_steal_parent_fullscreen_overlay() {
        use crate::acp::tracker::TurnActivity;
        let mut agent = make_agent(Some("root-sess"));
        let child_sid = "child-compact-no-steal";
        agent
            .subagent_sessions
            .insert(child_sid.into(), make_subagent_info(child_sid));
        let mut child_view = make_agent(Some(child_sid));
        child_view.session.state = crate::app::agent::AgentState::TurnRunning;
        agent
            .subagent_views
            .insert(child_sid.into(), Box::new(child_view));
        agent.active_subagent = Some(child_sid.into());

        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 200_000,
            context_window: 200_000,
            percentage: 100,
            threshold_percent: Some(95),
            threshold_tokens: None,
            reason: "auto-compact at 95%".into(),
        };
        let changed = handle_child_session_notification(update, child_sid, &mut agent, false, None);
        assert!(changed);
        assert!(
            agent.active_subagent.is_none(),
            "compact chrome must not keep the fullscreen overlay steal"
        );
        assert!(
            agent.visible_nested_overlay_sid().is_none(),
            "parent TUI must remain the visible surface while the child is compacting"
        );
        let child_view = agent.subagent_views.get(child_sid).unwrap();
        assert_eq!(
            child_view.session.tracker.activity(),
            Some(TurnActivity::AutoCompacting)
        );
    }

    #[test]
    fn child_compact_started_refreshes_context_used() {
        // Started carries the count the trigger fired on; the child view must refresh like the root path so the subagent bar matches the banner
        let mut agent = make_agent(Some("root-sess"));
        let child_sid = "child-sess-3";
        agent
            .subagent_sessions
            .insert(child_sid.into(), make_subagent_info(child_sid));
        let mut child_view = make_agent(Some(child_sid));
        child_view.context_state = Some(xai_grok_shell::session::ContextInfo::from_notification(
            90_000, 131_072,
        ));
        agent
            .insert_test_child(child_sid.into(), Box::new(child_view));

        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 95_000,
            context_window: 131_072,
            percentage: 72,
            threshold_percent: None,
            threshold_tokens: None,
            reason: "threshold".into(),
        };
        let _ = handle_child_session_notification(update, child_sid, &mut agent, false, None);

        let child_view = agent.subagent_views.get(child_sid).unwrap();
        assert_eq!(
            child_view.context_state.as_ref().map(|c| c.used),
            Some(95_000)
        );
    }

    #[test]
    fn child_notification_without_view_returns_false() {
        let mut agent = make_agent(Some("root-sess"));
        // No child view is registered
        let update = XaiSessionUpdate::AutoCompactStarted {
            tokens_used: 90000,
            context_window: 131072,
            percentage: 85,
            threshold_percent: None,
            threshold_tokens: None,
            reason: "threshold".into(),
        };
        let changed = handle_child_session_notification(update, "unknown-child", &mut agent, false, None);
        assert!(!changed);
    }

    #[test]
    fn child_compact_completed_without_view_returns_false() {
        let mut agent = make_agent(Some("root-sess"));
        let child_sid = "child-sess-2";
        // SubagentInfo exists but no child view (race between notification and spawn).
        agent
            .subagent_sessions
            .insert(child_sid.into(), make_subagent_info(child_sid));

        let update = XaiSessionUpdate::AutoCompactCompleted {
            tokens_before: Some(90000),
            tokens_after: 25000,
            elapsed_ms: Some(300),
            summary_preview: None,
            saved_too_little: false,
        };
        let changed = handle_child_session_notification(update, child_sid, &mut agent, false, None);
        // No child_view means nothing visible changed, so it must not trigger a redraw
        assert!(!changed);
        // SubagentInfo is still updated for data correctness even though nothing redraws
        let info = agent.subagent_sessions.get(child_sid).unwrap();
        assert_eq!(info.attempt.tokens_used, Some(25000));
        assert_eq!(info.attempt.context_usage_pct, Some(19));
    }

    /// Nested child 401 (Operator paste) must retry with recoveredBearer immediately.
    /// Do not wait for /login or sit on Waiting for the model with no POST.
    #[test]
    fn child_nested_bearer_no_auth_context_401_retries_with_recovered_bearer() {
        let mut agent = make_agent(Some("root-sess"));
        agent.parent_sampler_jwt = Some("parent-sampler-current-api-key".into());
        let child_sid = "cs-nested-401";
        let mut info = make_subagent_info(child_sid);
        info.attempt.depth = Some(1);
        info.prompt = Some("implement the plan chrome".into());
        agent.subagent_sessions.insert(child_sid.into(), info);
        let update = XaiSessionUpdate::RetryState(RetryState::Failed {
            error_type: "auth".into(),
            message: "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)".into(),
        });
        let _ = handle_child_session_notification(update, child_sid, &mut agent, false, None);
        assert!(
            agent.pending_effects.iter().any(|e| matches!(
                e,
                crate::app::actions::Effect::UnstickResendPrompt {
                    session_id,
                    recovered_bearer: true,
                    recovered_bearer_jwt: Some(jwt),
                    ..
                } if session_id.0.as_ref() == child_sid
                    && jwt == "parent-sampler-current-api-key"
            )),
            "nested 401 must start a nested POST with recoveredBearer, got {:?}",
            agent.pending_effects
        );
    }

    const PR219_NESTED_401: &str = "Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)";

    fn painted_chrome(sb: &ScrollbackState) -> String {
        let mut out = String::new();
        for i in 0..sb.len() {
            match sb.get(i).map(|e| &e.block) {
                Some(RenderBlock::SessionEvent(ev)) => {
                    out.push_str(&format!("{:?}", ev.event));
                }
                Some(RenderBlock::System(sys)) => out.push_str(&sys.text),
                Some(other) => out.push_str(&format!("{other:?}")),
                None => {}
            }
            out.push('\n');
        }
        out
    }

    fn assert_no_forbidden_nested_401_chrome(painted: &str) {
        assert!(
            !painted.contains("Authentication temporarily unavailable"),
            "Operator screenshot 2026-10-19: orange Authentication temporarily unavailable must not paint while the parent still talks, got {painted}"
        );
        assert!(
            !painted.contains("Try sending again in a moment"),
            "AuthTransient action copy must not replace nested resume, got {painted}"
        );
        assert!(
            !painted.contains("Logging in..."),
            "Operator screenshot 2026-10-19: Logging in... must not paint on the nested view while the parent still talks, got {painted}"
        );
        assert!(
            !painted.contains("ReAuthRequired"),
            "nested bearer + no auth context must not tell the Operator to /login while the parent still talks, got {painted}"
        );
    }

    /// Operator screenshot 2026-10-19: nested "Resolve PR 219 merge conflicts"
    /// sat Waiting for the model 8m 3s / 3m 18s while the parent still talks.
    /// Live grok-oss 1.0.45 painted orange Authentication temporarily unavailable
    /// and Logging in... The passing child retry test seeded prompt + JWT and
    /// skipped handle() / child_view / empty prompt. First 401 must queue
    /// recoveredBearer from the description when prompt is still None.
    #[test]
    fn handle_nested_pr219_bearer_no_auth_context_401_does_not_paint_orange_or_login() {
        use crate::acp::tracker::TurnActivity;
        use crate::app::app_view::AuthState;
        use crate::app::error_display::{format_retry_activity_label, RetryLabelStyle};

        let mut app = make_app_with_agent("root-sess");
        let child_sid = "cs-pr219";
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.parent_sampler_jwt = None;
            let mut info = make_subagent_info(child_sid);
            info.attempt.depth = Some(1);
            info.description = std::sync::Arc::from("Resolve PR 219 merge conflicts");
            info.prompt = None;
            agent.subagent_sessions.insert(child_sid.into(), info);
            let mut child = make_agent(Some(child_sid));
            child.session.state = AgentState::TurnRunning;
            agent.insert_test_child(child_sid.into(), Box::new(child));
        }

        let _ = handle(
            make_ext_session_notification(
                child_sid,
                XaiSessionUpdate::RetryState(RetryState::Retrying {
                    attempt: 1,
                    max_retries: 3,
                    reason: "Authentication is temporarily unavailable (often a network blip right after wake). Your session is still signed in and will recover automatically".into(),
                    error_type: Some("auth_transient".into()),
                }),
            ),
            &mut app,
        );
        {
            let agent = app.agents.get(&AgentId(0)).unwrap();
            let child = test_subagent(agent, child_sid);
            if let Some(TurnActivity::Retrying {
                attempt,
                max_retries,
                reason,
                error_type,
            }) = child.session.tracker.activity()
            {
                let label = format_retry_activity_label(
                    attempt,
                    max_retries,
                    &reason,
                    error_type.as_deref(),
                    RetryLabelStyle::Compact,
                );
                assert!(
                    !label.contains("Authentication temporarily unavailable"),
                    "nested Retrying must not paint the orange AuthTransient title while the parent talks, got {label}"
                );
            }
        }

        let _ = handle(
            make_ext_session_notification(
                child_sid,
                XaiSessionUpdate::RetryState(RetryState::Failed {
                    error_type: "auth_transient".into(),
                    message: PR219_NESTED_401.into(),
                }),
            ),
            &mut app,
        );

        assert!(
            !matches!(app.auth_state, AuthState::Authenticating { .. }),
            "nested 401 must not start login chrome while the parent still talks"
        );
        assert!(
            app.pending_effects.iter().any(|e| matches!(
                e,
                crate::app::actions::Effect::UnstickResendPrompt {
                    session_id,
                    recovered_bearer: true,
                    text,
                    ..
                } if session_id.0.as_ref() == child_sid
                    && text == "Resolve PR 219 merge conflicts"
            )),
            "first nested 401 must queue UnstickResendPrompt recoveredBearer from the spawn description when prompt is still None, got {:?}",
            app.pending_effects
        );
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.session.state.is_turn_running(),
            "parent must keep talking"
        );
        assert_no_forbidden_nested_401_chrome(&painted_chrome(&agent.scrollback));
        let child = test_subagent(agent, child_sid);
        assert_no_forbidden_nested_401_chrome(&painted_chrome(&child.scrollback));
    }

    /// Live nested RetryState is addressed to the child session id. Overlay
    /// hydrate can lag `subagent_sessions`. Dropping that notification left
    /// the nested row on Waiting for the model with no recoveredBearer POST.
    #[test]
    fn handle_nested_pr219_401_without_child_view_still_queues_recovered_bearer() {
        let mut app = make_app_with_agent("root-sess");
        let child_sid = "cs-pr219-noview";
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.parent_sampler_jwt = None;
            let mut info = make_subagent_info(child_sid);
            info.attempt.depth = Some(1);
            info.description = std::sync::Arc::from("Resolve PR 219 merge conflicts");
            info.prompt = None;
            agent.subagent_sessions.insert(child_sid.into(), info);
        }

        let _ = handle(
            make_ext_session_notification(
                child_sid,
                XaiSessionUpdate::RetryState(RetryState::Failed {
                    error_type: "auth".into(),
                    message: PR219_NESTED_401.into(),
                }),
            ),
            &mut app,
        );

        assert!(
            app.pending_effects.iter().any(|e| matches!(
                e,
                crate::app::actions::Effect::UnstickResendPrompt {
                    session_id,
                    recovered_bearer: true,
                    ..
                } if session_id.0.as_ref() == child_sid
            )),
            "child RetryState must not drop when only subagent_sessions has the row, got {:?}",
            app.pending_effects
        );
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_no_forbidden_nested_401_chrome(&painted_chrome(&agent.scrollback));
    }

    const NESTED_HTTP_500: &str = "API error (status 500 Internal Server Error): error: Internal error during token generation";

    fn send_nested_edit_tool_call(
        app: &mut crate::app::app_view::AppView,
        child_sid: &str,
        status: agent_client_protocol::v1::schema::ToolCallStatus,
    ) {
        use agent_client_protocol::v1::schema as acp;
        let (tx, _rx) = tokio::sync::oneshot::channel();
        handle(
            xai_acp_lib::AcpClientMessage::SessionNotification(xai_acp_lib::AcpArgs {
                request: xai_grok_test_support::acp_fixtures::session_notification(
                    child_sid,
                    acp::SessionUpdate::ToolCall(
                        acp::ToolCall::new(
                            xai_grok_test_support::acp_fixtures::tool_call_id("tc-edit"),
                            "Edit dest.rs".to_owned(),
                        )
                        .kind(acp::ToolKind::Edit)
                        .status(status),
                    ),
                ),
                response_tx: tx,
            }),
            app,
        );
    }

    /// Nested specialist HTTP 500 mid-edit must retry up to 3 times.
    /// After StreamResumed the nested Edit finishes. Overlay must not stay stopped.
    /// The pager cannot observe the dest file write.
    #[test]
    fn nested_specialist_http_500_mid_edit_retries_and_the_nested_edit_continues() {
        use agent_client_protocol::v1::schema as acp;
        use crate::acp::tracker::TurnActivity;
        use crate::scrollback::block::RenderBlock;

        let mut app = make_app_with_agent("root-sess");
        let child_sid = "cs-nested-500";
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.state = AgentState::TurnRunning;
            let mut info = make_subagent_info(child_sid);
            info.attempt.depth = Some(1);
            info.prompt = Some("implement the nested edit".into());
            agent.subagent_sessions.insert(child_sid.into(), info);
            let mut child = make_agent(Some(child_sid));
            child.session.state = AgentState::TurnRunning;
            child.session.current_prompt_id = Some("p-nested-500".into());
            agent.insert_test_child(child_sid.into(), Box::new(child));
        }

        send_nested_edit_tool_call(&mut app, child_sid, acp::ToolCallStatus::InProgress);
        {
            let agent = app.agents.get(&AgentId(0)).unwrap();
            let child = test_subagent(agent, child_sid);
            assert!(
                child.session.tracker.tool_title("tc-edit").is_some(),
                "nested overlay must be mid-edit before the HTTP 500"
            );
        }

        // Production nested overlay HTTP 500 mid-edit: Exhausted then Failed.
        // Injecting RetryState::Retrying first is not TDD red.
        let _ = handle(
            make_ext_session_notification(
                child_sid,
                XaiSessionUpdate::RetryState(RetryState::Exhausted {
                    attempts: 3,
                    reason: NESTED_HTTP_500.into(),
                    is_rate_limited: false,
                }),
            ),
            &mut app,
        );
        let _ = handle(
            make_ext_session_notification(
                child_sid,
                XaiSessionUpdate::RetryState(RetryState::Failed {
                    error_type: "api".into(),
                    message: NESTED_HTTP_500.into(),
                }),
            ),
            &mut app,
        );
        {
            let agent = app.agents.get(&AgentId(0)).unwrap();
            let child = test_subagent(agent, child_sid);
            match child.session.tracker.activity() {
                Some(TurnActivity::Retrying { reason, max_retries, .. }) => {
                    assert!(
                        reason.contains("500"),
                        "nested overlay HTTP 500 Exhausted then Failed must stay Retrying, got {reason}"
                    );
                    assert_eq!(max_retries, 3);
                }
                other => panic!(
                    "nested overlay HTTP 500 Exhausted then Failed must emit RetryState::Retrying, not a failed stop, got {other:?}"
                ),
            }
            let painted = painted_chrome(&child.scrollback);
            assert!(
                !painted.contains("RequestFailed") && !painted.contains("Request failed"),
                "nested overlay HTTP 500 must not write a failed-request row, got {painted}"
            );
        }

        for attempt in 1..=3 {
            let _ = handle(
                make_ext_session_notification(
                    child_sid,
                    XaiSessionUpdate::RetryState(RetryState::Retrying {
                        attempt,
                        max_retries: 3,
                        reason: NESTED_HTTP_500.into(),
                        error_type: Some("api".into()),
                    }),
                ),
                &mut app,
            );
            let agent = app.agents.get(&AgentId(0)).unwrap();
            let child = test_subagent(agent, child_sid);
            match child.session.tracker.activity() {
                Some(TurnActivity::Retrying {
                    attempt: got_attempt,
                    max_retries,
                    reason,
                    ..
                }) => {
                    assert_eq!(
                        got_attempt, attempt,
                        "nested overlay HTTP 500 must stay Retrying through attempt {attempt}"
                    );
                    assert_eq!(max_retries, 3);
                    assert!(
                        reason.contains("500"),
                        "Retrying reason must name HTTP 500, got {reason}"
                    );
                }
                other => panic!(
                    "nested overlay HTTP 500 must emit RetryState::Retrying attempt {attempt}, got {other:?}"
                ),
            }
        }

        let _ = handle(
            make_ext_session_notification(
                child_sid,
                XaiSessionUpdate::RetryState(RetryState::StreamResumed),
            ),
            &mut app,
        );
        {
            let agent = app.agents.get(&AgentId(0)).unwrap();
            let child = test_subagent(agent, child_sid);
            match child.session.tracker.activity() {
                Some(TurnActivity::Retrying { reason, .. }) => {
                    assert!(
                        reason.contains("waiting for first token"),
                        "StreamResumed must keep Retrying chrome until the nested Edit continues, got {reason}"
                    );
                }
                other => panic!(
                    "RetryState::StreamResumed must keep Retrying chrome, got {other:?}"
                ),
            }
        }

        send_nested_edit_tool_call(&mut app, child_sid, acp::ToolCallStatus::Completed);
        {
            let agent = app.agents.get(&AgentId(0)).unwrap();
            let child = test_subagent(agent, child_sid);
            assert!(
                child.session.tracker.tool_title("tc-edit").is_none(),
                "ToolCallStatus::Completed on handle_update must finish the nested Edit"
            );
            assert!(
                (0..child.scrollback.len()).any(|i| {
                    child.scrollback.get(i).is_some_and(|e| {
                        !e.is_running && matches!(e.block, RenderBlock::ToolCall(_))
                    })
                }),
                "completed nested Edit must not stay running"
            );
            assert!(
                !matches!(
                    child.resolve_turn_activity(),
                    Some(TurnActivity::ToolRunning { .. })
                ),
                "handle_update Completed must clear overlay Running, got {:?}",
                child.resolve_turn_activity()
            );
        }

        let _ = handle(
            make_ext_session_notification(
                child_sid,
                XaiSessionUpdate::TurnCompleted {
                    prompt_id: "p-nested-500".into(),
                    stop_reason: "end_turn".into(),
                    agent_result: Some("ok".into()),
                    error_kind: None,
                    usage: None,
                    elapsed_ms: Some(10),
                },
            ),
            &mut app,
        );
        let agent = app.agents.get(&AgentId(0)).unwrap();
        let child = test_subagent(agent, child_sid);
        assert!(
            child.session.state.is_idle(),
            "nested TurnCompleted must finish the nested specialist, got {:?}",
            child.session.state
        );
        let painted = painted_chrome(&child.scrollback);
        assert!(
            !painted.contains("RequestFailed") && !painted.contains("Request failed"),
            "nested overlay HTTP 500 must not stay stopped on a failed-request row, got {painted}"
        );
    }

    #[test]
    fn child_unknown_event_returns_false() {
        let mut agent = make_agent(Some("root-sess"));
        let update = XaiSessionUpdate::MemoryFlushStarted;
        let changed = handle_child_session_notification(update, "child-1", &mut agent, false, None);
        assert!(!changed);
    }

    #[test]
    fn tool_call_delta_chunk_sets_writing_activity() {
        let mut app = make_app_with_agent("sess-1");
        app.agents.get_mut(&AgentId(0)).unwrap().session.state = AgentState::TurnRunning;

        let changed = handle(
            make_ext_session_notification(
                "sess-1",
                XaiSessionUpdate::ToolCallDeltaChunk {
                    tool_call_id: Some("call_1".into()),
                    tool_index: 0,
                    name: Some("spawn_subagent".into()),
                    arguments_delta: None,
                },
            ),
            &mut app,
        );
        assert!(changed, "first delta must request a redraw");
        let agent = app.agents.get(&AgentId(0)).unwrap();
        let Some(TurnActivity::WritingToolCall(writing)) = agent.session.tracker.activity() else {
            panic!("expected WritingToolCall activity");
        };
        assert_eq!(writing.label(), "Writing subagent prompt…");
    }

    /// A delta-first turn still counts as first activity: the rewind stash drops and the TTFA timestamp is stamped.
    #[test]
    fn tool_call_delta_chunk_clears_in_flight_prompt() {
        let mut app = make_app_with_agent("sess-1");
        let started = Instant::now();
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.turn_started_at = Some(started);
            agent.session.in_flight_prompt = Some(InFlightPrompt {
                text: "hi".into(),
                images: Vec::new(),
                scrollback_entry: EntryId::new(1),
                combined_scrollback_entries: Vec::new(),
                chip_elements: Vec::new(),
            });
        }

        let _ = handle(
            make_ext_session_notification(
                "sess-1",
                XaiSessionUpdate::ToolCallDeltaChunk {
                    tool_call_id: Some("call_1".into()),
                    tool_index: 0,
                    name: Some("write".into()),
                    arguments_delta: None,
                },
            ),
            &mut app,
        );
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.session.in_flight_prompt.is_none(),
            "first activity on the delta rail must drop the rewind stash"
        );
        assert_eq!(
            agent.first_activity_logged_for,
            Some(started),
            "TTFA must be stamped for a delta-first turn"
        );
    }

    /// Hook / image-intake diagnostics must not consume the Ctrl+C rewind stash.
    #[test]
    fn hook_and_image_intake_notifications_keep_in_flight_prompt() {
        let updates = [
            XaiSessionUpdate::HookExecution {
                event_name: "user_prompt_submit".into(),
                tool_name: None,
                prompt_id: Some("p1".into()),
                runs: vec![],
            },
            XaiSessionUpdate::ImageCompressed {
                images: vec![],
                message: "resized".into(),
            },
            XaiSessionUpdate::ImageDropped { notes: vec![] },
        ];
        for update in updates {
            let label = format!("{update:?}");
            let mut app = make_app_with_agent("sess-1");
            {
                let agent = app.agents.get_mut(&AgentId(0)).unwrap();
                agent.session.state = AgentState::TurnRunning;
                agent.turn_started_at = Some(Instant::now());
                agent.session.in_flight_prompt = Some(InFlightPrompt {
                    text: "hi".into(),
                    images: Vec::new(),
                    scrollback_entry: EntryId::new(1),
                    combined_scrollback_entries: Vec::new(),
                    chip_elements: Vec::new(),
                });
            }

            let _ = handle(make_ext_session_notification("sess-1", update), &mut app);

            let agent = app.agents.get(&AgentId(0)).unwrap();
            assert!(
                agent.session.in_flight_prompt.is_some(),
                "intake diagnostic must not eat the rewind stash: {label}"
            );
        }
    }

    /// Deltas carry no prompt id, so while a wake turn is in flight the chunk is dropped whole.
    /// That means no tracker write, no rewind-stash consumption, no TTFA stamp.
    #[test]
    fn wake_gated_delta_chunk_is_fully_inert() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.turn_started_at = Some(Instant::now());
            agent.session.in_flight_prompt = Some(InFlightPrompt {
                text: "hi".into(),
                images: Vec::new(),
                scrollback_entry: EntryId::new(1),
                combined_scrollback_entries: Vec::new(),
                chip_elements: Vec::new(),
            });
            agent
                .session
                .tracker
                .set_retry_activity(Some(crate::acp::tracker::TurnActivity::Retrying {
                    attempt: 1,
                    max_retries: 3,
                    reason: "overloaded".into(),
                    error_type: None,
                }));
            agent.running_wake_turn = Some(crate::app::agent_view::RunningWakeTurn {
                prompt_id: "task-completed-1".into(),
                cancel_sent: false,
            });
        }

        let changed = handle(
            make_ext_session_notification(
                "sess-1",
                XaiSessionUpdate::ToolCallDeltaChunk {
                    tool_call_id: Some("call_1".into()),
                    tool_index: 0,
                    name: Some("write".into()),
                    arguments_delta: None,
                },
            ),
            &mut app,
        );
        assert!(!changed);
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert!(
            agent.session.in_flight_prompt.is_some(),
            "a dropped delta must not eat the rewind stash"
        );
        assert_eq!(agent.first_activity_logged_for, None);
        assert!(
            matches!(
                agent.session.tracker.activity(),
                Some(TurnActivity::Retrying { .. })
            ),
            "wake-attributable delta must not clear the local turn's retry override"
        );
    }

    /// Defense-in-depth: the shell never emits replay-marked deltas.
    #[test]
    fn tool_call_delta_chunk_ignored_during_replay() {
        let mut app = make_app_with_agent("sess-1");
        {
            let agent = app.agents.get_mut(&AgentId(0)).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.session.loading_replay = true;
            agent.session.in_flight_prompt = Some(InFlightPrompt {
                text: "hi".into(),
                images: Vec::new(),
                scrollback_entry: EntryId::new(1),
                combined_scrollback_entries: Vec::new(),
                chip_elements: Vec::new(),
            });
        }

        let (tx, _rx) = tokio::sync::oneshot::channel();
        let payload = SessionNotification {
            session_id: acp::SessionId::new("sess-1"),
            update: XaiSessionUpdate::ToolCallDeltaChunk {
                tool_call_id: Some("call_1".into()),
                tool_index: 0,
                name: Some("write".into()),
                arguments_delta: Some("{".into()),
            },
            meta: Some(serde_json::json!({ "isReplay": true })),
        };
        let raw = serde_json::value::to_raw_value(&payload).unwrap();
        let request = acp::ExtNotification::new("x.ai/session_notification", raw.into());
        let changed = handle(
            AcpClientMessage::ExtNotification(xai_acp_lib::AcpArgs {
                request,
                response_tx: tx,
            }),
            &mut app,
        );
        assert!(!changed);
        let agent = app.agents.get(&AgentId(0)).unwrap();
        assert_eq!(
            agent.session.tracker.activity(),
            None,
            "replayed delta must not set a writing label"
        );
        assert!(
            agent.session.in_flight_prompt.is_some(),
            "a dropped delta must not eat the rewind stash"
        );
    }

    // ── apply_retry_state ─────────────────────────────────────────────

    #[test]
    fn retry_failed_encrypted_content_sets_model_incompatible() {
        use xai_grok_shell::extensions::notification::RetryState;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();

        assert!(!session.model_incompatible);
        apply_retry_state(
            &RetryState::Failed {
                error_type: "encrypted_content_mismatch".into(),
                message: "incompatible history".into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            session.model_incompatible,
            "encrypted_content_mismatch should set model_incompatible flag"
        );
    }

    #[test]
    fn retry_failed_other_type_does_not_set_model_incompatible() {
        use xai_grok_shell::extensions::notification::RetryState;
        let mut session = make_session(Some("s1"));
        let mut scrollback = ScrollbackState::new();

        apply_retry_state(
            &RetryState::Failed {
                error_type: "api_400".into(),
                message: "bad request".into(),
            },
            &mut session,
            &mut scrollback, false);
        assert!(
            !session.model_incompatible,
            "non-encrypted_content error types must not set model_incompatible"
        );
    }

    fn summary_generated_ext(
        session_id: &str,
        title: &str,
        title_is_manual: bool,
    ) -> acp::ExtNotification {
        let meta = if title_is_manual {
            Some(xai_grok_shell::extensions::notification::title_is_manual_meta())
        } else {
            None
        };
        let notif = SessionNotification {
            session_id: acp::SessionId::new(session_id),
            update: XaiSessionUpdate::SessionSummaryGenerated {
                session_summary: title.into(),
            },
            meta,
        };
        let raw = serde_json::value::to_raw_value(&notif).unwrap();
        acp::ExtNotification::new("x.ai/session_notification", std::sync::Arc::from(raw))
    }

    #[test]
    fn manual_title_notification_sets_display_name_without_entity_decode() {
        let mut app = make_app_with_agent("sess-1");
        let changed = handle_session_notification(
            &summary_generated_ext("sess-1", "a &amp; b", true),
            &mut app,
        );
        assert!(changed);
        let agent = &app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"));
        assert_eq!(
            agent.display_name.as_deref(),
            Some("a &amp; b"),
            "manual meta must set display_name from the raw title"
        );
        assert_eq!(
            agent.generated_session_title.as_deref(),
            Some("a &amp; b"),
            "manual meta must skip HTML-entity decode"
        );
    }

    #[test]
    fn auto_title_blank_after_sanitize_does_not_clear_existing() {
        let mut app = make_app_with_agent("sess-1");
        app.agents.get_mut(&AgentId(0)).unwrap().generated_session_title =
            Some("Keep Me".into());
        assert!(handle_session_notification(
            &summary_generated_ext("sess-1", "\u{1b}\u{07}", false),
            &mut app,
        ));
        assert_eq!(
            app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"))
                .generated_session_title
                .as_deref(),
            Some("Keep Me"),
            "control-only auto replay must not wipe an existing title"
        );
    }

    #[test]
    fn auto_title_notification_does_not_set_display_name() {
        let mut app = make_app_with_agent("sess-1");
        let changed = handle_session_notification(
            &summary_generated_ext("sess-1", "a &amp; b", false),
            &mut app,
        );
        assert!(changed);
        let agent = &app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"));
        assert!(
            agent.display_name.is_none(),
            "auto titles must not promote to display_name"
        );
        assert_eq!(
            agent.generated_session_title.as_deref(),
            Some("a & b"),
            "auto titles still HTML-entity-decode"
        );
    }

    #[test]
    fn auto_title_notification_does_not_clobber_existing_display_name() {
        let mut app = make_app_with_agent("sess-1");
        app.agents.get_mut(&AgentId(0)).unwrap().display_name = Some("Pinned".into());
        let changed = handle_session_notification(
            &summary_generated_ext("sess-1", "a &amp; b", false),
            &mut app,
        );
        assert!(changed);
        let agent = &app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"));
        assert_eq!(agent.display_name.as_deref(), Some("Pinned"));
        assert_eq!(agent.generated_session_title.as_deref(), Some("a & b"));
    }

    #[test]
    fn manual_meta_false_clears_display_name() {
        let mut app = make_app_with_agent("sess-1");
        app.agents.get_mut(&AgentId(0)).unwrap().display_name = Some("Pinned".into());
        app.agents.get_mut(&AgentId(0)).unwrap().generated_session_title =
            Some("Pinned".into());
        let n = SessionNotification {
            session_id: acp::SessionId::new("sess-1"),
            update: XaiSessionUpdate::SessionSummaryGenerated {
                session_summary: String::new(),
            },
            meta: Some(serde_json::json!({ "x.ai/titleIsManual": false })),
        };
        let raw = serde_json::value::to_raw_value(&n).unwrap();
        let notif = acp::ExtNotification::new("x.ai/session_notification", std::sync::Arc::from(raw));
        assert!(handle_session_notification(&notif, &mut app));
        let agent = &app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"));
        assert!(
            agent.display_name.is_none(),
            "explicit unpin meta must clear display_name"
        );
        assert!(
            agent.generated_session_title.is_none(),
            "empty unpin summary must drop the follower's manual generated title"
        );
    }

    #[test]
    fn manual_meta_false_empty_summary_keeps_leftover_auto_title() {
        let mut app = make_app_with_agent("sess-1");
        app.agents.get_mut(&AgentId(0)).unwrap().display_name = Some("Pinned".into());
        app.agents.get_mut(&AgentId(0)).unwrap().generated_session_title =
            Some("Auto".into());
        let n = SessionNotification {
            session_id: acp::SessionId::new("sess-1"),
            update: XaiSessionUpdate::SessionSummaryGenerated {
                session_summary: String::new(),
            },
            meta: Some(serde_json::json!({ "x.ai/titleIsManual": false })),
        };
        let raw = serde_json::value::to_raw_value(&n).unwrap();
        let notif = acp::ExtNotification::new("x.ai/session_notification", std::sync::Arc::from(raw));
        assert!(handle_session_notification(&notif, &mut app));
        let agent = &app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"));
        assert!(
            agent.display_name.is_none(),
            "explicit unpin meta must still clear display_name"
        );
        assert_eq!(
            agent.generated_session_title.as_deref(),
            Some("Auto"),
            "empty unpin fan-out must not wipe a leftover auto title"
        );
    }

    #[test]
    fn auto_title_notification_strips_controls_and_caps() {
        use xai_grok_shell::session::persistence::MAX_TITLE_SCALARS;
        let mut app = make_app_with_agent("sess-1");
        let dirty = format!(
            "ok\u{1b}]0;PWNED\u{07}{}",
            "é".repeat(MAX_TITLE_SCALARS + 5)
        );
        assert!(handle_session_notification(
            &summary_generated_ext("sess-1", &dirty, false),
            &mut app,
        ));
        const PREFIX: &str = "ok]0;PWNED";
        let expected = format!(
            "{PREFIX}{}",
            "é".repeat(MAX_TITLE_SCALARS - PREFIX.chars().count())
        );
        let agent = &app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"));
        assert!(
            agent.display_name.is_none(),
            "auto titles must not promote to display_name"
        );
        assert_eq!(
            agent.generated_session_title.as_deref(),
            Some(expected.as_str())
        );
    }

    #[test]
    fn manual_title_notification_strips_controls_and_caps() {
        use xai_grok_shell::session::persistence::MAX_TITLE_SCALARS;
        let mut app = make_app_with_agent("sess-1");
        let dirty = format!("ok\u{1b}]0;PWNED\u{07}{}", "é".repeat(MAX_TITLE_SCALARS + 5));
        assert!(handle_session_notification(
            &summary_generated_ext("sess-1", &dirty, true),
            &mut app,
        ));
        const PREFIX: &str = "ok]0;PWNED";
        let expected = format!(
            "{PREFIX}{}",
            "é".repeat(MAX_TITLE_SCALARS - PREFIX.chars().count())
        );
        let agent = &app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry"));
        assert_eq!(agent.display_name.as_deref(), Some(expected.as_str()));
        assert_eq!(
            agent.generated_session_title.as_deref(),
            Some(expected.as_str())
        );
    }

    // ── HooksChanged (x.ai/session/update push) ─────────────────────────

    fn hooks_changed_ext(
        session_id: &str,
        hooks: Vec<xai_hooks_plugins_types::HookInfo>,
    ) -> acp::ExtNotification {
        let notif = SessionNotification {
            session_id: acp::SessionId::new(session_id),
            update: XaiSessionUpdate::HooksChanged {
                hooks,
                project_trusted: true,
                load_errors: Vec::new(),
            },
            meta: None,
        };
        let raw = serde_json::value::to_raw_value(&notif).unwrap();
        acp::ExtNotification::new("x.ai/session_notification", std::sync::Arc::from(raw))
    }

    fn push_hook(name: &str, source_dir: &str) -> xai_hooks_plugins_types::HookInfo {
        xai_hooks_plugins_types::HookInfo {
            name: name.to_string(),
            event: xai_hooks_plugins_types::HookEvent::PreToolUse,
            handler_type: xai_hooks_plugins_types::HookHandlerType::Command,
            matcher: None,
            command: Some("/bin/true".to_string()),
            url: None,
            timeout_ms: 10_000,
            source_dir: source_dir.to_string(),
            disabled: false,
            pinned: false,
            removable: false,
        }
    }

    /// The `HooksChanged` push is the channel late-arriving hooks come through.
    /// Driven end-to-end through `handle_session_notification`: an empty first push must not finish group-collapse seeding, the first non-empty push applies the collapsed default, and later pushes preserve expand state.
    #[test]
    fn hooks_changed_push_seeds_group_collapse_on_first_non_empty_delivery() {
        use crate::views::extensions_modal::{ExtensionsModalState, ExtensionsTab, TabDataState};

        let mut app = make_app_with_agent("sess-1");
        app.agents.get_mut(&AgentId(0)).unwrap().extensions_modal =
            Some(ExtensionsModalState::new(ExtensionsTab::Hooks));

        // Empty first push: loads data but must leave seeding open.
        assert!(handle_session_notification(
            &hooks_changed_ext("sess-1", Vec::new()),
            &mut app,
        ));
        {
            let modal = app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry")).extensions_modal.as_ref().unwrap();
            assert!(matches!(modal.hooks_data, TabDataState::Loaded(_)));
            assert!(
                modal.hooks_collapsed_groups.is_empty(),
                "empty first push must not seed any collapsed groups"
            );
        }

        // First non-empty push: every source group gets the collapsed default.
        let hooks = vec![push_hook("a", "/src1"), push_hook("b", "/src2")];
        assert!(handle_session_notification(
            &hooks_changed_ext("sess-1", hooks.clone()),
            &mut app,
        ));
        {
            let modal = app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry")).extensions_modal.as_ref().unwrap();
            assert!(modal.hooks_collapsed_groups.contains("/src1"));
            assert!(modal.hooks_collapsed_groups.contains("/src2"));
        }

        // User expands /src1; a later push must not re-collapse it.
        app.agents
            .get_mut(&AgentId(0))
            .unwrap()
            .extensions_modal
            .as_mut()
            .unwrap()
            .hooks_collapsed_groups
            .remove("/src1");
        assert!(handle_session_notification(
            &hooks_changed_ext("sess-1", hooks),
            &mut app,
        ));
        let modal = app.agents.get(&AgentId(0)).unwrap_or_else(|| panic!("missing map entry")).extensions_modal.as_ref().unwrap();
        assert!(!modal.hooks_collapsed_groups.contains("/src1"));
        assert!(modal.hooks_collapsed_groups.contains("/src2"));
    }

