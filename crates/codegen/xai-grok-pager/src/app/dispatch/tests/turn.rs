//! Tests for turn cancellation, subagent kills, and cancel preferences.

use super::*;

fn get_agent(
    app: &crate::app::app_view::AppView,
    id: AgentId,
) -> &crate::app::agent_view::AgentView {
    let Some(a) = app.agents.get(&id) else {
        panic!("missing agent {id:?}");
    };
    a
}

fn nth<T>(xs: &[T], i: usize) -> &T {
    let Some(x) = xs.get(i) else {
        panic!("expected index {i}, len {}", xs.len());
    };
    x
}

#[test]
fn demote_dispatch_keeps_turn_session_and_execute_guards() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);

    assert!(dispatch(Action::DemoteToBackground, &mut app).is_empty());

    crate::app::agent_view::test_fixtures::add_running_execute(app.agents.get_mut(&id).unwrap());
    let effects = dispatch(Action::DemoteToBackground, &mut app);
    assert!(matches!(
        effects.as_slice(),
        [Effect::DemoteToBackground {
            session_id,
            tool_call_id,
        }] if session_id.0.as_ref() == "test-session" && tool_call_id == "exec-1"
    ));

    app.agents.get_mut(&id).unwrap().session.state = AgentState::Idle;
    assert!(dispatch(Action::DemoteToBackground, &mut app).is_empty());
}

/// GitHub #232: an L1 execute / CommandRunning that can block the Operator box
/// auto-backgrounds immediately. send to bg is not a control the Operator clicks.
#[test]
fn l1_command_running_execute_auto_backgrounds_and_does_not_paint_send_to_bg() {
    use crate::actions::ActionRegistry;
    use crate::app::agent::AgentCommand;
    use crate::views::turn_status::{self, MouseButtons, TurnStatusArgs, Watchers};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use std::time::{Duration, Instant};

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        crate::app::agent_view::test_fixtures::add_running_execute(agent);
        agent.session.state = AgentState::CommandRunning {
            command: AgentCommand::Compact,
            started_at: Instant::now(),
        };
        assert!(
            agent
                .session
                .tracker
                .running_execute_tool_call_id()
                .is_some(),
            "setup: CommandRunning must still hold the foreground execute"
        );
        assert!(agent.set_active_pane(ActivePane::Prompt, true));
    }

    let effects = crate::app::dispatch::maybe_auto_background_l1_blocking_execute(&mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::DemoteToBackground {
                session_id,
                tool_call_id,
            }] if session_id.0.as_ref() == "test-session" && tool_call_id == "exec-1"
        ),
        "L1 CommandRunning execute must auto-background without send to bg, got {effects:?}"
    );

    let state = AgentState::CommandRunning {
        command: AgentCommand::Compact,
        started_at: Instant::now(),
    };
    let area = Rect::new(0, 0, 80, 1);
    let mut buf = Buffer::empty(area);
    let output = turn_status::render_turn_status(
        &mut buf,
        area,
        TurnStatusArgs {
            state: &state,
            activity: &None,
            turn_elapsed: Some(Duration::from_secs(3)),
            activity_started_at: None,
            tick: 0,
            drain_blocked: false,
            buttons: Some(MouseButtons {
                bg_hovered: true,
                ..MouseButtons::default()
            }),
            has_running_execute: true,
            total_tokens: None,
            session_starting_since: None,
            is_bash_turn: false,
            is_pending_user_input: false,
            goal_verifying: false,
            goal_paused: false,
            watchers: Watchers::default(),
            parked: false,
            flat_background: false,
            held_queue: 0,
            held_queue_top_sendable: false,
            global_paused: false,
        },
    );
    let text: String = (0..area.width)
        .filter_map(|x| buf.cell((x, area.y)).map(|c| c.symbol().to_string()))
        .collect();
    assert!(
        !text.contains("[send to bg]"),
        "send to bg is not an Operator control, got {text:?}"
    );
    assert!(
        !text.contains('\u{2193}'),
        "the ↓ send-to-bg chip is not an Operator control, got {text:?}"
    );
    assert!(
        output.bg_button.is_none(),
        "CommandRunning must not arm a send-to-bg hit target"
    );

    let registry = ActionRegistry::defaults();
    let agent = app.agents.get_mut(&id).unwrap();
    let _ = agent.handle_input(
        &Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
        &registry,
    );
    assert_eq!(
        agent.prompt.text(),
        "h",
        "the Operator box must accept typing while L1 auto-backgrounds a blocking execute"
    );
}

/// Live ACP execute during L1 CommandRunning must queue auto-background without Ctrl+B.
#[test]
fn l1_command_running_live_execute_update_auto_backgrounds() {
    use crate::app::agent::AgentCommand;
    use std::time::Instant;
    use xai_acp_lib::AcpClientMessage;
    use xai_grok_test_support::acp_fixtures;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::CommandRunning {
        command: AgentCommand::Compact,
        started_at: Instant::now(),
    };

    let (tx, _rx) = tokio::sync::oneshot::channel();
    crate::app::acp_handler::handle(
        AcpClientMessage::SessionNotification(xai_acp_lib::AcpArgs {
            request: acp_fixtures::session_notification(
                "test-session",
                acp::SessionUpdate::ToolCall(
                    acp::ToolCall::new(acp_fixtures::tool_call_id("exec-1"), "sleep 5")
                        .kind(acp::ToolKind::Execute)
                        .status(acp::ToolCallStatus::InProgress)
                        .content(vec![])
                        .locations(vec![]),
                ),
            ),
            response_tx: tx,
        }),
        &mut app,
    );

    assert!(
        app.pending_effects.iter().any(|effect| matches!(
            effect,
            Effect::DemoteToBackground {
                session_id,
                tool_call_id,
            } if session_id.0.as_ref() == "test-session" && tool_call_id == "exec-1"
        )),
        "live L1 execute during CommandRunning must auto-background, got {:?}",
        app.pending_effects
    );
}

/// Operator 2026-10-23: "also it looks like you just got rid of the capability
/// to send blocking subagents to the background instead of automatically
/// backgrounding agents that are blocking the L1 context"
///
/// GitHub #243: Ctrl+B / DemoteToBackground still sends a blocking nested
/// agent to the background. Deleting that path is the bug.
#[test]
fn send_blocking_subagent_to_background_capability_was_not_removed() {
    use crate::app::agent_view::test_fixtures::{running_subagent_info, simulate_subagent_wait};

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        simulate_subagent_wait(agent);
        agent
            .subagent_sessions
            .insert("child-sid".into(), running_subagent_info("child-sid"));
        assert!(
            agent.has_running_foreground_subagent(),
            "setup: the nested agent must still be a blocking foreground subagent"
        );
    }

    let effects = dispatch(Action::DemoteToBackground, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::DemoteToBackground {
                session_id,
                tool_call_id,
            }] if session_id.0.as_ref() == "test-session"
                && (tool_call_id == "task-tc-1" || tool_call_id == "sa-child-sid")
        ),
        "send-to-background for a blocking subagent must still exist, got {effects:?}"
    );
    let agent = get_agent(&app, id);
    assert!(
        !agent.has_running_foreground_subagent(),
        "Ctrl+B must send the blocking subagent to the background"
    );
}

/// Operator 2026-10-23: send-to-background on a blocking nested takeover
/// must still close that overlay so L1 is not stuck looking at the child.
#[test]
fn send_blocking_subagent_to_background_closes_takeover() {
    use crate::app::agent_view::test_fixtures::{make_agent, running_subagent_info};

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.insert_test_child("child-sid".into(), Box::new(make_agent()));
        agent
            .subagent_sessions
            .insert("child-sid".into(), running_subagent_info("child-sid"));
        agent.open_subagent_fullscreen("child-sid".into());
        assert_eq!(agent.active_subagent.as_deref(), Some("child-sid"));
    }

    let effects = dispatch(Action::DemoteToBackground, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::DemoteToBackground { session_id, .. }]
                if session_id.0.as_ref() == "test-session"
        ),
        "send-to-background for a blocking takeover must still exist, got {effects:?}"
    );
    let agent = get_agent(&app, id);
    assert!(
        agent.active_subagent.is_none(),
        "send-to-background must close the blocking nested overlay so L1 can type"
    );
    assert!(
        !agent.has_running_foreground_subagent(),
        "the nested agent must be in the background after send-to-background"
    );
}

/// Operator 2026-10-23: "also it looks like you just got rid of the capability
/// to send blocking subagents to the background instead of automatically
/// backgrounding agents that are blocking the L1 context"
///
/// GitHub #243: auto-background the nested agent that is blocking L1. Do not
/// "fix" that by deleting send-to-background.
#[test]
fn l1_blocking_subagent_auto_backgrounds_instead_of_deleting_send_to_background() {
    use crate::actions::ActionRegistry;
    use crate::app::agent_view::{ActivePane, test_fixtures::simulate_subagent_wait};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        simulate_subagent_wait(agent);
        assert!(agent.set_active_pane(ActivePane::Prompt, true));
        assert!(
            agent
                .session
                .tracker
                .blocking_subagent_tool_call_id()
                .is_some(),
            "setup: L1 must still be blocked on the nested subagent wait"
        );
    }

    let effects = crate::app::dispatch::maybe_auto_background_l1_blocking_execute(&mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::DemoteToBackground {
                session_id,
                tool_call_id,
            }] if session_id.0.as_ref() == "test-session" && tool_call_id == "task-tc-1"
        ),
        "L1 must auto-background a blocking nested agent so the Operator can type, got {effects:?}"
    );
    {
        let agent = get_agent(&app, id);
        assert!(
            agent
                .session
                .tracker
                .blocking_subagent_tool_call_id()
                .is_none(),
            "auto-background must clear the blocking nested wait"
        );
    }

    let registry = ActionRegistry::defaults();
    let agent = app.agents.get_mut(&id).unwrap();
    let _ = agent.handle_input(
        &Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
        &registry,
    );
    assert_eq!(
        agent.prompt.text(),
        "h",
        "the Operator box must accept typing after L1 auto-backgrounds a blocking subagent"
    );
}

/// Operator 2026-10-23: "also it looks like you just got rid of the capability
/// to send blocking subagents to the background instead of automatically
/// backgrounding agents that are blocking the L1 context"
///
/// GitHub #243: a blocking `get_command_or_subagent_output` wait is an agent
/// blocking L1. Auto-background it. Do not delete send-to-background.
#[test]
fn l1_blocking_get_command_or_subagent_output_wait_auto_backgrounds_instead_of_deleting_send_to_background()
 {
    use crate::actions::ActionRegistry;
    use crate::app::agent_view::{ActivePane, test_fixtures::simulate_task_output_wait};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        simulate_task_output_wait(agent, "sa-child-sid");
        assert!(agent.set_active_pane(ActivePane::Prompt, true));
        assert!(
            agent
                .session
                .tracker
                .blocking_subagent_tool_call_id()
                .is_some(),
            "setup: L1 must still be blocked on get_command_or_subagent_output"
        );
        assert!(
            agent.can_send_to_background(),
            "send-to-background for that blocking wait must still exist"
        );
    }

    let effects = crate::app::dispatch::maybe_auto_background_l1_blocking_execute(&mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::DemoteToBackground {
                session_id,
                tool_call_id,
            }] if session_id.0.as_ref() == "test-session" && tool_call_id == "wait-1"
        ),
        "L1 must auto-background a blocking get_command_or_subagent_output wait, got {effects:?}"
    );
    {
        let agent = get_agent(&app, id);
        assert!(
            agent
                .session
                .tracker
                .blocking_subagent_tool_call_id()
                .is_none(),
            "auto-background must clear the blocking nested wait"
        );
    }

    let registry = ActionRegistry::defaults();
    assert!(
        registry
            .find(crate::actions::ActionId::SendToBackground)
            .is_some(),
        "auto-background must not delete the send-to-background capability"
    );
    let agent = app.agents.get_mut(&id).unwrap();
    let _ = agent.handle_input(
        &Event::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
        &registry,
    );
    assert_eq!(
        agent.prompt.text(),
        "h",
        "the Operator box must accept typing after L1 auto-backgrounds a blocking wait"
    );
}

/// Operator 2026-10-23: "also it looks like you just got rid of the capability
/// to send blocking subagents to the background instead of automatically
/// backgrounding agents that are blocking the L1 context"
///
/// GitHub #243: Ctrl+B still sends a blocking `get_command_or_subagent_output`
/// wait to the background. Deleting that path is the bug.
#[test]
fn send_blocking_get_command_or_subagent_output_wait_to_background_capability_was_not_removed() {
    use crate::app::agent_view::test_fixtures::simulate_task_output_wait;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        simulate_task_output_wait(agent, "sa-child-sid");
        assert!(
            agent.can_send_to_background(),
            "setup: send-to-background must still exist for a blocking nested wait"
        );
    }

    let effects = dispatch(Action::DemoteToBackground, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::DemoteToBackground {
                session_id,
                tool_call_id,
            }] if session_id.0.as_ref() == "test-session" && tool_call_id == "wait-1"
        ),
        "send-to-background for a blocking get_command_or_subagent_output wait must still exist, got {effects:?}"
    );
    let agent = get_agent(&app, id);
    assert!(
        agent
            .session
            .tracker
            .blocking_subagent_tool_call_id()
            .is_none(),
        "Ctrl+B must send the blocking nested wait to the background"
    );
}

