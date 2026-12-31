//! Named look/controls contracts after `/plan --soft`.
//!
//! Soft Isolated Preview is not exclusive `/plan`. When L2/L3 descendants are
//! active and no plan approval is pending, `look` reports `children_running`,
//! not `plan_ready`. `controls` must agree with visible dock buttons.

use super::{BusControl, LookRequest, controls, look};
use crate::session_bus::listen::{
    BindRequest, SessionLayer, SessionLookState, bind_session_socket, unregister_live,
};
use crate::session_bus::look_contract::{DescendantRow, normalize_look_state};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DRAFTING_PLACEHOLDER: &str = "\
# Drafting plan

L1 is researching and drafting this plan. Work starts only after Approve.
";

fn unique_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir fixture");
    dir
}

fn bind_l1(
    session_id: &str,
) -> (
    PathBuf,
    PathBuf,
    crate::session_bus::listen::SessionListener,
) {
    let xdg = unique_dir("s375-xdg");
    let grok_home = unique_dir("s375-home");
    let listener = bind_session_socket(BindRequest {
        xdg_runtime_dir: &xdg,
        session_id,
        layer: SessionLayer::L1,
    })
    .expect("bind L1");
    (xdg, grok_home, listener)
}

fn look_req<'a>(xdg: &'a Path, grok_home: &'a Path, session_id: &'a str) -> LookRequest<'a> {
    LookRequest {
        xdg_runtime_dir: xdg,
        grok_home,
        session_id,
    }
}

fn running_l2_l3(parent: &str) -> Vec<DescendantRow> {
    vec![
        DescendantRow {
            id: "l2-child".into(),
            layer: "L2".into(),
            parent: parent.into(),
            state: "tool_running".into(),
            tool: "run_terminal_command".into(),
            elapsed_secs: 42,
            ..DescendantRow::default()
        },
        DescendantRow {
            id: "l3-child".into(),
            layer: "L3".into(),
            parent: "l2-child".into(),
            state: "thinking".into(),
            elapsed_secs: 12,
            ..DescendantRow::default()
        },
    ]
}

fn control_ids(rows: &[BusControl]) -> Vec<&str> {
    rows.iter().map(|row| row.id.as_str()).collect()
}

#[test]
fn bus_look_reports_children_running_not_plan_ready_when_descendants_active() {
    let session_id = "s375-look";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_look_state(SessionLookState {
        state: "plan_ready".into(),
        plan: Some(DRAFTING_PLACEHOLDER.into()),
        pending_approval: None,
        descendants: running_l2_l3(session_id),
        ..SessionLookState::default()
    });
    unregister_live(session_id);
    let state = look(look_req(&xdg, &grok_home, session_id)).expect("look");
    assert_eq!(
        normalize_look_state(&state.state),
        "children_running",
        "bus look must report children_running, not plan_ready, when L2/L3 descendants are active and no plan approval is pending; got {}",
        state.state
    );
    drop(listener);
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

#[test]
fn bus_controls_agree_with_visible_dock_buttons() {
    let session_id = "s375-ctrl";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_look_state(SessionLookState {
        state: "plan_ready".into(),
        plan: Some("# Exclusive plan\n\nApprove this exclusive plan.\n".into()),
        pending_approval: None,
        descendants: Vec::new(),
        ..SessionLookState::default()
    });
    unregister_live(session_id);
    let rows = controls(look_req(&xdg, &grok_home, session_id)).expect("controls");
    assert!(
        !rows.is_empty(),
        "controls: [] while a dock is shown is a fail; plan_ready must list visible dock buttons, got {rows:?}"
    );
    let ids = control_ids(&rows);
    for needed in ["plan.approve", "plan.revise", "plan.comment", "plan.exit"] {
        assert!(
            ids.contains(&needed),
            "bus controls must agree with visible dock buttons; missing {needed} in {ids:?}"
        );
    }
    drop(listener);
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}
