//! Pure ranking among SuperGrok login identities when
//! `[auth] auto_use_included_limits` is enabled (not a `preferred_method` value).
//!
//! Prefer included SuperGrok limits before dollar extras and console credits.
//! Meters stay distinct: personal included, Business included, SuperGrok dollar
//! credits, and console team prepaid / API credits are never conflated.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Principal type string stored on Team / Business SuperGrok logins.
pub const TEAM_PRINCIPAL_TYPE: &str = "Team";

/// SuperGrok account role (not a `preferred_method` value).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupergrokAccountRole {
    Personal,
    Business,
}

/// Operator SuperGrok paying-identity pin in `$GROK_HOME/limits_pins.json`.
///
/// Unset means default rank: personal SuperGrok JWT while personal included
/// SuperGrok period limits have room. Not a `[auth]` key. Not
/// `preferred_method`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SupergrokIdentityPin {
    Personal,
    Business,
}

/// Snapshot of included-allowance headroom for one SuperGrok identity.
///
/// Pure input for ranking; no network, no secret store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupergrokIdentityHeadroom {
    /// Stable id for tests / multi-session store (user_id, team_id, scope key).
    pub identity_id: String,
    pub role: SupergrokAccountRole,
    /// Remaining included units (or any positive scale). `0` = exhausted.
    pub included_remaining: u64,
    /// When this identity's included allowance resets. Earlier wins when both
    /// still have headroom. `None` sorts after any known reset (unknown last).
    pub reset_at: Option<Timestamp>,
}

impl SupergrokIdentityHeadroom {
    pub fn has_included_headroom(&self) -> bool {
        self.included_remaining > 0
    }
}

/// Billing fields for one SuperGrok principal from credits poll.
///
/// Ranking uses included first (`usage_pct` / `reset_at`). After included is
/// exhausted, `prepaid_balance_cents` (SuperGrok Extra Usage Credits) acts as
/// the after-burner before console. Never console team prepaid.
#[derive(Debug, Clone, PartialEq)]
pub struct IncludedBillingFields {
    /// Included usage percent (0.0-100.0+). `None` = billing did not provide it.
    pub usage_pct: Option<f64>,
    /// When this principal's included pool resets (UTC). `None` = unknown.
    pub reset_at: Option<Timestamp>,
    /// Billing period type proto name when known (e.g. `USAGE_PERIOD_TYPE_WEEKLY`).
    pub period_type: Option<String>,
    /// SuperGrok session Extra Usage Credits remaining (USD cents) when observed.
    pub prepaid_balance_cents: Option<i64>,
    /// Grok Build `productUsage` % when observed on a credits poll for this principal.
    pub grok_build_usage_pct: Option<f64>,
}

/// One SuperGrok principal's included SuperGrok period reading for
/// [`combined_included_remaining`].
#[derive(Debug, Clone, PartialEq)]
pub struct IncludedPoolReading {
    pub identity_id: String,
    pub usage_pct: Option<f64>,
    pub reset_at: Option<Timestamp>,
    pub is_unified_billing_user: Option<bool>,
}

/// Included SuperGrok period reading plus principal and team for pool totals.
///
/// Each Team `identity_id` is its own pool. Matching `team_id` is not one meter.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopedPoolReading {
    pub identity_id: String,
    pub usage_pct: Option<f64>,
    pub reset_at: Option<Timestamp>,
    pub is_unified_billing_user: Option<bool>,
    pub principal_type: Option<String>,
    pub team_id: Option<String>,
}

impl From<&IncludedPoolReading> for ScopedPoolReading {
    fn from(row: &IncludedPoolReading) -> Self {
        Self {
            identity_id: row.identity_id.clone(),
            usage_pct: row.usage_pct,
            reset_at: row.reset_at,
            is_unified_billing_user: row.is_unified_billing_user,
            principal_type: None,
            team_id: None,
        }
    }
}