/// Regression (leader mode): a queued prompt's parked `session/prompt` RPC can resolve as an *error*.
/// That surfaces as `Internal error: "session failed to respond"`.
/// An `acp::Error` carries no `promptId`, so before the Err-arm gate this error was misattributed to the running turn.
#[test]
fn queued_prompt_rpc_error_does_not_kill_running_turn() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);

    // First prompt drains immediately to Running. Capture its prompt_id.
    let effects = dispatch(Action::SendPrompt("running".into()), &mut app);
    let running_pid = match nth(&effects, 0) {
        Effect::SendPrompt { prompt_id, .. } => prompt_id.clone(),
        other => panic!("expected SendPrompt, got {other:?}"),
    };
    assert!(get_agent(&app, id).session.state.is_turn_running());
    assert_eq!(
        get_agent(&app, id).session.current_prompt_id.as_deref(),
        Some(running_pid.as_str())
    );

    // A second prompt typed while running sends immediately (server-authoritative, queued at the leader). Capture its prompt_id.
    let effects = dispatch(Action::SendPrompt("queued".into()), &mut app);
    let queued_pid = match nth(&effects, 0) {
        Effect::SendPrompt { prompt_id, .. } => prompt_id.clone(),
        other => panic!("expected immediate SendPrompt, got {other:?}"),
    };
    assert_ne!(running_pid, queued_pid);

    let scrollback_before = get_agent(&app, id).scrollback.len();

    // The queued prompt is removed; its parked RPC resolves Err.
    let effects = dispatch(
        Action::TaskComplete(TaskResult::PromptResponse {
            agent_id: id,
            result: Err("Internal error: session failed to respond".to_string()),
            http_status: None,
            prompt_id: Some(queued_pid.clone()),
        }),
        &mut app,
    );

    // Discarded: no effects, running turn untouched, no "Turn failed" block.
    assert!(
        effects.is_empty(),
        "a queued prompt's RPC error must be discarded, got {effects:?}"
    );
    assert!(
        get_agent(&app, id).session.state.is_turn_running(),
        "the running turn must survive a queued prompt's RPC error"
    );
    assert_eq!(
        get_agent(&app, id).session.current_prompt_id.as_deref(),
        Some(running_pid.as_str()),
        "current_prompt_id must still point at the running turn"
    );
    assert_eq!(
        get_agent(&app, id).scrollback.len(),
        scrollback_before,
        "no TurnFailed block may be pushed for a non-running prompt's error"
    );

    // Sanity: an error for the ACTUAL running prompt is NOT discarded; it ends the turn and renders the failure
    let _ = dispatch(
        Action::TaskComplete(TaskResult::PromptResponse {
            agent_id: id,
            result: Err("upstream boom".to_string()),
            http_status: None,
            prompt_id: Some(running_pid.clone()),
        }),
        &mut app,
    );
    assert!(
        !get_agent(&app, id).session.state.is_turn_running(),
        "the running turn's own error must end the turn"
    );
    assert!(
        get_agent(&app, id).scrollback.len() > scrollback_before,
        "the running turn's own error must render a failure block"
    );
}

#[test]
fn cta_install_done_skills_only_settles_installed_without_fetch() {
    use crate::app::agent_view::CtaPhase;
    use xai_hooks_plugins_types::OutcomeStatus;
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let cta = &mut app.agents.get_mut(&id).unwrap().plugin_cta;
        cta.phase = CtaPhase::Installing {
            plugin_relative_path: "plugins/figma".into(),
            name: "figma".into(),
        };
        cta.expects_mcp = false;
    }
    let effects = dispatch(
        Action::TaskComplete(TaskResult::CtaPluginInstallDone {
            agent_id: id,
            plugin_name: "figma".into(),
            result: Ok(cta_outcome(OutcomeStatus::Success, "installed")),
        }),
        &mut app,
    );
    // No MCP fetch, no "Setting up…" flash: straight to Installed.
    assert_eq!(
        get_agent(&app, id).plugin_cta.phase,
        CtaPhase::Installed {
            name: "figma".into()
        }
    );
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::FetchPluginCtaMcps { .. }))
    );
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::DismissCtaInstalled { .. }))
    );
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::FetchPluginCtaCatalog { .. }))
    );
}

#[test]
fn cta_reload_done_skills_only_settles_installed_without_fetch() {
    use crate::app::agent_view::CtaPhase;
    use xai_hooks_plugins_types::OutcomeStatus;
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let cta = &mut app.agents.get_mut(&id).unwrap().plugin_cta;
        cta.phase = CtaPhase::AwaitingReload {
            name: "figma".into(),
        };
        cta.expects_mcp = false;
    }
    let effects = dispatch(
        Action::TaskComplete(TaskResult::CtaPluginReloadDone {
            agent_id: id,
            plugin_name: "figma".into(),
            result: Ok(cta_outcome(OutcomeStatus::Success, "reloaded")),
        }),
        &mut app,
    );
    assert_eq!(
        get_agent(&app, id).plugin_cta.phase,
        CtaPhase::Installed {
            name: "figma".into()
        }
    );
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::FetchPluginCtaMcps { .. }))
    );
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::DismissCtaInstalled { .. }))
    );
}

#[test]
fn cancel_turn_without_subagents_cancels_immediately() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert_eq!(effects.len(), 1);
    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            cancel_subagents: true,
            ..
        }
    ));
    assert!(get_agent(&app, id).session.state.is_cancelling());
}

/// Cancel inside a subagent drill-in view kills the focused running subagent instead of resolving the root turn.
/// The root is idle here, so only the kill path reaches the coordinator-run child.
#[test]
fn cancel_turn_in_subagent_view_kills_focused_subagent() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::Idle;
        agent
            .subagent_sessions
            .insert("child-1".to_string(), make_test_subagent("child-1", "sa-1"));
        agent.active_subagent = Some("child-1".into());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(
        matches!(
            effects.as_slice(),
            [Effect::KillSubagent { subagent_id, .. }] if subagent_id == "sa-1"
        ),
        "stop in a subagent view must kill the focused subagent, got {effects:?}"
    );
    assert!(
        get_agent(&app, id)
            .subagent_sessions
            .get("child-1")
            .unwrap_or_else(|| panic!("missing child-1"))
            .attempt
            .pending_kill
    );
}

/// The kill routing keys off the focused running subagent, not root idleness.
/// With the root turn running, cancel still kills the child and leaves the root turn running (never cancelling).
#[test]
fn cancel_turn_in_subagent_view_kills_child_even_with_running_root() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent
            .subagent_sessions
            .insert("child-1".to_string(), make_test_subagent("child-1", "sa-1"));
        agent.active_subagent = Some("child-1".into());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(
        matches!(
            effects.as_slice(),
            [Effect::KillSubagent { subagent_id, .. }] if subagent_id == "sa-1"
        ),
        "a running focused subagent must be killed even while the root turn runs, got {effects:?}"
    );
    assert!(
        get_agent(&app, id).session.state.is_turn_running(),
        "the root turn must keep running"
    );
    assert!(!get_agent(&app, id).session.state.is_cancelling());
}

/// List `[x]` / KillSubagent on a nested-agent row the coordinator already
/// marked completed (idle child view, row still listed as running) must drop
/// that row from the live list. Sending cancel alone while the row stays is
/// the chrome no-op the operator hits.
#[test]
fn kill_subagent_on_idle_listed_child_drops_live_row() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        let mut info = make_test_subagent("child-1", "sa-1");
        info.attempt.activity_label = Some("Responding".into());
        agent.subagent_sessions.insert("child-1".to_string(), info);
        let mut child = crate::app::agent_view::test_fixtures::make_agent();
        child.session.state = AgentState::Idle;
        agent
            .subagent_views
            .insert("child-1".into(), Box::new(child));
    }
    assert!(
        crate::app::subagent::live_subagent_list(app.agents[&id].subagent_sessions.values())
            .iter()
            .any(|info| info.subagent_id.as_ref() == "sa-1"),
        "setup: completed-but-listed child must still be on the live list"
    );

    let effects = dispatch(Action::KillSubagent("sa-1".into()), &mut app);

    assert!(
        matches!(
            effects.as_slice(),
            [Effect::KillSubagent { subagent_id, .. }] if subagent_id == "sa-1"
        ),
        "chrome kill must still send a real cancel, got {effects:?}"
    );
    assert!(
        crate::app::subagent::live_subagent_list(app.agents[&id].subagent_sessions.values())
            .iter()
            .all(|info| info.subagent_id.as_ref() != "sa-1"),
        "an idle listed nested agent must leave the live list after list [x]"
    );
}

/// A finished focused subagent must NOT swallow the cancel into a kill: the stop falls through to normal root-turn cancellation.
#[test]
fn cancel_turn_in_finished_subagent_view_falls_through_to_root() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        let mut info = make_test_subagent("child-1", "sa-1");
        info.set_finished_for_test(true);
        agent.subagent_sessions.insert("child-1".to_string(), info);
        agent.active_subagent = Some("child-1".into());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(
        matches!(effects.as_slice(), [Effect::CancelTurn { .. }]),
        "a finished subagent must not intercept cancel, got {effects:?}"
    );
}

#[test]
fn cancel_turn_forwards_trigger_hint_to_effect() {
    // The key/mouse producer sets `cancel_trigger_hint` (here the dashboard stop) before dispatching CancelTurn
    // `do_cancel_turn` must forward it onto `Effect::CancelTurn.trigger` (which becomes `_meta.cancelTrigger`) and consume it
    // The Ctrl+C end-to-end test exercises the same path; only the `CancelTrigger` value differs across producers (ctrl_c/mouse/dashboard_stop)
    use crate::app::actions::CancelTrigger;
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.cancel_trigger_hint = Some(CancelTrigger::DashboardStop);
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            trigger: Some(CancelTrigger::DashboardStop),
            ..
        }
    ));
    // One-shot: consumed when the cancel is built.
    assert_eq!(get_agent(&app, id).cancel_trigger_hint, None);
}

#[test]
fn cancel_turn_without_trigger_hint_sends_none() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn { trigger: None, .. }
    ));
}

#[test]
fn lost_cancel_is_resent_while_still_cancelling() {
    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::CANCEL_RESEND_GRACE;
    use crate::app::dispatch::reconcile_overdue_cancels;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.cancel_trigger_hint = Some(CancelTrigger::Mouse);
    }
    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(matches!(effects.as_slice(), [Effect::CancelTurn { .. }]));
    assert!(get_agent(&app, id).session.state.is_cancelling());

    // Inside the grace: nothing fires.
    assert!(reconcile_overdue_cancels(&mut app).is_none());

    // The cancel is lost in transit (no response ever arrives); age it out.
    app.agents
        .get_mut(&id)
        .unwrap()
        .pending_cancel_resend
        .as_mut()
        .unwrap()
        .sent_at = std::time::Instant::now() - CANCEL_RESEND_GRACE;
    let resent = reconcile_overdue_cancels(&mut app).expect("overdue cancel must re-send");
    assert!(
        matches!(
            resent.as_slice(),
            [Effect::CancelTurn {
                trigger: Some(CancelTrigger::Mouse),
                rewind_prompt_id: None,
                ..
            }]
        ),
        "the resend replays the gesture trigger, got {resent:?}"
    );
    assert_eq!(
        get_agent(&app, id)
            .pending_cancel_resend
            .as_ref()
            .unwrap()
            .attempts,
        2
    );

    // A received `prompt_complete` broadcast proves the cancel landed: the resend stops even though the pane is still cancelling
    // So it can never race the turn-end reconcile and cancel a promoted queued prompt
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.pending_cancel_resend.as_mut().unwrap().sent_at =
            std::time::Instant::now() - CANCEL_RESEND_GRACE;
        agent.pending_turn_end_reconcile = Some(crate::app::agent_view::PendingTurnEnd {
            prompt_id: "p1".into(),
            stop_reason: Some("cancelled".into()),
            agent_result: None,
            cancel_trigger: None,
            cancellation_category: None,
            cancellation_context: None,
            error_kind: None,
            received_at: std::time::Instant::now(),
        });
    }
    assert!(reconcile_overdue_cancels(&mut app).is_none());
    // The record survives, confirmed: the auto-resend is dead, but a manual retry can still read the recorded subagent choice
    assert!(
        get_agent(&app, id)
            .pending_cancel_resend
            .as_ref()
            .unwrap()
            .confirmed
    );
    app.agents.get_mut(&id).unwrap().pending_turn_end_reconcile = None;
    assert!(
        reconcile_overdue_cancels(&mut app).is_none(),
        "a confirmed record keeps the auto-resend off after the window closes"
    );

    // Turn resolved: the marker clears and nothing more fires.
    app.agents.get_mut(&id).unwrap().session.state = AgentState::Idle;
    assert!(reconcile_overdue_cancels(&mut app).is_none());
    assert!(get_agent(&app, id).pending_cancel_resend.is_none());
}

