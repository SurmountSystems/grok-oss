//! `[bus]` in `~/.grok/config.toml`. `allow_act`, `allow_approve`,
//! `allow_plan_approve`, and `readonly` default false.
//! `refused_sign_in_emails` defaults to an empty vec. Sending is on only
//! when both ingest keys are Some after trim and neither is empty.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Session-bus gates. Flags stay false until config sets them true.
/// `BusConfig` is Clone, not Copy: ingest strings and the refused list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusConfig {
    #[serde(default)]
    pub allow_act: bool,
    #[serde(default)]
    pub allow_approve: bool,
    #[serde(default)]
    pub allow_plan_approve: bool,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default)]
    pub ingest_host: Option<String>,
    #[serde(default)]
    pub ingest_command: Option<String>,
    /// Trimmed, case-insensitive compare at sign-in. Empty or missing refuses nothing.
    #[serde(default)]
    pub refused_sign_in_emails: Vec<String>,
    /// Fallback bus client id/display when env and identity file are absent.
    #[serde(default)]
    pub client_name: Option<String>,
    /// Optional identity JSON path. Relative paths are resolved from `$GROK_HOME`.
    #[serde(default)]
    pub client_identity_file: Option<String>,
}

impl BusConfig {
    /// Sending is on only when both keys are present after trim and neither is empty.
    #[must_use]
    pub fn ingest_sending_is_on(&self) -> bool {
        self.ingest_host_and_command().is_some()
    }

    /// Trimmed host and command when sending is on.
    #[must_use]
    pub fn ingest_host_and_command(&self) -> Option<(&str, &str)> {
        let host = self.ingest_host.as_deref()?.trim();
        let command = self.ingest_command.as_deref()?.trim();
        if host.is_empty() || command.is_empty() {
            None
        } else {
            Some((host, command))
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct BusConfigFile {
    #[serde(default)]
    bus: BusConfig,
}

/// Parse a config.toml document. Missing `[bus]` yields default flags.
#[must_use]
pub fn parse_bus_config(toml_text: &str) -> BusConfig {
    toml::from_str::<BusConfigFile>(toml_text)
        .map(|file| file.bus)
        .unwrap_or_default()
}

/// Load `[bus]` from `$GROK_HOME/config.toml`. Missing file yields defaults.
#[must_use]
pub fn load_bus_config(grok_home: &Path) -> BusConfig {
    let path = grok_home.join("config.toml");
    let Ok(text) = std::fs::read_to_string(path) else {
        return BusConfig::default();
    };
    parse_bus_config(&text)
}

#[cfg(test)]
mod parse_tests {
    use super::*;

    #[test]
    fn missing_allow_plan_approve_key_defaults_false() {
        let cfg = parse_bus_config("[bus]\nallow_act = true\n");
        assert!(
            !cfg.allow_plan_approve,
            "missing allow_plan_approve must default false"
        );
    }

    #[test]
    fn allow_plan_approve_false_is_explicit() {
        let cfg = parse_bus_config("[bus]\nallow_plan_approve = false\n");
        assert!(!cfg.allow_plan_approve);
        let copy: BusConfig = cfg.clone();
        assert!(!copy.allow_plan_approve);
    }

    #[test]
    fn allow_plan_approve_true_parses() {
        let cfg = parse_bus_config("[bus]\nallow_plan_approve = true\n");
        assert!(cfg.allow_plan_approve);
    }

    #[test]
    fn refused_sign_in_emails_missing_or_empty_parses_as_empty_vec() {
        let missing = parse_bus_config("[bus]\nallow_act = true\n");
        assert!(
            missing.refused_sign_in_emails.is_empty(),
            "missing refused_sign_in_emails must default empty"
        );
        let empty_arr = parse_bus_config("[bus]\nrefused_sign_in_emails = []\n");
        assert!(empty_arr.refused_sign_in_emails.is_empty());
        let absent_table = parse_bus_config("");
        assert!(absent_table.refused_sign_in_emails.is_empty());
        let parsed = parse_bus_config(
            "[bus]\nrefused_sign_in_emails = [\"user@example.com\", \"ops@example.com\"]\n",
        );
        assert_eq!(
            parsed.refused_sign_in_emails,
            vec!["user@example.com", "ops@example.com"]
        );
    }

    #[test]
    fn ingest_keys_missing_or_blank_turn_sending_off() {
        let missing = parse_bus_config("[bus]\nallow_act = true\n");
        assert!(!missing.ingest_sending_is_on());
        let host_only = parse_bus_config("[bus]\ningest_host = \"example-host\"\n");
        assert!(!host_only.ingest_sending_is_on());
        let command_only = parse_bus_config("[bus]\ningest_command = \"example-ingest-command\"\n");
        assert!(!command_only.ingest_sending_is_on());
        let blank = parse_bus_config(
            "[bus]\ningest_host = \"  \"\ningest_command = \"example-ingest-command\"\n",
        );
        assert!(!blank.ingest_sending_is_on());
        let on = parse_bus_config(
            "[bus]\ningest_host = \"example-host\"\ningest_command = \"example-ingest-command\"\n",
        );
        assert!(on.ingest_sending_is_on());
        assert_eq!(
            on.ingest_host_and_command(),
            Some(("example-host", "example-ingest-command"))
        );
    }
}

#[cfg(all(test, unix))]
mod plan_approve_touch_tests {
    use crate::session_bus::act::{self, ActError, ActRequest};
    use crate::session_bus::listen::{
        BindRequest, SessionLayer, SessionListener, bind_session_socket, set_session_act_armed,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    fn unique_xdg() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "grok-bus-plan-approve-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let grok = dir.join("grok-oss");
        std::fs::create_dir_all(&grok).expect("mkdir grok-oss");
        std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o700)).expect("chmod");
        dir
    }

    fn write_config(grok_home: &Path, body: &str) {
        std::fs::create_dir_all(grok_home).expect("home");
        std::fs::write(grok_home.join("config.toml"), body).expect("config");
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
            client: "plan-approve",
            origin_id,
            text,
            target_layer: SessionLayer::L1,
        }
    }

    fn bind_armed(xdg: &Path, session_id: &str) -> SessionListener {
        let listener = bind_session_socket(BindRequest {
            xdg_runtime_dir: xdg,
            session_id,
            layer: SessionLayer::L1,
        })
        .expect("bind");
        set_session_act_armed(session_id, true).expect("armed");
        listener
    }

    #[test]
    fn plan_approve_has_no_bus_path() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        write_config(
            &grok_home,
            "[bus]\nallow_act = true\nallow_plan_approve = false\n",
        );
        let session_id = format!("plan-approve-false-{}", std::process::id());
        let _listener = bind_armed(&xdg, &session_id);
        let err = act::touch(act_request(
            &xdg,
            &grok_home,
            &session_id,
            "origin-plan-approve-false",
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
    fn allow_plan_approve_true_accepts_touch_approve() {
        let xdg = unique_xdg();
        let grok_home = xdg.join("home");
        write_config(
            &grok_home,
            "[bus]\nallow_act = true\nallow_plan_approve = true\n",
        );
        let session_id = format!("plan-approve-true-{}", std::process::id());
        let _listener = bind_armed(&xdg, &session_id);
        let accepted = act::touch(act_request(
            &xdg,
            &grok_home,
            &session_id,
            "origin-plan-approve-true",
            "approve",
        ))
        .expect("allow_plan_approve accepts touch approve");
        assert_eq!(accepted.text, "approve");
        let _ = std::fs::remove_dir_all(&xdg);
    }
}