/// Remaining included SuperGrok period limits across distinct pools.
#[derive(Debug, Clone, PartialEq)]
pub struct CombinedIncludedRemaining {
    pub remaining_units: u64,
    pub distinct_pool_count: usize,
    /// Combined used percent for compact chrome. `None` when no known readings.
    pub used_pct_for_chrome: Option<f64>,
}

impl CombinedIncludedRemaining {
    pub fn empty() -> Self {
        Self {
            remaining_units: 0,
            distinct_pool_count: 0,
            used_pct_for_chrome: None,
        }
    }
}

/// Sum remaining included SuperGrok period limits across distinct pools.
pub fn combined_included_remaining(readings: &[IncludedPoolReading]) -> CombinedIncludedRemaining {
    let scoped: Vec<ScopedPoolReading> = readings.iter().map(ScopedPoolReading::from).collect();
    combined_scoped_included_remaining(&scoped)
}

/// Sum remaining included SuperGrok period limits with Team / `team_id`.
pub fn combined_scoped_included_remaining(
    readings: &[ScopedPoolReading],
) -> CombinedIncludedRemaining {
    let known: Vec<&ScopedPoolReading> =
        readings.iter().filter(|r| r.usage_pct.is_some()).collect();
    if known.is_empty() {
        return CombinedIncludedRemaining::empty();
    }

    let mut groups: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    for r in &known {
        if let Some(pct) = r.usage_pct {
            let rem = included_remaining_from_usage_pct(pct);
            let entry = groups.entry(r.identity_id.clone()).or_insert(0);
            *entry = (*entry).max(rem);
        }
    }
    combined_from_pool_remaining(groups.into_values())
}

fn combined_from_pool_remaining(
    pool_remaining: impl IntoIterator<Item = u64>,
) -> CombinedIncludedRemaining {
    let pool_remaining: Vec<u64> = pool_remaining.into_iter().collect();
    let distinct_pool_count = pool_remaining.len();
    let remaining_units: u64 = pool_remaining.iter().sum();
    let used_pct_for_chrome = if distinct_pool_count == 0 {
        None
    } else {
        let denom = 100.0 * distinct_pool_count as f64;
        let used = 100.0 - ((remaining_units as f64 / denom) * 100.0).floor();
        Some(used.clamp(0.0, 100.0))
    };
    CombinedIncludedRemaining {
        remaining_units,
        distinct_pool_count,
        used_pct_for_chrome,
    }
}

/// Compact / driver chrome: while any distinct included pool has remaining,
/// paint and drive included SuperGrok period limits (combined used percent).
pub fn chrome_included_usage_from_combined(
    active_known: bool,
    active_pct: f64,
    combined: &CombinedIncludedRemaining,
) -> (bool, f64) {
    if combined.remaining_units > 0
        && let Some(pct) = combined.used_pct_for_chrome
    {
        return (true, pct);
    }
    (active_known, active_pct)
}

/// Map included usage % to ranking headroom units.
pub fn included_remaining_from_usage_pct(usage_pct: f64) -> u64 {
    if usage_pct >= 100.0 {
        0
    } else {
        let rem = (100.0 - usage_pct).floor() as i64;
        rem.max(1) as u64
    }
}

/// Parse a billing period-end timestamp into UTC for ranking.
pub fn reset_at_from_period_end(period_end: &str) -> Option<Timestamp> {
    let s = period_end.trim();
    if s.is_empty() {
        return None;
    }
    s.parse().ok()
}

/// Apply included-billing fields onto one headroom row.
pub fn apply_included_billing_to_headroom(
    headroom: &mut SupergrokIdentityHeadroom,
    fields: &IncludedBillingFields,
    memo_exhausted: bool,
) {
    if let Some(pct) = fields.usage_pct {
        if pct < 100.0 {
            headroom.included_remaining = included_remaining_from_usage_pct(pct);
        }
    } else if memo_exhausted {
        headroom.included_remaining = 0;
    }
    if let Some(reset) = fields.reset_at {
        headroom.reset_at = Some(reset);
    }
}