#[test]
fn cancel_retry_reuses_recorded_subagent_choice() {
    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::reconcile_overdue_cancels;
    use crate::views::modal::CancelTurnChoice;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.cancel_trigger_hint = Some(CancelTrigger::CtrlC);
    }

    let effects = dispatch(
        Action::CancelTurnChoice(CancelTurnChoice::ContinueToRun),
        &mut app,
    );
    assert!(matches!(
        effects.as_slice(),
        [Effect::CancelTurn {
            cancel_subagents: false,
            ..
        }]
    ));

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                cancel_subagents: false,
                ..
            }]
        ),
        "the retry must not escalate past the one-shot choice, got {effects:?}"
    );

    // The turn-end broadcast stops the auto-resend; a retry after it must still reuse the recorded choice instead of escalating
    app.agents.get_mut(&id).unwrap().pending_turn_end_reconcile =
        Some(crate::app::agent_view::PendingTurnEnd {
            prompt_id: "p1".into(),
            stop_reason: Some("cancelled".into()),
            agent_result: None,
            cancel_trigger: None,
            cancellation_category: None,
            cancellation_context: None,
            error_kind: None,
            received_at: std::time::Instant::now(),
        });
    assert!(reconcile_overdue_cancels(&mut app).is_none());
    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                cancel_subagents: false,
                ..
            }]
        ),
        "a confirmed cancel must not discard the recorded choice, got {effects:?}"
    );
}

#[test]
fn confirmed_stop_retry_does_not_rearm_auto_resend() {
    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::reconcile_overdue_cancels;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.cancel_trigger_hint = Some(CancelTrigger::Mouse);
    }
    assert!(matches!(
        dispatch(Action::CancelTurn, &mut app).as_slice(),
        [Effect::CancelTurn {
            trigger: Some(CancelTrigger::Mouse),
            ..
        }]
    ));

    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.pending_turn_end_reconcile = Some(crate::app::agent_view::PendingTurnEnd {
            prompt_id: "p1".into(),
            stop_reason: Some("cancelled".into()),
            agent_result: None,
            cancel_trigger: None,
            cancellation_category: None,
            cancellation_context: None,
            error_kind: None,
            received_at: std::time::Instant::now(),
        });
    }
    assert!(reconcile_overdue_cancels(&mut app).is_none());
    // Survive moment: the first confirmed stop, before the force-finish retry.
    assert!(
        get_agent(&app, id)
            .pending_cancel_resend
            .as_ref()
            .expect("resend record must survive")
            .confirmed,
        "a confirmed stop keeps the resend record before the force-finish retry"
    );

    // Gesture retry (hint set, as `[stop]` / Esc do). This force-finish drops the record.
    app.agents.get_mut(&id).unwrap().cancel_trigger_hint = Some(CancelTrigger::Mouse);
    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                trigger: Some(CancelTrigger::Mouse),
                ..
            }]
        ),
        "a manual retry still re-sends, got {effects:?}"
    );
    assert!(
        app.agents[&id].session.state.is_idle(),
        "[stop] during Cancelling must finish, got {:?}",
        app.agents[&id].session.state
    );
    assert!(
        app.agents[&id].pending_cancel_resend.is_none(),
        "force-finish must drop the resend record"
    );
    assert!(
        reconcile_overdue_cancels(&mut app).is_none(),
        "auto-resend must stay off after a confirmed gesture retry"
    );
}

#[test]
fn hintless_retry_replays_recorded_trigger() {
    use crate::app::actions::CancelTrigger;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.cancel_trigger_hint = Some(CancelTrigger::DashboardStop);
    }
    assert!(matches!(
        dispatch(Action::CancelTurn, &mut app).as_slice(),
        [Effect::CancelTurn {
            trigger: Some(CancelTrigger::DashboardStop),
            ..
        }]
    ));

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                trigger: Some(CancelTrigger::DashboardStop),
                ..
            }]
        ),
        "a hint-less retry must replay the recorded trigger, got {effects:?}"
    );
}

#[test]
fn cancel_turn_stops_compact_even_with_stale_wake_marker() {
    use crate::app::actions::CancelTrigger;
    use crate::app::agent::AgentCommand;
    use crate::app::agent_view::RunningWakeTurn;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.start_command(AgentCommand::Compact);
        agent.running_wake_turn = Some(RunningWakeTurn {
            prompt_id: "task-completed-bg1".into(),
            cancel_sent: false,
        });
        agent.cancel_trigger_hint = Some(CancelTrigger::DashboardStop);
    }

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(effects.as_slice(), [Effect::CancelTurn { .. }]),
        "compact cancel must emit, got {effects:?}"
    );
    let agent = &get_agent(&app, id);
    assert!(
        matches!(
            agent.session.state,
            AgentState::CommandCancelling {
                command: AgentCommand::Compact,
            }
        ),
        "Esc during /compact must cancel compact, not only the stale wake, got {:?}",
        agent.session.state
    );
}

#[test]
fn cancel_after_local_send_during_wake_does_not_arm_resend() {
    use crate::app::actions::CancelTrigger;
    use crate::app::agent_view::RunningWakeTurn;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.running_wake_turn = Some(RunningWakeTurn {
            prompt_id: "task-completed-bg1".into(),
            cancel_sent: false,
        });
        agent.start_turn_boundary(Some("user-1"));
        agent.session.current_prompt_id = Some("user-1".into());
        agent.cancel_trigger_hint = Some(CancelTrigger::DashboardStop);
    }

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                trigger: Some(CancelTrigger::DashboardStop),
                rewind_prompt_id: None,
                ..
            }]
        ),
        "must still cancel the shell-front wake, got {effects:?}"
    );
    let agent = &get_agent(&app, id);
    assert!(
        agent.session.state.is_turn_running(),
        "the local user turn is queued on the shell, not cancelled"
    );
    assert!(
        agent.pending_cancel_resend.is_none(),
        "auto-resend would cancel the promoted user turn"
    );
    assert!(
        agent
            .running_wake_turn
            .as_ref()
            .is_some_and(|w| w.cancel_sent),
        "the wake marker must record the cancel"
    );
}

#[test]
fn stale_cancel_resend_clears_once_pane_is_idle() {
    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::reconcile_overdue_cancels;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::Idle;
        agent.pending_cancel_resend = Some(crate::app::agent_view::PendingCancelResend {
            prompt_id: None,
            sent_at: std::time::Instant::now(),
            attempts: 3,
            confirmed: true,
            cancel_subagents: false,
            trigger: CancelTrigger::DashboardStop,
        });
    }
    assert!(reconcile_overdue_cancels(&mut app).is_none());
    assert!(
        get_agent(&app, id).pending_cancel_resend.is_none(),
        "reconcile must drop a stale record once nothing is cancelling"
    );
}

#[test]
fn do_cancel_turn_cancels_running_wake_turn() {
    use crate::app::agent_view::RunningWakeTurn;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.running_wake_turn = Some(RunningWakeTurn {
            prompt_id: "task-completed-bg1".into(),
            cancel_sent: false,
        });
    }

    let effects = super::super::turn::do_cancel_turn(
        &mut app,
        true,
        crate::app::cancel_latency::CancelOrigin::UserGesture,
    );
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                cancel_subagents: true,
                rewind_prompt_id: None,
                trigger: None,
                ..
            }]
        ),
        "programmatic cancel must stop a wake turn, got {effects:?}"
    );
    let agent = &get_agent(&app, id);
    assert!(agent.session.state.is_idle());
    assert!(agent.wake_turn_cancelling());
}

#[test]
fn stop_click_cancels_running_wake_turn() {
    use crate::app::actions::CancelTrigger;
    use crate::app::agent_view::RunningWakeTurn;
    use crate::app::dispatch::CANCEL_RESEND_GRACE;
    use crate::app::dispatch::reconcile_overdue_cancels;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.running_wake_turn = Some(RunningWakeTurn {
            prompt_id: "task-completed-bg1".into(),
            cancel_sent: false,
        });
        assert!(
            matches!(agent.wake_display_state(), Some(AgentState::TurnRunning)),
            "a streaming wake turn must offer the running chrome (and [stop])"
        );
        // The mouse handler sets the hint before dispatching CancelTurn.
        agent.cancel_trigger_hint = Some(CancelTrigger::Mouse);
    }

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                trigger: Some(CancelTrigger::Mouse),
                rewind_prompt_id: None,
                ..
            }]
        ),
        "the wake cancel must ride the normal cancel wire, got {effects:?}"
    );
    let agent = &get_agent(&app, id);
    assert!(
        agent.session.state.is_idle(),
        "a wake cancel must not fabricate a local turn"
    );
    assert!(matches!(
        agent.wake_display_state(),
        Some(AgentState::TurnCancelling)
    ));

    // The fire-and-forget cancel is loss-prone: the resend reconcile must stay armed even though the pane never left Idle
    app.agents
        .get_mut(&id)
        .unwrap()
        .pending_cancel_resend
        .as_mut()
        .unwrap()
        .sent_at = std::time::Instant::now() - CANCEL_RESEND_GRACE;
    assert!(reconcile_overdue_cancels(&mut app).is_some());
}

#[test]
fn cancel_turn_leaves_shared_queue_for_agent_to_drain() {
    use crate::app::prompt_queue::QueueEntryWire;
    // Prompts typed while a turn runs live on the server-authoritative shared queue (broadcast to all attached clients)
    // The agent owns the drain: on cancel the FRONT queued prompt runs next (promoted server-side)
    // So the pager must NOT pull it back into the input or mutate the queue locally; the `x.ai/queue/changed` rebroadcast is the source of truth
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.shared_queue = vec![
            QueueEntryWire {
                id: "q1".into(),
                version: 3,
                owner: None,
                last_editor: None,
                kind: "prompt".into(),
                text: "first queued".into(),
                position: 0,
                combined_texts: None,
            },
            QueueEntryWire {
                id: "q2".into(),
                version: 4,
                owner: None,
                last_editor: None,
                kind: "prompt".into(),
                text: "second queued".into(),
                position: 1,
                combined_texts: None,
            },
        ];
        assert!(agent.prompt.text().is_empty());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    // The input box is left untouched: the front queued prompt is NOT pulled back into it (it runs next on the agent instead)
    assert!(
        get_agent(&app, id).prompt.text().is_empty(),
        "cancel must not restore a queued prompt into the input"
    );
    // The local mirror is left intact; the agent's rebroadcast drives the queue, so the pager must not predict the post-cancel order
    let q = &get_agent(&app, id).shared_queue;
    assert_eq!(
        q.len(),
        2,
        "cancel must not mutate the shared queue locally"
    );
    assert_eq!(nth(q, 0).id, "q1");
    assert_eq!(nth(q, 1).id, "q2");
    // A plain CancelTurn is emitted (no queued-prompt id threaded, no separate QueueRemove)
    // The agent tears down the running turn and promotes q1 as the next turn
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::CancelTurn { .. })),
        "must emit CancelTurn, got {effects:?}"
    );
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::QueueRemove { .. })),
        "must NOT emit a separate QueueRemove on cancel"
    );
}

#[test]
fn cancel_turn_with_running_subagents_shows_panel() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    app.agents
        .get_mut(&id)
        .unwrap()
        .subagent_sessions
        .insert("child-1".into(), make_test_subagent("child-1", "sa-1"));

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(effects.is_empty());
    assert!(get_agent(&app, id).cancel_turn_view.is_some());
    assert_eq!(
        get_agent(&app, id)
            .cancel_turn_view
            .as_ref()
            .unwrap()
            .running_count,
        1
    );
    assert!(get_agent(&app, id).session.state.is_turn_running());
}

#[test]
fn cancel_turn_choice_stop_running_sends_cancel_true() {
    use crate::views::modal::CancelTurnChoice;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let effects = dispatch(
        Action::CancelTurnChoice(CancelTurnChoice::StopRunning),
        &mut app,
    );

    assert_eq!(effects.len(), 1);
    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            cancel_subagents: true,
            ..
        }
    ));
    assert!(get_agent(&app, id).session.state.is_cancelling());
}

#[test]
fn cancel_turn_choice_continue_to_run_sends_cancel_false() {
    use crate::views::modal::CancelTurnChoice;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let effects = dispatch(
        Action::CancelTurnChoice(CancelTurnChoice::ContinueToRun),
        &mut app,
    );

    assert_eq!(effects.len(), 1);
    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            cancel_subagents: false,
            ..
        }
    ));
    assert!(get_agent(&app, id).session.state.is_cancelling());
}

#[test]
fn cancel_turn_choice_after_turn_finished_is_noop() {
    use crate::views::modal::CancelTurnChoice;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    assert!(get_agent(&app, id).session.state.is_idle());

    let effects = dispatch(
        Action::CancelTurnChoice(CancelTurnChoice::StopRunning),
        &mut app,
    );

    assert!(effects.is_empty());
    assert!(get_agent(&app, id).session.state.is_idle());
}

#[test]
fn cancel_turn_choice_after_subagents_finished_still_cancels() {
    use crate::views::modal::CancelTurnChoice;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let mut info = make_test_subagent("child-1", "sa-1");
    info.set_finished_for_test(true);
    app.agents
        .get_mut(&id)
        .unwrap()
        .subagent_sessions
        .insert("child-1".into(), info);

    let effects = dispatch(
        Action::CancelTurnChoice(CancelTurnChoice::StopRunning),
        &mut app,
    );

    assert_eq!(effects.len(), 1);
    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            cancel_subagents: true,
            ..
        }
    ));
    assert!(get_agent(&app, id).session.state.is_cancelling());
}

#[test]
fn cancel_turn_double_dispatch_falls_through_when_panel_open() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    app.agents
        .get_mut(&id)
        .unwrap()
        .subagent_sessions
        .insert("child-1".into(), make_test_subagent("child-1", "sa-1"));

    // First CancelTurn shows the panel.
    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(effects.is_empty());
    assert!(get_agent(&app, id).cancel_turn_view.is_some());

    // Second CancelTurn falls through (panel already open) and cancels.
    let effects = dispatch(Action::CancelTurn, &mut app);
    assert_eq!(effects.len(), 1);
    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            cancel_subagents: true,
            ..
        }
    ));
    assert!(get_agent(&app, id).session.state.is_cancelling());
}

