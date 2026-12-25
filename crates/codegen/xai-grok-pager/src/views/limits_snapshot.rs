//! SuperGrok / console spend meters for `/limits` detail view.
//!
//! Single source-of-truth **view-model** for the limits panel. Pure formatters
//! take a [`LimitsSnapshot`] (or build one from cached billing) — no network.
//!
//! Meters stay distinct in all copy:
//! - SuperGrok **included** weekly/monthly allowance (percent)
//! - SuperGrok **dollar credits** (prepaid session balance)
//! - **Console team prepaid** (Management API balance when configured; else
//!   honest not-configured / loading / unavailable copy, never a soft
//!   "feature unfinished" placeholder)
//! - **Console team postpaid** OAuth vs API class (invoice preview; distinct
//!   from prepaid remaining and SuperGrok dollar credits)
//!
//! Footer / credit bar stays one-line; `/limits` is the multi-line detail.
//! Dual SuperGrok principals use [`LimitsSnapshot::extra_principals`] (stacked
//! sections) with role labels when two OIDC principals exist.

use super::credit_bar::{
    AutoTopupInfo, ConsoleTeamPrepaidGap, CreditBalance, SamplingIdentityKind,
};

#[cfg(feature = "xai-grok-sampling-types")]
pub use xai_grok_sampling_types::BillingCreditsCard;

/// GetAmountToPay card status. Mirrors `xai-grok-sampling-types` when that
/// feature is off so `/limits` still type-checks.
#[cfg(not(feature = "xai-grok-sampling-types"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BillingCreditsCard {
    Fetched,
    Error,
    #[default]
    NotFetched,
}

#[cfg(not(feature = "xai-grok-sampling-types"))]
impl BillingCreditsCard {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Fetched => "fetched",
            Self::Error => "error",
            Self::NotFetched => "not_fetched",
        }
    }
}

/// Where a SuperGrok free-period included % reading came from.
///
/// Keeps dual unified fill honest: a filled row is not a successful poll of
/// that principal's JWT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IncludedSource {
    /// Not known (cold single-login / no reading).
    #[default]
    Unknown,
    /// Credits poll succeeded for this principal this run / active cache.
    LivePoll,
    /// Process included-billing cache (sibling remember), not a fill copy.
    ProcessCache,
    /// Copied from sibling under unified SuperGrok pool fill.
    SharedPoolFill,
}

impl IncludedSource {
    /// Wire value for `limits --json` (`includedSource`).
    pub fn as_wire(self) -> Option<&'static str> {
        match self {
            Self::Unknown => None,
            Self::LivePoll => Some("live_poll"),
            Self::ProcessCache => Some("process_cache"),
            Self::SharedPoolFill => Some("shared_pool_fill"),
        }
    }
}

/// One SuperGrok principal's meters (personal and/or business).
#[derive(Debug, Clone, PartialEq)]
pub struct PrincipalLimitsSlot {
    /// Short plain label, e.g. `"SuperGrok"` or `"SuperGrok (business)"`.
    pub label: String,
    /// Included allowance (weekly/monthly %), if known.
    pub included: Option<IncludedAllowanceMeter>,
    /// SuperGrok dollar credits, if known and positive.
    pub dollar_credits: Option<DollarCreditsMeter>,
    /// When false, SuperGrok dollar credits were never observed for this principal
    /// (sibling included-only poll). Format as honest absence, not "none on file".
    pub dollar_credits_observed: bool,
    /// Grok Build `productUsage` % when observed on a credits poll for this
    /// principal. `None` when not on wire / sibling cache-only.
    pub grok_build_usage_pct: Option<f64>,
    /// True when this principal's JWT polled credits successfully this run
    /// (or active path known OK). False when poll failed or slot was only
    /// filled from the shared pool / cold.
    pub poll_succeeded: bool,
    /// Provenance for the free SuperGrok period included % on this row.
    pub included_source: IncludedSource,
    /// Short poll fail class when known (`auth`, `network`, `other`).
    pub poll_error_class: Option<&'static str>,
}

/// SuperGrok included allowance (not SuperGrok dollar credits, not console).
#[derive(Debug, Clone, PartialEq)]
pub struct IncludedAllowanceMeter {
    /// `"Weekly"`, `"Monthly"`, or `"Included"` when period type unknown.
    pub period_label: &'static str,
    /// Usage percent of the included pool (0.0–100.0+).
    pub used_pct: f64,
    /// Wall-clock next reset when billing provided it (local display string).
    pub next_reset_display: Option<String>,
    /// Absolute next reset (UTC) for live countdown; `None` when unknown.
    pub next_reset_at: Option<jiff::Timestamp>,
}

impl IncludedAllowanceMeter {
    /// Floored used % (matches SpendingLimiter / `/usage` summary).
    pub fn used_pct_floored(&self) -> i64 {
        self.used_pct.floor() as i64
    }

    /// Remaining % as floor-complement of used (99.994% → 1% left).
    pub fn remaining_pct_floored(&self) -> i64 {
        (100 - self.used_pct_floored()).max(0)
    }

    /// Remaining fraction of included allowance (0.0 = empty, 1.0 = full).
    pub fn remaining_fraction(&self) -> f32 {
        (self.remaining_pct_floored() as f32 / 100.0).clamp(0.0, 1.0)
    }
}

/// SuperGrok dollar credits (session billing path only).
#[derive(Debug, Clone, PartialEq)]
pub struct DollarCreditsMeter {
    /// Absolute USD cents (billing may store negative accounting cents).
    pub balance_cents: i64,
    /// Auto top-up summary line without the leading label, or `None` when unknown.
    pub auto_topup: Option<AutoTopupLine>,
}

/// How auto top-up is described under SuperGrok dollar credits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoTopupLine {
    Disabled,
    /// Enabled with optional per-trigger and monthly max (absolute cents).
    Enabled {
        topup_cents: Option<i64>,
        max_monthly_cents: Option<i64>,
    },
}

/// Console team postpaid invoice preview aggregates (Management API M3).
///
/// Distinct from [`ConsoleMeter::balance_cents`] (prepaid remaining) and from
/// SuperGrok dollar credits. Amounts are non-negative USD cents for the current
/// invoice period.
///
/// [`Self::default_credits_cents`] is postpaid preview `defaultCredits`
/// (often ~$1500 on the wire). It is **not** Credits remaining, **not** the
/// prepaid wallet, **not** included SuperGrok period limits, and **not**
/// SuperGrok top-up dollars.
/// [`Self::default_credits_issued_cents`] is default credits issued on this
/// invoice preview. It is not the granted share of dashboard Credits remaining.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleTeamPostpaidMeter {
    pub period_total_cents: i64,
    pub oauth_class_cents: i64,
    pub api_class_cents: i64,
    pub other_class_cents: i64,
    /// Postpaid preview `defaultCredits` in USD cents when present.
    /// Not Credits remaining. Not the prepaid wallet.
    pub default_credits_cents: Option<i64>,
    /// Default credits issued on this invoice preview, in USD cents, when
    /// `coreInvoice.defaultCreditsIssued` was in the preview. `None` means
    /// the issued amount was not in the preview.
    pub default_credits_issued_cents: Option<i64>,
}

impl ConsoleTeamPostpaidMeter {
    /// True when OAuth class spend is strictly greater than API class and &gt; 0.
    pub fn oauth_class_dominates(&self) -> bool {
        self.oauth_class_cents > 0 && self.oauth_class_cents > self.api_class_cents
    }

    /// Build from a shell Management postpaid preview meter.
    pub fn from_preview(p: &xai_grok_shell::auth::ConsoleTeamPostpaidPreview) -> Self {
        Self {
            period_total_cents: p.period_total_cents,
            oauth_class_cents: p.oauth_class_cents,
            api_class_cents: p.api_class_cents,
            other_class_cents: p.other_class_cents,
            default_credits_cents: p.default_credits_cents,
            default_credits_issued_cents: p.default_credits_issued_cents,
        }
    }
}

/// One description row on the Management usage series (spend over a day window).
#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleTeamUsageSeriesRow {
    pub label: String,
    /// Plain class label: `oauth_grok_build`, `api_key`, or `other`.
    pub class_wire: &'static str,
    pub total_usd: f64,
}

/// Management POST usage analytics summary for `/limits` (not prepaid, not SuperGrok).
#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleTeamUsageSeriesSummary {
    pub start_time: String,
    pub end_time: String,
    pub timezone: String,
    pub oauth_class_usd: f64,
    pub api_class_usd: f64,
    pub other_class_usd: f64,
    /// Top description rows by total (already sorted descending in shell).
    pub top_rows: Vec<ConsoleTeamUsageSeriesRow>,
    pub limit_reached: bool,
}

impl ConsoleTeamUsageSeriesSummary {
    /// Build from a shell Management usage series meter (keeps top 5 rows).
    pub fn from_series(s: &xai_grok_shell::auth::ConsoleTeamUsageSeries) -> Self {
        let top_rows = s
            .rows
            .iter()
            .take(5)
            .map(|r| ConsoleTeamUsageSeriesRow {
                label: r.label.clone(),
                class_wire: match r.class {
                    xai_grok_shell::auth::PostpaidLineClass::Oauth => "oauth_grok_build",
                    xai_grok_shell::auth::PostpaidLineClass::Api => "api_key",
                    xai_grok_shell::auth::PostpaidLineClass::Other => "other",
                },
                total_usd: r.total_usd,
            })
            .collect();
        Self {
            start_time: s.start_time.clone(),
            end_time: s.end_time.clone(),
            timezone: s.timezone.clone(),
            oauth_class_usd: s.oauth_class_usd,
            api_class_usd: s.api_class_usd,
            other_class_usd: s.other_class_usd,
            top_rows,
            limit_reached: s.limit_reached,
        }
    }

    pub fn period_total_usd(&self) -> f64 {
        self.oauth_class_usd + self.api_class_usd + self.other_class_usd
    }
}

/// Why team postpaid dollars are absent (honest gap; never invent $).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConsoleTeamPostpaidGap {
    /// No Management API key configured.
    #[default]
    MissingManagementKey,
    /// Key present but team id unknown.
    MissingTeamId,
    /// Key+team known but fetch failed / empty body.
    Unavailable,
}

impl ConsoleTeamPostpaidGap {
    /// Stable wire value for `limits --json`.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::MissingManagementKey => "no_management_key",
            Self::MissingTeamId => "no_management_team_id",
            Self::Unavailable => "team_postpaid_unavailable",
        }
    }

    /// Short human gap (console section).
    pub fn as_display_str(self) -> &'static str {
        match self {
            Self::MissingManagementKey => "needs management key",
            Self::MissingTeamId => "needs team id",
            Self::Unavailable => "team postpaid unavailable",
        }
    }

    /// Gap after a billing attempt when cents are still unknown.
    pub fn after_billing_fetch(has_mgmt_key: bool, has_mgmt_team: bool) -> Self {
        if !has_mgmt_key {
            Self::MissingManagementKey
        } else if !has_mgmt_team {
            Self::MissingTeamId
        } else {
            Self::Unavailable
        }
    }
}

/// Console / Business API key path.
///
/// `PartialEq` only: [`Self::usage_series`] carries USD floats (docs series
/// values), so `Eq` would be dishonest.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleMeter {
    /// True when live sampling is on a console key.
    pub is_live: bool,
    /// True when an **inference** console / Business API key exists (env or
    /// secret store). Distinct from live sampling and from the Management API
    /// key used for team prepaid balance.
    pub key_available: bool,
    /// Console **team prepaid** remaining USD cents from the Management API
    /// (`GET …/billing/teams/{team_id}/prepaid/balance` `total.val`). `None` = use
    /// [`Self::prepaid_gap`] for honest copy. Never SuperGrok dollar credits.
    /// Never the console.x.ai Billing Credits card.
    pub balance_cents: Option<i64>,
    /// Billing Credits card from GetAmountToPay remaining. Never filled from
    /// [`Self::balance_cents`].
    pub billing_credits_card: BillingCreditsCard,
    /// Remaining USD cents when [`Self::billing_credits_card`] is `fetched`.
    pub billing_credits_cents: Option<i64>,
    /// Why dollars are absent when [`Self::balance_cents`] is `None`.
    pub prepaid_gap: ConsoleTeamPrepaidGap,
    /// Team postpaid invoice preview (OAuth vs API class). Distinct from
    /// prepaid remaining. `None` + [`Self::postpaid_gap`] when unknown.
    pub postpaid: Option<ConsoleTeamPostpaidMeter>,
    /// Why postpaid is absent when [`Self::postpaid`] is `None`.
    pub postpaid_gap: ConsoleTeamPostpaidGap,
    /// Optional Management usage spend series (POST analytics) for a day window.
    /// Distinct from period postpaid totals and from prepaid remaining.
    pub usage_series: Option<ConsoleTeamUsageSeriesSummary>,
}

impl ConsoleMeter {
    /// Console **chat/API key** status for `/limits` (not Management prepaid).
    ///
    /// Key presence is implicit when a request path is shown:
    /// - key on file + console serving → `Requests: console`
    /// - key on file + SuperGrok serving → `Requests: SuperGrok`
    /// - no console chat key → `no key`
    ///
    /// Management key absence belongs only on the Balance line.
    pub fn key_status_line(&self) -> &'static str {
        if self.is_live {
            // Live console burn implies the key is present and handling requests.
            "Requests: console"
        } else if self.key_available {
            "Requests: SuperGrok"
        } else {
            "no key"
        }
    }
}

/// Full `/limits` view-model (single principal + console + optional extra principals).
#[derive(Debug, Clone, PartialEq)]
pub struct LimitsSnapshot {
    /// Which identity Build is actually burning right now.
    pub live_identity: SamplingIdentityKind,
    /// When live is SuperGrok and the principal role is known: `"personal"` or
    /// `"business"`. `None` = single-login / unknown (keep generic live line).
    pub live_principal_label: Option<String>,
    /// Primary SuperGrok principal (active / single-login first).
    pub primary: PrincipalLimitsSlot,
    /// Additional SuperGrok principals (e.g. Business when personal is primary).
    pub extra_principals: Vec<PrincipalLimitsSlot>,
    /// Console key + team prepaid (key status separate from Balance gap).
    pub console: ConsoleMeter,
    /// Never true from matching independent polls (same floored included
    /// SuperGrok period used percent and the same reset display or
    /// `period_end_at`). grok-oss limits JSON is a client printout, not xAI
    /// billing truth. Operator Usage pages they can see still win. Never true
    /// from one poll's `is_unified_billing_user` plus a copy onto the other
    /// row. Also not console.x.ai Grok Business license seat/message usage.
    pub shared_unified_supergrok_pool: bool,
    /// When true, emit the optional flat-poll honesty note (included debit
    /// unproven). Caller supplies evidence — do not invent inference counters.
    pub flat_poll_unproven_debit: bool,
    /// True when the flat window observed Grok Build product % (name it in the
    /// note only when true). Ignored when [`Self::flat_poll_unproven_debit`] is
    /// false.
    pub flat_poll_observed_build: bool,
    /// True when the flat window observed SuperGrok dollar credits. Ignored when
    /// [`Self::flat_poll_unproven_debit`] is false.
    pub flat_poll_observed_dollar_credits: bool,
    /// Stored SuperGrok logins and console key fingerprints (no secrets).
    pub discovered_identities: DiscoveredIdentities,
    /// SuperGrok pool printout from the shared snapshot / limits leader.
    /// `None` on hermetic fixtures. TUI does not call xAI. Without an explicit
    /// refresh this is snapshot-only. grok-oss limits output is a client
    /// printout, not xAI billing truth.
    pub pool_usage: Option<xai_grok_shell::auth::PoolUsageReport>,
}

