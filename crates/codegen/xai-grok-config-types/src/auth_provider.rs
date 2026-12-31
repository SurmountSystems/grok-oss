//! Model auth-provider config (`[auth_provider.<name>]`), a leaf type shared by
//! the login flow and `agent::config`. It lives here so neither side needs to
//! depend on the other.

/// Who owns sign-in and credential storage for this named provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthSignInOwner {
    /// grok-oss mints and stores credentials for this table.
    #[default]
    GrokOss,
    /// OpenCode ACP owns sign-in. grok-oss must not mint or store that host's secrets.
    Opencode,
}

/// Limits pool for this provider. Gemini / Google AI Ultra stay off SpaceXAI / xAI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitsPlan {
    Gemini,
    Spacexai,
}

/// One named `[auth_provider.<name>]` table, honored only from the trusted config layers (`parse_auth_providers`).
/// A new field here needs a `parse_auth_providers` warning decision.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct AuthProviderConfig {
    /// Command to run; without `args` it uses the platform shell, with `args` it execs directly.
    pub command: String,
    /// Command arguments; when set (even empty) the command execs directly.
    pub args: Option<Vec<String>>,
    /// Fallback token lifetime used when the output carries no `expires_in`.
    pub token_ttl_secs: Option<u64>,
    /// Max seconds to wait for the command (default 30, clamped to 1..=600).
    pub timeout_secs: Option<u64>,
    /// Working directory for the command; a leading `~` expands to home.
    pub cwd: Option<String>,
    /// Who owns sign-in for this table. Default grok-oss.
    pub owns_sign_in: AuthSignInOwner,
    /// Optional limits pool. `None` is a grok-oss mint helper with no OpenCode plan.
    pub limits_plan: Option<LimitsPlan>,
}

impl AuthProviderConfig {
    pub fn is_usable(&self) -> bool {
        self.opencode_owns_sign_in() || !self.command.trim().is_empty()
    }

    pub fn opencode_owns_sign_in(&self) -> bool {
        matches!(self.owns_sign_in, AuthSignInOwner::Opencode)
    }

    pub fn grok_oss_handles_credentials(&self) -> bool {
        !self.opencode_owns_sign_in()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_acp_config_is_backward_compatible_with_existing_backends() {
        let existing: AuthProviderConfig = toml::from_str(
            r#"
            command = "printf token"
            token_ttl_secs = 3600
            timeout_secs = 30
            cwd = "/tmp"
            "#,
        )
        .unwrap();
        assert_eq!(existing.command, "printf token");
        assert_eq!(existing.token_ttl_secs, Some(3600));
        assert_eq!(existing.timeout_secs, Some(30));
        assert_eq!(existing.cwd.as_deref(), Some("/tmp"));
        assert!(existing.is_usable());
        assert!(!existing.opencode_owns_sign_in());
        assert_eq!(existing.limits_plan, None);

        let default = AuthProviderConfig::default();
        assert!(!default.is_usable());
        assert!(!default.opencode_owns_sign_in());
        assert_eq!(default.owns_sign_in, AuthSignInOwner::GrokOss);
        assert_eq!(default.limits_plan, None);

        let opencode: AuthProviderConfig = toml::from_str(
            r#"
            owns_sign_in = "opencode"
            limits_plan = "gemini"
            "#,
        )
        .unwrap();
        assert!(
            opencode.opencode_owns_sign_in(),
            "OpenCode ACP owns sign-in; grok-oss must not mint or store that host's secrets"
        );
        assert!(
            opencode.is_usable(),
            "OpenCode-owned sign-in does not need a grok-oss mint command"
        );
        assert!(opencode.command.is_empty());
        assert!(!opencode.grok_oss_handles_credentials());
        assert_eq!(opencode.limits_plan, Some(LimitsPlan::Gemini));
        assert_ne!(
            opencode.limits_plan,
            Some(LimitsPlan::Spacexai),
            "Gemini / Google AI Ultra limits stay off the SpaceXAI / xAI pool"
        );
    }
}
