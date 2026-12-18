//! `grok limits` — agent-usable live sampling principal + spend meters.
//!
//! Standalone CLI (no TUI). Reuses shell auth resolve, SuperGrok credits poll
//! (`fetch_credits_config_with_session`), and Management team prepaid. Never
//! prints raw API keys, JWTs, or management secrets.
//!
//! Meters stay distinct: included SuperGrok period limits % ≠ SuperGrok dollar credits ≠
//! console team prepaid ≠ team postpaid OAuth/API class ≠ postpaid preview
//! defaultCredits ≠ default credits issued on this invoice preview ≠
//! Management usage series window.
//! Named words persist `$GROK_HOME/limits_pins.json` (not `[auth]`). grok-oss
//! limits JSON is a client printout, not xAI billing truth. A client 100% /
//! remaining 0 / $0 printout must not mark SuperGrok used up.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;

use crate::views::credit_bar::{
    ActiveSpendDriver, ConsoleTeamPrepaidGap, CreditBalance, SamplingIdentityKind,
    active_spend_driver,
};
use crate::views::limits_snapshot::{
    ConsoleTeamPostpaidGap, ConsoleTeamPostpaidMeter, ConsoleTeamUsageSeriesSummary,
    DiscoveredIdentities, LimitsSnapshot, PrincipalLimitsInput,
    active_driver_line_for_snapshot_with_meter_source, chrome_included_from_limits_snapshot,
    format_limits_detail_with_meter_source, honesty_notes_for_snapshot,
};

/// Same named words on TUI `/limits` and CLI `grok-oss limits`.
pub const LIMITS_WORD_STAY_SUPERGROK: &str = "stay-supergrok";
/// Persist that the operator wants the console key.
pub const LIMITS_WORD_USE_CONSOLE: &str = "use-console";
/// Persist personal SuperGrok as the paying identity.
pub const LIMITS_WORD_USE_PERSONAL: &str = "use-personal";
/// Persist Business SuperGrok as the paying identity.
pub const LIMITS_WORD_USE_BUSINESS: &str = "use-business";
/// Persist which meter chrome should emphasize.
pub const LIMITS_WORD_METER: &str = "meter";
/// Named ForceRefresh collect (same policy as explicit `/limits` open).
pub const LIMITS_WORD_REFRESH: &str = "refresh";
/// Pin compact chrome to SuperGrok dollar credits (`meter dollar-credits`).
pub const LIMITS_WORD_USE_CREDITS: &str = "use-credits";
/// Spend included SuperGrok period limits on the next request.
pub const LIMITS_WORD_USE_LIMITS: &str = "use-limits";
/// TUI `/limits pool` opens the SuperGrok pool section. CLI writes the pool printout.
pub const LIMITS_WORD_POOL: &str = "pool";

/// Usage listing for unknown extra args (slash and CLI share these words).
pub fn limits_named_words_usage() -> &'static str {
    "/limits, /limits --help, /limits --json, /limits stay-supergrok, /limits use-limits, /limits use-console, /limits use-personal, /limits use-business, /limits --use-credits, /limits meter included|dollar-credits|console|combined, /limits refresh, or /limits pool [--format toon|json] [--refresh]"
}

/// Operator-facing `/limits --help` / `help` body. Hyphenated aliases match
/// the unhyphenated words. SuperGrok is paid. Never call SuperGrok free.
pub fn limits_help_text() -> String {
    format!(
        "\
/limits help. Same words on TUI /limits and CLI grok-oss limits.
  --help | help | -h
  --json | json
  stay-supergrok | --stay-supergrok
  use-limits | --use-limits   (spend included SuperGrok period limits)
  use-console | --use-console
  use-personal | --use-personal
  use-business | --use-business
  use-credits | --use-credits   (SuperGrok dollar credits, not console API credits)
  meter included|dollar-credits|console|combined   (included spends included limits the same way use-limits does)
  refresh | --refresh
  pool [--format toon|json] [--json] [--refresh]
    TUI /limits pool opens the SuperGrok pool section. CLI SuperGrok pool printout. Default TOON. --json is --format json. Without --refresh, no network. TUI does not call xAI.
    Surfaces say pooled mode, N accounts or single-login mode. Client printout, not xAI billing truth.
Meters stay distinct: included SuperGrok period limits, SuperGrok dollar credits, console team prepaid / console API credits.
SuperGrok is a paid product. Never call SuperGrok free. grok-oss limits is a client printout, not xAI billing truth.
Fail-open: a client 100% / remaining 0 / SuperGrok dollar credits $0 printout must not mark SuperGrok used up.
Usage: {}",
        limits_named_words_usage()
    )
}

/// Strip one leading `--` so `/limits --stay-supergrok` matches `stay-supergrok`.
fn limits_word_alias(w: &str) -> &str {
    w.strip_prefix("--").unwrap_or(w)
}

/// CLI args for `grok limits` / `grok limits multipoll`.
#[derive(Clone, Debug, Default, Eq, PartialEq, clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct LimitsArgs {
    /// Emit machine-readable JSON (schemaVersion 1). No secrets.
    #[arg(long)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<LimitsCommand>,
}

/// Subcommands under `grok limits`.
#[derive(Clone, Debug, Eq, PartialEq, clap::Subcommand)]
#[command(rename_all = "kebab-case")]
pub enum LimitsCommand {
    /// Persist stay SuperGrok and clear a false exhaust memo.
    StaySupergrok,
    /// Persist that the operator wants the console key (sidecar, not `[auth]`).
    UseConsole,
    /// Persist personal SuperGrok as the paying identity (sidecar, not `[auth]`).
    UsePersonal,
    /// Persist Business SuperGrok as the paying identity (sidecar, not `[auth]`).
    UseBusiness,
    /// Spend included SuperGrok period limits on the next request.
    UseLimits,
    /// Persist which meter chrome `/limits` should emphasize.
    Meter {
        #[arg(value_enum)]
        source: LimitsMeterWord,
    },
    /// Force-refresh live meters (same ForceRefresh as explicit collect).
    Refresh,
    /// Sample live limits N times and classify path (P1) vs the included
    /// SuperGrok period limits series (P2).
    ///
    /// Writes JSONL samples plus a summary under `--out-dir` (default
    /// `~/.agents/reports/limits-multipoll-<utc>/`). Exit **0** when the
    /// limits-first path is OK or skipped; exit **non-zero only** on path
    /// failure (console live while included SuperGrok period limits still have
    /// room). Included SuperGrok period limits staying flat is measurement
    /// only and does **not** fail the process.
    Multipoll(MultipollArgs),
    /// SuperGrok pool usage printout (client printout, not xAI billing truth).
    ///
    /// Default TOON. `--json` is `--format json`. Without `--refresh`, no network.
    Pool(LimitsPoolArgs),
}

/// `grok-oss limits meter` / `/limits meter` source words.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum LimitsMeterWord {
    Included,
    DollarCredits,
    Console,
    Combined,
}

impl LimitsMeterWord {
    pub fn as_word(self) -> &'static str {
        match self {
            Self::Included => "included",
            Self::DollarCredits => "dollar-credits",
            Self::Console => "console",
            Self::Combined => "combined",
        }
    }

    pub fn to_meter_source(self) -> xai_grok_shell::auth::limits_pins::MeterSource {
        match self {
            Self::Included => xai_grok_shell::auth::limits_pins::MeterSource::Included,
            Self::DollarCredits => xai_grok_shell::auth::limits_pins::MeterSource::DollarCredits,
            Self::Console => xai_grok_shell::auth::limits_pins::MeterSource::Console,
            Self::Combined => xai_grok_shell::auth::limits_pins::MeterSource::Combined,
        }
    }

    pub fn from_word(s: &str) -> Option<Self> {
        match s {
            "included" => Some(Self::Included),
            "dollar-credits" => Some(Self::DollarCredits),
            "console" => Some(Self::Console),
            "combined" => Some(Self::Combined),
            _ => None,
        }
    }
}

/// Parsed `/limits` leftover words (same strings as CLI subcommands).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LimitsNamedAction {
    Show,
    Help,
    Json,
    StaySupergrok,
    UseConsole,
    UsePersonal,
    UseBusiness,
    UseLimits,
    Meter(LimitsMeterWord),
    Refresh,
    /// TUI `/limits pool`: open the SuperGrok pool section. Snapshot-only.
    Pool,
}

/// Parse TUI `/limits` leftover args using the same words as `grok-oss limits`.
pub fn parse_limits_named_args(args: &str) -> Result<LimitsNamedAction, String> {
    let parts: Vec<&str> = args.split_whitespace().collect();
    match parts.as_slice() {
        [] => Ok(LimitsNamedAction::Show),
        ["--help"] | ["-h"] | ["help"] => Ok(LimitsNamedAction::Help),
        ["--json"] | ["json"] => Ok(LimitsNamedAction::Json),
        [w] if limits_word_alias(w) == LIMITS_WORD_STAY_SUPERGROK => {
            Ok(LimitsNamedAction::StaySupergrok)
        }
        [w] if limits_word_alias(w) == LIMITS_WORD_USE_CONSOLE => Ok(LimitsNamedAction::UseConsole),
        [w] if limits_word_alias(w) == LIMITS_WORD_USE_PERSONAL => {
            Ok(LimitsNamedAction::UsePersonal)
        }
        [w] if limits_word_alias(w) == LIMITS_WORD_USE_BUSINESS => {
            Ok(LimitsNamedAction::UseBusiness)
        }
        [w] if limits_word_alias(w) == LIMITS_WORD_USE_LIMITS => Ok(LimitsNamedAction::UseLimits),
        [w] if limits_word_alias(w) == LIMITS_WORD_USE_CREDITS => {
            Ok(LimitsNamedAction::Meter(LimitsMeterWord::DollarCredits))
        }
        [w] if limits_word_alias(w) == LIMITS_WORD_REFRESH => Ok(LimitsNamedAction::Refresh),
        [w] if limits_word_alias(w) == LIMITS_WORD_POOL => Ok(LimitsNamedAction::Pool),
        [w, rest @ ..]
            if limits_word_alias(w) == LIMITS_WORD_POOL && pool_slash_leftovers_ok(rest) =>
        {
            Ok(LimitsNamedAction::Pool)
        }
        [w] if limits_word_alias(w) == LIMITS_WORD_METER => Err(format!(
            "Unknown argument: {args}. Use {}",
            limits_named_words_usage()
        )),
        [w, src] if limits_word_alias(w) == LIMITS_WORD_METER => {
            match LimitsMeterWord::from_word(limits_word_alias(src)) {
                Some(src) => Ok(LimitsNamedAction::Meter(src)),
                None => Err(format!(
                    "Unknown argument: {args}. Use {}",
                    limits_named_words_usage()
                )),
            }
        }
        // Operator typed `/limits use credits` (two tokens, no hyphen).
        ["use", "credits"] | ["--use", "credits"] => {
            Ok(LimitsNamedAction::Meter(LimitsMeterWord::DollarCredits))
        }
        ["use", "limits"] | ["--use", "limits"] => Ok(LimitsNamedAction::UseLimits),
        _ => Err(format!(
            "Unknown argument: {args}. Use {}",
            limits_named_words_usage()
        )),
    }
}

/// TUI `/limits pool` leftover flags. Snapshot-only: `--refresh` does not poll xAI.
fn pool_slash_leftovers_ok(rest: &[&str]) -> bool {
    let mut i = 0;
    while i < rest.len() {
        let Some(tok) = rest.get(i) else {
            return false;
        };
        let w = limits_word_alias(tok);
        match w {
            "json" | "refresh" => i += 1,
            "format" => match rest.get(i + 1).map(|s| limits_word_alias(s)) {
                Some("toon" | "json") => i += 2,
                _ => return false,
            },
            _ => return false,
        }
    }
    true
}

/// Append the stored account email when that login recorded one.
/// A missing email leaves `base` unchanged. This does not add a second switch.
fn with_stored_oauth_account(
    base: &str,
    pin: xai_grok_shell::auth::SupergrokIdentityPin,
) -> String {
    match xai_grok_shell::auth::limits_pins::stored_oauth_email_for_pin(pin) {
        Some(email) => format!(
            "{base} {}",
            xai_grok_shell::auth::limits_pins::next_request_oauth_account_line(&email)
        ),
        None => base.to_owned(),
    }
}

/// Persist a named pin action. Refresh/show/json do not persist.
pub fn apply_limits_named_action(action: LimitsNamedAction) -> Result<String, String> {
    use xai_grok_shell::auth::limits_pins::{
        IdentityPinApply, POOLED_MODE_HAS_NO_MAIN_ACCOUNT, StaySupergrokApply, apply_meter_source,
        apply_stay_supergrok, apply_use_business, apply_use_console, apply_use_personal,
    };
    match action {
        LimitsNamedAction::Show
        | LimitsNamedAction::Help
        | LimitsNamedAction::Json
        | LimitsNamedAction::Refresh
        | LimitsNamedAction::Pool => Ok(String::new()),
        LimitsNamedAction::StaySupergrok => match apply_stay_supergrok() {
            Ok(StaySupergrokApply::Applied) => Ok(
                "Stay SuperGrok: next request uses SuperGrok session on the cli-chat-proxy host (session JWT). Exhaust memo cleared. Stock [auth] preferred_method = api_key still pins console."
                    .into(),
            ),
            Ok(StaySupergrokApply::BlockedByPreferredApiKey) => Err(
                "Console is pinned by [auth] preferred_method = api_key. stay-supergrok does not override that stock key."
                    .into(),
            ),
            Err(e) => Err(format!("Could not write stay SuperGrok pin: {e}")),
        },
        LimitsNamedAction::UseConsole => apply_use_console()
            .map(|()| {
                "Use console: next request uses the stored console API key on api.x.ai. The operator asked for this switch. Sidecar pin, not a new [auth] key."
                    .into()
            })
            .map_err(|e| format!("Could not write use-console pin: {e}")),
        LimitsNamedAction::UsePersonal => match apply_use_personal() {
            Ok(IdentityPinApply::Applied) => Ok(with_stored_oauth_account(
                "Use personal SuperGrok: next request uses the personal SuperGrok session JWT on the cli-chat-proxy host. Sidecar pin, not a new [auth] key. Stock [auth] preferred_method = api_key still pins console.",
                xai_grok_shell::auth::SupergrokIdentityPin::Personal,
            )),
            Ok(IdentityPinApply::BlockedByPreferredApiKey) => Err(
                "Console is pinned by [auth] preferred_method = api_key. use-personal does not override that stock key."
                    .into(),
            ),
            Ok(IdentityPinApply::PooledHasNoMainAccount) => {
                Ok(POOLED_MODE_HAS_NO_MAIN_ACCOUNT.into())
            }
            Err(e) => Err(format!("Could not write use-personal pin: {e}")),
        },
        LimitsNamedAction::UseBusiness => match apply_use_business() {
            Ok(IdentityPinApply::Applied) => Ok(with_stored_oauth_account(
                "Use Business SuperGrok: next request uses the Team / Business SuperGrok session JWT on the cli-chat-proxy host. Sidecar pin, not a new [auth] key. Stock [auth] preferred_method = api_key still pins console.",
                xai_grok_shell::auth::SupergrokIdentityPin::Business,
            )),
            Ok(IdentityPinApply::BlockedByPreferredApiKey) => Err(
                "Console is pinned by [auth] preferred_method = api_key. use-business does not override that stock key."
                    .into(),
            ),
            Ok(IdentityPinApply::PooledHasNoMainAccount) => {
                Ok(POOLED_MODE_HAS_NO_MAIN_ACCOUNT.into())
            }
            Err(e) => Err(format!("Could not write use-business pin: {e}")),
        },
        LimitsNamedAction::UseLimits => apply_meter_source(
            xai_grok_shell::auth::limits_pins::MeterSource::Included,
        )
        .map(|()| {
            "Use limits: the next request spends included SuperGrok period limits with the SuperGrok session key."
                .into()
        })
        .map_err(|e| format!("Could not write use-limits: {e}")),
        LimitsNamedAction::Meter(src) => apply_meter_source(src.to_meter_source())
            .map(|()| format!("Meter source pin written: {}.", src.as_word()))
            .map_err(|e| format!("Could not write meter source pin: {e}")),
    }
}

/// Args for `grok limits multipoll`.
#[derive(Clone, Debug, Eq, PartialEq, clap::Args)]
pub struct MultipollArgs {
    /// Number of live samples (default 2; need at least 2 to classify the
    /// included SuperGrok period limits series).
    #[arg(long, default_value_t = 2)]
    pub samples: usize,
    /// Seconds to sleep between sample ends (default 30; matches flat-detector
    /// [`xai_grok_shell::auth::DEFAULT_MIN_WINDOW`]).
    #[arg(long, default_value_t = 30)]
    pub sleep_secs: u64,
    /// Directory for `samples.jsonl` + `summary.json` (created if missing).
    /// Default: `~/.agents/reports/limits-multipoll-<utc>/` when HOME is set,
    /// else under the process temp dir.
    #[arg(long)]
    pub out_dir: Option<PathBuf>,
}

/// `--format toon|json` for `grok-oss limits pool`. Default TOON.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, clap::ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum LimitsPoolFormat {
    #[default]
    Toon,
    Json,
}

/// `grok-oss limits pool [--format toon|json] [--refresh]`.
///
/// Default TOON. `--json` is `--format json`. Without `--refresh`, no network.
/// grok-oss limits output is a client printout, not xAI billing truth. A 100%
/// reading does not mark SuperGrok used up or hop to console.
#[derive(Clone, Debug, Default, Eq, PartialEq, clap::Args)]
pub struct LimitsPoolArgs {
    /// Output format. Default TOON.
    #[arg(long, value_enum, default_value_t = LimitsPoolFormat::Toon)]
    pub format: LimitsPoolFormat,
    /// Alias for `--format json`.
    #[arg(long)]
    pub json: bool,
    /// Poll now. Without this flag, no network.
    #[arg(long)]
    pub refresh: bool,
}

/// Management prepaid/postpaid/usage-series process-cache policy for a product
/// path.
///
/// Pure contract so unit tests lock "explicit collect/open busts / background
/// poll does not" without an app harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagementMeterCachePolicy {
    /// Explicit `grok limits` collect **or** TUI `/limits` open/refresh: clear
    /// prepaid+postpaid+usage-series process caches before Management fetch.
    ForceRefresh,
    /// TUI silent/background `FetchBilling` (turn end, session start, modal
    /// zero-countdown): honor ≤Ns process TTL (do **not** clear).
    HonorProcessTtl,
}

/// Policy for CLI/agent `grok limits` collect (force Management re-fetch).
pub fn management_meter_cache_policy_for_explicit_limits_collect() -> ManagementMeterCachePolicy {
    ManagementMeterCachePolicy::ForceRefresh
}

/// Policy for TUI operator-driven `/limits` open (slash, status click, or
/// in-TUI `/limits --json`). Same force class as CLI collect.
pub fn management_meter_cache_policy_for_explicit_limits_open() -> ManagementMeterCachePolicy {
    ManagementMeterCachePolicy::ForceRefresh
}

/// Policy for TUI background / silent `FetchBilling` Management prepaid path.
///
/// Must stay [`HonorProcessTtl`]: polls must **not** call
/// `clear_console_team_billing_meter_caches`.
pub fn management_meter_cache_policy_for_background_billing_poll() -> ManagementMeterCachePolicy {
    ManagementMeterCachePolicy::HonorProcessTtl
}

/// Whether product should clear Management prepaid+postpaid+usage-series
/// process caches.
///
/// True only for [`ManagementMeterCachePolicy::ForceRefresh`] when a management
/// key is present. Background HonorProcessTtl never clears.
pub fn should_clear_management_meter_caches(
    policy: ManagementMeterCachePolicy,
    has_management_key: bool,
) -> bool {
    has_management_key && policy == ManagementMeterCachePolicy::ForceRefresh
}

/// Whether TUI explicit `/limits` open should queue silent `FetchBilling`.
///
/// With a management key, always queue so force-bust is followed by live
/// prepaid (+ postpaid into process cache). Also when dual SuperGrok sibling
/// included rows are still empty. Do **not** use this for background polls.
pub fn should_queue_silent_billing_on_explicit_limits(
    has_management_key: bool,
    needs_sibling_billing: bool,
) -> bool {
    has_management_key || needs_sibling_billing
}

/// Whether a billing fetch path should live-call Management postpaid preview
/// (result lands in process cache; TTL honored unless caches were cleared).
///
/// Explicit `/limits` clears first when key present, so this becomes a true
/// live fetch. Background polls reuse warm cache within TTL.
pub fn should_live_fetch_console_team_postpaid_with_billing(has_management_key: bool) -> bool {
    has_management_key
}

/// Whether a billing fetch path should live-call Management usage series
/// (POST analytics; result lands in process cache; TTL honored unless caches
/// were cleared).
///
/// Same gate as postpaid: management key present. Background `FetchBilling`
/// and TUI `/limits` silent refresh both use this so series is not CLI-only.
/// Does **not** invent unbounded spam: shell honors the 60s process TTL.
pub fn should_live_fetch_console_team_usage_series_with_billing(has_management_key: bool) -> bool {
    has_management_key
}

/// JSON schema version for `grok limits --json`.
pub const SCHEMA_VERSION: &str = "1";

/// Machine-readable limits report (no secrets).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LimitsCliReport {
    pub schema_version: &'static str,
    /// `supergrok_session` or `console_key` — next-request / live sampling principal.
    pub live_sampling: &'static str,
    /// Full live line (matches `/limits` human copy).
    pub live_sampling_label: String,
    /// SuperGrok principal role when live is SuperGrok and known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_principal_role: Option<String>,
    /// Active spend driver. Included SuperGrok period limits come first (Design A).
    ///
    /// Wire: `supergrok_free_period` | `supergrok_extras` | `console_key`.
    /// Distinct from [`Self::live_sampling`] when the SuperGrok session is live
    /// but included SuperGrok period limits are full and SuperGrok dollar credits
    /// drive after-burner.
    pub active_driver: &'static str,
    /// Human label for the active driver (matches `/limits` **Active:** line,
    /// including a `meter_source` pin when one is set). grok-oss limits JSON
    /// is a client printout, not xAI billing truth.
    pub active_driver_label: String,
    /// Always true. grok-oss limits JSON is a client printout, not grok.com
    /// Usage and not xAI billing truth. Combined remaining is not Usage.
    pub printout_not_billing_truth: bool,
    /// Same named words as TUI `/limits`: stay-supergrok, use-console, use-personal, use-business, meter, refresh.
    pub named_commands: &'static [&'static str],
    pub supergrok: SuperGrokCliSection,
    pub console: ConsoleCliSection,
    /// True when process + durable SuperGrok included poll history shows
    /// included SuperGrok period limits % flat across a multi-poll window
    /// (at least 2 polls, at least 30s wall by default). Ticket / multipoll
    /// evidence for an unproven debit of those limits.
    /// Does **not** invent a higher included percent; measurement only.
    pub flat_poll_unproven_debit: bool,
    /// True when every sample in the flat window carried Grok Build product %.
    /// Only meaningful when [`Self::flat_poll_unproven_debit`] is true.
    pub flat_poll_observed_build: bool,
    /// True when every sample in the flat window carried SuperGrok dollar credits.
    /// Only meaningful when [`Self::flat_poll_unproven_debit`] is true.
    pub flat_poll_observed_dollar_credits: bool,
    /// Non-secret warnings (fetch failures, no auth, …).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Stored SuperGrok logins and console key fingerprints (no secrets).
    pub discovered_identities: DiscoveredIdentities,
}

