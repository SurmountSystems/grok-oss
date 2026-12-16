//! Mid-turn interjection dispatch: optimistic local echo, the `x.ai/interject` effect, and prompt-history recording.

use super::ctx::NO_SESSION_NOTICE;
use super::voice::voice_stop_on_submit;
use crate::app::actions::Effect;
use crate::app::agent::AgentId;
use crate::app::agent_view::AgentView;
use crate::app::app_view::{ActiveView, AppView};
use crate::scrollback::block::RenderBlock;
use agent_client_protocol::v1::schema as acp;

pub(super) enum OverlayOperatorClarify {
    /// Fullscreen overlay is an L3. Operator text stays off that view.
    L3Unbothered,
    /// Fullscreen overlay is an L2. Route the interject there.
    L2(acp::SessionId),
    None,
}

pub(super) fn overlay_operator_clarify(agent: &AgentView) -> OverlayOperatorClarify {
    let Some(sid) = agent.visible_nested_overlay_sid() else {
        return OverlayOperatorClarify::None;
    };
    let Some(info) = agent
        .subagent_sessions
        .values()
        .find(|info| info.child_session_id.as_ref() == sid)
    else {
        return OverlayOperatorClarify::None;
    };
    if info.attempt.depth.is_some_and(|depth| depth >= 2) {
        OverlayOperatorClarify::L3Unbothered
    } else {
        OverlayOperatorClarify::L2(acp::SessionId::new(sid))
    }
}

/// Send a mid-turn interjection.
/// Pushes a standard user prompt block locally for instant feedback, records the text in prompt history, and clears the prompt.
/// The id is recorded in `self_interjection_ids` so `handle_interjection` drops the echo instead of rendering a duplicate.
pub(super) fn dispatch_interject(
    app: &mut AppView,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
) -> Vec<Effect> {
    // Hard-reset only — `text` may not be from the composer.
    let _ = voice_stop_on_submit(app);
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    dispatch_interject_on(app, id, text, images)
}

/// Same as [`dispatch_interject`], but targets `agent_id` instead of the focused pane.
/// Used when a `/btw` answer lands on a non-active session.
pub(super) fn dispatch_interject_on(
    app: &mut AppView,
    id: AgentId,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
) -> Vec<Effect> {
    dispatch_interject_on_inner(app, id, text, images, /* user_submit */ true)
}

/// Wait-start / Enter flush: same wire send, without submit side effects (voice stop, history, toast).
pub(super) fn dispatch_interject_from_held_queue(
    app: &mut AppView,
    id: AgentId,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
) -> Vec<Effect> {
    dispatch_interject_on_inner(app, id, text, images, /* user_submit */ false)
}

fn dispatch_interject_on_inner(
    app: &mut AppView,
    id: AgentId,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
    user_submit: bool,
) -> Vec<Effect> {
    // Voice is app-wide and bound to the focused composer
    // A /btw answer on another session must not commit interim text or kill dictation on the pane the user is actually talking into
    if user_submit && matches!(app.active_view, ActiveView::Agent(active) if active == id) {
        // Hard-reset only; `text` may not be from the composer
        let _ = voice_stop_on_submit(app);
    }
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };

    if user_submit {
        agent.ephemeral_tip.clear_on_submit();
        agent.release_hook_block_hold();
    }

    let routed_session = if let Some(explicit) = crate::app::bus_listen::bus_act_explicit_session()
    {
        Some(acp::SessionId::new(explicit))
    } else {
        match overlay_operator_clarify(agent) {
            OverlayOperatorClarify::L3Unbothered => {
                agent.show_toast("This overlay is an L3. Type on the L2 that owns it.");
                return vec![];
            }
            OverlayOperatorClarify::L2(session_id) => Some(session_id),
            OverlayOperatorClarify::None => {
                super::prompt::resolve_uniquely_named_live_l2(agent, &text)
            }
        }
    };

    let Some(session_id) = routed_session.or_else(|| agent.session.session_id.clone()) else {
        agent.show_toast(NO_SESSION_NOTICE);
        return vec![];
    };

    if user_submit {
        let child_key = session_id.0.to_string();
        let child_key = agent
            .subagent_views
            .contains_key(&child_key)
            .then_some(child_key);
        if let Some(key) = child_key {
            if let Some(child) = agent.subagent_views.get_mut(&key) {
                child.abort_cancellable_cancel();
                child.append_prompt_wal(
                    xai_grok_shell::session::prompt_wal::PromptWalKind::Interject,
                    &text,
                    &images,
                );
            }
        } else {
            agent.abort_cancellable_cancel();
            agent.append_prompt_wal(
                xai_grok_shell::session::prompt_wal::PromptWalKind::Interject,
                &text,
                &images,
            );
        }
        agent.record_prompt_in_history(&text);
    }

    // Push a standard user prompt block locally for instant feedback
    // Record its id so the broadcast echo (`x.ai/session/interjection`) is deduped instead of rendering a second copy on this pane
    let interjection_id = uuid::Uuid::new_v4().to_string();
    agent.self_interjection_ids.insert(interjection_id.clone());
    let entry_id = agent
        .scrollback
        .push_block(RenderBlock::interjection_prompt(&text));
    agent
        .interjection_painted_blocks
        .insert(interjection_id.clone(), entry_id);
    agent
        .interjection_retry_images
        .insert(interjection_id.clone(), images.clone());

    // The composer is NOT touched here: the producer that consumed composer text (the InterjectPrompt registry arm) clears it at the call site
    // Every other producer (Send now, edit-interject, plan review comments) carries non-composer text and must keep the user's draft/stash
    if user_submit {
        agent.show_toast("Interjection sent");
    }

    // Image-bearing interjection: build text and image content blocks via the same helper as the queued-prompt drain path
    // The helper covers orphan-placeholder recovery, the allowlist, and the size cap. Text-only stays on the legacy wire.
    let (blocks, skipped_notice) = if images.is_empty() {
        (None, None)
    } else {
        let build = crate::prompt_images::build_content_blocks_with_workspace_report(
            text.clone(),
            images,
            Some(std::path::Path::new(&agent.session.cwd)),
        );
        let notice = agent.skipped_image_send_notice(&build.skipped_display_numbers);
        (Some(build.blocks), notice)
    };
    app.pending_image_notices.extend(skipped_notice);

    vec![Effect::SendInterject {
        agent_id: id,
        session_id,
        text,
        interjection_id,
        blocks,
    }]
}