#[test]
fn cancel_turn_when_idle_does_nothing() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    assert!(get_agent(&app, id).session.state.is_idle());

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(effects.is_empty());
    assert!(get_agent(&app, id).session.state.is_idle());
}

#[test]
fn cancel_turn_keeps_a_post_turn_plan_review() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    dispatch(Action::SendPrompt("later turn".into()), &mut app);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.plan_mode_active = true;
        agent.post_turn_plan_review = true;
        agent.kept_plan =
            crate::app::agent_view::KeptPlan::kept(Some("# Build it\n".to_owned()), None);
        agent.open_post_turn_plan_review();
        agent
            .plan_approval_view
            .as_mut()
            .expect("review")
            .comments
            .push(crate::views::plan_approval_view::PlanComment {
                id: 1,
                line_range: 1..2,
                text: "keep this".to_owned(),
            });
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    let pav = get_agent(&app, id)
        .plan_approval_view
        .as_ref()
        .expect("post-turn review must survive cancel of a later turn");
    assert_eq!(
        pav.comments.first().map(|comment| comment.text.as_str()),
        Some("keep this")
    );
}

/// An Idle parent with a TurnRunning overlay child must cancel the child session.
#[test]
fn cancel_turn_in_subagent_overlay_cancels_child_while_parent_idle() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-idle-parent";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let child = AgentView::new(child_session, ScrollbackState::new());
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
        assert!(parent.session.state.is_idle());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                session_id,
                cancel_subagents: true,
                rewind_prompt_id: None,
                ..
            }] if session_id.0.as_ref() == child_sid
        ),
        "overlay stop must emit CancelTurn for the child session, got {effects:?}"
    );
    let parent = app.agents.get(&parent_id).unwrap();
    assert!(
        parent.session.state.is_idle(),
        "parent stays Idle; overlay stop is not a parent cancel"
    );
    assert!(parent.cancel_turn_view.is_none());
    let child = parent.subagent_views.get(child_sid).unwrap();
    assert!(
        child.session.state.is_cancelling(),
        "child overlay must show Cancelling"
    );
}

/// Overlay stop cancels the running child and must not open the parent ask panel.
#[test]
fn cancel_turn_in_subagent_overlay_does_not_open_parent_ask_panel() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-running-parent";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let child = AgentView::new(child_session, ScrollbackState::new());
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.session.state = AgentState::TurnRunning;
        parent
            .subagent_sessions
            .insert(child_sid.into(), make_test_subagent(child_sid, "sa-1"));
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                session_id,
                cancel_subagents: true,
                ..
            }] if session_id.0.as_ref() == child_sid
        ),
        "overlay stop must target the child session, got {effects:?}"
    );
    let parent = app.agents.get(&parent_id).unwrap();
    assert!(
        parent.cancel_turn_view.is_none(),
        "ask panel on the parent is unreachable under the overlay"
    );
    assert!(
        parent.session.state.is_turn_running(),
        "parent turn is not the cancel target"
    );
    assert!(
        parent
            .subagent_views
            .get(child_sid)
            .unwrap()
            .session
            .state
            .is_cancelling()
    );
}

/// No overlay: a running subagent still opens the parent ask panel.
#[test]
fn cancel_turn_without_overlay_still_shows_subagent_ask_panel() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-not-focused";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let child = AgentView::new(child_session, ScrollbackState::new());
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.session.state = AgentState::TurnRunning;
        parent
            .subagent_sessions
            .insert(child_sid.into(), make_test_subagent(child_sid, "sa-1"));
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = None;
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(effects.is_empty());
    let parent = app.agents.get(&parent_id).unwrap();
    assert!(parent.cancel_turn_view.is_some());
    assert!(parent.session.state.is_turn_running());
    assert!(
        parent
            .subagent_views
            .get(child_sid)
            .unwrap()
            .session
            .state
            .is_turn_running(),
        "unfocused child must not be cancelled"
    );
}

/// Second `[stop]` while the overlay child is already Cancelling must re-send.
#[test]
fn cancel_turn_in_subagent_overlay_retries_when_child_already_cancelling() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-retry";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let child = AgentView::new(child_session, ScrollbackState::new());
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
    }

    let first = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            first.as_slice(),
            [Effect::CancelTurn { session_id, .. }] if session_id.0.as_ref() == child_sid
        ),
        "first overlay stop must cancel the child, got {first:?}"
    );

    let retry = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            retry.as_slice(),
            [Effect::CancelTurn {
                session_id,
                cancel_subagents: true,
                rewind_prompt_id: None,
                ..
            }] if session_id.0.as_ref() == child_sid
        ),
        "second overlay stop must re-send child CancelTurn, got {retry:?}"
    );
    let parent = app.agents.get(&parent_id).unwrap();
    assert!(parent.session.state.is_idle());
    assert!(
        parent
            .subagent_views
            .get(child_sid)
            .unwrap()
            .session
            .state
            .is_idle(),
        "second overlay [stop] must finish Cancelling, not sit"
    );
}

/// An Idle parent with a cancelling overlay child must keep Fast ticks for resend.
#[test]
fn tick_demand_fast_for_idle_parent_with_cancelling_overlay_child() {
    use crate::app::app_view::TickDemand;

    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-tick-demand";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let mut child = AgentView::new(child_session, ScrollbackState::new());
    child.cancel_trigger_hint = Some(crate::app::actions::CancelTrigger::Mouse);
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
        assert!(parent.session.state.is_idle());
    }
    assert_eq!(app.tick_demand(), TickDemand::None, "idle overlay parks");

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(effects.as_slice(), [Effect::CancelTurn { .. }]),
        "overlay stop must cancel the child, got {effects:?}"
    );
    assert_eq!(
        app.tick_demand(),
        TickDemand::Fast,
        "idle parent with a cancelling child must not park before resend grace"
    );
}

/// Overlay stop sends cancel_subagents true even when always_continue is set.
#[test]
fn cancel_turn_in_subagent_overlay_ignores_always_continue_pref() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-always-continue";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let mut child = AgentView::new(child_session, ScrollbackState::new());
    child.cancel_subagents_preference = Some(false);
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.cancel_subagents_preference = Some(false);
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
    }
    app.current_ui.cancel_subagents_on_turn_cancel = Some("always_continue".into());

    let effects = dispatch(Action::CancelTurn, &mut app);

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                session_id,
                cancel_subagents: true,
                ..
            }] if session_id.0.as_ref() == child_sid
        ),
        "overlay stop must ignore always_continue, got {effects:?}"
    );
}

/// Dangling active_subagent is not an overlay; parent ask-panel still opens.
#[test]
fn cancel_turn_with_stale_active_subagent_still_shows_ask_panel() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.session.state = AgentState::TurnRunning;
        parent
            .subagent_sessions
            .insert("child-1".into(), make_test_subagent("child-1", "sa-1"));
        parent.active_subagent = Some("stale-sid".into());
    }
    app.current_ui.cancel_subagents_on_turn_cancel = Some("always_continue".into());

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(effects.is_empty());
    let parent = app.agents.get(&parent_id).unwrap();
    assert!(parent.cancel_turn_view.is_some());
    assert!(parent.session.state.is_turn_running());
}

/// Overlay child with no session_id: no wire cancel and no local Cancelling.
#[test]
fn cancel_turn_in_subagent_overlay_without_session_id_is_noop() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-no-sid";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    child_session.session_id = None;
    let child = AgentView::new(child_session, ScrollbackState::new());
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(effects.is_empty());
    let parent = app.agents.get(&parent_id).unwrap();
    assert!(
        parent
            .subagent_views
            .get(child_sid)
            .unwrap()
            .session
            .state
            .is_turn_running(),
        "must not flip to Cancelling when there is no session to cancel"
    );
}

#[test]
fn reconcile_overdue_cancels_resends_for_overlay_child() {
    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::CANCEL_RESEND_GRACE;
    use crate::app::dispatch::reconcile_overdue_cancels;

    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-resend";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let mut child = AgentView::new(child_session, ScrollbackState::new());
    child.cancel_trigger_hint = Some(CancelTrigger::Mouse);
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(matches!(effects.as_slice(), [Effect::CancelTurn { .. }]));
    assert!(reconcile_overdue_cancels(&mut app).is_none());

    app.agents
        .get_mut(&parent_id)
        .unwrap()
        .subagent_views
        .get_mut(child_sid)
        .unwrap()
        .pending_cancel_resend
        .as_mut()
        .unwrap()
        .sent_at = std::time::Instant::now() - CANCEL_RESEND_GRACE;

    let resent = reconcile_overdue_cancels(&mut app).expect("child overdue cancel must re-send");
    assert!(
        matches!(
            resent.as_slice(),
            [Effect::CancelTurn {
                session_id,
                trigger: Some(CancelTrigger::Mouse),
                rewind_prompt_id: None,
                ..
            }] if session_id.0.as_ref() == child_sid
        ),
        "auto-resend must target the child session, got {resent:?}"
    );
}

/// After the resend cap, cancel of a plan-mode / overlay turn must finish
/// in a bounded way. `Cancelling…` must not sit a minute-plus.
#[test]
fn cancel_resend_cap_finishes_cancelling_overlay_turn() {
    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::CANCEL_RESEND_GRACE;
    use crate::app::dispatch::reconcile_overdue_cancels;
    use crate::app::dispatch::reconcile_overdue_turn_ends;
    use crate::app::dispatch::turn::CANCEL_RESEND_MAX_ATTEMPTS;

    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-overlay-force-finish";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    child_session.current_prompt_id = Some("pid-plan-cancel".into());
    let mut child = AgentView::new(child_session, ScrollbackState::new());
    child.cancel_trigger_hint = Some(CancelTrigger::Mouse);
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent
            .subagent_views
            .insert(child_sid.to_string(), Box::new(child));
        parent.active_subagent = Some(child_sid.to_string());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(matches!(effects.as_slice(), [Effect::CancelTurn { .. }]));
    {
        let child = app
            .agents
            .get_mut(&parent_id)
            .unwrap()
            .subagent_views
            .get_mut(child_sid)
            .unwrap();
        let pending = child.pending_cancel_resend.as_mut().unwrap();
        pending.attempts = CANCEL_RESEND_MAX_ATTEMPTS;
        pending.sent_at = std::time::Instant::now() - CANCEL_RESEND_GRACE;
    }

    assert!(
        reconcile_overdue_cancels(&mut app).is_none(),
        "the cap must not keep resending"
    );
    let fired = reconcile_overdue_turn_ends(&mut app);
    assert!(
        fired.is_some(),
        "resend cap must arm a turn-end finish for the overlay child"
    );
    let child = app
        .agents
        .get(&parent_id)
        .unwrap()
        .subagent_views
        .get(child_sid)
        .unwrap();
    assert!(
        child.session.state.is_idle(),
        "overlay cancel must leave Cancelling, got {:?}",
        child.session.state
    );
}

/// Operator 2026-09-02: cancel of a plan-mode turn with a live queue row
/// must not leave Cancelling after the cancel path returns.
#[test]
fn cancel_plan_mode_turn_with_queue_row_does_not_leave_cancelling_after_cancel_returns() {
    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::CANCEL_RESEND_GRACE;
    use crate::app::dispatch::reconcile_overdue_cancels;
    use crate::app::dispatch::reconcile_overdue_turn_ends;
    use crate::app::dispatch::turn::CANCEL_RESEND_MAX_ATTEMPTS;
    use crate::app::prompt_queue::QueueEntryWire;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.plan_mode_active = true;
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("plan-turn".into());
        agent.cancel_trigger_hint = Some(CancelTrigger::Mouse);
        agent.shared_queue = vec![QueueEntryWire {
            id: "q1".into(),
            version: 1,
            owner: None,
            last_editor: None,
            kind: "prompt".into(),
            text: "LKG grok-oss PR 51".into(),
            position: 0,
            combined_texts: None,
        }];
    }

    let first = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(first.as_slice(), [Effect::CancelTurn { .. }]),
        "first cancel must fly, got {first:?}"
    );
    assert!(
        app.agents[&id].session.state.is_cancelling(),
        "first cancel starts Cancelling"
    );

    // Queue promotion changed the live prompt id while the pane stayed
    // Cancelling. That mismatch used to skip turn-end reconcile forever.
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.current_prompt_id = Some("q1".into());
        let pending = agent.pending_cancel_resend.as_mut().unwrap();
        pending.attempts = CANCEL_RESEND_MAX_ATTEMPTS;
        pending.sent_at = std::time::Instant::now() - CANCEL_RESEND_GRACE;
    }
    assert!(
        reconcile_overdue_cancels(&mut app).is_none(),
        "the cap must arm turn-end, not keep resending"
    );
    let fired = reconcile_overdue_turn_ends(&mut app);
    assert!(
        fired.is_some(),
        "cancel path must finish after the resend cap even when queue #1 changed the prompt id"
    );
    assert!(
        !app.agents[&id].session.state.is_cancelling(),
        "plan-mode cancel with a live queue row must not leave Cancelling, got {:?}",
        app.agents[&id].session.state
    );
}

