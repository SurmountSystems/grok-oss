//! `[bus]` in `~/.grok/config.toml`. `allow_act`, `allow_approve`,
//! `allow_plan_approve`, and `readonly` default false.
//! `refused_sign_in_emails` defaults to an empty vec. Config-only sending is
//! on only when both ingest keys are Some after trim and neither is empty.
//! `resolved_ingest_host_and_command` merges non-empty trimmed env over those
//! fields; empty or missing env leaves the config field.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Env key that overrides `[bus] ingest_host` when non-empty after trim.
pub const GROK_BUS_INGEST_HOST: &str = "GROK_BUS_INGEST_HOST";
/// Env key that overrides `[bus] ingest_command` when non-empty after trim.
pub const GROK_BUS_INGEST_COMMAND: &str = "GROK_BUS_INGEST_COMMAND";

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

fn resolved_ingest_side(
    config: Option<&str>,
    env: &dyn Fn(&str) -> Option<String>,
    env_key: &str,
) -> String {
    let from_env = env(env_key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = from_env {
        value
    } else {
        config.unwrap_or("").trim().to_string()
    }
}

/// Non-empty trimmed env overrides the matching config field.
/// Empty or missing env leaves the config field.
/// Returns None when either host or command is empty after that merge.
#[must_use]
pub fn resolved_ingest_host_and_command(
    cfg: &BusConfig,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<(String, String)> {
    let host = resolved_ingest_side(cfg.ingest_host.as_deref(), env, GROK_BUS_INGEST_HOST);
    let command = resolved_ingest_side(cfg.ingest_command.as_deref(), env, GROK_BUS_INGEST_COMMAND);
    if host.is_empty() || command.is_empty() {
        None
    } else {
        Some((host, command))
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

#[cfg(test)]
mod resolved_ingest_tests {
    use super::*;
    use std::collections::HashMap;

    fn env_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        move |key: &str| map.get(key).cloned()
    }

    #[test]
    fn resolved_ingest_host_env_overrides_config() {
        let cfg = parse_bus_config(
            "[bus]\ningest_host = \"config-host\"\ningest_command = \"config-command\"\n",
        );
        let env = env_from(&[(GROK_BUS_INGEST_HOST, "  env-host  ")]);
        assert_eq!(
            resolved_ingest_host_and_command(&cfg, &env),
            Some(("env-host".into(), "config-command".into())),
            "non-empty trimmed GROK_BUS_INGEST_HOST must override ingest_host"
        );
        assert_eq!(
            cfg.ingest_host_and_command(),
            Some(("config-host", "config-command")),
            "config-only ingest_host_and_command must ignore env"
        );
    }

    #[test]
    fn resolved_ingest_command_env_overrides_config() {
        let cfg = parse_bus_config(
            "[bus]\ningest_host = \"config-host\"\ningest_command = \"config-command\"\n",
        );
        let env = env_from(&[(GROK_BUS_INGEST_COMMAND, "  env-command  ")]);
        assert_eq!(
            resolved_ingest_host_and_command(&cfg, &env),
            Some(("config-host".into(), "env-command".into())),
            "non-empty trimmed GROK_BUS_INGEST_COMMAND must override ingest_command"
        );
        assert_eq!(
            cfg.ingest_host_and_command(),
            Some(("config-host", "config-command")),
            "config-only ingest_host_and_command must ignore env"
        );
    }

    #[test]
    fn resolved_ingest_empty_env_does_not_override() {
        let cfg = parse_bus_config(
            "[bus]\ningest_host = \"config-host\"\ningest_command = \"config-command\"\n",
        );
        let empty_and_ws =
            env_from(&[(GROK_BUS_INGEST_HOST, ""), (GROK_BUS_INGEST_COMMAND, "   ")]);
        assert_eq!(
            resolved_ingest_host_and_command(&cfg, &empty_and_ws),
            Some(("config-host".into(), "config-command".into())),
            "empty or whitespace env must leave the config field"
        );
        let missing = env_from(&[]);
        assert_eq!(
            resolved_ingest_host_and_command(&cfg, &missing),
            Some(("config-host".into(), "config-command".into())),
            "missing env must leave the config field"
        );
        assert!(
            cfg.ingest_sending_is_on(),
            "config-only sending stays on when both TOML keys are set"
        );
    }

    #[test]
    fn resolved_ingest_off_when_either_side_empty() {
        let empty = parse_bus_config("[bus]\nallow_act = true\n");
        let missing = env_from(&[]);
        assert_eq!(
            resolved_ingest_host_and_command(&empty, &missing),
            None,
            "unconfigured must stay off"
        );
        let host_only = parse_bus_config("[bus]\ningest_host = \"config-host\"\n");
        assert_eq!(
            resolved_ingest_host_and_command(&host_only, &missing),
            None,
            "host without command must stay off"
        );
        let command_only = parse_bus_config("[bus]\ningest_command = \"config-command\"\n");
        assert_eq!(
            resolved_ingest_host_and_command(&command_only, &missing),
            None,
            "command without host must stay off"
        );
        let env_host_only = env_from(&[(GROK_BUS_INGEST_HOST, "env-host")]);
        assert_eq!(
            resolved_ingest_host_and_command(&empty, &env_host_only),
            None,
            "env host without command must stay off"
        );
        let env_command_only = env_from(&[(GROK_BUS_INGEST_COMMAND, "env-command")]);
        assert_eq!(
            resolved_ingest_host_and_command(&empty, &env_command_only),
            None,
            "env command without host must stay off"
        );
        let blank_config =
            parse_bus_config("[bus]\ningest_host = \"  \"\ningest_command = \"config-command\"\n");
        assert_eq!(
            resolved_ingest_host_and_command(&blank_config, &missing),
            None,
            "whitespace config host must stay off"
        );
        assert!(!empty.ingest_sending_is_on());
        assert!(!host_only.ingest_sending_is_on());
        assert!(!command_only.ingest_sending_is_on());
        assert!(!blank_config.ingest_sending_is_on());
    }

    #[test]
    fn resolved_ingest_on_when_config_and_env_each_supply_one_side() {
        let host_from_config = parse_bus_config("[bus]\ningest_host = \"config-host\"\n");
        let env_command = env_from(&[(GROK_BUS_INGEST_COMMAND, "env-command")]);
        assert_eq!(
            resolved_ingest_host_and_command(&host_from_config, &env_command),
            Some(("config-host".into(), "env-command".into())),
            "config host plus env command must turn sending on"
        );
        let command_from_config = parse_bus_config("[bus]\ningest_command = \"config-command\"\n");
        let env_host = env_from(&[(GROK_BUS_INGEST_HOST, "env-host")]);
        assert_eq!(
            resolved_ingest_host_and_command(&command_from_config, &env_host),
            Some(("env-host".into(), "config-command".into())),
            "env host plus config command must turn sending on"
        );
        assert!(
            !host_from_config.ingest_sending_is_on(),
            "config-only sending stays off when command is missing"
        );
        assert!(
            !command_from_config.ingest_sending_is_on(),
            "config-only sending stays off when host is missing"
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
        let session_id = unique_session("plan-approve-false");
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
        let session_id = unique_session("plan-approve-true");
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