/// Whether live billing usage shows free SuperGrok period headroom (used < 100%).
pub fn usage_pct_has_included_headroom(usage_pct: Option<f64>) -> bool {
    match usage_pct {
        Some(pct) => pct < 100.0,
        None => false,
    }
}

/// Enrich session candidates from a map of identity_id to included billing.
pub fn enrich_candidates_with_included_billing(
    candidates: &mut [SupergrokSessionCandidate],
    by_identity: &std::collections::BTreeMap<String, IncludedBillingFields>,
    memo_exhausted: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut clear_memo_tokens = Vec::new();
    for c in candidates.iter_mut() {
        let exhausted = memo_exhausted(&c.access_token);
        if let Some(fields) = by_identity.get(&c.headroom.identity_id) {
            apply_included_billing_to_headroom(&mut c.headroom, fields, exhausted);
            if fields.prepaid_balance_cents.is_some() {
                c.prepaid_balance_cents = fields.prepaid_balance_cents;
            }
            if exhausted && usage_pct_has_included_headroom(fields.usage_pct) {
                clear_memo_tokens.push(c.access_token.clone());
            }
        } else if exhausted {
            c.headroom.included_remaining = 0;
        }
    }
    clear_memo_tokens
}

/// True when SuperGrok session Extra Usage Credits remain (after-burner fuel).
pub fn has_positive_supergrok_dollar_credits(prepaid_balance_cents: Option<i64>) -> bool {
    prepaid_balance_cents.map(|c| c > 0).unwrap_or(false)
}

/// Plain role label for `/limits` / footer ("personal" | "business").
pub fn role_label(role: SupergrokAccountRole) -> &'static str {
    match role {
        SupergrokAccountRole::Personal => "personal",
        SupergrokAccountRole::Business => "business",
    }
}

/// Limits panel section title for a SuperGrok principal role.
pub fn principal_limits_label(role: SupergrokAccountRole) -> String {
    match role {
        SupergrokAccountRole::Personal => "SuperGrok (personal)".into(),
        SupergrokAccountRole::Business => "SuperGrok (business)".into(),
    }
}

/// Result of ranking SuperGrok identities for `auto_use_included_limits`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickSupergrokForAuto {
    /// Use this identity (has included headroom).
    Use {
        identity_id: String,
        role: SupergrokAccountRole,
    },
    /// Every known SuperGrok identity is out of included headroom.
    ExhaustedAll,
    /// No SuperGrok identities were provided.
    NoIdentities,
}

/// Pick which SuperGrok identity to use under `auto_use_included_limits`.
pub fn pick_supergrok_identity_for_auto(
    identities: &[SupergrokIdentityHeadroom],
) -> PickSupergrokForAuto {
    pick_supergrok_identity_for_auto_with_pin(identities, None)
}

/// Same as [`pick_supergrok_identity_for_auto`], honoring an operator
/// SuperGrok identity pin from `limits_pins.json`.
pub fn pick_supergrok_identity_for_auto_with_pin(
    identities: &[SupergrokIdentityHeadroom],
    identity_pin: Option<SupergrokIdentityPin>,
) -> PickSupergrokForAuto {
    if identities.is_empty() {
        return PickSupergrokForAuto::NoIdentities;
    }

    let personal_present = identities
        .iter()
        .any(|i| i.role == SupergrokAccountRole::Personal);
    let mut with_headroom: Vec<&SupergrokIdentityHeadroom> = identities
        .iter()
        .filter(|i| included_paying_headroom(i, personal_present, identity_pin))
        .collect();

    if with_headroom.is_empty() {
        return PickSupergrokForAuto::ExhaustedAll;
    }

    with_headroom.sort_by(|a, b| cmp_included_headroom_rank(a, b));

    let Some(best) = with_headroom.first().copied() else {
        return PickSupergrokForAuto::ExhaustedAll;
    };
    PickSupergrokForAuto::Use {
        identity_id: best.identity_id.clone(),
        role: best.role,
    }
}