/// `[stop]` during Cancelling must finish cancel, not sit.
#[test]
fn stop_during_cancelling_finishes_cancel() {
    use crate::app::actions::CancelTrigger;
    use crate::app::prompt_queue::QueueEntryWire;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.plan_mode_active = true;
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("plan-turn".into());
        agent.cancel_trigger_hint = Some(CancelTrigger::Mouse);
        agent.shared_queue = vec![QueueEntryWire {
            id: "q1".into(),
            version: 1,
            owner: None,
            last_editor: None,
            kind: "prompt".into(),
            text: "queued #1".into(),
            position: 0,
            combined_texts: None,
        }];
    }
    assert!(matches!(
        dispatch(Action::CancelTurn, &mut app).as_slice(),
        [Effect::CancelTurn { .. }]
    ));
    assert!(app.agents[&id].session.state.is_cancelling());

    app.agents.get_mut(&id).unwrap().cancel_trigger_hint = Some(CancelTrigger::Mouse);
    let retry = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(retry.as_slice(), [Effect::CancelTurn { .. }]),
        "[stop] during Cancelling must still send cancel, got {retry:?}"
    );
    assert!(
        app.agents[&id].session.state.is_idle(),
        "[stop] during Cancelling must finish, got {:?}",
        app.agents[&id].session.state
    );
    assert_eq!(app.agents[&id].shared_queue.len(), 1);

    let agent = app.agents.get_mut(&id).unwrap();
    let registry = crate::actions::ActionRegistry::defaults();
    let _ = agent.handle_input(
        &crossterm::event::Event::Key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('h'),
            crossterm::event::KeyModifiers::NONE,
        )),
        &registry,
    );
    assert_eq!(
        agent.prompt.text(),
        "h",
        "after cancel completes the Human box must take typing"
    );
}

/// Named contract: cancel recovery must not sit a minute-plus.
///
/// First CancelTurn still enters Cancelling so lost-wire resend can run.
/// The bound is resend cap plus turn-end grace (seconds). Dispatch and
/// reconcile must not sleep that bound. A second `[stop]` force-finishes
/// immediately. Do not raise the grace into minutes.
#[test]
fn cancel_does_not_wait_minutes() {
    use std::time::{Duration, Instant};

    use crate::app::actions::CancelTrigger;
    use crate::app::dispatch::CANCEL_RESEND_GRACE;
    use crate::app::dispatch::TURN_END_RECONCILE_GRACE;
    use crate::app::dispatch::reconcile_overdue_cancels;
    use crate::app::dispatch::reconcile_overdue_turn_ends;
    use crate::app::dispatch::turn::CANCEL_RESEND_MAX_ATTEMPTS;
    use crate::app::prompt_queue::QueueEntryWire;

    let bound = CANCEL_RESEND_GRACE.saturating_mul(u32::from(CANCEL_RESEND_MAX_ATTEMPTS))
        + TURN_END_RECONCILE_GRACE;
    assert!(
        bound < Duration::from_secs(60),
        "cancel recovery must not wait minutes, bound={bound:?}"
    );

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("live-turn".into());
        agent.cancel_trigger_hint = Some(CancelTrigger::Mouse);
        agent.shared_queue = vec![QueueEntryWire {
            id: "q1".into(),
            version: 1,
            owner: None,
            last_editor: None,
            kind: "prompt".into(),
            text: "queued #1".into(),
            position: 0,
            combined_texts: None,
        }];
    }

    let started = Instant::now();
    assert!(matches!(
        dispatch(Action::CancelTurn, &mut app).as_slice(),
        [Effect::CancelTurn { .. }]
    ));
    {
        let agent = app.agents.get_mut(&id).unwrap();
        let pending = agent
            .pending_cancel_resend
            .as_mut()
            .expect("first cancel must arm resend so the cap can finish");
        pending.attempts = CANCEL_RESEND_MAX_ATTEMPTS;
        pending.sent_at = Instant::now() - CANCEL_RESEND_GRACE;
    }
    assert!(
        reconcile_overdue_cancels(&mut app).is_none(),
        "the cap must arm turn-end, not keep resending"
    );
    assert!(
        reconcile_overdue_turn_ends(&mut app).is_some(),
        "resend cap must finish Cancelling without waiting a minute"
    );
    assert!(
        !app.agents[&id].session.state.is_cancelling(),
        "cancel must not leave Cancelling after the cap, got {:?}",
        app.agents[&id].session.state
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the cancel path must not sleep the grace; elapsed={:?}",
        started.elapsed()
    );
}

/// Idle parent with no overlay must not cancel a background running child view.
#[test]
fn cancel_turn_without_overlay_while_idle_is_noop_even_with_running_child() {
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-background-running";
    let mut child_session = make_test_agent_session(&app, AgentId(1), child_sid);
    child_session.state = AgentState::TurnRunning;
    let child = AgentView::new(child_session, ScrollbackState::new());
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.insert_test_child(child_sid.to_string(), Box::new(child));
        parent.active_subagent = None;
        assert!(parent.session.state.is_idle());
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(effects.is_empty());
    let parent = app.agents.get(&parent_id).unwrap();
    assert!(parent.session.state.is_idle());
    assert!(
        parent
            .subagent_views
            .get(child_sid)
            .unwrap()
            .session
            .state
            .is_turn_running()
    );
}

#[test]
fn cancel_turn_when_already_cancelling_resends_cancel() {
    // A cancel that was sent but never resolved (lost notification or lost turn-end response) used to make every further Esc a silent no-op
    // That permanently stranded the pane on "Cancelling…". Cancelling again must RE-SEND the (idempotent) cancel instead.
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnCancelling;

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(
        matches!(
            effects.as_slice(),
            [Effect::CancelTurn {
                cancel_subagents: true,
                ..
            }]
        ),
        "cancel while cancelling must re-send the cancel, got {effects:?}"
    );
    assert!(get_agent(&app, id).session.state.is_cancelling());
}

#[test]
fn cancel_turn_retry_honors_subagent_preference() {
    // The retry skips the subagent panel (the choice was already made on the first cancel) but must reuse the remembered preference
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnCancelling;
        agent.cancel_subagents_preference = Some(false);
    }

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert!(matches!(
        effects.as_slice(),
        [Effect::CancelTurn {
            cancel_subagents: false,
            ..
        }]
    ));
}

/// The latched-cancel deadlock: the cancel is sent, the state becomes `TurnCancelling`, then the turn's PromptResponse RPC is lost.
/// Nothing can ever exit the state, so the armed broadcast marker must finish the turn after the grace window.
#[test]
fn reconcile_finishes_cancelling_turn_after_grace() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnCancelling;
        agent.session.current_prompt_id = Some("pid-stuck".into());
    }
    arm_reconcile(
        &mut app,
        id,
        "pid-stuck",
        "cancelled",
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);

    assert!(fired.is_some(), "an overdue marker must fire the reconcile");
    let agent = &get_agent(&app, id);
    assert!(
        agent.session.state.is_idle(),
        "reconcile must exit TurnCancelling"
    );
    assert!(agent.session.current_prompt_id.is_none());
    assert!(agent.pending_turn_end_reconcile.is_none());
    let has_cancelled_marker = (0..agent.scrollback.len()).any(|i| {
        matches!(
            agent.scrollback.entry(i).map(|e| &e.block),
            Some(RenderBlock::SessionEvent(ev))
                if matches!(ev.event, SessionEvent::TurnCancelled { .. })
        )
    });
    assert!(
        has_cancelled_marker,
        "reconcile must surface the 'Turn cancelled' marker"
    );
}

/// The tick-arm reconcile drains the queue outside any dispatched action; the flush that follows it in
/// the event loop must deliver a queued image's read failure on the active view and request a redraw.
#[test]
fn reconcile_drain_notice_is_flushed_from_the_tick_arm() {
    use crate::app::dispatch::tests::enqueue_local;

    let dir = tempfile::tempdir().unwrap();
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("pid-stuck".into());
    }
    enqueue_local(&mut app, id, "look at [Image #2]");
    {
        let mut image = crate::app::agent_view::test_fixtures::test_pasted_image();
        image.display_number = 2;
        image.encoded_bytes = None;
        image.session_image_path = Some(dir.path().join("gone.png"));
        app.agents
            .get_mut(&id)
            .unwrap()
            .session
            .pending_prompts
            .back_mut()
            .unwrap()
            .images = vec![image];
    }
    arm_reconcile(
        &mut app,
        id,
        "pid-stuck",
        "end_turn",
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);
    let shown = app.flush_image_notices_if_root();

    assert!(
        fired.is_some_and(|effects| effects
            .iter()
            .any(|e| matches!(e, Effect::SendPromptBlocks { .. }))),
        "the reconcile must drain the queued prompt"
    );
    assert!(shown, "the flush must report the visible change");
    assert_eq!(
        get_agent(&app, id)
            .toast
            .as_ref()
            .map(|(message, _)| message.as_str()),
        Some("Image #2 couldn't be read — not sent")
    );
}

#[test]
fn reconcile_clears_stale_execute_plan_id() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("pid-stuck".into());
        agent.set_execute_plan_prompt("pid-stuck");
    }
    arm_reconcile(
        &mut app,
        id,
        "pid-stuck",
        "end_turn",
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);
    assert!(fired.is_some(), "an overdue marker must fire the reconcile");
    let agent = &get_agent(&app, id);
    assert!(
        agent.execute_plan.is_none(),
        "lost PromptResponse must not leave execute_plan_prompt_id blocking review"
    );
}

/// A lost-RPC reconcile for a send-now cancel (`_meta.cancelTrigger: "send_now"`) pushes no marker.
#[test]
fn reconcile_suppresses_send_now_cancel_marker() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("pid-stuck".into());
    }
    arm_reconcile_with_trigger(
        &mut app,
        id,
        "pid-stuck",
        "cancelled",
        Some("send_now"),
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);

    assert!(fired.is_some(), "the overdue reconcile must still fire");
    let agent = &get_agent(&app, id);
    assert!(agent.session.state.is_idle(), "the turn still finishes");
    let has_marker = (0..agent.scrollback.len()).any(|i| {
        matches!(
            agent.scrollback.entry(i).map(|e| &e.block),
            Some(RenderBlock::SessionEvent(ev))
                if matches!(
                    ev.event,
                    SessionEvent::TurnCancelled { .. } | SessionEvent::TurnCompleted { .. }
                )
        )
    });
    assert!(
        !has_marker,
        "a send-now cancel reconcile must not push a cancelled (or substitute \
         completed) marker"
    );
}

/// A lost-RPC reconcile for a hook-denied cancel consumes the parked `cancellationCategory`.
/// It renders the blocked-by-a-hook marker, not "cancelled by user".
#[test]
fn reconcile_renders_hook_denied_marker_from_parked_category() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("pid-stuck".into());
    }
    arm_reconcile_with_meta(
        &mut app,
        id,
        "pid-stuck",
        "cancelled",
        None,
        Some(crate::app::turn_completion::HOOK_DENIED_CATEGORY),
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);

    assert!(fired.is_some(), "the overdue reconcile must fire");
    let agent = &get_agent(&app, id);
    assert!(agent.session.state.is_idle());
    let has_blocked_marker = (0..agent.scrollback.len()).any(|i| {
        matches!(
            agent.scrollback.entry(i).map(|e| &e.block),
            Some(RenderBlock::SessionEvent(ev))
                if matches!(ev.event, SessionEvent::TurnBlockedByHook { .. })
        )
    });
    assert!(
        has_blocked_marker,
        "the reconcile must surface the blocked-by-a-hook marker"
    );
}

/// Older-shell fallback on the reconcile rail: no wire trigger, armed expectation.
#[test]
fn reconcile_suppresses_expected_send_now_cancel_without_wire_trigger() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("pid-stuck".into());
        agent.expect_send_now_cancel = Some("p-next".into());
    }
    arm_reconcile(
        &mut app,
        id,
        "pid-stuck",
        "cancelled",
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);

    assert!(fired.is_some());
    let agent = &get_agent(&app, id);
    let has_cancelled = (0..agent.scrollback.len()).any(|i| {
        matches!(
            agent.scrollback.entry(i).map(|e| &e.block),
            Some(RenderBlock::SessionEvent(ev))
                if matches!(ev.event, SessionEvent::TurnCancelled { .. })
        )
    });
    assert!(!has_cancelled, "expected send-now cancel renders no marker");
    assert!(
        agent.expect_send_now_cancel.is_none(),
        "the expectation is consumed by the reconcile"
    );
}

#[test]
fn reconcile_waits_for_grace_window() {
    // A freshly-armed marker means the RPC response may still be in flight (healthy path: it lands milliseconds after the broadcast)
    // Do not touch the turn yet
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnCancelling;
        agent.session.current_prompt_id = Some("pid-stuck".into());
    }
    arm_reconcile(
        &mut app,
        id,
        "pid-stuck",
        "cancelled",
        std::time::Duration::ZERO,
    );

    let fired = reconcile_overdue_turn_ends(&mut app);

    assert!(fired.is_none());
    let agent = &get_agent(&app, id);
    assert!(agent.session.state.is_cancelling());
    assert!(
        agent.pending_turn_end_reconcile.is_some(),
        "marker must stay armed until grace expires"
    );
}

#[test]
fn reconcile_drops_stale_marker_when_turn_already_resolved() {
    // The normal path won the race (PromptResponse finished the turn, or a new turn was adopted)
    // The marker is stale and must be dropped without touching state or pushing a marker
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    let scrollback_before = get_agent(&app, id).scrollback.len();
    arm_reconcile(
        &mut app,
        id,
        "pid-old",
        "end_turn",
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);

    assert!(fired.is_none(), "stale marker must not fire");
    let agent = &get_agent(&app, id);
    assert!(agent.session.state.is_idle());
    assert!(agent.pending_turn_end_reconcile.is_none());
    assert_eq!(agent.scrollback.len(), scrollback_before);
}

