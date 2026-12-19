//! Detect a per-account plan name from a JWT, then from the pool slot label.
//!
//! JWT `tier` is not a plan name. CCP `subscription_tier_display` is not a plan name.

/// Plan name for this account's own token, then the optional pool `plan_label`.
///
/// Claim order on the unverified JWT payload: `plan_name`, `planName`, `plan`.
/// Each claim is used only when it is a non-empty trimmed string.
/// `config_label` is the slot's `plan_label` (trimmed, non-empty).
pub fn detect_plan(jwt: &str, config_label: Option<&str>) -> Option<String> {
    if let Some(name) = plan_name_from_jwt(jwt) {
        return Some(name);
    }
    trimmed_non_empty(config_label)
}

fn trimmed_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn plan_name_from_jwt(jwt: &str) -> Option<String> {
    let claims = jwt_payload_claims(jwt)?;
    for key in ["plan_name", "planName", "plan"] {
        if let Some(value) = claims.get(key)
            && let Some(name) = json_string_non_empty(value)
        {
            return Some(name);
        }
    }
    None
}

fn json_string_non_empty(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn jwt_payload_claims(jwt: &str) -> Option<serde_json::Value> {
    use base64::Engine;
    let payload_b64 = jwt.split('.').nth(1)?;
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&payload).ok()
}

#[cfg(test)]
mod tests {
    use super::detect_plan;
    use serde_json::json;

    fn unsigned_jwt(claims: serde_json::Value) -> String {
        use base64::Engine;
        let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let header = enc.encode(br#"{"alg":"none"}"#);
        let payload = enc.encode(claims.to_string().as_bytes());
        format!("{header}.{payload}.sig")
    }

    /// Live access-token claim shape: no plan-name claim, `tier` is 5.
    fn live_tier_5_jwt() -> String {
        unsigned_jwt(json!({
            "aud": "test-aud",
            "client_id": "test-client",
            "exp": 9_999_999_999_u64,
            "iat": 1,
            "iss": "https://auth.example-host",
            "jti": "jti-1",
            "principal_id": "prin-1",
            "principal_type": "user",
            "scope": "openid",
            "sub": "user-1",
            "team_id": "team-1",
            "tier": 5
        }))
    }

    #[test]
    fn detect_plan_uses_config_label_when_jwt_is_tier_5_without_plan_name_claim() {
        assert_eq!(
            detect_plan(&live_tier_5_jwt(), Some("Cursor Ultra")).as_deref(),
            Some("Cursor Ultra")
        );
    }

    #[test]
    fn detect_plan_prefers_token_plan_name_over_config_label() {
        let jwt = unsigned_jwt(json!({
            "plan_name": "Team Pro",
            "tier": 5
        }));
        assert_eq!(
            detect_plan(&jwt, Some("Cursor Ultra")).as_deref(),
            Some("Team Pro")
        );
    }

    #[test]
    fn detect_plan_none_when_config_label_empty_or_whitespace() {
        let jwt = live_tier_5_jwt();
        assert_eq!(detect_plan(&jwt, None), None);
        assert_eq!(detect_plan(&jwt, Some("")), None);
        assert_eq!(detect_plan(&jwt, Some("   ")), None);
        assert_eq!(detect_plan(&jwt, Some("\t")), None);
    }

    #[test]
    fn detect_plan_from_jwt_prefers_plan_name_claim() {
        let jwt = unsigned_jwt(json!({
            "plan_name": "Cursor Ultra",
            "planName": "Other Camel",
            "plan": "Other Short"
        }));
        assert_eq!(detect_plan(&jwt, None).as_deref(), Some("Cursor Ultra"));
    }

    #[test]
    #[allow(non_snake_case)]
    fn detect_plan_from_jwt_prefers_planName_claim() {
        let jwt = unsigned_jwt(json!({
            "planName": "Cursor Ultra",
            "plan": "Other Short"
        }));
        assert_eq!(detect_plan(&jwt, None).as_deref(), Some("Cursor Ultra"));
    }

    #[test]
    fn detect_plan_from_jwt_prefers_plan_claim() {
        let jwt = unsigned_jwt(json!({ "plan": "Cursor Ultra" }));
        assert_eq!(detect_plan(&jwt, None).as_deref(), Some("Cursor Ultra"));
    }

    #[test]
    fn detect_plan_from_jwt_passes_through_arbitrary_plan_name() {
        let jwt = unsigned_jwt(json!({ "plan_name": "Team Pro" }));
        assert_eq!(detect_plan(&jwt, None).as_deref(), Some("Team Pro"));
    }

    #[test]
    fn detect_plan_from_jwt_returns_none_when_no_plan_claims() {
        let jwt = unsigned_jwt(json!({
            "sub": "user-1",
            "iss": "https://auth.example-host"
        }));
        assert_eq!(detect_plan(&jwt, None), None);
        assert_eq!(detect_plan("not-a-jwt", None), None);
        assert_eq!(detect_plan("", None), None);
    }

    #[test]
    fn detect_plan_from_jwt_returns_none_for_tier_5_without_plan_name_claim() {
        assert_eq!(detect_plan(&live_tier_5_jwt(), None), None);
    }
}
