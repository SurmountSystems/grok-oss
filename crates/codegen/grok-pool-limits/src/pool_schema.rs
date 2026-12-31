//! Pure non-secret SuperGrok pool file schema and keyring URL conventions.

use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Filename under `$GROK_HOME`.
pub const POOL_FILE_NAME: &str = "supergrok_pool.json";

/// Default wait when a caller observes a rate limit without a reset time.
pub const DEFAULT_LIMIT_WAIT: Duration = Duration::from_secs(60);

/// CredentialsStore URL for a pool session secret.
pub fn pool_secret_url(user_id: &str) -> String {
    format!("supergrok-pool:{user_id}")
}

/// CredentialsStore URL for a pool refresh token.
pub fn pool_refresh_url(user_id: &str) -> String {
    format!("supergrok-pool:{user_id}#refresh_token")
}

/// CredentialsStore URL for a pool slot's pairing label: "<env>|<email>", local only (#329).
/// It ties the slot's secret items to one environment (test or prod) and one email.
pub fn pool_pairing_url(user_id: &str) -> String {
    format!("supergrok-pool:{user_id}#pairing")
}

/// One pool row (no secrets).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PoolSlot {
    pub email: String,
    pub user_id: String,
    /// Failover order. Unbounded: the pool has no cap (#326).
    pub order: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<Timestamp>,
    /// How this slot signed in, recorded by `grok-oss login --pool` so a
    /// refresh uses this slot's own identity provider and principal, never
    /// another login's. Slots stored before this field have None.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<PoolSignIn>,
    /// A failed token refresh is not retried before this time (backoff, so a
    /// slot that needs a new sign-in is not hit on every poll).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_blocked_until: Option<Timestamp>,
    /// Short reason name for the block ("rejected", "network", ...). No secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_blocked_reason: Option<String>,
    /// Optional per-account plan name from the pool file. Refresh must not
    /// overwrite it; email replacement copies it onto the new slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_label: Option<String>,
}

/// Non-secret sign-in details for one pool slot (no tokens).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PoolSignIn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc_issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

impl PoolSignIn {
    /// Sign-in details built from optional raw fields. None when all fields are empty.
    pub fn from_fields(
        oidc_issuer: Option<&str>,
        oidc_client_id: Option<&str>,
        principal_type: Option<&str>,
        principal_id: Option<&str>,
        team_id: Option<&str>,
    ) -> Option<Self> {
        let sign_in = Self {
            oidc_issuer: non_empty(oidc_issuer),
            oidc_client_id: non_empty(oidc_client_id),
            principal_type: non_empty(principal_type),
            principal_id: non_empty(principal_id),
            team_id: non_empty(team_id),
        };
        (sign_in != Self::default()).then_some(sign_in)
    }

    /// True when a refresh can run: issuer and client id are both known.
    pub fn can_refresh(&self) -> bool {
        self.oidc_issuer.is_some() && self.oidc_client_id.is_some()
    }

    /// Issuer and client id read from the slot's own access token claims
    /// (`iss`, and `azp` or `client_id`). Local decode only, no network and no
    /// signature check: the result is used only to pick where to send this
    /// slot's own refresh token. Principal fields come from the same claims
    /// when present (old team slots recover their team principal). Returns None
    /// when the token is not a JWT or lacks either claim.
    pub fn from_token_claims(token: &str) -> Option<Self> {
        let claims = Self::decode_claims(token)?;
        let claim = |name: &str| non_empty(claims.get(name).and_then(|v| v.as_str()));
        let principal = Self::principal_from_token_claims(token).unwrap_or_default();
        let sign_in = Self {
            oidc_issuer: claim("iss"),
            oidc_client_id: claim("azp").or_else(|| claim("client_id")),
            ..principal
        };
        sign_in.can_refresh().then_some(sign_in)
    }

    /// Only the principal fields (`principal_type`, `principal_id`, `team_id`)
    /// from the access token claims, the same claims the login peeks at. Local
    /// decode, no network, no signature check. None when the token carries
    /// no principal.
    pub fn principal_from_token_claims(token: &str) -> Option<Self> {
        let claims = Self::decode_claims(token)?;
        let claim = |name: &str| non_empty(claims.get(name).and_then(|v| v.as_str()));
        let principal = Self {
            oidc_issuer: None,
            oidc_client_id: None,
            principal_type: claim("principal_type").or_else(|| claim("principalType")),
            principal_id: claim("principal_id").or_else(|| claim("principalId")),
            team_id: claim("team_id"),
        };
        (principal != Self::default()).then_some(principal)
    }

    pub fn decode_claims(token: &str) -> Option<serde_json::Value> {
        use base64::Engine;
        let payload_b64 = token.trim().split('.').nth(1)?;
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload_b64.trim_end_matches('='))
            .ok()?;
        serde_json::from_slice(&payload).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn unsigned_jwt(claims: serde_json::Value) -> String {
        use base64::Engine;
        let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let header = enc.encode(br#"{"alg":"none"}"#);
        let payload = enc.encode(claims.to_string().as_bytes());
        format!("{header}.{payload}.sig")
    }

    #[test]
    fn pool_urls_match_keyring_contract() {
        assert_eq!(pool_secret_url("u1"), "supergrok-pool:u1");
        assert_eq!(pool_refresh_url("u1"), "supergrok-pool:u1#refresh_token");
        assert_eq!(pool_pairing_url("u1"), "supergrok-pool:u1#pairing");
    }

    #[test]
    fn sign_in_from_token_claims_extracts_issuer_client_and_principal() {
        let jwt = unsigned_jwt(json!({
            "iss": "https://accounts.x.ai",
            "azp": "client-1",
            "principal_type": "team",
            "principal_id": "p-1",
            "team_id": "t-1"
        }));
        let parsed = PoolSignIn::from_token_claims(&jwt).expect("sign in");
        assert!(parsed.can_refresh());
        assert_eq!(parsed.oidc_issuer.as_deref(), Some("https://accounts.x.ai"));
        assert_eq!(parsed.oidc_client_id.as_deref(), Some("client-1"));
        assert_eq!(parsed.principal_type.as_deref(), Some("team"));
        assert_eq!(parsed.team_id.as_deref(), Some("t-1"));
    }
}