/// One stored SuperGrok login as the product can see it (role + fingerprint).
///
/// Never holds a JWT or API key. Used by `/limits` and `limits --json`
/// **Discovered identities**.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSupergrokSession {
    /// `personal` or `business` when known.
    pub role: String,
    /// Blake3 hex of the session token. Omitted when the fixture has no token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// `oidc` or `external` when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Stored account email when the login recorded one. Not a token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// Combined **what we can see**: stored SuperGrok logins and console keys.
///
/// Honest when only one SuperGrok session is stored: no invented Business /
/// Team row. Fingerprints only, never secrets.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredIdentities {
    pub supergrok_sessions: Vec<DiscoveredSupergrokSession>,
    pub console_key_fingerprints: Vec<String>,
    /// True when exactly one SuperGrok session is stored.
    pub only_one_supergrok_session: bool,
    /// Set when [`Self::only_one_supergrok_session`]: included SuperGrok period
    /// limits can only be checked for that login until a second grok-oss login.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub honesty: Option<String>,
    /// Email of the SuperGrok session the next request uses, when stored.
    /// Absent when that login did not record an email. Not a token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_request_oauth_email: Option<String>,
}

impl DiscoveredIdentities {
    /// Build from stored SuperGrok sessions and console key fingerprints.
    pub fn from_sessions(
        supergrok_sessions: Vec<DiscoveredSupergrokSession>,
        console_key_fingerprints: Vec<String>,
    ) -> Self {
        let only_one = supergrok_sessions.len() == 1;
        Self {
            honesty: if only_one {
                Some(
                    xai_grok_shell::auth::NOTE_SINGLE_SUPERGROK_SESSION_CANNOT_SEE_TEAM_PLAN
                        .to_string(),
                )
            } else {
                None
            },
            only_one_supergrok_session: only_one,
            supergrok_sessions,
            console_key_fingerprints,
            next_request_oauth_email: None,
        }
    }

    /// Doctor / `auth.json` listings (fingerprints only).
    pub fn from_dual_auth(dual: &xai_grok_shell::auth::DualAuthStatus) -> Self {
        let sessions = dual
            .supergrok_principals
            .iter()
            .map(|p| DiscoveredSupergrokSession {
                role: p.role_label.to_string(),
                fingerprint: Some(p.fingerprint.clone()),
                mode: Some(p.mode_label.to_string()),
                email: p.email.clone(),
            })
            .collect();
        let mut out = Self::from_sessions(sessions, dual.stored_fingerprints.clone());
        // A SuperGrok session with no listed principal is still only one
        // stored login. Do not invent a Business / Team row.
        if dual.session_present && dual.supergrok_principals.len() < 2 {
            out.only_one_supergrok_session = true;
            out.honesty = Some(
                xai_grok_shell::auth::NOTE_SINGLE_SUPERGROK_SESSION_CANNOT_SEE_TEAM_PLAN
                    .to_string(),
            );
        }
        out
    }

    /// Infer stored SuperGrok roles from `/limits` principal rows (no secrets).
    ///
    /// Hermetic fixtures have no JWT, so fingerprints stay empty. Live collect
    /// overlays [`Self::from_dual_auth`] for fingerprints.
    pub fn from_principal_inputs(principals: &[PrincipalLimitsInput]) -> Self {
        let sessions = principals
            .iter()
            .map(|p| DiscoveredSupergrokSession {
                role: discovered_role_from_principal(p),
                fingerprint: None,
                mode: None,
                email: None,
            })
            .collect();
        Self::from_sessions(sessions, Vec::new())
    }

    fn from_snapshot_slots(
        primary: &PrincipalLimitsSlot,
        extras: &[PrincipalLimitsSlot],
        live_role: Option<&str>,
    ) -> Self {
        let mut sessions = Vec::with_capacity(1 + extras.len());
        sessions.push(DiscoveredSupergrokSession {
            role: discovered_role_from_label(&primary.label, live_role),
            fingerprint: None,
            mode: None,
            email: None,
        });
        for extra in extras {
            sessions.push(DiscoveredSupergrokSession {
                role: discovered_role_from_label(&extra.label, None),
                fingerprint: None,
                mode: None,
                email: None,
            });
        }
        Self::from_sessions(sessions, Vec::new())
    }
}

fn discovered_role_from_principal(p: &PrincipalLimitsInput) -> String {
    if let Some(role) = p
        .role_label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return role.to_string();
    }
    discovered_role_from_label(&p.label, Some("personal"))
}

fn discovered_role_from_label(label: &str, fallback: Option<&str>) -> String {
    if let Some(role) = label
        .strip_prefix("SuperGrok (")
        .and_then(|s| s.strip_suffix(')'))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return role.to_string();
    }
    fallback
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("personal")
        .to_string()
}

/// One SuperGrok principal input for multi-principal `/limits` build.
#[derive(Debug, Clone, Default)]
pub struct PrincipalLimitsInput {
    /// Section title, e.g. `"SuperGrok (personal)"`.
    pub label: String,
    /// Role tag for live line (`"personal"` / `"business"`), when known.
    pub role_label: Option<String>,
    /// Billing for this principal when known; `None` → honest "no data yet".
    pub balance: Option<CreditBalance>,
    /// Auto top-up (usually only on the principal that was polled).
    pub autotopup: Option<AutoTopupInfo>,
    /// When true, `balance` only carries included % / reset from the process
    /// included-billing cache (sibling poll). SuperGrok dollar credits were
    /// not observed. Do not render "none on file".
    pub included_billing_only: bool,
    /// Live credits poll succeeded for this principal this collect. `None` =
    /// unknown (legacy callers); `Some(false)` = failed; `Some(true)` = OK.
    pub poll_succeeded: Option<bool>,
    /// Short fail class when poll failed (`auth`, `network`, `other`).
    pub poll_error_class: Option<&'static str>,
}

impl LimitsSnapshot {
    /// Build from cached billing + live sampling identity (hermetic; no I/O).
    ///
    /// `balance` / `autotopup` come from the pager cache (`CreditBalance` /
    /// `AutoTopupInfo`). Missing balance yields empty included / SuperGrok dollar
    /// credits meters with honest "no data" formatting. Single SuperGrok section labeled
    /// `"SuperGrok"` (use [`Self::from_principals`] for dual rows).
    pub fn from_billing(
        balance: Option<&CreditBalance>,
        autotopup: Option<&AutoTopupInfo>,
        live_identity: SamplingIdentityKind,
    ) -> Self {
        let (included, dollar_credits) = match balance {
            Some(bal) => (
                included_from_balance(bal),
                dollar_credits_from_balance(bal, autotopup),
            ),
            None => (None, None),
        };
        let included_source = if included.is_some() {
            IncludedSource::LivePoll
        } else {
            IncludedSource::Unknown
        };
        let discovered_identities = if live_identity.is_console() && included.is_none() {
            DiscoveredIdentities::default()
        } else {
            DiscoveredIdentities::from_sessions(
                vec![DiscoveredSupergrokSession {
                    role: "personal".into(),
                    fingerprint: None,
                    mode: None,
                    email: None,
                }],
                Vec::new(),
            )
        };
        Self {
            live_identity,
            live_principal_label: None,
            primary: PrincipalLimitsSlot {
                label: "SuperGrok".into(),
                included,
                dollar_credits,
                // Single-login path: full billing cache or cold "none on file".
                dollar_credits_observed: true,
                grok_build_usage_pct: balance.and_then(|b| b.grok_build_usage_pct),
                poll_succeeded: balance.is_some(),
                included_source,
                poll_error_class: None,
            },
            extra_principals: Vec::new(),
            console: ConsoleMeter {
                is_live: live_identity.is_console(),
                // Default unknown; wire via [`Self::with_console_key_available`].
                key_available: live_identity.is_console(),
                // Callers attach Management prepaid via
                // [`Self::with_console_balance_cents`] when known.
                // Default gap = missing management key (most common dogfood miss);
                // wire real gap via [`Self::with_console_prepaid_gap`].
                balance_cents: None,
                billing_credits_card: BillingCreditsCard::NotFetched,
                billing_credits_cents: None,
                prepaid_gap: ConsoleTeamPrepaidGap::MissingManagementKey,
                postpaid: None,
                postpaid_gap: ConsoleTeamPostpaidGap::MissingManagementKey,
                usage_series: None,
            },
            // Single SuperGrok section: no dual-login shared-pool note.
            // One SuperGrok live/billing row is one stored login until collect
            // overlays doctor listings. Do not invent a Business row. Console
            // live with no SuperGrok meters is not a stored SuperGrok session.
            shared_unified_supergrok_pool: false,
            flat_poll_unproven_debit: false,
            flat_poll_observed_build: false,
            flat_poll_observed_dollar_credits: false,
            discovered_identities,
            pool_usage: None,
        }
    }

    /// Replace the discovered-identities block (CLI collect / doctor listings).
    pub fn with_discovered_identities(mut self, discovered: DiscoveredIdentities) -> Self {
        self.discovered_identities = discovered;
        self
    }

    /// Attach a SuperGrok pool printout. Does not call xAI.
    pub fn with_pool_usage(mut self, report: xai_grok_shell::auth::PoolUsageReport) -> Self {
        self.pool_usage = Some(report);
        self
    }

    /// Snapshot-only SuperGrok pool printout. Same read as
    /// `limits_leader_report(..., refresh = false)`. No network.
    pub fn with_pool_usage_from_shared_snapshot(self) -> Self {
        let home = match std::env::var("GROK_HOME") {
            Ok(home) if !home.trim().is_empty() => std::path::PathBuf::from(home),
            _ => xai_grok_shell::util::grok_home::grok_home(),
        };
        let report = xai_grok_shell::auth::build_pool_usage_report(&home, jiff::Timestamp::now());
        self.with_pool_usage(report)
    }

    /// Fill discovered identities from principal rows when fingerprints are absent.
    ///
    /// Live `grok limits` overlays [`DiscoveredIdentities::from_dual_auth`]
    /// after this so fingerprints come from stored sessions, not invented.
    pub fn infer_discovered_identities_from_slots(mut self) -> Self {
        if self
            .discovered_identities
            .supergrok_sessions
            .iter()
            .any(|s| s.fingerprint.is_some())
        {
            return self;
        }
        if self.live_identity.is_console()
            && self.extra_principals.is_empty()
            && self.live_principal_label.is_none()
            && !self.primary.label.contains('(')
        {
            return self;
        }
        self.discovered_identities = DiscoveredIdentities::from_snapshot_slots(
            &self.primary,
            &self.extra_principals,
            self.live_principal_label.as_deref(),
        );
        self
    }

    /// Mark optional flat-poll honesty (included debit unproven under load).
    ///
    /// Only set when product has poll evidence. Default false (no invented
    /// inference counters). Does **not** invent Build / SuperGrok dollar credits
    /// observed flags; use [`Self::with_flat_poll_observed_meters`] when history
    /// saw those fields.
    pub fn with_flat_poll_unproven_debit(mut self, flat: bool) -> Self {
        self.flat_poll_unproven_debit = flat;
        if !flat {
            self.flat_poll_observed_build = false;
            self.flat_poll_observed_dollar_credits = false;
        }
        self
    }

    /// Which optional meters were observed flat in the poll window (Issue 1).
    ///
    /// Only names Build / SuperGrok dollar credits in honesty copy when the matching
    /// flag is true. Safe default for both is false.
    pub fn with_flat_poll_observed_meters(mut self, build: bool, dollar_credits: bool) -> Self {
        self.flat_poll_observed_build = build;
        self.flat_poll_observed_dollar_credits = dollar_credits;
        self
    }

    /// Attach console team prepaid cents (Management API / process cache).
    ///
    /// `None` keeps the current [`ConsoleMeter::prepaid_gap`] (default
    /// not-configured). Does not touch SuperGrok meters.
    pub fn with_console_balance_cents(mut self, cents: Option<i64>) -> Self {
        self.console.balance_cents = cents;
        self
    }

    /// Attach Billing Credits remaining from GetAmountToPay. Not team prepaid.
    pub fn with_billing_credits(mut self, card: BillingCreditsCard, cents: Option<i64>) -> Self {
        self.console.billing_credits_card = card;
        self.console.billing_credits_cents = cents.filter(|_| card == BillingCreditsCard::Fetched);
        self
    }

    /// Set honest gap copy when cents are unknown (not-configured / loading /
    /// unavailable). Ignored for display when [`ConsoleMeter::balance_cents`]
    /// is `Some`.
    pub fn with_console_prepaid_gap(mut self, gap: ConsoleTeamPrepaidGap) -> Self {
        self.console.prepaid_gap = gap;
        self
    }

    /// Whether an inference console / Business API key is available (store or
    /// env). Live sampling still uses [`ConsoleMeter::is_live`].
    pub fn with_console_key_available(mut self, available: bool) -> Self {
        self.console.key_available = available || self.console.is_live;
        self
    }

    /// Attach console team postpaid invoice preview (Management API M3).
    ///
    /// `None` keeps the current [`ConsoleMeter::postpaid_gap`]. Does not touch
    /// prepaid remaining or SuperGrok meters.
    pub fn with_console_postpaid(mut self, postpaid: Option<ConsoleTeamPostpaidMeter>) -> Self {
        self.console.postpaid = postpaid;
        self
    }

    /// Set honest postpaid gap when preview is unknown.
    pub fn with_console_postpaid_gap(mut self, gap: ConsoleTeamPostpaidGap) -> Self {
        self.console.postpaid_gap = gap;
        self
    }

    /// Attach Management usage spend series (POST analytics window summary).
    ///
    /// Does not touch prepaid remaining, postpaid period totals, or SuperGrok.
    pub fn with_console_usage_series(
        mut self,
        series: Option<ConsoleTeamUsageSeriesSummary>,
    ) -> Self {
        self.console.usage_series = series;
        self
    }