fn cmp_included_headroom_rank(
    a: &SupergrokIdentityHeadroom,
    b: &SupergrokIdentityHeadroom,
) -> std::cmp::Ordering {
    included_role_rank(a.role)
        .cmp(&included_role_rank(b.role))
        .then_with(|| cmp_reset_at_sooner_first(a.reset_at, b.reset_at))
        .then_with(|| a.identity_id.cmp(&b.identity_id))
}

fn included_role_rank(role: SupergrokAccountRole) -> u8 {
    match role {
        SupergrokAccountRole::Personal => 0,
        SupergrokAccountRole::Business => 1,
    }
}

/// Team / Business SuperGrok JWT settles as team postpaid OAuth / Grok Build.
pub fn role_settles_as_team_oauth(role: SupergrokAccountRole) -> bool {
    matches!(role, SupergrokAccountRole::Business)
}

fn personal_supergrok_login_present(candidates: &[SupergrokSessionCandidate]) -> bool {
    candidates
        .iter()
        .any(|c| c.headroom.role == SupergrokAccountRole::Personal && !c.hard_expired)
}

fn included_paying_headroom(
    row: &SupergrokIdentityHeadroom,
    personal_login_present: bool,
    identity_pin: Option<SupergrokIdentityPin>,
) -> bool {
    match identity_pin {
        Some(SupergrokIdentityPin::Business) => row.role == SupergrokAccountRole::Business,
        Some(SupergrokIdentityPin::Personal) => row.role == SupergrokAccountRole::Personal,
        None => {
            if !row.has_included_headroom() {
                return false;
            }
            if personal_login_present && role_settles_as_team_oauth(row.role) {
                return false;
            }
            true
        }
    }
}

fn is_supergrok_paying_session(
    candidate: &SupergrokSessionCandidate,
    personal_login_present: bool,
    identity_pin: Option<SupergrokIdentityPin>,
) -> bool {
    match identity_pin {
        Some(SupergrokIdentityPin::Business) => {
            candidate.headroom.role == SupergrokAccountRole::Business
        }
        Some(SupergrokIdentityPin::Personal) => {
            candidate.headroom.role == SupergrokAccountRole::Personal
        }
        None => !(personal_login_present && role_settles_as_team_oauth(candidate.headroom.role)),
    }
}

fn live_supergrok_recovery_tokens(
    sessions: &[SupergrokSessionCandidate],
    console: &[String],
    personal_login_present: bool,
    identity_pin: Option<SupergrokIdentityPin>,
) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let push_live = |paying_only: bool,
                     seen: &mut std::collections::HashSet<String>,
                     out: &mut Vec<String>| {
        for c in sessions {
            if c.hard_expired {
                continue;
            }
            if paying_only && !is_supergrok_paying_session(c, personal_login_present, identity_pin)
            {
                continue;
            }
            let t = c.access_token.trim();
            if t.is_empty() || console.iter().any(|k| k == t) {
                continue;
            }
            if seen.insert(t.to_owned()) {
                out.push(t.to_owned());
            }
        }
    };
    push_live(true, &mut seen, &mut out);
    if out.is_empty() && identity_pin.is_none() {
        push_live(false, &mut seen, &mut out);
    }
    out
}

fn cmp_reset_at_sooner_first(a: Option<Timestamp>, b: Option<Timestamp>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(ra), Some(rb)) => ra.cmp(&rb),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Role inferred from auth session fields (team principal -> Business).
pub fn role_from_session_fields(
    principal_type: Option<&str>,
    team_id: Option<&str>,
) -> SupergrokAccountRole {
    if principal_type == Some(TEAM_PRINCIPAL_TYPE) && team_id.is_some() {
        SupergrokAccountRole::Business
    } else {
        SupergrokAccountRole::Personal
    }
}

/// One SuperGrok principal slot for multi-identity fixtures / store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupergrokPrincipalSlot {
    pub identity_id: String,
    pub role: SupergrokAccountRole,
    pub store_scope: String,
    pub user_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
}