#[test]
fn reconcile_applies_stashed_running_adoption() {
    // The failing sequence: a queued prompt was promoted server-side while the cancelled turn's response was lost
    // The reconcile must hand the pane to the promoted prompt (turn-start shim), not strand it Idle
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnCancelling;
        agent.session.current_prompt_id = Some("pid-stuck".into());
    }
    // The leader's running_prompt_id broadcast arrived mid-teardown and was stashed (same as the PromptResponse path)
    app.pending_running_adoptions.insert(
        id,
        crate::app::acp_handler::PendingRunningAdoption {
            prompt_id: "pid-next".into(),
            text: Some("queued prompt".into()),
            combined_texts: None,
            kind: "prompt".into(),
            turn_ended: false,
        },
    );
    arm_reconcile(
        &mut app,
        id,
        "pid-stuck",
        "cancelled",
        TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1),
    );

    let fired = reconcile_overdue_turn_ends(&mut app);

    assert!(fired.is_some());
    let agent = &get_agent(&app, id);
    assert_eq!(
        agent.session.current_prompt_id.as_deref(),
        Some("pid-next"),
        "the stashed adoption must be applied after the reconcile"
    );
    assert!(
        matches!(agent.session.state, AgentState::TurnRunning),
        "the promoted prompt is the new running turn"
    );
    assert!(!app.pending_running_adoptions.contains_key(&id));
}

/// The reconcile rail's `stop_reason == "error"` arm formats the raw agent_result.
/// It skips the marker when a dedicated banner already explains the failure.
#[test]
fn reconcile_error_formats_marker_and_defers_to_banner() {
    fn run(with_banner: bool) -> Option<String> {
        let mut app = test_app_with_agent();
        let id = AgentId(0);
        {
            let agent = app.agents.get_mut(&id).unwrap();
            agent.session.state = AgentState::TurnRunning;
            agent.session.current_prompt_id = Some("pid-stuck".into());
            if with_banner {
                agent.scrollback.push_block(RenderBlock::session_event(
                    SessionEvent::RequestFailed {
                        status: Some(500),
                        headline: "Server error (500)".into(),
                        detail: String::new(),
                    },
                ));
            }
            agent.pending_turn_end_reconcile = Some(crate::app::agent_view::PendingTurnEnd {
                prompt_id: "pid-stuck".into(),
                stop_reason: Some("error".into()),
                agent_result: Some("boom".into()),
                cancel_trigger: None,
                cancellation_category: None,
                cancellation_context: None,
                error_kind: None,
                received_at: std::time::Instant::now()
                    - (TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1)),
            });
        }
        let fired = reconcile_overdue_turn_ends(&mut app);
        assert!(
            fired.is_some(),
            "the overdue reconcile must finish the turn"
        );
        let agent = &get_agent(&app, id);
        (0..agent.scrollback.len()).find_map(|i| {
            match agent.scrollback.entry(i).map(|e| &e.block) {
                Some(RenderBlock::SessionEvent(ev)) => match &ev.event {
                    SessionEvent::TurnFailed { error, .. } => Some(error.clone()),
                    _ => None,
                },
                _ => None,
            }
        })
    }

    assert_eq!(
        run(false).as_deref(),
        Some("Request failed: boom. Try sending again."),
        "the raw agent_result must render as a formatted marker"
    );
    assert_eq!(
        run(true),
        None,
        "a dedicated banner must suppress the reconcile's TurnFailed marker"
    );
}

/// The typed kind survives the full lost-RPC path: the driver's live terminal signal arms the reconcile (the stash).
/// The overdue sweep then renders the truncation copy from it.
#[test]
fn reconcile_error_kind_renders_truncation_copy() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("pid-stuck".into());
        let outcome = crate::app::turn_completion::finalize_turn_from_terminal(
            agent,
            "sess",
            crate::app::turn_completion::TerminalSignal {
                prompt_id: Some("pid-stuck"),
                stop_reason: Some("error"),
                agent_result: Some("turn ended early"),
                error_kind: Some(crate::app::error_display::WireErrorType::MaxTokensTruncation),
                ..Default::default()
            },
        );
        assert!(matches!(
            outcome,
            crate::app::turn_completion::TerminalApply::ReconcileArmed
        ));
        // Backdate past the grace window so the sweep fires now.
        agent
            .pending_turn_end_reconcile
            .as_mut()
            .unwrap()
            .received_at = std::time::Instant::now()
            - (TURN_END_RECONCILE_GRACE + std::time::Duration::from_secs(1));
    }
    assert!(
        reconcile_overdue_turn_ends(&mut app).is_some(),
        "the overdue reconcile must finish the turn"
    );
    let agent = &get_agent(&app, id);
    let marker = (0..agent.scrollback.len()).find_map(|i| {
        match agent.scrollback.entry(i).map(|e| &e.block) {
            Some(RenderBlock::SessionEvent(ev)) => match &ev.event {
                SessionEvent::TurnFailed { error, .. } => Some(error.clone()),
                _ => None,
            },
            _ => None,
        }
    });
    assert_eq!(
        marker.as_deref(),
        Some("Response truncated: turn ended early")
    );
}

#[test]
fn always_stop_preference_skips_panel() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    app.agents.get_mut(&id).unwrap().cancel_subagents_preference = Some(true);
    app.agents
        .get_mut(&id)
        .unwrap()
        .subagent_sessions
        .insert("child-1".into(), make_test_subagent("child-1", "sa-1"));

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert_eq!(effects.len(), 1);
    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            cancel_subagents: true,
            ..
        }
    ));
    assert!(get_agent(&app, id).cancel_turn_view.is_none());
}

#[test]
fn always_continue_preference_skips_panel() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    app.agents.get_mut(&id).unwrap().cancel_subagents_preference = Some(false);
    app.agents
        .get_mut(&id)
        .unwrap()
        .subagent_sessions
        .insert("child-1".into(), make_test_subagent("child-1", "sa-1"));

    let effects = dispatch(Action::CancelTurn, &mut app);

    assert_eq!(effects.len(), 1);
    assert!(matches!(
        nth(&effects, 0),
        Effect::CancelTurn {
            cancel_subagents: false,
            ..
        }
    ));
    assert!(get_agent(&app, id).cancel_turn_view.is_none());
}

#[test]
fn always_stop_choice_sets_preference() {
    use crate::views::modal::CancelTurnChoice;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let effects = dispatch(
        Action::CancelTurnChoice(CancelTurnChoice::AlwaysStop),
        &mut app,
    );

    assert_eq!(get_agent(&app, id).cancel_subagents_preference, Some(true));
    assert_eq!(
        app.current_ui.cancel_subagents_on_turn_cancel.as_deref(),
        Some("always_stop")
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::PersistSetting {
            key: "cancel_subagents_on_turn_cancel",
            value: crate::settings::SettingValue::Enum("always_stop"),
            ..
        }
    )));
}

#[test]
fn always_continue_choice_sets_preference() {
    use crate::views::modal::CancelTurnChoice;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let effects = dispatch(
        Action::CancelTurnChoice(CancelTurnChoice::AlwaysContinue),
        &mut app,
    );

    assert_eq!(get_agent(&app, id).cancel_subagents_preference, Some(false));
    assert_eq!(
        app.current_ui.cancel_subagents_on_turn_cancel.as_deref(),
        Some("always_continue")
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        Effect::PersistSetting {
            key: "cancel_subagents_on_turn_cancel",
            value: crate::settings::SettingValue::Enum("always_continue"),
            ..
        }
    )));
}

#[test]
fn prompt_response_clears_cancel_turn_panel() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    app.agents.get_mut(&id).unwrap().turn_started_at = Some(std::time::Instant::now());
    app.agents.get_mut(&id).unwrap().cancel_turn_view =
        Some(crate::views::modal::CancelTurnViewState {
            active_idx: 0,
            running_count: 2,
        });

    dispatch(
        Action::TaskComplete(TaskResult::PromptResponse {
            agent_id: id,
            result: Ok(acp::PromptResponse::new(acp::StopReason::EndTurn)),
            http_status: None,
            prompt_id: None,
        }),
        &mut app,
    );

    assert!(get_agent(&app, id).cancel_turn_view.is_none());
    assert!(get_agent(&app, id).session.state.is_idle());
}

#[test]
fn cancel_after_first_activity_does_not_restore() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);

    dispatch(Action::SendPrompt("keep me".into()), &mut app);
    assert!(get_agent(&app, id).session.in_flight_prompt.is_some());
    // Simulate that the server emitted activity (the acp_handler clear-on-first-activity hook would have cleared this)
    app.agents.get_mut(&id).unwrap().session.in_flight_prompt = None;

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert_eq!(effects.len(), 1);
    assert!(matches!(nth(&effects, 0), Effect::CancelTurn { .. }));

    // Prompt was NOT restored; user-prompt block stays; state is the normal TurnCancelling (not the rewind-Idle)
    assert!(get_agent(&app, id).prompt.text().is_empty());
    assert_eq!(get_agent(&app, id).scrollback.len(), 1);
    assert!(get_agent(&app, id).session.state.is_cancelling());

    // PromptResponse arrives: the TurnCancelled banner is pushed
    dispatch(
        Action::TaskComplete(TaskResult::PromptResponse {
            agent_id: id,
            result: Ok(acp::PromptResponse::new(acp::StopReason::Cancelled)),
            http_status: None,
            prompt_id: None,
        }),
        &mut app,
    );
    // The user_prompt block and the TurnCancelled banner
    assert_eq!(get_agent(&app, id).scrollback.len(), 2);
}

/// Ctrl+C rewind of a locally-drained combined turn must remove *every* per-segment user bubble (not just the last) and restore the joined text.
#[test]
fn cancel_rewind_removes_all_combined_segment_blocks() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    let (first_id, last_id) = {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("p-combo".into());
        // One bubble per original follow-up, as a combined drain paints them.
        let first_id = agent
            .scrollback
            .push_block(RenderBlock::user_prompt("first"));
        let last_id = agent
            .scrollback
            .push_block(RenderBlock::user_prompt("second"));
        agent.session.in_flight_prompt = Some(crate::app::agent::InFlightPrompt {
            text: "first\n\nsecond".into(),
            images: Vec::new(),
            scrollback_entry: last_id,
            combined_scrollback_entries: vec![first_id],
            chip_elements: Vec::new(),
        });
        (first_id, last_id)
    };

    let _ = dispatch(Action::CancelTurn, &mut app);

    let agent = &get_agent(&app, id);
    assert!(
        agent.scrollback.index_of_id(first_id).is_none(),
        "the earlier segment bubble must also be removed on rewind"
    );
    assert!(
        agent.scrollback.index_of_id(last_id).is_none(),
        "the primary segment bubble must be removed on rewind"
    );
    assert_eq!(
        agent.prompt.text(),
        "first\n\nsecond",
        "the joined combined text is restored into the composer"
    );
}

/// A cancel landing before first server activity must NOT rewind the stashed in-flight prompt over a NEWER composer draft.
/// Esc, the mouse stop, and the palette cancel fire with the draft intact (keyboard Ctrl+C only cancels on an empty prompt).
/// So the no-output rewind falls back to the standard cancel and the draft survives.
#[test]
fn cancel_with_newer_draft_skips_no_output_rewind_and_keeps_draft() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    let sent_id = {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("p-sent".into());
        let sent_id = agent
            .scrollback
            .push_block(RenderBlock::user_prompt("sent prompt"));
        agent.session.in_flight_prompt = Some(crate::app::agent::InFlightPrompt {
            text: "sent prompt".into(),
            images: Vec::new(),
            scrollback_entry: sent_id,
            combined_scrollback_entries: Vec::new(),
            chip_elements: Vec::new(),
        });
        // Typed WHILE the turn was starting: newer than the stash
        agent.prompt.set_text("newer draft");
        sent_id
    };

    let effects = dispatch(Action::CancelTurn, &mut app);
    assert!(
        matches!(effects.as_slice(), [Effect::CancelTurn { .. }]),
        "cancel still flies to the server, got {effects:?}"
    );

    let agent = &get_agent(&app, id);
    assert_eq!(
        agent.prompt.text(),
        "newer draft",
        "the composer draft must survive the cancel (no rewind clobber)"
    );
    assert!(
        agent.scrollback.index_of_id(sent_id).is_some(),
        "standard cancel keeps the sent prompt's block (no rewind removal)"
    );
    assert!(
        agent.session.state.is_cancelling(),
        "standard cancel path (TurnCancelling), not the rewind-Idle"
    );
}

#[test]
fn entry_title_strips_skill_xml_from_generated_title() {
    use crate::views::session_title::entry_title;
    let mut app = test_app_with_agent();
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    agent.generated_session_title = Some(
        "<command-name>implement</command-name>\n\
             <command-message>/implement</command-message>\n\
             <command-args>fix the rendering bug</command-args>"
            .into(),
    );
    let title = entry_title(get_agent(&app, AgentId(0)));
    assert_eq!(title, "/implement fix the rendering bug");
}

#[test]
fn entry_title_strips_skill_xml_from_first_prompt() {
    use crate::scrollback::block::RenderBlock;
    use crate::views::session_title::entry_title;
    let mut app = test_app_with_agent();
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    agent.scrollback.push_block(RenderBlock::user_prompt(
        "<command-name>deploy</command-name>\n\
             <command-message>/deploy</command-message>",
    ));
    let title = entry_title(get_agent(&app, AgentId(0)));
    assert_eq!(title, "/deploy");
}