    /// Build dual (or multi) SuperGrok principal rows from hermetic inputs.
    ///
    /// First input is primary; the rest become [`Self::extra_principals`].
    /// Empty inputs fall back to a single empty SuperGrok section.
    /// `live_principal_role` is `"personal"` / `"business"` when known and
    /// live sampling is SuperGrok (shown on the Live sampling line).
    pub fn from_principals(
        principals: &[PrincipalLimitsInput],
        live_identity: SamplingIdentityKind,
        live_principal_role: Option<&str>,
    ) -> Self {
        if principals.is_empty() {
            return Self::from_billing(None, None, live_identity);
        }
        let mut slots: Vec<PrincipalLimitsSlot> = principals
            .iter()
            .map(|p| {
                let (included, dollar_credits, dollar_credits_observed, included_source) = match p
                    .balance
                    .as_ref()
                {
                    Some(bal) if p.included_billing_only => {
                        // Sibling process-cache path: included from remember.
                        // SuperGrok dollar credits only when prepaidBalance was
                        // observed on this principal's credits poll (not invented).
                        let dollar_credits = dollar_credits_from_balance(bal, p.autotopup.as_ref());
                        let dollar_credits_observed = bal.prepaid_balance_cents.is_some();
                        let included = included_from_balance(bal);
                        let included_source = if included.is_some() {
                            IncludedSource::ProcessCache
                        } else {
                            IncludedSource::Unknown
                        };
                        (
                            included,
                            dollar_credits,
                            dollar_credits_observed,
                            included_source,
                        )
                    }
                    Some(bal) => {
                        let included = included_from_balance(bal);
                        let included_source = if included.is_some() {
                            IncludedSource::LivePoll
                        } else {
                            IncludedSource::Unknown
                        };
                        (
                            included,
                            dollar_credits_from_balance(bal, p.autotopup.as_ref()),
                            true,
                            included_source,
                        )
                    }
                    // included_billing_only with no % yet still means SuperGrok
                    // dollar credits unobserved.
                    None if p.included_billing_only => (None, None, false, IncludedSource::Unknown),
                    None => (None, None, true, IncludedSource::Unknown),
                };
                let poll_succeeded = p.poll_succeeded.unwrap_or_else(|| {
                    // Legacy callers: balance present and not process-cache-only
                    // implies live poll; included_billing_only without explicit
                    // flag stays false (cache path).
                    p.balance.is_some() && !p.included_billing_only
                });
                PrincipalLimitsSlot {
                    label: p.label.clone(),
                    included,
                    dollar_credits,
                    dollar_credits_observed,
                    grok_build_usage_pct: p.balance.as_ref().and_then(|b| b.grok_build_usage_pct),
                    poll_succeeded,
                    included_source,
                    poll_error_class: p.poll_error_class,
                }
            })
            .collect();
        let primary = slots.remove(0);
        let live_principal_label = if live_identity.is_console() {
            None
        } else {
            live_principal_role
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| principals.first().and_then(|p| p.role_label.clone()))
        };
        Self {
            live_identity,
            live_principal_label,
            primary,
            extra_principals: slots,
            console: ConsoleMeter {
                is_live: live_identity.is_console(),
                key_available: live_identity.is_console(),
                balance_cents: None,
                billing_credits_card: BillingCreditsCard::NotFetched,
                billing_credits_cents: None,
                prepaid_gap: ConsoleTeamPrepaidGap::MissingManagementKey,
                postpaid: None,
                postpaid_gap: ConsoleTeamPostpaidGap::MissingManagementKey,
                usage_series: None,
            },
            // Matching independent polls (same floored included SuperGrok
            // period used percent and the same reset) are a client printout,
            // not proof the identities share one SuperGrok weekly pool.
            // Personal SuperGrok and SuperGrok (business) can show the same
            // nextReset after signup at different times. Do not copy SuperGrok
            // dollar credits onto an unobserved sibling. Operator Usage pages
            // they can see still win.
            shared_unified_supergrok_pool: false,
            flat_poll_unproven_debit: false,
            flat_poll_observed_build: false,
            flat_poll_observed_dollar_credits: false,
            discovered_identities: DiscoveredIdentities::from_principal_inputs(principals),
            pool_usage: None,
        }
    }

    /// Live sampling line text (includes principal role when known).
    pub fn live_sampling_line(&self) -> String {
        match (self.live_identity, self.live_principal_label.as_deref()) {
            (SamplingIdentityKind::SuperGrokSession, Some(role)) => {
                format!("Live sampling: SuperGrok session ({role})")
            }
            (SamplingIdentityKind::SuperGrokSession, None) => {
                "Live sampling: SuperGrok session".into()
            }
            (SamplingIdentityKind::ConsoleKey, _) => "Live sampling: console key".into(),
        }
    }
}

/// Combined remaining included SuperGrok period limits from `/limits` rows.
///
/// Distinct pools sum. Unified pool (`shared_unified_supergrok_pool`) counts
/// once. Slots without an included reading do not invent a percent.
pub fn combined_included_from_limits_snapshot(
    snap: &LimitsSnapshot,
) -> xai_grok_shell::auth::CombinedIncludedRemaining {
    use xai_grok_shell::auth::{IncludedPoolReading, combined_included_remaining};

    let unified = snap.shared_unified_supergrok_pool;
    let mut readings = Vec::new();
    let mut push_slot = |id: String, slot: &PrincipalLimitsSlot| {
        if let Some(inc) = &slot.included {
            readings.push(IncludedPoolReading {
                identity_id: id,
                usage_pct: Some(inc.used_pct),
                reset_at: inc.next_reset_at,
                is_unified_billing_user: if unified { Some(true) } else { None },
            });
        }
    };
    push_slot("primary".into(), &snap.primary);
    for (i, extra) in snap.extra_principals.iter().enumerate() {
        push_slot(format!("extra-{i}"), extra);
    }
    combined_included_remaining(&readings)
}

/// Included used percent for compact / `activeDriver` chrome.
///
/// While any distinct included pool still has remaining, this stays on
/// included SuperGrok period limits (combined used percent), even if the
/// active JWT is at 100%.
pub fn chrome_included_from_limits_snapshot(snap: &LimitsSnapshot) -> (bool, f64) {
    let combined = combined_included_from_limits_snapshot(snap);
    let active_known = snap.primary.included.is_some();
    let active_pct = snap
        .primary
        .included
        .as_ref()
        .map(|i| i.used_pct)
        .unwrap_or(0.0);
    xai_grok_shell::auth::chrome_included_usage_from_combined(active_known, active_pct, &combined)
}

/// **Active:** line for human `/limits` (same Design A driver as status chrome).
///
/// Names included SuperGrok period limits, SuperGrok dollar credits after-burner,
/// or console key.
/// This is client spend-order **intent chrome**, not settlement proof. Does not
/// name team Grok Build settlement or console team prepaid as the active driver
/// (those stay distinct meters below; honesty notes explain the split).
pub fn active_driver_line_for_snapshot(snap: &LimitsSnapshot) -> String {
    active_driver_line_for_snapshot_with_meter_source(snap, None)
}

/// **Active:** line that can emphasize a `/limits meter` pin.
///
/// Combined is only when remaining is across distinct SuperGrok identities.
/// grok-oss limits JSON is a client printout, not xAI billing truth.
pub fn active_driver_line_for_snapshot_with_meter_source(
    snap: &LimitsSnapshot,
    source: Option<xai_grok_shell::auth::limits_pins::MeterSource>,
) -> String {
    use super::credit_bar::active_spend_driver;
    use xai_grok_shell::auth::limits_pins::MeterSource;

    let dollar_credits_cents = snap
        .primary
        .dollar_credits
        .as_ref()
        .map(|d| d.balance_cents);
    let (included_known, included_pct) = chrome_included_from_limits_snapshot(snap);
    let driver = active_spend_driver(
        snap.live_identity,
        included_known,
        included_pct,
        dollar_credits_cents,
    );
    let label = match source {
        Some(MeterSource::Combined) => {
            if combined_included_from_limits_snapshot(snap).distinct_pool_count > 1 {
                MeterSource::Combined.as_human()
            } else {
                driver.as_human()
            }
        }
        Some(MeterSource::Included) => driver.as_human(),
        Some(src) => src.as_human(),
        None => driver.as_human(),
    };
    format!("Active: {label}")
}

/// Copy included usage only when the poll set `included_usage_known` and the
/// percent is finite. An unread placeholder stays absent. A real zero stays.
fn included_from_balance(bal: &CreditBalance) -> Option<IncludedAllowanceMeter> {
    if !bal.included_usage_known || !bal.usage_pct.is_finite() {
        return None;
    }
    let period_label = match bal.period_type.as_deref() {
        Some(t) if t.contains("WEEKLY") => "Weekly",
        Some(t) if t.contains("MONTHLY") => "Monthly",
        _ => "Included",
    };
    Some(IncludedAllowanceMeter {
        period_label,
        used_pct: bal.usage_pct,
        next_reset_display: bal.period_end_display.clone(),
        next_reset_at: bal.period_end_at,
    })
}

/// Live countdown to next reset: `Xd Yh Zm Ws` (or `0d 0h 0m 0s` when past).
///
/// Pure; tests inject `now`. Days can be zero. Always includes all four units
/// so the modal can tick in place without layout jump.
pub fn format_reset_countdown(now: jiff::Timestamp, reset_at: jiff::Timestamp) -> String {
    let remaining = reset_at - now;
    let total_secs = remaining.as_secs().max(0) as u64;
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    format!("{days}d {hours}h {mins}m {secs}s")
}

/// True when the live countdown has reached zero (reset time is now or past).
pub fn countdown_is_zero(now: jiff::Timestamp, reset_at: jiff::Timestamp) -> bool {
    (reset_at - now).as_secs() <= 0
}

/// Earliest absolute next-reset across all SuperGrok principal rows, if any.
pub fn earliest_reset_at(snap: &LimitsSnapshot) -> Option<jiff::Timestamp> {
    let mut times: Vec<jiff::Timestamp> = Vec::new();
    if let Some(t) = snap.primary.included.as_ref().and_then(|i| i.next_reset_at) {
        times.push(t);
    }
    for extra in &snap.extra_principals {
        if let Some(t) = extra.included.as_ref().and_then(|i| i.next_reset_at) {
            times.push(t);
        }
    }
    times.into_iter().min()
}

/// Meter fill color role by **used** % (success < 80, warn 80–99, danger 100+).
///
/// Returns a plain role name for theme mapping (not a color invent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowanceMeterTone {
    Success,
    Warning,
    Danger,
}

impl AllowanceMeterTone {
    pub fn from_used_pct(used_pct: f64) -> Self {
        if used_pct >= 100.0 {
            Self::Danger
        } else if used_pct >= 80.0 {
            Self::Warning
        } else {
            Self::Success
        }
    }
}

fn dollar_credits_from_balance(
    bal: &CreditBalance,
    autotopup: Option<&AutoTopupInfo>,
) -> Option<DollarCreditsMeter> {
    let balance_cents = bal.prepaid_balance_cents.map(i64::abs).filter(|c| *c > 0)?;
    let auto_topup = autotopup.map(|at| {
        if at.enabled {
            AutoTopupLine::Enabled {
                topup_cents: at.topup_amount_cents.map(i64::abs),
                max_monthly_cents: at.max_amount_cents.map(i64::abs),
            }
        } else {
            AutoTopupLine::Disabled
        }
    });
    Some(DollarCreditsMeter {
        balance_cents,
        auto_topup,
    })
}

/// Human label for postpaid preview `defaultCredits`.
/// Not Credits remaining. Not the prepaid wallet.
const TEAM_DEFAULT_CREDITS_HUMAN_LABEL: &str = "Team default credits (postpaid preview \
defaultCredits; not Credits remaining; not the prepaid wallet)";

/// Human label for default credits issued on this invoice preview.
const DEFAULT_CREDITS_ISSUED_HUMAN_LABEL: &str = "Default credits issued on this invoice preview";

/// Shown when `coreInvoice.defaultCreditsIssued` was not in the preview.
const DEFAULT_CREDITS_ISSUED_ABSENT: &str = "the issued amount was not in the preview.";

/// Format cents as `$N` or `$N.NN` (absolute value).
fn fmt_dollars(cents: i64) -> String {
    let dollars = cents.abs() as f64 / 100.0;
    if dollars.fract() == 0.0 {
        format!("${dollars:.0}")
    } else {
        format!("${dollars:.2}")
    }
}

/// Combined **Discovered identities** block (roles + fingerprints, no secrets).
fn format_discovered_identities(lines: &mut Vec<String>, discovered: &DiscoveredIdentities) {
    if discovered.supergrok_sessions.is_empty()
        && !discovered.only_one_supergrok_session
        && discovered.honesty.is_none()
        && discovered.console_key_fingerprints.is_empty()
    {
        return;
    }
    lines.push(String::new());
    lines.push("Discovered identities:".to_string());
    for session in &discovered.supergrok_sessions {
        let mut bits = vec![format!("SuperGrok ({})", session.role)];
        if let Some(mode) = session
            .mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            bits.push(mode.to_string());
        }
        if let Some(email) = session
            .email
            .as_deref()
            .map(str::trim)
            .filter(|email| !email.is_empty())
        {
            bits.push(email.to_string());
        }
        if let Some(fp) = session
            .fingerprint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            bits.push(format!("fingerprint {fp}"));
        }
        lines.push(format!("- {}", bits.join(" · ")));
    }
    if let Some(email) = discovered
        .next_request_oauth_email
        .as_deref()
        .map(str::trim)
        .filter(|email| !email.is_empty())
    {
        lines.push(xai_grok_shell::auth::limits_pins::next_request_oauth_account_line(email));
    }
    for fp in &discovered.console_key_fingerprints {
        lines.push(format!("- console API key fingerprint {fp}"));
    }
    if let Some(note) = &discovered.honesty {
        lines.push(note.clone());
    }
}

/// Multi-line `/limits` body. Pure; hermetic fixtures only.
///
/// No body title: modal chrome already shows **Limits** (double title was a
/// dogfood pain). First line is live sampling; second is **Active:** driver
/// (included SuperGrok period limits | SuperGrok dollar credits | console key).
pub fn format_limits_detail(snap: &LimitsSnapshot) -> String {
    format_limits_detail_with_meter_source(snap, None)
}

/// Human `/limits` body with a named meter-source pin on the **Active:** line.
pub fn format_limits_detail_with_meter_source(
    snap: &LimitsSnapshot,
    meter_source: Option<xai_grok_shell::auth::limits_pins::MeterSource>,
) -> String {
    let mut lines: Vec<String> = Vec::new();

    lines.push(snap.live_sampling_line());
    lines.push(active_driver_line_for_snapshot_with_meter_source(
        snap,
        meter_source,
    ));
    // Fail-open printout vs Usage before percents. Combined remaining is not
    // grok.com Usage. Agents reading this tool must not treat chrome as truth.
    lines.push(super::limits_honesty::NOTE_LIMITS_PRINTOUT_NOT_USAGE.to_string());
    if snap.shared_unified_supergrok_pool {
        // Only if a caller constructed a snapshot with this flag. Matching
        // independent polls from from_principals never set it. Do not claim
        // a shared weekly pool as xAI billing truth.
        lines.push(
            "Note: grok-oss limits JSON is a client printout, not xAI billing \
truth. Matching included percent and reset on two SuperGrok logins is not \
proof they share one weekly window. Operator Usage pages they can see still win. \
Not console team prepaid."
                .to_string(),
        );
    }
    // Dual poll honesty: name which principal failed and which rows are
    // shared-pool fill (not live_poll). Keep near the top so operators see
    // trust caveats on the meters they are about to read. Not debug-only.
    for note in dual_poll_honesty_notes(snap) {
        lines.push(note);
    }
    format_discovered_identities(&mut lines, &snap.discovered_identities);
    lines.push(String::new());

    let console_live = snap.live_identity.is_console();
    format_principal(&mut lines, &snap.primary, console_live);

    for extra in &snap.extra_principals {
        lines.push(String::new());
        format_principal(&mut lines, extra, console_live);
    }

    lines.push(String::new());
    format_console(&mut lines, &snap.console);

    // Longer honesty notes after meters (not before). Always-on license-page
    // and poll-reading notes wrap to many TUI rows; putting them first buried
    // SuperGrok included % + remaining bar under the fold on typical heights.
    // CLI `grok limits` keeps the same order: meters first, caveats second.
    for note in honesty_notes_for_snapshot(snap) {
        if lines.iter().any(|l| l == &note) {
            continue;
        }
        lines.push(String::new());
        lines.push(note.to_string());
    }

    // Double-entry spend summary (local vs Management); full view is /spend.
    lines.push(String::new());
    lines.push(format_limits_double_entry_section(snap));

    lines.join("\n")
}