/// Active spend driver from a `/limits` snapshot (same Design A logic as status).
///
/// Uses the primary included SuperGrok period limits % and SuperGrok dollar credits when live
/// is SuperGrok. Console live always returns console key. Team prepaid remaining
/// and team Grok Build settlement are never the `activeDriver` label here
/// (intent chrome only; settlement honesty notes name those meters separately).
pub fn active_spend_driver_from_snapshot(snap: &LimitsSnapshot) -> ActiveSpendDriver {
    let dollar_credits_cents = snap
        .primary
        .dollar_credits
        .as_ref()
        .map(|d| d.balance_cents);
    let (included_known, included_pct) = chrome_included_from_limits_snapshot(snap);
    active_spend_driver(
        snap.live_identity,
        included_known,
        included_pct,
        dollar_credits_cents,
    )
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SuperGrokCliSection {
    pub principals: Vec<PrincipalCliMeter>,
    pub shared_unified_pool: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PrincipalCliMeter {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Included allowance used percent (0–100+), when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub included_used_pct: Option<f64>,
    /// Floored remaining % of included pool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub included_remaining_pct: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_label: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_reset: Option<String>,
    /// SuperGrok dollar credits remaining (USD), when observed and positive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dollar_credits_usd: Option<f64>,
    /// False when only included was polled (sibling) — SuperGrok dollar credits not claimed empty.
    pub dollar_credits_observed: bool,
    /// Grok Build product usage % from wire `productUsage` when present.
    /// Distinct from top-level `includedUsedPct` (account-level included %).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grok_build_usage_pct: Option<f64>,
    /// True when this principal's JWT polled credits successfully.
    /// False when poll failed or the included-period row was only shared-pool fill.
    pub poll_succeeded: bool,
    /// Included SuperGrok period limits % provenance:
    /// `live_poll` | `process_cache` | `shared_pool_fill`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub included_source: Option<&'static str>,
    /// Short poll fail class when known (`auth`, `network`, `other`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_error_class: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleCliSection {
    /// Inference console / Business API key on file or env.
    pub key_available: bool,
    /// Live sampling is currently the console key.
    pub is_live: bool,
    /// `isLive` is sampler identity. It is not proof that credits are unused.
    pub is_live_meaning: &'static str,
    /// Console team prepaid remaining USD when Management meter known
    /// (`GET …/prepaid/balance` `total.val` abs). Not a fetch of the
    /// console.x.ai Billing Credits card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_prepaid_usd: Option<f64>,
    /// Billing Credits card wire: `not_fetched` | `fetched` | `error`.
    /// Never filled from `teamPrepaidUsd` or SuperGrok `prepaidBalance.val`.
    pub billing_credits_card: &'static str,
    /// USD only when a documented JSON field for that card is fetched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing_credits_usd: Option<f64>,
    /// Honest gap when team prepaid dollars unknown (snake-ish display key).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_prepaid_gap: Option<&'static str>,
    /// Team postpaid invoice period total USD (Management preview). Distinct
    /// from [`Self::team_prepaid_usd`] and SuperGrok dollar credits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_postpaid_period_total_usd: Option<f64>,
    /// OAuth / Grok Build class spend USD on the postpaid invoice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_postpaid_oauth_class_usd: Option<f64>,
    /// API / ApiKey class spend USD on the postpaid invoice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_postpaid_api_class_usd: Option<f64>,
    /// Postpaid preview `defaultCredits` USD. Not Credits remaining.
    /// Not the prepaid wallet ([`Self::team_prepaid_usd`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_default_credits_usd: Option<f64>,
    /// Default credits issued on this invoice preview, USD, when
    /// `coreInvoice.defaultCreditsIssued` was present. Not the granted share
    /// of dashboard Credits remaining. Omitted when the issued amount was
    /// not in the preview.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_default_credits_issued_usd: Option<f64>,
    /// Honest gap when postpaid preview unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_postpaid_gap: Option<&'static str>,
    /// Management usage series OAuth / Grok Build class USD over the day window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_usage_series_oauth_class_usd: Option<f64>,
    /// Management usage series API-key class USD over the day window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_usage_series_api_class_usd: Option<f64>,
    /// Management usage series window start (`YYYY-MM-DD HH:MM:SS`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_usage_series_start_time: Option<String>,
    /// Management usage series window end (`YYYY-MM-DD HH:MM:SS`, exclusive).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_usage_series_end_time: Option<String>,
}

/// Sidecar pins that sampler reconstruct honors (`stay-supergrok` /
/// `use-console`). Stock `[auth] preferred_method = "api_key"` is a separate
/// `preferred_console_primary` flag and still wins.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LiveSamplingOperatorPins {
    /// `/limits stay-supergrok` / `grok-oss limits stay-supergrok`.
    pub stay_supergrok: bool,
    /// `/limits use-console` / `grok-oss limits use-console`. The operator
    /// asked for the console key; this is not a printout hop.
    pub use_console: bool,
}

impl LiveSamplingOperatorPins {
    /// Load stay SuperGrok / use-console from `$GROK_HOME/limits_pins.json`.
    pub fn from_sidecar() -> Self {
        let pins = xai_grok_shell::auth::limits_pins::load_limits_pins();
        Self {
            stay_supergrok: pins.stay_supergrok,
            use_console: pins.use_console,
        }
    }
}

/// Client included-% printout must not hop `liveSampling` to console.
///
/// A client 100% / remaining 0 printout is not an exhaust memo. Collect
/// predict still fails open: this flag is not operator `use-console`. Real
/// HTTP 402 hop is sampler-side.
pub fn session_out_of_allowance_for_live_sampling_predict(
    exhaust_memo_with_console_ready: bool,
    _client_included_printout_full: bool,
) -> bool {
    exhaust_memo_with_console_ready
}

/// Predict which identity the next first-party sample would burn (read-only).
///
/// Does **not** mutate hop / exhaust state. Mirrors reconstruct:
/// stock console-primary pin, then stay SuperGrok, then operator use-console,
/// else SuperGrok session when present. `session_out_of_allowance` is a
/// printout / exhaust flag and must not invent ConsoleKey here.
pub fn predict_live_sampling(
    session_present: bool,
    console_present: bool,
    preferred_console_primary: bool,
    session_out_of_allowance: bool,
    pins: LiveSamplingOperatorPins,
) -> SamplingIdentityKind {
    match (session_present, console_present) {
        (false, true) => SamplingIdentityKind::ConsoleKey,
        (true, false) => SamplingIdentityKind::SuperGrokSession,
        (false, false) => SamplingIdentityKind::SuperGrokSession,
        (true, true) => {
            if preferred_console_primary {
                SamplingIdentityKind::ConsoleKey
            } else if pins.stay_supergrok {
                SamplingIdentityKind::SuperGrokSession
            } else if pins.use_console {
                SamplingIdentityKind::ConsoleKey
            } else {
                // Fail-open: printout / exhaust is not operator use-console.
                let _ = session_out_of_allowance;
                SamplingIdentityKind::SuperGrokSession
            }
        }
    }
}

/// Live sampling wire value for JSON (`supergrok_session` | `console_key`).
pub fn live_sampling_wire(kind: SamplingIdentityKind) -> &'static str {
    match kind {
        SamplingIdentityKind::SuperGrokSession => "supergrok_session",
        SamplingIdentityKind::ConsoleKey => "console_key",
    }
}

/// Gap wire value for JSON (stable, no spaces).
pub fn prepaid_gap_wire(gap: ConsoleTeamPrepaidGap) -> &'static str {
    match gap {
        ConsoleTeamPrepaidGap::MissingManagementKey => "no_management_key",
        ConsoleTeamPrepaidGap::MissingTeamId => "no_management_team_id",
        ConsoleTeamPrepaidGap::Loading => "loading_team_prepaid",
        ConsoleTeamPrepaidGap::Unavailable => "team_prepaid_unavailable",
    }
}

/// Postpaid gap wire value for JSON (stable, no spaces).
pub fn postpaid_gap_wire(gap: ConsoleTeamPostpaidGap) -> &'static str {
    gap.as_wire()
}

/// Build CLI report + `/limits`-style snapshot from hermetic parts (no I/O).
pub fn build_limits_cli_from_parts(
    live: SamplingIdentityKind,
    live_role: Option<&str>,
    principals: &[PrincipalLimitsInput],
    console_key_available: bool,
    console_prepaid_cents: Option<i64>,
    console_prepaid_gap: ConsoleTeamPrepaidGap,
    notes: Vec<String>,
) -> (LimitsCliReport, LimitsSnapshot) {
    build_limits_cli_from_parts_with_postpaid(
        live,
        live_role,
        principals,
        console_key_available,
        console_prepaid_cents,
        console_prepaid_gap,
        None,
        ConsoleTeamPostpaidGap::MissingManagementKey,
        notes,
    )
}

/// Same as [`build_limits_cli_from_parts`] with optional Management postpaid preview.
pub fn build_limits_cli_from_parts_with_postpaid(
    live: SamplingIdentityKind,
    live_role: Option<&str>,
    principals: &[PrincipalLimitsInput],
    console_key_available: bool,
    console_prepaid_cents: Option<i64>,
    console_prepaid_gap: ConsoleTeamPrepaidGap,
    console_postpaid: Option<ConsoleTeamPostpaidMeter>,
    console_postpaid_gap: ConsoleTeamPostpaidGap,
    notes: Vec<String>,
) -> (LimitsCliReport, LimitsSnapshot) {
    let snap = if principals.is_empty() {
        LimitsSnapshot::from_billing(None, None, live)
    } else if principals.len() == 1 {
        let p = principals.first().expect("index out of bounds");
        let mut s = LimitsSnapshot::from_billing(p.balance.as_ref(), p.autotopup.as_ref(), live);
        if !live.is_console() {
            s.live_principal_label = live_role
                .map(str::to_owned)
                .or_else(|| p.role_label.clone());
        }
        s
    } else {
        LimitsSnapshot::from_principals(principals, live, live_role)
    };
    // Single-slot `from_billing` labels the section "SuperGrok"; refresh
    // the discovered role from `live_principal_label` after that write.
    let snap = snap
        .with_console_balance_cents(console_prepaid_cents)
        .with_console_prepaid_gap(console_prepaid_gap)
        .with_console_postpaid(console_postpaid)
        .with_console_postpaid_gap(console_postpaid_gap)
        .with_console_key_available(console_key_available || live.is_console())
        .infer_discovered_identities_from_slots();
    // Flat-poll honesty from process S1 history (defaults false when cold).
    let snap = attach_flat_poll_from_history(snap);

    let report = report_from_snapshot(&snap, notes);
    (report, snap)
}

/// Set flat-poll honesty flags from process poll history (not test-only).
///
/// Product path for `/limits` and `limits --json`. History empty → flags stay
/// false. Does not invent inference counters. Observed Build / SuperGrok
/// dollar credits flags come from the same series so honesty copy does not
/// overclaim.
pub fn attach_flat_poll_from_history(snap: LimitsSnapshot) -> LimitsSnapshot {
    let ev = xai_grok_shell::auth::flat_poll_evidence_from_history();
    snap.with_flat_poll_unproven_debit(ev.unproven)
        .with_flat_poll_observed_meters(ev.observed_build, ev.observed_dollar_credits)
}

/// Build a machine-readable CLI report from a `/limits` snapshot (no I/O).
///
/// Used by `grok limits --json` and in-TUI `/limits --json` (scrollback dump).
/// No `meter_source` pin: Design A spend-order chrome. Tests stay hermetic
/// (they do not read the operator sidecar).
pub fn report_from_snapshot(snap: &LimitsSnapshot, notes: Vec<String>) -> LimitsCliReport {
    report_from_snapshot_with_meter_source(snap, notes, None)
}

fn current_billing_credits_usd(
    stored_usd: Option<f64>,
    newer_live_or_operator_usd: Option<f64>,
    documented_billing_credits_field_usd: Option<f64>,
) -> Option<f64> {
    if let Some(named) = documented_billing_credits_field_usd {
        return Some(named);
    }
    let _ = (stored_usd, newer_live_or_operator_usd);
    None
}

fn prefer_live_documented_usd_over_stored(
    stored_usd: Option<f64>,
    live_documented_usd: Option<f64>,
) -> Option<f64> {
    match (stored_usd, live_documented_usd) {
        (_, Some(live)) => Some(live),
        (stored, None) => stored,
    }
}

fn billing_credits_cents_from_core_invoice_prepaid_remaining(
    prepaid_credits_val: &str,
    prepaid_credits_used_val: &str,
) -> Option<i64> {
    fn parse_usd_cents_abs(val: &str) -> Option<i64> {
        let n: i64 = val.trim().parse().ok()?;
        Some(n.saturating_abs())
    }
    let prepaid = parse_usd_cents_abs(prepaid_credits_val)?;
    let used = parse_usd_cents_abs(prepaid_credits_used_val)?;
    Some(prepaid.saturating_sub(used))
}

fn views_billing_card_from_wire(wire: &str) -> crate::views::limits_snapshot::BillingCreditsCard {
    use crate::views::limits_snapshot::BillingCreditsCard;
    match wire {
        "fetched" => BillingCreditsCard::Fetched,
        "error" => BillingCreditsCard::Error,
        _ => BillingCreditsCard::NotFetched,
    }
}

/// Drop Billing Credits card notes that do not match the card state on `snap`.
///
/// `collect_limits_report` stores honesty notes before the card is attached.
/// A later fetched or error state must not keep the sentence that grok-oss
/// did not parse the Billing Credits card. One card note only.
fn drop_stale_billing_credits_card_notes(
    notes: &mut Vec<String>,
    card: crate::views::limits_snapshot::BillingCreditsCard,
) {
    use crate::views::limits_honesty::{
        NOTE_BILLING_CREDITS_CARD_FETCH_FAILED, NOTE_BILLING_CREDITS_CARD_FETCHED,
        NOTE_BILLING_CREDITS_CARD_NOT_FETCHED,
    };
    notes.retain(|note| {
        let kind = if note.as_str() == NOTE_BILLING_CREDITS_CARD_NOT_FETCHED
            || note.contains("grok-oss did not parse the")
        {
            Some(crate::views::limits_snapshot::BillingCreditsCard::NotFetched)
        } else if note.as_str() == NOTE_BILLING_CREDITS_CARD_FETCHED {
            Some(crate::views::limits_snapshot::BillingCreditsCard::Fetched)
        } else if note.as_str() == NOTE_BILLING_CREDITS_CARD_FETCH_FAILED {
            Some(crate::views::limits_snapshot::BillingCreditsCard::Error)
        } else {
            None
        };
        match kind {
            Some(kind) => kind == card,
            None => true,
        }
    });
}

/// Same as [`report_from_snapshot`], with JSON `active_driver_label` honoring
/// the same `meter_source` pin as human CLI and TUI **Active:**.
///
/// Wire `active_driver` stays Design A spend-order. Combined is only when
/// remaining is across distinct SuperGrok identities. grok-oss limits JSON
/// is a client printout, not xAI billing truth. Do not invent remaining. Do
/// not call any pool used up.
pub fn report_from_snapshot_with_meter_source(
    snap: &LimitsSnapshot,
    notes: Vec<String>,
    meter_source: Option<xai_grok_shell::auth::limits_pins::MeterSource>,
) -> LimitsCliReport {
    let role_from_label = |label: &str| -> Option<String> {
        label
            .strip_prefix("SuperGrok (")
            .and_then(|s| s.strip_suffix(')'))
            .map(str::to_owned)
    };
    let mut principals = vec![principal_cli(
        &snap.primary,
        role_from_label(&snap.primary.label).or_else(|| snap.live_principal_label.clone()),
    )];
    for extra in &snap.extra_principals {
        principals.push(principal_cli(extra, role_from_label(&extra.label)));
    }

    // Slice 3: machine-readable notes get the same honesty phrases as human
    // `/limits` body (dedupe if a collector already pushed the same text).
    // Dual poll fail + shared-pool fill lines match human format_limits_detail.
    let mut notes = notes;
    drop_stale_billing_credits_card_notes(&mut notes, snap.console.billing_credits_card);
    for honesty in crate::views::limits_snapshot::dual_poll_honesty_notes_for_snapshot(snap) {
        if !notes.iter().any(|n| n == &honesty) {
            notes.push(honesty);
        }
    }
    for honesty in honesty_notes_for_snapshot(snap) {
        if !notes.iter().any(|n| n == &honesty) {
            notes.push(honesty);
        }
    }

    let driver = active_spend_driver_from_snapshot(snap);
    LimitsCliReport {
        schema_version: SCHEMA_VERSION,
        live_sampling: live_sampling_wire(snap.live_identity),
        live_sampling_label: snap.live_sampling_line(),
        live_principal_role: snap.live_principal_label.clone(),
        active_driver: driver.as_wire(),
        active_driver_label: active_driver_line_for_snapshot_with_meter_source(snap, meter_source),
        printout_not_billing_truth: true,
        named_commands: crate::views::limits_honesty::LIMITS_NAMED_COMMANDS,
        flat_poll_unproven_debit: snap.flat_poll_unproven_debit,
        flat_poll_observed_build: snap.flat_poll_observed_build,
        flat_poll_observed_dollar_credits: snap.flat_poll_observed_dollar_credits,
        supergrok: SuperGrokCliSection {
            principals,
            shared_unified_pool: snap.shared_unified_supergrok_pool,
        },
        discovered_identities: snap.discovered_identities.clone(),
        console: ConsoleCliSection {
            key_available: snap.console.key_available,
            is_live: snap.console.is_live,
            is_live_meaning: crate::views::limits_honesty::CONSOLE_IS_LIVE_MEANING,
            team_prepaid_usd: snap.console.balance_cents.map(|c| c.abs() as f64 / 100.0),
            billing_credits_card: snap.console.billing_credits_card.as_wire(),
            billing_credits_usd: current_billing_credits_usd(
                None,
                None,
                match snap.console.billing_credits_card {
                    crate::views::limits_snapshot::BillingCreditsCard::Fetched => snap
                        .console
                        .billing_credits_cents
                        .map(|c| c.abs() as f64 / 100.0),
                    _ => None,
                },
            ),
            team_prepaid_gap: if snap.console.balance_cents.is_some() {
                None
            } else {
                Some(prepaid_gap_wire(snap.console.prepaid_gap))
            },
            team_postpaid_period_total_usd: snap
                .console
                .postpaid
                .as_ref()
                .map(|p| p.period_total_cents.abs() as f64 / 100.0),
            team_postpaid_oauth_class_usd: snap
                .console
                .postpaid
                .as_ref()
                .map(|p| p.oauth_class_cents.abs() as f64 / 100.0),
            team_postpaid_api_class_usd: snap
                .console
                .postpaid
                .as_ref()
                .map(|p| p.api_class_cents.abs() as f64 / 100.0),
            team_default_credits_usd: snap
                .console
                .postpaid
                .as_ref()
                .and_then(|p| p.default_credits_cents.map(|c| c.abs() as f64 / 100.0)),
            team_default_credits_issued_usd: snap.console.postpaid.as_ref().and_then(|p| {
                p.default_credits_issued_cents
                    .map(|c| c.abs() as f64 / 100.0)
            }),
            team_postpaid_gap: if snap.console.postpaid.is_some() {
                None
            } else {
                Some(postpaid_gap_wire(snap.console.postpaid_gap))
            },
            team_usage_series_oauth_class_usd: snap
                .console
                .usage_series
                .as_ref()
                .map(|s| s.oauth_class_usd),
            team_usage_series_api_class_usd: snap
                .console
                .usage_series
                .as_ref()
                .map(|s| s.api_class_usd),
            team_usage_series_start_time: snap
                .console
                .usage_series
                .as_ref()
                .map(|s| s.start_time.clone()),
            team_usage_series_end_time: snap
                .console
                .usage_series
                .as_ref()
                .map(|s| s.end_time.clone()),
        },
        notes,
    }
}

fn principal_cli(
    p: &crate::views::limits_snapshot::PrincipalLimitsSlot,
    role: Option<String>,
) -> PrincipalCliMeter {
    PrincipalCliMeter {
        label: p.label.clone(),
        role,
        included_used_pct: p.included.as_ref().map(|i| i.used_pct),
        included_remaining_pct: p.included.as_ref().map(|i| i.remaining_pct_floored()),
        period_label: p.included.as_ref().map(|i| i.period_label),
        next_reset: p
            .included
            .as_ref()
            .and_then(|i| i.next_reset_display.clone()),
        dollar_credits_usd: p
            .dollar_credits
            .as_ref()
            .map(|d| d.balance_cents.abs() as f64 / 100.0),
        dollar_credits_observed: p.dollar_credits_observed,
        // From snapshot (CreditBalance after FetchBilling / live collect).
        // Live CLI collect may also `apply_grok_build_usage_pcts` by index.
        grok_build_usage_pct: p.grok_build_usage_pct,
        poll_succeeded: p.poll_succeeded,
        included_source: p.included_source.as_wire(),
        poll_error_class: p.poll_error_class,
    }
}

/// Attach Grok Build `productUsage` % onto CLI principals by index order.
///
/// Hermetic helper for `grok limits --json` after a live credits poll, and for
/// tests. In-TUI `/limits --json` prefers values already on the snapshot from
/// cached [`CreditBalance::grok_build_usage_pct`] (set when FetchBilling saw
/// productUsage). Does not invent percents: only copies from `build_pcts_by_index`.
pub fn apply_grok_build_usage_pcts(
    report: &mut LimitsCliReport,
    build_pcts_by_index: &[Option<f64>],
) {
    for (i, pct) in build_pcts_by_index.iter().enumerate() {
        if let (Some(p), Some(pct)) = (report.supergrok.principals.get_mut(i), pct) {
            p.grok_build_usage_pct = Some(*pct);
        }
    }
}

/// Human multi-line body (same shape as in-TUI `/limits` detail).
pub fn format_limits_human(snap: &LimitsSnapshot, notes: &[String]) -> String {
    format_limits_human_with_meter_source(snap, notes, None)
}

