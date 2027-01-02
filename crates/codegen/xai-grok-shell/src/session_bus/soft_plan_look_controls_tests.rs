//! Named look/controls contracts after `/plan --soft`.
//!
//! Soft Isolated Preview is not exclusive `/plan`. When L2/L3 descendants are
//! active and no plan approval is pending, `look` reports `children_running`,
//! not `plan_ready`. `controls` must agree with visible dock buttons.

use super::{BusControl, LookRequest, controls, look, plan, plan_inventory};
use crate::session_bus::act::{self, ActRequest};
use crate::session_bus::act_inbox;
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

/// `/plan --soft` stdin whose first word is `Read` (mints `read-...-<ULID>.md`).
const PLAN_SOFT_READ: &str = "/plan --soft Read the auth module";
const READ_SLUG: &str = "read-the-auth-module-01ARZ3NDEKTSV4RRFFQ69G5FAV.md";
const PLAN_ULID: &str = "plan-01ARZ3NDEKTSV4RRFFQ69G5FAV.md";
const PLAN_CTA_IDS: [&str; 4] = ["plan.approve", "plan.revise", "plan.comment", "plan.exit"];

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

fn write_act_config(grok_home: &Path) {
    std::fs::write(
        grok_home.join("config.toml"),
        "[bus]\nallow_act = true\nallow_approve = false\n",
    )
    .expect("write bus config");
}

fn session_dir_for(grok_home: &Path, session_id: &str) -> PathBuf {
    let dir = grok_home
        .join("sessions")
        .join("%2Ftmp%2Fworkspace")
        .join(session_id);
    std::fs::create_dir_all(&dir).expect("session dir");
    dir
}

fn act_req<'a>(
    xdg: &'a Path,
    grok_home: &'a Path,
    session_id: &'a str,
    origin_id: &'a str,
    text: &'a str,
) -> ActRequest<'a> {
    ActRequest {
        xdg_runtime_dir: xdg,
        grok_home,
        xdg_state_home: grok_home,
        session_id,
        client: "377-soft",
        origin_id,
        text,
        target_layer: SessionLayer::L1,
    }
}

/// Enqueue `/plan --soft Read ...` via `act::type_text` + `act::key` Enter.
fn type_submit_plan_soft_read(xdg: &Path, grok_home: &Path, session_id: &str) {
    write_act_config(grok_home);
    let type_origin = format!("{session_id}-type");
    let key_origin = format!("{session_id}-key");
    act::with_skip_apply_wait(|| {
        act::type_text(act_req(
            xdg,
            grok_home,
            session_id,
            &type_origin,
            PLAN_SOFT_READ,
        ))
        .expect("bus type of /plan --soft Read ... must enqueue");
        act::key(act_req(xdg, grok_home, session_id, &key_origin, "Enter"))
            .expect("bus key Enter must enqueue submit");
    });
    let pending = act_inbox::take(session_id);
    assert_eq!(
        pending.len(),
        2,
        "type+submit must enqueue type then Enter, not leftover Idle tick_toast; got {pending:?}"
    );
    assert_eq!(pending[0].method, "type");
    assert_eq!(
        pending[0].text, PLAN_SOFT_READ,
        "first act must be type of /plan --soft Read ...; got {:?}",
        pending[0].text
    );
    assert_eq!(pending[1].method, "key");
    assert_eq!(
        pending[1].text, "Enter",
        "second act must be Enter submit; got {:?}",
        pending[1].text
    );
}

/// Post-submit Isolated Preview snapshot: dock_open on missing `read-...-<ULID>.md`
/// plus a 0-byte `plan-<ULID>.md`. Does not create the slugged markdown file.
fn apply_missing_read_slug_zero_byte_plan_snapshot(grok_home: &Path, session_id: &str) -> PathBuf {
    let session_dir = session_dir_for(grok_home, session_id);
    let plan_ulid_path = session_dir.join(PLAN_ULID);
    std::fs::write(&plan_ulid_path, "").expect("0-byte plan-<ULID>.md");
    assert_eq!(
        std::fs::metadata(&plan_ulid_path)
            .expect("plan-<ULID>.md metadata")
            .len(),
        0,
        "fixture plan-<ULID>.md must be 0-byte"
    );
    let slug_path = session_dir.join(READ_SLUG);
    assert!(
        !slug_path.exists(),
        "fixture must not create the missing read slug {}",
        slug_path.display()
    );
    let db = grok_home.join(crate::grok_oss::GROK_OSS_DB_FILE);
    let store = crate::grok_oss::open_at(&db).expect("open grok_oss.db");
    store
        .set_session_plan_dock_open(session_id, READ_SLUG, true)
        .expect("persist dock_open on missing read slug");
    assert!(
        store.session_plan_is_dock_open(session_id, READ_SLUG),
        "fixture must persist dock_open on the missing read slug"
    );
    drop(store);
    session_dir
}

