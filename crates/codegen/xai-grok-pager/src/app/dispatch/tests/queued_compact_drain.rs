//! Named contracts for draining a queued `/compact` (`QueueEntryKind::Command`)
//! when L1 becomes idle, and for holding that drain while a turn or the plan
//! review screen still owns the pane.

use super::*;
use crate::app::agent::QueueEntryKind;
use crate::app::agent_view::RunningWakeTurn;
use crate::views::plan_approval_view::PlanApprovalViewState;
use std::path::{Path, PathBuf};
use xai_acp_lib::AcpClientMessage;
use xai_grok_shell::session::unsent_prompt_draft::pending_prompts::{
    PersistedQueuedPrompt, load_pending_prompts, pending_prompts_path, write_pending_prompts,
};

struct DrainHome {
    app: AppView,
    id: AgentId,
    cwd: PathBuf,
    sid: String,
    _grok_home: tempfile::TempDir,
    _env: xai_grok_test_support::EnvGuard,
    _thread_home: xai_dirs::ThreadGrokHomeGuard,
    _proj: tempfile::TempDir,
}

fn plant_drain_home(sid: &str) -> DrainHome {
    let grok_home = tempfile::tempdir().unwrap();
    let env = xai_grok_test_support::EnvGuard::set("GROK_HOME", grok_home.path());
    let thread_home = xai_dirs::set_thread_grok_home_for_tests(grok_home.path());
    let proj = tempfile::tempdir().unwrap();
    let cwd = proj.path().to_path_buf();
    let mut app = test_app_with_agent();
    let id = AgentId(0);
    {
        let agent = test_agent_mut(&mut app, id);
        agent.session.session_id = Some(sid.to_string().into());
        agent.session.cwd = cwd.clone();
    }
    DrainHome {
        app,
        id,
        cwd,
        sid: sid.to_string(),
        _grok_home: grok_home,
        _env: env,
        _thread_home: thread_home,
        _proj: proj,
    }
}

fn pending_path(cwd: &Path, sid: &str) -> PathBuf {
    pending_prompts_path(&cwd.to_string_lossy(), sid).expect("pending_prompts.json path")
}

fn disk_rows(cwd: &Path, sid: &str) -> Vec<PersistedQueuedPrompt> {
    load_pending_prompts(&cwd.to_string_lossy(), sid).unwrap_or_default()
}

fn queued_front(app: &AppView, id: AgentId) -> Option<(QueueEntryKind, String)> {
    test_agent(app, id)
        .session
        .pending_prompts
        .front()
        .map(|row| (row.kind, row.text.clone()))
}

fn has_compact(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Compact { .. }))
}

fn start_turn(app: &mut AppView) {
    let effects = dispatch(Action::SendPrompt("first turn".into()), app);
    assert!(
        effects.iter().any(
            |effect| matches!(effect, Effect::SendPrompt { text, .. } if text == "first turn")
        ),
        "idle SendPrompt must start the first turn; effects={effects:?}"
    );
    assert!(
        test_agent(app, AgentId(0)).session.state.is_turn_running(),
        "the first turn must be running before /compact is queued"
    );
}

fn enqueue_compact_command(app: &mut AppView) -> Vec<Effect> {
    dispatch(Action::SendPrompt("/compact".into()), app)
}

fn assert_compact_command_queued(app: &AppView, id: AgentId) {
    match queued_front(app, id) {
        Some((QueueEntryKind::Command, text)) if text == "/compact" => {}
        other => panic!(
            "front queue row must be kind command /compact; got {other:?} queue={:?}",
            test_agent(app, id)
                .session
                .pending_prompts
                .iter()
                .map(|row| (row.kind, row.text.clone()))
                .collect::<Vec<_>>()
        ),
    }
}

fn queue_changed_idle(session_id: &str) -> acp::ExtNotification {
    let params = serde_json::json!({
        "sessionId": session_id,
        "entries": [],
    });
    acp::ExtNotification::new(
        "x.ai/queue/changed",
        std::sync::Arc::from(serde_json::value::to_raw_value(&params).unwrap()),
    )
}

/// Enqueue `/compact` as kind command while TurnRunning, persist, then
/// `dispatch(end_turn())`. Compact must start, the in-memory queue must be
/// empty, and `pending_prompts.json` must be gone.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_compact_command_drains_when_l1_becomes_idle() {
    let mut home = plant_drain_home("queued-compact-idle");
    start_turn(&mut home.app);
    let enqueue_effects = enqueue_compact_command(&mut home.app);
    assert!(
        !has_compact(&enqueue_effects),
        "queued /compact must not start while the turn is running; effects={enqueue_effects:?}"
    );
    assert_compact_command_queued(&home.app, home.id);
    let path = pending_path(&home.cwd, &home.sid);
    assert!(
        path.exists(),
        "persist after enqueue must write pending_prompts.json; rows={:?}",
        disk_rows(&home.cwd, &home.sid)
    );

    let effects = dispatch(end_turn(), &mut home.app);
    assert!(
        has_compact(&effects),
        "queued /compact must start when L1 becomes idle; effects={effects:?} queue={:?}",
        queued_front(&home.app, home.id)
    );
    assert!(
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .is_empty(),
        "in-memory queue must be empty after the queued /compact starts; queue={:?}",
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .iter()
            .map(|row| (row.kind, row.text.clone()))
            .collect::<Vec<_>>()
    );
    assert!(
        !path.exists(),
        "pending_prompts.json must be gone after drain (empty list deletes the file); rows={:?}",
        disk_rows(&home.cwd, &home.sid)
    );
}