/// Human `/limits` body with a named meter-source pin on the **Active:** line.
pub fn format_limits_human_with_meter_source(
    snap: &LimitsSnapshot,
    notes: &[String],
    meter_source: Option<xai_grok_shell::auth::limits_pins::MeterSource>,
) -> String {
    let mut out = format_limits_detail_with_meter_source(snap, meter_source);
    // Honesty notes already appear in the body via format_limits_detail;
    // skip duplicates when also present in the CLI notes list (JSON still
    // keeps them for machine consumers).
    let extra: Vec<&str> = notes
        .iter()
        .map(String::as_str)
        .filter(|n| !out.contains(n))
        .collect();
    if !extra.is_empty() {
        out.push_str("\n\nNotes:\n");
        for n in extra {
            out.push_str("  - ");
            out.push_str(n);
            out.push('\n');
        }
    }
    // Ensure trailing newline for shell friendliness.
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Pretty-print the CLI JSON report (same shape as `grok limits --json`).
pub fn format_limits_json_pretty(report: &LimitsCliReport) -> Result<String> {
    let mut s = serde_json::to_string_pretty(report)?;
    if !s.ends_with('\n') {
        s.push('\n');
    }
    Ok(s)
}

/// Write report as JSON or human text.
pub fn write_limits_output(
    report: &LimitsCliReport,
    snap: &LimitsSnapshot,
    json: bool,
    writer: &mut impl Write,
) -> Result<()> {
    if json {
        writer.write_all(format_limits_json_pretty(report)?.as_bytes())?;
    } else {
        write!(
            writer,
            "{}",
            format_limits_human_with_meter_source(
                snap,
                &report.notes,
                xai_grok_shell::auth::limits_pins::load_limits_pins().meter_source,
            )
        )?;
    }
    Ok(())
}

fn postpaid_meter_from_snapshot(
    m: &xai_grok_shell::auth::LimitsSnapshotManagement,
) -> Option<ConsoleTeamPostpaidMeter> {
    let team = m.team_id.as_deref().filter(|s| !s.is_empty())?;
    let period_total_cents = m.postpaid_period_total_cents?;
    Some(ConsoleTeamPostpaidMeter::from_preview(
        &xai_grok_shell::auth::ConsoleTeamPostpaidPreview {
            team_id: team.to_owned(),
            period_total_cents,
            oauth_class_cents: m.postpaid_oauth_class_cents.unwrap_or(0),
            api_class_cents: m.postpaid_api_class_cents.unwrap_or(0),
            other_class_cents: m.postpaid_other_class_cents.unwrap_or(0),
            default_credits_cents: m.postpaid_default_credits_cents,
            default_credits_issued_cents: m.postpaid_default_credits_issued_cents,
            billing_cycle_year: m.postpaid_billing_cycle_year,
            billing_cycle_month: m.postpaid_billing_cycle_month,
            billing_credits_remaining_cents: m.billing_credits_cents,
        },
    ))
}

fn usage_series_from_snapshot(
    m: &xai_grok_shell::auth::LimitsSnapshotManagement,
) -> Option<ConsoleTeamUsageSeriesSummary> {
    let team = m.team_id.as_deref().filter(|s| !s.is_empty())?;
    let start = m.usage_series_start.clone()?;
    let end = m.usage_series_end.clone()?;
    Some(ConsoleTeamUsageSeriesSummary::from_series(
        &xai_grok_shell::auth::ConsoleTeamUsageSeries {
            team_id: team.to_owned(),
            start_time: start,
            end_time: end,
            timezone: m
                .usage_series_timezone
                .clone()
                .unwrap_or_else(|| "Etc/GMT".into()),
            rows: Vec::new(),
            oauth_class_usd: m.usage_series_oauth_usd.unwrap_or(0.0),
            api_class_usd: m.usage_series_api_usd.unwrap_or(0.0),
            other_class_usd: m.usage_series_other_usd.unwrap_or(0.0),
            limit_reached: m.usage_series_limit_reached.unwrap_or(false),
        },
    ))
}

/// Map a hub snapshot identity into pager [`CreditBalance`] (no secrets).
fn credit_balance_from_snapshot_identity(
    row: &xai_grok_shell::auth::LimitsSnapshotIdentity,
) -> CreditBalance {
    let included_usage_known = row.usage_pct.is_some();
    let usage_pct = row.usage_pct.unwrap_or(0.0).clamp(0.0, 100.0);
    let period_end_at = row.period_end.as_ref().and_then(|s| s.parse().ok());
    let period_end_display = period_end_at.map(|dt: jiff::Timestamp| {
        dt.to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%B %-d, %H:%M")
            .to_string()
    });
    CreditBalance {
        usage_pct,
        effective_usage_pct: usage_pct,
        period_end_display,
        period_end_at,
        pay_as_you_go: false,
        on_demand_cap_cents: None,
        on_demand_used_cents: Some(0),
        prepaid_balance_cents: row.dollar_credits_cents,
        period_type: row.period_type.clone(),
        is_unified_billing_user: row.is_unified_billing_user,
        grok_build_usage_pct: row.grok_build_usage_pct,
        included_usage_known,
    }
}

/// Map shell billing config into pager [`CreditBalance`] (shared fields only).
pub fn credit_balance_from_billing_config(
    c: &xai_grok_shell::extensions::billing::BillingConfig,
) -> CreditBalance {
    let limit = c.monthly_limit.as_ref().map(|v| v.val).unwrap_or(0);
    let used = c.used.as_ref().map(|v| v.val).unwrap_or(0);
    let has_credit_pct = c.credit_usage_percent.is_some();
    let (included_opt, _) = xai_grok_shell::extensions::billing::included_usage_and_period_end(c);
    let included_usage_known = included_opt.is_some();
    let usage_pct = included_opt.map(|pct| pct.clamp(0.0, 100.0)).unwrap_or(0.0);
    let period_end_raw = c
        .current_period
        .as_ref()
        .and_then(|p| p.end.clone())
        .or_else(|| c.billing_period_end.clone());
    let period_end_at = period_end_raw.as_ref().and_then(|s| s.parse().ok());
    let period_end_display = period_end_at.map(|dt: jiff::Timestamp| {
        dt.to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%B %-d, %H:%M")
            .to_string()
    });
    let on_demand_val = c.on_demand_cap.as_ref().map(|v| v.val).unwrap_or(0);
    let pay_as_you_go = on_demand_val > 0;
    let on_demand_cap_cents = if on_demand_val > 0 {
        Some(on_demand_val)
    } else {
        None
    };
    let on_demand_used_cents = c
        .on_demand_used
        .as_ref()
        .map(|v| v.val)
        .unwrap_or_else(|| (used - limit).max(0));
    let effective_usage_pct = if !included_usage_known {
        0.0
    } else if on_demand_val > 0 {
        if usage_pct >= 100.0 {
            (on_demand_used_cents as f64 / on_demand_val as f64 * 100.0).min(100.0)
        } else if has_credit_pct {
            usage_pct
        } else {
            let total_budget = limit + on_demand_val;
            if total_budget > 0 {
                (used as f64 / total_budget as f64 * 100.0).min(100.0)
            } else {
                0.0
            }
        }
    } else {
        usage_pct
    };
    let period_type = c
        .current_period
        .as_ref()
        .and_then(|p| p.period_type.clone());
    CreditBalance {
        usage_pct,
        effective_usage_pct,
        period_end_display,
        period_end_at,
        pay_as_you_go,
        on_demand_cap_cents,
        on_demand_used_cents: Some(on_demand_used_cents),
        prepaid_balance_cents: c.prepaid_balance.as_ref().map(|v| v.val),
        period_type,
        is_unified_billing_user: c.is_unified_billing_user,
        grok_build_usage_pct: xai_grok_shell::extensions::billing::grok_build_usage_percent(c),
        included_usage_known,
    }
}

/// Collect live principal + meters (network + disk). Safe for agent shell use.
pub async fn collect_limits_report() -> Result<(LimitsCliReport, LimitsSnapshot)> {
    let grok_home = xai_grok_shell::util::grok_home::grok_home();
    collect_limits_report_at(&grok_home).await
}

async fn collect_limits_report_at(grok_home: &Path) -> Result<(LimitsCliReport, LimitsSnapshot)> {
    let mut notes: Vec<String> = Vec::new();

    // Config (disk): preferred method + proxy base for SuperGrok billing.
    let (preferred_console_primary, proxy_base) =
        match xai_grok_shell::config::load_effective_config_disk_only() {
            Ok(raw) => match xai_grok_shell::agent::config::Config::new_from_toml_cfg(&raw) {
                Ok(cfg) => {
                    let preferred = cfg.grok_com_config.preferred_method;
                    let console_primary =
                        xai_grok_shell::auth::preferred_is_console_primary(preferred);
                    (console_primary, cfg.endpoints.proxy_url())
                }
                Err(e) => {
                    notes.push(format!("config parse warning: {e}"));
                    (
                        false,
                        xai_grok_shell::agent::config::EndpointsConfig::default().proxy_url(),
                    )
                }
            },
            Err(e) => {
                notes.push(format!("config load warning: {e}"));
                (
                    false,
                    xai_grok_shell::agent::config::EndpointsConfig::default().proxy_url(),
                )
            }
        };

    let dual = xai_grok_shell::auth::collect_dual_auth_status(grok_home);
    let session_present = dual.session_present;
    let console_present = dual.console_key_paths_present();
    let console_key_available = console_present;

    // SuperGrok credits via the file lock snapshot hub. Explicit collect is
    // ForceRefresh: this process fetches once if it holds exclusive file lock,
    // otherwise waits on the leader and reuses that snapshot.
    let targets = xai_grok_shell::auth::load_supergrok_billing_poll_targets(grok_home);
    let active_id = xai_grok_shell::auth::active_supergrok_identity_id(grok_home);
    let listings = xai_grok_shell::auth::read_auth_json(&grok_home.join("auth.json"))
        .map(|map| xai_grok_shell::auth::list_supergrok_principal_listings(&map))
        .unwrap_or_default();

    // identity_id → balance from hub snapshot (leader HTTP or follower file).
    // Process included cache only (ranking helpers); do **not** mark exhaust
    // memos here — CLI is a read-only report path, not hop policy.
    let mut balances: std::collections::BTreeMap<String, CreditBalance> =
        std::collections::BTreeMap::new();
    // identity_id → Grok Build productUsage % when present on wire.
    let mut build_usage: std::collections::BTreeMap<String, f64> =
        std::collections::BTreeMap::new();
    let mut active_included_full = false;

    let now_ms = xai_grok_shell::auth::limits_snapshot_hub::now_unix_ms();
    let home_for_fetch = grok_home.to_path_buf();
    let proxy_for_fetch = proxy_base.clone();
    let (hub_role, hub_doc) =
        xai_grok_shell::extensions::billing::collect_billing_via_snapshot_hub(
            grok_home,
            xai_grok_shell::auth::LimitsSnapshotMode::ForceRefresh,
            now_ms,
            || {
                let home_for_fetch = home_for_fetch.clone();
                let proxy_for_fetch = proxy_for_fetch.clone();
                async move {
                    if should_clear_management_meter_caches(
                        management_meter_cache_policy_for_explicit_limits_collect(),
                        xai_grok_shell::auth::resolve_management_api_key_default().is_some(),
                    ) {
                        xai_grok_shell::auth::clear_console_team_billing_meter_caches();
                    }
                    xai_grok_shell::extensions::billing::fetch_supergrok_credits_snapshot_document(
                        &home_for_fetch,
                        &proxy_for_fetch,
                        None,
                        None,
                        None,
                    )
                    .await
                }
            },
        )
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    let _ = hub_role;

    for row in &hub_doc.identities {
        if row.poll_outcome == xai_grok_shell::auth::POLL_OUTCOME_OK {
            if let Some(pct) = row.usage_pct {
                if active_id.as_deref() == Some(row.identity_id.as_str()) && pct >= 100.0 {
                    active_included_full = true;
                }
            }
            if let Some(build_pct) = row.grok_build_usage_pct {
                build_usage.insert(row.identity_id.clone(), build_pct);
            }
            if row.usage_pct.is_some() || row.dollar_credits_cents.is_some() {
                balances.insert(
                    row.identity_id.clone(),
                    credit_balance_from_snapshot_identity(row),
                );
            } else {
                notes.push(format!(
                    "SuperGrok billing for {} returned no config",
                    row.identity_id
                ));
            }
        } else if row.poll_outcome != xai_grok_shell::auth::POLL_OUTCOME_NEVER {
            let err_text = match row.poll_outcome.as_str() {
                xai_grok_shell::auth::POLL_OUTCOME_AUTH => "auth failed",
                xai_grok_shell::auth::POLL_OUTCOME_NETWORK => "network error",
                _ => "billing poll failed",
            };
            let listing = listings.iter().find(|p| p.identity_id == row.identity_id);
            let note = if let Some(p) = listing {
                xai_grok_shell::auth::format_supergrok_billing_fail_note(
                    p.role_label,
                    &p.fingerprint,
                    err_text,
                )
            } else {
                xai_grok_shell::auth::format_supergrok_billing_fail_note(
                    "unknown",
                    short_id(&row.identity_id),
                    err_text,
                )
            };
            notes.push(note);
        }
    }

    if session_present && targets.is_empty() {
        notes.push("SuperGrok session present but no pollable token (re-run `grok login`)".into());
    }
    if !session_present && !console_present {
        notes.push("No SuperGrok session or console key configured (`grok login`)".into());
    }

    // Console team prepaid / business credits remaining (Management API).
    // Distinct from SuperGrok dollar credits and from inference XAI_API_KEY.
    // Key alone is enough: team id may come from config/env or key validation.
    //
    // Explicit `grok limits` collect: bust ≤60s process cache so dollars are
    // not stuck from a warm background poll. TUI background FetchBilling still
    // honors the TTL (see `management_meter_cache_policy_for_background_billing_poll`);
    // TUI explicit `/limits` open uses the same ForceRefresh clear (see
    // `management_meter_cache_policy_for_explicit_limits_open`).
    // App state still keeps last-good cents on fetch None for team prepaid
    // remaining (`total.val`). A newer live documented fetch replaces stored
    // cents. Never paint those dollars as the console Billing Credits card.
    let has_mgmt_key = xai_grok_shell::auth::resolve_management_api_key_default().is_some();
    // Management HTTP ran only inside the hub leader fetch (if this process
    // held the file lock). Followers read prepaid/postpaid/series from the snapshot.
    let live_prepaid_cents = hub_doc.management.as_ref().and_then(|m| m.prepaid_cents);
    let stored_prepaid_cents = xai_grok_shell::auth::cached_console_team_prepaid_cents_default();
    let console_prepaid_cents = match (stored_prepaid_cents, live_prepaid_cents) {
        (_, Some(live)) => Some(live),
        (stored, None) => stored,
    };
    if has_mgmt_key && console_prepaid_cents.is_none() {
        notes.push("console team prepaid fetch failed or empty".into());
    }
    // Team postpaid invoice preview (OAuth vs API class). Same Management key;
    // distinct meter family from prepaid remaining.
    let console_postpaid = hub_doc
        .management
        .as_ref()
        .and_then(postpaid_meter_from_snapshot)
        .or_else(|| {
            xai_grok_shell::auth::cached_console_team_postpaid_default()
                .map(|m| ConsoleTeamPostpaidMeter::from_preview(&m))
        });
    if has_mgmt_key && console_postpaid.is_none() {
        notes.push("console team postpaid preview fetch failed or empty".into());
    }
    // Re-check team after fetch (discovery may have filled process cache).
    let has_mgmt_team = xai_grok_shell::auth::resolve_management_team_id_default().is_some();
    let console_prepaid_gap = if console_prepaid_cents.is_some() {
        ConsoleTeamPrepaidGap::Loading // unused when cents present
    } else {
        ConsoleTeamPrepaidGap::after_billing_fetch(has_mgmt_key, has_mgmt_team)
    };
    let console_postpaid_gap = if console_postpaid.is_some() {
        ConsoleTeamPostpaidGap::Unavailable // unused when meter present
    } else {
        ConsoleTeamPostpaidGap::after_billing_fetch(has_mgmt_key, has_mgmt_team)
    };
    // Management usage series (POST analytics). Same key/team; optional window
    // summary for spend over time / by description class. Not prepaid, not
    // included SuperGrok period limits.
    let console_usage_series = hub_doc
        .management
        .as_ref()
        .and_then(usage_series_from_snapshot)
        .or_else(|| {
            xai_grok_shell::auth::cached_console_team_usage_series_default(
                xai_grok_shell::auth::USAGE_SERIES_DEFAULT_DAY_WINDOW,
            )
            .map(|s| ConsoleTeamUsageSeriesSummary::from_series(&s))
        });
    if has_mgmt_key && console_usage_series.is_none() {
        notes.push("console team usage series fetch failed or empty".into());
    }
    if console_prepaid_cents.is_none() {
        if let Some(hint) = xai_grok_shell::auth::console_team_prepaid_setup_note(
            !has_mgmt_key,
            has_mgmt_key && !has_mgmt_team,
        ) {
            notes.push(hint);
        }
    }
    // Postpaid gap note only when prepaid already has data (avoid double setup
    // wall) or when key is set but postpaid specifically failed.
    if console_postpaid.is_none() {
        if console_prepaid_cents.is_some() {
            if let Some(hint) = xai_grok_shell::auth::console_team_postpaid_setup_note(
                !has_mgmt_key,
                has_mgmt_key && !has_mgmt_team,
            ) {
                notes.push(hint);
            }
        } else if has_mgmt_key && has_mgmt_team {
            notes.push("console team postpaid (OAuth vs API) unavailable this poll".into());
        }
    }

    // Existing exhaust memo (from prior TUI/session). Client included ≥100%
    // printout is passed separately so fail-open can refuse to hop.
    let session_out = session_out_of_allowance_for_live_sampling_predict(
        xai_grok_shell::auth::supergrok_out_of_allowance_with_console_ready(grok_home),
        dual.dual_auth_ready() && active_included_full,
    );
    let live = predict_live_sampling(
        session_present,
        console_present,
        preferred_console_primary,
        session_out,
        LiveSamplingOperatorPins::from_sidecar(),
    );

    let live_role = if live.is_console() {
        None
    } else {
        active_id.as_ref().and_then(|aid| {
            listings
                .iter()
                .find(|p| &p.identity_id == aid)
                .map(|p| p.role_label)
        })
    };

    // Build principal inputs: active first when multi.
    let mut ordered = listings;
    if let Some(ref aid) = active_id {
        ordered.sort_by_key(|p| if &p.identity_id == aid { 0u8 } else { 1u8 });
    }

    // Track identity order alongside principal rows so productUsage % can
    // attach to the matching `grok limits --json` principal.
    let (principals, principal_ids): (Vec<PrincipalLimitsInput>, Vec<Option<String>>) =
        if ordered.is_empty() {
            // Single anonymous SuperGrok section when we have a balance without listing.
            if let Some((id, bal)) = balances.iter().next() {
                (
                    vec![PrincipalLimitsInput {
                        label: "SuperGrok".into(),
                        role_label: None,
                        balance: Some(bal.clone()),
                        autotopup: None,
                        included_billing_only: false,
                        poll_succeeded: Some(true),
                        poll_error_class: None,
                    }],
                    vec![Some(id.clone())],
                )
            } else {
                (Vec::new(), Vec::new())
            }
        } else {
            let mut rows = Vec::with_capacity(ordered.len());
            let mut ids = Vec::with_capacity(ordered.len());
            for p in &ordered {
                let role = if p.role_label == "business" {
                    xai_grok_shell::auth::SupergrokAccountRole::Business
                } else {
                    xai_grok_shell::auth::SupergrokAccountRole::Personal
                };
                let is_active = active_id.as_deref() == Some(p.identity_id.as_str());
                let (bal, included_only) = if let Some(b) = balances.get(&p.identity_id) {
                    (Some(b.clone()), false)
                } else {
                    (None, !is_active)
                };
                let outcome = xai_grok_shell::auth::supergrok_billing_poll_outcome(&p.identity_id);
                let (poll_succeeded, poll_error_class) = match outcome.kind {
                    xai_grok_shell::auth::SupergrokBillingPollOutcomeKind::Ok => (Some(true), None),
                    xai_grok_shell::auth::SupergrokBillingPollOutcomeKind::AuthFailed => {
                        (Some(false), Some("auth"))
                    }
                    xai_grok_shell::auth::SupergrokBillingPollOutcomeKind::OtherFailed => {
                        (Some(false), outcome.error_class)
                    }
                    xai_grok_shell::auth::SupergrokBillingPollOutcomeKind::Never => {
                        // Balance present without outcome → live this collect
                        // before outcome writers ran; empty → cold/fill path.
                        if bal.is_some() && !included_only {
                            (Some(true), None)
                        } else {
                            (Some(false), None)
                        }
                    }
                };
                rows.push(PrincipalLimitsInput {
                    label: xai_grok_shell::auth::principal_limits_label(role),
                    role_label: Some(p.role_label.to_string()),
                    balance: bal,
                    autotopup: None,
                    included_billing_only: included_only,
                    poll_succeeded,
                    poll_error_class,
                });
                ids.push(Some(p.identity_id.clone()));
            }
            (rows, ids)
        };

    let (report, snap) = build_limits_cli_from_parts_with_postpaid(
        live,
        live_role,
        &principals,
        console_key_available,
        console_prepaid_cents,
        console_prepaid_gap,
        console_postpaid,
        console_postpaid_gap,
        notes,
    );
    // Attach usage series after base build so existing hermetic helpers stay
    // unchanged; rebuild report so JSON includes series fields.
    let (report, snap) = match console_usage_series {
        Some(series) => {
            let snap = snap.with_console_usage_series(Some(series));
            let report = report_from_snapshot_with_meter_source(
                &snap,
                report.notes,
                xai_grok_shell::auth::limits_pins::load_limits_pins().meter_source,
            );
            (report, snap)
        }
        None => (report, snap),
    };
    let (report, snap) = if let Some(mgmt) = hub_doc.management.as_ref() {
        let snap = snap.with_billing_credits(
            views_billing_card_from_wire(mgmt.billing_credits_card.as_wire()),
            mgmt.billing_credits_cents,
        );
        let mut notes = report.notes;
        // Notes were stored while the card was still not fetched. Drop that
        // stale did-not-parse sentence when the later card state is fetched
        // or error. The rebuild keeps one card note for the later state.
        drop_stale_billing_credits_card_notes(&mut notes, snap.console.billing_credits_card);
        let report = report_from_snapshot_with_meter_source(
            &snap,
            notes,
            xai_grok_shell::auth::limits_pins::load_limits_pins().meter_source,
        );
        (report, snap)
    } else {
        (report, snap)
    };
    // Overlay stored SuperGrok roles + fingerprints (no secrets). Slot
    // inference has no JWT; doctor listings are the source of truth.
    let mut discovered = DiscoveredIdentities::from_dual_auth(&dual);
    if let Ok(map) = xai_grok_shell::auth::read_auth_json(&grok_home.join("auth.json")) {
        let pin = xai_grok_shell::auth::limits_pins::load_limits_pins().supergrok_identity;
        discovered.next_request_oauth_email =
            xai_grok_shell::auth::limits_pins::oauth_email_for_next_request(&map, pin);
    }
    let snap = snap.with_discovered_identities(discovered);
    let mut report = report_from_snapshot_with_meter_source(
        &snap,
        report.notes,
        xai_grok_shell::auth::limits_pins::load_limits_pins().meter_source,
    );
    let build_pcts: Vec<Option<f64>> = principal_ids
        .iter()
        .map(|id| id.as_ref().and_then(|i| build_usage.get(i).copied()))
        .collect();
    apply_grok_build_usage_pcts(&mut report, &build_pcts);
    Ok((report, snap))
}

fn short_id(id: &str) -> &str {
    let t = id.trim();
    if t.len() <= 12 {
        t
    } else {
        // identity ids are not secrets but keep log-ish lines short
        &t[..12]
    }
}

/// Run `grok limits` / `grok limits --json` / named pin words / `grok limits multipoll`.
pub async fn run(args: LimitsArgs) -> Result<()> {
    match args.command {
        None | Some(LimitsCommand::Refresh) => {
            let (report, snap) = collect_limits_report().await?;
            write_limits_output(&report, &snap, args.json, &mut std::io::stdout().lock())?;
            Ok(())
        }
        Some(LimitsCommand::StaySupergrok) => {
            let msg = apply_limits_named_action(LimitsNamedAction::StaySupergrok)
                .map_err(|e| anyhow::anyhow!(e))?;
            writeln!(std::io::stdout().lock(), "{msg}")?;
            Ok(())
        }
        Some(LimitsCommand::UseConsole) => {
            let msg = apply_limits_named_action(LimitsNamedAction::UseConsole)
                .map_err(|e| anyhow::anyhow!(e))?;
            writeln!(std::io::stdout().lock(), "{msg}")?;
            Ok(())
        }
        Some(LimitsCommand::UsePersonal) => {
            let msg = apply_limits_named_action(LimitsNamedAction::UsePersonal)
                .map_err(|e| anyhow::anyhow!(e))?;
            writeln!(std::io::stdout().lock(), "{msg}")?;
            Ok(())
        }
        Some(LimitsCommand::UseBusiness) => {
            let msg = apply_limits_named_action(LimitsNamedAction::UseBusiness)
                .map_err(|e| anyhow::anyhow!(e))?;
            writeln!(std::io::stdout().lock(), "{msg}")?;
            Ok(())
        }
        Some(LimitsCommand::UseLimits) => {
            let msg = apply_limits_named_action(LimitsNamedAction::UseLimits)
                .map_err(|e| anyhow::anyhow!(e))?;
            writeln!(std::io::stdout().lock(), "{msg}")?;
            Ok(())
        }
        Some(LimitsCommand::Meter { source }) => {
            let msg = apply_limits_named_action(LimitsNamedAction::Meter(source))
                .map_err(|e| anyhow::anyhow!(e))?;
            writeln!(std::io::stdout().lock(), "{msg}")?;
            Ok(())
        }
        Some(LimitsCommand::Multipoll(mp)) => run_multipoll(mp).await,
        Some(LimitsCommand::Pool(pool)) => run_limits_pool(pool).await,
    }
}

/// `--json` on `limits pool` is `--format json`. Default TOON.
pub fn resolved_pool_format(format: LimitsPoolFormat, json: bool) -> LimitsPoolFormat {
    if json { LimitsPoolFormat::Json } else { format }
}

fn pool_surface_line(report: &xai_grok_shell::auth::PoolUsageReport) -> String {
    if let Some(line) = xai_grok_shell::auth::pool_usage_look_line(report) {
        return line;
    }
    let mode_words = if report.mode == "pooled" {
        "pooled mode"
    } else {
        "single-login mode"
    };
    format!("{mode_words}, {} accounts", report.accounts.len())
}

async fn run_limits_pool(args: LimitsPoolArgs) -> Result<()> {
    let grok_home = xai_grok_shell::util::grok_home::grok_home();
    run_limits_pool_at(&grok_home, &args, &mut std::io::stdout().lock()).await
}

/// Pool printout for a grok home. `refresh` false must not poll xAI (B6).
pub async fn run_limits_pool_at(
    grok_home: &Path,
    args: &LimitsPoolArgs,
    writer: &mut impl Write,
) -> Result<()> {
    // Without --refresh this reads the leader's snapshot only: no lock, no
    // leader election and no network call (B6).
    let report = if args.refresh {
        xai_grok_shell::auth::limits_leader_report(grok_home, true).await
    } else {
        xai_grok_shell::auth::pool_usage_snapshot_report(grok_home)
    };
    let format = resolved_pool_format(args.format, args.json);
    // Surfaces say "pooled mode, N accounts" or "single-login mode". Keep the
    // JSON/TOON body a single object so encodings share snake_case fields.
    writeln!(std::io::stderr(), "{}", pool_surface_line(&report))?;
    write_pool_usage_report(&report, format, writer)
}

/// JSON and TOON use the same snake_case field names from PoolUsageReport.
pub fn write_pool_usage_report(
    report: &xai_grok_shell::auth::PoolUsageReport,
    format: LimitsPoolFormat,
    writer: &mut impl Write,
) -> Result<()> {
    let value = serde_json::to_value(report)?;
    match format {
        LimitsPoolFormat::Json => {
            let mut s = serde_json::to_string_pretty(&value)?;
            if !s.ends_with('\n') {
                s.push('\n');
            }
            writer.write_all(s.as_bytes())?;
        }
        LimitsPoolFormat::Toon => {
            let mut s = xai_grok_tools::toon_encode(&value)
                .map_err(|e| anyhow::anyhow!("pool TOON encode failed: {e}"))?;
            if !s.ends_with('\n') {
                s.push('\n');
            }
            writer.write_all(s.as_bytes())?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Limits-first path certainty (Slice E2)
//
// Pure checker for `grok limits --json` when limits-first is on. Does not
// rewrite rank / ExhaustedAll. Live CLI is flaky for CI; unit tests own the
// contract; `just check-limits-first-live` runs the same rules after rebuild.
// ---------------------------------------------------------------------------

/// Config flags that `limits --json` does not always surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitsFirstPathCheckContext {
    /// `[auth] auto_use_included_limits` (limits before credits).
    pub auto_use_included_limits: bool,
    /// `preferred_method = api_key` (operator pin: console first by design).
    pub preferred_is_api_key: bool,
}

/// Outcome of [`check_limits_first_path_json`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitsFirstPathCheck {
    /// Invariant holds (or no claim required under this config / meters).
    Ok,
    /// Limits-first not active; checker does not apply.
    Skipped { reason: &'static str },
    /// Console is live primary while SuperGrok included weekly used is still
    /// below 100% under limits-first. Path is wrong.
    Fail { message: String },
}

impl LimitsFirstPathCheck {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok | Self::Skipped { .. })
    }

    pub fn is_fail(&self) -> bool {
        matches!(self, Self::Fail { .. })
    }
}

/// Pure path gate for limits-first (plan C1 / C3).
///
/// When `auto_use_included_limits` is on and preferred is **not** `api_key`:
/// if any SuperGrok principal reports included weekly used **below 100%**,
/// live sampling must be SuperGrok session and `console.isLive` must be false.
///
/// Skips when limits-first is off, when preferred pins console, or when no
/// included-used percent is present (cannot claim violation without a meter).
///
/// Does **not** assert extras-after-full (step 2); that needs a live window
/// when included weekly used is actually ≥ 100%.
pub fn check_limits_first_path_json(
    value: &serde_json::Value,
    ctx: LimitsFirstPathCheckContext,
) -> LimitsFirstPathCheck {
    if !ctx.auto_use_included_limits {
        return LimitsFirstPathCheck::Skipped {
            reason: "auto_use_included_limits is off",
        };
    }
    if ctx.preferred_is_api_key {
        return LimitsFirstPathCheck::Skipped {
            reason: "preferred_method=api_key pins console by design",
        };
    }

    let included_below_100 = any_supergrok_included_used_below_100(value);
    let Some(true) = included_below_100 else {
        return LimitsFirstPathCheck::Ok;
    };

    let live = value
        .get("liveSampling")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let console_is_live = value
        .get("console")
        .and_then(|c| c.get("isLive"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let console_is_primary = console_is_live || live == "console_key";
    if !console_is_primary {
        return LimitsFirstPathCheck::Ok;
    }

    let pct_hint = format_included_used_hint(value);
    LimitsFirstPathCheck::Fail {
        message: format!(
            "limits-first path broken: console is live primary while SuperGrok \
             included weekly used is still below 100%{pct_hint} \
             (liveSampling={live:?}, console.isLive={console_is_live}). \
             Expected SuperGrok session only (omit console from the chain)."
        ),
    }
}

/// Same as [`check_limits_first_path_json`] from a JSON text blob (live CLI).
pub fn check_limits_first_path_json_str(
    json: &str,
    ctx: LimitsFirstPathCheckContext,
) -> Result<LimitsFirstPathCheck, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("limits --json parse error: {e}"))?;
    Ok(check_limits_first_path_json(&value, ctx))
}

// ---------------------------------------------------------------------------
// Multipoll evidence harness (token economy proof)
//
// Pure classification of fixture / live sample series. Network I/O only in
// [`run_multipoll`]. Exit non-zero only on path failure (P1). Included
// SuperGrok period limits staying flat (P2) is measurement and never fails
// the process alone.
// ---------------------------------------------------------------------------

/// Included SuperGrok period limits used-% series across multipoll samples (P2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FreePeriodSeriesClass {
    /// Included SuperGrok period limits used % stepped between samples (P2 stepped).
    Stepped,
    /// Included SuperGrok period limits used % stayed the same (P2 flat / unproven debit).
    Flat,
    /// Fewer than two samples or no `includedUsedPct` to compare.
    Insufficient,
}