fn isolated_preview_look_state() -> SessionLookState {
    SessionLookState {
        state: "plan_ready".into(),
        plan: Some(DRAFTING_PLACEHOLDER.into()),
        pending_approval: None,
        descendants: Vec::new(),
        ..SessionLookState::default()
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

#[test]
fn bus_plan_inventory_does_not_report_dock_open_on_missing_read_slug_when_only_zero_byte_plan_ulid_exists()
 {
    let session_id = "s377-inv";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_act_armed(true);
    type_submit_plan_soft_read(&xdg, &grok_home, session_id);
    let session_dir = apply_missing_read_slug_zero_byte_plan_snapshot(&grok_home, session_id);
    listener.set_look_state(isolated_preview_look_state());
    let req = look_req(&xdg, &grok_home, session_id);
    let slug_path = session_dir.join(READ_SLUG);
    let plan_ulid_path = session_dir.join(PLAN_ULID);
    assert!(
        !slug_path.is_file(),
        "inventory path for {READ_SLUG} must not be a file"
    );
    assert!(
        plan_ulid_path.is_file(),
        "session dir must have 0-byte {PLAN_ULID}"
    );

    let entries = plan_inventory(req);
    for entry in &entries {
        if !entry.path.is_file() {
            assert!(
                !entry.dock_open,
                "plan_inventory must not report dock_open true for a slugged identity whose inventory path is not a file, while session dir only has 0-byte plan-<ULID>.md; identity={} path={}",
                entry.identity,
                entry.path.display()
            );
        }
    }
    if let Some(slug) = entries.iter().find(|entry| entry.identity == READ_SLUG) {
        assert!(
            !slug.dock_open,
            "plan_inventory must not report dock_open true for missing {READ_SLUG}; path={} is_file={}",
            slug.path.display(),
            slug.path.is_file()
        );
        assert_eq!(
            slug.path, slug_path,
            "inventory path must be the session_dir slug, not docs/features"
        );
    }

    let (top_path, _body) = plan(req);
    assert_ne!(
        top_path,
        slug_path,
        "top-level plan() path must not diverge onto the missing read slug {}",
        slug_path.display()
    );
    unregister_live(session_id);
    drop(listener);
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}

#[test]
fn bus_controls_match_visible_soft_plan_ctas_after_plan_soft_submit_with_no_descendants() {
    let session_id = "s377-ctl";
    let (xdg, grok_home, mut listener) = bind_l1(session_id);
    listener.set_act_armed(true);
    type_submit_plan_soft_read(&xdg, &grok_home, session_id);
    let session_dir = apply_missing_read_slug_zero_byte_plan_snapshot(&grok_home, session_id);
    let slug_path = session_dir.join(READ_SLUG);
    listener.set_look_state(isolated_preview_look_state());
    let req = look_req(&xdg, &grok_home, session_id);
    let state = look(req).expect("look after Isolated Preview type+submit");
    assert!(
        state.descendants.is_empty(),
        "Isolated Preview type+submit fixture has n: 0 descendants; got {:?}",
        state.descendants
    );
    let look_norm = normalize_look_state(&state.state);
    let rows = controls(req).expect("controls after Isolated Preview type+submit");
    let ids = control_ids(&rows);

    // Isolated Preview paints Approve/Comment/Revise/Exit while look is exclusive
    // plan_ready (is_plan_viewer). Isolated Preview drafting is a side pane; those
    // four are not drawn while L1 is mid-turn. The miss is before bus touch exit.
    let four_dock_buttons_drawn = look_norm == "plan_ready";
    if look_norm == "plan_ready" && four_dock_buttons_drawn {
        assert!(
            !rows.is_empty(),
            "methods::controls must not be [] while look is plan_ready and the four dock buttons exist; got {rows:?}"
        );
        for needed in PLAN_CTA_IDS {
            assert!(
                ids.contains(&needed),
                "bus controls must match visible Isolated Preview CTAs; missing {needed} in {ids:?}"
            );
        }
    }
    if look_norm != "plan_ready" && four_dock_buttons_drawn {
        assert!(
            !rows.is_empty(),
            "Empty controls + drawn Approve/Comment/Revise/Exit is the fail; look={} controls={ids:?}",
            state.state
        );
    }
    assert!(
        rows.is_empty() || slug_path.is_file(),
        "Isolated Preview after /plan --soft type+submit with n:0 must not advertise exclusive dock CTAs against a missing slugged file; look={} controls={ids:?} path={}",
        state.state,
        slug_path.display()
    );
    assert_ne!(
        look_norm, "plan_ready",
        "Isolated Preview after /plan --soft type+submit with n:0 is not exclusive /plan; look must not stay plan_ready while descendants are empty; got {}",
        state.state
    );
    unregister_live(session_id);
    drop(listener);
    let _ = std::fs::remove_dir_all(&xdg);
    let _ = std::fs::remove_dir_all(&grok_home);
}
