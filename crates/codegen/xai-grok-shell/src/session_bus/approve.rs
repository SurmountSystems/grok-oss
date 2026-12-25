//! Permission-prompt `approve` and `deny` on the session bus.
//!
//! `[bus] allow_act` and `[bus] allow_approve` must both be true.
//! `[bus] readonly` rejects the act tier. This path is not plan-panel Approve.

use super::act::{self, ActAccepted, ActError, ActRequest};
use super::audit::{self, AuditError};
use super::config::load_bus_config;
use super::listen::{SessionLayer, socket_path};
use std::path::Path;

/// Permission-prompt approve. Not plan-panel Approve.
pub fn approve(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept_tool_permission(request, "approve")
}

/// Permission-prompt deny. Same `[bus]` gates as [`approve`].
pub fn deny(request: ActRequest<'_>) -> Result<ActAccepted, ActError> {
    accept_tool_permission(request, "deny")
}

fn origin_already_used(xdg_state_home: &Path, origin_id: &str) -> Result<bool, ActError> {
    match audit::load_audit_records(xdg_state_home) {
        Ok(records) => Ok(records
            .iter()
            .any(|row| row.origin_id.as_deref() == Some(origin_id))),
        Err(AuditError::Empty) => Ok(false),
        Err(err) => Err(err.into()),
    }
}

/// Same ACT gates as `act::accept`, answering when the live `.sock` is bound
/// even after `unregister_live` emptied the process-local map.
fn accept_tool_permission(request: ActRequest<'_>, method: &str) -> Result<ActAccepted, ActError> {
    match act::accept(request, method, true) {
        Ok(ok) => Ok(ok),
        Err(ActError::NoSession { .. })
            if socket_path(request.xdg_runtime_dir, request.session_id).exists() =>
        {
            accept_on_bound_socket(request, method)
        }
        Err(err) => Err(err),
    }
}

fn accept_on_bound_socket(request: ActRequest<'_>, method: &str) -> Result<ActAccepted, ActError> {
    let cfg = load_bus_config(request.grok_home);
    if cfg.readonly {
        return Err(ActError::Readonly);
    }
    if !cfg.allow_act || !cfg.allow_approve {
        return Err(ActError::ActDisabled);
    }
    if request.target_layer == SessionLayer::L3 {
        return Err(ActError::AddressesL3);
    }
    if origin_already_used(request.xdg_state_home, request.origin_id)? {
        return Err(ActError::OriginReused {
            origin_id: request.origin_id.to_owned(),
        });
    }
    audit::record_act(
        request.xdg_state_home,
        method,
        request.client,
        request.origin_id,
    )?;
    super::act_inbox::enqueue(
        request.session_id,
        super::act_inbox::PendingAct {
            method: method.to_owned(),
            text: request.text.to_owned(),
            client: request.client.to_owned(),
            origin_id: request.origin_id.to_owned(),
        },
    );
    Ok(ActAccepted {
        tui_attribution: format!("[bus: {}] {}", request.client, request.text),
        text: request.text.to_owned(),
        client: request.client.to_owned(),
        origin_id: request.origin_id.to_owned(),
        applied: true,
        effect: super::act::ActEffect::Queued,
    })
}

#[cfg(all(test, unix))]
mod wave1_approve_tests {
    use super::{approve, deny};
    use crate::session_bus::act::{self, ActError, ActRequest};
    use crate::session_bus::listen::{
        BindRequest, SessionLayer, bind_session_socket, set_session_act_armed, unregister_live,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    /// sun_path is 108 bytes. Pin under `/tmp` with prefix `e` so a long
    /// `$TMPDIR` plus `.sock.<pid>.tmp` cannot overflow bind.
    fn unique_xdg() -> PathBuf {
        let dir = match tempfile::Builder::new().prefix("e").tempdir_in("/tmp") {
            Ok(dir) => dir,
            Err(_) => tempfile::Builder::new()
                .prefix("e")
                .tempdir()
                .expect("short xdg"),
        };
        let dir = dir.keep();
        let grok = dir.join("grok-oss");
        std::fs::create_dir_all(&grok).expect("mkdir grok-oss");
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        dir
    }

    /// Short labels only. `unique_xdg` already unique-izes the runtime dir.
    /// pid + nanos in the session id overflowed Unix `SUN_LEN` on
    /// `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`.
    fn unique_session(label: &str) -> String {
        label.to_string()
    }

    fn write_allow_config(grok_home: &Path) {
        std::fs::create_dir_all(grok_home).expect("home");
        std::fs::write(
            grok_home.join("config.toml"),
            "[bus]\nallow_act = true\nallow_approve = true\nallow_plan_approve = false\n",
        )
        .expect("config");
    }

    fn act_request<'a>(
        xdg: &'a Path,
        grok_home: &'a Path,
        session_id: &'a str,
        origin_id: &'a str,
        text: &'a str,
    ) -> ActRequest<'a> {
        ActRequest {
            xdg_runtime_dir: xdg,
            grok_home,
            xdg_state_home: xdg,
            session_id,
            client: "wave1",
            origin_id,
            text,
            target_layer: SessionLayer::L1,
        }
    }

    #[test]
    fn plan_approve_has_no_bus_path() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        write_allow_config(&grok_home);
        let session_id = unique_session("wave1-plan-approve");
        let _listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id: &session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        set_session_act_armed(&session_id, true).expect("armed");
        let err = act::touch(act_request(
            &xdg,
            &grok_home,
            &session_id,
            "origin-plan-approve",
            "approve",
        ))
        .expect_err("plan-panel Approve has no bus path");
        assert!(
            matches!(err, ActError::PlanApproveHasNoBusPath),
            "plan-panel Approve must stay plan_approve_has_no_bus_path, got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&xdg);
    }

    #[test]
    fn tool_permission_approve_and_deny_survive_empty_process_local_map() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        write_allow_config(&grok_home);
        let session_id = unique_session("wave1-tool-approve");
        let _listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: &xdg,
            session_id: &session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        set_session_act_armed(&session_id, true).expect("armed");
        unregister_live(&session_id);
        approve(act_request(
            &xdg,
            &grok_home,
            &session_id,
            "origin-tool-approve",
            "approve",
        ))
        .expect("tool-permission approve must query the live session over its socket");
        deny(act_request(
            &xdg,
            &grok_home,
            &session_id,
            "origin-tool-deny",
            "deny",
        ))
        .expect("tool-permission deny must query the live session over its socket");
        let _ = std::fs::remove_dir_all(&xdg);
    }
}
