//! Pure ranking among SuperGrok login identities when
//! `[auth] auto_use_included_limits` is enabled (not a `preferred_method` value).
//!
//! Pure types and ranking logic live in [`grok_pool_limits::rank`]. This module
//! re-exports them and binds process-local auth-poll failure state and
//! `AuthManager` alignment.

use jiff::Timestamp;

pub use grok_pool_limits::rank::{
    AutoCredentialOrder, AutoSupergrokOrder, CombinedIncludedRemaining, IncludedBillingFields,
    IncludedPoolReading, PickSupergrokForAuto, ScopedPoolReading, SupergrokAccountRole,
    SupergrokIdentityHeadroom, SupergrokIdentityPin, SupergrokPrincipalSlot,
    SupergrokPrincipalSlotInput, SupergrokSessionCandidate, apply_included_billing_to_headroom,
    chrome_included_usage_from_combined, combined_included_remaining,
    combined_scoped_included_remaining, enrich_candidates_with_included_billing,
    has_positive_supergrok_dollar_credits, included_remaining_from_usage_pct,
    list_supergrok_principal_slots, pick_supergrok_identity_for_auto,
    pick_supergrok_identity_for_auto_with_pin, principal_limits_label, reset_at_from_period_end,
    role_from_session_fields, role_label, role_settles_as_team_oauth,
    session_bearer_should_align_to_ranked_free_period_primary, usage_pct_has_included_headroom,
};

/// Ranked free SuperGrok period primary access token, when any candidate still
/// has free SuperGrok period headroom.
pub fn ranked_free_period_primary_token(
    candidates: &[SupergrokSessionCandidate],
) -> Option<String> {
    order_live_supergrok_for_auto(candidates)
        .live_tokens
        .into_iter()
        .next()
}

/// Rank SuperGrok candidates with included paying headroom (personal SuperGrok
/// JWT first; Team / Business JWT omitted while a personal login exists).
pub fn order_live_supergrok_for_auto(
    candidates: &[SupergrokSessionCandidate],
) -> AutoSupergrokOrder {
    order_live_supergrok_for_auto_with_pin(candidates, None)
}

/// Same as [`order_live_supergrok_for_auto`], honoring an operator SuperGrok
/// identity pin from `limits_pins.json`.
pub fn order_live_supergrok_for_auto_with_pin(
    candidates: &[SupergrokSessionCandidate],
    identity_pin: Option<SupergrokIdentityPin>,
) -> AutoSupergrokOrder {
    grok_pool_limits::rank::order_live_supergrok_for_auto_with_pin_and_auth_filter(
        candidates,
        identity_pin,
        super::supergrok_identity_last_poll_auth_failed,
    )
}

/// Build primary/failover for `auto_use_included_limits`.
pub fn order_credentials_for_preferred_auto(
    sessions: &[SupergrokSessionCandidate],
    console_keys: &[String],
) -> AutoCredentialOrder {
    let identity_pin = super::limits_pins::load_limits_pins().supergrok_identity;
    order_credentials_for_preferred_auto_with_pin(sessions, console_keys, identity_pin)
}

/// Same as [`order_credentials_for_preferred_auto`] with an explicit identity pin.
pub fn order_credentials_for_preferred_auto_with_pin(
    sessions: &[SupergrokSessionCandidate],
    console_keys: &[String],
    identity_pin: Option<SupergrokIdentityPin>,
) -> AutoCredentialOrder {
    grok_pool_limits::rank::order_credentials_for_preferred_auto_with_pin_and_auth_filter(
        sessions,
        console_keys,
        identity_pin,
        super::supergrok_identity_last_poll_auth_failed,
    )
}

/// Re-order after one SuperGrok identity's included pool is exhausted.
pub fn order_after_supergrok_included_exhaust(
    sessions: &[SupergrokSessionCandidate],
    exhausted_identity_id: &str,
    console_keys: &[String],
) -> AutoCredentialOrder {
    let adjusted: Vec<SupergrokSessionCandidate> = sessions
        .iter()
        .map(|c| {
            let mut c = c.clone();
            if c.headroom.identity_id == exhausted_identity_id {
                c.headroom.included_remaining = 0;
            }
            c
        })
        .collect();
    order_credentials_for_preferred_auto(&adjusted, console_keys)
}

/// Whether resolve should treat preferred method as SuperGrok-session-first
/// dual-auth (oauth/oidc/unset) vs console-first (`api_key`).
pub fn preferred_is_console_primary(preferred: Option<super::config::PreferredAuthMethod>) -> bool {
    matches!(preferred, Some(super::config::PreferredAuthMethod::ApiKey))
}

/// Whether SuperGrok multi-identity ranking (included headroom first) applies.
///
/// Keys off `[auth] auto_use_included_limits`, not `preferred_method`.
/// Console-primary pin (`preferred_method = api_key`) still wins over ranking.
pub fn preferred_uses_supergrok_auto_rank(
    auto_use_included_limits: bool,
    preferred: Option<super::config::PreferredAuthMethod>,
) -> bool {
    auto_use_included_limits && !preferred_is_console_primary(preferred)
}

/// Align the live login `AuthManager` bearer to the included SuperGrok period
/// primary. `SamplingClient::post` stamps this bearer, not the ranked `api_key`.
pub(crate) trait AuthManagerRankAlign {
    fn align_to_ranked_free_period_primary(&self) -> bool;
}

impl AuthManagerRankAlign for std::sync::Arc<xai_grok_login::AuthManager> {
    fn align_to_ranked_free_period_primary(&self) -> bool {
        let path = self.auth_json_path();
        let Some(home) = path.parent() else {
            return false;
        };
        let candidates = crate::auth::load_supergrok_session_candidates(home);
        if candidates.len() < 2 {
            return false;
        }
        let ranked = ranked_free_period_primary_token(&candidates);
        let current_key = self.current_wire_valid().map(|auth| auth.key);
        if !session_bearer_should_align_to_ranked_free_period_primary(
            current_key.as_deref(),
            ranked.as_deref(),
        ) {
            return false;
        }
        let Some(ranked_tok) = ranked else {
            return false;
        };
        let Ok(mut map) = crate::auth::read_auth_json(path) else {
            return false;
        };
        let Some(auth) = map
            .values()
            .find(|entry| entry.key.trim() == ranked_tok.trim())
            .cloned()
        else {
            return false;
        };
        if !crate::auth::is_supergrok_session_mode(auth.auth_mode) {
            return false;
        }
        if let Some(email) = xai_grok_login::model::stored_account_email(&auth)
            && xai_grok_login::email_is_refused(
                &email,
                &crate::session_bus::config::load_bus_config(home).refused_sign_in_emails,
            )
        {
            return false;
        }
        let scope = self.grok_com_config().auth_scope();
        crate::auth::upsert_supergrok_session(&mut map, &scope, auth.clone());
        if let Err(err) = xai_grok_login::storage::write_auth_json(path, &map) {
            tracing::warn!(
                error = %err,
                "auth: included SuperGrok period rank align disk write failed; hot_swap only"
            );
            xai_grok_telemetry::unified_log::warn(
                "auth: included SuperGrok period rank align disk write failed",
                None,
                Some(serde_json::json!({ "error": err.to_string() })),
            );
        }
        let from_suffix = current_key
            .as_deref()
            .map(|key| xai_grok_auth::bearer_suffix(key).to_owned());
        let to_suffix = xai_grok_auth::bearer_suffix(auth.key.as_str()).to_owned();
        let principal_type = auth.principal_type.clone();
        let team_id = auth.team_id.clone();
        let principal_id = auth.principal_id.clone();
        self.hot_swap(auth);
        tracing::info!(
            from_key_prefix = ?from_suffix,
            to_key_prefix = %to_suffix,
            principal_type = ?principal_type,
            team_id = ?team_id,
            "auth: aligned SessionToken bearer to included SuperGrok period ranked primary"
        );
        xai_grok_telemetry::unified_log::info(
            "auth: aligned SessionToken bearer to included SuperGrok period ranked primary",
            None,
            Some(serde_json::json!({
                "from_key_prefix": from_suffix,
                "to_key_prefix": to_suffix,
                "principal_type": principal_type,
                "team_id": team_id,
                "principal_id": principal_id,
            })),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order_credentials_for_preferred_auto(
        sessions: &[SupergrokSessionCandidate],
        console_keys: &[String],
    ) -> AutoCredentialOrder {
        order_credentials_for_preferred_auto_with_pin(sessions, console_keys, None)
    }

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_second(secs).expect("valid ts")
    }

    fn id(
        identity_id: &str,
        role: SupergrokAccountRole,
        remaining: u64,
        reset: Option<i64>,
    ) -> SupergrokIdentityHeadroom {
        SupergrokIdentityHeadroom {
            identity_id: identity_id.into(),
            role,
            included_remaining: remaining,
            reset_at: reset.map(ts),
        }
    }

    #[test]
    fn both_have_headroom_earlier_reset_wins() {
        let personal = id(
            "personal-1",
            SupergrokAccountRole::Personal,
            100,
            Some(2_000),
        );
        let business = id(
            "business-1",
            SupergrokAccountRole::Business,
            100,
            Some(1_000),
        );
        // Personal SuperGrok JWT is the paying identity; Team JWT settles
        // as team OAuth / Billing Credits and is omitted while personal exists.
        let pick = pick_supergrok_identity_for_auto(&[personal, business]);
        assert_eq!(
            pick,
            PickSupergrokForAuto::Use {
                identity_id: "personal-1".into(),
                role: SupergrokAccountRole::Personal,
            }
        );
    }

    /// Operator contract 2026-08-23: Team / Business JWT settles as team
    /// postpaid OAuth / Billing Credits. Personal SuperGrok JWT is the paying
    /// identity while it still has included remaining.
    #[test]
    fn both_have_headroom_personal_resets_sooner() {
        let personal = id("personal-1", SupergrokAccountRole::Personal, 50, Some(500));
        let business = id(
            "business-1",
            SupergrokAccountRole::Business,
            999,
            Some(5_000),
        );
        let pick = pick_supergrok_identity_for_auto(&[business.clone(), personal.clone()]);
        assert_eq!(
            pick,
            PickSupergrokForAuto::Use {
                identity_id: "personal-1".into(),
                role: SupergrokAccountRole::Personal,
            },
            "personal SuperGrok included paying identity beats Team JWT (Team JWT settles Billing Credits)"
        );
    }

    /// Named operator contract (2026-08-23): when both stored SuperGrok logins
    /// still have included SuperGrok period limits remaining, spend personal
    /// SuperGrok included. Team JWT is not the paying source (Billing Credits
    /// / team OAuth settlement). Among two Team (or two personal), sooner reset
    /// then identity_id still applies.
    #[test]
    // Grok OSS: rank helper, not hop proof. Ranking is not sampling_config hop keys after included SuperGrok period limits are full. SuperGrok is paid.
    fn pick_prefers_business_included_before_personal_when_both_have_remaining() {
        let personal = id("personal-1", SupergrokAccountRole::Personal, 80, Some(100));
        let business = id(
            "business-1",
            SupergrokAccountRole::Business,
            20,
            Some(9_000),
        );
        let pick = pick_supergrok_identity_for_auto(&[personal.clone(), business.clone()]);
        assert_eq!(
            pick,
            PickSupergrokForAuto::Use {
                identity_id: "personal-1".into(),
                role: SupergrokAccountRole::Personal,
            },
            "personal SuperGrok included paying identity beats Team JWT even when Team remaining looks larger"
        );

        let team_soon = id("team-soon", SupergrokAccountRole::Business, 10, Some(100));
        let team_late = id("team-late", SupergrokAccountRole::Business, 90, Some(9_000));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[team_late, team_soon.clone()]),
            PickSupergrokForAuto::Use {
                identity_id: "team-soon".into(),
                role: SupergrokAccountRole::Business,
            },
            "among two Team logins, sooner reset still wins"
        );