/// Minimal input for [`list_supergrok_principal_slots`].
#[derive(Debug, Clone)]
pub struct SupergrokPrincipalSlotInput {
    pub is_supergrok_session: bool,
    pub user_id: String,
    pub principal_type: Option<String>,
    pub team_id: Option<String>,
    pub identity_id: Option<String>,
}

/// List SuperGrok (OIDC/session) principal slots from an auth store map.
pub fn list_supergrok_principal_slots(
    entries: &[(String, SupergrokPrincipalSlotInput)],
) -> Vec<SupergrokPrincipalSlot> {
    entries
        .iter()
        .filter(|(_, input)| input.is_supergrok_session)
        .map(|(scope, input)| SupergrokPrincipalSlot {
            identity_id: input.identity_id.clone().unwrap_or_else(|| scope.clone()),
            role: role_from_session_fields(
                input.principal_type.as_deref(),
                input.team_id.as_deref(),
            ),
            store_scope: scope.clone(),
            user_id: input.user_id.clone(),
            team_id: input.team_id.clone(),
        })
        .collect()
}

/// SuperGrok session with access token + included headroom for auto ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupergrokSessionCandidate {
    pub headroom: SupergrokIdentityHeadroom,
    pub access_token: String,
    pub prepaid_balance_cents: Option<i64>,
    pub hard_expired: bool,
}

/// Ordered SuperGrok tokens that still have included headroom (best first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoSupergrokOrder {
    pub live_tokens: Vec<String>,
    pub live_identity_ids: Vec<String>,
    pub exhausted_all_included: bool,
}

/// Primary + failover for `auto_use_included_limits`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoCredentialOrder {
    pub primary: Option<String>,
    pub failover: Vec<String>,
    pub primary_is_supergrok_included: bool,
    pub exhausted_all_supergrok_included: bool,
    pub session_identity_key: Option<String>,
}

/// Whether the live SessionToken bearer should switch to free SuperGrok period
/// ranked primary (different non-empty JWT).
pub fn session_bearer_should_align_to_ranked_free_period_primary(
    current_bearer: Option<&str>,
    ranked_primary: Option<&str>,
) -> bool {
    let cur = current_bearer.map(str::trim).filter(|s| !s.is_empty());
    let ranked = ranked_primary.map(str::trim).filter(|s| !s.is_empty());
    match (cur, ranked) {
        (Some(c), Some(r)) => c != r,
        _ => false,
    }
}

/// Pure ranking of SuperGrok candidates with included paying headroom,
/// parameterized by an `auth_failed` predicate.
pub fn order_live_supergrok_for_auto_with_pin_and_auth_filter(
    candidates: &[SupergrokSessionCandidate],
    identity_pin: Option<SupergrokIdentityPin>,
    auth_failed: impl Fn(&str) -> bool,
) -> AutoSupergrokOrder {
    if candidates.is_empty() {
        return AutoSupergrokOrder {
            live_tokens: Vec::new(),
            live_identity_ids: Vec::new(),
            exhausted_all_included: false,
        };
    }

    let personal_present = personal_supergrok_login_present(candidates);

    let mut live: Vec<&SupergrokSessionCandidate> = candidates
        .iter()
        .filter(|c| {
            !c.hard_expired
                && included_paying_headroom(&c.headroom, personal_present, identity_pin)
                && !auth_failed(&c.headroom.identity_id)
        })
        .collect();

    if live.is_empty() {
        let only_auth_failed_paying = candidates.iter().any(|c| {
            !c.hard_expired
                && included_paying_headroom(&c.headroom, personal_present, identity_pin)
                && auth_failed(&c.headroom.identity_id)
        }) && candidates.iter().all(|c| {
            c.hard_expired
                || !included_paying_headroom(&c.headroom, personal_present, identity_pin)
                || auth_failed(&c.headroom.identity_id)
        });
        if only_auth_failed_paying {
            return AutoSupergrokOrder {
                live_tokens: Vec::new(),
                live_identity_ids: Vec::new(),
                exhausted_all_included: true,
            };
        }
        let headrooms: Vec<SupergrokIdentityHeadroom> =
            candidates.iter().map(|c| c.headroom.clone()).collect();
        return match pick_supergrok_identity_for_auto_with_pin(&headrooms, identity_pin) {
            PickSupergrokForAuto::NoIdentities => AutoSupergrokOrder {
                live_tokens: Vec::new(),
                live_identity_ids: Vec::new(),
                exhausted_all_included: false,
            },
            PickSupergrokForAuto::ExhaustedAll => AutoSupergrokOrder {
                live_tokens: Vec::new(),
                live_identity_ids: Vec::new(),
                exhausted_all_included: true,
            },
            PickSupergrokForAuto::Use { .. } => {
                let mut fallback: Vec<&SupergrokSessionCandidate> = candidates
                    .iter()
                    .filter(|c| {
                        !c.hard_expired
                            && included_paying_headroom(&c.headroom, personal_present, identity_pin)
                    })
                    .collect();
                sort_live_supergrok_by_reset(&mut fallback);
                AutoSupergrokOrder {
                    live_tokens: fallback.iter().map(|c| c.access_token.clone()).collect(),
                    live_identity_ids: fallback
                        .iter()
                        .map(|c| c.headroom.identity_id.clone())
                        .collect(),
                    exhausted_all_included: false,
                }
            }
        };
    }

    sort_live_supergrok_by_reset(&mut live);
    AutoSupergrokOrder {
        live_tokens: live.iter().map(|c| c.access_token.clone()).collect(),
        live_identity_ids: live
            .iter()
            .map(|c| c.headroom.identity_id.clone())
            .collect(),
        exhausted_all_included: false,
    }
}