/// Compact double-entry block for `/limits` (local book + remote honesty).
fn format_limits_double_entry_section(snap: &LimitsSnapshot) -> String {
    let cfg = xai_grok_shell::token_economy::token_economy_from_disk();
    let mut remote = xai_grok_shell::token_economy::RemoteBookSummary::default();
    let has_mgmt = xai_grok_shell::auth::resolve_management_api_key_default().is_some();
    if !has_mgmt || !cfg.reconcile_management_usage {
        remote.remote_unavailable = true;
        if !has_mgmt {
            remote.remote_setup_note =
                Some("No management key on file for console team remote book.".into());
        }
    } else {
        // Snapshot meters (prepaid / postpaid) + latest series sample in grok_oss.db.
        if let Some(cents) = snap.console.balance_cents {
            remote.prepaid_remaining_cents = Some(cents);
        }
        if let Some(pp) = &snap.console.postpaid {
            remote.postpaid_api_class_cents = Some(pp.api_class_cents);
            remote.postpaid_oauth_class_cents = Some(pp.oauth_class_cents);
        }
        if let Some(store) = xai_grok_shell::grok_oss::try_open_from_token_economy_config(&cfg)
            && let Ok(Some(sample)) = xai_grok_shell::token_economy::latest_remote_sample(
                &store,
                "management_usage_series",
            )
        {
            remote.api_class_usd = sample.payload.get("api_class_usd").and_then(|v| v.as_f64());
            remote.oauth_class_usd = sample
                .payload
                .get("oauth_class_usd")
                .and_then(|v| v.as_f64());
            if let (Some(s), Some(e)) = (sample.window_start, sample.window_end) {
                remote.window_label = Some(format!("{s} → {e}"));
            }
        }
    }

    let mut supergrok = xai_grok_shell::token_economy::SuperGrokPeriodContext::default();
    if let Some(inc) = &snap.primary.included {
        supergrok.usage_pct = Some(inc.used_pct);
        supergrok.period_label = Some(inc.period_label.to_lowercase());
        supergrok.pacing_sentence = format_principal_pacing(inc, snap.live_identity.is_console());
    }

    let report = xai_grok_shell::token_economy::build_double_entry_report(&cfg, remote, supergrok);
    xai_grok_shell::token_economy::format_limits_spend_section(&report)
}

/// Honesty notes for a snapshot (limits modal / human `grok limits` body).
pub fn honesty_notes_for_snapshot(snap: &LimitsSnapshot) -> Vec<String> {
    use super::limits_honesty::{LimitsHonestyInput, honesty_notes_for_limits};

    let has_included = snap.primary.included.is_some()
        || snap.extra_principals.iter().any(|p| p.included.is_some());
    let oauth_postpaid_dominates = snap
        .console
        .postpaid
        .as_ref()
        .is_some_and(|p| p.oauth_class_dominates());
    let has_team_default_credits = snap
        .console
        .postpaid
        .as_ref()
        .and_then(|p| p.default_credits_cents)
        .is_some();
    // Pure guard from snapshot + config (no re-scan of poll history rings).
    let turns_blocked = turns_blocked_free_period_debit_unproven_for_snapshot(snap);
    let mut notes = honesty_notes_for_limits(LimitsHonestyInput {
        live: snap.live_identity,
        has_included_reading: has_included,
        flat_poll_unproven_debit: snap.flat_poll_unproven_debit,
        flat_poll_observed_build: snap.flat_poll_observed_build,
        flat_poll_observed_dollar_credits: snap.flat_poll_observed_dollar_credits,
        oauth_postpaid_dominates,
        has_console_team_prepaid_reading: snap.console.balance_cents.is_some(),
        has_team_default_credits_reading: has_team_default_credits,
        turns_blocked_free_period_debit_unproven: turns_blocked,
        billing_credits_card: snap.console.billing_credits_card,
    });
    let dashboard = super::limits_honesty::NOTE_DASHBOARD_THIRTY_DAY_CREDITS_NOT_PARSED.to_string();
    if !notes.iter().any(|n| n == &dashboard) {
        notes.push(dashboard);
    }
    if snap.console.postpaid.is_some()
        && snap
            .console
            .postpaid
            .as_ref()
            .and_then(|p| p.default_credits_issued_cents)
            .is_none()
    {
        let absent = super::limits_honesty::NOTE_DEFAULT_CREDITS_ISSUED_NOT_IN_PREVIEW.to_string();
        if !notes.iter().any(|n| n == &absent) {
            notes.push(absent);
        }
    }
    notes
}

/// Whether sampler turns would be blocked under unproven free SuperGrok period
/// debit, derived from this snapshot + config (not a second history load).
fn turns_blocked_free_period_debit_unproven_for_snapshot(snap: &LimitsSnapshot) -> bool {
    use xai_grok_shell::auth::{
        allow_spend_when_free_period_debit_unproven_from_config,
        free_period_headroom_from_usage_readings,
        should_block_spend_when_free_period_debit_unproven,
    };
    // Console live = intentional console spend; never claim free-period block.
    let preferred_console = snap.live_identity.is_console();
    let allow = allow_spend_when_free_period_debit_unproven_from_config();
    let mut readings: Vec<Option<f64>> = Vec::new();
    if let Some(pct) = snap.primary.included.as_ref().map(|i| i.used_pct) {
        readings.push(Some(pct));
    }
    for slot in &snap.extra_principals {
        if let Some(pct) = slot.included.as_ref().map(|i| i.used_pct) {
            readings.push(Some(pct));
        }
    }
    let head = free_period_headroom_from_usage_readings(&readings);
    should_block_spend_when_free_period_debit_unproven(
        allow,
        preferred_console,
        head.usage_known,
        head.has_headroom,
        snap.flat_poll_unproven_debit,
    )
}

/// Dual SuperGrok poll-fail + shared-pool fill notes (human `/limits` body
/// and `limits --json` notes).
///
/// Role primary. Not debug-only. Fail note only when a poll error class is
/// known; fill note when included % is shared-pool fill.
pub fn dual_poll_honesty_notes_for_snapshot(snap: &LimitsSnapshot) -> Vec<String> {
    dual_poll_honesty_notes(snap)
}

fn dual_poll_honesty_notes(snap: &LimitsSnapshot) -> Vec<String> {
    use super::limits_honesty::{
        note_dual_principal_billing_failed, note_shared_pool_fill_not_live_poll,
    };

    let mut notes = Vec::new();
    let mut seen_fail = std::collections::BTreeSet::new();
    let mut seen_fill = std::collections::BTreeSet::new();
    for slot in std::iter::once(&snap.primary).chain(snap.extra_principals.iter()) {
        let role = role_from_principal_label(&slot.label);
        if !slot.poll_succeeded
            && slot.poll_error_class.is_some()
            && seen_fail.insert(role.to_owned())
        {
            notes.push(note_dual_principal_billing_failed(role));
        }
        if slot.included_source == IncludedSource::SharedPoolFill
            && seen_fill.insert(role.to_owned())
        {
            notes.push(note_shared_pool_fill_not_live_poll(role));
        }
    }
    notes
}

fn role_from_principal_label(label: &str) -> &str {
    label
        .strip_prefix("SuperGrok (")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(label)
}

/// Free SuperGrok period linear-burn sentence for a principal included meter.
///
/// Uses next reset as period end and period_label for weekly/monthly start
/// derivation. Omit when bounds or config say so. Never dollars.
fn format_principal_pacing(inc: &IncludedAllowanceMeter, console_live: bool) -> Option<String> {
    let cfg = xai_grok_shell::token_economy::token_economy_from_disk();
    if !cfg.show_period_pacing {
        return None;
    }
    let end = inc.next_reset_at?;
    let period_type = match inc.period_label {
        "Weekly" => Some("USAGE_PERIOD_TYPE_WEEKLY"),
        "Monthly" => Some("USAGE_PERIOD_TYPE_MONTHLY"),
        _ => None,
    };
    let start = xai_grok_shell::token_economy::resolve_period_start(None, Some(end), period_type)?;
    let p = xai_grok_shell::token_economy::compute_period_pacing(
        inc.used_pct,
        start,
        end,
        jiff::Timestamp::now(),
    )?;
    Some(if console_live {
        p.full_sentence_console_live()
    } else {
        p.full_sentence()
    })
}

fn format_principal(lines: &mut Vec<String>, p: &PrincipalLimitsSlot, console_live: bool) {
    lines.push(format!("{}:", p.label));
    match &p.included {
        Some(inc) => {
            let used = inc.used_pct_floored();
            let rem = inc.remaining_pct_floored();
            // period_label "Included" means unknown cycle — do not emit
            // "Included included allowance". Prefer "Included weekly/monthly
            // allowance" when the billing period type is known.
            let allowance_line = match inc.period_label {
                "Included" => format!("  Included allowance: {used}% used · {rem}% remaining"),
                other => format!(
                    "  Included {} allowance: {used}% used · {rem}% remaining",
                    other.to_lowercase()
                ),
            };
            lines.push(allowance_line);
            match &inc.next_reset_display {
                Some(reset) => lines.push(format!("  Next reset: {reset}")),
                None => lines.push("  Next reset: not known yet".to_string()),
            }
            // Free SuperGrok period linear-burn pacing (omit when bounds missing).
            if let Some(pacing) = format_principal_pacing(inc, console_live) {
                lines.push(format!("  {pacing}"));
            }
        }
        None => {
            lines.push("  Included allowance: no data yet".to_string());
            lines.push("  Next reset: not known yet".to_string());
        }
    }

    // Branch 2b: always surface Grok Build productUsage % when wire has it.
    // Distinct from top-level included allowance %; never invent when None.
    // Shared phrase with `/usage` (Issue 5).
    if let Some(build_pct) = p.grok_build_usage_pct {
        lines.push(format!(
            "  {}",
            super::limits_honesty::format_grok_build_product_usage_line(build_pct)
        ));
    }

    match &p.dollar_credits {
        Some(d) => {
            lines.push(format!(
                "  SuperGrok dollar credits: {}",
                fmt_dollars(d.balance_cents)
            ));
            match &d.auto_topup {
                None => lines.push("  Auto topup: unknown".to_string()),
                Some(AutoTopupLine::Disabled) => lines.push("  Auto topup: disabled".to_string()),
                Some(AutoTopupLine::Enabled {
                    topup_cents,
                    max_monthly_cents,
                }) => {
                    match topup_cents {
                        Some(c) => lines.push(format!("  Auto topup: {}", fmt_dollars(*c))),
                        None => lines.push("  Auto topup: enabled".to_string()),
                    }
                    if let Some(max) = max_monthly_cents {
                        lines.push(format!("  Max monthly topup: {}", fmt_dollars(*max)));
                    }
                }
            }
        }
        None if p.dollar_credits_observed => {
            lines.push("  SuperGrok dollar credits: none on file".to_string());
        }
        None => {
            // Included-only sibling poll (or other unobserved path): do not
            // claim SuperGrok dollar credits are known empty.
            lines.push("  SuperGrok dollar credits: no data yet".to_string());
        }
    }
}

fn format_console(lines: &mut Vec<String>, c: &ConsoleMeter) {
    lines.push("Console API:".to_string());
    lines.push(format!("  {}", c.key_status_line()));
    // P1 prominence: team postpaid OAuth / Grok Build class near top of Console
    // when known and positive (dogfood settlement proof; distinct from prepaid).
    if let Some(p) = &c.postpaid
        && p.oauth_class_cents > 0
    {
        lines.push(format!(
            "  Team postpaid OAuth / Grok Build class: {}",
            fmt_dollars(p.oauth_class_cents)
        ));
    }
    // First-class Management prepaid remaining (`total.val`). Never SuperGrok
    // dollar credits. Never fill the console.x.ai Billing Credits card from
    // this ledger. Shown under SuperGrok live too when Management knows the
    // meter (not only when console key is live).
    match c.balance_cents {
        Some(cents) => lines.push(format!("  Team prepaid remaining: {}", fmt_dollars(cents))),
        None => {
            // Inference key on file and no balance yet: not available.
            // Other gaps stay distinct. No inference key still names the gap.
            let gap = if (c.key_available || c.is_live)
                && c.prepaid_gap == ConsoleTeamPrepaidGap::MissingManagementKey
            {
                "not available"
            } else {
                c.prepaid_gap.as_display_str()
            };
            lines.push(format!("  Team prepaid remaining: {gap}"));
        }
    }
    lines.push(format!(
        "  Billing Credits card: {}",
        match (c.billing_credits_card, c.billing_credits_cents) {
            (BillingCreditsCard::Fetched, Some(cents)) => {
                fmt_dollars(cents)
            }
            (BillingCreditsCard::Fetched, None) => "fetched".to_string(),
            (BillingCreditsCard::Error, _) => "fetch failed".to_string(),
            (BillingCreditsCard::NotFetched, _) => {
                "not fetched".to_string()
            }
        }
    ));
    // Postpaid period + API class (OAuth / Grok Build already above when > 0).
    match &c.postpaid {
        Some(p) => {
            lines.push(format!(
                "  Team postpaid (period): {}",
                fmt_dollars(p.period_total_cents)
            ));
            // Zero OAuth class still listed here so operators see the split.
            if p.oauth_class_cents <= 0 {
                lines.push(format!(
                    "  Team postpaid OAuth / Grok Build class: {}",
                    fmt_dollars(p.oauth_class_cents)
                ));
            }
            lines.push(format!(
                "  Team postpaid API class: {}",
                fmt_dollars(p.api_class_cents)
            ));
            // Postpaid preview defaultCredits. Not Credits remaining.
            // Not the prepaid wallet.
            if let Some(dc) = p.default_credits_cents {
                lines.push(format!(
                    "  {TEAM_DEFAULT_CREDITS_HUMAN_LABEL}: {}",
                    fmt_dollars(dc)
                ));
            }
            match p.default_credits_issued_cents {
                Some(issued) => lines.push(format!(
                    "  {DEFAULT_CREDITS_ISSUED_HUMAN_LABEL}: {}",
                    fmt_dollars(issued)
                )),
                None => lines.push(format!(
                    "  {DEFAULT_CREDITS_ISSUED_HUMAN_LABEL}: {DEFAULT_CREDITS_ISSUED_ABSENT}"
                )),
            }
        }
        None => {
            lines.push(format!(
                "  Team postpaid: {}",
                c.postpaid_gap.as_display_str()
            ));
        }
    }
    // Optional Management usage series (POST analytics; spend over a day window).
    if let Some(series) = &c.usage_series {
        lines.push(format!(
            "  Team usage series ({} .. {}, {}):",
            series.start_time, series.end_time, series.timezone
        ));
        lines.push(format!(
            "    OAuth / Grok Build class: {}",
            fmt_usd_float(series.oauth_class_usd)
        ));
        lines.push(format!(
            "    API-key class: {}",
            fmt_usd_float(series.api_class_usd)
        ));
        if series.other_class_usd.abs() > f64::EPSILON {
            lines.push(format!(
                "    Other class: {}",
                fmt_usd_float(series.other_class_usd)
            ));
        }
        for row in series.top_rows.iter().take(3) {
            lines.push(format!(
                "    · {}: {}",
                truncate_series_label(&row.label, 48),
                fmt_usd_float(row.total_usd)
            ));
        }
        if series.limit_reached {
            lines.push(
                "    (Management reported limitReached: only a subset of groups returned)"
                    .to_string(),
            );
        }
    }
}

/// Format a USD float for series lines (`$N` or `$N.NN`).
fn fmt_usd_float(usd: f64) -> String {
    let a = usd.abs();
    if (a - a.round()).abs() < 1e-9 {
        format!("${:.0}", usd)
    } else {
        format!("${usd:.2}")
    }
}