/// A user-chosen name is not a skill invocation: it is trimmed and sanitised but never unwrapped.
#[test]
fn entry_title_keeps_skill_xml_in_display_name() {
    use crate::views::session_title::entry_title;
    let mut app = test_app_with_agent();
    let agent = app.agents.get_mut(&AgentId(0)).unwrap();
    agent.display_name = Some("  <command-name>deploy</command-name> ".into());
    let title = entry_title(get_agent(&app, AgentId(0)));
    assert_eq!(title, "<command-name>deploy</command-name>");
}

#[test]
fn prompt_history_loaded_sanitizes_skill_xml() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);

    let prompts = vec![
        "<command-name>review</command-name>\n\
             <command-message>/review</command-message>\n\
             <command-args>198653</command-args>"
            .into(),
        "plain prompt".into(),
        "<command-name>deploy</command-name>".into(),
    ];

    dispatch(
        Action::TaskComplete(TaskResult::PromptHistoryLoaded {
            agent_id: id,
            prompts,
        }),
        &mut app,
    );

    let history = &get_agent(&app, id).session.prompt_history;
    assert_eq!(nth(history, 0), "/review 198653");
    assert_eq!(nth(history, 1), "plain prompt");
    assert_eq!(nth(history, 2), "/deploy");
}

#[test]
fn bg_task_killed_already_exited_clears_pending_kill_on_inactive_agent() {
    let mut app = two_agent_app_with_bg_task();
    // Agent 1 has task-B-1 with pending_kill=true, active view is agent 0

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKilled {
            session_id: "sess-B".into(),
            task_id: "task-B-1".into(),
            outcome: Some(xai_grok_tools::types::KillOutcome::AlreadyExited),
        }),
        &mut app,
    );

    let task = &get_agent(&app, AgentId(1))
        .session
        .bg_tasks
        .get("task-B-1")
        .unwrap_or_else(|| panic!("missing task-B-1"));
    assert!(!task.pending_kill);
    assert!(task.kill_requested_at.is_none());
}

#[test]
fn bg_task_killed_not_found_removes_task_from_inactive_agent() {
    let mut app = two_agent_app_with_bg_task();

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKilled {
            session_id: "sess-B".into(),
            task_id: "task-B-1".into(),
            outcome: Some(xai_grok_tools::types::KillOutcome::NotFound),
        }),
        &mut app,
    );

    let agent1 = &app.agents[&AgentId(1)];
    assert!(!agent1.session.bg_tasks.contains_key("task-B-1"));
    assert!(
        !get_agent(&app, AgentId(1))
            .session
            .bg_tasks
            .contains_key("task-B-1")
    );
}

/// Resume regression: a stale row restored by replay keeps a running "Task started" scrollback entry.
/// When the ✗ kill resolves `not_found`, the entry must be finished alongside the row removal.
/// Otherwise the started block keeps its running accent forever.
#[test]
fn bg_task_killed_not_found_finishes_scrollback_entry() {
    let mut app = two_agent_app_with_bg_task();
    {
        let agent1 = app.agents.get_mut(&AgentId(1)).unwrap();
        let eid = agent1.scrollback.push_block(RenderBlock::BgTask(
            crate::scrollback::blocks::BgTaskBlock::started("sleep 99", "task-B-1"),
        ));
        agent1.scrollback.set_last_running(true);
        agent1
            .session
            .bg_tasks
            .get_mut("task-B-1")
            .unwrap()
            .scrollback_entry_id = Some(eid);
        assert!(agent1.scrollback.needs_animation());
    }

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKilled {
            session_id: "sess-B".into(),
            task_id: "task-B-1".into(),
            outcome: Some(xai_grok_tools::types::KillOutcome::NotFound),
        }),
        &mut app,
    );

    let agent1 = &get_agent(&app, AgentId(1));
    assert!(!agent1.session.bg_tasks.contains_key("task-B-1"));
    assert!(
        !agent1.scrollback.needs_animation(),
        "started entry must be finished when the stale row is removed"
    );
}

/// `outcome: None` (error envelope or unparseable payload) clears the pending state so the user can retry, and keeps the row.
#[test]
fn bg_task_killed_missing_outcome_clears_pending_kill() {
    let mut app = two_agent_app_with_bg_task();

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKilled {
            session_id: "sess-B".into(),
            task_id: "task-B-1".into(),
            outcome: None,
        }),
        &mut app,
    );

    let task = &get_agent(&app, AgentId(1))
        .session
        .bg_tasks
        .get("task-B-1")
        .unwrap_or_else(|| panic!("missing task-B-1"));
    assert!(!task.pending_kill);
    assert!(task.kill_requested_at.is_none());
}

#[test]
fn bg_task_killed_keeps_pending_kill_on_killed_outcome() {
    let mut app = two_agent_app_with_bg_task();

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKilled {
            session_id: "sess-B".into(),
            task_id: "task-B-1".into(),
            outcome: Some(xai_grok_tools::types::KillOutcome::Killed),
        }),
        &mut app,
    );

    // "killed" means the signal was sent and task_completed is still awaited, so pending_kill stays
    let task = &get_agent(&app, AgentId(1))
        .session
        .bg_tasks
        .get("task-B-1")
        .unwrap_or_else(|| panic!("missing task-B-1"));
    assert!(task.pending_kill);
}

#[test]
fn kill_bg_task_action_emits_client_ui_source() {
    use xai_grok_shell::extensions::task::TaskKillSource;

    let mut app = test_app_with_agent();
    {
        let agent = app.agents.get_mut(&AgentId(0)).unwrap();
        agent
            .session
            .bg_tasks
            .insert("pane-x".into(), super::make_bg_task("pane-x"));
    }

    let effects = dispatch(Action::KillBgTask("pane-x".into()), &mut app);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::KillBgTask {
                task_id,
                source: TaskKillSource::ClientUi,
                ..
            }] if task_id == "pane-x"
        ),
        "single-task [×] must stay ClientUi, got {effects:?}"
    );
}

#[test]
fn kill_bg_task_in_subagent_view_names_the_childs_session() {
    let mut app = test_app_with_agent();
    let root_id = AgentId(0);
    let child_sid = "child-1";
    let mut child = AgentView::new(
        make_test_agent_session(&app, AgentId(1), child_sid),
        ScrollbackState::new(),
    );
    child
        .session
        .bg_tasks
        .insert("bg-child".into(), super::make_bg_task("bg-child"));
    {
        let root = app.agents.get_mut(&root_id).expect("root agent must exist");
        root.insert_test_child(child_sid.to_string(), Box::new(child));
        root.active_subagent = Some(child_sid.to_string());
    }

    let effects = dispatch(Action::KillBgTask("bg-child".into()), &mut app);

    assert!(
        matches!(
            effects.as_slice(),
            [Effect::KillBgTask { session_id, task_id, .. }]
                if session_id.0.as_ref() == child_sid && task_id == "bg-child"
        ),
        "the kill must name the child's session, got {effects:?}"
    );
    assert!(
        child_task_pending_kill(&app, root_id, child_sid, "bg-child"),
        "the kill must mark the child's row"
    );

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKillFailed {
            session_id: child_sid.into(),
            task_id: "bg-child".into(),
            error: "connection lost".into(),
        }),
        &mut app,
    );

    assert!(
        !child_task_pending_kill(&app, root_id, child_sid, "bg-child"),
        "a failed kill must clear the child's row"
    );

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKilled {
            session_id: child_sid.into(),
            task_id: "bg-child".into(),
            outcome: Some(xai_grok_tools::types::KillOutcome::NotFound),
        }),
        &mut app,
    );

    let child_has_row = get_agent(&app, root_id)
        .subagent_view(child_sid)
        .is_some_and(|view| view.session.bg_tasks.contains_key("bg-child"));
    assert!(!child_has_row, "an unknown task must drop the child's row");
}

fn child_task_pending_kill(
    app: &AppView,
    root_id: AgentId,
    child_sid: &str,
    task_id: &str,
) -> bool {
    get_agent(app, root_id)
        .subagent_view(child_sid)
        .and_then(|view| view.session.bg_tasks.get(task_id))
        .map(|task| task.pending_kill)
        .unwrap_or_else(|| panic!("missing the child's task {task_id}"))
}

#[test]
fn bg_task_kill_failed_clears_pending_kill_on_inactive_agent() {
    let mut app = two_agent_app_with_bg_task();

    dispatch(
        Action::TaskComplete(TaskResult::BgTaskKillFailed {
            session_id: "sess-B".into(),
            task_id: "task-B-1".into(),
            error: "connection lost".into(),
        }),
        &mut app,
    );

    let task = &get_agent(&app, AgentId(1))
        .session
        .bg_tasks
        .get("task-B-1")
        .unwrap_or_else(|| panic!("missing task-B-1"));
    assert!(!task.pending_kill);
    assert!(task.kill_requested_at.is_none());
}

/// Sticky must land on parent and subagent, and remain on the parent after leaving the subagent view (Esc clears `active_subagent` only).
#[serial_test::serial(MOUSE_CAPTURE_ENABLED)]
#[test]
fn mouse_reporting_toggle_sticky_survives_subagent_esc_to_parent() {
    reset_mouse_capture_enabled(true);
    assert!(mouse_capture_is_enabled());
    let mut app = test_app_with_agent();
    let parent_id = AgentId(0);
    let child_sid = "child-mouse-toggle".to_string();

    let child_session = make_test_agent_session(&app, AgentId(1), &child_sid);
    let child = AgentView::new(child_session, ScrollbackState::new());
    {
        let parent = app.agents.get_mut(&parent_id).unwrap();
        parent.insert_test_child(child_sid.clone(), Box::new(child));
        parent.active_subagent = Some(child_sid.clone());
    }
    app.registry = crate::actions::ActionRegistry::defaults_with_config(true);

    // Toggle while subagent is "focused" (active_subagent set).
    let _ = dispatch(Action::ToggleMouseCapture, &mut app);

    let parent = app.agents.get(&parent_id).unwrap();
    assert_eq!(parent.sticky_toast.as_deref(), Some(MOUSE_OFF_STICKY));
    let child = parent.subagent_views.get(&child_sid).unwrap();
    assert_eq!(
        child.sticky_toast.as_deref(),
        Some(MOUSE_OFF_STICKY),
        "child gets sticky recursively even if toast path targeted active view only"
    );

    // Simulate Esc: leave subagent, return to parent agent view.
    app.agents.get_mut(&parent_id).unwrap().active_subagent = None;

    let parent = app.agents.get(&parent_id).unwrap();
    assert_eq!(
        parent.sticky_toast.as_deref(),
        Some(MOUSE_OFF_STICKY),
        "parent keeps sticky after leaving subagent fullscreen"
    );
    assert!(parent.toast.is_none() || parent.sticky_toast.is_some());

    reset_mouse_capture_enabled(true);
}

#[test]
fn fork_failure_force_idle_drops_a_live_cancel_anchor() {
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;
    let _ = super::super::turn::do_cancel_turn(
        &mut app,
        true,
        crate::app::cancel_latency::CancelOrigin::UserGesture,
    );
    assert!(
        get_agent(&app, id).cancel_latency.is_some(),
        "the cancel armed the anchor"
    );

    let _ = super::super::session::fork::handle_fork_session_failed(&mut app, id, "boom".into());

    assert!(
        get_agent(&app, id).cancel_latency.is_none(),
        "the fork teardown drops the anchor (no leak into a later settle)"
    );
}

#[test]
fn settled_cancel_emits_latency_from_arm_anchor_once() {
    use crate::app::cancel_latency::{CancelLatency, CancelOrigin, TurnEnd};
    use std::time::{Duration, Instant};
    use xai_grok_telemetry::events::CancellationScope;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    app.agents.get_mut(&id).unwrap().session.state = AgentState::TurnRunning;

    let _ = super::super::turn::do_cancel_turn(&mut app, true, CancelOrigin::UserGesture);
    assert_eq!(
        get_agent(&app, id).cancel_latency.map(|c| c.scope),
        Some(CancellationScope::Turn),
        "the real arm path armed a Turn-scoped anchor"
    );

    let t0 = Instant::now();
    let agent = app.agents.get_mut(&id).unwrap();
    agent.cancel_latency = Some(CancelLatency::new(t0, CancellationScope::Turn));

    let event = agent
        .settle_cancel(TurnEnd::Completed, t0 + Duration::from_millis(50))
        .expect("a settled turn emits the pending anchor");
    assert_eq!(event.latency_ms, 50);
    assert_eq!(event.scope, CancellationScope::Turn);

    assert!(
        agent
            .settle_cancel(TurnEnd::Completed, t0 + Duration::from_millis(999))
            .is_none(),
        "the anchor is consumed, so a second settle emits nothing"
    );

    agent.cancel_latency = Some(CancelLatency::new(t0, CancellationScope::Turn));
    assert!(
        agent
            .settle_cancel(TurnEnd::Aborted, t0 + Duration::from_millis(50))
            .is_none(),
        "a torn-down turn discards the anchor unmeasured"
    );
}