impl FreePeriodSeriesClass {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Stepped => "stepped",
            Self::Flat => "flat",
            Self::Insufficient => "insufficient",
        }
    }

    pub fn free_period_stepped(self) -> bool {
        matches!(self, Self::Stepped)
    }
}

/// Combined multipoll verdict: path (P1) + included SuperGrok period limits series (P2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipollClassification {
    /// Limits-first path check across samples (any path fail → Fail).
    pub path: LimitsFirstPathCheck,
    /// Included SuperGrok period limits used %: flat, stepped, or insufficient.
    pub free_period: FreePeriodSeriesClass,
}

impl MultipollClassification {
    /// True when path is Ok or Skipped (not a path failure).
    pub fn path_ok(&self) -> bool {
        self.path.is_ok()
    }

    /// True only when included SuperGrok period limits used % stepped between samples.
    pub fn free_period_stepped(&self) -> bool {
        self.free_period.free_period_stepped()
    }

    /// Process exit code: **0** path ok/skip; **1** path fail only.
    /// Included SuperGrok period limits staying flat never forces non-zero by itself.
    pub fn exit_code(&self) -> i32 {
        if self.path.is_fail() { 1 } else { 0 }
    }
}

/// Classify multipoll fixture samples (no network).
///
/// **P1 path:** any sample that fails [`check_limits_first_path_json`] makes
/// the whole series Fail (console live while included SuperGrok period limits still have room).
/// Otherwise last non-Ok result wins when all are Skipped; all Ok → Ok.
///
/// **P2 included SuperGrok period limits:** see [`classify_free_period_series`].
pub fn classify_multipoll_samples(
    samples: &[serde_json::Value],
    ctx: LimitsFirstPathCheckContext,
) -> MultipollClassification {
    let path = classify_multipoll_path(samples, ctx);
    let free_period = classify_free_period_series(samples);
    MultipollClassification { path, free_period }
}

/// Path (P1) only across samples.
pub fn classify_multipoll_path(
    samples: &[serde_json::Value],
    ctx: LimitsFirstPathCheckContext,
) -> LimitsFirstPathCheck {
    if samples.is_empty() {
        return LimitsFirstPathCheck::Skipped {
            reason: "no multipoll samples",
        };
    }
    let mut last_skip: Option<LimitsFirstPathCheck> = None;
    let mut saw_ok = false;
    for s in samples {
        match check_limits_first_path_json(s, ctx) {
            fail @ LimitsFirstPathCheck::Fail { .. } => return fail,
            LimitsFirstPathCheck::Ok => saw_ok = true,
            skip @ LimitsFirstPathCheck::Skipped { .. } => last_skip = Some(skip),
        }
    }
    if saw_ok {
        LimitsFirstPathCheck::Ok
    } else {
        last_skip.unwrap_or(LimitsFirstPathCheck::Ok)
    }
}

/// Included SuperGrok period limits used % series (P2) from multipoll `limits --json` values.
///
/// For each SuperGrok principal label, collect `includedUsedPct` across samples
/// that report it. Any label with two or more known values that are not all
/// equal → **Stepped**. If every comparable series stays equal → **Flat**.
/// Fewer than two samples or no comparable series → **Insufficient**.
pub fn classify_free_period_series(samples: &[serde_json::Value]) -> FreePeriodSeriesClass {
    if samples.len() < 2 {
        return FreePeriodSeriesClass::Insufficient;
    }
    // label -> ordered list of includedUsedPct across samples (skip missing)
    let mut by_label: std::collections::BTreeMap<String, Vec<f64>> =
        std::collections::BTreeMap::new();
    for s in samples {
        let Some(principals) = s
            .get("supergrok")
            .and_then(|g| g.get("principals"))
            .and_then(|p| p.as_array())
        else {
            continue;
        };
        for p in principals {
            let label = p
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("SuperGrok")
                .to_owned();
            if let Some(pct) = p.get("includedUsedPct").and_then(|v| v.as_f64()) {
                by_label.entry(label).or_default().push(pct);
            }
        }
    }
    let mut saw_comparable = false;
    for series in by_label.values() {
        if series.len() < 2 {
            continue;
        }
        saw_comparable = true;
        let first = series.first().copied().expect("index out of bounds");
        if series.iter().any(|v| *v != first) {
            return FreePeriodSeriesClass::Stepped;
        }
    }
    if saw_comparable {
        FreePeriodSeriesClass::Flat
    } else {
        FreePeriodSeriesClass::Insufficient
    }
}

/// Compact multipoll sample fields extracted from `limits --json` (no secrets).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MultipollSampleFields {
    pub sample_index: usize,
    pub captured_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_sampling: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_driver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub console_is_live: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flat_poll_unproven_debit: Option<bool>,
    pub principals: Vec<MultipollPrincipalFields>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_postpaid_oauth_class_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_postpaid_api_class_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MultipollPrincipalFields {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub included_used_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dollar_credits_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grok_build_usage_pct: Option<f64>,
}