fn truncate_series_label(label: &str, max: usize) -> String {
    let t = label.trim();
    if t.chars().count() <= max {
        t.to_owned()
    } else {
        // ASCII three-dot ellipsis (product prose: no unicode ellipsis).
        let keep = max.saturating_sub(3);
        let mut s: String = t.chars().take(keep).collect();
        s.push_str("...");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::credit_bar::CreditBalance;

    fn bal(pct: f64) -> CreditBalance {
        CreditBalance {
            usage_pct: pct,
            effective_usage_pct: pct,
            period_end_display: None,
            period_end_at: None,
            pay_as_you_go: false,
            on_demand_cap_cents: None,
            on_demand_used_cents: None,
            prepaid_balance_cents: None,
            period_type: None,
            is_unified_billing_user: None,
            grok_build_usage_pct: None,
            included_usage_known: true,
        }
    }

    fn weekly(pct: f64, reset: &str, prepaid: Option<i64>) -> CreditBalance {
        CreditBalance {
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            period_end_display: Some(reset.into()),
            prepaid_balance_cents: prepaid,
            ..bal(pct)
        }
    }

    #[test]
    fn included_floors_used_and_remaining() {
        let inc = IncludedAllowanceMeter {
            period_label: "Weekly",
            used_pct: 99.994,
            next_reset_display: None,
            next_reset_at: None,
        };
        assert_eq!(inc.used_pct_floored(), 99);
        assert_eq!(inc.remaining_pct_floored(), 1);
        let full = IncludedAllowanceMeter {
            period_label: "Weekly",
            used_pct: 100.0,
            next_reset_display: None,
            next_reset_at: None,
        };
        assert_eq!(full.used_pct_floored(), 100);
        assert_eq!(full.remaining_pct_floored(), 0);
    }

    /// Named contract: human `grok-oss limits` / TUI `/limits` leads with
    /// printout vs Usage, fail-open, and named commands before percents.
    /// Combined remaining is not grok.com Usage. Do not invent remaining.
    /// Do not call any pool used up from this printout.
    #[test]
    fn format_limits_detail_leads_with_printout_not_usage_before_percents() {
        use crate::views::limits_honesty::{
            NOTE_LIMITS_PRINTOUT_NOT_USAGE, copy_names_limits_tool_fail_open,
        };

        let bal = weekly(27.0, "Aug 22, 12:00", Some(1250));
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        let out = format_limits_detail(&snap);
        let fail_open_at = out
            .find(NOTE_LIMITS_PRINTOUT_NOT_USAGE)
            .expect("fail-open printout note must appear on the limits tool body");
        let pct_at = out
            .find("27% used")
            .or_else(|| out.find("27%"))
            .expect("fixture included percent must appear");
        assert!(
            fail_open_at < pct_at,
            "agents must see printout vs Usage before percents:\n{out}"
        );
        assert!(
            copy_names_limits_tool_fail_open(NOTE_LIMITS_PRINTOUT_NOT_USAGE),
            "banner must keep the fail-open contract"
        );
        assert_eq!(
            out.matches(NOTE_LIMITS_PRINTOUT_NOT_USAGE).count(),
            1,
            "fail-open banner must not duplicate after meters: {out}"
        );
        let lower = out.to_ascii_lowercase();
        assert!(
            !lower.contains("pool is used up") && !lower.contains("included is used up"),
            "must not call any pool used up from chrome: {out}"
        );
        assert!(
            !lower.contains("free supergrok"),
            "must not call SuperGrok free: {out}"
        );
    }

    /// Named contract: `/limits` **Active:** names the `meter_source` pin
    /// instead of a bare unlabeled percent. SuperGrok is paid. grok-oss
    /// limits JSON is a client printout, not xAI billing truth.
    #[test]
    fn format_limits_active_line_names_meter_source() {
        use xai_grok_shell::auth::limits_pins::MeterSource;

        let bal = weekly(24.0, "Jul 30, 12:00", Some(1250));
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        assert_eq!(
            active_driver_line_for_snapshot(&snap),
            "Active: SuperGrok period"
        );
        assert_eq!(
            active_driver_line_for_snapshot_with_meter_source(
                &snap,
                Some(MeterSource::DollarCredits),
            ),
            "Active: SuperGrok dollar credits"
        );
        assert_eq!(
            active_driver_line_for_snapshot_with_meter_source(&snap, Some(MeterSource::Console)),
            "Active: console team prepaid / console API credits"
        );
        assert_eq!(
            active_driver_line_for_snapshot_with_meter_source(&snap, Some(MeterSource::Included)),
            "Active: SuperGrok period"
        );
        let out = format_limits_detail_with_meter_source(&snap, Some(MeterSource::DollarCredits));
        assert!(
            out.contains("Active: SuperGrok dollar credits"),
            "dollar-credits pin must name SuperGrok dollar credits on Active: {out}"
        );
        assert!(
            !out.contains("Active: SuperGrok period"),
            "dollar-credits pin must not keep included SuperGrok period limits as Active: {out}"
        );

        let one_pool =
            active_driver_line_for_snapshot_with_meter_source(&snap, Some(MeterSource::Combined));
        assert_eq!(
            one_pool, "Active: SuperGrok period",
            "combined pin plus a single-principal from_billing snapshot must stay on the honest pool"
        );
        assert!(
            !one_pool.to_ascii_lowercase().contains("combined"),
            "combined pin with one honest pool must not name combined: {one_pool}"
        );
    }

    /// Named contract: `/limits` names the stored email of the session the
    /// next request uses, and still lists the other login. The email is a
    /// label. This does not invent an email from an id.
    #[test]
    fn limits_detail_names_the_oauth_email_the_next_request_uses() {
        let bal = weekly(24.0, "Jul 30, 12:00", Some(1250));
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        let mut discovered = DiscoveredIdentities::from_sessions(
            vec![
                DiscoveredSupergrokSession {
                    role: "personal".into(),
                    fingerprint: None,
                    mode: Some("oidc".into()),
                    email: Some("other@example.com".into()),
                },
                DiscoveredSupergrokSession {
                    role: "business".into(),
                    fingerprint: None,
                    mode: Some("oidc".into()),
                    email: Some("hunter@surmount.systems".into()),
                },
            ],
            Vec::new(),
        );
        discovered.next_request_oauth_email = Some("hunter@surmount.systems".into());
        let snap = snap.with_discovered_identities(discovered);
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Next request OAuth account: hunter@surmount.systems"),
            "the active account label must name the email the next request uses:\n{out}"
        );
        assert!(
            !out.contains("Next request OAuth account: other@example.com"),
            "the other login must not be labeled as the next request:\n{out}"
        );
        assert!(
            out.contains("other@example.com"),
            "the other stored login stays visible:\n{out}"
        );
        assert!(
            out.contains("SuperGrok (business)") && out.contains("hunter@surmount.systems"),
            "the business row keeps its stored email:\n{out}"
        );
    }

    /// Named contract: Combined pin names `combined` on **Active:** only
    /// when remaining is across distinct SuperGrok identities. A single
    /// `from_billing` principal must not print `combined`. SuperGrok is
    /// paid. grok-oss limits JSON is a client printout, not xAI billing
    /// truth. Do not invent remaining. Do not call any pool used up.
    #[test]
    fn combined_pin_does_not_name_combined_for_one_honest_pool() {
        use xai_grok_shell::auth::limits_pins::MeterSource;

        let bal = weekly(24.0, "Jul 30, 12:00", Some(1250));
        let one =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        assert_eq!(
            combined_included_from_limits_snapshot(&one).distinct_pool_count,
            1
        );
        let one_line =
            active_driver_line_for_snapshot_with_meter_source(&one, Some(MeterSource::Combined));
        assert!(
            !one_line.to_ascii_lowercase().contains("combined"),
            "combined pin with one honest pool must not name combined: {one_line}"
        );
        assert_eq!(one_line, "Active: SuperGrok period");

        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(40.0, "Aug 1, 00:00", Some(500))),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(weekly(10.0, "Jul 30, 12:00", None)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let dual = LimitsSnapshot::from_principals(
            &[personal, business],
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
        );
        assert_eq!(
            combined_included_from_limits_snapshot(&dual).distinct_pool_count,
            2,
            "two SuperGrok identities stay two pools"
        );
        let dual_line =
            active_driver_line_for_snapshot_with_meter_source(&dual, Some(MeterSource::Combined));
        assert_eq!(
            dual_line, "Active: combined",
            "combined pin plus two distinct SuperGrok identities must name combined"
        );
        assert!(
            !dual_line.contains("personal") && !dual_line.contains("business"),
            "Active combined must not flatten two identities into one workspace word: {dual_line}"
        );
    }

    #[test]
    fn format_supergrok_session_with_weekly_and_dollar_credits() {
        let bal = weekly(24.0, "Jul 30, 12:00", Some(1250));
        let topup = AutoTopupInfo {
            enabled: true,
            topup_amount_cents: Some(2000),
            max_amount_cents: Some(10000),
        };
        let snap = LimitsSnapshot::from_billing(
            Some(&bal),
            Some(&topup),
            SamplingIdentityKind::SuperGrokSession,
        );
        let out = format_limits_detail(&snap);
        // Chrome owns the "Limits" title — body starts with live sampling.
        assert!(
            out.starts_with("Live sampling:"),
            "no body double-title; live first: {out}"
        );
        assert!(
            !out.starts_with("Limits\n"),
            "body must not repeat chrome title: {out}"
        );
        assert!(
            out.contains("Live sampling: SuperGrok session"),
            "live identity: {out}"
        );
        assert!(
            out.contains("Active: SuperGrok period"),
            "active driver with included-period headroom: {out}"
        );
        assert!(
            out.contains("Included weekly allowance: 24% used · 76% remaining"),
            "included meter: {out}"
        );
        assert!(out.contains("Next reset: Jul 30, 12:00"), "reset: {out}");
        assert!(
            out.contains("SuperGrok dollar credits: $12.50"),
            "SuperGrok dollar credits separate from included SuperGrok period limits: {out}"
        );
        assert!(
            !out.to_ascii_lowercase().contains("extras"),
            "/limits human text must not teach extras as a nickname: {out}"
        );
        assert!(out.contains("Auto topup: $20"), "topup: {out}");
        assert!(out.contains("Max monthly topup: $100"), "max: {out}");
        assert!(out.contains("Console API:"), "console section: {out}");
        assert!(
            out.contains("no key"),
            "no inference console key → no key: {out}"
        );
        assert!(
            !out.contains("Requests:"),
            "must not claim a request path when no console key: {out}"
        );
        assert!(
            !out.contains("Path:"),
            "Path: wording retired (read as key missing): {out}"
        );
        assert!(
            out.contains("Team prepaid remaining: no management key"),
            "honest console missing key: {out}"
        );
        assert!(
            !out.contains("no management key/team id"),
            "mushy combined gap retired: {out}"
        );
        assert!(
            !out.contains("no $ meter yet"),
            "soft placeholder retired: {out}"
        );
        // Meters never mashed into one generic "credits" line.
        assert!(
            !out.to_lowercase().contains("credits left:"),
            "must not use generic credits mash: {out}"
        );
    }

    #[test]
    fn format_console_live_honest_no_dollar_meter() {
        let bal = weekly(100.0, "Jul 30, 12:00", Some(500));
        let snap = LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::ConsoleKey);
        let out = format_limits_detail(&snap);
        assert!(out.contains("Live sampling: console key"), "live: {out}");
        assert!(
            out.contains("Requests: console"),
            "console live key status: {out}"
        );
        assert!(
            !out.contains("saved"),
            "omit saved; presence is implicit: {out}"
        );
        assert!(!out.contains("Path:"), "Path: wording retired: {out}");
        assert!(
            out.contains("Team prepaid remaining: not available"),
            "no fake console $: {out}"
        );
        assert!(
            !out.contains("no management key/team id"),
            "mushy combined gap retired: {out}"
        );
        assert!(
            !out.contains("no $ meter yet"),
            "soft placeholder retired: {out}"
        );
        // SuperGrok meters still shown as separate (not claimed as live burn).
        assert!(
            out.contains("Included weekly allowance: 100% used · 0% remaining"),
            "included still visible: {out}"
        );
        assert!(
            out.contains("SuperGrok dollar credits: $5"),
            "SuperGrok dollar credits still labeled SuperGrok: {out}"
        );
        assert!(out.contains("Auto topup: unknown"), "unknown topup: {out}");
    }

    /// Named contract: Management prepaid fixture on console live → real dollars
    /// under plain **console team prepaid** copy (never SuperGrok dollar credits).
    #[test]
    fn console_live_with_management_fixture_shows_prepaid_balance() {
        let bal = weekly(100.0, "Jul 30, 12:00", Some(996));
        let snap = LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::ConsoleKey)
            .with_console_balance_cents(Some(12_500));
        let out = format_limits_detail(&snap);
        assert!(out.contains("Live sampling: console key"), "live: {out}");
        assert!(
            out.contains("Requests: console"),
            "console live key status: {out}"
        );
        assert!(
            !out.contains("saved"),
            "omit saved; presence is implicit: {out}"
        );
        assert!(
            out.contains("Team prepaid remaining: $125"),
            "real management prepaid dollars (short Balance): {out}"
        );
        assert!(
            !out.contains("no $ meter yet")
                && !out.contains("no management key/team id")
                && !out.contains("no management key")
                && !out.contains("no management team id"),
            "must not claim absence when cents present: {out}"
        );
        // SuperGrok dollar credits stay SuperGrok-labeled, not sold as console $.
        assert!(
            out.contains("SuperGrok dollar credits: $9.96"),
            "SuperGrok dollar credits still labeled SuperGrok: {out}"
        );
        assert!(
            !out.contains("SuperGrok dollar credits: $125"),
            "must not mash console prepaid into SuperGrok dollar credits: {out}"
        );
        assert!(!out.to_lowercase().contains("credits left:"), "{out}");
    }

    #[test]
    fn format_no_billing_data() {
        let snap = LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::SuperGrokSession);
        let out = format_limits_detail(&snap);
        assert!(out.contains("Included allowance: no data yet"), "{out}");
        assert!(out.contains("Next reset: not known yet"), "{out}");
        assert!(
            out.contains("SuperGrok dollar credits: none on file"),
            "{out}"
        );
        assert!(
            out.contains("Team prepaid remaining: no management key"),
            "{out}"
        );
        assert!(!out.contains("no management key/team id"), "{out}");
        assert!(!out.contains("no $ meter yet"), "{out}");
    }

    #[test]
    fn format_console_section_distinguishes_missing_key_team_loading_unavailable() {
        // Named contract: five operator-visible console prepaid states stay distinct.
        let missing_key =
            LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::ConsoleKey);
        let out_k = format_limits_detail(&missing_key);
        assert!(
            out_k.contains("Team prepaid remaining: not available"),
            "inference key, balance missing: {out_k}"
        );
        assert!(
            !out_k.contains("no management key/team id"),
            "mushy combined retired: {out_k}"
        );

        let missing_team =
            LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::ConsoleKey)
                .with_console_prepaid_gap(ConsoleTeamPrepaidGap::MissingTeamId);
        let out_t = format_limits_detail(&missing_team);
        assert!(
            out_t.contains("Team prepaid remaining: no management team id"),
            "missing team: {out_t}"
        );
        assert!(
            !out_t.contains("Team prepaid remaining: no management key\n")
                && !out_t.contains("Team prepaid remaining: no management key"),
            "must not mash missing team into missing key: {out_t}"
        );

        let unavailable =
            LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::ConsoleKey)
                .with_console_prepaid_gap(ConsoleTeamPrepaidGap::Unavailable);
        let out_a = format_limits_detail(&unavailable);
        assert!(
            out_a.contains("Team prepaid remaining: team prepaid unavailable"),
            "{out_a}"
        );
        assert!(!out_a.contains("no $ meter yet"), "{out_a}");

        let loading = LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::ConsoleKey)
            .with_console_prepaid_gap(ConsoleTeamPrepaidGap::Loading);
        let out_l = format_limits_detail(&loading);
        assert!(
            out_l.contains("Team prepaid remaining: loading team prepaid..."),
            "{out_l}"
        );

        let with_dollars =
            LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::ConsoleKey)
                .with_console_balance_cents(Some(2500));
        let out_d = format_limits_detail(&with_dollars);
        assert!(
            out_d.contains("Team prepaid remaining: $25"),
            "short Balance line: {out_d}"
        );
        assert!(
            !out_d.contains("Balance (console team prepaid)"),
            "long Balance label retired: {out_d}"
        );
        assert!(!out_d.contains("no management key"), "{out_d}");
        assert!(!out_d.contains("no management team id"), "{out_d}");
        // Soft polish: when prepaid $ is shown, name process-cache lag,
        // app last-good that can outlive TTL, + force path.
        assert!(
            out_d.contains("console team prepaid process cache may lag"),
            "prepaid lag honesty when dollars shown: {out_d}"
        );
        assert!(
            out_d.to_ascii_lowercase().contains("last successful"),
            "must name app last-good: {out_d}"
        );
        assert!(
            out_d.contains("grok limits"),
            "must name CLI force-refresh path: {out_d}"
        );
        assert!(
            out_d.contains("/limits"),
            "must name TUI force-refresh path: {out_d}"
        );
        assert!(
            out_d.contains("Management prepaid")
                && (out_d.contains("total.val") || out_d.contains("prepaid/balance")),
            "must label team prepaid remaining as Management total.val: {out_d}"
        );
        assert!(
            out_d.contains("Billing Credits card: not fetched"),
            "must not present prepaid remaining as the Billing Credits card: {out_d}"
        );
        assert!(
            !out_d.contains("Billing Credits card: $25"),
            "must not fill the Credits card from team prepaid remaining: {out_d}"
        );
    }

    /// Named contract: SuperGrok live (`console.isLive=false`) + Management
    /// prepaid fixture → Console API team block still shows Balance $N.
    #[test]
    fn format_supergrok_live_with_management_prepaid_shows_team_balance() {
        let bal = weekly(65.0, "Aug 4, 12:00", Some(10029));
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession)
                .with_console_key_available(true)
                .with_console_balance_cents(Some(12_500))
                .with_console_prepaid_gap(ConsoleTeamPrepaidGap::Loading);
        assert!(!snap.console.is_live, "fixture: SuperGrok live");
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Live sampling: SuperGrok session"),
            "live: {out}"
        );
        assert!(
            out.contains("Requests: SuperGrok"),
            "console key on file but SuperGrok serving: {out}"
        );
        assert!(
            out.contains("Team prepaid remaining: $125"),
            "team prepaid must show even when console.isLive=false: {out}"
        );
        assert!(
            out.contains("Console API:"),
            "team Management section must not be omitted: {out}"
        );
        assert!(
            !out.contains("no management key"),
            "must not claim missing key when cents present: {out}"
        );
        // SuperGrok meters stay SuperGrok-labeled; team $ is not SuperGrok dollar credits.
        assert!(
            out.contains("Included weekly allowance: 65% used"),
            "SuperGrok included still shown: {out}"
        );
        assert!(
            !out.contains("SuperGrok dollar credits: $125"),
            "must not mash team prepaid into SuperGrok dollar credits: {out}"
        );
    }

    /// Named contract: SuperGrok live, inference key on file, balance missing.
    /// The console team block stays and says not available. It does not omit the section.
    #[test]
    fn format_supergrok_live_without_mgmt_key_keeps_honest_team_block() {
        let bal = weekly(65.0, "Aug 4, 12:00", None);
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession)
                .with_console_key_available(true);
        assert!(!snap.console.is_live);
        let out = format_limits_detail(&snap);
        assert!(out.contains("Console API:"), "team section present: {out}");
        assert!(
            out.contains("Team prepaid remaining: not available"),
            "honest team gap, not silent omit: {out}"
        );
        assert!(
            !out.contains("no management key/team id"),
            "mushy combined retired: {out}"
        );
        assert!(!out.contains("no $ meter yet"), "{out}");
    }

    /// Named contract: /limits honesty must not claim Grok Business license
    /// messages/conversations as a product meter; one plain note that the
    /// license page is not SuperGrok or team Management.
    #[test]
    fn format_limits_honesty_distinguishes_license_page_from_product_meters() {
        let bal = weekly(65.0, "Aug 4, 12:00", Some(10029));
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession)
                .with_console_balance_cents(Some(12_500));
        let out = format_limits_detail(&snap);
        let lower = out.to_ascii_lowercase();
        // Must not present license seat message/conversation counts as product meters.
        assert!(
            !lower.contains("license messages")
                && !lower.contains("license conversations")
                && !lower.contains("seat message usage"),
            "must not claim license messages/conversations as product meter: {out}"
        );
        // One plain note: Platforms → Grok Business licenses page ≠ SuperGrok / team Management.
        assert!(
            lower.contains("license")
                && (lower.contains("not") || lower.contains("≠") || lower.contains("different")),
            "must note license page is not SuperGrok/team Management: {out}"
        );
        assert!(
            lower.contains("management")
                || lower.contains("team prepaid")
                || lower.contains("supergrok")
                || lower.contains("team usage"),
            "license note must name product meters it is not: {out}"
        );
        // P0 sharper: team Usage / zeros expected.
        assert!(
            lower.contains("team usage") || lower.contains("grok build"),
            "must name team Usage / Grok Build settlement: {out}"
        );
        assert!(
            lower.contains("zeros") && lower.contains("expected"),
            "must say license zeros are expected: {out}"
        );
    }

    /// Named contract (P2): when usage series is known (process cache / collect),
    /// Console format surfaces OAuth / Grok Build class USD and does **not**
    /// mash it into team prepaid Balance or free SuperGrok period %.
    #[test]
    fn format_console_surfaces_usage_series_oauth_class_when_known() {
        let bal = weekly(6.0, "Aug 7, 12:00", None);
        let series = ConsoleTeamUsageSeriesSummary {
            start_time: "2026-08-01 00:00:00".into(),
            end_time: "2026-08-08 00:00:00".into(),
            timezone: "Etc/GMT".into(),
            oauth_class_usd: 823.71,
            api_class_usd: 1.0,
            other_class_usd: 0.0,
            top_rows: vec![ConsoleTeamUsageSeriesRow {
                label: "Grok Build OAuth grok-4.5-build".into(),
                class_wire: "oauth_grok_build",
                total_usd: 823.71,
            }],
            limit_reached: false,
        };
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession)
                .with_console_key_available(true)
                .with_console_balance_cents(Some(34_000))
                .with_console_usage_series(Some(series));
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Team usage series"),
            "must name usage series when known: {out}"
        );
        assert!(
            out.contains("OAuth / Grok Build class: $823.71")
                || out.contains("OAuth / Grok Build class: $823"),
            "series OAuth / Grok Build class must appear: {out}"
        );
        assert!(
            out.contains("Team prepaid remaining: $340"),
            "team prepaid Balance stays its own meter: {out}"
        );
        assert!(
            out.contains("6%") || out.contains("6.0"),
            "free SuperGrok period % stays on SuperGrok rows: {out}"
        );
        // No mash: prepaid Balance must not show series window dollars.
        assert!(
            !out.contains("Team prepaid remaining: $823")
                && !out.contains("Team prepaid remaining: $823.71"),
            "must not fold series into prepaid Balance: {out}"
        );
        // Free SuperGrok period line is percent, not series USD.
        let free_period_line = out
            .lines()
            .find(|l| l.contains("included") || l.contains("% used"))
            .unwrap_or("");
        assert!(
            !free_period_line.contains("823"),
            "must not mash series USD into free SuperGrok period line: {free_period_line}"
        );
    }

    /// Named contract (P1): when postpaid OAuth / Grok Build class is known,
    /// Console block shows it prominently (before Balance / early in section),
    /// labeled distinctly from team prepaid Balance.
    #[test]
    fn format_console_surfaces_grok_build_class_prominently() {
        let bal = weekly(65.0, "Aug 4, 12:00", None);
        let postpaid = ConsoleTeamPostpaidMeter {
            period_total_cents: 82_500,
            oauth_class_cents: 82_371,
            api_class_cents: 129,
            other_class_cents: 0,
            default_credits_cents: None,
            default_credits_issued_cents: None,
        };
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession)
                .with_console_key_available(true)
                .with_console_balance_cents(Some(34_000))
                .with_console_postpaid(Some(postpaid));
        let out = format_limits_detail(&snap);
        let console_idx = out.find("Console API:").expect("console section");
        let oauth_idx = out
            .find("Team postpaid OAuth / Grok Build class:")
            .expect("Grok Build class line");
        let balance_idx = out
            .find("Team prepaid remaining: $340")
            .expect("prepaid Balance");
        assert!(
            oauth_idx > console_idx && oauth_idx < balance_idx,
            "Grok Build class must appear near top of Console, before prepaid Balance:\n{out}"
        );
        assert!(
            out.contains("$823.71"),
            "must show OAuth / Grok Build class dollars: {out}"
        );
        assert!(
            out.contains("Team prepaid remaining: $340"),
            "prepaid Balance stays separate: {out}"
        );
        // Must not mash into one credits line.
        assert!(
            !out.contains("credits: $823.71") && !out.contains("Team prepaid remaining: $823.71"),
            "must not fold class into prepaid Balance: {out}"
        );
    }

    #[test]
    fn format_zero_prepaid_omits_dollar_credits_amount() {
        let bal = weekly(10.0, "Aug 1, 00:00", Some(0));
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        let out = format_limits_detail(&snap);
        let meter = out
            .split("SuperGrok:")
            .nth(1)
            .and_then(|s| s.split("Console API:").next())
            .unwrap_or("");
        assert!(
            meter.contains("SuperGrok dollar credits: none on file"),
            "zero prepaid is not a positive SuperGrok dollar credits meter: {meter}"
        );
        assert!(
            !meter.contains("$0"),
            "must not paint $0 SuperGrok dollar credits on the meter: {meter}"
        );
        assert!(
            out.contains(crate::views::limits_honesty::NOTE_LIMITS_PRINTOUT_NOT_USAGE)
                || out.contains("SuperGrok dollar credits $0 must not mark SuperGrok used up"),
            "fail-open banner may name a $0 printout class; that is not a painted extras meter: {out}"
        );
    }

    #[test]
    fn format_negative_billing_cents_as_positive_dollars() {
        let bal = weekly(50.0, "Aug 1, 00:00", Some(-750));
        let topup = AutoTopupInfo {
            enabled: false,
            topup_amount_cents: None,
            max_amount_cents: None,
        };
        let snap = LimitsSnapshot::from_billing(
            Some(&bal),
            Some(&topup),
            SamplingIdentityKind::SuperGrokSession,
        );
        let out = format_limits_detail(&snap);
        assert!(out.contains("SuperGrok dollar credits: $7.50"), "{out}");
        assert!(out.contains("Auto topup: disabled"), "{out}");
    }

    #[test]
    fn format_monthly_period_label() {
        let bal = CreditBalance {
            period_type: Some("USAGE_PERIOD_TYPE_MONTHLY".into()),
            period_end_display: Some("Aug 31, 12:00".into()),
            ..bal(40.0)
        };
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Included monthly allowance: 40% used · 60% remaining"),
            "{out}"
        );
    }

    #[test]
    fn extra_principals_hook_renders_when_present() {
        let mut snap =
            LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::SuperGrokSession);
        snap.extra_principals.push(PrincipalLimitsSlot {
            label: "SuperGrok Business".into(),
            included: Some(IncludedAllowanceMeter {
                period_label: "Weekly",
                used_pct: 5.0,
                next_reset_display: Some("soon".into()),
                next_reset_at: None,
            }),
            dollar_credits: None,
            dollar_credits_observed: true,
            grok_build_usage_pct: None,
            poll_succeeded: true,
            included_source: IncludedSource::Unknown,
            poll_error_class: None,
        });
        let out = format_limits_detail(&snap);
        assert!(out.contains("SuperGrok Business:"), "{out}");
        assert!(
            out.contains("Included weekly allowance: 5% used · 95% remaining"),
            "{out}"
        );
    }

    #[test]
    fn from_billing_sets_console_live_from_identity() {
        let snap = LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::ConsoleKey);
        assert!(snap.console.is_live);
        assert!(snap.console.balance_cents.is_none());
        assert!(snap.extra_principals.is_empty());
        assert!(snap.live_principal_label.is_none());
    }

    /// Dual SuperGrok principals: both pools stacked with own included % + reset.
    #[test]
    fn format_dual_principals_shows_both_pools_and_live_role() {
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(40.0, "Aug 1, 00:00", Some(500))),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(weekly(10.0, "Jul 30, 12:00", None)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[personal, business],
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
        );
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Live sampling: SuperGrok session (personal)"),
            "live principal when known: {out}"
        );
        assert!(out.contains("SuperGrok (personal):"), "{out}");
        assert!(out.contains("SuperGrok (business):"), "{out}");
        assert!(
            out.contains("Included weekly allowance: 40% used · 60% remaining"),
            "personal included: {out}"
        );
        assert!(
            out.contains("Included weekly allowance: 10% used · 90% remaining"),
            "business included: {out}"
        );
        assert!(
            out.contains("Next reset: Aug 1, 00:00"),
            "personal reset: {out}"
        );
        assert!(
            out.contains("Next reset: Jul 30, 12:00"),
            "business reset: {out}"
        );
        // SuperGrok dollar credits only on personal (business had none / zero).
        assert!(
            out.contains("SuperGrok dollar credits: $5"),
            "personal SuperGrok dollar credits stay SuperGrok-labeled: {out}"
        );
        // Console separate.
        assert!(
            out.contains("Team prepaid remaining: no management key"),
            "{out}"
        );
        assert!(!out.contains("no management key/team id"), "{out}");
        assert!(!out.contains("no $ meter yet"), "{out}");
        // Must not mash meters.
        assert!(!out.to_lowercase().contains("credits left:"), "{out}");
    }

    #[test]
    fn format_dual_principals_honest_absence_for_unknown_pool() {
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(24.0, "Jul 30, 12:00", None)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: None, // never polled
            autotopup: None,
            // Unpolled sibling: included-only absence (not "none on file").
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[personal, business],
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
        );
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("SuperGrok (business):"),
            "second principal still listed: {out}"
        );
        assert!(
            out.contains("Included allowance: no data yet"),
            "honest absence for unpolled business: {out}"
        );
        assert!(
            out.matches("Next reset: not known yet").count() >= 1,
            "{out}"
        );
        let business_sec = out.split("SuperGrok (business):").nth(1).unwrap_or("");
        assert!(
            business_sec.contains("SuperGrok dollar credits: no data yet"),
            "unpolled sibling must not claim none-on-file SuperGrok dollar credits: {out}"
        );
        assert!(
            !business_sec.contains("none on file"),
            "unpolled sibling SuperGrok dollar credits: {out}"
        );
    }

    /// Named contract: two stored SuperGrok OIDC identities must not print the
    /// same weekly included SuperGrok period reset unless a live poll for each
    /// identity independently returned that timestamp. Copying one poll onto
    /// the other row is a product honesty bug. Wire `is_unified_billing_user`
    /// on one principal is not enough to claim a shared pool or to fill the
    /// sibling. `limits --json` is a client printout, not xAI Usage-page proof.
    #[test]
    fn json_does_not_copy_one_poll_included_reset_onto_unpolled_principal() {
        let mut business_bal = weekly(5.0, "August 24, 19:25", Some(24824));
        business_bal.is_unified_billing_user = Some(true);
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(business_bal),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: None,
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: Some(false),
            poll_error_class: Some("auth"),
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "one live poll plus a unified flag must not claim a shared weekly pool"
        );
        let personal_slot = snap
            .extra_principals
            .iter()
            .find(|p| p.label.contains("personal"))
            .expect("personal slot");
        assert!(
            personal_slot.included.is_none(),
            "must not copy included % / next reset onto the unpolled principal"
        );
        let report = crate::limits_cmd::report_from_snapshot(&snap, vec![]);
        assert!(
            !report.supergrok.shared_unified_pool,
            "JSON sharedUnifiedPool must not flatten from one poll"
        );
        let personal_json = report
            .supergrok
            .principals
            .iter()
            .find(|p| p.label.contains("personal"))
            .expect("personal json");
        assert!(
            personal_json.included_used_pct.is_none(),
            "unpolled personal must not inherit includedUsedPct"
        );
        assert!(
            personal_json.next_reset.is_none(),
            "unpolled personal must not inherit nextReset"
        );
        assert!(!personal_json.poll_succeeded);
        let business_json = report
            .supergrok
            .principals
            .iter()
            .find(|p| p.label.contains("business"))
            .expect("business json");
        assert_eq!(business_json.included_used_pct, Some(5.0));
        assert_eq!(
            business_json.next_reset.as_deref(),
            Some("August 24, 19:25")
        );
        assert!(business_json.poll_succeeded);
    }

    /// Named contract: one live poll plus a failed sibling must not copy
    /// included % / next reset onto the failed row. Human text still names the
    /// failed principal. JSON keeps live_poll only on the polled row.
    #[test]
    fn dual_fill_provenance_not_live_poll_and_names_role() {
        let mut business_bal = weekly(6.0, "August 10, 00:00", Some(500));
        business_bal.is_unified_billing_user = Some(true);
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(business_bal),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: None,
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: Some(false),
            poll_error_class: Some("auth"),
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "one poll must not claim a shared weekly pool"
        );
        assert!(
            snap.primary.poll_succeeded,
            "business live poll must succeed"
        );
        assert_eq!(snap.primary.included_source, IncludedSource::LivePoll);
        let personal_slot = snap
            .extra_principals
            .iter()
            .find(|p| p.label.contains("personal"))
            .expect("personal slot");
        assert!(
            !personal_slot.poll_succeeded,
            "failed personal must not claim pollSucceeded"
        );
        assert!(
            personal_slot.included.is_none(),
            "must not copy included onto the failed principal"
        );
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("personal") && out.contains("billing poll failed"),
            "human text must name personal fail: {out}"
        );
        assert!(
            !out.contains("share one SuperGrok weekly pool"),
            "must not claim a shared weekly pool from one poll: {out}"
        );
        let report = crate::limits_cmd::report_from_snapshot(&snap, vec![]);
        let personal_json = report
            .supergrok
            .principals
            .iter()
            .find(|p| p.label.contains("personal"))
            .expect("personal json");
        assert!(!personal_json.poll_succeeded);
        assert!(personal_json.included_used_pct.is_none());
        assert!(personal_json.next_reset.is_none());
        assert_eq!(personal_json.poll_error_class, Some("auth"));
        let business_json = report
            .supergrok
            .principals
            .iter()
            .find(|p| p.label.contains("business"))
            .expect("business json");
        assert!(business_json.poll_succeeded);
        assert_eq!(business_json.included_source, Some("live_poll"));
        assert_eq!(business_json.included_used_pct, Some(6.0));
    }

    /// Named contract: one principal's credits poll plus wire unified flag
    /// must not copy included SuperGrok period limits onto a cold sibling.
    #[test]
    fn format_unified_fills_cold_sibling_included_from_known_pool() {
        let mut business_bal = weekly(65.0, "August 3, 19:25", Some(10029));
        business_bal.is_unified_billing_user = Some(true);
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(business_bal),
            autotopup: Some(AutoTopupInfo {
                enabled: false,
                topup_amount_cents: None,
                max_amount_cents: None,
            }),
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: None,
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "cold sibling must not inherit a shared weekly pool"
        );
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains("share one SuperGrok weekly pool"),
            "one poll must not print a shared-pool note: {out}"
        );
        assert_eq!(
            out.matches("65% used").count(),
            1,
            "cold personal must not inherit business included %: {out}"
        );
        let personal_sec = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        assert!(
            personal_sec.contains("Included allowance: no data yet"),
            "cold personal stays honest absence: {out}"
        );
        assert!(
            !personal_sec.contains("65% used"),
            "cold personal must not inherit included %: {out}"
        );
        assert!(
            personal_sec.contains("SuperGrok dollar credits: no data yet"),
            "cold personal must not inherit SuperGrok dollar credits: {out}"
        );
        assert!(!personal_sec.contains("none on file"), "{out}");
        assert!(
            !personal_sec.contains("August 3, 19:25"),
            "cold personal must not inherit next reset: {out}"
        );
    }

    /// Named contract: matching independent polls must not copy SuperGrok
    /// dollar credits onto a sibling that did not observe prepaid.
    #[test]
    fn format_unified_shares_observed_dollar_credits_across_principals() {
        let mut business_bal = weekly(65.0, "August 3, 19:25", Some(10029));
        business_bal.is_unified_billing_user = Some(true);
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(business_bal),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        // Sibling process cache: included only, no prepaid on this slot yet.
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(CreditBalance {
                period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
                period_end_display: Some("August 3, 19:25".into()),
                prepaid_balance_cents: None,
                is_unified_billing_user: Some(true),
                ..bal(65.0)
            }),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "matching polls must not set sharedUnifiedPool"
        );
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains("share one SuperGrok weekly pool")
                && !out.contains("shared consumer pool"),
            "must not claim a shared weekly pool from matching polls: {out}"
        );
        assert_eq!(
            out.matches("SuperGrok dollar credits: $100.29").count(),
            1,
            "must not copy SuperGrok dollar credits onto the unobserved sibling: {out}"
        );
        let personal_sec = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        assert!(
            personal_sec.contains("SuperGrok dollar credits: no data yet"),
            "unobserved SuperGrok dollar credits stay honest absence: {out}"
        );
    }

    /// Sibling included-only poll fills included % but must not claim SuperGrok
    /// dollar credits are known empty ("none on file") when not unified / no template.
    #[test]
    fn format_sibling_included_only_dollar_credits_honest_absence() {
        let active = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(24.0, "Jul 30, 12:00", Some(1250))),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        // Process cache remembered included % + weekly period (no prepaid).
        let sibling = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(CreditBalance {
                period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
                period_end_display: Some("July 28, 00:00".into()),
                prepaid_balance_cents: None,
                ..bal(40.0)
            }),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[active, sibling],
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
        );
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains("Included included allowance"),
            "must never double the word included: {out}"
        );
        assert!(
            out.contains("Included weekly allowance: 40% used · 60% remaining"),
            "sibling included from process cache uses weekly when period known: {out}"
        );
        // Active still shows real SuperGrok dollar credits.
        assert!(
            out.contains("SuperGrok dollar credits: $12.50"),
            "active SuperGrok dollar credits unchanged: {out}"
        );
        // Sibling must not overclaim "none on file".
        let business_section = out.split("SuperGrok (business):").nth(1).unwrap_or("");
        assert!(
            business_section.contains("SuperGrok dollar credits: no data yet"),
            "included-only sibling SuperGrok dollar credits must be honest absence, not none-on-file: {out}"
        );
        assert!(
            !business_section.contains("none on file"),
            "must not claim unobserved SuperGrok dollar credits empty: {out}"
        );
    }

    /// Named contract: unknown period type → plain "Included allowance", never
    /// "Included included allowance" (the double-word dogfood bug).
    #[test]
    fn format_unknown_period_does_not_double_included_word() {
        let slot = PrincipalLimitsSlot {
            label: "SuperGrok (personal)".into(),
            included: Some(IncludedAllowanceMeter {
                period_label: "Included",
                used_pct: 62.0,
                next_reset_display: Some("Aug 3, 19:25".into()),
                next_reset_at: None,
            }),
            dollar_credits: None,
            dollar_credits_observed: false,
            grok_build_usage_pct: None,
            poll_succeeded: true,
            included_source: IncludedSource::Unknown,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot {
            live_identity: SamplingIdentityKind::SuperGrokSession,
            live_principal_label: Some("business".into()),
            primary: PrincipalLimitsSlot {
                label: "SuperGrok (business)".into(),
                included: Some(IncludedAllowanceMeter {
                    period_label: "Weekly",
                    used_pct: 62.0,
                    next_reset_display: Some("August 3, 19:25".into()),
                    next_reset_at: None,
                }),
                dollar_credits: Some(DollarCreditsMeter {
                    balance_cents: 10029,
                    auto_topup: Some(AutoTopupLine::Disabled),
                }),
                dollar_credits_observed: true,
                grok_build_usage_pct: None,
                poll_succeeded: true,
                included_source: IncludedSource::Unknown,
                poll_error_class: None,
            },
            extra_principals: vec![slot],
            console: ConsoleMeter {
                is_live: false,
                key_available: false,
                balance_cents: None,
                billing_credits_card: BillingCreditsCard::NotFetched,
                billing_credits_cents: None,
                prepaid_gap: ConsoleTeamPrepaidGap::MissingManagementKey,
                postpaid: None,
                postpaid_gap: ConsoleTeamPostpaidGap::MissingManagementKey,
                usage_series: None,
            },
            // This fixture exercises double-"included" copy only; shared-pool
            // note is covered by dedicated dual-unified tests.
            shared_unified_supergrok_pool: false,
            flat_poll_unproven_debit: false,
            flat_poll_observed_build: false,
            flat_poll_observed_dollar_credits: false,
            discovered_identities: DiscoveredIdentities::default(),
            pool_usage: None,
        };
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains("Included included allowance"),
            "copy bug: double 'included' is forbidden: {out}"
        );
        assert!(
            out.contains("Included weekly allowance: 62% used · 38% remaining"),
            "business weekly line: {out}"
        );
        assert!(
            out.contains("Included allowance: 62% used · 38% remaining"),
            "personal unknown-period still honest, not doubled: {out}"
        );
        let personal = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        assert!(
            personal.contains("SuperGrok dollar credits: no data yet"),
            "sibling extras honest absence: {out}"
        );
    }

    /// Named contract: dual SuperGrok rows keep **per-slot** included % — never
    /// mirror the active principal's meter onto the sibling row.
    #[test]
    fn format_dual_principals_keep_distinct_included_pct() {
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(weekly(62.0, "August 3, 19:25", Some(10029))),
            autotopup: Some(AutoTopupInfo {
                enabled: false,
                topup_amount_cents: None,
                max_amount_cents: None,
            }),
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            // Distinct sibling pool: 15% used, different reset.
            balance: Some(weekly(15.0, "August 3, 19:25", None)),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "distinct included % must not claim a shared unified pool"
        );
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Included weekly allowance: 62% used · 38% remaining"),
            "business slot own %: {out}"
        );
        assert!(
            out.contains("Included weekly allowance: 15% used · 85% remaining"),
            "personal slot own % (must not reuse business 62%): {out}"
        );
        // Count exact 62% lines — only business should carry it.
        let sixty_two = out.matches("62% used").count();
        assert_eq!(
            sixty_two, 1,
            "62% must appear once (business only), not mirrored: {out}"
        );
        let business_sec = out.split("SuperGrok (business):").nth(1).unwrap_or("");
        let personal_sec = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        // Truncate each section to its body (before next blank+header is fine).
        assert!(
            business_sec.contains("SuperGrok dollar credits: $100.29"),
            "business extras: {out}"
        );
        assert!(
            personal_sec.contains("SuperGrok dollar credits: no data yet"),
            "personal included-only: no invented dollars: {out}"
        );
        assert!(!out.contains("Included included allowance"), "{out}");
        assert!(
            !out.contains("share one SuperGrok weekly pool")
                && !out.contains("shared consumer pool"),
            "distinct pools: no unified-share note: {out}"
        );
    }

    /// Named contract (dogfood 62%/62%): matching independent polls plus a
    /// wire unified flag still must not set sharedUnifiedPool or copy SuperGrok
    /// dollar credits. Operator Usage pages they can see still win.
    #[test]
    fn format_dual_unified_same_included_explains_shared_pool_not_console_business() {
        let mut business_bal = weekly(62.0, "August 3, 19:25", Some(10029));
        business_bal.is_unified_billing_user = Some(true);
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(business_bal),
            autotopup: Some(AutoTopupInfo {
                enabled: false,
                topup_amount_cents: None,
                max_amount_cents: None,
            }),
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(62.0, "August 3, 19:25", None)),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "matching polls plus unified flag must not set sharedUnifiedPool"
        );
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains("share one SuperGrok weekly pool")
                && !out.contains("shared consumer pool")
                && !out.contains("unified billing"),
            "must not claim a shared weekly pool from matching polls: {out}"
        );
        assert_eq!(
            out.matches("62% used").count(),
            2,
            "both slots keep their own 62% reading from each poll: {out}"
        );
        assert_eq!(
            out.matches("SuperGrok dollar credits: $100.29").count(),
            1,
            "must not copy SuperGrok dollar credits onto the sibling: {out}"
        );
        assert!(out.contains("SuperGrok (business):"), "{out}");
        assert!(out.contains("SuperGrok (personal):"), "{out}");
        let personal_sec = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        assert!(
            personal_sec.contains("SuperGrok dollar credits: no data yet"),
            "unobserved SuperGrok dollar credits stay honest absence: {out}"
        );
    }

    /// Same 62%/62% without the unified flag still must not set sharedUnifiedPool
    /// or copy SuperGrok dollar credits. Identical CLI nextReset is not billing
    /// truth.
    #[test]
    fn format_dual_identical_included_without_flag_still_explains_shared_pool() {
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(weekly(62.0, "August 3, 19:25", Some(10029))),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(62.0, "August 3, 19:25", None)),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "matching polls without a unified flag must not set sharedUnifiedPool"
        );
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains("share one SuperGrok weekly pool")
                && !out.contains("shared consumer pool"),
            "must not claim a shared weekly pool from matching polls: {out}"
        );
        assert_eq!(
            out.matches("SuperGrok dollar credits: $100.29").count(),
            1,
            "must not copy SuperGrok dollar credits onto the sibling: {out}"
        );
        let personal_sec = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        assert!(
            personal_sec.contains("SuperGrok dollar credits: no data yet"),
            "unobserved SuperGrok dollar credits stay honest absence: {out}"
        );
    }

    /// Named contract: matching independent polls (same floored included
    /// SuperGrok period used percent and the same reset display) must not set
    /// `sharedUnifiedPool`. grok-oss limits JSON and compact chrome are a
    /// client printout, not xAI billing truth. Personal SuperGrok and SuperGrok
    /// (business) signed up at different times, so identical `nextReset` is not
    /// proof they share one weekly window. Operator Usage pages they can see
    /// still win. SuperGrok dollar credits stay per-slot.
    #[test]
    fn matching_percent_and_reset_does_not_set_shared_unified_pool() {
        let mut business_bal = weekly(62.0, "August 3, 19:25", Some(10029));
        business_bal.is_unified_billing_user = Some(true);
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(business_bal),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        // Same floored used percent (62.4 floors to 62) and the same reset
        // display. Distinct token. Not Usage-page proof of one weekly pool.
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(62.4, "August 3, 19:25", None)),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "matching independent polls must not set sharedUnifiedPool"
        );
        let report = crate::limits_cmd::report_from_snapshot(&snap, vec![]);
        assert!(
            !report.supergrok.shared_unified_pool,
            "JSON sharedUnifiedPool must not flatten from matching percents and reset"
        );
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains("share one SuperGrok weekly pool")
                && !out.contains("shared consumer pool"),
            "human copy must not claim a shared weekly pool from matching polls: {out}"
        );
        assert_eq!(
            out.matches("62% used").count(),
            2,
            "each poll keeps its own floored included reading: {out}"
        );
        assert_eq!(
            out.matches("SuperGrok dollar credits: $100.29").count(),
            1,
            "must not copy SuperGrok dollar credits onto the sibling: {out}"
        );
        let personal_sec = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        assert!(
            personal_sec.contains("SuperGrok dollar credits: no data yet"),
            "unobserved SuperGrok dollar credits stay honest absence: {out}"
        );
        let personal_json = report
            .supergrok
            .principals
            .iter()
            .find(|p| p.label.contains("personal"))
            .expect("personal json");
        assert!(
            personal_json.dollar_credits_usd.is_none(),
            "JSON must not copy SuperGrok dollar credits onto the sibling"
        );
        assert!(!personal_json.dollar_credits_observed);
    }

    /// Named contract: compact remaining / Active driver must not collapse
    /// two SuperGrok identities into one remaining number because floored
    /// used percent and reset_at match. `from_principals` already keeps
    /// `sharedUnifiedPool` false. Combined remaining still must count two
    /// pools. Matching `weekly()` display with both timestamps missing is
    /// still two identities. SuperGrok is a paid product. Do not invent
    /// remaining. Do not call any pool used up.
    #[test]
    fn matching_percent_and_reset_does_not_collapse_combined_remaining_into_one_pool() {
        use xai_grok_shell::auth::included_remaining_from_usage_pct;

        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(weekly(62.0, "August 3, 19:25", Some(10029))),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(62.4, "August 3, 19:25", None)),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "G1: matching independent polls must not set sharedUnifiedPool"
        );
        let combined = combined_included_from_limits_snapshot(&snap);
        let business_rem = included_remaining_from_usage_pct(62.0);
        let personal_rem = included_remaining_from_usage_pct(62.4);
        assert_eq!(
            combined.distinct_pool_count, 2,
            "compact remaining must not collapse matching floored used percent and reset into one pool"
        );
        assert_eq!(
            combined.remaining_units,
            business_rem + personal_rem,
            "compact remaining must be the sum of both identities, not max of one pool"
        );
        let line = active_driver_line_for_snapshot(&snap);
        assert!(
            line.contains("SuperGrok period"),
            "Active driver must stay on included SuperGrok period limits: {line}"
        );
    }

    /// Named contract: one live poll plus an unpolled sibling must not copy
    /// included SuperGrok period limits or SuperGrok dollar credits onto the
    /// unpolled row. Included copy is already gone; SuperGrok dollar credits
    /// must stay gone too. Wire unified flag on the polled row is not enough.
    #[test]
    fn does_not_copy_included_or_dollar_credits_onto_unpolled_sibling() {
        let mut business_bal = weekly(5.0, "August 24, 19:25", Some(10029));
        business_bal.is_unified_billing_user = Some(true);
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(business_bal),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: None,
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: Some(false),
            poll_error_class: Some("auth"),
        };
        let snap = LimitsSnapshot::from_principals(
            &[business, personal],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        assert!(
            !snap.shared_unified_supergrok_pool,
            "one poll must not set sharedUnifiedPool"
        );
        let personal_slot = snap
            .extra_principals
            .iter()
            .find(|p| p.label.contains("personal"))
            .expect("personal slot");
        assert!(
            personal_slot.included.is_none(),
            "must not copy included % / next reset onto the unpolled principal"
        );
        assert!(
            personal_slot.dollar_credits.is_none() && !personal_slot.dollar_credits_observed,
            "must not copy SuperGrok dollar credits onto the unpolled principal"
        );
        let report = crate::limits_cmd::report_from_snapshot(&snap, vec![]);
        assert!(!report.supergrok.shared_unified_pool);
        let personal_json = report
            .supergrok
            .principals
            .iter()
            .find(|p| p.label.contains("personal"))
            .expect("personal json");
        assert!(personal_json.included_used_pct.is_none());
        assert!(personal_json.next_reset.is_none());
        assert!(personal_json.dollar_credits_usd.is_none());
        assert!(!personal_json.dollar_credits_observed);
        let out = format_limits_detail(&snap);
        let personal_sec = out.split("SuperGrok (personal):").nth(1).unwrap_or("");
        assert!(
            personal_sec.contains("Included allowance: no data yet"),
            "unpolled included stays honest absence: {out}"
        );
        assert!(
            personal_sec.contains("SuperGrok dollar credits: no data yet"),
            "unpolled SuperGrok dollar credits stay honest absence: {out}"
        );
        assert!(
            !personal_sec.contains("$100.29"),
            "must not copy SuperGrok dollar credits into the unpolled section: {out}"
        );
        assert!(
            !out.contains("share one SuperGrok weekly pool"),
            "must not claim a shared weekly pool: {out}"
        );
    }

    #[test]
    fn live_console_omits_principal_role_on_sampling_line() {
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(weekly(100.0, "Jul 30, 12:00", Some(100))),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let snap = LimitsSnapshot::from_principals(
            &[personal],
            SamplingIdentityKind::ConsoleKey,
            Some("personal"),
        );
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Live sampling: console key"),
            "console live stays plain: {out}"
        );
        assert!(
            !out.contains("console key (personal)"),
            "do not attach SuperGrok role to console live: {out}"
        );
    }

    #[test]
    fn format_reset_countdown_includes_days_hours_minutes_seconds() {
        let reset: jiff::Timestamp = "2026-08-03T19:25:00Z".parse().expect("reset");
        let now: jiff::Timestamp = "2026-08-01T12:00:00Z".parse().expect("now");
        // 2d 7h 25m 0s
        assert_eq!(format_reset_countdown(now, reset), "2d 7h 25m 0s");
        let almost: jiff::Timestamp = "2026-08-03T19:24:59Z".parse().expect("almost");
        assert_eq!(format_reset_countdown(almost, reset), "0d 0h 0m 1s");
        let past: jiff::Timestamp = "2026-08-03T19:25:01Z".parse().expect("past");
        assert_eq!(format_reset_countdown(past, reset), "0d 0h 0m 0s");
        assert!(countdown_is_zero(past, reset));
        assert!(!countdown_is_zero(almost, reset));
    }

    /// Named contract (a): console chat key on file, SuperGrok handling
    /// requests → show request path only (presence implicit), never missing.
    #[test]
    fn console_key_on_file_requests_supergrok_is_not_missing() {
        let snap = LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::SuperGrokSession)
            .with_console_key_available(true);
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Requests: SuperGrok"),
            "stored console key must show SuperGrok requests: {out}"
        );
        assert!(
            !out.contains("no key"),
            "key on file must not say no key: {out}"
        );
        assert!(
            !out.contains("saved"),
            "omit saved; presence is implicit: {out}"
        );
        assert!(!out.contains("Path:"), "Path: wording retired: {out}");
        assert!(
            !out.contains("not live") && !out.contains("not sampling"),
            "ban not-live / not-sampling path jargon when key exists: {out}"
        );
        // Balance gap may still mention Management API; request-path line must not.
        let requests_line = out
            .lines()
            .find(|l| l.trim_start().starts_with("Requests:"))
            .expect("requests status line");
        assert!(
            !requests_line.to_ascii_lowercase().contains("management"),
            "Requests line must not mention management: {requests_line}"
        );
    }

    /// Named contract (b): console chat key present and handling requests.
    #[test]
    fn console_key_on_file_requests_console_when_live() {
        let snap = LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::ConsoleKey)
            .with_console_key_available(true);
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Requests: console"),
            "live console key must show console requests: {out}"
        );
        assert!(
            !out.contains("no key"),
            "key on file must not say no key: {out}"
        );
        assert!(
            !out.contains("saved"),
            "omit saved; presence is implicit: {out}"
        );
        assert!(!out.contains("Path:"), "Path: wording retired: {out}");
    }

    /// Named contract (c): no console chat key in store/env.
    #[test]
    fn console_key_no_key_when_absent() {
        let snap = LimitsSnapshot::from_billing(None, None, SamplingIdentityKind::SuperGrokSession);
        let out = format_limits_detail(&snap);
        assert!(out.contains("no key"), "no console key → no key: {out}");
        assert!(
            !out.contains("Requests:"),
            "must not claim a request path when no console key: {out}"
        );
        assert!(!out.contains("Path:"), "Path: wording retired: {out}");
    }

    #[test]
    fn allowance_meter_tone_from_used_pct() {
        assert_eq!(
            AllowanceMeterTone::from_used_pct(0.0),
            AllowanceMeterTone::Success
        );
        assert_eq!(
            AllowanceMeterTone::from_used_pct(79.9),
            AllowanceMeterTone::Success
        );
        assert_eq!(
            AllowanceMeterTone::from_used_pct(80.0),
            AllowanceMeterTone::Warning
        );
        assert_eq!(
            AllowanceMeterTone::from_used_pct(100.0),
            AllowanceMeterTone::Danger
        );
    }

    #[test]
    fn earliest_reset_at_picks_soonest_principal() {
        let early: jiff::Timestamp = "2026-08-03T19:25:00Z".parse().expect("early");
        let late: jiff::Timestamp = "2026-08-10T00:00:00Z".parse().expect("late");
        let mut bal = weekly(50.0, "August 3, 19:25", None);
        bal.period_end_at = Some(early);
        let mut bal2 = weekly(10.0, "August 10, 00:00", None);
        bal2.period_end_at = Some(late);
        let snap = LimitsSnapshot::from_principals(
            &[
                PrincipalLimitsInput {
                    label: "SuperGrok (personal)".into(),
                    role_label: Some("personal".into()),
                    balance: Some(bal),
                    autotopup: None,
                    included_billing_only: false,
                    poll_succeeded: None,
                    poll_error_class: None,
                },
                PrincipalLimitsInput {
                    label: "SuperGrok (business)".into(),
                    role_label: Some("business".into()),
                    balance: Some(bal2),
                    autotopup: None,
                    included_billing_only: true,
                    poll_succeeded: None,
                    poll_error_class: None,
                },
            ],
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
        );
        assert_eq!(earliest_reset_at(&snap), Some(early));
    }

    /// Named contract (Slice 3): SuperGrok included % is a billing poll reading,
    /// not proof of included-limit burn. Body must not overclaim burn.
    #[test]
    fn format_supergrok_included_pct_not_presented_as_proven_burn() {
        use super::super::limits_honesty::{
            NOTE_INCLUDED_PCT_IS_BILLING_POLL, contains_forbidden_included_burn_claim,
        };

        let bal = weekly(65.0, "Aug 4, 12:00", Some(10029));
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        let out = format_limits_detail(&snap);
        assert!(
            out.contains(NOTE_INCLUDED_PCT_IS_BILLING_POLL),
            "must include poll-reading honesty note: {out}"
        );
        assert!(
            !contains_forbidden_included_burn_claim(&out),
            "must not claim using/burning SuperGrok included from flat %: {out}"
        );
        // Meter still shows the poll reading (65% used is the API field, not a
        // product "you are burning" claim).
        assert!(
            out.contains("Included weekly allowance: 65% used · 35% remaining"),
            "included meter still shown: {out}"
        );
        assert!(
            out.contains("Live sampling: SuperGrok session"),
            "session path proven: {out}"
        );
    }

    /// Named contract (Slice 3): optional flat-poll note when evidence flag set.
    #[test]
    fn format_flat_poll_note_when_snapshot_flags_unproven_debit() {
        use super::super::limits_honesty::flat_poll_unproven_debit_note;

        let bal = weekly(65.0, "Aug 4, 12:00", Some(10029));
        // Explicit observed SuperGrok dollar credits (prepaid on fixture) so the
        // note can name them.
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession)
                .with_flat_poll_unproven_debit(true)
                .with_flat_poll_observed_meters(false, true);
        let out = format_limits_detail(&snap);
        let expected = flat_poll_unproven_debit_note(false, true);
        assert!(
            out.contains(&expected),
            "flat-poll honesty note required when flag set: {out}"
        );
        assert!(
            out.contains("included debit is unproven"),
            "must say debit unproven: {out}"
        );
        assert!(
            !out.contains("Grok Build product % stayed")
                && !out.contains("Grok Build product %, and"),
            "must not claim Build flat without observed flag: {out}"
        );
    }

    /// Named contract (branch 2b): Grok Build productUsage % surfaces in human
    /// `/limits` when present on the principal (never invent when None).
    #[test]
    fn format_surfaces_grok_build_product_usage_when_on_wire() {
        let mut bal = weekly(65.0, "Aug 4, 12:00", Some(10029));
        bal.grok_build_usage_pct = Some(54.0);
        let snap =
            LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::SuperGrokSession);
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Grok Build product usage: 54% used"),
            "human limits must surface Build productUsage when wire has it: {out}"
        );
        // Cold path: no invent when absent.
        let cold = LimitsSnapshot::from_billing(
            Some(&weekly(65.0, "Aug 4, 12:00", Some(10029))),
            None,
            SamplingIdentityKind::SuperGrokSession,
        );
        let cold_out = format_limits_detail(&cold);
        assert!(
            !cold_out.contains("Grok Build product usage:"),
            "must not invent Build % when wire has none: {cold_out}"
        );
    }

    /// Named contract (Issue 4): dual principal human format shows sibling
    /// Build % when that principal's balance carries it (sibling process cache
    /// path sets CreditBalance.grok_build_usage_pct from IncludedBillingFields).
    #[test]
    fn format_dual_principal_surfaces_sibling_grok_build_usage() {
        let mut active = weekly(65.0, "August 4, 12:00", Some(10029));
        active.grok_build_usage_pct = Some(54.0);
        let mut sibling = weekly(65.0, "August 4, 12:00", Some(10029));
        sibling.grok_build_usage_pct = Some(61.0);
        let snap = LimitsSnapshot::from_principals(
            &[
                PrincipalLimitsInput {
                    label: "SuperGrok (business)".into(),
                    role_label: Some("business".into()),
                    balance: Some(active),
                    autotopup: None,
                    included_billing_only: false,
                    poll_succeeded: None,
                    poll_error_class: None,
                },
                PrincipalLimitsInput {
                    label: "SuperGrok (personal)".into(),
                    role_label: Some("personal".into()),
                    balance: Some(sibling),
                    autotopup: None,
                    included_billing_only: false,
                    poll_succeeded: None,
                    poll_error_class: None,
                },
            ],
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
        );
        let out = format_limits_detail(&snap);
        assert!(
            out.contains("Grok Build product usage: 54% used"),
            "active Build %: {out}"
        );
        assert!(
            out.contains("Grok Build product usage: 61% used"),
            "sibling Build % from process cache must surface: {out}"
        );
    }

    /// Console live: no SuperGrok burn honesty lecture (meters stay on SuperGrok
    /// rows without claiming live SuperGrok burn).
    #[test]
    fn format_console_live_skips_supergrok_burn_honesty_note() {
        use super::super::limits_honesty::NOTE_INCLUDED_PCT_IS_BILLING_POLL;

        let bal = weekly(65.0, "Aug 4, 12:00", Some(10029));
        let snap = LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::ConsoleKey);
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains(NOTE_INCLUDED_PCT_IS_BILLING_POLL),
            "console live must not sell SuperGrok burn note: {out}"
        );
        assert!(
            out.contains("Live sampling: console key"),
            "console path: {out}"
        );
    }

    /// Console live + flat flag: still no SuperGrok honesty (flat note's
    /// "session path can still be live" contradicts console live sampling).
    #[test]
    fn format_console_live_with_flat_flag_skips_all_supergrok_honesty() {
        use super::super::limits_honesty::{
            NOTE_INCLUDED_PCT_IS_BILLING_POLL, flat_poll_unproven_debit_note,
        };

        let bal = weekly(65.0, "Aug 4, 12:00", Some(10029));
        let snap = LimitsSnapshot::from_billing(Some(&bal), None, SamplingIdentityKind::ConsoleKey)
            .with_flat_poll_unproven_debit(true)
            .with_flat_poll_observed_meters(true, true);
        let out = format_limits_detail(&snap);
        assert!(
            !out.contains(NOTE_INCLUDED_PCT_IS_BILLING_POLL),
            "console + flat: no base honesty: {out}"
        );
        let flat = flat_poll_unproven_debit_note(true, true);
        assert!(
            !out.contains(&flat),
            "console + flat: no flat-poll honesty: {out}"
        );
        assert!(
            !out.contains("session path can still be live"),
            "must not claim session path under console live: {out}"
        );
        assert!(
            out.contains("Live sampling: console key"),
            "console path: {out}"
        );
    }
}