fn sort_live_supergrok_by_reset(live: &mut [&SupergrokSessionCandidate]) {
    live.sort_by(|a, b| cmp_included_headroom_rank(&a.headroom, &b.headroom));
}

/// Pure credential ordering for `auto_use_included_limits`, parameterized by
/// an explicit identity pin and an `auth_failed` predicate.
pub fn order_credentials_for_preferred_auto_with_pin_and_auth_filter(
    sessions: &[SupergrokSessionCandidate],
    console_keys: &[String],
    identity_pin: Option<SupergrokIdentityPin>,
    auth_failed: impl Fn(&str) -> bool,
) -> AutoCredentialOrder {
    let ranked =
        order_live_supergrok_for_auto_with_pin_and_auth_filter(sessions, identity_pin, auth_failed);
    let mut console: Vec<String> = console_keys
        .iter()
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .collect();
    console.retain(|k| !ranked.live_tokens.iter().any(|t| t.trim() == k));

    if !ranked.live_tokens.is_empty() {
        let mut live = ranked.live_tokens;
        let primary = live.remove(0);
        let session_key = primary.clone();
        let failover = live;
        return AutoCredentialOrder {
            primary: Some(primary),
            failover,
            primary_is_supergrok_included: true,
            exhausted_all_supergrok_included: false,
            session_identity_key: Some(session_key),
        };
    }

    let exhausted_all = ranked.exhausted_all_included || !sessions.is_empty();
    let personal_present = personal_supergrok_login_present(sessions);

    let mut with_dollar_credits: Vec<&SupergrokSessionCandidate> = sessions
        .iter()
        .filter(|c| {
            !c.hard_expired
                && has_positive_supergrok_dollar_credits(c.prepaid_balance_cents)
                && is_supergrok_paying_session(c, personal_present, identity_pin)
        })
        .collect();
    if !with_dollar_credits.is_empty() {
        with_dollar_credits.sort_by(|a, b| {
            b.prepaid_balance_cents
                .cmp(&a.prepaid_balance_cents)
                .then_with(|| a.headroom.identity_id.cmp(&b.headroom.identity_id))
        });
        let mut tokens: Vec<String> = with_dollar_credits
            .iter()
            .map(|c| c.access_token.clone())
            .collect();
        tokens.retain(|t| !console.iter().any(|k| k == t));
        if !tokens.is_empty() {
            let primary = tokens.remove(0);
            let session_key = primary.clone();
            let mut failover = tokens;
            console.retain(|k| k != &primary && !failover.iter().any(|t| t == k));
            failover.extend(console);
            return AutoCredentialOrder {
                primary: Some(primary),
                failover,
                primary_is_supergrok_included: true,
                exhausted_all_supergrok_included: exhausted_all,
                session_identity_key: Some(session_key),
            };
        }
    }

    let recovery =
        live_supergrok_recovery_tokens(sessions, &console, personal_present, identity_pin);
    if !recovery.is_empty() {
        let mut tokens = recovery;
        let primary = tokens.remove(0);
        let session_key = primary.clone();
        let mut failover = tokens;
        console.retain(|k| k != &primary && !failover.iter().any(|t| t == k));
        failover.extend(console);
        return AutoCredentialOrder {
            primary: Some(primary),
            failover,
            primary_is_supergrok_included: true,
            exhausted_all_supergrok_included: exhausted_all,
            session_identity_key: Some(session_key),
        };
    }

    let session_identity_key = None;
    let mut keys = console;
    let primary = if keys.is_empty() {
        None
    } else {
        Some(keys.remove(0))
    };
    AutoCredentialOrder {
        primary,
        failover: keys,
        primary_is_supergrok_included: false,
        exhausted_all_supergrok_included: exhausted_all,
        session_identity_key,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(secs: i64) -> Timestamp {
        Timestamp::from_second(secs).expect("valid ts")
    }

    #[test]
    fn personal_included_wins_over_business_and_omits_console() {
        let sessions = vec![
            SupergrokSessionCandidate {
                headroom: SupergrokIdentityHeadroom {
                    identity_id: "biz-1".into(),
                    role: SupergrokAccountRole::Business,
                    included_remaining: 90,
                    reset_at: Some(ts(100)),
                },
                access_token: "tok-biz".into(),
                prepaid_balance_cents: None,
                hard_expired: false,
            },
            SupergrokSessionCandidate {
                headroom: SupergrokIdentityHeadroom {
                    identity_id: "pers-1".into(),
                    role: SupergrokAccountRole::Personal,
                    included_remaining: 40,
                    reset_at: Some(ts(200)),
                },
                access_token: "tok-pers".into(),
                prepaid_balance_cents: None,
                hard_expired: false,
            },
        ];
        let order = order_credentials_for_preferred_auto_with_pin_and_auth_filter(
            &sessions,
            &["console-key".into()],
            None,
            |_| false,
        );
        assert_eq!(order.primary.as_deref(), Some("tok-pers"));
        assert!(order.failover.is_empty());
        assert!(order.primary_is_supergrok_included);
        assert!(!order.exhausted_all_supergrok_included);
    }

    #[test]
    fn combined_included_remaining_keeps_distinct_identities_separate() {
        let readings = vec![
            IncludedPoolReading {
                identity_id: "acct-a".into(),
                usage_pct: Some(50.0),
                reset_at: None,
                is_unified_billing_user: Some(true),
            },
            IncludedPoolReading {
                identity_id: "acct-b".into(),
                usage_pct: Some(0.0),
                reset_at: None,
                is_unified_billing_user: Some(true),
            },
        ];
        let combined = combined_included_remaining(&readings);
        assert_eq!(combined.distinct_pool_count, 2);
        assert_eq!(combined.remaining_units, 150);
        assert_eq!(combined.used_pct_for_chrome, Some(25.0));
    }

    #[test]
    fn role_from_session_fields_matches_capitalized_team_principal_type() {
        assert_eq!(TEAM_PRINCIPAL_TYPE, "Team");
        assert_eq!(
            role_from_session_fields(Some("Team"), Some("team-1")),
            SupergrokAccountRole::Business
        );
        assert_eq!(
            role_from_session_fields(Some("Team"), None),
            SupergrokAccountRole::Personal
        );
        assert_eq!(
            role_from_session_fields(Some("User"), Some("team-1")),
            SupergrokAccountRole::Personal
        );
    }
}