/// Pull multipoll evidence fields from one `limits --json` value.
pub fn extract_multipoll_sample_fields(
    sample_index: usize,
    captured_at: &str,
    value: &serde_json::Value,
) -> MultipollSampleFields {
    let live_sampling = value
        .get("liveSampling")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let active_driver = value
        .get("activeDriver")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let console_is_live = value
        .get("console")
        .and_then(|c| c.get("isLive"))
        .and_then(|v| v.as_bool());
    let flat_poll_unproven_debit = value.get("flatPollUnprovenDebit").and_then(|v| v.as_bool());
    let team_postpaid_oauth_class_usd = value
        .get("console")
        .and_then(|c| c.get("teamPostpaidOauthClassUsd"))
        .and_then(|v| v.as_f64());
    let team_postpaid_api_class_usd = value
        .get("console")
        .and_then(|c| c.get("teamPostpaidApiClassUsd"))
        .and_then(|v| v.as_f64());
    let mut principals = Vec::new();
    if let Some(arr) = value
        .get("supergrok")
        .and_then(|s| s.get("principals"))
        .and_then(|p| p.as_array())
    {
        for p in arr {
            principals.push(MultipollPrincipalFields {
                label: p
                    .get("label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("SuperGrok")
                    .to_owned(),
                role: p.get("role").and_then(|v| v.as_str()).map(str::to_owned),
                included_used_pct: p.get("includedUsedPct").and_then(|v| v.as_f64()),
                // SuperGrok dollar credits (our limits JSON key dollarCreditsUsd).
                dollar_credits_usd: p.get("dollarCreditsUsd").and_then(|v| v.as_f64()),
                grok_build_usage_pct: p.get("grokBuildUsagePct").and_then(|v| v.as_f64()),
            });
        }
    }
    MultipollSampleFields {
        sample_index,
        captured_at: captured_at.to_owned(),
        live_sampling,
        active_driver,
        console_is_live,
        flat_poll_unproven_debit,
        principals,
        team_postpaid_oauth_class_usd,
        team_postpaid_api_class_usd,
    }
}

/// Default multipoll output directory with UTC timestamp.
pub fn default_multipoll_out_dir() -> PathBuf {
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ");
    let base = std::env::var("HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|home| PathBuf::from(home).join(".agents/reports"))
        .unwrap_or_else(|| std::env::temp_dir().join("grok-limits-multipoll"));
    base.join(format!("limits-multipoll-{stamp}"))
}

/// Load path-check context from live dual-auth / preferred config (disk).
pub fn multipoll_path_context_from_disk() -> LimitsFirstPathCheckContext {
    let grok_home = xai_grok_shell::util::grok_home::grok_home();
    let dual = xai_grok_shell::auth::collect_dual_auth_status(&grok_home);
    let preferred_is_api_key = dual.preferred_method == Some("api_key");
    LimitsFirstPathCheckContext {
        auto_use_included_limits: dual.auto_use_included_limits,
        preferred_is_api_key,
    }
}

/// Live multipoll: N samples, sleep between ends, JSONL + summary, plain exit.
pub async fn run_multipoll(args: MultipollArgs) -> Result<()> {
    let n = args.samples.max(1);
    let sleep = Duration::from_secs(args.sleep_secs);
    let out_dir = args.out_dir.unwrap_or_else(default_multipoll_out_dir);
    std::fs::create_dir_all(&out_dir)?;
    let samples_path = out_dir.join("samples.jsonl");
    let summary_path = out_dir.join("summary.json");
    let fields_path = out_dir.join("fields.jsonl");

    let ctx = multipoll_path_context_from_disk();
    let mut raw_samples: Vec<serde_json::Value> = Vec::with_capacity(n);
    let mut fields_rows: Vec<MultipollSampleFields> = Vec::with_capacity(n);

    let mut samples_file = std::fs::File::create(&samples_path)?;
    let mut fields_file = std::fs::File::create(&fields_path)?;

    for i in 0..n {
        let captured_at = jiff::Timestamp::now().to_string();
        let (report, _snap) = collect_limits_report().await?;
        let json_text = format_limits_json_pretty(&report)?;
        let value: serde_json::Value = serde_json::from_str(&json_text)
            .map_err(|e| anyhow::anyhow!("serialize limits report: {e}"))?;

        // Full report line (evidence).
        writeln!(samples_file, "{}", serde_json::to_string(&value)?)?;
        let fields = extract_multipoll_sample_fields(i, &captured_at, &value);
        writeln!(fields_file, "{}", serde_json::to_string(&fields)?)?;
        fields_rows.push(fields);
        raw_samples.push(value);

        if i + 1 < n {
            eprintln!(
                "limits multipoll: sample {}/{} done; sleeping {}s before next",
                i + 1,
                n,
                args.sleep_secs
            );
            tokio::time::sleep(sleep).await;
        }
    }

    let class = classify_multipoll_samples(&raw_samples, ctx);
    let flat_ev = xai_grok_shell::auth::flat_poll_evidence_from_history();

    let path_status = match &class.path {
        LimitsFirstPathCheck::Ok => "ok".to_owned(),
        LimitsFirstPathCheck::Skipped { reason } => format!("skipped ({reason})"),
        LimitsFirstPathCheck::Fail { message } => format!("fail ({message})"),
    };
    let free_period_status = class.free_period.as_wire();

    let summary = serde_json::json!({
        "schemaVersion": "1",
        "kind": "limits_multipoll_summary",
        "samples": n,
        "sleepSecs": args.sleep_secs,
        "outDir": out_dir.display().to_string(),
        "samplesJsonl": samples_path.display().to_string(),
        "fieldsJsonl": fields_path.display().to_string(),
        "pathOk": class.path_ok(),
        "pathStatus": path_status,
        "freePeriodSeries": free_period_status,
        "freePeriodStepped": class.free_period_stepped(),
        "flatPollUnprovenDebit": flat_ev.unproven,
        "flatPollObservedBuild": flat_ev.observed_build,
        "flatPollObservedDollarCredits": flat_ev.observed_dollar_credits,
        "autoUseIncludedLimits": ctx.auto_use_included_limits,
        "preferredIsApiKey": ctx.preferred_is_api_key,
        "sampleFields": fields_rows,
    });
    std::fs::write(
        &summary_path,
        format!("{}\n", serde_json::to_string_pretty(&summary)?),
    )?;

    // Plain human summary on stdout.
    println!("limits multipoll summary");
    println!(
        "  samples:     {n} (sleep {}s between ends)",
        args.sleep_secs
    );
    println!("  out dir:     {}", out_dir.display());
    println!("  samples:     {}", samples_path.display());
    println!("  fields:      {}", fields_path.display());
    println!("  summary:     {}", summary_path.display());
    println!(
        "  P1 path:     {}",
        if class.path_ok() {
            format!("OK ({path_status})")
        } else {
            format!("FAIL ({path_status})")
        }
    );
    println!(
        "  P2 included SuperGrok period limits: {free_period_status}{}",
        if class.free_period == FreePeriodSeriesClass::Flat {
            " (flat is measurement only; not a path fail)"
        } else {
            ""
        }
    );
    println!(
        "  flatPollUnprovenDebit (process history): {}",
        flat_ev.unproven
    );
    if !class.path_ok() {
        eprintln!("limits multipoll: path failure (exit 1)");
        std::process::exit(1);
    }
    Ok(())
}

/// True when any SuperGrok principal has `includedUsedPct` strictly below 100.
/// `None` when no principal reports that field.
fn any_supergrok_included_used_below_100(value: &serde_json::Value) -> Option<bool> {
    let principals = value
        .get("supergrok")
        .and_then(|s| s.get("principals"))
        .and_then(|p| p.as_array())?;
    let mut saw_pct = false;
    for p in principals {
        if let Some(pct) = p.get("includedUsedPct").and_then(|v| v.as_f64()) {
            saw_pct = true;
            if pct < 100.0 {
                return Some(true);
            }
        }
    }
    if saw_pct { Some(false) } else { None }
}

fn format_included_used_hint(value: &serde_json::Value) -> String {
    let Some(principals) = value
        .get("supergrok")
        .and_then(|s| s.get("principals"))
        .and_then(|p| p.as_array())
    else {
        return String::new();
    };
    let mut parts = Vec::new();
    for p in principals {
        let label = p
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or("SuperGrok");
        if let Some(pct) = p.get("includedUsedPct").and_then(|v| v.as_f64()) {
            parts.push(format!("{label}={pct}%"));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::credit_bar::AutoTopupInfo;

    fn bal(pct: f64) -> CreditBalance {
        CreditBalance {
            usage_pct: pct,
            effective_usage_pct: pct,
            period_end_display: Some("August 1, 12:00".into()),
            period_end_at: None,
            pay_as_you_go: false,
            on_demand_cap_cents: None,
            on_demand_used_cents: None,
            prepaid_balance_cents: Some(1500),
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            is_unified_billing_user: None,
            grok_build_usage_pct: None,
            included_usage_known: true,
        }
    }

    /// Named contract: explicit `grok limits` collect **and** TUI `/limits`
    /// open force-bust Management process caches; background FetchBilling
    /// honors TTL (no clear).
    #[test]
    fn management_meter_cache_policy_collect_force_background_honor_ttl() {
        assert_eq!(
            management_meter_cache_policy_for_explicit_limits_collect(),
            ManagementMeterCachePolicy::ForceRefresh,
            "explicit collect must force-refresh Management meters"
        );
        assert_eq!(
            management_meter_cache_policy_for_explicit_limits_open(),
            ManagementMeterCachePolicy::ForceRefresh,
            "TUI explicit /limits open must force-refresh (CLI parity)"
        );
        assert_eq!(
            management_meter_cache_policy_for_background_billing_poll(),
            ManagementMeterCachePolicy::HonorProcessTtl,
            "FetchBilling / background poll must not clear process caches"
        );
        assert_ne!(
            management_meter_cache_policy_for_explicit_limits_collect(),
            management_meter_cache_policy_for_background_billing_poll(),
            "collect and background poll policies must differ"
        );
        assert_eq!(
            management_meter_cache_policy_for_explicit_limits_open(),
            management_meter_cache_policy_for_explicit_limits_collect(),
            "TUI open and CLI collect share ForceRefresh"
        );
    }

    /// Named contract: clear only on ForceRefresh + management key present.
    #[test]
    fn should_clear_management_meter_caches_force_with_key_only() {
        assert!(
            should_clear_management_meter_caches(ManagementMeterCachePolicy::ForceRefresh, true),
            "ForceRefresh + key must clear"
        );
        assert!(
            !should_clear_management_meter_caches(ManagementMeterCachePolicy::ForceRefresh, false),
            "ForceRefresh without key must not clear"
        );
        assert!(
            !should_clear_management_meter_caches(
                ManagementMeterCachePolicy::HonorProcessTtl,
                true
            ),
            "background HonorProcessTtl must not clear even with key"
        );
        assert!(
            !should_clear_management_meter_caches(
                ManagementMeterCachePolicy::HonorProcessTtl,
                false
            ),
            "background without key must not clear"
        );
    }

    /// Named contract: explicit /limits queues silent FetchBilling when
    /// management key is present (even if app last-good prepaid is warm) or
    /// when dual SuperGrok sibling included is empty.
    #[test]
    fn should_queue_silent_billing_on_explicit_limits_when_key_or_sibling() {
        assert!(
            should_queue_silent_billing_on_explicit_limits(true, false),
            "management key → always queue after force-bust"
        );
        assert!(
            should_queue_silent_billing_on_explicit_limits(false, true),
            "sibling empty → queue SuperGrok billing refresh"
        );
        assert!(
            should_queue_silent_billing_on_explicit_limits(true, true),
            "key + sibling both true → queue"
        );
        assert!(
            !should_queue_silent_billing_on_explicit_limits(false, false),
            "no key and no sibling need → do not queue FetchBilling"
        );
    }

    /// Named contract: postpaid live-fetch rides billing when management key
    /// is present (TTL still honored unless caches cleared first).
    #[test]
    fn should_live_fetch_postpaid_with_billing_when_management_key() {
        assert!(
            should_live_fetch_console_team_postpaid_with_billing(true),
            "key present → live-call postpaid (cache or HTTP)"
        );
        assert!(
            !should_live_fetch_console_team_postpaid_with_billing(false),
            "no key → skip postpaid Management call"
        );
    }

    /// Named contract (P2): usage series live-fetch rides the same
    /// FetchBilling / silent `/limits` refresh path as postpaid when a
    /// management key is present (TTL still honored unless caches cleared).
    #[test]
    fn should_live_fetch_usage_series_with_billing_when_management_key() {
        assert!(
            should_live_fetch_console_team_usage_series_with_billing(true),
            "key present → live-call usage series into process cache (cache or HTTP)"
        );
        assert!(
            !should_live_fetch_console_team_usage_series_with_billing(false),
            "no key → skip usage series Management call"
        );
        // Same gate as postpaid so series is not a thinner CLI-only path.
        assert_eq!(
            should_live_fetch_console_team_usage_series_with_billing(true),
            should_live_fetch_console_team_postpaid_with_billing(true),
        );
        assert_eq!(
            should_live_fetch_console_team_usage_series_with_billing(false),
            should_live_fetch_console_team_postpaid_with_billing(false),
        );
    }

    fn no_operator_pins() -> LiveSamplingOperatorPins {
        LiveSamplingOperatorPins::default()
    }

    #[test]
    fn predict_live_session_when_only_session() {
        assert_eq!(
            predict_live_sampling(true, false, false, false, no_operator_pins()),
            SamplingIdentityKind::SuperGrokSession
        );
    }

    #[test]
    fn predict_live_console_when_only_console() {
        assert_eq!(
            predict_live_sampling(false, true, false, false, no_operator_pins()),
            SamplingIdentityKind::ConsoleKey
        );
    }

    #[test]
    fn predict_live_console_when_preferred_console_primary() {
        assert_eq!(
            predict_live_sampling(true, true, true, false, no_operator_pins()),
            SamplingIdentityKind::ConsoleKey
        );
    }

    /// Named contract: collect must not hop `liveSampling` to console from
    /// `session_out_of_allowance`. That flag is a client printout / exhaust
    /// memo. Real HTTP 402 hop is sampler-side. Operator `use-console` is
    /// a different path.
    #[test]
    fn session_out_of_allowance_printout_must_not_hop_live_sampling_to_console() {
        assert_eq!(
            predict_live_sampling(true, true, false, true, no_operator_pins()),
            SamplingIdentityKind::SuperGrokSession,
            "fail-open: printout / exhaust flag must stay SuperGrok session"
        );
    }

    #[test]
    fn predict_live_session_when_dual_and_session_has_headroom() {
        assert_eq!(
            predict_live_sampling(true, true, false, false, no_operator_pins()),
            SamplingIdentityKind::SuperGrokSession
        );
    }

    /// Named contract: stay-supergrok keeps SuperGrok session primary while
    /// included SuperGrok period limits still have room. Fixture is not 100%
    /// used. Do not invent remaining.
    #[test]
    fn stay_supergrok_keeps_supergrok_session_primary_when_included_period_limits_have_room() {
        let included_used_pct = 41.0;
        assert!(
            included_used_pct < 100.0,
            "fixture must not be a 100% used printout"
        );
        let pins = LiveSamplingOperatorPins {
            stay_supergrok: true,
            use_console: false,
        };
        assert_eq!(
            predict_live_sampling(true, true, false, false, pins),
            SamplingIdentityKind::SuperGrokSession,
            "stay-supergrok must keep SuperGrok session while included period limits have room ({included_used_pct}% used)"
        );
        assert_eq!(
            predict_live_sampling(true, true, true, false, pins),
            SamplingIdentityKind::ConsoleKey,
            "stock preferred_method = api_key still pins console"
        );
    }

    /// Named contract: use-console makes console the live sampler because the
    /// operator asked, not because a printout hopped.
    #[test]
    fn use_console_makes_console_the_live_sampler_because_the_operator_asked() {
        let pins = LiveSamplingOperatorPins {
            stay_supergrok: false,
            use_console: true,
        };
        assert_eq!(
            predict_live_sampling(true, true, false, false, pins),
            SamplingIdentityKind::ConsoleKey,
            "use-console must switch liveSampling to console because the operator asked"
        );
    }

    /// Named contract: a client 100% printout must not force use-console.
    #[test]
    fn client_100_printout_must_not_force_use_console() {
        assert!(
            !session_out_of_allowance_for_live_sampling_predict(false, true),
            "client 100% / remaining 0 printout must not hop liveSampling to console"
        );
        assert_eq!(
            predict_live_sampling(true, true, false, false, no_operator_pins()),
            SamplingIdentityKind::SuperGrokSession,
            "fail-open: no operator use-console pin and no exhaust memo → SuperGrok session"
        );
        assert_eq!(
            predict_live_sampling(true, true, false, true, no_operator_pins()),
            SamplingIdentityKind::SuperGrokSession,
            "fail-open: session_out_of_allowance from a printout must not hop to console"
        );
    }

    /// Named contract: after use-console / stay-supergrok, collect JSON
    /// `liveSampling` matches what reconstruct would use unless stock
    /// `preferred_method = "api_key"`.
    #[test]
    #[serial_test::serial]
    fn after_pin_collect_live_sampling_matches_reconstruct_unless_stock_api_key() {
        use tempfile::TempDir;
        use xai_grok_test_support::EnvGuard;

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(xai_grok_shell::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        let store =
            xai_grok_shell::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        xai_grok_shell::auth::store_console_api_key(&store, "console-key-for-pin")
            .expect("store console key");

        xai_grok_shell::auth::limits_pins::apply_use_console().expect("use-console pin");
        let use_pins = LiveSamplingOperatorPins::from_sidecar();
        assert!(use_pins.use_console);
        assert!(!use_pins.stay_supergrok);
        assert_eq!(
            predict_live_sampling(true, true, false, false, use_pins),
            SamplingIdentityKind::ConsoleKey,
            "collect liveSampling after use-console must be console_key (reconstruct would switch host/key)"
        );
        assert_eq!(
            predict_live_sampling(true, true, true, false, use_pins),
            SamplingIdentityKind::ConsoleKey,
            "stock preferred_method = api_key still pins console"
        );

        xai_grok_shell::auth::limits_pins::apply_stay_supergrok().expect("stay-supergrok pin");
        let stay_pins = LiveSamplingOperatorPins::from_sidecar();
        assert!(stay_pins.stay_supergrok);
        assert!(!stay_pins.use_console);
        assert_eq!(
            predict_live_sampling(true, true, false, false, stay_pins),
            SamplingIdentityKind::SuperGrokSession,
            "collect liveSampling after stay-supergrok must be supergrok_session"
        );
        assert_eq!(
            predict_live_sampling(true, true, true, false, stay_pins),
            SamplingIdentityKind::ConsoleKey,
            "stock preferred_method = api_key still wins over stay-supergrok"
        );
    }

    #[test]
    fn human_output_starts_with_live_sampling_and_meters() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(24.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.starts_with("Live sampling: SuperGrok session (personal)"),
            "live line first: {human}"
        );
        assert!(
            human.contains("Included weekly allowance: 24% used · 76% remaining"),
            "included meter: {human}"
        );
        assert!(
            human.contains("SuperGrok dollar credits: $15"),
            "SuperGrok dollar credits: {human}"
        );
        assert!(
            !human.to_ascii_lowercase().contains("extras"),
            "/limits human text must not teach extras as a nickname: {human}"
        );
        assert!(human.contains("Console API:"), "console section: {human}");
        assert!(
            human.contains("Team prepaid remaining: not available"),
            "honest gap: {human}"
        );
        // Slice 3: poll-reading honesty in body; no forbidden burn overclaim.
        assert!(
            human.contains("billing poll reading"),
            "honesty note for SuperGrok included %: {human}"
        );
        assert!(
            !human.contains("using SuperGrok limits"),
            "must not overclaim burn from %: {human}"
        );
        // Honesty is in the body once; Notes: must not duplicate it.
        assert_eq!(
            human.matches("billing poll reading").count(),
            1,
            "honesty note must not double in Notes: {human}"
        );
        // Named contract: no secrets
        assert!(!human.contains("Bearer "));
        assert!(!human.contains("eyJ"));
        assert!(!human.contains("xai-"));
        // JSON notes still carry honesty for machine consumers.
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("billing poll reading")),
            "json notes must include honesty: {:?}",
            report.notes
        );
    }

    /// Named contract (Slice 1): `flat_poll_unproven_debit` comes from process
    /// S1 poll history via [`attach_flat_poll_from_history`], not only the
    /// test-only `with_flat_poll_unproven_debit(true)` setter.
    #[test]
    #[serial_test::serial]
    fn limits_snapshot_sets_flat_poll_from_history_not_only_tests() {
        use crate::views::limits_honesty::flat_poll_unproven_debit_note;
        use xai_grok_shell::auth::{
            IncludedPollSample, clear_included_poll_history, record_included_poll_sample,
        };

        clear_included_poll_history();
        let sample = |secs: i64| IncludedPollSample {
            ts: jiff::Timestamp::from_second(secs).expect("ts"),
            credit_usage_percent: 65.0,
            build_usage_percent: Some(54.0),
            prepaid_balance_cents: Some(10029),
        };
        // Two flat polls spanning > default 30s min window.
        record_included_poll_sample("team-surmount", sample(1_700_000_000));
        record_included_poll_sample("team-surmount", sample(1_700_000_090));

        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: Some("business".into()),
            balance: Some(bal(65.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        // build_limits_cli_from_parts attaches history (product path).
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert!(
            snap.flat_poll_unproven_debit,
            "product attach from history must set flat_poll_unproven_debit"
        );
        assert!(
            snap.flat_poll_observed_build && snap.flat_poll_observed_dollar_credits,
            "history with Build + extras must set observed flags"
        );
        assert!(
            report.flat_poll_unproven_debit,
            "limits --json must export flatPollUnprovenDebit for multipoll / ticket evidence"
        );
        assert!(
            report.flat_poll_observed_build && report.flat_poll_observed_dollar_credits,
            "limits --json must export observed Build/extras flags with flat-poll evidence"
        );
        let expected = flat_poll_unproven_debit_note(true, true);
        assert!(
            report.notes.iter().any(|n| n == &expected),
            "json notes must include flat-poll honesty from history: {:?}",
            report.notes
        );
        // Without history the flag must stay false (setter not required).
        clear_included_poll_history();
        let input2 = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: Some("business".into()),
            balance: Some(bal(65.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (_, snap_cold) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
            &[input2],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert!(
            !snap_cold.flat_poll_unproven_debit,
            "cold history must not invent flat-poll evidence"
        );
        clear_included_poll_history();
    }

    /// Named contract (Slice 3 review): flat-poll note on CLI human + JSON notes,
    /// once each, no Notes: double.
    #[test]
    fn human_and_json_surface_flat_poll_note_once_no_dedupe_double() {
        use crate::views::limits_honesty::{
            NOTE_INCLUDED_PCT_IS_BILLING_POLL, flat_poll_unproven_debit_note,
        };

        xai_grok_shell::auth::clear_included_poll_history();
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(65.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (_, mut snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        // Explicit evidence (history may be cold in this unit test). Safe
        // default: included-only flat claim when observed flags not set.
        snap = snap
            .with_flat_poll_unproven_debit(true)
            .with_flat_poll_observed_meters(false, false);
        let report = report_from_snapshot(&snap, vec![]);
        assert!(
            report.flat_poll_unproven_debit,
            "report_from_snapshot must pass flat_poll_unproven_debit into limits --json"
        );
        assert!(
            !report.flat_poll_observed_build && !report.flat_poll_observed_dollar_credits,
            "observed flags must match snapshot (included-only window)"
        );
        let human = format_limits_human(&snap, &report.notes);
        let expected_flat = flat_poll_unproven_debit_note(false, false);

        // JSON notes: both honesty phrases once.
        let flat_in_notes = report.notes.iter().filter(|n| *n == &expected_flat).count();
        assert_eq!(
            flat_in_notes, 1,
            "json notes must include flat-poll note once: {:?}",
            report.notes
        );
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.as_str() == NOTE_INCLUDED_PCT_IS_BILLING_POLL),
            "json notes keep base honesty: {:?}",
            report.notes
        );

        // Human body: flat note once; no Notes: section double.
        assert!(
            human.contains(&expected_flat),
            "human body must include flat-poll note: {human}"
        );
        assert_eq!(
            human.matches("included debit is unproven").count(),
            1,
            "flat-poll note must not double under Notes:: {human}"
        );
        assert_eq!(
            human.matches("billing poll reading").count(),
            1,
            "base honesty must not double under Notes:: {human}"
        );
        // When only honesty notes are present, format_limits_human skips the
        // Notes: section entirely (all already in body).
        assert!(
            !human.contains("\n\nNotes:\n"),
            "honesty-only notes must not open a Notes: block: {human}"
        );
    }

    #[test]
    fn human_output_names_console_live_sampling() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(90.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::ConsoleKey,
            None,
            &[input],
            true,
            Some(2500),
            ConsoleTeamPrepaidGap::Loading,
            vec![],
        );
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.starts_with("Live sampling: console key"),
            "console live: {human}"
        );
        assert!(
            human.contains("Team prepaid remaining: $25"),
            "console team prepaid dollars: {human}"
        );
        assert_eq!(report.live_sampling, "console_key");
        assert_eq!(report.console.team_prepaid_usd, Some(25.0));
        assert!(report.console.is_live);
    }

    /// Named machine flag: `grok-oss limits --json` stays pretty JSON.
    #[test]
    fn limits_cli_json_flag_emits_json() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(42.5)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingTeamId,
            vec![],
        );
        let mut buf = Vec::new();
        write_limits_output(&report, &snap, true, &mut buf).expect("write json");
        let s = String::from_utf8(buf).expect("utf8");
        assert!(
            s.trim_start().starts_with('{'),
            "limits --json must be a JSON object, got: {s}"
        );
        let v: serde_json::Value =
            serde_json::from_str(s.trim()).expect("limits --json must parse as JSON");
        assert!(v.is_object(), "limits --json object, got: {v}");
        assert!(
            s.contains("\"schemaVersion\""),
            "pretty JSON keys stay quoted, not TOON: {s}"
        );
    }

    #[test]
    fn json_report_shape_and_no_secrets() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(42.5)),
            autotopup: Some(AutoTopupInfo {
                enabled: false,
                topup_amount_cents: None,
                max_amount_cents: None,
            }),
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingTeamId,
            vec!["note without secrets".into()],
        );
        let mut buf = Vec::new();
        write_limits_output(&report, &snap, true, &mut buf).expect("write json");
        let s = String::from_utf8(buf).expect("utf8");
        let v: serde_json::Value = serde_json::from_str(&s).expect("parse json");
        assert_eq!(v["schemaVersion"], "1");
        assert_eq!(v["liveSampling"], "supergrok_session");
        assert!(
            v["liveSamplingLabel"]
                .as_str()
                .unwrap_or("")
                .contains("SuperGrok session"),
            "label: {v}"
        );
        assert_eq!(v["livePrincipalRole"], "personal");
        assert_eq!(v["activeDriver"], "supergrok_free_period");
        assert!(
            v["activeDriverLabel"]
                .as_str()
                .unwrap_or("")
                .contains("SuperGrok period"),
            "active driver label: {v}"
        );
        assert_eq!(v["supergrok"]["principals"][0]["includedUsedPct"], 42.5);
        assert_eq!(v["supergrok"]["principals"][0]["includedRemainingPct"], 58);
        assert_eq!(v["console"]["teamPrepaidGap"], "no_management_team_id");
        // teamPrepaidUsd omitted when unknown (skip_serializing_if)
        assert!(
            v["console"].get("teamPrepaidUsd").is_none(),
            "no prepaid usd when gap set: {v}"
        );
        // grokBuildUsagePct omitted until productUsage is applied from a live poll
        assert!(
            v["supergrok"]["principals"][0]
                .get("grokBuildUsagePct")
                .is_none(),
            "no invented Build %: {v}"
        );
        // No secret-looking keys
        let flat = s.to_ascii_lowercase();
        assert!(!flat.contains("access_token"));
        assert!(!flat.contains("api_key"));
        assert!(!flat.contains("authorization"));
        assert!(!flat.contains("eyj")); // JWT header base64
        assert!(!s.contains("sk-"));
    }

    /// Stored $89.94 must not paint as current Billing Credits when live $47.03
    /// disagrees. Without named remaining, the card stays `not_fetched`.
    #[test]
    fn stale_stored_dollars_are_not_reported_as_current_billing_credits_when_live_fetch_disagrees()
    {
        use super::{current_billing_credits_usd, prefer_live_documented_usd_over_stored};
        use crate::views::limits_snapshot::BillingCreditsCard;

        assert_eq!(
            current_billing_credits_usd(Some(89.94), Some(47.03), None),
            None
        );
        assert_eq!(
            prefer_live_documented_usd_over_stored(Some(89.94), Some(47.03)),
            Some(47.03)
        );

        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(47.03)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            Some(8_994),
            ConsoleTeamPrepaidGap::Loading,
            vec![],
        );
        assert_eq!(
            report.console.billing_credits_card,
            BillingCreditsCard::NotFetched.as_wire()
        );
        assert_eq!(report.console.billing_credits_usd, None);
        assert_eq!(report.console.team_prepaid_usd, Some(89.94));
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains("Billing Credits card: not fetched"),
            "must not paint stored $89.94 as current Billing Credits: {human}"
        );
        assert!(
            !human.contains("Billing Credits card: $89.94")
                && !human.contains("Billing Credits card: $47.03")
                && !human.contains("Billing Credits card: $25.32"),
            "must not fill the Credits card from prepaid, SuperGrok dollars, or the operator-visible $25.32 card: {human}"
        );
        assert_eq!(
            current_billing_credits_usd(Some(25.32), None, None),
            None,
            "operator-visible $25.32 is not a grok-oss meter without a named JSON field for that card"
        );
        let mut buf = Vec::new();
        write_limits_output(&report, &snap, true, &mut buf).expect("write json");
        let v: serde_json::Value =
            serde_json::from_str(&String::from_utf8(buf).expect("utf8")).expect("json");
        assert_eq!(v["console"]["billingCreditsCard"], "not_fetched");
        assert!(
            v["console"].get("billingCreditsUsd").is_none(),
            "JSON must omit Billing Credits USD when the card is not fetched: {v}"
        );
        assert_eq!(v["console"]["teamPrepaidUsd"], 89.94);
    }

    /// Named GetAmountToPay remaining fills JSON `billingCreditsCard: fetched`
    /// and `billingCreditsUsd: 47.03`. Team prepaid `total.val` $112.45 and
    /// SuperGrok `prepaidBalance.val` $248.24 must not fill the card.
    #[test]
    fn limits_json_billing_credits_card_from_named_remaining_not_total_val() {
        use crate::views::limits_snapshot::BillingCreditsCard;

        let mut b = bal(12.0);
        b.prepaid_balance_cents = Some(24_824);
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(b),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            Some(11_245),
            ConsoleTeamPrepaidGap::Loading,
            vec![],
        );
        assert_eq!(
            report.console.billing_credits_card,
            BillingCreditsCard::NotFetched.as_wire(),
            "without named remaining, collect stays not_fetched"
        );
        let snap = snap.with_billing_credits(BillingCreditsCard::Fetched, Some(4_703));
        let report = report_from_snapshot(&snap, report.notes);
        assert_eq!(
            report.console.billing_credits_card,
            BillingCreditsCard::Fetched.as_wire()
        );
        assert_eq!(report.console.billing_credits_usd, Some(47.03));
        assert_eq!(report.console.team_prepaid_usd, Some(112.45));
        assert_eq!(
            report.supergrok.principals[0].dollar_credits_usd,
            Some(248.24)
        );
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains("Billing Credits card: $47.03"),
            "human must print named remaining: {human}"
        );
        assert!(
            !human.contains("Billing Credits card: $112.45")
                && !human.contains("Billing Credits card: $248.24"),
            "must not fill the card from total.val or prepaidBalance.val: {human}"
        );
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("does not hop sampling from this card")),
            "fetched honesty must refuse hop from this card: {:?}",
            report.notes
        );
        assert!(
            !report
                .notes
                .iter()
                .any(|n| n.contains("grok-oss did not parse the")),
            "when billingCreditsCard is fetched, notes must not say grok-oss did not parse the Billing Credits card: {:?}",
            report.notes
        );
        let card_notes = report
            .notes
            .iter()
            .filter(|n| {
                n.contains("grok-oss did not parse the")
                    || n.contains("does not hop sampling from this card")
                    || n.contains("could not fetch the")
            })
            .count();
        assert_eq!(
            card_notes, 1,
            "one Billing Credits card note only: {:?}",
            report.notes
        );
        assert!(
            !human.contains("grok-oss did not parse the"),
            "human printout must not keep the stale did-not-parse sentence after fetch: {human}"
        );
        let mut buf = Vec::new();
        write_limits_output(&report, &snap, true, &mut buf).expect("write json");
        let v: serde_json::Value =
            serde_json::from_str(&String::from_utf8(buf).expect("utf8")).expect("json");
        assert_eq!(v["console"]["billingCreditsCard"], "fetched");
        assert_eq!(v["console"]["billingCreditsUsd"], 47.03);
        assert_eq!(v["console"]["teamPrepaidUsd"], 112.45);
        assert_eq!(v["supergrok"]["principals"][0]["dollarCreditsUsd"], 248.24);
        assert_ne!(
            v["console"]["billingCreditsUsd"],
            v["console"]["teamPrepaidUsd"]
        );
        assert_ne!(
            v["console"]["billingCreditsUsd"],
            v["supergrok"]["principals"][0]["dollarCreditsUsd"]
        );
    }

    /// Empty inference-key prepaid read plus Management `total.val` fills
    /// `teamPrepaidUsd`. Billing Credits stays abs(prepaidCredits) minus
    /// abs(prepaidCreditsUsed). The prepaid line does not say Credits remaining.
    /// A successful inference balance is not replaced. Both empty reads leave
    /// team prepaid unavailable. The prepaid balance is not copied onto the card.
    #[test]
    fn empty_inference_read_plus_management_total_val_sets_team_prepaid_usd_not_credits_remaining()
    {
        use super::billing_credits_cents_from_core_invoice_prepaid_remaining;
        use crate::views::limits_snapshot::BillingCreditsCard;
        use xai_grok_shell::auth::{
            ConsoleTeamPrepaidMeter, PrepaidBalanceResponse, UsdCentsVal,
            console_team_prepaid_from_response, select_team_prepaid_meter,
            should_also_call_management_prepaid_balance,
        };

        assert!(
            should_also_call_management_prepaid_balance(true, false, true, true),
            "empty inference read with a management key and team id must also call prepaid/balance"
        );
        assert!(
            !should_also_call_management_prepaid_balance(true, true, true, true),
            "a successful inference balance must not be replaced"
        );
        assert!(
            !should_also_call_management_prepaid_balance(true, false, false, true),
            "no management key must not call prepaid/balance"
        );
        assert!(
            !should_also_call_management_prepaid_balance(true, false, true, false),
            "no team id must not call prepaid/balance"
        );

        let management = console_team_prepaid_from_response(
            "team-1",
            &PrepaidBalanceResponse {
                total: UsdCentsVal {
                    val: "-11245".into(),
                },
                changes: vec![],
            },
        )
        .expect("management total.val");
        assert_eq!(management.balance_cents, 11_245);
        let chosen = select_team_prepaid_meter(None, Some(management.clone())).expect("prepaid");
        assert_eq!(chosen.balance_cents, 11_245);

        let kept = select_team_prepaid_meter(
            Some(ConsoleTeamPrepaidMeter {
                team_id: "team-1".into(),
                balance_cents: 5_000,
            }),
            Some(management),
        )
        .expect("inference wins");
        assert_eq!(
            kept.balance_cents, 5_000,
            "do not replace a successful inference balance with total.val"
        );
        assert!(
            select_team_prepaid_meter(None, None).is_none(),
            "both reads empty keeps team prepaid unavailable"
        );

        let card = billing_credits_cents_from_core_invoice_prepaid_remaining("-10000", "-5297")
            .expect("card formula");
        assert_eq!(
            card, 4_703,
            "abs(prepaidCredits) minus abs(prepaidCreditsUsed)"
        );
        assert_ne!(card, chosen.balance_cents);

        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(12.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            Some(chosen.balance_cents),
            ConsoleTeamPrepaidGap::Loading,
            vec![],
        );
        let snap = snap.with_billing_credits(BillingCreditsCard::Fetched, Some(card));
        let report = report_from_snapshot(&snap, report.notes);
        assert_eq!(report.console.team_prepaid_usd, Some(112.45));
        assert_eq!(report.console.billing_credits_usd, Some(47.03));
        assert_ne!(
            report.console.billing_credits_usd, report.console.team_prepaid_usd,
            "do not copy the prepaid balance onto the Billing Credits card"
        );
        let human = format_limits_human(&snap, &report.notes);
        let prepaid_line = human
            .lines()
            .find(|line| line.contains("Team prepaid remaining"))
            .expect("prepaid line");
        assert!(
            prepaid_line.contains("$112.45"),
            "prepaid line prints total.val: {prepaid_line}"
        );
        assert!(
            !prepaid_line.contains("Credits remaining"),
            "prepaid line must not use the words Credits remaining: {prepaid_line}"
        );
        assert!(
            human.contains("Billing Credits card: $47.03"),
            "card stays on the formula: {human}"
        );
        assert!(
            !human.contains("Billing Credits card: $112.45"),
            "must not paint total.val as the Billing Credits card: {human}"
        );
    }

    /// `defaultCreditsIssued` prints as default credits issued on this invoice
    /// preview. Absent cents say the issued amount was not in the preview.
    /// That line is not the granted share of dashboard Credits remaining.
    #[test]
    fn limits_json_prints_default_credits_issued_on_this_invoice_preview() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(12.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let present = ConsoleTeamPostpaidMeter {
            period_total_cents: 20_756,
            oauth_class_cents: 20_176,
            api_class_cents: 580,
            other_class_cents: 0,
            default_credits_cents: Some(150_000),
            default_credits_issued_cents: Some(20_756),
        };
        let (report, snap) = build_limits_cli_from_parts_with_postpaid(
            SamplingIdentityKind::SuperGrokSession,
            None,
            std::slice::from_ref(&input),
            true,
            Some(34_000),
            ConsoleTeamPrepaidGap::Loading,
            Some(present),
            ConsoleTeamPostpaidGap::Unavailable,
            vec![],
        );
        assert_eq!(report.console.team_default_credits_issued_usd, Some(207.56));
        let human = format_limits_human(&snap, &report.notes);
        let issued_line = human
            .lines()
            .find(|line| line.contains("Default credits issued on this invoice preview"))
            .expect("issued line");
        assert!(
            issued_line.contains("$207.56"),
            "fixture amount must print as default credits issued on this invoice preview: {issued_line}"
        );
        assert!(
            !issued_line.contains("granted share") && !issued_line.contains("Credits remaining"),
            "issued line is not the granted share of dashboard Credits remaining: {issued_line}"
        );
        assert!(
            !issued_line.to_ascii_lowercase().contains("free supergrok"),
            "must not call SuperGrok free: {issued_line}"
        );
        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert_eq!(v["console"]["teamDefaultCreditsIssuedUsd"], 207.56);
        assert!(
            !report
                .notes
                .iter()
                .any(|n| n.contains("the issued amount was not in the preview")),
            "present cents must not say the issued amount was absent: {:?}",
            report.notes
        );

        let absent = ConsoleTeamPostpaidMeter {
            period_total_cents: 20_756,
            oauth_class_cents: 20_176,
            api_class_cents: 580,
            other_class_cents: 0,
            default_credits_cents: Some(150_000),
            default_credits_issued_cents: None,
        };
        let (report, snap) = build_limits_cli_from_parts_with_postpaid(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            Some(34_000),
            ConsoleTeamPrepaidGap::Loading,
            Some(absent),
            ConsoleTeamPostpaidGap::Unavailable,
            vec![],
        );
        assert!(report.console.team_default_credits_issued_usd.is_none());
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains(
                "Default credits issued on this invoice preview: the issued amount was not in the preview."
            ),
            "absent issued cents must say the issued amount was not in the preview: {human}"
        );
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("the issued amount was not in the preview")),
            "JSON note must say the issued amount was not in the preview: {:?}",
            report.notes
        );
        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert!(
            v["console"].get("teamDefaultCreditsIssuedUsd").is_none(),
            "JSON must omit the issued dollar when the preview lacked it: {v}"
        );
    }

    /// The 30-day dashboard Credits remaining and Credits usage were not parsed.
    /// Do not print $4,164.49, $6,326.72, or a sum of the card, default credits,
    /// and the postpaid total as either dashboard figure.
    #[test]
    fn limits_printout_does_not_invent_dashboard_credits_remaining_or_usage() {
        use crate::views::limits_honesty::NOTE_DASHBOARD_THIRTY_DAY_CREDITS_NOT_PARSED;
        use crate::views::limits_snapshot::BillingCreditsCard;

        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(12.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let postpaid = ConsoleTeamPostpaidMeter {
            period_total_cents: 20_756,
            oauth_class_cents: 20_176,
            api_class_cents: 580,
            other_class_cents: 0,
            default_credits_cents: Some(150_000),
            default_credits_issued_cents: Some(20_756),
        };
        let (report, snap) = build_limits_cli_from_parts_with_postpaid(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            Some(34_000),
            ConsoleTeamPrepaidGap::Loading,
            Some(postpaid),
            ConsoleTeamPostpaidGap::Unavailable,
            vec![],
        );
        let snap = snap.with_billing_credits(BillingCreditsCard::Fetched, Some(4_703));
        let report = report_from_snapshot(&snap, report.notes);
        assert_eq!(report.console.billing_credits_usd, Some(47.03));
        assert_eq!(report.console.team_default_credits_usd, Some(1500.0));
        assert_eq!(report.console.team_postpaid_period_total_usd, Some(207.56));
        let guessed_sum: f64 = 47.03 + 1500.0 + 207.56;
        assert!(
            (guessed_sum - 1754.59).abs() < 0.001,
            "fixture sum of card, default credits, and postpaid total is 1754.59, not a dashboard figure"
        );
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.as_str() == NOTE_DASHBOARD_THIRTY_DAY_CREDITS_NOT_PARSED),
            "JSON note must say the 30-day dashboard figures were not parsed: {:?}",
            report.notes
        );
        assert_eq!(
            report
                .notes
                .iter()
                .filter(|n| n.as_str() == NOTE_DASHBOARD_THIRTY_DAY_CREDITS_NOT_PARSED)
                .count(),
            1,
            "one JSON note for the unparsed dashboard figures: {:?}",
            report.notes
        );
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains(NOTE_DASHBOARD_THIRTY_DAY_CREDITS_NOT_PARSED),
            "human sentence must say the 30-day dashboard figures were not parsed: {human}"
        );
        let pretty = format_limits_json_pretty(&report).expect("json");
        for surface in [&human, &pretty] {
            assert!(
                !surface.contains("4,164.49")
                    && !surface.contains("4164.49")
                    && !surface.contains("$4164.49"),
                "must not print dashboard Credits remaining $4,164.49: {surface}"
            );
            assert!(
                !surface.contains("6,326.72")
                    && !surface.contains("6326.72")
                    && !surface.contains("$6326.72"),
                "must not print dashboard Credits usage $6,326.72: {surface}"
            );
            assert!(
                !surface.contains("1754.59") && !surface.contains("1,754.59"),
                "must not print a guessed sum of the card, default credits, and the postpaid total: {surface}"
            );
        }
        for line in human.lines().chain(pretty.lines()) {
            let presents_dashboard =
                line.contains("Credits remaining") || line.contains("Credits usage");
            let presents_guessed_sum = line.contains("1754.59") || line.contains("1,754.59");
            assert!(
                !(presents_dashboard && presents_guessed_sum),
                "must not present the guessed sum as dashboard Credits remaining or Credits usage: {line}"
            );
            assert!(
                !(presents_dashboard && (line.contains("4164.49") || line.contains("6326.72"))),
                "must not present the operator dashboard dollars as a parsed figure: {line}"
            );
        }
    }

    /// Named contract: `grok-oss limits --json` names printout vs Usage,
    /// fail-open, named commands, and that `console.isLive` is sampler
    /// identity. Combined remaining is not grok.com Usage. Do not invent
    /// remaining. Do not call any pool used up from this printout.
    #[test]
    fn limits_json_names_printout_not_usage_fail_open_and_named_commands() {
        use crate::views::limits_honesty::{
            CONSOLE_IS_LIVE_MEANING, LIMITS_NAMED_COMMANDS, NOTE_LIMITS_PRINTOUT_NOT_USAGE,
            copy_names_limits_tool_fail_open,
        };

        let input = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(27.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert!(
            report.printout_not_billing_truth,
            "JSON must flag client printout, not xAI billing truth"
        );
        assert_eq!(report.named_commands, LIMITS_NAMED_COMMANDS);
        assert!(
            !report.console.is_live,
            "fixture stays SuperGrok session; isLive false is sampler identity, not unused credits"
        );
        assert_eq!(report.console.is_live_meaning, CONSOLE_IS_LIVE_MEANING);
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.as_str() == NOTE_LIMITS_PRINTOUT_NOT_USAGE),
            "JSON notes must carry the fail-open banner: {:?}",
            report.notes
        );
        assert!(
            copy_names_limits_tool_fail_open(NOTE_LIMITS_PRINTOUT_NOT_USAGE),
            "banner must keep the fail-open contract"
        );

        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert_eq!(v["printoutNotBillingTruth"], true);
        assert_eq!(
            v["namedCommands"],
            serde_json::json!([
                "stay-supergrok",
                "use-console",
                "meter included|dollar-credits|console|combined",
                "refresh",
            ])
        );
        assert_eq!(
            v["console"]["isLiveMeaning"],
            "sampler identity, not proof that credits are not being used"
        );
        assert_eq!(v["console"]["isLive"], serde_json::Value::Bool(false));
        let human = format_limits_human(&snap, &report.notes);
        let fail_open_at = human
            .find(NOTE_LIMITS_PRINTOUT_NOT_USAGE)
            .expect("human CLI must print the fail-open banner");
        let pct_at = human.find("27%").expect("fixture percent");
        assert!(
            fail_open_at < pct_at,
            "human JSON companion must still lead with printout vs Usage:\n{human}"
        );
    }

    /// Named contract (P3/P5): included SuperGrok period limits still have room,
    /// and SuperGrok dollar credits are on the account.
    /// `activeDriver` is included SuperGrok period limits (not SuperGrok dollar credits, not console).
    #[test]
    fn limits_json_active_driver_free_period_with_dollar_credits_on_account() {
        let mut b = bal(6.0);
        b.prepaid_balance_cents = Some(10_029);
        let input = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(b),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
            &[input],
            true,
            Some(34_000), // team prepaid known; not active driver
            ConsoleTeamPrepaidGap::Loading,
            vec![],
        );
        assert_eq!(report.active_driver, "supergrok_free_period");
        assert!(
            report.active_driver_label.contains("SuperGrok period"),
            "label: {}",
            report.active_driver_label
        );
        assert_eq!(report.live_sampling, "supergrok_session");
        assert!(!report.console.is_live);
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains("Active: SuperGrok period"),
            "human text must lead with the active included SuperGrok period limits: {human}"
        );
        assert!(
            !human.contains("Active: SuperGrok extras") && !human.contains("Active: console key"),
            "must not claim SuperGrok dollar credits or the console key are active while included SuperGrok period limits still have room: {human}"
        );
    }

    /// Named contract: included SuperGrok period limits are full and SuperGrok dollar credits are on the account.
    /// `activeDriver` wire value is `supergrok_extras` (SuperGrok dollar credits, not a nickname).
    #[test]
    fn limits_json_active_driver_dollar_credits_afterburner() {
        let mut b = bal(100.0);
        b.prepaid_balance_cents = Some(453);
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(b),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert_eq!(report.active_driver, "supergrok_extras");
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains("Active: SuperGrok dollar credits"),
            "after-burner human: {human}"
        );
        assert!(
            !human.contains("Active: SuperGrok extras"),
            "/limits Active line must not teach extras as a nickname: {human}"
        );
    }

    /// Named contract: JSON `active_driver_label` honors the same
    /// `meter_source` pin as human CLI and TUI **Active:**. Wire
    /// `active_driver` stays Design A spend-order. grok-oss limits JSON is a
    /// client printout, not xAI billing truth. SuperGrok is paid. Do not
    /// invent remaining. Do not call any pool used up. Combined only when
    /// remaining is across distinct SuperGrok identities.
    #[test]
    fn json_active_driver_label_honors_meter_source_pin() {
        use crate::views::limits_snapshot::active_driver_line_for_snapshot_with_meter_source;
        use xai_grok_shell::auth::limits_pins::MeterSource;

        let mut b = bal(6.0);
        b.prepaid_balance_cents = Some(10_029);
        let input = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(b),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (_, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("business"),
            &[input],
            true,
            Some(34_000),
            ConsoleTeamPrepaidGap::Loading,
            vec![],
        );

        let dollars =
            report_from_snapshot_with_meter_source(&snap, vec![], Some(MeterSource::DollarCredits));
        assert_eq!(
            dollars.active_driver, "supergrok_free_period",
            "wire active_driver stays Design A spend-order"
        );
        assert_eq!(
            dollars.active_driver_label, "Active: SuperGrok dollar credits",
            "dollar-credits pin JSON label must match human Active:"
        );
        assert_eq!(
            dollars.active_driver_label,
            active_driver_line_for_snapshot_with_meter_source(
                &snap,
                Some(MeterSource::DollarCredits)
            ),
            "JSON label must match human CLI/TUI Active: for the same pin"
        );
        assert!(
            !dollars
                .active_driver_label
                .to_ascii_lowercase()
                .contains("extras"),
            "must not teach extras as a nickname: {}",
            dollars.active_driver_label
        );

        let console =
            report_from_snapshot_with_meter_source(&snap, vec![], Some(MeterSource::Console));
        assert_eq!(
            console.active_driver_label, "Active: console team prepaid / console API credits",
            "console pin JSON label must be complete American English: {}",
            console.active_driver_label
        );
        assert_eq!(console.active_driver, "supergrok_free_period");

        let included =
            report_from_snapshot_with_meter_source(&snap, vec![], Some(MeterSource::Included));
        assert_eq!(included.active_driver_label, "Active: SuperGrok period");

        let none = report_from_snapshot(&snap, vec![]);
        assert_eq!(
            none.active_driver_label, "Active: SuperGrok period",
            "no pin stays Design A: {}",
            none.active_driver_label
        );

        let one_combined =
            report_from_snapshot_with_meter_source(&snap, vec![], Some(MeterSource::Combined));
        assert_eq!(
            one_combined.active_driver_label, "Active: SuperGrok period",
            "combined pin plus one honest pool must not invent combined: {}",
            one_combined.active_driver_label
        );
        assert!(
            !one_combined
                .active_driver_label
                .to_ascii_lowercase()
                .contains("combined"),
            "combined pin with one honest pool must not name combined: {}",
            one_combined.active_driver_label
        );

        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(40.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(bal(10.0)),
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
        let dual_report =
            report_from_snapshot_with_meter_source(&dual, vec![], Some(MeterSource::Combined));
        assert_eq!(
            dual_report.active_driver_label, "Active: combined",
            "combined pin plus two SuperGrok identities must name combined: {}",
            dual_report.active_driver_label
        );
        assert!(
            !dual_report.active_driver_label.contains("personal")
                && !dual_report.active_driver_label.contains("business"),
            "JSON combined must not flatten two identities into one workspace word: {}",
            dual_report.active_driver_label
        );
    }

    /// Named contract: wire productUsage Build % surfaces on limits JSON when set.
    #[test]
    fn json_report_includes_grok_build_usage_pct_when_applied() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(65.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (mut report, _snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            false,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        apply_grok_build_usage_pcts(&mut report, &[Some(61.2)]);
        assert_eq!(
            report.supergrok.principals[0].grok_build_usage_pct,
            Some(61.2)
        );
        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert_eq!(v["supergrok"]["principals"][0]["includedUsedPct"], 65.0);
        assert_eq!(v["supergrok"]["principals"][0]["grokBuildUsagePct"], 61.2);
    }

    /// In-TUI `/limits --json` path: Build % on cached CreditBalance surfaces
    /// via report_from_snapshot (parity with CLI apply, no invent).
    #[test]
    fn report_from_snapshot_includes_grok_build_usage_pct_from_balance() {
        let mut balance = bal(65.0);
        balance.grok_build_usage_pct = Some(61.2);
        let input = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(balance),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, _snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            false,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert_eq!(
            report.supergrok.principals[0].grok_build_usage_pct,
            Some(61.2),
            "snapshot path must carry Build % without apply_grok_build_usage_pcts"
        );
        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert_eq!(v["supergrok"]["principals"][0]["grokBuildUsagePct"], 61.2);
    }

    /// Dual SuperGrok: Build % attaches by principal index (no swap); None omitted.
    #[test]
    fn apply_grok_build_usage_pcts_dual_principals_keeps_index_order() {
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(10.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(bal(90.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (mut report, _snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[personal, business],
            false,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        apply_grok_build_usage_pcts(&mut report, &[Some(10.0), Some(90.0)]);
        assert_eq!(report.supergrok.principals.len(), 2);
        assert_eq!(
            report.supergrok.principals[0].grok_build_usage_pct,
            Some(10.0),
            "personal index 0"
        );
        assert_eq!(
            report.supergrok.principals[1].grok_build_usage_pct,
            Some(90.0),
            "business index 1"
        );
        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert_eq!(v["supergrok"]["principals"][0]["grokBuildUsagePct"], 10.0);
        assert_eq!(v["supergrok"]["principals"][1]["grokBuildUsagePct"], 90.0);

        // None slot stays omitted in JSON (skip_serializing_if).
        let (mut report2, _) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[
                PrincipalLimitsInput {
                    label: "SuperGrok (personal)".into(),
                    role_label: Some("personal".into()),
                    balance: Some(bal(10.0)),
                    autotopup: None,
                    included_billing_only: false,
                    poll_succeeded: None,
                    poll_error_class: None,
                },
                PrincipalLimitsInput {
                    label: "SuperGrok (business)".into(),
                    role_label: Some("business".into()),
                    balance: Some(bal(20.0)),
                    autotopup: None,
                    included_billing_only: false,
                    poll_succeeded: None,
                    poll_error_class: None,
                },
            ],
            false,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        apply_grok_build_usage_pcts(&mut report2, &[Some(33.0), None]);
        assert_eq!(
            report2.supergrok.principals[0].grok_build_usage_pct,
            Some(33.0)
        );
        assert_eq!(report2.supergrok.principals[1].grok_build_usage_pct, None);
        let pretty2 = format_limits_json_pretty(&report2).expect("json");
        let v2: serde_json::Value = serde_json::from_str(&pretty2).expect("parse");
        assert_eq!(v2["supergrok"]["principals"][0]["grokBuildUsagePct"], 33.0);
        assert!(
            v2["supergrok"]["principals"][1]
                .get("grokBuildUsagePct")
                .is_none(),
            "None Build % omitted: {v2}"
        );
    }

    #[test]
    fn dual_principals_stack_in_report() {
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(10.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(CreditBalance {
                prepaid_balance_cents: None,
                ..bal(10.0)
            }),
            autotopup: None,
            included_billing_only: true,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[personal, business],
            false,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert_eq!(report.supergrok.principals.len(), 2);
        let human = format_limits_human(&snap, &[]);
        assert!(human.contains("SuperGrok (personal):"), "{human}");
        assert!(human.contains("SuperGrok (business):"), "{human}");
    }

    /// Named contract (Slice A): both stored SuperGrok slots appear in
    /// `limits --json` as two principals plus a discovered-identities block
    /// (role + fingerprint, no secrets).
    #[test]
    fn limits_json_lists_two_supergrok_principals_when_both_slots_exist() {
        use crate::views::limits_snapshot::DiscoveredSupergrokSession;

        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(10.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let business = PrincipalLimitsInput {
            label: "SuperGrok (business)".into(),
            role_label: Some("business".into()),
            balance: Some(bal(20.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[personal, business],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert_eq!(
            report.supergrok.principals.len(),
            2,
            "both SuperGrok slots must appear as principals"
        );
        let roles: Vec<Option<&str>> = report
            .supergrok
            .principals
            .iter()
            .map(|p| p.role.as_deref())
            .collect();
        assert!(
            roles.contains(&Some("personal")) && roles.contains(&Some("business")),
            "must name personal and business: {roles:?}"
        );
        assert_eq!(
            report.discovered_identities.supergrok_sessions.len(),
            2,
            "discovered identities must list both stored SuperGrok sessions: {:?}",
            report.discovered_identities
        );
        let discovered_roles: Vec<&str> = report
            .discovered_identities
            .supergrok_sessions
            .iter()
            .map(|s| s.role.as_str())
            .collect();
        assert!(
            discovered_roles.contains(&"personal") && discovered_roles.contains(&"business"),
            "discovered identities must name both roles: {discovered_roles:?}"
        );
        assert!(
            !report.discovered_identities.only_one_supergrok_session,
            "two slots is not a single SuperGrok session: {:?}",
            report.discovered_identities
        );
        assert!(
            report.discovered_identities.honesty.is_none(),
            "must not claim a single-session blind spot when both slots exist: {:?}",
            report.discovered_identities
        );

        let fp_p = xai_grok_shell::auth::fingerprint_session_token("personal-jwt-never-print");
        let fp_b = xai_grok_shell::auth::fingerprint_session_token("business-jwt-never-print");
        let fp_c = xai_grok_shell::auth::fingerprint_console_key("console-key-never-print");
        let snap = snap.with_discovered_identities(DiscoveredIdentities::from_sessions(
            vec![
                DiscoveredSupergrokSession {
                    role: "personal".into(),
                    fingerprint: Some(fp_p.clone()),
                    mode: Some("oidc".into()),
                    email: None,
                },
                DiscoveredSupergrokSession {
                    role: "business".into(),
                    fingerprint: Some(fp_b.clone()),
                    mode: Some("oidc".into()),
                    email: None,
                },
            ],
            vec![fp_c.clone()],
        ));
        let report = report_from_snapshot(&snap, report.notes);
        let pretty = format_limits_json_pretty(&report).expect("json");
        assert!(pretty.contains(&fp_p), "personal fingerprint: {pretty}");
        assert!(pretty.contains(&fp_b), "business fingerprint: {pretty}");
        assert!(pretty.contains(&fp_c), "console fingerprint: {pretty}");
        assert!(
            !pretty.contains("never-print") && !pretty.contains("personal-jwt"),
            "must not dump session secrets: {pretty}"
        );
        let human = format_limits_human(&snap, &report.notes);
        assert!(human.contains("Discovered identities"), "{human}");
        assert!(human.contains("SuperGrok (personal)"), "{human}");
        assert!(human.contains("SuperGrok (business)"), "{human}");
        assert!(human.contains(&fp_p) && human.contains(&fp_b), "{human}");
    }

    /// Named contract (Slice A): one stored SuperGrok session must not invent
    /// a Business / Team row. Honesty names the second grok-oss login.
    #[test]
    fn limits_json_honest_single_supergrok_session_cannot_see_team_plan() {
        let personal = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(42.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: Some(true),
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[personal],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            vec![],
        );
        assert_eq!(
            report.supergrok.principals.len(),
            1,
            "one stored session is one principal: {:?}",
            report.supergrok.principals
        );
        assert_eq!(
            report.supergrok.principals[0].role.as_deref(),
            Some("personal")
        );
        assert!(
            report
                .supergrok
                .principals
                .iter()
                .all(|p| p.role.as_deref() != Some("business")),
            "must not invent a Business principal: {:?}",
            report.supergrok.principals
        );
        assert!(
            report.discovered_identities.only_one_supergrok_session,
            "one slot must be marked as a single SuperGrok session: {:?}",
            report.discovered_identities
        );
        assert_eq!(
            report.discovered_identities.supergrok_sessions.len(),
            1,
            "must not invent a second SuperGrok session: {:?}",
            report.discovered_identities
        );
        assert_eq!(
            report.discovered_identities.supergrok_sessions[0].role,
            "personal"
        );
        assert!(
            report
                .discovered_identities
                .supergrok_sessions
                .iter()
                .all(|s| s.role != "business"),
            "must not invent a Business discovered row: {:?}",
            report.discovered_identities
        );
        let note = xai_grok_shell::auth::NOTE_SINGLE_SUPERGROK_SESSION_CANNOT_SEE_TEAM_PLAN;
        assert_eq!(
            report.discovered_identities.honesty.as_deref(),
            Some(note),
            "single-session honesty: {:?}",
            report.discovered_identities
        );
        let pretty = format_limits_json_pretty(&report).expect("json");
        let lower = pretty.to_ascii_lowercase();
        assert!(
            !lower.contains("\"role\": \"business\"") && !lower.contains("\"business\""),
            "JSON must not invent a Business / Team plan: {pretty}"
        );
        let human = format_limits_human(&snap, &report.notes);
        assert!(
            !human.contains("SuperGrok (business)"),
            "human /limits must not invent a Business row: {human}"
        );
        assert!(
            human.contains(note),
            "human /limits must say included SuperGrok period limits can only be checked for that login: {human}"
        );
        assert!(
            human.contains("Discovered identities"),
            "human /limits must surface discovered identities: {human}"
        );
    }

    /// Named contract (Slice 3 M3): postpaid OAuth/API under console family in
    /// `limits --json`, distinct from prepaid $ and SuperGrok extras; C6 honesty
    /// when SuperGrok live + OAuth dominates.
    #[test]
    fn limits_json_surfaces_postpaid_oauth_vs_api_and_c6_honesty() {
        use crate::views::limits_honesty::NOTE_SESSION_CAN_MOVE_TEAM_USAGE_DOLLARS;

        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(65.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let postpaid = ConsoleTeamPostpaidMeter {
            period_total_cents: 20_756,
            oauth_class_cents: 20_176,
            api_class_cents: 580,
            other_class_cents: 0,
            default_credits_cents: Some(150_000),
            default_credits_issued_cents: None,
        };
        let (report, snap) = build_limits_cli_from_parts_with_postpaid(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            Some(34_000), // prepaid remaining distinct from postpaid totals
            ConsoleTeamPrepaidGap::Loading,
            Some(postpaid),
            ConsoleTeamPostpaidGap::Unavailable,
            vec![],
        );
        assert_eq!(report.console.team_prepaid_usd, Some(340.0));
        assert_eq!(report.console.team_postpaid_period_total_usd, Some(207.56));
        assert_eq!(report.console.team_postpaid_oauth_class_usd, Some(201.76));
        assert_eq!(report.console.team_postpaid_api_class_usd, Some(5.80));
        assert_eq!(report.console.team_default_credits_usd, Some(1500.0));
        assert!(
            report.console.team_postpaid_gap.is_none(),
            "gap omitted when postpaid present"
        );
        assert!(
            report
                .notes
                .iter()
                .any(|n| n == NOTE_SESSION_CAN_MOVE_TEAM_USAGE_DOLLARS),
            "C6 honesty when SuperGrok live + OAuth dominates: {:?}",
            report.notes
        );
        assert!(
            report.notes.iter().any(|n| {
                n.contains("intent chrome")
                    || n.contains("spend-order driver")
                    || n.contains("not proof of which wallet")
            }),
            "intent-not-settlement honesty when SuperGrok live + team meters: {:?}",
            report.notes
        );

        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert_eq!(v["console"]["teamPrepaidUsd"], 340.0);
        assert_eq!(v["console"]["teamPostpaidPeriodTotalUsd"], 207.56);
        assert_eq!(v["console"]["teamPostpaidOauthClassUsd"], 201.76);
        assert_eq!(v["console"]["teamPostpaidApiClassUsd"], 5.80);
        assert_eq!(v["console"]["teamDefaultCreditsUsd"], 1500.0);
        assert!(
            v["console"].get("teamPostpaidGap").is_none(),
            "no postpaid gap when meter present: {v}"
        );

        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains("Team postpaid OAuth / Grok Build class:")
                || human.contains("Team postpaid OAuth class:"),
            "human names OAuth class: {human}"
        );
        assert!(
            human.contains("Team postpaid API class:"),
            "human names API class: {human}"
        );
        assert!(
            human.contains("team Usage dollars") || human.contains("OAuth / Grok Build"),
            "human surfaces C6 honesty: {human}"
        );
        // Prepaid balance still distinct.
        assert!(
            human.contains("Team prepaid remaining: $340")
                || human.contains("Team prepaid remaining: $340.00"),
            "prepaid balance line still present: {human}"
        );
        // Item 5b: default credits own line, not folded into prepaid $340.
        assert!(
            human.contains(
                "Team default credits (postpaid preview defaultCredits; not Credits remaining; not the prepaid wallet): $1500"
            ) || human.contains(
                "Team default credits (postpaid preview defaultCredits; not Credits remaining; not the prepaid wallet): $1500.00"
            ),
            "default credits must be postpaid preview defaultCredits, not Credits remaining, and not the prepaid wallet: {human}"
        );
        assert!(
            !human.contains("dashboard allotment"),
            "dashboard allotment wording is the defect: {human}"
        );
        assert!(
            !human.contains("Team prepaid remaining: $1500"),
            "must not fold default credits into prepaid Balance line: {human}"
        );
    }

    /// Named contract (Item 5a/5b): usage series summary + default credits stay
    /// distinct from prepaid wallet dollars.
    #[test]
    fn limits_json_and_human_surface_usage_series_and_default_credits() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(65.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let postpaid = ConsoleTeamPostpaidMeter {
            period_total_cents: 20_756,
            oauth_class_cents: 20_176,
            api_class_cents: 580,
            other_class_cents: 0,
            default_credits_cents: Some(150_000),
            default_credits_issued_cents: None,
        };
        let series = ConsoleTeamUsageSeriesSummary {
            start_time: "2026-07-28 00:00:00".into(),
            end_time: "2026-08-04 00:00:00".into(),
            timezone: "Etc/GMT".into(),
            oauth_class_usd: 15.0,
            api_class_usd: 2.5,
            other_class_usd: 0.0,
            top_rows: vec![crate::views::limits_snapshot::ConsoleTeamUsageSeriesRow {
                label: "Grok Build OAuth grok-4.5-build".into(),
                class_wire: "oauth_grok_build",
                total_usd: 15.0,
            }],
            limit_reached: false,
        };
        let (report, snap) = build_limits_cli_from_parts_with_postpaid(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            true,
            Some(34_000),
            ConsoleTeamPrepaidGap::Loading,
            Some(postpaid),
            ConsoleTeamPostpaidGap::Unavailable,
            vec![],
        );
        let snap = snap.with_console_usage_series(Some(series));
        let report = report_from_snapshot(&snap, report.notes);

        assert_eq!(report.console.team_default_credits_usd, Some(1500.0));
        assert_eq!(report.console.team_usage_series_oauth_class_usd, Some(15.0));
        assert_eq!(report.console.team_usage_series_api_class_usd, Some(2.5));
        assert_eq!(
            report.console.team_usage_series_start_time.as_deref(),
            Some("2026-07-28 00:00:00")
        );

        let pretty = format_limits_json_pretty(&report).expect("json");
        let v: serde_json::Value = serde_json::from_str(&pretty).expect("parse");
        assert_eq!(v["console"]["teamDefaultCreditsUsd"], 1500.0);
        assert_eq!(v["console"]["teamUsageSeriesOauthClassUsd"], 15.0);
        assert_eq!(v["console"]["teamUsageSeriesApiClassUsd"], 2.5);
        assert_eq!(v["console"]["teamPrepaidUsd"], 340.0);

        let human = format_limits_human(&snap, &report.notes);
        assert!(
            human.contains("Team usage series"),
            "human names usage series: {human}"
        );
        assert!(
            human.contains("OAuth / Grok Build class: $15"),
            "series OAuth class: {human}"
        );
        assert!(
            human.contains("API-key class: $2.50") || human.contains("API-key class: $2.5"),
            "series API class: {human}"
        );
        assert!(
            human.contains(
                "Team default credits (postpaid preview defaultCredits; not Credits remaining; not the prepaid wallet)"
            ),
            "default credits full label: {human}"
        );
        assert!(
            !human.contains("dashboard allotment"),
            "dashboard allotment wording is the defect: {human}"
        );
        assert!(
            human.contains("Team prepaid remaining: $340")
                || human.contains("Team prepaid remaining: $340.00"),
            "prepaid stays $340: {human}"
        );
    }

    /// Named contract: no management key → postpaid gap in JSON (no invented $).
    #[test]
    fn limits_json_postpaid_gap_when_no_management_key() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok".into(),
            role_label: None,
            balance: Some(bal(10.0)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts_with_postpaid(
            SamplingIdentityKind::SuperGrokSession,
            None,
            &[input],
            false,
            None,
            ConsoleTeamPrepaidGap::MissingManagementKey,
            None,
            ConsoleTeamPostpaidGap::MissingManagementKey,
            vec![],
        );
        assert_eq!(report.console.team_postpaid_gap, Some("no_management_key"));
        assert!(report.console.team_postpaid_period_total_usd.is_none());
        assert!(report.console.team_postpaid_oauth_class_usd.is_none());
        assert!(
            report.console.team_postpaid_api_class_usd.is_none(),
            "api class must be absent when postpaid gap is set"
        );
        let human = format_limits_human(&snap, &[]);
        assert!(
            human.contains("Team postpaid: needs management key"),
            "human postpaid gap: {human}"
        );
        // No C6 without OAuth evidence (C6 phrase, not the always-on license note
        // that also mentions team Usage dollars as the real settlement surface).
        assert!(
            !report
                .notes
                .iter()
                .any(|n| n.contains("can still move team Usage dollars")),
            "must not invent C6 without postpaid: {:?}",
            report.notes
        );
    }

    // ----- Slice E2: limits-first path certainty checker ---------------------

    fn limits_first_auto_ctx() -> LimitsFirstPathCheckContext {
        LimitsFirstPathCheckContext {
            auto_use_included_limits: true,
            preferred_is_api_key: false,
        }
    }

    fn sample_limits_json(
        live_sampling: &str,
        console_is_live: bool,
        included_used_pct: Option<f64>,
    ) -> serde_json::Value {
        let mut principal = serde_json::json!({
            "label": "SuperGrok (business)",
            "role": "business",
            "dollarCreditsObserved": true,
            "dollarCreditsUsd": 100.29
        });
        if let Some(pct) = included_used_pct {
            principal["includedUsedPct"] = serde_json::json!(pct);
            principal["includedRemainingPct"] =
                serde_json::json!(((100.0 - pct).floor() as i64).max(0));
        }
        serde_json::json!({
            "schemaVersion": "1",
            "liveSampling": live_sampling,
            "liveSamplingLabel": format!("Live sampling: {live_sampling}"),
            "supergrok": {
                "principals": [principal],
                "sharedUnifiedPool": true
            },
            "console": {
                "keyAvailable": true,
                "isLive": console_is_live,
                "teamPrepaidUsd": 340.0
            }
        })
    }

    /// Named contract (E2 / C1): SuperGrok session primary while included
    /// weekly used is below 100% under limits-first → Ok.
    #[test]
    fn check_limits_first_ok_when_supergrok_live_and_included_below_100() {
        let v = sample_limits_json("supergrok_session", false, Some(66.0));
        let r = check_limits_first_path_json(&v, limits_first_auto_ctx());
        assert_eq!(r, LimitsFirstPathCheck::Ok, "{r:?}");
        assert!(r.is_ok());
    }

    /// Named contract (E2 / C1 fail): console live primary while included
    /// weekly used is still below 100% under limits-first → Fail.
    #[test]
    fn check_limits_first_fails_when_console_live_and_included_below_100() {
        let v = sample_limits_json("console_key", true, Some(66.0));
        let r = check_limits_first_path_json(&v, limits_first_auto_ctx());
        assert!(r.is_fail(), "expected Fail, got {r:?}");
        match r {
            LimitsFirstPathCheck::Fail { message } => {
                assert!(
                    message.contains("console is live primary"),
                    "message names console: {message}"
                );
                assert!(
                    message.contains("below 100"),
                    "message names included weekly: {message}"
                );
                assert!(
                    message.contains("66"),
                    "message includes observed pct: {message}"
                );
            }
            other => panic!("expected Fail, got {other:?}"),
        }
    }

    /// Named contract: liveSampling=console_key alone is enough to fail even
    /// if console.isLive were inconsistent/false.
    #[test]
    fn check_limits_first_fails_on_console_key_wire_even_if_is_live_false() {
        let v = sample_limits_json("console_key", false, Some(42.0));
        let r = check_limits_first_path_json(&v, limits_first_auto_ctx());
        assert!(r.is_fail(), "{r:?}");
    }

    /// Named contract: console.isLive alone fails even if liveSampling still
    /// says SuperGrok (inconsistent / wrong primary).
    #[test]
    fn check_limits_first_fails_on_console_is_live_even_if_wire_says_session() {
        let v = sample_limits_json("supergrok_session", true, Some(10.0));
        let r = check_limits_first_path_json(&v, limits_first_auto_ctx());
        assert!(r.is_fail(), "{r:?}");
    }

    /// Named contract: preferred_method=api_key pins console by design → skip.
    #[test]
    fn check_limits_first_skips_when_preferred_is_api_key() {
        let v = sample_limits_json("console_key", true, Some(50.0));
        let r = check_limits_first_path_json(
            &v,
            LimitsFirstPathCheckContext {
                auto_use_included_limits: true,
                preferred_is_api_key: true,
            },
        );
        assert_eq!(
            r,
            LimitsFirstPathCheck::Skipped {
                reason: "preferred_method=api_key pins console by design"
            }
        );
        assert!(r.is_ok());
    }

    /// Named contract: limits-first off → skip (classic dual-auth path).
    #[test]
    fn check_limits_first_skips_when_auto_use_off() {
        let v = sample_limits_json("console_key", true, Some(50.0));
        let r = check_limits_first_path_json(
            &v,
            LimitsFirstPathCheckContext {
                auto_use_included_limits: false,
                preferred_is_api_key: false,
            },
        );
        assert_eq!(
            r,
            LimitsFirstPathCheck::Skipped {
                reason: "auto_use_included_limits is off"
            }
        );
    }

    /// Named contract: included weekly used ≥ 100% → checker does not claim
    /// C1 violation (step 2/3 may put console primary when extras gone).
    #[test]
    fn check_limits_first_ok_when_included_full_even_if_console_live() {
        let v = sample_limits_json("console_key", true, Some(100.0));
        let r = check_limits_first_path_json(&v, limits_first_auto_ctx());
        assert_eq!(r, LimitsFirstPathCheck::Ok, "{r:?}");
    }

    /// Named contract: no includedUsedPct on wire → do not invent a fail.
    #[test]
    fn check_limits_first_ok_when_included_pct_unknown() {
        let v = sample_limits_json("console_key", true, None);
        let r = check_limits_first_path_json(&v, limits_first_auto_ctx());
        assert_eq!(r, LimitsFirstPathCheck::Ok, "{r:?}");
    }

    /// Named contract: any principal with included used below 100% is enough.
    #[test]
    fn check_limits_first_uses_any_principal_below_100() {
        let v = serde_json::json!({
            "schemaVersion": "1",
            "liveSampling": "console_key",
            "liveSamplingLabel": "Live sampling: console key",
            "supergrok": {
                "principals": [
                    {
                        "label": "SuperGrok (personal)",
                        "includedUsedPct": 100.0,
                        "dollarCreditsObserved": false
                    },
                    {
                        "label": "SuperGrok (business)",
                        "includedUsedPct": 66.0,
                        "dollarCreditsObserved": false
                    }
                ],
                "sharedUnifiedPool": true
            },
            "console": { "keyAvailable": true, "isLive": true }
        });
        let r = check_limits_first_path_json(&v, limits_first_auto_ctx());
        assert!(r.is_fail(), "any principal below 100 must fail: {r:?}");
    }

    /// Named contract: JSON string entry point used by live recipes.
    #[test]
    fn check_limits_first_path_json_str_parses_and_passes() {
        let v = sample_limits_json("supergrok_session", false, Some(66.0));
        let s = serde_json::to_string_pretty(&v).expect("serialize");
        let r = check_limits_first_path_json_str(&s, limits_first_auto_ctx()).expect("parse");
        assert_eq!(r, LimitsFirstPathCheck::Ok);
    }

    #[test]
    fn check_limits_first_path_json_str_rejects_garbage() {
        let err = check_limits_first_path_json_str("not-json", limits_first_auto_ctx())
            .expect_err("garbage");
        assert!(err.contains("parse error"), "{err}");
    }

    /// Live operator gate (not default CI). Set `LIMITS_FIRST_JSON` to a path
    /// holding `grok limits --json` output (or the JSON text itself when the
    /// path is `-` and stdin is not available — prefer a temp file).
    ///
    /// Env:
    /// - `LIMITS_FIRST_JSON` — required path to JSON file
    /// - `LIMITS_FIRST_AUTO_USE` — default `1` (on). Set `0` to force skip path.
    /// - `LIMITS_FIRST_PREFERRED_API_KEY` — default `0`. Set `1` if preferred is
    ///   api_key (expect skip / no fail).
    ///
    /// Run via `just check-limits-first-live` (rebuild first).
    #[test]
    #[ignore = "live: set LIMITS_FIRST_JSON to limits --json output path"]
    fn live_check_limits_first_from_env_json() {
        let path = std::env::var("LIMITS_FIRST_JSON")
            .expect("LIMITS_FIRST_JSON must point at a file with `grok limits --json` output");
        let json = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read LIMITS_FIRST_JSON={path}: {e}"));
        let auto = std::env::var("LIMITS_FIRST_AUTO_USE")
            .map(|v| v != "0" && v != "false")
            .unwrap_or(true);
        let preferred_api = std::env::var("LIMITS_FIRST_PREFERRED_API_KEY")
            .map(|v| v == "1" || v == "true")
            .unwrap_or(false);
        let ctx = LimitsFirstPathCheckContext {
            auto_use_included_limits: auto,
            preferred_is_api_key: preferred_api,
        };
        let result = check_limits_first_path_json_str(&json, ctx).unwrap_or_else(|e| panic!("{e}"));
        match result {
            LimitsFirstPathCheck::Ok => {
                eprintln!("limits-first path check: Ok");
            }
            LimitsFirstPathCheck::Skipped { reason } => {
                eprintln!("limits-first path check: Skipped ({reason})");
            }
            LimitsFirstPathCheck::Fail { message } => {
                panic!("{message}");
            }
        }
    }

    // ----- Multipoll pure classification (fixtures, no network) -------------

    /// Named contract: console is live while included SuperGrok period limits still have room.
    /// The multipoll path fails (P1).
    #[test]
    fn multipoll_path_fail_when_console_live_under_free_period_headroom() {
        let a = sample_limits_json("console_key", true, Some(6.0));
        let b = sample_limits_json("console_key", true, Some(6.0));
        let class = classify_multipoll_samples(&[a, b], limits_first_auto_ctx());
        assert!(class.path.is_fail(), "path must fail: {:?}", class.path);
        assert!(!class.path_ok());
        assert_eq!(class.exit_code(), 1);
        assert_eq!(class.free_period, FreePeriodSeriesClass::Flat);
    }

    /// Named contract: included SuperGrok period limits used % stays flat across samples.
    /// That is P2 flat (measurement). Path OK still exits 0.
    #[test]
    fn multipoll_free_period_flat_measurement_exit_zero_when_path_ok() {
        let a = sample_limits_json("supergrok_session", false, Some(6.0));
        let b = sample_limits_json("supergrok_session", false, Some(6.0));
        let class = classify_multipoll_samples(&[a, b], limits_first_auto_ctx());
        assert_eq!(class.path, LimitsFirstPathCheck::Ok);
        assert!(class.path_ok());
        assert_eq!(class.free_period, FreePeriodSeriesClass::Flat);
        assert!(!class.free_period_stepped());
        assert_eq!(
            class.exit_code(),
            0,
            "flat included SuperGrok period limits must not fail the exit"
        );
    }

    /// Named contract: included SuperGrok period limits used % steps. That is P2 stepped.
    #[test]
    fn multipoll_free_period_stepped_measurement() {
        let a = sample_limits_json("supergrok_session", false, Some(6.0));
        let b = sample_limits_json("supergrok_session", false, Some(7.0));
        let class = classify_multipoll_samples(&[a, b], limits_first_auto_ctx());
        assert!(class.path_ok());
        assert_eq!(class.free_period, FreePeriodSeriesClass::Stepped);
        assert!(class.free_period_stepped());
        assert_eq!(class.exit_code(), 0);
    }

    /// Named contract: path OK and included SuperGrok period limits staying flat still exit 0.
    /// P1 and P2 stay separate. A flat period alone never fails the process.
    #[test]
    fn multipoll_path_ok_plus_flat_still_exit_zero() {
        let a = sample_limits_json("supergrok_session", false, Some(66.0));
        let b = sample_limits_json("supergrok_session", false, Some(66.0));
        let class = classify_multipoll_samples(&[a, b], limits_first_auto_ctx());
        assert!(class.path_ok());
        assert_eq!(class.free_period, FreePeriodSeriesClass::Flat);
        assert_eq!(class.exit_code(), 0);
    }

    /// Named contract: one sample alone cannot prove whether included SuperGrok period limits stepped or stayed flat.
    #[test]
    fn multipoll_free_period_insufficient_with_one_sample() {
        let a = sample_limits_json("supergrok_session", false, Some(6.0));
        assert_eq!(
            classify_free_period_series(&[a]),
            FreePeriodSeriesClass::Insufficient
        );
    }

    /// Named contract: path fail on any sample fails the multipoll series.
    #[test]
    fn multipoll_path_fail_if_any_sample_is_console_under_headroom() {
        let good = sample_limits_json("supergrok_session", false, Some(6.0));
        let bad = sample_limits_json("console_key", true, Some(6.0));
        let class = classify_multipoll_samples(&[good, bad], limits_first_auto_ctx());
        assert!(class.path.is_fail(), "{:?}", class.path);
        assert_eq!(class.exit_code(), 1);
        // Included SuperGrok period limits stay flat (both 6.0). Measurement only.
        assert_eq!(class.free_period, FreePeriodSeriesClass::Flat);
    }

    #[test]
    fn multipoll_extract_fields_reads_active_driver_and_credits() {
        let mut v = sample_limits_json("supergrok_session", false, Some(6.0));
        v["activeDriver"] = serde_json::json!("supergrok_free_period");
        v["flatPollUnprovenDebit"] = serde_json::json!(true);
        v["console"]["teamPostpaidOauthClassUsd"] = serde_json::json!(123.45);
        let f = extract_multipoll_sample_fields(0, "2026-08-08T00:00:00Z", &v);
        assert_eq!(f.live_sampling.as_deref(), Some("supergrok_session"));
        assert_eq!(f.active_driver.as_deref(), Some("supergrok_free_period"));
        assert_eq!(f.console_is_live, Some(false));
        assert_eq!(f.flat_poll_unproven_debit, Some(true));
        assert_eq!(f.team_postpaid_oauth_class_usd, Some(123.45));
        assert_eq!(f.principals[0].included_used_pct, Some(6.0));
        assert_eq!(f.principals[0].dollar_credits_usd, Some(100.29));
    }

    fn write_pool_fixture(home: &std::path::Path) {
        let rows: Vec<serde_json::Value> = [
            ("user1@example.com", "user-1", 1u8),
            ("user2@example.com", "user-2", 2),
            ("user3@example.com", "user-3", 3),
            ("user4@example.com", "user-4", 4),
        ]
        .into_iter()
        .map(|(email, user_id, order)| {
            serde_json::json!({
                "email": email,
                "user_id": user_id,
                "order": order,
            })
        })
        .collect();
        std::fs::write(
            home.join("supergrok_pool.json"),
            serde_json::json!({ "slots": rows }).to_string(),
        )
        .expect("pool fixture");
    }

    /// Fixture emails `user1@example.com` through `user4@example.com` with stored orders.
    fn write_pool_orders(home: &std::path::Path, orders: &[u8]) {
        let rows: Vec<serde_json::Value> = orders
            .iter()
            .enumerate()
            .map(|(i, order)| {
                let n = i + 1;
                serde_json::json!({
                    "email": format!("user{n}@example.com"),
                    "user_id": format!("user-{n}"),
                    "order": order,
                })
            })
            .collect();
        std::fs::write(
            home.join("supergrok_pool.json"),
            serde_json::json!({ "slots": rows }).to_string(),
        )
        .expect("pool orders fixture");
    }

    fn printed_account_orders(value: &serde_json::Value) -> Vec<u64> {
        value
            .get("accounts")
            .and_then(serde_json::Value::as_array)
            .expect("accounts array")
            .iter()
            .map(|row| {
                row.get("order")
                    .and_then(serde_json::Value::as_u64)
                    .expect("account order")
            })
            .collect()
    }

    fn assert_printout_orders_one_through_four_once(value: &serde_json::Value, surface: &str) {
        let orders = printed_account_orders(value);
        assert_eq!(
            orders,
            vec![1, 2, 3, 4],
            "{surface} must print orders 1,2,3,4 once each, got {orders:?}"
        );
        let mut seen = std::collections::BTreeSet::new();
        for order in &orders {
            assert!(
                seen.insert(*order),
                "{surface} repeated order {order} in {orders:?}"
            );
        }
    }

    fn write_auth_fail_snapshot(home: &std::path::Path) {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(1);
        let mut doc = xai_grok_shell::auth::LimitsSnapshotDocument::empty(now_ms);
        for n in 1..=4 {
            doc.identities
                .push(xai_grok_shell::auth::LimitsSnapshotIdentity {
                    identity_id: format!("user-{n}"),
                    usage_pct: None,
                    period_end: None,
                    period_type: None,
                    dollar_credits_cents: None,
                    grok_build_usage_pct: None,
                    is_unified_billing_user: None,
                    poll_outcome: xai_grok_shell::auth::POLL_OUTCOME_AUTH.into(),
                });
        }
        xai_grok_shell::auth::write_limits_snapshot_file(home, &doc).expect("auth-fail snapshot");
    }

    fn json_field_names(value: &serde_json::Value) -> std::collections::BTreeSet<String> {
        let mut names = std::collections::BTreeSet::new();
        walk_json_field_names(value, &mut names);
        names
    }

    fn walk_json_field_names(
        value: &serde_json::Value,
        names: &mut std::collections::BTreeSet<String>,
    ) {
        match value {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    names.insert(k.clone());
                    walk_json_field_names(v, names);
                }
            }
            serde_json::Value::Array(items) => {
                for v in items {
                    walk_json_field_names(v, names);
                }
            }
            _ => {}
        }
    }

    fn parse_limits_argv(argv: &[&str]) -> crate::app::cli::PagerArgs {
        use clap::Parser;
        crate::app::cli::PagerArgs::try_parse_from(argv).expect("limits argv parses")
    }

    fn pool_args_from_cli(parsed: crate::app::cli::PagerArgs) -> LimitsPoolArgs {
        match parsed.command {
            Some(crate::app::cli::Command::Limits(args)) => match args.command {
                Some(LimitsCommand::Pool(pool)) => pool,
                other => panic!("expected limits pool, got {other:?}"),
            },
            other => panic!("expected limits pool, got {other:?}"),
        }
    }

    #[test]
    fn parse_limits_pool_named_args() {
        assert_eq!(
            parse_limits_named_args("pool").expect("pool"),
            LimitsNamedAction::Pool
        );
        assert_eq!(
            parse_limits_named_args("--pool").expect("--pool"),
            LimitsNamedAction::Pool
        );
        assert_eq!(
            parse_limits_named_args("pool --json").expect("pool --json"),
            LimitsNamedAction::Pool
        );
        assert_eq!(
            parse_limits_named_args("pool --format toon").expect("pool --format toon"),
            LimitsNamedAction::Pool
        );
        assert_eq!(
            parse_limits_named_args("pool --refresh").expect("pool --refresh"),
            LimitsNamedAction::Pool
        );
        let err = parse_limits_named_args("pool nope").expect_err("unknown leftover");
        assert!(
            err.contains("Unknown argument") && err.contains("pool"),
            "unknown leftover after pool must stay a usage error: {err}"
        );
    }

    /// Named contract: `grok-oss limits pool` JSON and TOON share snake_case
    /// field names from PoolUsageReport. `--json` is `--format json`.
    #[tokio::test]
    #[serial_test::serial]
    async fn limits_pool_json_and_toon_use_the_same_field_names() {
        use tempfile::TempDir;
        use xai_grok_test_support::EnvGuard;

        let toon_cli = pool_args_from_cli(parse_limits_argv(&["grok-oss", "limits", "pool"]));
        assert_eq!(toon_cli.format, LimitsPoolFormat::Toon);
        assert!(!toon_cli.json);
        assert!(!toon_cli.refresh);
        assert_eq!(
            resolved_pool_format(toon_cli.format, toon_cli.json),
            LimitsPoolFormat::Toon
        );

        let json_flag =
            pool_args_from_cli(parse_limits_argv(&["grok-oss", "limits", "pool", "--json"]));
        assert!(json_flag.json);
        assert_eq!(
            resolved_pool_format(json_flag.format, json_flag.json),
            LimitsPoolFormat::Json
        );

        let format_json = pool_args_from_cli(parse_limits_argv(&[
            "grok-oss", "limits", "pool", "--format", "json",
        ]));
        assert_eq!(format_json.format, LimitsPoolFormat::Json);
        assert_eq!(
            resolved_pool_format(format_json.format, format_json.json),
            LimitsPoolFormat::Json
        );

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        write_pool_fixture(home.path());

        let report = xai_grok_shell::auth::limits_leader_report(home.path(), false).await;
        let surface = pool_surface_line(&report);
        assert!(
            surface.contains("pooled mode") || surface.contains("single-login mode"),
            "surfaces say pooled mode, N accounts or single-login mode: {surface}"
        );

        let mut json_buf = Vec::new();
        write_pool_usage_report(&report, LimitsPoolFormat::Json, &mut json_buf)
            .expect("write pool json");
        let mut toon_buf = Vec::new();
        write_pool_usage_report(&report, LimitsPoolFormat::Toon, &mut toon_buf)
            .expect("write pool toon");

        let json_text = String::from_utf8(json_buf).expect("utf8 json");
        let toon_text = String::from_utf8(toon_buf).expect("utf8 toon");
        let json_val: serde_json::Value =
            serde_json::from_str(json_text.trim()).expect("pool json parses");
        let toon_val: serde_json::Value =
            xai_grok_tools::toon_decode(toon_text.trim()).expect("pool toon decodes");
        let json_names = json_field_names(&json_val);
        let toon_names = json_field_names(&toon_val);
        assert_eq!(
            json_names, toon_names,
            "JSON and TOON must use the same field names\njson={json_text}\ntoon={toon_text}"
        );
        assert!(
            json_names.contains("schema_version"),
            "pool JSON uses snake_case schema_version: {json_text}"
        );
        assert!(
            !json_names.contains("schemaVersion"),
            "pool JSON must not use camelCase schemaVersion: {json_text}"
        );
        for name in &json_names {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "pool field {name} must be snake_case"
            );
        }
        assert_eq!(json_val["schema_version"], "1");
        assert_eq!(json_val["printout_not_billing_truth"], true);
        assert!(
            json_val["mode"] == "pooled" || json_val["mode"] == "single_login",
            "mode: {json_val}"
        );
    }

    /// Grok OSS: #303. `grok-oss limits pool --json` writes exactly one JSON
    /// document to stdout. The "pooled mode, N accounts" surface line goes to
    /// stderr, so `| jq` works.
    #[tokio::test]
    #[serial_test::serial]
    async fn limits_pool_json_stdout_parses_as_one_json_document() {
        use tempfile::TempDir;
        use xai_grok_test_support::EnvGuard;

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        write_pool_fixture(home.path());

        let args = pool_args_from_cli(parse_limits_argv(&["grok-oss", "limits", "pool", "--json"]));
        let mut stdout = Vec::new();
        run_limits_pool_at(home.path(), &args, &mut stdout)
            .await
            .expect("limits pool --json");
        let text = String::from_utf8(stdout).expect("utf8 stdout");
        let value: serde_json::Value =
            serde_json::from_str(&text).expect("stdout is exactly one JSON document");
        assert_eq!(value["kind"], "supergrok_pool_usage");
        assert!(
            !text.contains("pool_limits:") && !text.contains("accounts\n{"),
            "no surface line on stdout: {text}"
        );
    }

    /// Named contract: `grok-oss limits pool` and `grok-oss bus limits` show
    /// each pool account's order once, 1 to 4, in stored order, for 0-based
    /// and 1-based pool files. JSON and TOON agree. Single-login stays 0.
    #[tokio::test]
    #[serial_test::serial]
    async fn limits_pool_shows_each_order_once() {
        use tempfile::TempDir;
        use xai_grok_test_support::EnvGuard;

        fn print_orders(
            home: &std::path::Path,
            report: &xai_grok_shell::auth::PoolUsageReport,
        ) -> (serde_json::Value, serde_json::Value) {
            let mut json_buf = Vec::new();
            write_pool_usage_report(report, LimitsPoolFormat::Json, &mut json_buf)
                .expect("write pool json");
            let mut toon_buf = Vec::new();
            write_pool_usage_report(report, LimitsPoolFormat::Toon, &mut toon_buf)
                .expect("write pool toon");
            let json_text = String::from_utf8(json_buf).expect("utf8 json");
            let toon_text = String::from_utf8(toon_buf).expect("utf8 toon");
            let json_val: serde_json::Value =
                serde_json::from_str(json_text.trim()).expect("pool json parses");
            let toon_val: serde_json::Value =
                xai_grok_tools::toon_decode(toon_text.trim()).expect("pool toon decodes");
            let _ = home;
            (json_val, toon_val)
        }

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        write_pool_orders(home.path(), &[0, 1, 2, 3]);
        let parsed = pool_args_from_cli(parse_limits_argv(&["grok-oss", "limits", "pool"]));
        let mut cli_buf = Vec::new();
        run_limits_pool_at(home.path(), &parsed, &mut cli_buf)
            .await
            .expect("limits pool 0-based");
        let cli_text = String::from_utf8(cli_buf).expect("utf8 cli");
        let cli_val: serde_json::Value =
            xai_grok_tools::toon_decode(cli_text.trim()).expect("cli toon decodes");
        assert_printout_orders_one_through_four_once(&cli_val, "limits pool 0-based");

        let pool_report =
            xai_grok_shell::auth::build_pool_usage_report(home.path(), jiff::Timestamp::now());
        let (json_val, toon_val) = print_orders(home.path(), &pool_report);
        assert_printout_orders_one_through_four_once(&json_val, "limits pool json 0-based");
        assert_printout_orders_one_through_four_once(&toon_val, "limits pool toon 0-based");
        assert_eq!(
            printed_account_orders(&json_val),
            printed_account_orders(&toon_val),
            "JSON and TOON must agree on 0-based orders"
        );

        let bus_report = xai_grok_shell::session_bus::limits_reply(home.path(), false);
        let (bus_json, bus_toon) = print_orders(home.path(), &bus_report);
        assert_printout_orders_one_through_four_once(&bus_json, "bus limits json 0-based");
        assert_printout_orders_one_through_four_once(&bus_toon, "bus limits toon 0-based");

        write_pool_orders(home.path(), &[1, 2, 3, 4]);
        let ones_report =
            xai_grok_shell::auth::build_pool_usage_report(home.path(), jiff::Timestamp::now());
        let (ones_json, ones_toon) = print_orders(home.path(), &ones_report);
        assert_printout_orders_one_through_four_once(&ones_json, "limits pool json 1-based");
        assert_printout_orders_one_through_four_once(&ones_toon, "limits pool toon 1-based");
        let ones_bus = xai_grok_shell::session_bus::limits_reply(home.path(), false);
        let (ones_bus_json, _) = print_orders(home.path(), &ones_bus);
        assert_printout_orders_one_through_four_once(&ones_bus_json, "bus limits json 1-based");

        std::fs::remove_file(home.path().join("supergrok_pool.json")).expect("drop pool file");
        let single_now = jiff::Timestamp::now();
        let auth = serde_json::json!({
            "https://auth.example-host.test::personal": {
                "key": "session-token-fixture",
                "auth_mode": "oidc",
                "create_time": single_now.to_string(),
                "user_id": "user-single",
                "email": "user1@example.com"
            }
        });
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_string(&auth).expect("auth json"),
        )
        .expect("write single-login auth.json");
        let single = xai_grok_shell::auth::build_pool_usage_report(home.path(), single_now);
        assert_eq!(
            single.mode, "single_login",
            "no pool file is single-login mode"
        );
        assert!(
            !single.accounts.is_empty(),
            "single-login fixture must list the personal account"
        );
        let single_orders: Vec<u32> = single.accounts.iter().map(|a| a.order).collect();
        assert!(
            single_orders.iter().all(|order| *order == 0),
            "account_from_listing still passes 0 for single-login, got {single_orders:?}"
        );
    }

    /// Named contract: `limits pool` and `bus limits` print a short reason for
    /// each account that failed to poll (for example "sign-in rejected"), never
    /// a token. Lands even when the cause is expired pool sign-ins.
    #[tokio::test]
    #[serial_test::serial]
    async fn limits_pool_shows_why_an_account_failed_to_poll() {
        use tempfile::TempDir;
        use xai_grok_test_support::EnvGuard;

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        write_pool_orders(home.path(), &[1, 2, 3, 4]);
        write_auth_fail_snapshot(home.path());
        let fake_jwt = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ1c2VyLTEifQ.";
        std::fs::write(
            home.path().join("provider_credentials.json"),
            serde_json::json!({ "not-a-printout": fake_jwt }).to_string(),
        )
        .expect("seed a token that must not print");

        let report =
            xai_grok_shell::auth::build_pool_usage_report(home.path(), jiff::Timestamp::now());
        assert_eq!(report.mode, "pooled");
        assert_eq!(report.accounts.len(), 4);

        let mut json_buf = Vec::new();
        write_pool_usage_report(&report, LimitsPoolFormat::Json, &mut json_buf)
            .expect("write pool json");
        let mut toon_buf = Vec::new();
        write_pool_usage_report(&report, LimitsPoolFormat::Toon, &mut toon_buf)
            .expect("write pool toon");
        let json_text = String::from_utf8(json_buf).expect("utf8 json");
        let toon_text = String::from_utf8(toon_buf).expect("utf8 toon");
        let json_val: serde_json::Value =
            serde_json::from_str(json_text.trim()).expect("pool json parses");
        let toon_val: serde_json::Value =
            xai_grok_tools::toon_decode(toon_text.trim()).expect("pool toon decodes");

        let bus_report = xai_grok_shell::session_bus::limits_reply(home.path(), false);
        let mut bus_buf = Vec::new();
        write_pool_usage_report(&bus_report, LimitsPoolFormat::Json, &mut bus_buf)
            .expect("write bus json");
        let bus_text = String::from_utf8(bus_buf).expect("utf8 bus");
        let bus_val: serde_json::Value =
            serde_json::from_str(bus_text.trim()).expect("bus json parses");

        for (surface, value, text) in [
            ("limits pool json", &json_val, json_text.as_str()),
            ("limits pool toon", &toon_val, toon_text.as_str()),
            ("bus limits json", &bus_val, bus_text.as_str()),
        ] {
            let accounts = value
                .get("accounts")
                .and_then(serde_json::Value::as_array)
                .expect("accounts");
            assert_eq!(accounts.len(), 4, "{surface} four accounts");
            for row in accounts {
                assert_eq!(
                    row.get("reading").and_then(serde_json::Value::as_str),
                    Some("poll_failed"),
                    "{surface} reading stays poll_failed: {row}"
                );
                let reason = row
                    .get("poll_fail_reason")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                assert_eq!(
                    reason, "sign-in rejected",
                    "{surface} must print why the poll failed, not only poll_failed: {row}"
                );
                assert!(
                    !reason.contains("eyJ") && !reason.contains(fake_jwt),
                    "{surface} reason must never be a token: {reason}"
                );
            }
            assert!(
                !text.contains(fake_jwt) && !text.contains("eyJ"),
                "{surface} must never print a token: {text}"
            );
        }
    }

    /// Named contract: `grok-oss limits pool` without `--refresh` does not
    /// poll xAI. Tests use a temp grok home, never the operator GROK_HOME.
    #[tokio::test]
    #[serial_test::serial]
    async fn limits_pool_without_refresh_makes_no_network_call() {
        use std::io::ErrorKind;
        use tempfile::TempDir;
        use xai_grok_test_support::EnvGuard;

        let parsed = pool_args_from_cli(parse_limits_argv(&["grok-oss", "limits", "pool"]));
        assert!(
            !parsed.refresh,
            "limits pool without --refresh must leave refresh false"
        );

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        write_pool_fixture(home.path());

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe listener");
        listener
            .set_nonblocking(true)
            .expect("nonblocking probe listener");
        let addr = listener.local_addr().expect("listener addr");
        let proxy = format!("http://{addr}");
        let _http = EnvGuard::set("HTTP_PROXY", &proxy);
        let _https = EnvGuard::set("HTTPS_PROXY", &proxy);
        let _all = EnvGuard::set("ALL_PROXY", &proxy);
        let _http_lc = EnvGuard::set("http_proxy", &proxy);
        let _https_lc = EnvGuard::set("https_proxy", &proxy);
        let _no_proxy = EnvGuard::unset("NO_PROXY");
        let _no_proxy_lc = EnvGuard::unset("no_proxy");

        let mut buf = Vec::new();
        run_limits_pool_at(home.path(), &parsed, &mut buf)
            .await
            .expect("limits pool without refresh");
        match listener.accept() {
            Ok(_) => {
                panic!("without --refresh, grok-oss limits pool must not open a network connection")
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(e) => panic!("probe listener: {e}"),
        }
        assert!(
            !buf.is_empty(),
            "pool without refresh still writes a printout"
        );
    }

    /// Named contract: existing `grok-oss limits --json` stays schemaVersion
    /// `"1"` camelCase. Pool printout is an addition, not a schema rewrite.
    #[test]
    fn limits_json_schema_version_1_is_unchanged() {
        let input = PrincipalLimitsInput {
            label: "SuperGrok (personal)".into(),
            role_label: Some("personal".into()),
            balance: Some(bal(42.5)),
            autotopup: None,
            included_billing_only: false,
            poll_succeeded: None,
            poll_error_class: None,
        };
        let (report, snap) = build_limits_cli_from_parts(
            SamplingIdentityKind::SuperGrokSession,
            Some("personal"),
            &[input],
            true,
            None,
            ConsoleTeamPrepaidGap::MissingTeamId,
            vec![],
        );
        let mut buf = Vec::new();
        write_limits_output(&report, &snap, true, &mut buf).expect("write json");
        let s = String::from_utf8(buf).expect("utf8");
        let v: serde_json::Value = serde_json::from_str(s.trim()).expect("parse json");
        assert_eq!(SCHEMA_VERSION, "1");
        assert_eq!(v["schemaVersion"], "1");
        assert!(
            s.contains("\"schemaVersion\""),
            "existing grok-oss limits --json stays camelCase schemaVersion: {s}"
        );
        assert!(
            v.get("schema_version").is_none(),
            "existing grok-oss limits --json must not grow snake_case schema_version: {v}"
        );
        assert_eq!(v["liveSampling"], "supergrok_session");
        assert!(
            v.get("live_sampling").is_none(),
            "existing grok-oss limits --json stays camelCase liveSampling: {v}"
        );
        assert_eq!(report.schema_version, "1");
        assert!(report.printout_not_billing_truth);
    }

    /// Named contract: use-personal / use-business in pooled mode print
    /// "pooled mode has no main account" and do not write pins.
    #[test]
    #[serial_test::serial]
    fn use_personal_in_pooled_mode_prints_no_main_account_and_changes_nothing() {
        use tempfile::TempDir;
        use xai_grok_test_support::EnvGuard;

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(xai_grok_shell::auth::credentials_store::FORCE_FILE_ENV, "1");

        let pool = xai_grok_login::SuperGrokPool::open(home.path());
        pool.add_account(
            &xai_grok_login::GrokAuth {
                key: "tok-a".into(),
                user_id: "pool-user-a".into(),
                email: Some("pool-a@example.com".into()),
                refresh_token: Some("tok-a-refresh".into()),
                ..Default::default()
            },
            &[],
        )
        .expect("add pool account");

        let pins_path = home.path().join("limits_pins.json");
        let personal =
            apply_limits_named_action(LimitsNamedAction::UsePersonal).expect("use-personal");
        assert_eq!(
            personal,
            xai_grok_shell::auth::limits_pins::POOLED_MODE_HAS_NO_MAIN_ACCOUNT
        );
        assert!(
            !pins_path.exists(),
            "use-personal in pooled mode must not write limits_pins.json"
        );
        let business =
            apply_limits_named_action(LimitsNamedAction::UseBusiness).expect("use-business");
        assert_eq!(
            business,
            xai_grok_shell::auth::limits_pins::POOLED_MODE_HAS_NO_MAIN_ACCOUNT
        );
        assert!(
            !pins_path.exists(),
            "use-business in pooled mode must not write limits_pins.json"
        );
    }
}