/// A command row stays queued while TurnRunning.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_compact_command_does_not_drain_while_turn_running() {
    let mut home = plant_drain_home("queued-compact-running");
    start_turn(&mut home.app);
    let effects = enqueue_compact_command(&mut home.app);
    assert!(
        test_agent(&home.app, home.id)
            .session
            .state
            .is_turn_running(),
        "the first turn must still be running"
    );
    assert!(
        !has_compact(&effects),
        "queued /compact must not start while the turn is running; effects={effects:?}"
    );
    assert_compact_command_queued(&home.app, home.id);
}

/// Drain holds while the plan review screen is waiting for a decision.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_compact_command_does_not_drain_on_plan_approval_screen() {
    let mut home = plant_drain_home("queued-compact-plan-hold");
    start_turn(&mut home.app);
    let enqueue_effects = enqueue_compact_command(&mut home.app);
    assert!(
        !has_compact(&enqueue_effects),
        "queued /compact must not start while the turn is running; effects={enqueue_effects:?}"
    );
    {
        let agent = test_agent_mut(&mut home.app, home.id);
        agent.plan_approval_view = Some(PlanApprovalViewState::for_idle_decision(Some(
            "# Plan\n\nWait for a decision.".into(),
        )));
    }
    let effects = dispatch(end_turn(), &mut home.app);
    assert!(
        test_agent(&home.app, home.id).plan_approval_view.is_some(),
        "the plan review screen must still be waiting for a decision"
    );
    assert!(
        !has_compact(&effects),
        "queued /compact must not start while the plan review screen is waiting; effects={effects:?}"
    );
    assert_compact_command_queued(&home.app, home.id);
}

/// After the plan review screen closes and L1 is idle, the queued `/compact` starts.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_compact_command_drains_after_plan_approval_screen_closes() {
    let mut home = plant_drain_home("queued-compact-plan-close");
    start_turn(&mut home.app);
    let enqueue_effects = enqueue_compact_command(&mut home.app);
    assert!(
        !has_compact(&enqueue_effects),
        "queued /compact must not start while the turn is running; effects={enqueue_effects:?}"
    );
    assert_compact_command_queued(&home.app, home.id);
    {
        let agent = test_agent_mut(&mut home.app, home.id);
        agent.plan_approval_view = Some(PlanApprovalViewState::for_idle_decision(Some(
            "# Plan\n\nWait for a decision.".into(),
        )));
    }

    let effects = dispatch(Action::CancelTurn, &mut home.app);
    assert!(
        test_agent(&home.app, home.id).plan_approval_view.is_none(),
        "CancelTurn on a local idle plan review must close that screen"
    );
    assert!(
        !test_agent(&home.app, home.id)
            .session
            .state
            .is_turn_running(),
        "L1 must be idle after the plan review screen closes"
    );
    assert!(
        has_compact(&effects),
        "queued /compact must start after the plan review screen closes and L1 is idle; effects={effects:?} queue={:?}",
        queued_front(&home.app, home.id)
    );
    assert!(
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .is_empty(),
        "in-memory queue must be empty after the queued /compact starts; queue={:?}",
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .iter()
            .map(|row| (row.kind, row.text.clone()))
            .collect::<Vec<_>>()
    );
}

/// Write a command row to disk, session load while idle, compact starts.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_compact_command_drains_after_session_load_from_pending_prompts_json() {
    let mut home = plant_drain_home("queued-compact-session-load");
    write_pending_prompts(
        &home.cwd.to_string_lossy(),
        &home.sid,
        &[PersistedQueuedPrompt {
            id: 1,
            text: "/compact".into(),
            kind: "command".into(),
        }],
    )
    .expect("write pending_prompts.json");
    {
        let agent = test_agent_mut(&mut home.app, home.id);
        agent.session.state = AgentState::Idle;
        agent.session.loading_replay = true;
        agent.session.pending_prompts.clear();
    }

    let effects = dispatch(
        Action::TaskComplete(TaskResult::SessionLoaded {
            agent_id: home.id,
            session_id: acp::SessionId::new(home.sid.clone()),
            models: None,
            modes: None,
            code_restored: false,
            restore_summary: None,
            restore_degree: None,
            running_prompt_id: None,
            scheduler_background_loops: None,
        }),
        &mut home.app,
    );
    assert!(
        has_compact(&effects),
        "session load while idle must start the command /compact from pending_prompts.json; effects={effects:?} queue={:?}",
        queued_front(&home.app, home.id)
    );
    assert!(
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .is_empty(),
        "in-memory queue must be empty after session load starts /compact; queue={:?}",
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .iter()
            .map(|row| (row.kind, row.text.clone()))
            .collect::<Vec<_>>()
    );
}