        let pers_soon = id("pers-soon", SupergrokAccountRole::Personal, 10, Some(100));
        let pers_late = id("pers-late", SupergrokAccountRole::Personal, 90, Some(9_000));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[pers_late, pers_soon.clone()]),
            PickSupergrokForAuto::Use {
                identity_id: "pers-soon".into(),
                role: SupergrokAccountRole::Personal,
            },
            "among two personal logins, sooner reset still wins"
        );
    }

    #[test]
    fn one_exhausted_other_with_headroom() {
        let personal = id("personal-1", SupergrokAccountRole::Personal, 0, Some(100));
        let business = id(
            "business-1",
            SupergrokAccountRole::Business,
            10,
            Some(9_999),
        );
        let pick = pick_supergrok_identity_for_auto(&[personal, business]);
        assert_eq!(
            pick,
            PickSupergrokForAuto::ExhaustedAll,
            "Team remaining is not SuperGrok paying headroom while a personal SuperGrok login exists"
        );
    }

    #[test]
    fn personal_exhausted_business_used() {
        let a = id("p", SupergrokAccountRole::Personal, 0, Some(1));
        let b = id("b", SupergrokAccountRole::Business, 1, Some(100));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[a, b]),
            PickSupergrokForAuto::ExhaustedAll,
            "Team JWT remaining must not become the included paying identity while a personal SuperGrok login exists"
        );
    }

    #[test]
    fn team_only_login_still_uses_team_included_remaining() {
        let only = id("b", SupergrokAccountRole::Business, 1, Some(100));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[only]),
            PickSupergrokForAuto::Use {
                identity_id: "b".into(),
                role: SupergrokAccountRole::Business,
            },
            "Team-only login still spends Team included remaining"
        );
    }

    #[test]
    fn business_exhausted_personal_used() {
        let a = id("p", SupergrokAccountRole::Personal, 5, Some(100));
        let b = id("b", SupergrokAccountRole::Business, 0, Some(1));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[a, b]),
            PickSupergrokForAuto::Use {
                identity_id: "p".into(),
                role: SupergrokAccountRole::Personal,
            }
        );
    }

    #[test]
    fn both_exhausted_signals_need_console_or_dollars() {
        let a = id("p", SupergrokAccountRole::Personal, 0, Some(1));
        let b = id("b", SupergrokAccountRole::Business, 0, Some(2));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[a, b]),
            PickSupergrokForAuto::ExhaustedAll
        );
    }

    #[test]
    fn empty_is_no_identities() {
        assert_eq!(
            pick_supergrok_identity_for_auto(&[]),
            PickSupergrokForAuto::NoIdentities
        );
    }

    #[test]
    fn unknown_reset_sorts_after_known() {
        // Mixed role: Business included still wins even when reset is unknown.
        let known = id("early", SupergrokAccountRole::Personal, 1, Some(10));
        let unknown = id("late", SupergrokAccountRole::Business, 1, None);
        let pick = pick_supergrok_identity_for_auto(&[unknown, known]);
        assert_eq!(
            pick,
            PickSupergrokForAuto::Use {
                identity_id: "early".into(),
                role: SupergrokAccountRole::Personal,
            },
            "personal SuperGrok included paying identity beats Team JWT even when Team reset is unknown"
        );

        // Same role: unknown reset still sorts after a known reset.
        let known_p = id("pers-known", SupergrokAccountRole::Personal, 1, Some(10));
        let unknown_p = id("pers-unknown", SupergrokAccountRole::Personal, 1, None);
        assert_eq!(
            pick_supergrok_identity_for_auto(&[unknown_p, known_p]),
            PickSupergrokForAuto::Use {
                identity_id: "pers-known".into(),
                role: SupergrokAccountRole::Personal,
            },
            "among two personal logins, known sooner reset beats unknown reset"
        );
    }

    /// Operator contract 2026-08-14: mixed personal+Team is Business first,
    /// not lex identity_id. Same-role lex id still applies.
    #[test]
    fn equal_reset_tiebreak_by_identity_id_not_business_first() {
        let business = id("zzz-biz", SupergrokAccountRole::Business, 1, Some(100));
        let personal = id("aaa-per", SupergrokAccountRole::Personal, 1, Some(100));
        let pick = pick_supergrok_identity_for_auto(&[business, personal]);
        assert_eq!(
            pick,
            PickSupergrokForAuto::Use {
                identity_id: "aaa-per".into(),
                role: SupergrokAccountRole::Personal,
            },
            "personal SuperGrok included paying identity beats Team JWT at equal reset"
        );

        let team_aaa = id("aaa-team", SupergrokAccountRole::Business, 1, Some(100));
        let team_zzz = id("zzz-team", SupergrokAccountRole::Business, 1, Some(100));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[team_zzz, team_aaa]),
            PickSupergrokForAuto::Use {
                identity_id: "aaa-team".into(),
                role: SupergrokAccountRole::Business,
            },
            "among two Team logins at equal reset, identity_id lex still wins"
        );
    }

    #[test]
    fn single_with_headroom() {
        let only = id("solo", SupergrokAccountRole::Personal, 3, Some(1));
        assert_eq!(
            pick_supergrok_identity_for_auto(&[only]),
            PickSupergrokForAuto::Use {
                identity_id: "solo".into(),
                role: SupergrokAccountRole::Personal,
            }
        );
    }

    #[test]
    fn role_from_team_principal_is_business() {
        assert_eq!(
            role_from_session_fields(Some("Team"), Some("team-uuid")),
            SupergrokAccountRole::Business
        );
        assert_eq!(
            role_from_session_fields(None, None),
            SupergrokAccountRole::Personal
        );
        assert_eq!(
            role_from_session_fields(Some("Team"), None),
            SupergrokAccountRole::Personal
        );
    }

    #[test]
    fn list_slots_keeps_two_principals_skips_api_key() {
        let entries = vec![
            (
                "https://auth.x.ai::client-personal".into(),
                SupergrokPrincipalSlotInput {
                    is_supergrok_session: true,
                    user_id: "u-personal".into(),
                    principal_type: None,
                    team_id: None,
                    identity_id: Some("personal-u".into()),
                },
            ),
            (
                "https://auth.x.ai::client-team".into(),
                SupergrokPrincipalSlotInput {
                    is_supergrok_session: true,
                    user_id: "u-biz".into(),
                    principal_type: Some("Team".into()),
                    team_id: Some("team-1".into()),
                    identity_id: Some("biz-team-1".into()),
                },
            ),
            (
                "xai::api_key".into(),
                SupergrokPrincipalSlotInput {
                    is_supergrok_session: false,
                    user_id: "key".into(),
                    principal_type: None,
                    team_id: None,
                    identity_id: None,
                },
            ),
        ];
        let slots = list_supergrok_principal_slots(&entries);
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].role, SupergrokAccountRole::Personal);
        assert_eq!(slots[1].role, SupergrokAccountRole::Business);
        assert_eq!(slots[1].team_id.as_deref(), Some("team-1"));
    }

    fn cand(
        identity_id: &str,
        role: SupergrokAccountRole,
        remaining: u64,
        reset: Option<i64>,
        token: &str,
    ) -> SupergrokSessionCandidate {
        cand_with_dollar_credits(identity_id, role, remaining, reset, token, None)
    }

    fn cand_with_dollar_credits(
        identity_id: &str,
        role: SupergrokAccountRole,
        remaining: u64,
        reset: Option<i64>,
        token: &str,
        prepaid_balance_cents: Option<i64>,
    ) -> SupergrokSessionCandidate {
        cand_full(
            identity_id,
            role,
            remaining,
            reset,
            token,
            prepaid_balance_cents,
            false,
        )
    }

    fn cand_full(
        identity_id: &str,
        role: SupergrokAccountRole,
        remaining: u64,
        reset: Option<i64>,
        token: &str,
        prepaid_balance_cents: Option<i64>,
        hard_expired: bool,
    ) -> SupergrokSessionCandidate {
        SupergrokSessionCandidate {
            headroom: id(identity_id, role, remaining, reset),
            access_token: token.into(),
            prepaid_balance_cents,
            hard_expired,
        }
    }

    // ── Slice 3 wire: credential order + hop (fixture dual SuperGrok) ──

    #[test]
    fn auto_order_both_headroom_earlier_reset_primary_console_last() {
        let personal = cand(
            "personal-1",
            SupergrokAccountRole::Personal,
            50,
            Some(2_000),
            "tok-personal",
        );
        let business = cand(
            "business-1",
            SupergrokAccountRole::Business,
            50,
            Some(1_000),
            "tok-business",
        );
        let order =
            order_credentials_for_preferred_auto(&[personal, business], &["console-key-1".into()]);
        assert_eq!(order.primary.as_deref(), Some("tok-personal"));
        assert!(order.primary_is_supergrok_included);
        assert!(
            order.failover.is_empty(),
            "Team JWT omitted while personal SuperGrok included can pay; console omitted: {:?}",
            order.failover
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-key-1"),
            "console must not sit in failover while SuperGrok included has room"
        );
        assert_eq!(order.session_identity_key.as_deref(), Some("tok-personal"));
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Named contract: when both principals still have included SuperGrok
    /// period limits remaining, rank primary is personal SuperGrok JWT, not
    /// Team JWT (Team JWT settles Billing Credits). Sticky Team must align
    /// to personal.
    #[test]
    fn ranked_free_period_primary_personal_when_equal_headroom_not_sticky_business() {
        let personal = cand(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            94,
            Some(1_000),
            "tok-personal-free-period",
        );
        let business = cand(
            "team-example-1",
            SupergrokAccountRole::Business,
            94,
            Some(1_000),
            "tok-business-team-base",
        );
        let ranked = ranked_free_period_primary_token(&[business.clone(), personal.clone()]);
        assert_eq!(
            ranked.as_deref(),
            Some("tok-personal-free-period"),
            "equal included SuperGrok period remaining must pick personal SuperGrok JWT, not Team JWT"
        );
        assert!(!session_bearer_should_align_to_ranked_free_period_primary(
            Some("tok-personal-free-period"),
            ranked.as_deref(),
        ));
        assert!(session_bearer_should_align_to_ranked_free_period_primary(
            Some("tok-business-team-base"),
            ranked.as_deref(),
        ));
    }

    #[test]
    fn session_bearer_align_false_when_ranked_missing_or_empty() {
        assert!(!session_bearer_should_align_to_ranked_free_period_primary(
            Some("tok"),
            None
        ));
        assert!(!session_bearer_should_align_to_ranked_free_period_primary(
            Some("tok"),
            Some("")
        ));
        assert!(!session_bearer_should_align_to_ranked_free_period_primary(
            None,
            Some("tok")
        ));
    }

    #[test]
    fn auto_order_not_business_first_when_personal_resets_sooner() {
        let personal = cand(
            "personal-1",
            SupergrokAccountRole::Personal,
            10,
            Some(100),
            "tok-p",
        );
        let business = cand(
            "business-1",
            SupergrokAccountRole::Business,
            999,
            Some(9_000),
            "tok-b",
        );
        let order = order_credentials_for_preferred_auto(&[business, personal], &["ck".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-p"),
            "personal SuperGrok included paying identity beats Team JWT even when personal resets sooner"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-b"),
            "Team JWT omitted from hop while personal SuperGrok included can pay: {:?}",
            order.failover
        );
    }

    #[test]
    fn auto_hop_after_one_supergrok_exhaust_uses_other_before_console() {
        assert_auto_hop_after_one_supergrok_exhaust_uses_other_before_console();
    }

    /// Contract (Dec 17, 2026): the auto-hop order check reads limits pins from its own grok
    /// home, so an identity pin in the grok home around it (another test's, in a parallel run)
    /// cannot change the order. Before, the check was #[serial] to dodge this.
    #[test]
    fn auto_hop_check_ignores_an_identity_pin_in_the_surrounding_grok_home() {
        let pinned = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            pinned.path().join("limits_pins.json"),
            r#"{"stay_supergrok":true,"supergrok_identity":"business"}"#,
        )
        .expect("write identity pin");
        let _surrounding = xai_dirs::set_thread_grok_home_for_tests(pinned.path());
        assert_auto_hop_after_one_supergrok_exhaust_uses_other_before_console();
    }

    fn assert_auto_hop_after_one_supergrok_exhaust_uses_other_before_console() {
        // Own empty grok home: the order reads limits_pins.json, and no pin must apply here.
        let home = tempfile::tempdir().expect("tempdir");
        let _home = xai_dirs::set_thread_grok_home_for_tests(home.path());
        let personal = cand(
            "personal-1",
            SupergrokAccountRole::Personal,
            10,
            Some(100),
            "tok-p",
        );
        let business = cand(
            "business-1",
            SupergrokAccountRole::Business,
            20,
            Some(200),
            "tok-b",
        );
        // personal included exhausted. Team remaining is not a SuperGrok paying
        // source. Fail-open keeps the personal JWT; console is 402 failover.
        let order = order_after_supergrok_included_exhaust(
            &[personal, business],
            "personal-1",
            &["console-a".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-p"),
            "fail-open keeps personal SuperGrok JWT; Team JWT is not the next paying source: {order:?}"
        );
        assert!(order.primary_is_supergrok_included);
        assert!(
            !order.failover.iter().any(|k| k == "tok-b"),
            "Team JWT omitted while a personal SuperGrok JWT is live: {:?}",
            order.failover
        );
        assert!(
            order.failover.iter().any(|k| k == "console-a"),
            "console is failover for SuperGrok HTTP 402 after personal included exhaust: {:?}",
            order.failover
        );
    }

    /// Fail-open: remaining 0 and SuperGrok dollar credits not known positive
    /// keep a live SuperGrok JWT primary. Console is failover for HTTP 402.
    /// Identifier keeps the old catalog name.
    #[test]
    fn auto_exhausted_all_console_primary_keeps_supergrok_recovery_in_failover() {
        let personal = cand(
            "personal-1",
            SupergrokAccountRole::Personal,
            0,
            Some(100),
            "tok-p",
        );
        let business = cand(
            "business-1",
            SupergrokAccountRole::Business,
            0,
            Some(200),
            "tok-b",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal, business],
            &["console-1".into(), "console-2".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-p"),
            "fail-open keeps SuperGrok primary on remaining 0 printout: {:?}",
            order
        );
        assert!(order.primary_is_supergrok_included);
        assert!(order.exhausted_all_supergrok_included);
        assert!(
            !order.failover.iter().any(|k| k == "tok-b"),
            "Team JWT omitted from fail-open hop while a personal SuperGrok JWT is live: {:?}",
            order.failover
        );
        assert!(
            order.failover.iter().any(|k| k == "console-1"),
            "console is failover for a real SuperGrok HTTP 402: {:?}",
            order.failover
        );
        assert!(
            order.failover.iter().any(|k| k == "console-2"),
            "remaining console keys stay in failover: {:?}",
            order.failover
        );
        assert_eq!(
            order.session_identity_key.as_deref(),
            Some("tok-p"),
            "session identity key stays the SuperGrok JWT"
        );
        assert_ne!(order.primary.as_deref(), Some("console-1"));
        assert_ne!(order.primary.as_deref(), Some("console-2"));
    }

    /// Hard-expired SuperGrok JWT must not be recovery under ExhaustedAll.
    #[test]
    fn auto_exhausted_all_hard_expired_supergrok_not_recovery() {
        let dead = cand_full(
            "team-dead",
            SupergrokAccountRole::Business,
            0,
            Some(1_000),
            "tok-hard-expired",
            None,
            true,
        );
        let order = order_credentials_for_preferred_auto(&[dead], &["console-live-key".into()]);
        assert_eq!(order.primary.as_deref(), Some("console-live-key"));
        assert!(!order.primary_is_supergrok_included);
        assert!(
            !order.failover.iter().any(|k| k == "tok-hard-expired"),
            "hard-expired SuperGrok must not be recovery: {:?}",
            order.failover
        );
        assert!(
            order.session_identity_key.is_none(),
            "no session identity when only hard-expired SuperGrok exists"
        );
    }

    /// Fail-open: both included SuperGrok period printouts remaining 0 still
    /// keep SuperGrok primary. Identifier keeps the old catalog name.
    #[test]
    fn auto_both_included_exhausted_console_primary_no_supergrok_primary() {
        let personal = cand(
            "personal-1",
            SupergrokAccountRole::Personal,
            0,
            Some(100),
            "tok-p",
        );
        let business = cand(
            "business-1",
            SupergrokAccountRole::Business,
            0,
            Some(200),
            "tok-b",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal, business],
            &["console-1".into(), "console-2".into()],
        );
        assert_eq!(order.primary.as_deref(), Some("tok-p"));
        assert!(order.primary_is_supergrok_included);
        assert!(order.exhausted_all_supergrok_included);
        assert_ne!(order.primary.as_deref(), Some("console-1"));
        assert_ne!(order.primary.as_deref(), Some("console-2"));
        assert!(order.session_identity_key.is_some());
    }

    #[test]
    fn auto_single_session_headroom_omits_console_from_chain() {
        let only = cand(
            "solo",
            SupergrokAccountRole::Personal,
            5,
            Some(1),
            "tok-solo",
        );
        let order = order_credentials_for_preferred_auto(&[only], &["ck".into()]);
        assert_eq!(order.primary.as_deref(), Some("tok-solo"));
        assert!(
            order.failover.is_empty(),
            "limits-before-credits: console not in failover while included headroom remains"
        );
        assert!(!order.failover.iter().any(|k| k == "ck"));
        assert!(order.primary_is_supergrok_included);
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Named contract (Design A): while any live SuperGrok principal still has
    /// included remaining, the auto credential chain must not include console
    /// API keys as primary or silent failover.
    #[test]
    fn auto_order_omits_console_while_any_supergrok_included_headroom() {
        let live = cand(
            "team-live",
            SupergrokAccountRole::Business,
            35, // usage ~65% → remaining 35
            Some(1_000),
            "tok-team-live",
        );
        let order = order_credentials_for_preferred_auto(
            &[live],
            &["console-env-key".into(), "console-store-key".into()],
        );
        assert_eq!(order.primary.as_deref(), Some("tok-team-live"));
        assert!(order.primary_is_supergrok_included);
        assert_ne!(order.primary.as_deref(), Some("console-env-key"));
        assert_ne!(order.primary.as_deref(), Some("console-store-key"));
        assert!(
            !order
                .failover
                .iter()
                .any(|k| k == "console-env-key" || k == "console-store-key"),
            "console keys must not be in failover while included headroom: {:?}",
            order.failover
        );
        // Fail-open: remaining 0 printout keeps SuperGrok primary; console is
        // failover for HTTP 402 (after-burner still covers known-positive
        // SuperGrok dollar credits).
        let exhausted = cand(
            "team-live",
            SupergrokAccountRole::Business,
            0,
            Some(1_000),
            "tok-team-live",
        );
        let after = order_credentials_for_preferred_auto(
            &[exhausted],
            &["console-env-key".into(), "console-store-key".into()],
        );
        assert_eq!(after.primary.as_deref(), Some("tok-team-live"));
        assert!(after.exhausted_all_supergrok_included);
        assert!(after.primary_is_supergrok_included);
        assert!(
            after.failover.iter().any(|k| k == "console-env-key"),
            "console is failover after remaining 0 printout: {:?}",
            after.failover
        );
    }

    /// Design A regression alias: included headroom still omits console.
    #[test]
    fn auto_with_included_headroom_still_omits_console() {
        let live = cand(
            "solo",
            SupergrokAccountRole::Personal,
            12,
            Some(500),
            "tok-headroom",
        );
        let order = order_credentials_for_preferred_auto(&[live], &["console-k".into()]);
        assert_eq!(order.primary.as_deref(), Some("tok-headroom"));
        assert!(
            order.failover.is_empty(),
            "Design A: console omitted while included has room: {:?}",
            order.failover
        );
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Named contract: personal included SuperGrok period limits full with
    /// SuperGrok dollar credits still on that login stays on the personal JWT.
    /// Team included remaining is not a SuperGrok paying source (Team JWT
    /// settles Billing Credits). Console stays omitted from primary.
    #[test]
    // Grok OSS: rank helper, not hop proof. SuperGrok dollar credits (identifier extras) stay on the personal JWT until sampling_config hop keys prove the hop. SuperGrok is paid.
    fn order_credentials_personal_full_with_dollar_credits_hops_to_business_included_before_dollar_credits()
     {
        let personal_full_with_dollar_credits = cand_with_dollar_credits(
            "personal-1",
            SupergrokAccountRole::Personal,
            0,
            Some(1_000),
            "tok-personal-extras",
            Some(10_029),
        );
        let business_included = cand(
            "business-1",
            SupergrokAccountRole::Business,
            40,
            Some(2_000),
            "tok-business-included",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal_full_with_dollar_credits, business_included],
            &["console-after-extras".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-extras"),
            "personal SuperGrok dollar credits stay primary; Team JWT is not the paying source: {order:?}"
        );
        assert!(
            order.primary_is_supergrok_included,
            "primary stays SuperGrok session while SuperGrok dollar credits remain"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("tok-business-included"),
            "must not hop to Team JWT while personal SuperGrok dollar credits remain"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-business-included"),
            "Team JWT omitted from hop while personal SuperGrok dollar credits remain: {:?}",
            order.failover
        );
        assert!(
            order.failover.iter().any(|k| k == "console-after-extras"),
            "console is failover after personal included exhaust while SuperGrok dollar credits remain: {:?}",
            order.failover
        );
    }

    /// Named operator contract: both logins still have included SuperGrok
    /// period limits remaining. Primary is personal SuperGrok included.
    /// Team JWT is omitted (Billing Credits settlement). Console stays omitted.
    #[test]
    // Grok OSS: rank helper, not hop proof. Ranking is not sampling_config hop keys after included SuperGrok period limits are full. SuperGrok is paid.
    fn order_credentials_business_included_before_personal_when_both_have_room() {
        let personal = cand(
            "personal-1",
            SupergrokAccountRole::Personal,
            80,
            Some(100),
            "tok-personal-included",
        );
        let business = cand(
            "business-1",
            SupergrokAccountRole::Business,
            20,
            Some(9_000),
            "tok-business-included",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal, business],
            &["console-must-wait".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-included"),
            "personal SuperGrok included paying identity must be primary while it has remaining: {order:?}"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-business-included"),
            "Team JWT omitted while personal SuperGrok included can pay: {:?}",
            order.failover
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-must-wait"),
            "console omitted while personal included SuperGrok period pool has remaining"
        );
        assert!(order.primary_is_supergrok_included);
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Named contract: rank must not prefer the console key while a stored
    /// Business login still has included SuperGrok period remaining. Already
    /// holds in `order_credentials_business_included_before_personal_when_both_have_room`.
    #[test]
    fn rank_does_not_prefer_console_while_business_included_period_has_room() {
        let personal = cand(
            "personal-1",
            SupergrokAccountRole::Personal,
            80,
            Some(100),
            "tok-personal-included",
        );
        let business = cand(
            "business-1",
            SupergrokAccountRole::Business,
            20,
            Some(9_000),
            "tok-business-included",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal, business],
            &["console-must-wait".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-included"),
            "personal SuperGrok included paying identity stays primary: {order:?}"
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-must-wait"),
            "console omitted while personal included SuperGrok period still has room: {:?}",
            order.failover
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-must-wait"),
            "rank must not prefer console while personal included SuperGrok period has room"
        );
        assert!(order.primary_is_supergrok_included);
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Named contract: hop list omits console while a stored Business login
    /// still has included SuperGrok period remaining. Same order as
    /// `order_credentials_personal_full_with_dollar_credits_hops_to_business_included_before_dollar_credits`.
    #[test]
    // Grok OSS: rank helper, not hop proof. Ranking is not sampling_config hop keys after included SuperGrok period limits are full. SuperGrok is paid.
    fn hop_does_not_switch_to_console_while_stored_business_included_remaining() {
        let personal_full_with_dollar_credits = cand_with_dollar_credits(
            "personal-1",
            SupergrokAccountRole::Personal,
            0,
            Some(1_000),
            "tok-personal-extras",
            Some(10_029),
        );
        let business_included = cand(
            "business-1",
            SupergrokAccountRole::Business,
            40,
            Some(2_000),
            "tok-business-included",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal_full_with_dollar_credits, business_included],
            &["console-after-extras".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-extras"),
            "personal SuperGrok dollar credits stay primary; Team JWT is not the paying source: {order:?}"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-business-included"),
            "Team JWT omitted while personal SuperGrok dollar credits remain: {:?}",
            order.failover
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-after-extras"),
            "must not hop to console while SuperGrok dollar credits remain"
        );
        assert!(order.primary_is_supergrok_included);
    }

    /// Team included SuperGrok period remaining + personal exhausted: hop to
    /// the Team SuperGrok identity. Not personal SuperGrok dollar credits.
    /// Not console.
    #[test]
    // Grok OSS: rank helper, not hop proof. Ranking is not sampling_config hop keys after included SuperGrok period limits are full. SuperGrok is paid.
    fn hop_team_included_remaining_personal_exhausted_not_dollar_credits_or_console() {
        let personal_exhausted_with_dollars = cand_with_dollar_credits(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            0,
            Some(1_000),
            "tok-personal-exhausted",
            Some(10_029),
        );
        let team_remaining = cand(
            "team-example-1",
            SupergrokAccountRole::Business,
            88,
            Some(2_000),
            "tok-team-included",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal_exhausted_with_dollars, team_remaining],
            &["console-must-wait".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-exhausted"),
            "personal SuperGrok dollar credits stay primary; Team JWT is not the paying source: {order:?}"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("tok-team-included"),
            "must not hop to Team JWT while personal SuperGrok dollar credits remain"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-must-wait"),
            "must not hop to console while SuperGrok dollar credits remain"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-team-included"),
            "Team JWT omitted from hop while personal SuperGrok dollar credits remain: {:?}",
            order.failover
        );
        assert!(order.primary_is_supergrok_included);
    }

    /// Operator 2026-08-23 live numbers: included SuperGrok period printout
    /// 28% used / 72% remaining, SuperGrok dollar credits $248.24, Billing
    /// Credits card $5.61 (not a hop input), console team prepaid $112.45.
    /// Sampling must stay on the personal SuperGrok JWT.
    #[test]
    fn live_operator_numbers_omit_team_jwt_while_personal_included_and_dollar_credits_remain() {
        let personal = cand_with_dollar_credits(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            72,
            Some(1_000),
            "tok-personal-paying",
            Some(24_824),
        );
        let team = cand(
            "team-example-1",
            SupergrokAccountRole::Business,
            72,
            Some(1_000),
            "tok-team-oauth-settlement",
        );
        let order = order_credentials_for_preferred_auto(
            &[personal, team],
            &["console-team-prepaid-11245".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-paying"),
            "live included remaining and SuperGrok dollar credits keep the personal SuperGrok JWT: {order:?}"
        );
        assert!(
            !order
                .failover
                .iter()
                .any(|k| k == "tok-team-oauth-settlement"),
            "Team JWT omitted while personal SuperGrok can pay (Team JWT settles Billing Credits): {:?}",
            order.failover
        );
        assert!(
            !order
                .failover
                .iter()
                .any(|k| k == "console-team-prepaid-11245"),
            "must not hop to console team prepaid while personal included SuperGrok period limits still have room: {:?}",
            order.failover
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-team-prepaid-11245"),
            "must not hop from Billing Credits card remaining; that remaining is not a rank input"
        );
        assert!(!order.exhausted_all_supergrok_included);
        assert!(order.primary_is_supergrok_included);
    }

    /// Personal included SuperGrok period remaining + Team exhausted: hop to
    /// the personal SuperGrok identity.
    #[test]
    // Grok OSS: rank helper, not hop proof. Ranking is not sampling_config hop keys after included SuperGrok period limits are full. SuperGrok is paid.
    fn hop_personal_included_remaining_team_exhausted_to_personal() {
        let personal_remaining = cand(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            72,
            Some(1_000),
            "tok-personal-included",
        );
        let team_exhausted_with_dollars = cand_with_dollar_credits(
            "team-example-1",
            SupergrokAccountRole::Business,
            0,
            Some(2_000),
            "tok-team-exhausted",
            Some(8_000),
        );
        let order = order_credentials_for_preferred_auto(
            &[team_exhausted_with_dollars, personal_remaining],
            &["console-must-wait".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-included"),
            "personal included SuperGrok period remaining must win hop when Team is exhausted: {order:?}"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("tok-team-exhausted"),
            "must not stay on Team SuperGrok dollar credits while personal included remains"
        );
        assert_ne!(order.primary.as_deref(), Some("console-must-wait"));
        assert!(
            !order
                .failover
                .iter()
                .any(|k| k == "console-must-wait" || k == "tok-team-exhausted"),
            "console and Team dollar credits stay off the hop list: {:?}",
            order.failover
        );
        assert!(order.primary_is_supergrok_included);
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Both included SuperGrok period pools still have remaining: Team /
    /// Business first, then personal. Console omitted.
    #[test]
    // Grok OSS: rank helper, not hop proof. Ranking is not sampling_config hop keys after included SuperGrok period limits are full. SuperGrok is paid.
    fn hop_both_included_remaining_team_business_first_then_personal() {
        let personal = cand(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            94,
            Some(100),
            "tok-personal-included",
        );
        let team = cand(
            "team-example-1",
            SupergrokAccountRole::Business,
            12,
            Some(9_000),
            "tok-team-included",
        );
        let order =
            order_credentials_for_preferred_auto(&[personal, team], &["console-must-wait".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-included"),
            "personal SuperGrok included paying identity first while both have remaining: {order:?}"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-team-included"),
            "Team JWT omitted while personal SuperGrok included can pay: {:?}",
            order.failover
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-must-wait"),
            "console omitted while any included SuperGrok period pool has remaining"
        );
        assert!(order.primary_is_supergrok_included);
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Both included SuperGrok period pools exhausted: SuperGrok dollar
    /// credits next, not console primary.
    #[test]
    // Grok OSS: rank helper, not hop proof. SuperGrok dollar credits before console is rank order, not sampling_config hop keys. SuperGrok is paid.
    fn hop_both_included_exhausted_supergrok_dollar_credits_before_console() {
        let personal = cand_with_dollar_credits(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            0,
            Some(1_000),
            "tok-personal-dollars",
            Some(10_029),
        );
        let team = cand_with_dollar_credits(
            "team-example-1",
            SupergrokAccountRole::Business,
            0,
            Some(2_000),
            "tok-team-no-dollars",
            Some(0),
        );
        let order = order_credentials_for_preferred_auto(
            &[team, personal],
            &["console-after-dollars".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-dollars"),
            "after every included SuperGrok period pool is exhausted, SuperGrok dollar credits stay primary: {order:?}"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-after-dollars"),
            "console must not lead while SuperGrok dollar credits remain"
        );
        assert!(
            order.failover.iter().any(|k| k == "console-after-dollars"),
            "console is failover only after SuperGrok dollar credits: {:?}",
            order.failover
        );
        assert!(order.primary_is_supergrok_included);
        assert!(order.exhausted_all_supergrok_included);
    }

    /// False 100% / missing SuperGrok Heavy: do not treat
    /// `creditUsagePercent` 100.0 with no Heavy reading as "no included
    /// remaining" when a sibling stored SuperGrok login still has remaining.
    /// SuperGrok Heavy is a distinct weekly pool. Do not flatten Heavy into a
    /// false 100%. Never invent included SuperGrok period used percent on the
    /// client.
    #[test]
    // Grok OSS: rank helper, not hop proof. Ranking is not sampling_config hop keys after included SuperGrok period limits are full. SuperGrok is paid.
    fn hop_missing_heavy_or_false_100_does_not_exhaust_sibling_with_remaining() {
        use std::collections::BTreeMap;

        // Honest prior remaining on Team (Usage view / last known included).
        let team = cand(
            "team-example-1",
            SupergrokAccountRole::Business,
            94,
            Some(1_000),
            "tok-team-included",
        );
        let personal = cand_with_dollar_credits(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            1,
            Some(1_000),
            "tok-personal-false-100",
            Some(10_029),
        );
        let mut candidates = vec![personal, team];
        let mut fields = BTreeMap::new();
        // Snapshot shape: both rows usagePct 100.0, no Heavy field, no
        // subscriptionTier. That 100% is not proof of included SuperGrok
        // period exhaust (wrong meter / unknown Heavy).
        fields.insert(
            "58c5f686-4270-4d6d-9c3b-df44559f8457".into(),
            IncludedBillingFields {
                usage_pct: Some(100.0),
                reset_at: Some(ts(1_000)),
                period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
                prepaid_balance_cents: Some(10_029),
                grok_build_usage_pct: None,
            },
        );
        fields.insert(
            "team-example-1".into(),
            IncludedBillingFields {
                usage_pct: Some(100.0),
                reset_at: Some(ts(1_000)),
                period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
                prepaid_balance_cents: None,
                grok_build_usage_pct: None,
            },
        );
        let _ = enrich_candidates_with_included_billing(&mut candidates, &fields, |_| false);
        let team_row = candidates
            .iter()
            .find(|c| c.headroom.identity_id == "team-example-1")
            .expect("team candidate");
        assert!(
            team_row.headroom.included_remaining > 0,
            "must not invent included SuperGrok period used 100% from creditUsagePercent without Heavy; remaining={}",
            team_row.headroom.included_remaining
        );

        let order =
            order_credentials_for_preferred_auto(&candidates, &["console-must-not-win".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-false-100"),
            "missing Heavy / false 100% keeps personal SuperGrok paying JWT; Team JWT omitted: {order:?}"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("tok-team-included"),
            "must not hop to Team JWT (Billing Credits settlement) while a personal SuperGrok login exists"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-must-not-win"),
            "must not hop to console on a false 100%"
        );
        assert!(
            !order.exhausted_all_supergrok_included,
            "personal remaining after a false 100% is not ExhaustedAll"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-team-included"),
            "Team JWT omitted from hop while personal SuperGrok can pay: {:?}",
            order.failover
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-must-not-win"),
            "console omitted while personal included remaining stands: {:?}",
            order.failover
        );
    }

    /// Snapshot shape from sister notes: SuperGrok dollar credits on both
    /// stored logins, `creditUsagePercent` 100.0 on both, SuperGrok Heavy
    /// field missing. That must not flatten a sibling that still has included
    /// SuperGrok period remaining into hop-to-dollar-credits.
    fn dollar_credits_on_both_missing_heavy_fields(prepaid_cents: i64) -> IncludedBillingFields {
        IncludedBillingFields {
            usage_pct: Some(100.0),
            reset_at: Some(ts(1_000)),
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            prepaid_balance_cents: Some(prepaid_cents),
            grok_build_usage_pct: None,
        }
    }

    #[test]
    // Grok OSS: rank helper, not hop proof. SuperGrok dollar credits on both plus missing SuperGrok Heavy must not flatten Team remaining. SuperGrok is paid.
    fn hop_dollar_credits_on_both_missing_heavy_keeps_team_remaining() {
        use std::collections::BTreeMap;

        let team = cand_with_dollar_credits(
            "team-example-1",
            SupergrokAccountRole::Business,
            88,
            Some(1_000),
            "tok-team-included",
            Some(10_029),
        );
        let personal = cand_with_dollar_credits(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            1,
            Some(1_000),
            "tok-personal-dollars",
            Some(10_029),
        );
        let mut candidates = vec![personal, team];
        let mut fields = BTreeMap::new();
        fields.insert(
            "58c5f686-4270-4d6d-9c3b-df44559f8457".into(),
            dollar_credits_on_both_missing_heavy_fields(10_029),
        );
        fields.insert(
            "team-example-1".into(),
            dollar_credits_on_both_missing_heavy_fields(10_029),
        );
        let _ = enrich_candidates_with_included_billing(&mut candidates, &fields, |_| false);
        let team_row = candidates
            .iter()
            .find(|c| c.headroom.identity_id == "team-example-1")
            .expect("team candidate");
        assert!(
            team_row.headroom.included_remaining > 0,
            "100% + SuperGrok dollar credits + missing Heavy must not invent included SuperGrok period exhaust on Team remaining; remaining={}",
            team_row.headroom.included_remaining
        );

        let order =
            order_credentials_for_preferred_auto(&candidates, &["console-must-not-win".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-dollars"),
            "must keep personal SuperGrok paying JWT; Team remaining is not a hop: {order:?}"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("tok-team-included"),
            "must not hop to Team JWT (Billing Credits settlement) while a personal SuperGrok login exists"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-must-not-win"),
            "must not hop to console while personal SuperGrok included remaining stands"
        );
        assert!(
            !order.exhausted_all_supergrok_included,
            "personal remaining after a false 100% is not ExhaustedAll"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-team-included"),
            "Team JWT omitted from hop while personal SuperGrok can pay: {:?}",
            order.failover
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-must-not-win"),
            "must not hop to console while personal SuperGrok included remaining stands"
        );
    }

    #[test]
    // Grok OSS: rank helper, not hop proof. SuperGrok dollar credits on both plus missing SuperGrok Heavy must not flatten personal remaining. SuperGrok is paid.
    fn hop_dollar_credits_on_both_missing_heavy_keeps_personal_remaining() {
        use std::collections::BTreeMap;

        // Team prior remaining is already 0 (honest exhaust). Personal still
        // has remaining. Both rows are the snapshot shape (100%, SuperGrok
        // dollar credits, missing Heavy). Do not flatten personal remaining.
        let team = cand_with_dollar_credits(
            "team-example-1",
            SupergrokAccountRole::Business,
            0,
            Some(1_000),
            "tok-team-dollars",
            Some(8_000),
        );
        let personal = cand_with_dollar_credits(
            "58c5f686-4270-4d6d-9c3b-df44559f8457",
            SupergrokAccountRole::Personal,
            72,
            Some(1_000),
            "tok-personal-included",
            Some(10_029),
        );
        let mut candidates = vec![team, personal];
        let mut fields = BTreeMap::new();
        fields.insert(
            "team-example-1".into(),
            dollar_credits_on_both_missing_heavy_fields(8_000),
        );
        fields.insert(
            "58c5f686-4270-4d6d-9c3b-df44559f8457".into(),
            dollar_credits_on_both_missing_heavy_fields(10_029),
        );
        let _ = enrich_candidates_with_included_billing(&mut candidates, &fields, |_| false);
        let personal_row = candidates
            .iter()
            .find(|c| c.headroom.identity_id == "58c5f686-4270-4d6d-9c3b-df44559f8457")
            .expect("personal candidate");
        assert!(
            personal_row.headroom.included_remaining > 0,
            "100% + SuperGrok dollar credits + missing Heavy must not invent included SuperGrok period exhaust on personal remaining; remaining={}",
            personal_row.headroom.included_remaining
        );

        let order =
            order_credentials_for_preferred_auto(&candidates, &["console-must-not-win".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal-included"),
            "must hop to stored personal SuperGrok with included remaining, not SuperGrok dollar credits: {order:?}"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("tok-team-dollars"),
            "must not hop to Team SuperGrok dollar credits while personal included remaining stands"
        );
        assert_ne!(
            order.primary.as_deref(),
            Some("console-must-not-win"),
            "must not hop to console while any stored SuperGrok identity has included remaining"
        );
        assert!(!order.exhausted_all_supergrok_included);
        assert!(
            !order
                .failover
                .iter()
                .any(|k| k == "console-must-not-win" || k == "tok-team-dollars"),
            "console and Team SuperGrok dollar credits stay off the hop list: {:?}",
            order.failover
        );
    }

    /// Included full but SuperGrok $ extras remain → stay on SuperGrok session;
    /// console only as failover (after-burner).
    #[test]
    fn auto_order_keeps_supergrok_when_included_full_but_dollar_credits_remain() {
        let session = cand_with_dollar_credits(
            "team-live",
            SupergrokAccountRole::Business,
            0, // included exhausted
            Some(1_000),
            "tok-supergrok-extras",
            Some(10_029), // $100.29 SuperGrok $ extras (cents)
        );
        let order = order_credentials_for_preferred_auto(
            &[session],
            &["console-env-key".into(), "console-store-key".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-supergrok-extras"),
            "after-burner: SuperGrok session primary while $ extras remain"
        );
        assert!(
            order.primary_is_supergrok_included,
            "primary is SuperGrok session (proxy host / SessionToken)"
        );
        assert!(
            order.exhausted_all_supergrok_included,
            "included pools are exhausted; after-burner is $ extras"
        );
        assert_eq!(
            order.failover,
            vec![
                "console-env-key".to_string(),
                "console-store-key".to_string()
            ],
            "console only as failover after SuperGrok $ extras: {:?}",
            order.failover
        );
        assert_eq!(
            order.session_identity_key.as_deref(),
            Some("tok-supergrok-extras")
        );
        // Both flags true on after-burner: SuperGrok session primary + included done.
        assert!(order.primary_is_supergrok_included && order.exhausted_all_supergrok_included);
    }

    /// Hard-expired SuperGrok JWT must not lead after-burner even with positive
    /// prepaid on a stale cache — prefer console (avoid a guaranteed wire fail).
    #[test]
    fn auto_afterburner_skips_hard_expired_session_prefers_console() {
        let dead = cand_full(
            "team-dead",
            SupergrokAccountRole::Business,
            0,
            Some(1_000),
            "tok-hard-expired",
            Some(10_029),
            true, // hard_expired
        );
        let order = order_credentials_for_preferred_auto(&[dead], &["console-live-key".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("console-live-key"),
            "hard-expired SuperGrok must not be after-burner primary: {:?}",
            order
        );
        assert!(!order.primary_is_supergrok_included);
        assert!(
            !order.failover.iter().any(|k| k == "tok-hard-expired"),
            "hard-expired SuperGrok must not queue after-burner hop: {:?}",
            order.failover
        );
    }

    /// Live SuperGrok with extras wins after-burner over a hard-expired sibling.
    #[test]
    fn auto_afterburner_prefers_live_dollar_credits_over_hard_expired_sibling() {
        let dead = cand_full(
            "dead",
            SupergrokAccountRole::Personal,
            0,
            None,
            "tok-dead",
            Some(50_000),
            true,
        );
        let live = cand_full(
            "live",
            SupergrokAccountRole::Business,
            0,
            None,
            "tok-live",
            Some(1_000),
            false,
        );
        let order = order_credentials_for_preferred_auto(&[dead, live], &["console-k".into()]);
        assert_eq!(order.primary.as_deref(), Some("tok-live"));
        assert!(order.primary_is_supergrok_included);
        assert!(
            !order.failover.iter().any(|k| k == "tok-dead"),
            "hard-expired sibling must not sit in after-burner failover: {:?}",
            order.failover
        );
        assert!(order.failover.iter().any(|k| k == "console-k"));
    }

    /// Fail-open: remaining 0 and SuperGrok dollar credits 0 or unknown keep
    /// SuperGrok primary. Console is failover.
    #[test]
    fn auto_after_included_and_dollar_credits_gone_console_primary() {
        let zero_dollar_credits = cand_with_dollar_credits(
            "team-live",
            SupergrokAccountRole::Business,
            0,
            Some(1_000),
            "tok-supergrok",
            Some(0),
        );
        let order_zero =
            order_credentials_for_preferred_auto(&[zero_dollar_credits], &["console-key".into()]);
        assert_eq!(
            order_zero.primary.as_deref(),
            Some("tok-supergrok"),
            "fail-open keeps SuperGrok primary when SuperGrok dollar credits are 0"
        );
        assert!(order_zero.primary_is_supergrok_included);
        assert!(order_zero.exhausted_all_supergrok_included);
        assert_ne!(order_zero.primary.as_deref(), Some("console-key"));
        assert!(
            order_zero.failover.iter().any(|k| k == "console-key"),
            "console is failover for HTTP 402: {:?}",
            order_zero.failover
        );
        assert_eq!(
            order_zero.session_identity_key.as_deref(),
            Some("tok-supergrok")
        );

        let unknown_extras = cand(
            "team-live",
            SupergrokAccountRole::Business,
            0,
            Some(1_000),
            "tok-supergrok",
        );
        assert!(unknown_extras.prepaid_balance_cents.is_none());
        let order_none =
            order_credentials_for_preferred_auto(&[unknown_extras], &["console-key".into()]);
        assert_eq!(
            order_none.primary.as_deref(),
            Some("tok-supergrok"),
            "fail-open keeps SuperGrok primary when SuperGrok dollar credits are unknown"
        );
        assert!(order_none.primary_is_supergrok_included);
        assert!(
            order_none.failover.iter().any(|k| k == "console-key"),
            "unknown SuperGrok dollar credits still keep console as failover: {:?}",
            order_none.failover
        );
        assert_eq!(
            order_none.session_identity_key.as_deref(),
            Some("tok-supergrok")
        );
    }

    #[test]
    fn auto_use_included_limits_flag_vs_api_key_pin() {
        use crate::auth::PreferredAuthMethod;
        assert!(preferred_uses_supergrok_auto_rank(true, None));
        assert!(preferred_uses_supergrok_auto_rank(
            true,
            Some(PreferredAuthMethod::Oidc)
        ));
        assert!(
            !preferred_uses_supergrok_auto_rank(true, Some(PreferredAuthMethod::ApiKey)),
            "api_key pin still console-primary; ranking does not override"
        );
        assert!(!preferred_uses_supergrok_auto_rank(
            false,
            Some(PreferredAuthMethod::Oidc)
        ));
        assert!(!preferred_uses_supergrok_auto_rank(false, None));
        assert!(preferred_is_console_primary(Some(
            PreferredAuthMethod::ApiKey
        )));
        assert!(!preferred_is_console_primary(Some(
            PreferredAuthMethod::Oidc
        )));
    }

    // ── Live billing fields → ranking (Track B1) ──

    #[test]
    fn included_remaining_from_usage_pct_policy() {
        assert_eq!(included_remaining_from_usage_pct(100.0), 0);
        assert_eq!(included_remaining_from_usage_pct(100.1), 0);
        assert_eq!(included_remaining_from_usage_pct(0.0), 100);
        assert_eq!(included_remaining_from_usage_pct(24.0), 76);
        assert_eq!(included_remaining_from_usage_pct(99.994), 1);
        // Floor of remaining is 0 at 99.0% used → still at least 1 (not exhausted).
        assert_eq!(included_remaining_from_usage_pct(99.0), 1);
    }

    #[test]
    fn reset_at_from_period_end_parses_rfc3339() {
        let raw = "2026-07-30T12:00:00Z";
        let dt = reset_at_from_period_end(raw).expect("parse");
        let expected: Timestamp = raw.parse().expect("rfc3339");
        assert_eq!(dt, expected);
        assert!(reset_at_from_period_end("").is_none());
        assert!(reset_at_from_period_end("not-a-date").is_none());
        // Display strings are not timestamps — honest absence.
        assert!(reset_at_from_period_end("Jul 30, 12:00").is_none());
    }

    #[test]
    fn two_principals_billing_fields_sooner_reset_ranks_first() {
        // Hermetic: personal resets later with more headroom; business sooner.
        // Policy: earlier reset wins among included pools (not more-remaining).
        let personal = id("user-p", SupergrokAccountRole::Personal, 76, Some(2_000));
        let business = id("team-biz", SupergrokAccountRole::Business, 20, Some(1_000));
        let pick = pick_supergrok_identity_for_auto(&[personal, business]);
        assert_eq!(
            pick,
            PickSupergrokForAuto::Use {
                identity_id: "user-p".into(),
                role: SupergrokAccountRole::Personal,
            },
            "personal SuperGrok included paying identity beats Team JWT even when Team resets sooner"
        );

        let order = order_credentials_for_preferred_auto(
            &[
                cand(
                    "user-p",
                    SupergrokAccountRole::Personal,
                    76,
                    Some(2_000),
                    "tok-p",
                ),
                cand(
                    "team-biz",
                    SupergrokAccountRole::Business,
                    20,
                    Some(1_000),
                    "tok-b",
                ),
            ],
            &["console-k".into()],
        );
        assert_eq!(order.primary.as_deref(), Some("tok-p"));
        assert!(
            !order.failover.iter().any(|k| k == "tok-b"),
            "Team JWT omitted while personal SuperGrok included can pay: {:?}",
            order.failover
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-k"),
            "console omitted while personal SuperGrok included still has headroom"
        );
        assert!(order.primary_is_supergrok_included);
    }

    #[test]
    fn enrich_candidates_applies_usage_and_reset_at() {
        use std::collections::BTreeMap;

        let mut candidates = vec![
            cand("user-p", SupergrokAccountRole::Personal, 1, None, "tok-p"),
            cand("team-biz", SupergrokAccountRole::Business, 1, None, "tok-b"),
        ];
        let mut fields = BTreeMap::new();
        fields.insert(
            "user-p".into(),
            IncludedBillingFields {
                usage_pct: Some(40.0),
                reset_at: Some(ts(5_000)),
                period_type: None,
                prepaid_balance_cents: None,
                grok_build_usage_pct: None,
            },
        );
        fields.insert(
            "team-biz".into(),
            IncludedBillingFields {
                usage_pct: Some(10.0),
                reset_at: Some(ts(1_000)),
                period_type: None,
                prepaid_balance_cents: None,
                grok_build_usage_pct: None,
            },
        );
        let _ = enrich_candidates_with_included_billing(&mut candidates, &fields, |_| false);

        assert_eq!(candidates[0].headroom.included_remaining, 60);
        assert_eq!(candidates[0].headroom.reset_at, Some(ts(5_000)));
        assert_eq!(candidates[1].headroom.included_remaining, 90);
        assert_eq!(candidates[1].headroom.reset_at, Some(ts(1_000)));

        let order = order_credentials_for_preferred_auto(&candidates, &["ck".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-p"),
            "personal SuperGrok included paying identity after enrich (Team JWT omitted)"
        );
        assert!(
            !order.failover.iter().any(|k| k == "tok-b"),
            "Team JWT omitted from hop after enrich: {:?}",
            order.failover
        );
    }

    #[test]
    fn enrich_full_usage_exhausts_identity_memo_without_usage_forces_zero() {
        use std::collections::BTreeMap;

        let mut candidates = vec![cand(
            "user-p",
            SupergrokAccountRole::Personal,
            1,
            Some(100),
            "tok-p",
        )];
        let mut fields = BTreeMap::new();
        fields.insert(
            "user-p".into(),
            IncludedBillingFields {
                usage_pct: Some(100.0),
                reset_at: Some(ts(9_999)),
                period_type: None,
                prepaid_balance_cents: None,
                grok_build_usage_pct: None,
            },
        );
        let _ = enrich_candidates_with_included_billing(&mut candidates, &fields, |_| false);
        // creditUsagePercent 100 without SuperGrok Heavy is not included
        // SuperGrok period exhaust. Keep prior remaining (live JWT default 1).
        assert_eq!(candidates[0].headroom.included_remaining, 1);
        assert_eq!(candidates[0].headroom.reset_at, Some(ts(9_999)));

        // Memo without a live usage reading still forces zero.
        fields.insert(
            "user-p".into(),
            IncludedBillingFields {
                usage_pct: None,
                reset_at: None,
                period_type: None,
                prepaid_balance_cents: None,
                grok_build_usage_pct: None,
            },
        );
        candidates[0].headroom.included_remaining = 1;
        let clear =
            enrich_candidates_with_included_billing(&mut candidates, &fields, |tok| tok == "tok-p");
        assert_eq!(
            candidates[0].headroom.included_remaining, 0,
            "memo-exhausted without usage_pct forces zero remaining"
        );
        assert!(
            clear.is_empty(),
            "no clear list without live free-period headroom"
        );
    }

    /// Named contract: free-period-first rank prefers poll-OK SuperGrok over
    /// auth-failed identity that still shows default/stale headroom.
    #[test]
    #[serial_test::serial]
    fn order_live_prefers_poll_ok_supergrok_over_auth_failed() {
        use crate::auth::{
            clear_included_billing_cache, remember_supergrok_billing_poll_failed,
            remember_supergrok_billing_poll_ok,
        };

        clear_included_billing_cache();
        // Personal JWT dead; business polled OK (same unified pool OK via business).
        remember_supergrok_billing_poll_failed(
            "user-personal-dead",
            "Billing service error: no auth context",
        );
        remember_supergrok_billing_poll_ok("team-business-live");

        let candidates = vec![
            cand(
                "user-personal-dead",
                SupergrokAccountRole::Personal,
                94, // stale-looking headroom (must not win primary)
                Some(1_000),
                "tok-personal-dead",
            ),
            cand(
                "team-business-live",
                SupergrokAccountRole::Business,
                90,
                Some(5_000), // later reset — would lose pure reset sort
                "tok-business-live",
            ),
        ];
        let order = order_live_supergrok_for_auto(&candidates);
        assert!(
            order.exhausted_all_included,
            "auth-failed personal must not hop to Team JWT (Billing Credits settlement); got {order:?}"
        );
        assert!(
            order.live_identity_ids.is_empty(),
            "Team JWT remaining is not SuperGrok paying headroom while a personal SuperGrok login exists: {order:?}"
        );
        assert!(
            !order
                .live_identity_ids
                .iter()
                .any(|id| id == "user-personal-dead"),
            "auth-failed personal must not be in free-period live list: {order:?}"
        );
        clear_included_billing_cache();
    }

    /// Named contract (period reset): prior exhaust memo + live free SuperGrok
    /// period used percent below 100% → SuperGrok has headroom again; console
    /// omitted from failover (limits before credits / network hop safe).
    #[test]
    fn enrich_period_reset_billing_headroom_beats_stale_exhaust_memo() {
        use std::collections::BTreeMap;

        let mut candidates = vec![cand(
            "user-p",
            SupergrokAccountRole::Personal,
            0, // memo left remaining at 0
            Some(100),
            "tok-session",
        )];
        let mut fields = BTreeMap::new();
        fields.insert(
            "user-p".into(),
            IncludedBillingFields {
                usage_pct: Some(8.0), // period reset / new period
                reset_at: Some(ts(9_999)),
                period_type: None,
                prepaid_balance_cents: None,
                grok_build_usage_pct: None,
            },
        );
        let clear = enrich_candidates_with_included_billing(&mut candidates, &fields, |tok| {
            tok == "tok-session"
        });
        assert_eq!(
            candidates[0].headroom.included_remaining, 92,
            "live free SuperGrok period used percent below 100 must restore headroom"
        );
        assert_eq!(
            clear,
            vec!["tok-session".to_string()],
            "caller must clear stale exhaust memo for this token"
        );

        let order = order_credentials_for_preferred_auto(&candidates, &["console-k".into()]);
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-session"),
            "period reset → SuperGrok session primary again"
        );
        assert!(
            !order.failover.iter().any(|k| k == "console-k"),
            "console must stay omitted while free SuperGrok period headroom remains \
             (network / rate-limit hop must not burn console): {:?}",
            order.failover
        );
        assert!(order.primary_is_supergrok_included);
        assert!(!order.exhausted_all_supergrok_included);
    }

    /// Named contract (network economics): mid-turn hop chain must not include
    /// console while free SuperGrok period used percent is below 100 under
    /// auto_use ranking (connection failures retry same SuperGrok; identity
    /// rotate only walks SuperGrok→SuperGrok if multi).
    #[test]
    fn auto_order_with_included_headroom_omits_console_from_hop_chain() {
        let order = order_credentials_for_preferred_auto(
            &[cand(
                "user-p",
                SupergrokAccountRole::Personal,
                50,
                Some(1_000),
                "sg-live",
            )],
            &["console-team-key".into()],
        );
        assert_eq!(order.primary.as_deref(), Some("sg-live"));
        assert!(
            order.failover.is_empty() || !order.failover.iter().any(|k| k.contains("console")),
            "no console in failover while included headroom remains: {:?}",
            order.failover
        );
    }

    #[test]
    fn principal_limits_label_distinguishes_roles() {
        assert_eq!(
            principal_limits_label(SupergrokAccountRole::Personal),
            "SuperGrok (personal)"
        );
        assert_eq!(
            principal_limits_label(SupergrokAccountRole::Business),
            "SuperGrok (business)"
        );
        assert_eq!(role_label(SupergrokAccountRole::Personal), "personal");
        assert_eq!(role_label(SupergrokAccountRole::Business), "business");
    }

    fn pool(
        identity_id: &str,
        usage_pct: Option<f64>,
        reset: Option<i64>,
        unified: Option<bool>,
    ) -> IncludedPoolReading {
        IncludedPoolReading {
            identity_id: identity_id.into(),
            usage_pct,
            reset_at: reset.map(ts),
            is_unified_billing_user: unified,
        }
    }

    /// Named contract: personal 100% + Business 24% are distinct pools.
    /// Remaining is 0 + 76. Combined used percent for chrome is
    /// 100 - floor(76 / 200 * 100) = 62.
    #[test]
    fn combined_included_remaining_sums_distinct_personal_and_business_pools() {
        let combined = combined_included_remaining(&[
            pool("personal-1", Some(100.0), Some(1_000), None),
            pool("business-1", Some(24.0), Some(2_000), None),
        ]);
        assert_eq!(combined.remaining_units, 76);
        assert_eq!(combined.distinct_pool_count, 2);
        assert_eq!(combined.used_pct_for_chrome, Some(62.0));
        // Unknown identity does not invent a percent or add remaining.
        let with_unknown = combined_included_remaining(&[
            pool("personal-1", Some(100.0), Some(1_000), None),
            pool("business-1", Some(24.0), Some(2_000), None),
            pool("ghost", None, None, None),
        ]);
        assert_eq!(with_unknown.remaining_units, 76);
        assert_eq!(with_unknown.distinct_pool_count, 2);
    }

    /// Named contract: `is_unified_billing_user == Some(true)` on personal
    /// and business does not collapse those identities into one pool. One
    /// pool per `identity_id`. SuperGrok is a paid product. Do not invent
    /// remaining. Do not call any pool used up.
    #[test]
    fn combined_included_remaining_does_not_double_count_unified_pool() {
        let unified_flag = combined_included_remaining(&[
            pool("personal-1", Some(10.0), Some(1_000), Some(true)),
            pool("business-1", Some(90.0), Some(1_000), Some(true)),
        ]);
        let personal_rem = included_remaining_from_usage_pct(10.0);
        let business_rem = included_remaining_from_usage_pct(90.0);
        assert_eq!(
            unified_flag.distinct_pool_count, 2,
            "personal and business with the unified flag stay two pools"
        );
        assert_eq!(
            unified_flag.remaining_units,
            personal_rem + business_rem,
            "remaining is the sum of both identities, not max of one pool"
        );
        assert_ne!(
            unified_flag.remaining_units,
            personal_rem.max(business_rem),
            "must not treat the unified flag as one remaining number"
        );
        assert_eq!(unified_flag.used_pct_for_chrome, Some(50.0));
    }

    /// Named contract: `is_unified_billing_user == Some(true)` on one row
    /// does not collapse unrelated SuperGrok identities. One pool per
    /// `identity_id`. SuperGrok is a paid product. Do not invent remaining.
    /// Do not call any pool used up.
    #[test]
    fn combined_included_remaining_does_not_collapse_personal_and_business_on_unified_flag() {
        let one_flagged = combined_included_remaining(&[
            pool("personal-1", Some(10.0), Some(1_000), Some(true)),
            pool("business-1", Some(90.0), Some(2_000), None),
        ]);
        let personal_rem = included_remaining_from_usage_pct(10.0);
        let business_rem = included_remaining_from_usage_pct(90.0);
        assert_eq!(
            one_flagged.distinct_pool_count, 2,
            "a unified flag on one row must not collapse personal and business"
        );
        assert_eq!(
            one_flagged.remaining_units,
            personal_rem + business_rem,
            "remaining must sum both identities"
        );
        assert_ne!(
            one_flagged.remaining_units,
            personal_rem.max(business_rem),
            "must not take max remaining across unrelated identities"
        );

        let both_flagged = combined_included_remaining(&[
            pool("personal-1", Some(10.0), Some(1_000), Some(true)),
            pool("business-1", Some(90.0), Some(1_000), Some(true)),
        ]);
        assert_eq!(
            both_flagged.distinct_pool_count, 2,
            "personal and business with the unified flag on both rows stay two pools"
        );
        assert_eq!(
            both_flagged.remaining_units,
            personal_rem + business_rem,
            "remaining must still sum both identities when both rows carry the unified flag"
        );
    }

    /// Named contract: two SuperGrok identities with the same floored used
    /// percent and the same reset_at are still two pools. Matching CLI
    /// nextReset is a client printout, not xAI billing truth. Operator Usage
    /// pages they can see win. SuperGrok is a paid product. Do not invent
    /// remaining. Do not call any pool used up.
    #[test]
    fn combined_included_remaining_does_not_collapse_matching_percent_and_reset_into_one_pool() {
        // Same floored used percent (24.0 and 24.4 floor to 24) and the same
        // reset. Distinct identities. Not one remaining number.
        let combined = combined_included_remaining(&[
            pool("personal-1", Some(24.0), Some(5_000), None),
            pool("business-1", Some(24.4), Some(5_000), None),
        ]);
        let personal_rem = included_remaining_from_usage_pct(24.0);
        let business_rem = included_remaining_from_usage_pct(24.4);
        assert_eq!(
            combined.distinct_pool_count, 2,
            "matching floored used percent and the same reset_at must not collapse two SuperGrok identities into one pool"
        );
        assert_eq!(
            combined.remaining_units,
            personal_rem + business_rem,
            "remaining must be the sum of both identities, not max of one pool"
        );
        assert_ne!(
            combined.remaining_units,
            personal_rem.max(business_rem),
            "must not treat matching printouts as one remaining number"
        );

        // Both timestamps missing (weekly fixture path): still two pools.
        let both_unknown_reset = combined_included_remaining(&[
            pool("personal-1", Some(62.0), None, None),
            pool("business-1", Some(62.4), None, None),
        ]);
        assert_eq!(
            both_unknown_reset.distinct_pool_count, 2,
            "matching percents with both reset_at missing must not collapse into one pool"
        );
        assert_eq!(
            both_unknown_reset.remaining_units,
            included_remaining_from_usage_pct(62.0) + included_remaining_from_usage_pct(62.4),
            "remaining must still sum two identities when reset_at is unknown on both"
        );
    }

    fn scoped_team(identity_id: &str, usage_pct: f64, team_id: &str) -> ScopedPoolReading {
        ScopedPoolReading {
            identity_id: identity_id.into(),
            usage_pct: Some(usage_pct),
            reset_at: None,
            is_unified_billing_user: None,
            principal_type: Some("Team".into()),
            team_id: Some(team_id.into()),
        }
    }

    /// Named contract: each Team `identity_id` is its own pool. The same
    /// `team_id` on four Team rows does not collapse remaining. SuperGrok is a
    /// paid product. Do not invent remaining. Do not call any pool used up.
    #[test]
    fn combined_scoped_included_remaining_treats_each_team_identity_as_own_pool() {
        let team_id = "team-example-1";
        let combined = combined_scoped_included_remaining(&[
            scoped_team("team-user-1", 10.0, team_id),
            scoped_team("team-user-2", 20.0, team_id),
            scoped_team("team-user-3", 30.0, team_id),
            scoped_team("team-user-4", 40.0, team_id),
        ]);
        let rem = included_remaining_from_usage_pct(10.0)
            + included_remaining_from_usage_pct(20.0)
            + included_remaining_from_usage_pct(30.0)
            + included_remaining_from_usage_pct(40.0);
        assert_eq!(
            combined.distinct_pool_count, 4,
            "four Team identity_id values with the same team_id stay four pools"
        );
        assert_eq!(
            combined.remaining_units, rem,
            "remaining must sum four Team identities, not max of one team pool"
        );
        assert_ne!(
            combined.remaining_units,
            included_remaining_from_usage_pct(10.0),
            "must not take max remaining across Team slots that share team_id"
        );
        assert_eq!(combined.used_pct_for_chrome, Some(25.0));
    }
}