#[test]
fn cancel_and_arm_anchors_before_the_cancel_teardown() {
    use crate::app::cancel_latency::CancelOrigin;
    use xai_grok_telemetry::events::CancellationScope;

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    crate::app::agent_view::test_fixtures::add_running_execute(app.agents.get_mut(&id).unwrap());

    let agent = app.agents.get_mut(&id).unwrap();
    assert!(
        agent.scrollback.last().is_some_and(|e| e.is_running),
        "the running tool entry is live before the cancel"
    );

    agent.cancel_and_arm(CancellationScope::Turn, CancelOrigin::UserGesture);

    let requested_at = agent
        .cancel_latency
        .expect("the user gesture armed the anchor")
        .requested_at;
    let teardown_at = agent
        .scrollback
        .last()
        .and_then(|e| e.finished_at)
        .expect("the cancel teardown finished the running entry");
    assert!(
        requested_at <= teardown_at,
        "the latency anchor must be sampled before the cancel teardown finishes the turn"
    );
}

fn install_dead_plan_park(agent: &mut AgentView, turn_running: bool) {
    use crate::acp::tracker::{TurnActivity, WaitingReason};

    agent.plan_mode_active = true;
    agent.plan_mode_pending = None;
    agent.plan_decision_resolved = false;
    if turn_running {
        agent.session.state = AgentState::TurnRunning;
        agent.turn_started_at = Some(Instant::now());
        agent.last_activity = Some(TurnActivity::Waiting(WaitingReason::Model));
        agent.session.current_prompt_id = Some("dead-park-turn".into());
    } else {
        agent.session.state = AgentState::Idle;
        agent.turn_started_at = Some(Instant::now());
        agent.last_activity = Some(TurnActivity::Waiting(WaitingReason::Model));
    }
    agent.plan_approval_view = Some(
        crate::views::plan_approval_view::PlanApprovalViewState::for_idle_decision(Some(
            "# Dead park\n".into(),
        )),
    );
}

fn assert_plan_park_idle_no_wait(agent: &AgentView, why: &str) {
    assert!(
        agent.session.state.is_idle(),
        "{why}: pager must be Idle, got {:?}",
        agent.session.state
    );
    assert!(
        agent.plan_approval_view.is_none(),
        "{why}: plan_approval_view must be cleared"
    );
    assert!(
        agent.turn_started_at.is_none(),
        "{why}: no turn timer after dead park ends"
    );
    assert!(
        agent.turn_elapsed().is_none(),
        "{why}: turn_elapsed must be gone with the timer"
    );
    assert!(
        agent.resolve_turn_activity().is_none(),
        "{why}: no Waiting chrome after dead park ends, got {:?}",
        agent.resolve_turn_activity()
    );
}

/// Named contract: Exit (`abandon_plan`) or cancel of a dead park (shell turn
/// already ended / `response_tx` gone) must `finish_turn` so the pager is
/// Idle: no Waiting, no timer. Clear `plan_approval_view`. Exit persists
/// `plan_decision_resolved` and sets pager `plan_mode_pending` to
/// `Some(false)`. That pager flag is not shell `leave_plan_mode_to_default`
/// / `deactivate_approved`. Cancel of a live park stays in plan mode.
#[test]
fn plan_exit_or_cancel_of_dead_park_leaves_idle() {
    let id = AgentId(0);

    let mut app = test_app_with_agent();
    install_dead_plan_park(app.agents.get_mut(&id).unwrap(), true);
    app.agents.get_mut(&id).unwrap().abandon_plan();
    let agent = app.agents.get(&id).unwrap();
    assert_plan_park_idle_no_wait(agent, "Exit button");
    assert!(
        agent.plan_decision_resolved,
        "Exit must persist plan_decision_resolved"
    );
    assert_eq!(
        agent.plan_mode_pending,
        Some(false),
        "Exit must set pager plan_mode_pending to Some(false); that is not shell leave_plan_mode_to_default / deactivate_approved"
    );

    let mut app = test_app_with_agent();
    install_dead_plan_park(app.agents.get_mut(&id).unwrap(), true);
    let effects = super::super::turn::do_cancel_turn(
        &mut app,
        true,
        crate::app::cancel_latency::CancelOrigin::UserGesture,
    );
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::CancelTurn { .. })),
        "dead-park cancel must not emit CancelTurn (no queued_after_cancel), got {effects:?}"
    );
    assert_plan_park_idle_no_wait(app.agents.get(&id).unwrap(), "cancel of running dead park");

    let mut app = test_app_with_agent();
    install_dead_plan_park(app.agents.get_mut(&id).unwrap(), false);
    let effects = super::super::turn::do_cancel_turn(
        &mut app,
        true,
        crate::app::cancel_latency::CancelOrigin::UserGesture,
    );
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::CancelTurn { .. })),
        "ended-turn dead-park cancel must not emit CancelTurn, got {effects:?}"
    );
    assert_plan_park_idle_no_wait(
        app.agents.get(&id).unwrap(),
        "cancel of ended-turn dead park",
    );

    let mut app = test_app_with_agent();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.plan_decision_resolved = false;
        agent.session.state = AgentState::TurnRunning;
        agent.turn_started_at = Some(Instant::now());
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "live-park".into(),
            plan_content: Some("# Live park\n".into()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::new(
                request,
                crate::views::prompt_widget::StashedPrompt::default(),
                tx,
            ),
        );
    }
    let _ = super::super::turn::do_cancel_turn(
        &mut app,
        true,
        crate::app::cancel_latency::CancelOrigin::UserGesture,
    );
    let agent = app.agents.get(&id).unwrap();
    assert_ne!(
        agent.plan_mode_pending,
        Some(false),
        "cancel of a live park stays in plan mode; only the Exit button leaves"
    );
    assert!(
        !agent.plan_decision_resolved,
        "live-park cancel must not persist plan_decision_resolved"
    );
}

/// Named contract: after dead-park cancel, do not queued_after_cancel
/// rebuild-flush WAL or PLAN_APPROVED_REVIEW_COMMENTS_LEAD. Fresh Human
/// Enter still starts a turn. Live park (`response_tx` present) still
/// emits `CancelTurn`; do not skip `queued_after_cancel` for that live
/// typed cancel-then-send path.
#[test]
fn cancel_dead_park_does_not_queued_after_cancel_rebuild_flush() {
    let id = AgentId(0);
    let mut app = test_app_with_agent();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        install_dead_plan_park(agent, true);
        agent.prompt.set_text("composer leftover");
        agent.prompt_wal_append_count.set(0);
    }

    let effects = super::super::turn::do_cancel_turn(
        &mut app,
        true,
        crate::app::cancel_latency::CancelOrigin::UserGesture,
    );
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::CancelTurn { .. })),
        "dead-park cancel must not queued_after_cancel via CancelTurn, got {effects:?}"
    );
    assert!(
        !effects.iter().any(|e| match e {
            Effect::SendPrompt { text, .. } => {
                text.contains(crate::views::plan_approval_view::PLAN_APPROVED_REVIEW_COMMENTS_LEAD)
            }
            Effect::SendPromptBlocks { .. } => true,
            _ => false,
        }),
        "dead-park cancel must not inject PLAN_APPROVED_REVIEW_COMMENTS_LEAD, got {effects:?}"
    );
    let agent = app.agents.get(&id).unwrap();
    assert_eq!(
        agent.prompt_wal_append_count.get(),
        0,
        "dead-park cancel must not rebuild-flush WAL"
    );
    assert_plan_park_idle_no_wait(agent, "dead-park cancel before fresh Enter");

    let effects = dispatch(Action::SendPrompt("fresh human enter".into()), &mut app);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::SendPrompt { text, .. } if text == "fresh human enter")),
        "fresh Human Enter must still start a turn, got {effects:?}"
    );
    assert!(
        app.agents[&id].session.state.is_turn_running(),
        "fresh Enter after dead-park cancel must start a turn, got {:?}",
        app.agents[&id].session.state
    );

    let mut app = test_app_with_agent();
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.plan_mode_active = true;
        agent.plan_mode_pending = None;
        agent.plan_decision_resolved = false;
        agent.session.state = AgentState::TurnRunning;
        agent.session.current_prompt_id = Some("live-park-turn".into());
        agent.turn_started_at = Some(Instant::now());
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let request = crate::views::plan_approval_view::ExitPlanModeExtRequest {
            session_id: "test-session".into(),
            tool_call_id: "live-park-cancel-then-send".into(),
            plan_content: Some("# Live park\n".into()),
            soft_plan_identity: None,
        };
        agent.plan_approval_view = Some(
            crate::views::plan_approval_view::PlanApprovalViewState::new(
                request,
                crate::views::prompt_widget::StashedPrompt::default(),
                tx,
            ),
        );
    }
    let effects = super::super::turn::do_cancel_turn(
        &mut app,
        true,
        crate::app::cancel_latency::CancelOrigin::UserGesture,
    );
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::CancelTurn { .. })),
        "live park (response_tx present) must still emit CancelTurn so typed cancel-then-send can queued_after_cancel, got {effects:?}"
    );
    let queued = dispatch(
        Action::SendPrompt("typed after live cancel".into()),
        &mut app,
    );
    assert!(
        queued.iter().any(|e| matches!(
            e,
            Effect::SendPrompt { text, .. } if text == "typed after live cancel"
        )) || !app.agents[&id].session.pending_prompts.is_empty(),
        "typed cancel-then-send on a live park must still queue or send, got {queued:?} pending={:?}",
        app.agents[&id].session.pending_prompts
    );
}

/// Named contract: `open_turn_wait_kind` must not treat any historical
/// nested finished as `FalseWaitAfterNestedCompleted`. Only nested ids
/// this turn waited on. First-token wait then paints Waiting for the
/// model via `WaitingReason::Model`.
#[test]
fn first_token_wait_with_old_nested_paints_waiting_for_the_model() {
    use crate::acp::tracker::{TurnActivity, WaitingReason};

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        let mut old = crate::app::agent_view::test_fixtures::running_subagent_info("old-l2");
        old.description = std::sync::Arc::from("historical nested from a previous turn");
        old.finished = true;
        old.status = Some(std::sync::Arc::from("completed"));
        old.attempt.duration_ms = Some(1_500);
        old.attempt.activity_label = None;
        agent.subagent_sessions.insert("old-l2".into(), old);
    }
    let agent = app.agents.get(&id).unwrap();
    assert_eq!(
        format!("{:?}", agent.open_turn_wait_kind()),
        "Some(LiveSampler)",
        "historical nested finished is not a this-turn wait, got {:?}",
        agent.open_turn_wait_kind()
    );
    let activity = agent.resolve_turn_activity();
    assert_eq!(
        activity,
        Some(TurnActivity::Waiting(WaitingReason::Model)),
        "first-token wait must stay Waiting(Model), got {activity:?}"
    );
    let label = leftover_viewport_wait_label(&activity);
    assert_eq!(
        label.as_deref(),
        Some("Waiting for the model…"),
        "first-token wait must paint Waiting for the model, got {label:?}"
    );
}

/// Named contract: a this-turn `SubagentFinished` that this turn did not
/// wait on (no wait tool, no spawn wait) must still paint Waiting for
/// the model. `FalseWaitAfterNestedCompleted` only when this turn
/// actually waited on those ids.
#[test]
fn first_token_wait_after_unwaited_this_turn_nested_finish_paints_waiting_for_the_model() {
    use crate::acp::tracker::{TurnActivity, WaitingReason};

    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = app.agents.get_mut(&id).unwrap();
        agent.session.state = AgentState::TurnRunning;
        let mut nested =
            crate::app::agent_view::test_fixtures::running_subagent_info("l2-bg-nowait");
        nested.description =
            std::sync::Arc::from("this-turn background nested this turn did not wait on");
        nested.attempt.is_background = true;
        nested.subagent_id = std::sync::Arc::from("sa-bg-nowait");
        nested.finished = true;
        nested.status = Some(std::sync::Arc::from("completed"));
        nested.attempt.duration_ms = Some(1_500);
        nested.attempt.activity_label = None;
        agent
            .subagent_sessions
            .insert("l2-bg-nowait".into(), nested);
        agent.note_finished_nested_wait_ids("l2-bg-nowait", "sa-bg-nowait");
    }
    let agent = app.agents.get(&id).unwrap();
    assert!(
        agent.finished_nested_wait_ids.is_empty(),
        "SubagentFinished without wait tool / spawn wait must not record finished_nested_wait_ids, got {:?}",
        agent.finished_nested_wait_ids
    );
    assert_eq!(
        format!("{:?}", agent.open_turn_wait_kind()),
        "Some(LiveSampler)",
        "unwaited this-turn nested finish is not FalseWaitAfterNestedCompleted, got {:?}",
        agent.open_turn_wait_kind()
    );
    let activity = agent.resolve_turn_activity();
    assert_eq!(
        activity,
        Some(TurnActivity::Waiting(WaitingReason::Model)),
        "first-token wait must stay Waiting(Model), got {activity:?}"
    );
    let label = leftover_viewport_wait_label(&activity);
    assert_eq!(
        label.as_deref(),
        Some("Waiting for the model…"),
        "first-token wait must paint Waiting for the model, got {label:?}"
    );
}

fn leftover_viewport_wait_label(
    activity: &Option<crate::acp::tracker::TurnActivity>,
) -> Option<String> {
    use crate::acp::tracker::{TurnActivity, WaitingReason};
    match activity {
        Some(TurnActivity::Waiting(WaitingReason::Model)) => {
            Some("Waiting for the model…".to_string())
        }
        Some(TurnActivity::Retrying { .. }) => Some("Retrying the model request".to_string()),
        _ => None,
    }
}