/// Kind prompt still drains on idle.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_prompt_kind_still_drains_on_idle() {
    let mut home = plant_drain_home("queued-prompt-idle");
    start_turn(&mut home.app);
    enqueue_local(&mut home.app, home.id, "follow-up prompt");
    assert_eq!(
        queued_front(&home.app, home.id),
        Some((QueueEntryKind::Prompt, "follow-up prompt".into()))
    );

    let effects = dispatch(end_turn(), &mut home.app);
    assert!(
        effects.iter().any(
            |effect| matches!(effect, Effect::SendPrompt { text, .. } if text == "follow-up prompt")
        ),
        "kind prompt must still drain on idle; effects={effects:?}"
    );
    assert!(
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .is_empty(),
        "in-memory queue must be empty after the prompt drains; queue={:?}",
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .iter()
            .map(|row| (row.kind, row.text.clone()))
            .collect::<Vec<_>>()
    );
}

/// Idle pane with `running_wake_turn` set, then the wake marker clears on
/// `x.ai/queue/changed` with no second Operator submit. Compact must start.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_compact_command_drains_after_wake_marker_clears_on_queue_changed() {
    let mut home = plant_drain_home("queued-compact-wake-clear");
    {
        let agent = test_agent_mut(&mut home.app, home.id);
        agent.session.state = AgentState::Idle;
        agent.running_wake_turn = Some(RunningWakeTurn {
            prompt_id: "task-completed-wake".into(),
            cancel_sent: false,
        });
    }
    let enqueue_effects = enqueue_compact_command(&mut home.app);
    assert!(
        !has_compact(&enqueue_effects),
        "Idle QueueCommand must not start /compact while running_wake_turn is set; effects={enqueue_effects:?}"
    );
    assert_compact_command_queued(&home.app, home.id);

    let (tx, _rx) = tokio::sync::oneshot::channel();
    crate::app::acp_handler::handle(
        AcpClientMessage::ExtNotification(xai_acp_lib::AcpArgs {
            request: queue_changed_idle(&home.sid),
            response_tx: tx,
        }),
        &mut home.app,
    );
    assert!(
        test_agent(&home.app, home.id).running_wake_turn.is_none(),
        "queue/changed with no running prompt must clear the wake marker"
    );
    assert!(
        test_agent(&home.app, home.id).session.state.is_idle()
            || test_agent(&home.app, home.id)
                .session
                .state
                .is_compact_running(),
        "L1 must be idle or already in compact after the wake marker clears"
    );
    let started = has_compact(&home.app.pending_effects)
        || test_agent(&home.app, home.id)
            .session
            .state
            .is_compact_running();
    assert!(
        started,
        "clearing the wake marker while L1 is idle must start the queued /compact with no second Operator submit; queue={:?} pending_effects={:?}",
        queued_front(&home.app, home.id),
        home.app.pending_effects
    );
    assert!(
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .is_empty(),
        "in-memory queue must be empty after the queued /compact starts; queue={:?}",
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .iter()
            .map(|row| (row.kind, row.text.clone()))
            .collect::<Vec<_>>()
    );
}

/// PromptResponse skip-drain on `reconnect_pending` still leaves L1 idle.
/// The queued `/compact` must start.
#[test]
#[serial_test::serial(GROK_HOME)]
fn queued_compact_command_drains_when_prompt_response_reconnect_pending_leaves_idle() {
    let mut home = plant_drain_home("queued-compact-reconnect-idle");
    start_turn(&mut home.app);
    let enqueue_effects = enqueue_compact_command(&mut home.app);
    assert!(
        !has_compact(&enqueue_effects),
        "queued /compact must not start while the turn is running; effects={enqueue_effects:?}"
    );
    assert_compact_command_queued(&home.app, home.id);
    home.app.reconnect_pending = true;

    let effects = dispatch(end_turn(), &mut home.app);
    assert!(
        !test_agent(&home.app, home.id)
            .session
            .state
            .is_turn_running(),
        "PromptResponse must leave L1 idle even when reconnect_pending skips the drain"
    );
    assert!(
        has_compact(&effects),
        "queued /compact must start when PromptResponse leaves L1 idle; effects={effects:?} queue={:?}",
        queued_front(&home.app, home.id)
    );
    assert!(
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .is_empty(),
        "in-memory queue must be empty after the queued /compact starts; queue={:?}",
        test_agent(&home.app, home.id)
            .session
            .pending_prompts
            .iter()
            .map(|row| (row.kind, row.text.clone()))
            .collect::<Vec<_>>()
    );
}