/// Cancel-and-send: send `text` (and images) as a fresh `sendNow` prompt so the shell cancels the running turn and runs it next.
/// The user block paints at dispatch (the arm hides the queue echo; the adoption reuses the block).
pub(super) fn dispatch_send_prompt_now(
    app: &mut AppView,
    text: String,
    images: Vec<crate::prompt_images::PastedImage>,
    image_notice: Option<String>,
) -> Vec<Effect> {
    // The composer that raised the notice is already cleared, so it shows even when the send bails below.
    app.pending_image_notices.extend(image_notice);
    // Hard-reset only; `text` may be a queue row, not the composer
    let _ = voice_stop_on_submit(app);
    let ActiveView::Agent(id) = app.active_view else {
        return vec![];
    };
    if let Some(agent) = app.agents.get(&id)
        && matches!(
            overlay_operator_clarify(agent),
            OverlayOperatorClarify::L2(_)
        )
    {
        return dispatch_interject_on(app, id, text, images);
    }
    let reconnect_pending = app.reconnect_pending;
    let Some(agent) = app.agents.get_mut(&id) else {
        return vec![];
    };
    agent.release_hook_block_hold();
    // Composer / queue-row / paste Send now all land here, not in dispatch_send_prompt_inner. Drop the credit-limit stash so Try Again cannot resubmit the blocked prompt after the user has moved on.
    // dispatch_send_prompt_inner. Drop the credit-limit stash so Try Again
    // cannot resubmit the blocked prompt after the user has moved on.
    agent.credit_limit_stashed_prompt = None;

    // Mid-outage guard (mirrors the plain prompt path): the producers already consumed the payload (composer text / queue row)
    // Requeue it locally instead of firing into a dead channel and losing the message
    if reconnect_pending {
        let queue_id = agent.session.next_queue_id;
        agent.session.next_queue_id += 1;
        agent
            .session
            .pending_prompts
            .push_front(crate::app::agent::QueuedPrompt {
                images,
                ..crate::app::agent::QueuedPrompt::plain(
                    queue_id,
                    &text,
                    crate::app::agent::QueueEntryKind::Prompt,
                )
            });
        agent.show_toast("Reconnecting, please wait...");
        return vec![];
    }

    // Submitting retires any edit-contextual ephemeral tip.
    agent.ephemeral_tip.clear_on_submit();

    let Some(session_id) = agent.session.session_id.clone() else {
        agent.show_toast(NO_SESSION_NOTICE);
        return vec![];
    };

    agent.record_prompt_in_history(&text);

    let prompt_id = uuid::Uuid::new_v4().to_string();
    // Self-originated: the ACP gate must treat this prompt's deltas as ours.
    agent.note_self_originated_prompt(&prompt_id);
    // Expect the shell's send-now cancel so the turn-end handling suppresses its marker
    super::queue::arm_send_now_and_paint_dispatched(agent, &prompt_id, &text);

    let build = crate::prompt_images::build_content_blocks_with_workspace_report(
        text.clone(),
        images,
        Some(std::path::Path::new(&agent.session.cwd)),
    );
    app.pending_image_notices
        .extend(agent.skipped_image_send_notice(&build.skipped_display_numbers));
    let blocks = build.blocks;

    // Optimistic queue-pane echo, reconciled by the shell's queue broadcast.
    let sid_str = session_id.0.to_string();
    super::queue::push_server_queue_echo(app, id, &sid_str, &prompt_id, &text, "prompt");
    crate::unified_log::info(
        "prompt.send_now",
        Some(&sid_str),
        Some(serde_json::json!({ "len": text.len(), "prompt_id": prompt_id })),
    );

    vec![Effect::SendPromptNow {
        agent_id: id,
        session_id,
        blocks,
        prompt_id,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::actions::Action;
    use crate::app::agent::AgentId;
    use crate::app::agent_view::AgentView;
    use crate::app::app_view::{InputOutcome, PendingAction};
    use crate::app::dispatch::router::dispatch;
    use crate::app::dispatch::tests::test_app_with_agent;
    use crate::input::key::KeyShortcut;
    use agent_client_protocol::v1::schema as acp;
    use crossterm::event::{
        Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    /// Composer-clear ownership: dispatch NEVER touches the composer.
    /// The only composer-text producer (the InterjectPrompt registry arm) clears it at the call site.
    /// Every other producer (Send now, edit-interject, plan review comments) carries non-composer text whose draft/stash must survive dispatch.
    #[test]
    fn interject_dispatch_never_touches_the_composer() {
        let mut app = test_app_with_agent();
        let id = AgentId(0);

        // Unrelated draft survives a plain interject.
        app.agents
            .get_mut(&id)
            .unwrap()
            .prompt
            .set_text("stashed draft");
        let effects = dispatch(
            Action::Interject {
                text: "edited body".into(),
                images: vec![],
            },
            &mut app,
        );
        assert!(matches!(effects.as_slice(), [Effect::SendInterject { .. }]));
        assert_eq!(app.agents.get(&id).unwrap().prompt.text(), "stashed draft");

        // Edited-queued interject: fire-and-forget, composer untouched.
        let effects = dispatch(
            Action::QueueInterjectShared {
                id: "p1".into(),
                expected_version: 1,
                new_text: Some("edited body".into()),
            },
            &mut app,
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::QueueInterject { .. }]
        ));
        assert_eq!(app.agents.get(&id).unwrap().prompt.text(), "stashed draft");

        // Even a composer that equals the interjected text is preserved; the InterjectPrompt arm already cleared it for the composer path
        app.agents.get_mut(&id).unwrap().prompt.set_text("send me");
        let _ = dispatch(
            Action::Interject {
                text: "send me".into(),
                images: vec![],
            },
            &mut app,
        );
        assert_eq!(app.agents.get(&id).unwrap().prompt.text(), "send me");
    }

    /// Interjecting is a submit: it retires the active ephemeral tip.
    #[test]
    fn interject_clears_active_ephemeral_tip() {
        let mut app = test_app_with_agent();
        let id = AgentId(0);

        let agent = app.agents.get_mut(&id).unwrap();
        let _ = agent.ephemeral_tip.show(
            crate::tips::EphemeralTip::new("t", ratatui::text::Line::from("hint")),
            &mut std::collections::HashMap::new(),
        );
        assert!(agent.ephemeral_tip.is_active());

        let _ = dispatch(
            Action::Interject {
                text: "mid-turn note".into(),
                images: vec![],
            },
            &mut app,
        );
        assert!(
            !app.agents.get(&id).unwrap().ephemeral_tip.is_active(),
            "interject submit must clear the tip"
        );
    }

    /// A no-session interject still retires the tip: the clear runs before the "No active session" early return, matching the other submit paths.
    #[test]
    fn interject_without_session_still_clears_ephemeral_tip() {
        let mut app = test_app_with_agent();
        let id = AgentId(0);

        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.session_id = None;
        let _ = agent.ephemeral_tip.show(
            crate::tips::EphemeralTip::new("t", ratatui::text::Line::from("hint")),
            &mut std::collections::HashMap::new(),
        );
        assert!(agent.ephemeral_tip.is_active());

        let effects = dispatch(
            Action::Interject {
                text: "mid-turn note".into(),
                images: vec![],
            },
            &mut app,
        );

        let agent = app.agents.get(&id).unwrap();
        assert!(
            !agent.ephemeral_tip.is_active(),
            "no-session interject must still clear the tip"
        );
        assert!(
            effects.is_empty(),
            "no-session interject dispatches no effects"
        );
        assert_eq!(
            agent.toast.as_ref().map(|(m, _)| m.as_str()),
            Some("No active session"),
            "no-session interject takes the 'No active session' path"
        );
    }

    /// Image-bearing interject builds structured blocks (Text first with the placeholder intact, then one Image block).
    /// No-image stays legacy (`blocks: None`) so the wire shape is byte-identical.
    #[test]
    fn interject_with_images_builds_blocks_text_first() {
        let mut app = test_app_with_agent();

        let mut img = crate::prompt_images::from_clipboard_data(&crate::clipboard::ImageData {
            data: vec![1, 2, 3],
            mime_type: "image/png".into(),
        });
        img.display_number = 1;

        let effects = dispatch(
            Action::Interject {
                text: "look at [Image #1] please".into(),
                images: vec![img],
            },
            &mut app,
        );
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    text,
                    blocks: Some(blocks),
                    ..
                },
            ] => {
                assert_eq!(text, "look at [Image #1] please");
                assert_eq!(blocks.len(), 2);
                match &blocks.first().unwrap_or_else(|| panic!("missing index")) {
                    acp::ContentBlock::Text(tb) => {
                        assert!(tb.text.contains("[Image #1]"), "got {:?}", tb.text)
                    }
                    other => panic!("expected Text first, got {other:?}"),
                }
                assert!(matches!(
                    &blocks.get(1).unwrap_or_else(|| panic!("missing index")),
                    acp::ContentBlock::Image(_)
                ));
            }
            other => panic!("expected SendInterject with blocks, got {other:?}"),
        }

        let effects = dispatch(
            Action::Interject {
                text: "plain".into(),
                images: vec![],
            },
            &mut app,
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::SendInterject { blocks: None, .. }]
        ));
    }

    /// Surmount / grok-oss fork; tests are contracts.
    /// Mid-turn `x.ai/interject` appends the operator text to the WAL before
    /// the interject effect is returned.
    #[test]
    #[serial_test::serial(GROK_HOME)]
    fn prompt_wal_appends_on_mid_turn_interject() {
        use crate::app::agent::AgentState;

        let grok_home = tempfile::tempdir().unwrap();
        let _home = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
        let proj = tempfile::tempdir().unwrap();
        let cwd = proj.path().to_path_buf();
        let cwd_str = cwd.to_string_lossy().into_owned();
        let sid = "wal-mid-turn-interject";
        let body = "mid-turn interject that must hit the WAL";

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.session_id = Some(sid.into());
            agent.session.cwd = cwd;
            agent.session.state = AgentState::TurnRunning;
        }

        let effects = dispatch(
            Action::Interject {
                text: body.into(),
                images: vec![],
            },
            &mut app,
        );
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::SendInterject { text, .. } if text == body)),
            "interject must still fire; WAL is extra durability, got {effects:?}"
        );
        let rows =
            xai_grok_shell::session::prompt_wal::load_prompt_wal(&cwd_str, sid).expect("load WAL");
        assert!(
            rows.iter().any(|r| {
                r.kind == xai_grok_shell::session::prompt_wal::PromptWalKind::Interject
                    && r.text == body
            }),
            "prompt_wal.jsonl must contain the mid-turn interject, got {rows:?}"
        );
    }

    /// Operator: "Also for some reason enter just duplicated my prompt just
    /// now lol". After Enter that interjects (or sends) the composer text, the
    /// composer must not still hold that same body. Soft interject is additive
    /// work. It must not leave a duplicate prompt in the input box. Do not fit
    /// tests to a leftover composer.
    ///
    /// Bare mid-turn Enter is soft interject (`x.ai/interject`) via
    /// `Action::SendPrompt`, not the InterjectPrompt chord. The Human box must
    /// clear after a successful interject.
    #[test]
    fn enter_soft_interject_must_not_leave_duplicate_prompt_in_composer() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "I hate seeing you edit code at L1. I hate seeing you wait on\nthe isolated bottleneck. ALWAYS REMEMBER THAT.";
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(body);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!("mid-turn Enter with text must soft-interject, got {other:?}"),
            }
        };
        assert!(
            matches!(&action, Action::SendPrompt(text) if text == body),
            "bare Enter is soft interject via SendPrompt, got {action:?}"
        );
        // try_send leaves the draft until dispatch clears on success.
        assert_eq!(
            app.agents[&id].prompt.text(),
            body,
            "key handler must not wipe before dispatch proves send/interject landed"
        );
        let effects = dispatch(action, &mut app);
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert_eq!(text, body),
            other => panic!("expected SendInterject this turn, got {other:?}"),
        }
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "after Enter that interjects, the composer must not still hold that same body; got {:?}",
            app.agents[&id].prompt.text()
        );
        assert!(
            app.agents[&id].session.state.is_turn_running(),
            "current turn must keep running"
        );
    }

    fn count_operator_lines_with_text(agent: &AgentView, text: &str) -> usize {
        (0..agent.scrollback.len())
            .filter(|&i| match agent.scrollback.entry(i).map(|e| &e.block) {
                Some(RenderBlock::UserPrompt(b)) => {
                    b.text.split_whitespace().eq(text.split_whitespace())
                }
                _ => false,
            })
            .count()
    }

    /// GitHub #248: one Enter with an image attachment paints one Operator line.
    /// Mid-turn Enter interjects a local UserPrompt. The live wrap UserMessageChunk
    /// echo must not paint a second identical Operator-green row. The composer
    /// must not still hold that body (prompt input is not doubled).
    #[test]
    fn enter_with_image_while_turn_running_paints_exactly_one_operator_line() {
        use crate::acp::meta::NotificationMeta;
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let typed = "You've taken nearly 30 minutes to respond...";
        let img = crate::prompt_images::from_clipboard_data(&crate::clipboard::ImageData {
            data: vec![1, 2, 3],
            mime_type: "image/png".into(),
        });
        let submitted = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(typed);
            agent.prompt.insert_image(img).unwrap();
            let submitted = agent.prompt.text().to_string();
            assert!(
                submitted.contains("[Image #1]"),
                "the composer must carry the image chip; got {submitted:?}"
            );
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => (submitted, action),
                other => panic!("mid-turn Enter with an image must submit, got {other:?}"),
            }
        };
        let (submitted, action) = submitted;
        assert!(
            matches!(&action, Action::SendPrompt(text) if text.split_whitespace().eq(submitted.split_whitespace())),
            "bare Enter is soft interject via SendPrompt, got {action:?}"
        );
        let effects = dispatch(action, &mut app);
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert!(
                text.split_whitespace().eq(submitted.split_whitespace()),
                "interject text must be the composer body including the image chip; got {text:?}"
            ),
            other => panic!("expected SendInterject this turn, got {other:?}"),
        }
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "after Enter that interjects, the composer must not still hold that body; got {:?}",
            app.agents[&id].prompt.text()
        );
        assert_eq!(
            count_operator_lines_with_text(&app.agents[&id], &submitted),
            1,
            "local interject paint must be exactly one Operator line"
        );

        let wrap = format!(
            "{submitted}\n\n\
             <always_applied_workspace_rules>\n\
             # AGENTS.md\n\
             Never paint workspace rules in the Operator transcript.\n\
             </always_applied_workspace_rules>\n\n\
             <image_files>\n\
             /tmp/assets/image-1.jpg\n\
             </image_files>\n\n\
             <user_query>\n\
             {submitted}\n\
             </user_query>"
        );
        {
            let agent = app.agents.get_mut(&id).unwrap();
            let echo = acp::SessionUpdate::UserMessageChunk(acp::ContentChunk::new(
                acp::ContentBlock::Text(acp::TextContent::new(wrap)),
            ));
            let _ = agent.session.handle_update(
                echo,
                &NotificationMeta::default(),
                &mut agent.scrollback,
            );
        }
        assert_eq!(
            count_operator_lines_with_text(&app.agents[&id], &submitted),
            1,
            "one Enter with an image must paint exactly one Operator line after the wrap echo; humans={:?}",
            (0..app.agents[&id].scrollback.len())
                .filter_map(
                    |i| match app.agents[&id].scrollback.entry(i).map(|e| &e.block) {
                        Some(RenderBlock::UserPrompt(b)) => Some(b.text.clone()),
                        _ => None,
                    }
                )
                .collect::<Vec<_>>()
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "prompt input must not be doubled after the echo; got {:?}",
            app.agents[&id].prompt.text()
        );
    }

    #[test]
    fn l1_mid_turn_enter_soft_interjects_and_empty_enter_does_not_approve_a_plan() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "interject this turn from the Operator box";
        let l1_sid = app.agents[&id]
            .session
            .session_id
            .clone()
            .expect("l1 session");
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(body);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!("mid-turn Enter with text must soft-interject, got {other:?}"),
            }
        };
        assert!(
            matches!(&action, Action::SendPrompt(text) if text == body),
            "{action:?}"
        );
        let effects = dispatch(action, &mut app);
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(session_id, &l1_sid);
                assert_eq!(text, body);
            }
            other => panic!("expected SendInterject on the L1 session, got {other:?}"),
        }
        assert!(app.agents[&id].prompt.text().is_empty());
        assert!(app.agents[&id].session.state.is_turn_running());
        let empty = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        };
        assert!(
            !matches!(empty, InputOutcome::Action(Action::ExecutePlan { .. })),
            "empty Enter must not approve a plan, got {empty:?}"
        );
    }

    /// Enter on `[Pasted: 15 lines]` sends or interjects; it does not only expand the chip.
    ///
    /// Expand stays paste-again or double-click. Composer clears only after
    /// the send lands. A live mill turn is interject via `Action::SendPrompt`.
    #[test]
    fn enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;
        use crate::views::prompt_widget::KIND_PASTE;

        let body = (1..=15)
            .map(|n| format!("paste line {n}"))
            .collect::<Vec<_>>()
            .join("\n");

        for (label, mill_live) in [("idle", false), ("mill turn live", true)] {
            let mut app = test_app_with_agent();
            let id = AgentId(0);
            let action = {
                let agent = app.agents.get_mut(&id).unwrap();
                if mill_live {
                    agent.session.state = AgentState::TurnRunning;
                }
                agent.set_active_pane(ActivePane::Prompt, true);
                let _ = agent.prompt.handle_paste(&body);
                assert!(
                    agent
                        .prompt
                        .textarea
                        .elements()
                        .iter()
                        .any(|e| e.kind == KIND_PASTE),
                    "{label}: 15-line paste must fold into a paste chip"
                );
                agent.prompt.set_cursor(0);
                assert!(
                    agent.prompt.paste_element_at_cursor().is_some(),
                    "{label}: caret must sit on the paste chip"
                );
                match agent
                    .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
                {
                    InputOutcome::Action(action) => action,
                    other => panic!(
                        "{label}: Enter on [Pasted: 15 lines] must send or interject, not only expand the chip; got {other:?}; composer={:?}",
                        agent.prompt.text()
                    ),
                }
            };
            assert!(
                matches!(&action, Action::SendPrompt(text) if text == &body),
                "{label}: paste-chip Enter must submit the 15 lines, got {action:?}"
            );
            assert!(
                app.agents[&id]
                    .prompt
                    .textarea
                    .elements()
                    .iter()
                    .any(|e| e.kind == KIND_PASTE),
                "{label}: key handler must not expand the chip before dispatch proves send landed"
            );
            assert_eq!(
                app.agents[&id].prompt.text(),
                body,
                "{label}: key handler must not wipe before dispatch proves send/interject landed"
            );
            let effects = dispatch(action, &mut app);
            if mill_live {
                assert!(
                    effects
                        .iter()
                        .any(|e| matches!(e, Effect::SendInterject { text, .. } if text == &body)),
                    "{label}: mill-live paste-chip Enter must interject, got {effects:?}"
                );
            } else {
                assert!(
                    effects.iter().any(
                        |e| matches!(e, Effect::SendPrompt { text, .. } if text == &body)
                            || matches!(e, Effect::SendPromptBlocks { .. })
                    ),
                    "{label}: idle paste-chip Enter must send, got {effects:?}"
                );
            }
            assert!(
                app.agents[&id].prompt.text().trim().is_empty(),
                "{label}: composer clears only after the send lands; got {:?}",
                app.agents[&id].prompt.text()
            );
            assert!(
                app.agents[&id].prompt.textarea.elements().is_empty(),
                "{label}: chip must leave because the send landed, not because Enter expanded it"
            );
        }
    }

    /// Operator: "ctrl-enter could make it so we can't interject properly
    /// still. it should only act like shift-enter if interjection isn't
    /// appropriate." Mid-turn with text: interject is appropriate. Ctrl+Enter
    /// dispatches SendInterject, not newline, not cancel-and-send.
    #[test]
    fn ctrl_enter_mid_turn_dispatches_send_interject() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "steer this running turn";
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(body);
            agent.prompt.set_cursor(body.len());
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
            {
                InputOutcome::Action(action) => action,
                other => panic!("Ctrl+Enter mid-turn with text must interject, got {other:?}"),
            }
        };
        assert!(
            matches!(&action, Action::Interject { text, .. } if text == body),
            "Ctrl+Enter when interject is appropriate must be Interject, got {action:?}"
        );
        let effects = dispatch(action, &mut app);
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert_eq!(text, body),
            other => panic!("expected SendInterject, got {other:?}"),
        }
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { .. } | Effect::SendPromptNow { .. })),
            "Ctrl+Enter must not cancel-and-send, got {effects:?}"
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "after Ctrl+Enter that interjects, the composer must clear; got {:?}",
            app.agents[&id].prompt.text()
        );
        assert!(
            app.agents[&id].session.state.is_turn_running(),
            "current turn must keep running"
        );
    }

    /// Named contract: mid-turn Interject paints and returns SendInterject
    /// without waiting a minute and without cancel-and-send. Dispatch is
    /// local; the ACP send is an effect, not a join on this thread.
    ///
    /// The elapsed bound is minutes-scale, not a 1s microbenchmark. 64-job
    /// nextest on the VPS has timed this dispatch at about 1.2s and 1.8s
    /// while still returning SendInterject and painting. A cancel-and-send
    /// hang of a minute still fails well under 60s.
    #[test]
    fn interject_does_not_wait_minutes_or_block_paint() {
        use std::time::{Duration, Instant};

        use crate::app::agent::AgentState;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("live-turn".into());
        }
        let started = Instant::now();
        let effects = dispatch(
            Action::Interject {
                text: "steer now".into(),
                images: vec![],
            },
            &mut app,
        );
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert_eq!(text, "steer now"),
            other => panic!("expected SendInterject, got {other:?}"),
        }
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { .. } | Effect::SendPromptNow { .. })),
            "interject must not wait on cancel-and-send, got {effects:?}"
        );
        let agent = app.agents.get(&id).unwrap();
        assert!(
            agent.session.state.is_turn_running(),
            "interject must not sit on Cancelling, got {:?}",
            agent.session.state
        );
        assert!(
            agent
                .scrollback
                .entries_in_range(0..agent.scrollback.len())
                .iter()
                .any(|e| matches!(&e.block, RenderBlock::UserPrompt(p) if p.text.contains("steer now"))),
            "interject must paint locally before the ACP send"
        );
        const NOT_MINUTES: Duration = Duration::from_secs(15);
        assert!(
            started.elapsed() < NOT_MINUTES,
            "interject dispatch must not wait minutes; elapsed={:?}",
            started.elapsed()
        );
    }

    /// Operator contract: empty composer + Ctrl+Enter must not send. It may
    /// insert a newline. Must not Interject, SendPrompt, or SendPromptNow.
    #[test]
    fn empty_ctrl_enter_mid_turn_does_not_send() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let outcome = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.session.pending_prompts.clear();
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text("");
            agent.handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL))
        };
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "empty Ctrl+Enter must not send; may insert newline (Changed), got {outcome:?}"
        );
        assert!(
            !matches!(
                outcome,
                InputOutcome::Action(Action::Interject { .. })
                    | InputOutcome::Action(Action::SendPromptNow { .. })
                    | InputOutcome::Action(Action::SendPrompt(_))
            ),
            "empty composer must not send, got {outcome:?}"
        );
        assert_eq!(
            app.agents[&id].prompt.text(),
            "\n",
            "empty Ctrl+Enter inserts a newline"
        );
        assert!(
            app.agents[&id].session.pending_prompts.is_empty(),
            "empty Ctrl+Enter must not invent a queued row"
        );
    }

    /// Surmount / grok-oss fork; named tests are contracts, not optional chrome.
    /// Queue `#1 [Send now]` mouse Down must send a local queued row as
    /// `SendInterject`. Key and click must not diverge.
    ///
    /// Red before product (code reading): `force_interject_queue_row` returned
    /// `Action::SendPromptNow` for local rows (`agent_view/queue.rs`). Mouse
    /// Down on `[Send now]` (`app/mouse.rs`) calls that function, so a click
    /// would have dispatched `SendPromptNow` instead of `SendInterject`.
    #[test]
    fn queue_send_now_click_dispatches_send_interject() {
        use crate::app::agent::AgentState;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "queued follow-up";
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.session.enqueue_prompt(body.into());
            agent.sync_queue_pane();
            let row_id = *agent
                .queue
                .entry_ids()
                .first()
                .expect("queued row must paint");
            agent.queue.list_state.select_by_id(row_id);
            let area = Rect::new(0, 0, 80, 6);
            let mut buf = Buffer::empty(area);
            let layout_cfg = crate::appearance::LayoutConfig::default();
            agent
                .queue
                .render(area, &mut buf, true, &layout_cfg, None, true);
            agent.pane_areas.queue = area;
            let mut found = None;
            'find: for row in area.y..area.y + area.height {
                for col in area.x..area.x + area.width {
                    if agent.queue.send_now_click(col, row) == Some(row_id) {
                        found = Some((col, row));
                        break 'find;
                    }
                }
            }
            let (col, row) = found.expect("queue [Send now] must paint on the local row");
            match agent.handle_mouse(&MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: col,
                row,
                modifiers: KeyModifiers::empty(),
            }) {
                InputOutcome::Action(action) => action,
                other => panic!("Send now on a local queue row must emit Interject, got {other:?}"),
            }
        };
        assert!(
            matches!(&action, Action::Interject { text, .. } if text == body),
            "Send now must be Action::Interject, not SendPromptNow, got {action:?}"
        );
        let effects = dispatch(action, &mut app);
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert_eq!(text, body),
            other => panic!("expected SendInterject from Send now, got {other:?}"),
        }
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { .. } | Effect::SendPromptNow { .. })),
            "Send now must not cancel-and-send, got {effects:?}"
        );
        assert!(
            app.agents[&id].session.pending_prompts.is_empty(),
            "queued row must be consumed"
        );
        assert!(
            app.agents[&id].session.state.is_turn_running(),
            "current turn must keep running"
        );
    }

    /// After a successful image interject, the sent prompt is in scrollback
    /// once and is not leftover in pending_prompts.
    #[test]
    fn image_interject_leaves_one_prompt_and_empty_queue() {
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let mut img = crate::prompt_images::from_clipboard_data(&crate::clipboard::ImageData {
            data: vec![1, 2, 3],
            mime_type: "image/png".into(),
        });
        img.display_number = 1;
        let _ = dispatch(
            Action::Interject {
                text: "Also why am I waiting here? [Image #1]".into(),
                images: vec![img],
            },
            &mut app,
        );
        let agent = app.agents.get(&id).unwrap();
        let count = (0..agent.scrollback.len())
            .filter(|i| {
                matches!(
                    agent.scrollback.get(*i).map(|e| &e.block),
                    Some(crate::scrollback::block::RenderBlock::UserPrompt(b))
                        if b.text.contains("[Image #1]")
                )
            })
            .count();
        assert_eq!(
            count, 1,
            "Surmount / grok-oss fork: after send the image prompt must appear once, got {count}"
        );
        assert!(
            agent.session.pending_prompts.is_empty(),
            "successful interject must not leave a leftover queued prompt remaining"
        );
    }

    fn overlay_info(
        child_sid: &str,
        parent_sid: &str,
        depth: u32,
    ) -> crate::app::subagent::SubagentInfo {
        let now = std::time::Instant::now();
        crate::app::subagent::SubagentInfo {
            subagent_id: child_sid.into(),
            child_session_id: child_sid.into(),
            description: "coordinate the slice".into(),
            subagent_type: "general-purpose".into(),
            finished: false,
            status: None,
            from_occupancy_restore: false,
            attempt: crate::app::subagent::SubagentAttemptInfo {
                lifecycle: crate::app::subagent::SubagentLifecycleState::running_legacy_for_test(),
                persona: None,
                role: None,
                model: None,
                context_source: None,
                resumed_from: None,
                capability_mode: None,
                workflow_run_id: None,
                context_normalized: false,
                parent_prompt_id: None,
                parent_session_id: Some(parent_sid.into()),
                depth: Some(depth),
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
            },
            completed_attempt_tokens: 0,
            sealed_attempt_tokens: Default::default(),
            prompt: None,
            child_cwd: None,
            worktree_path: None,
            transcript: Default::default(),
        }
    }

    fn app_with_overlay(child_sid: &str, depth: u32) -> AppView {
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let l1_sid = app.agents[&id]
            .session
            .session_id
            .as_ref()
            .expect("l1 session")
            .0
            .to_string();
        let parent_sid = if depth >= 2 {
            "l2-coord"
        } else {
            l1_sid.as_str()
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let child_session = crate::app::agent::AgentSession {
            id: AgentId(0),
            acp_tx: tx,
            session_id: Some(acp::SessionId::new(child_sid)),
            models: crate::acp::model_state::ModelState::default(),
            state: crate::app::agent::AgentState::TurnRunning,
            tracker: crate::acp::tracker::AcpUpdateTracker::new(),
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
            hook_block_hold: false,
            blocked_prompt: None,
        };
        let child = crate::app::agent_view::AgentView::new(
            child_session,
            crate::scrollback::state::ScrollbackState::new(),
        );
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = crate::app::agent::AgentState::TurnRunning;
        if depth >= 2 {
            agent
                .subagent_sessions
                .insert("l2-coord".into(), overlay_info("l2-coord", &l1_sid, 1));
        }
        agent
            .subagent_sessions
            .insert(child_sid.into(), overlay_info(child_sid, parent_sid, depth));
        agent.insert_test_child(child_sid.to_string(), Box::new(child));
        agent.open_subagent_fullscreen(child_sid.to_string());
        app
    }

    #[test]
    fn l2_overlay_send_prompt_interjects_l2_not_l1() {
        let mut app = app_with_overlay("l2-coord", 1);
        let l1 = app.agents[&AgentId(0)]
            .session
            .session_id
            .clone()
            .expect("l1");
        let effects = dispatch(Action::SendPrompt("clarify the slice".into()), &mut app);
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(session_id.0.as_ref(), "l2-coord");
                assert_ne!(session_id, &l1);
                assert_eq!(text, "clarify the slice");
            }
            other => panic!("expected interject to the L2 session, got {other:?}"),
        }
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::SendPrompt { .. })),
            "L2 overlay must not SendPrompt on L1"
        );
    }

    /// One interjection addressed to a live L2 is delivered to that L2 once.
    /// It must not also enqueue a second copy on the L1 prompt queue, including
    /// when the send later reports failure.
    #[test]
    fn interjection_to_a_live_l2_is_delivered_once_and_the_l1_queue_does_not_gain_a_copy() {
        let body = "steer the live coordinator once";
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        let l1 = app.agents[&id]
            .session
            .session_id
            .clone()
            .expect("l1 session");
        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(
                    session_id.0.as_ref(),
                    "l2-coord",
                    "an interjection to a live L2 is delivered once to that L2, and the L1 queue does not gain a copy"
                );
                assert_ne!(
                    session_id, &l1,
                    "an interjection to a live L2 is delivered once to that L2, and the L1 queue does not gain a copy"
                );
                assert_eq!(text, body);
            }
            other => panic!(
                "an interjection to a live L2 is delivered once to that L2, and the L1 queue does not gain a copy; got {other:?}"
            ),
        }
        assert!(
            !app.agents[&id]
                .session
                .pending_prompts
                .iter()
                .any(|prompt| prompt.text == body),
            "an interjection to a live L2 is delivered once to that L2, and the L1 queue does not gain a copy"
        );
        let _ = dispatch(
            Action::TaskComplete(crate::app::actions::TaskResult::InterjectFailed {
                agent_id: id,
                session_id: acp::SessionId::new("l2-coord"),
                error: "couldn't send interjection: transport closed".into(),
                remaining: vec![(body.into(), String::new(), None)],
            }),
            &mut app,
        );
        assert!(
            !app.agents[&id]
                .session
                .pending_prompts
                .iter()
                .any(|prompt| prompt.text == body),
            "an interjection to a live L2 is delivered once to that L2, and the L1 queue does not gain a copy"
        );
    }

    /// Operator: "Also for some reason enter just duplicated my prompt just
    /// now lol". After Enter that interjects (or sends) the composer text, the
    /// composer must not still hold that same body. Soft interject is additive
    /// work. It must not leave a duplicate prompt in the input box. Do not fit
    /// tests to a leftover composer.
    ///
    /// L2 overlay Enter is `Action::SendPrompt` routed to that L2 as
    /// `SendInterject`. The parent Human box must clear on success the same
    /// way bare mid-turn Enter does.
    #[test]
    fn l2_overlay_enter_interject_must_not_leave_duplicate_prompt_in_composer() {
        let body = "I hate seeing you edit code at L1. I hate seeing you wait on\nthe isolated bottleneck. ALWAYS REMEMBER THAT.";
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.prompt.set_text(body);
            assert_eq!(agent.prompt.text(), body);
        }
        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        match effects.as_slice() {
            [Effect::SendInterject { text, .. }] => assert_eq!(text, body),
            other => panic!("expected SendInterject to the L2 overlay, got {other:?}"),
        }
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "after Enter that interjects, the composer must not still hold that same body; got {:?}",
            app.agents[&id].prompt.text()
        );
    }

    #[test]
    fn l3_overlay_send_prompt_does_not_reach_l3_or_l1() {
        let mut app = app_with_overlay("l3-specialist", 2);
        let id = AgentId(0);
        let body = "do not barge in";
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.prompt.set_text(body);
        }
        let l1 = app.agents[&id].session.session_id.clone().expect("l1");
        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        assert!(
            effects.is_empty(),
            "operator text on an L3 overlay must not send, got {effects:?}"
        );
        assert!(
            effects.iter().all(|effect| match effect {
                Effect::SendInterject { session_id, .. }
                | Effect::SendPrompt { session_id, .. }
                | Effect::SendPromptNow { session_id, .. } => {
                    session_id.0.as_ref() != "l3-specialist" && session_id != &l1
                }
                _ => true,
            }),
            "must never target a live L3 or fall through to L1"
        );
        assert_eq!(
            app.agents[&id].prompt.text(),
            body,
            "L3 refuse must not wipe the Human box"
        );
    }

    /// Idle Enter send has the same leftover contract: after a successful send,
    /// the composer must not still hold that body.
    #[test]
    fn enter_send_must_not_leave_duplicate_prompt_in_composer() {
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "ordinary idle send must clear the Human box";
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(body);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!("idle Enter with text must send, got {other:?}"),
            }
        };
        assert!(
            matches!(&action, Action::SendPrompt(text) if text == body),
            "idle Enter must be SendPrompt, got {action:?}"
        );
        let effects = dispatch(action, &mut app);
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == body)),
            "idle Enter must ask the model, got {effects:?}"
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "after Enter that sends, the composer must not still hold that same body; got {:?}",
            app.agents[&id].prompt.text()
        );
    }

    /// Operator: "the prompt is inconsistent about clearing"; "enter clears
    /// the prompt input"; "not sure why it happens sometimes and not others...
    /// it's a heisenbug." When other work is live (tool running, queue row,
    /// retrying model), Human Enter must still clear the composer the same way
    /// a quiet send does.
    #[test]
    fn enter_while_other_work_is_live_must_still_clear_composer() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "follow-up while other work is live";
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.session.enqueue_prompt("already queued".into());
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(body);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!("mid-turn Enter with text must send/interject, got {other:?}"),
            }
        };
        let effects = dispatch(action, &mut app);
        assert!(
            effects.iter().any(|e| matches!(
                e,
                Effect::SendInterject { text, .. } if text == body
            )),
            "Enter with other work live must still interject, got {effects:?}"
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "Enter must still clear the composer while a tool and queue row are live; got {:?}",
            app.agents[&id].prompt.text()
        );
    }

    /// Same heisenbug contract for send-now while Retrying chrome is up.
    #[test]
    fn send_now_while_retrying_must_still_clear_composer() {
        use crate::acp::tracker::TurnActivity;
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "retrying still must clear";
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent
                .session
                .set_retry_activity(Some(TurnActivity::Retrying {
                    attempt: 2,
                    max_retries: u32::MAX,
                    reason: "response headers timed out".into(),
                    error_type: None,
                }));
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(body);
            match agent.handle_prompt_key_for_test(&KeyEvent::new(
                KeyCode::Char('i'),
                KeyModifiers::CONTROL,
            )) {
                InputOutcome::Action(action) => action,
                other => panic!("Ctrl+I send-now must Interject, got {other:?}"),
            }
        };
        assert!(
            matches!(&action, Action::Interject { text, .. } if text == body),
            "send-now while retrying must Interject, got {action:?}"
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "send-now must clear the composer while Retrying; got {:?}",
            app.agents[&id].prompt.text()
        );
        let _ = dispatch(action, &mut app);
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "dispatch must not restore the composer after send-now clear"
        );
    }

    /// Operator: "seems to work fine for editing a queued prompt". Editing an
    /// existing queued prompt must not steal that clear for a later send.
    #[test]
    fn queued_prompt_edit_must_not_steal_later_send_clear() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let queued_id = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            let qid = agent.session.enqueue_prompt("queued body".into());
            agent.sync_queue_pane();
            qid
        };
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.enter_queue_edit(queued_id, false, None);
            agent.prompt.set_text("edited queued body");
            agent.set_active_pane(ActivePane::Prompt, true);
            let outcome = agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(
                !matches!(outcome, InputOutcome::Unchanged),
                "Enter while editing a queued prompt must save, got {outcome:?}"
            );
            assert!(
                agent.prompt.text().is_empty()
                    || !matches!(
                        agent.prompt_mode,
                        crate::app::queue_edit::PromptMode::EditingQueued { .. }
                    ),
                "queued edit Enter must leave editing and not keep the draft as a steal; mode={:?} text={:?}",
                agent.prompt_mode,
                agent.prompt.text()
            );
        }
        let body = "new send after queued edit";
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.prompt.set_text(body);
            match agent
                .handle_prompt_key_for_test(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            {
                InputOutcome::Action(action) => action,
                other => panic!("later Enter must still send/interject, got {other:?}"),
            }
        };
        let effects = dispatch(action, &mut app);
        assert!(
            effects.iter().any(|e| matches!(
                e,
                Effect::SendInterject { text, .. } if text == body
            )),
            "later Enter after a queued edit must interject, got {effects:?}"
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "queued-prompt edit must not steal the later send clear; got {:?}",
            app.agents[&id].prompt.text()
        );
    }

    /// Operator queued `/goal` (green queue row): after Send now it must be a
    /// real goal action, not a stuck composer string.
    /// Composer Enter of `/goal` while a turn is running is `SendInterject`
    /// (`mid_turn_goal_passthrough_interjects_and_does_not_local_queue`).
    /// This path is Send now of an already-queued row.
    #[test]
    fn queued_goal_send_now_is_goal_action_not_stuck_composer_string() {
        use crate::app::agent::AgentState;
        use crate::app::agent_view::ActivePane;

        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let body = "/goal also now do a /goal to check everything remotely if you can't set your own goal, make it so you can";
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.set_active_pane(ActivePane::Prompt, true);
            agent.session.enqueue_prompt(body.into());
            agent.prompt.set_text("");
        }
        assert!(
            app.agents[&id]
                .session
                .pending_prompts
                .iter()
                .any(|p| p.text == body),
            "queued /goal must be a queue row before Send now, pending={:?}",
            app.agents[&id]
                .session
                .pending_prompts
                .iter()
                .map(|p| p.text.clone())
                .collect::<Vec<_>>()
        );
        assert!(
            app.agents[&id].prompt.text().is_empty(),
            "queued /goal must not stick in the composer; got {:?}",
            app.agents[&id].prompt.text()
        );
        let row_id = app.agents[&id].session.pending_prompts[0].id;
        let action = {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.sync_queue_pane();
            match agent.force_interject_queue_row(row_id) {
                InputOutcome::Action(action) => action,
                other => panic!("Send now on queued /goal must dispatch, got {other:?}"),
            }
        };
        assert!(
            matches!(&action, Action::SendPromptNow { text, .. } if text == body),
            "Send now on queued /goal must GoalSet via send-now, not Interject, got {action:?}"
        );
    }

    #[test]
    fn interject_while_cancelling_aborts_cancel() {
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = crate::app::agent::AgentState::TurnCancelling;
            agent.pending_cancel_resend = Some(crate::app::agent_view::PendingCancelResend {
                prompt_id: Some("pid-keep".into()),
                sent_at: std::time::Instant::now(),
                attempts: 1,
                confirmed: false,
                cancel_subagents: true,
                trigger: crate::app::actions::CancelTrigger::CtrlC,
            });
        }
        let effects = dispatch(
            Action::Interject {
                text: "keep working".into(),
                images: vec![],
            },
            &mut app,
        );
        assert!(
            matches!(effects.as_slice(), [Effect::SendInterject { .. }]),
            "keep-working interject must still send, got {effects:?}"
        );
        let agent = app.agents.get(&id).unwrap();
        assert!(
            agent.session.state.is_turn_running(),
            "interject must abort cancel while the turn is still cancellable"
        );
        assert!(
            agent.pending_cancel_resend.is_none(),
            "aborting cancel must stop the Cancelling retry"
        );
        assert!(agent.cancel_trigger_hint.is_none());
    }

    #[test]
    fn l2_overlay_interject_while_child_cancelling_aborts_child_cancel() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        {
            let child = app
                .agents
                .get_mut(&id)
                .unwrap()
                .subagent_views
                .get_mut("l2-coord")
                .unwrap();
            child.session.state = crate::app::agent::AgentState::TurnCancelling;
            child.pending_cancel_resend = Some(crate::app::agent_view::PendingCancelResend {
                prompt_id: Some("l2-pid".into()),
                sent_at: std::time::Instant::now(),
                attempts: 1,
                confirmed: false,
                cancel_subagents: true,
                trigger: crate::app::actions::CancelTrigger::CtrlC,
            });
        }
        let effects = dispatch(
            Action::Interject {
                text: "keep working".into(),
                images: vec![],
            },
            &mut app,
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::SendInterject { session_id, .. }] if session_id.0.as_ref() == "l2-coord"
        ));
        let parent = app.agents.get(&id).unwrap();
        let child = parent.subagent_views.get("l2-coord").unwrap();
        assert!(child.session.state.is_turn_running());
        assert!(child.pending_cancel_resend.is_none());
        assert!(parent.session.state.is_turn_running());
    }

    #[test]
    fn l2_overlay_app_esc_dismisses_without_cancel_or_cancelling() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        {
            let child = app
                .agents
                .get_mut(&id)
                .unwrap()
                .subagent_views
                .get_mut("l2-coord")
                .unwrap();
            child.vim_mode = false;
            child.prompt.set_text("");
            child.prompt.set_cursor(0);
        }
        let outcome =
            app.handle_input(&Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
        assert!(
            matches!(outcome, InputOutcome::Changed),
            "AppView overlay Esc must dismiss, got {outcome:?}"
        );
        assert!(
            !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
            "overlay Esc must not emit CancelTurn, got {outcome:?}"
        );
        assert!(
            !matches!(
                app.pending_action.as_ref().map(|p| &p.action),
                Some(Action::CancelTurn)
            ),
            "overlay Esc must not arm Cancelling confirm"
        );
        let parent = app.agents.get(&id).unwrap();
        assert!(
            parent.active_subagent.is_none(),
            "Esc must close the nested view"
        );
        let child = parent.subagent_views.get("l2-coord").unwrap();
        assert!(
            child.session.state.is_turn_running(),
            "L2 must keep working"
        );
        assert!(
            !child.session.state.is_cancelling(),
            "overlay Esc must not start Cancelling chrome"
        );
        assert!(child.cancel_trigger_hint.is_none());
    }

    #[test]
    fn l2_overlay_esc_does_not_fire_armed_parent_cancel() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        {
            let child = app
                .agents
                .get_mut(&id)
                .unwrap()
                .subagent_views
                .get_mut("l2-coord")
                .unwrap();
            child.vim_mode = false;
        }
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        app.pending_action = Some(PendingAction::with_ttl(
            Action::CancelTurn,
            KeyShortcut::from(esc),
            Some("cancel"),
            PendingAction::ESC_DOUBLE_PRESS_TTL,
        ));
        let outcome = app.handle_input(&Event::Key(esc));
        assert!(
            !matches!(outcome, InputOutcome::Action(Action::CancelTurn)),
            "viewing the overlay, Esc must not confirm a prior cancel arm, got {outcome:?}"
        );
        let parent = app.agents.get(&id).unwrap();
        assert!(parent.active_subagent.is_none());
        let child = parent.subagent_views.get("l2-coord").unwrap();
        assert!(child.session.state.is_turn_running());
        assert!(!child.session.state.is_cancelling());
    }

    #[test]
    fn l2_overlay_send_prompt_now_is_still_a_mid_turn_ask_to_l2() {
        let mut app = app_with_overlay("l2-coord", 1);
        let effects = dispatch(
            Action::SendPromptNow {
                text: "steer the coordinator".into(),
                images: vec![],
                image_notice: None,
            },
            &mut app,
        );
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(session_id.0.as_ref(), "l2-coord");
                assert_eq!(text, "steer the coordinator");
            }
            other => panic!("expected mid-turn ask to L2, got {other:?}"),
        }
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::SendPromptNow { .. })),
            "must not cancel-and-send the L1 turn from an L2 overlay"
        );
    }

    /// Register a live L2 (and optional L3) without opening the nested overlay.
    fn app_with_live_l2_no_overlay(
        child_sid: &str,
        description: &str,
        l3: Option<(&str, &str)>,
    ) -> AppView {
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        let l1_sid = app.agents[&id]
            .session
            .session_id
            .as_ref()
            .expect("l1 session")
            .0
            .to_string();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let child_session = crate::app::agent::AgentSession {
            id: AgentId(0),
            acp_tx: tx,
            session_id: Some(acp::SessionId::new(child_sid)),
            models: crate::acp::model_state::ModelState::default(),
            state: crate::app::agent::AgentState::TurnRunning,
            tracker: crate::acp::tracker::AcpUpdateTracker::new(),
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
            hook_block_hold: false,
            blocked_prompt: None,
        };
        let child = crate::app::agent_view::AgentView::new(
            child_session,
            crate::scrollback::state::ScrollbackState::new(),
        );
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = crate::app::agent::AgentState::TurnRunning;
        let mut info = overlay_info(child_sid, &l1_sid, 1);
        info.description = description.into();
        agent.subagent_sessions.insert(child_sid.into(), info);
        agent.insert_test_child(child_sid.to_string(), Box::new(child));
        if let Some((l3_sid, l3_desc)) = l3 {
            let mut l3_info = overlay_info(l3_sid, child_sid, 2);
            l3_info.description = l3_desc.into();
            agent.subagent_sessions.insert(l3_sid.into(), l3_info);
        }
        assert!(
            agent.active_subagent.is_none(),
            "fixture must leave the nested overlay closed"
        );
        app
    }

    /// Operator contract (quote; take it seriously):
    /// L1 can interject a live L2 (additive mid-turn text to that nested
    /// session) without killing it, without waiting for it to exit, and
    /// without demoting it to pending. Default: operator text in the main
    /// thread that names a live L2 goes to that L2 as interject
    /// (`x.ai/interject` / existing soft interject), not as kill/respawn.
    /// Do not barge into a live L3 unless the Operator explicitly targeted
    /// that specialist. Do not weaken: additive asks do not kill healthy
    /// in-flight work; nested L2 overlay compose already resumes that L2;
    /// mid-turn Enter is soft interject.
    ///
    /// From the main thread with no nested overlay open, when a live L2
    /// coordinator is running and the operator Enter text names that L2,
    /// the product must soft-interject (`Effect::SendInterject`) into that
    /// L2 session. It must not SendPrompt on L1 for that body, must not
    /// kill the L2, and must not wait for the L2 to exit before injecting.
    #[test]
    fn l1_main_thread_text_that_names_live_l2_soft_interjects_that_l2_not_l1() {
        const CONTRACT: &str = "L1 can interject a live L2 (additive mid-turn text to that nested session) without killing it, without waiting for it to exit, and without demoting it to pending. Default: operator text in the main thread that names a live L2 goes to that L2 as interject (x.ai/interject / existing soft interject), not as kill/respawn.";
        let mut app = app_with_live_l2_no_overlay(
            "l2-coord-01a08999",
            "[lake-coord] remote Lake coordinator",
            None,
        );
        let id = AgentId(0);
        let l1 = app.agents[&id]
            .session
            .session_id
            .clone()
            .expect("l1 session");
        assert!(
            app.agents[&id].is_parked_on_sendable_wait(),
            "live foreground L2 parks L1 on a sendable wait; that is the miss path"
        );
        let body = "tell the remote Lake coordinator to stay fire-and-return";
        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(
                    session_id.0.as_ref(),
                    "l2-coord-01a08999",
                    "{CONTRACT} — expected SendInterject to the named live L2, got {session_id:?}"
                );
                assert_ne!(session_id, &l1, "{CONTRACT} — must not target L1");
                assert_eq!(text, body);
            }
            other => panic!("{CONTRACT} — expected SendInterject to the live L2, got {other:?}"),
        }
        assert!(
            !effects.iter().any(|e| matches!(
                e,
                Effect::SendPrompt { .. }
                    | Effect::SendPromptNow { .. }
                    | Effect::KillSubagent { .. }
            )),
            "{CONTRACT} — must not SendPrompt/SendPromptNow on L1 or kill the L2; got {effects:?}"
        );
        let agent = app.agents.get(&id).unwrap();
        let l2 = agent
            .subagent_sessions
            .get("l2-coord-01a08999")
            .expect("l2 still registered");
        assert!(
            l2.is_running() && !l2.attempt.pending_kill && !l2.finished,
            "{CONTRACT} — L2 must keep running (no kill, no wait-for-exit); finished={} pending_kill={}",
            l2.finished,
            l2.attempt.pending_kill
        );
        assert!(
            agent.active_subagent.is_none(),
            "main-thread naming must not require opening the fullscreen overlay"
        );
    }

    /// Naming a live L3 from the main thread must not barge into that
    /// specialist. Keep L1 routing (or refuse); never SendInterject to L3.
    #[test]
    fn l1_main_thread_text_that_names_live_l3_does_not_barge_into_l3() {
        let mut app = app_with_live_l2_no_overlay(
            "l2-coord",
            "[implementer] Land the slice",
            Some(("l3-specialist-abc", "[clippy] Fix the named lint")),
        );
        let id = AgentId(0);
        let l1 = app.agents[&id]
            .session
            .session_id
            .clone()
            .expect("l1 session");
        let body = "ask the Fix the named lint specialist to hurry";
        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        assert!(
            effects.iter().all(|effect| match effect {
                Effect::SendInterject { session_id, .. }
                | Effect::SendPrompt { session_id, .. }
                | Effect::SendPromptNow { session_id, .. } => {
                    session_id.0.as_ref() != "l3-specialist-abc"
                }
                Effect::KillSubagent { .. } => false,
                _ => true,
            }),
            "must never barge into a live L3 from main-thread text unless explicitly targeted; got {effects:?}"
        );
        // Ambiguous / L3-only name: do not invent an L2 retarget either.
        assert!(
            !effects.iter().any(|e| matches!(
                e,
                Effect::SendInterject { session_id, .. }
                    if session_id.0.as_ref() == "l2-coord"
            )),
            "L3-only naming must not silently retarget the parent L2; got {effects:?}"
        );
        let _ = l1; // L1 send-now / queue may still fire; that is not L3 barge.
    }

    /// Two live L2s that both match the operator text: do not pick at random.
    /// Keep current L1 interject / send-now behavior (no unique retarget).
    #[test]
    fn l1_ambiguous_two_live_l2s_keeps_l1_does_not_pick_at_random() {
        let mut app = app_with_live_l2_no_overlay(
            "l2-review-a",
            "[reviewer] Review the rate-limit slice",
            None,
        );
        let id = AgentId(0);
        let l1_sid = app.agents[&id]
            .session
            .session_id
            .as_ref()
            .expect("l1")
            .0
            .to_string();
        {
            let agent = app.agents.get_mut(&id).unwrap();
            let mut b = overlay_info("l2-review-b", &l1_sid, 1);
            b.description = "[reviewer] Review the auth hop".into();
            agent.subagent_sessions.insert("l2-review-b".into(), b);
        }
        // Both rows share the `[reviewer]` tag, so this text matches two live
        // L2s. Prefer keep current L1 routing over picking at random.
        let body = "tell the reviewer to stay additive";
        assert!(
            super::super::prompt::resolve_uniquely_named_live_l2(
                app.agents.get(&id).unwrap(),
                body
            )
            .is_none(),
            "shared reviewer tag must be ambiguous across two live L2s"
        );
        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        assert!(
            !effects.iter().any(|e| matches!(
                e,
                Effect::SendInterject { session_id, .. }
                    if session_id.0.as_ref() == "l2-review-a"
                        || session_id.0.as_ref() == "l2-review-b"
            )),
            "ambiguous two live L2s must not pick at random; got {effects:?}"
        );
    }

    /// Naming by short id / child_session_id / Subagents-list description.
    #[test]
    fn l1_main_thread_names_live_l2_by_short_id_and_child_session_id() {
        let mut app = app_with_live_l2_no_overlay(
            "01a08999-0550-75b3-b410-adc217519f6e",
            "[implementer] Land fire-and-return",
            None,
        );
        let effects = dispatch(
            Action::SendPrompt("steer 01a08999: keep going on fire-and-return".into()),
            &mut app,
        );
        match effects.as_slice() {
            [Effect::SendInterject { session_id, .. }] => {
                assert_eq!(
                    session_id.0.as_ref(),
                    "01a08999-0550-75b3-b410-adc217519f6e"
                );
            }
            other => panic!("short id must uniquely name the live L2, got {other:?}"),
        }
        let effects = dispatch(
            Action::Interject {
                text: "also 01a08999-0550-75b3-b410-adc217519f6e: do not demote".into(),
                images: vec![],
            },
            &mut app,
        );
        match effects.as_slice() {
            [Effect::SendInterject { session_id, .. }] => {
                assert_eq!(
                    session_id.0.as_ref(),
                    "01a08999-0550-75b3-b410-adc217519f6e"
                );
            }
            other => panic!("full child_session_id must retarget, got {other:?}"),
        }
    }

    /// Parked wait on that L2: still interject the child, not L1 send-now cancel.
    #[test]
    fn l1_parked_wait_on_named_live_l2_interjects_child_not_send_now() {
        let mut app =
            app_with_live_l2_no_overlay("l2-wait-child", "[lake-coord] standing Lake funnel", None);
        let id = AgentId(0);
        assert!(
            app.agents[&id].is_parked_on_sendable_wait(),
            "fixture must be parked on the live L2 wait"
        );
        let body = "standing Lake funnel: start occupancy while mill builds";
        let effects = dispatch(Action::SendPrompt(body.into()), &mut app);
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(session_id.0.as_ref(), "l2-wait-child");
                assert_eq!(text, body);
            }
            other => panic!(
                "parked wait naming the live L2 must soft-interject the child, not L1 send-now; got {other:?}"
            ),
        }
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, Effect::SendPromptNow { .. } | Effect::SendPrompt { .. })),
            "must not cancel-and-send L1 while naming the waited-on L2; got {effects:?}"
        );
    }

    /// Issue 294: `grok-oss bus interject` with the L1 session id must reach L1
    /// while an L2 overlay is open. Child targeting is an explicit option, not
    /// overlay_operator_clarify. Live drain is bus_adapter::drain_interject.
    #[test]
    fn bus_interject_with_l1_id_reaches_l1_while_l2_view_is_open() {
        let mut app = app_with_overlay("l2-coord", 1);
        let l1 = app.agents[&AgentId(0)]
            .session
            .session_id
            .clone()
            .expect("l1");
        assert_eq!(l1.0.as_ref(), "test-session");
        let body = "bus follow-up for user1@example.com on example-host";
        crate::app::bus_adapter::drain_interject(&mut app, l1.0.as_ref(), body);
        match app.pending_effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(
                    session_id, &l1,
                    "bus interject with L1 id must target L1 while L2 view is open"
                );
                assert_ne!(session_id.0.as_ref(), "l2-coord");
                assert_eq!(text, body);
            }
            other => panic!("expected L1 SendInterject from bus listen path, got {other:?}"),
        }
    }

    /// Issue 294: `grok-oss bus look` with the L1 session id must read L1 while
    /// an L2 overlay is open. Nested turns take `--child`.
    #[test]
    fn bus_look_with_l1_id_reads_l1_while_l2_view_is_open() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        app.agents
            .get_mut(&id)
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt(
                "l1 look user1@example.com on example-host",
            ));
        app.agents
            .get_mut(&id)
            .unwrap()
            .subagent_views
            .get_mut("l2-coord")
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt("l2 overlay-only look"));
        let hay =
            crate::app::bus_listen::look_haystack(&app, "test-session").expect("bus look for L1");
        assert!(
            hay.contains("l1 look user1@example.com"),
            "bus look with L1 id must read L1, got {hay:?}"
        );
        assert!(
            !hay.contains("l2 overlay-only look"),
            "bus look with L1 id must not follow the overlay, got {hay:?}"
        );
    }

    /// Issue 294: `grok-oss bus transcript` with the L1 session id must read L1
    /// while an L2 overlay is open. Nested turns take `--child`.
    #[test]
    fn bus_transcript_with_l1_id_reads_l1_while_l2_view_is_open() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        app.agents
            .get_mut(&id)
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt(
                "l1 transcript user1@example.com on example-host",
            ));
        app.agents
            .get_mut(&id)
            .unwrap()
            .subagent_views
            .get_mut("l2-coord")
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt("l2 overlay-only transcript"));
        let texts = crate::app::bus_listen::live_transcript_texts(&app, "test-session")
            .expect("bus transcript for L1");
        let joined = texts.join("\n");
        assert!(
            texts
                .iter()
                .any(|text| text.contains("l1 transcript user1@example.com")),
            "bus transcript with L1 id must read L1, got {joined:?}"
        );
        assert!(
            texts
                .iter()
                .all(|text| !text.contains("l2 overlay-only transcript")),
            "bus transcript with L1 id must not follow the overlay, got {joined:?}"
        );
    }

    /// Issue 294: `grok-oss bus key SESSION Escape` leaves the L2 overlay.
    #[test]
    fn bus_escape_leaves_l2_view() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        assert!(
            app.agents[&id].active_subagent.is_some(),
            "fixture must open the L2 overlay"
        );
        crate::app::bus_adapter::drain_escape(&mut app, "test-session");
        let parent = app.agents.get(&id).unwrap();
        assert!(
            parent.active_subagent.is_none(),
            "bus Escape with L1 session id must leave the L2 view"
        );
        let child = parent.subagent_views.get("l2-coord").unwrap();
        assert!(
            child.session.state.is_turn_running(),
            "L2 must keep working after bus Escape"
        );
        assert!(
            !child.session.state.is_cancelling(),
            "bus Escape must not start Cancelling"
        );
    }

    #[test]
    fn bus_interject_with_child_option_targets_l2_while_overlay_is_open() {
        let mut app = app_with_overlay("l2-coord", 1);
        let l1 = app.agents[&AgentId(0)]
            .session
            .session_id
            .clone()
            .expect("l1");
        let body = "bus follow-up for the nested coordinator";
        let effects = crate::app::bus_listen::apply_bus_interject(
            &mut app,
            l1.0.as_ref(),
            body,
            Some("l2-coord"),
        );
        match effects.as_slice() {
            [
                Effect::SendInterject {
                    session_id, text, ..
                },
            ] => {
                assert_eq!(session_id.0.as_ref(), "l2-coord");
                assert_ne!(session_id, &l1);
                assert_eq!(text, body);
            }
            other => panic!("expected nested SendInterject from --child, got {other:?}"),
        }
    }

    #[test]
    fn bus_look_with_child_option_reads_l2_while_overlay_is_open() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        app.agents
            .get_mut(&id)
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt(
                "l1 look user1@example.com on example-host",
            ));
        app.agents
            .get_mut(&id)
            .unwrap()
            .subagent_views
            .get_mut("l2-coord")
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt("l2 overlay-only look"));
        let hay = crate::app::bus_listen::bus_look_haystack(&app, "test-session", Some("l2-coord"))
            .expect("bus look for --child");
        assert!(
            hay.contains("l2 overlay-only look"),
            "bus look --child must read the nested agent, got {hay:?}"
        );
        assert!(
            !hay.contains("l1 look user1@example.com"),
            "bus look --child must not read L1, got {hay:?}"
        );
    }

    #[test]
    fn bus_transcript_with_child_option_reads_l2_while_overlay_is_open() {
        let mut app = app_with_overlay("l2-coord", 1);
        let id = AgentId(0);
        app.agents
            .get_mut(&id)
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt(
                "l1 transcript user1@example.com on example-host",
            ));
        app.agents
            .get_mut(&id)
            .unwrap()
            .subagent_views
            .get_mut("l2-coord")
            .unwrap()
            .scrollback
            .push_block(RenderBlock::user_prompt("l2 overlay-only transcript"));
        let texts =
            crate::app::bus_listen::bus_transcript_texts(&app, "test-session", Some("l2-coord"))
                .expect("bus transcript for --child");
        let joined = texts.join("\n");
        assert!(
            texts
                .iter()
                .any(|text| text.contains("l2 overlay-only transcript")),
            "bus transcript --child must read the nested agent, got {joined:?}"
        );
        assert!(
            texts
                .iter()
                .all(|text| !text.contains("l1 transcript user1@example.com")),
            "bus transcript --child must not read L1, got {joined:?}"
        );
    }
}
