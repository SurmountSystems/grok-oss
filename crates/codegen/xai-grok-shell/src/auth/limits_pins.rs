//! Stay-SuperGrok and meter-source pins in a Surmount sidecar file.
//!
//! Path: `$GROK_HOME/limits_pins.json`, sibling of the `exhausted_credits/`
//! directory. Missing or unreadable file is fail-open (no stay pin, no
//! meter-source pin). Not `[auth]`, not `[token_economy]`, not `grok_oss.db`.
//! Same words on TUI `/limits` and CLI `grok-oss limits`. Stock
//! `preferred_method = "api_key"` still wins over stay-supergrok and
//! use-personal / use-business. It does not keep the console key when the
//! card is Using limits. An already-chosen included-limits pin
//! ([`apply_included_limits_choice`]) still writes when `preferred_method`
//! is `api_key`, and it leaves `use_console` false. When no personal
//! credential row is stored, that personal pin is cleared and the sampler
//! key stays. A later login that stores a fresh personal token reapplies
//! that pin on the next sampler apply in this process. A hard-expired personal row that still has refresh
//! credentials is refreshed before this gives up. A successful refresh
//! installs that fresh personal access token. A rejected grant does not
//! install the expired token and does not leave the business token as the
//! bearer. Personal + Included stays, and `use_console` stays false. A
//! hard-expired row with no refresh credentials is not installed. A stored
//! Team session keeps a business
//! included pin. Stock
//! `preferred_method` is not rewritten. A Console meter pin still spends console API
//! credits when that balance is available. A client 100% / remaining 0 /
//! $0 printout must not mark SuperGrok used up. Sampler
//! reconstruct honors `stay_supergrok` / `use_console` from this sidecar.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::supergrok_identity_rank::{
    SupergrokAccountRole, SupergrokIdentityPin, SupergrokSessionCandidate,
};

/// Filename under `$GROK_HOME`. Sibling of `exhausted_credits/`.
pub const LIMITS_PINS_FILE: &str = "limits_pins.json";

/// Meter chrome / `/limits` emphasis. Wire strings for G3 later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeterSource {
    Included,
    DollarCredits,
    Console,
    Combined,
}

impl MeterSource {
    /// Plain American English name for compact `/limits` chrome.
    ///
    /// Combined is only honest when remaining is across distinct SuperGrok
    /// identities. grok-oss limits JSON is a client printout, not xAI billing
    /// truth. Do not invent remaining. Do not call any pool used up.
    pub fn as_human(self) -> &'static str {
        match self {
            Self::Included => "included SuperGrok period limits",
            Self::DollarCredits => "SuperGrok dollar credits",
            Self::Console => "console team prepaid / console API credits",
            Self::Combined => "combined",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LimitsPins {
    /// When true, reconstruct keeps SuperGrok as sampler. Missing file or key = false.
    #[serde(default)]
    pub stay_supergrok: bool,
    /// When true, the operator asked for the console key (sidecar, not `[auth]`).
    #[serde(default)]
    pub use_console: bool,
    /// Which meter chrome should emphasize. None = no pin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_source: Option<MeterSource>,
    /// Operator SuperGrok paying identity (`use-personal` / `use-business`).
    /// Unset means default rank. Not a `[auth]` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supergrok_identity: Option<SupergrokIdentityPin>,
}

fn grok_home_path() -> PathBuf {
    if let Some(home) = xai_dirs::thread_grok_home_for_tests() {
        return home;
    }
    if let Ok(v) = std::env::var("GROK_HOME") {
        return PathBuf::from(v);
    }
    let home = xai_dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".grok")
}

/// `$GROK_HOME/limits_pins.json`. Reads `GROK_HOME` each call (not OnceLock).
pub fn limits_pins_path() -> PathBuf {
    grok_home_path().join(LIMITS_PINS_FILE)
}

/// Missing, empty, or unreadable file → [`LimitsPins::default`]. Never errors.
pub fn load_limits_pins() -> LimitsPins {
    load_limits_pins_under(&grok_home_path())
}

/// Same as [`load_limits_pins`], under an explicit home (unit tests).
pub fn load_limits_pins_under(grok_home: &Path) -> LimitsPins {
    let path = grok_home.join(LIMITS_PINS_FILE);
    let Ok(mut file) = File::open(&path) else {
        return LimitsPins::default();
    };
    let mut buf = String::new();
    if file.read_to_string(&mut buf).is_err() {
        return LimitsPins::default();
    }
    if buf.trim().is_empty() {
        return LimitsPins::default();
    }
    serde_json::from_str(buf.trim()).unwrap_or_default()
}

/// Persist stay SuperGrok and clear a false exhaust memo so SuperGrok is used
/// again without requiring console credits. Does not fight stock
/// `[auth] preferred_method = "api_key"`.
pub fn apply_stay_supergrok() -> Result<StaySupergrokApply, std::io::Error> {
    if disk_preferred_is_console_primary() {
        return Ok(StaySupergrokApply::BlockedByPreferredApiKey);
    }
    let mut pins = load_limits_pins();
    pins.stay_supergrok = true;
    pins.use_console = false;
    save_limits_pins(&pins)?;
    xai_grok_sampler::clear_all_including_durable();
    Ok(StaySupergrokApply::Applied)
}

/// Outcome of [`apply_stay_supergrok`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaySupergrokApply {
    /// Sidecar `stay_supergrok` is true and exhaust memos were cleared.
    Applied,
    /// Stock `[auth] preferred_method = "api_key"` pins console. Command does
    /// not override that key.
    BlockedByPreferredApiKey,
}

/// Persist personal SuperGrok as the paying identity (sidecar, not `[auth]`).
///
/// Does not write `[auth] preferred_method`. Stock `preferred_method = "api_key"`
/// still pins console. Clears `use-console` so reconstruct stays on SuperGrok.
pub fn apply_use_personal() -> Result<IdentityPinApply, std::io::Error> {
    if pooled_mode_is_on() {
        return Ok(IdentityPinApply::PooledHasNoMainAccount);
    }
    if disk_preferred_is_console_primary() {
        return Ok(IdentityPinApply::BlockedByPreferredApiKey);
    }
    let mut pins = load_limits_pins();
    pins.supergrok_identity = Some(SupergrokIdentityPin::Personal);
    pins.use_console = false;
    pins.stay_supergrok = true;
    save_limits_pins(&pins)?;
    Ok(IdentityPinApply::Applied)
}

/// Persist Business SuperGrok as the paying identity (sidecar, not `[auth]`).
///
/// Fail loud when `auth.json` has no Team login. Does not write
/// `[auth] preferred_method`. Stock `preferred_method = "api_key"` still pins
/// console. Business is switchable even when the included period-limits
/// payload is missing.
pub fn apply_use_business() -> Result<IdentityPinApply, std::io::Error> {
    if pooled_mode_is_on() {
        return Ok(IdentityPinApply::PooledHasNoMainAccount);
    }
    if disk_preferred_is_console_primary() {
        return Ok(IdentityPinApply::BlockedByPreferredApiKey);
    }
    if !stored_team_login_present() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No Team login in auth.json. Log in to SuperGrok Business / Team, then retry use-business.",
        ));
    }
    let mut pins = load_limits_pins();
    pins.supergrok_identity = Some(SupergrokIdentityPin::Business);
    pins.use_console = false;
    pins.stay_supergrok = true;
    save_limits_pins(&pins)?;
    Ok(IdentityPinApply::Applied)
}

/// Email stored on the SuperGrok session the next request uses.
///
/// A Business pin reads the Team slot (`::team::`). Any other pin reads the
/// personal slot, then a lone base login that is not a Team principal.
/// The base mirror is not a third account. A missing email stays absent.
/// This does not treat a user id or team id as an email, and it does not
/// remove the other login.
pub fn oauth_email_for_next_request(
    map: &super::model::AuthStore,
    pin: Option<SupergrokIdentityPin>,
) -> Option<String> {
    let business = pin == Some(SupergrokIdentityPin::Business);
    let mut lone_personal: Option<String> = None;
    for (scope, auth) in map {
        if scope.as_str() == super::model::API_KEY_SCOPE {
            continue;
        }
        let email = auth
            .email
            .as_deref()
            .map(str::trim)
            .filter(|email| !email.is_empty())
            .map(str::to_owned);
        let Some(email) = email else {
            continue;
        };
        if business {
            if scope.contains("::team::") {
                return Some(email);
            }
            continue;
        }
        if scope.ends_with("::personal") {
            return Some(email);
        }
        let is_multi = scope.contains("::personal") || scope.contains("::team::");
        if !is_multi && !auth.is_team_principal() && lone_personal.is_none() {
            lone_personal = Some(email);
        }
    }
    if business { None } else { lone_personal }
}

/// Operator-facing label for the email the next request uses.
/// `email` is the stored account label, not a token.
pub fn next_request_oauth_account_line(email: &str) -> String {
    format!("Next request OAuth account: {email}")
}

/// Email for `pin` in the auth file under the live grok home.
/// Missing file or missing email is `None`.
pub fn stored_oauth_email_for_pin(pin: SupergrokIdentityPin) -> Option<String> {
    let path = grok_home_path().join("auth.json");
    let map = super::read_auth_json(&path).ok()?;
    oauth_email_for_next_request(&map, Some(pin))
}

/// One of the four stored SuperGrok meter cells.
///
/// Personal and business included SuperGrok period limits are separate
/// weekly pools. Personal and business SuperGrok dollar credits are that
/// session's prepaid balance. Team postpaid Billing Credits and console
/// team prepaid are not these cells. SuperGrok is paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupergrokMeterCell {
    /// Included SuperGrok period limits on the personal session.
    PersonalLimits,
    /// SuperGrok dollar credits on the personal session.
    PersonalCredits,
    /// Included SuperGrok period limits on the business session.
    BusinessLimits,
    /// SuperGrok dollar credits on the business session.
    BusinessCredits,
}

/// Write the pin for one meter cell.
///
/// The write sets `meter_source`, `supergrok_identity`, `use_console`
/// false, and `stay_supergrok`. It does not clear the other snapshot
/// rows. It does not set `use_console`. A business cell fails when
/// `auth.json` has no Team login. This does not write
/// `[auth] preferred_method`.
pub fn select_supergrok_meter_cell(cell: SupergrokMeterCell) -> Result<(), std::io::Error> {
    let business = matches!(
        cell,
        SupergrokMeterCell::BusinessLimits | SupergrokMeterCell::BusinessCredits
    );
    if business && !stored_team_login_present() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No Team login in auth.json. Log in to SuperGrok Business / Team, then retry use-business.",
        ));
    }
    let mut pins = load_limits_pins();
    pins.meter_source = Some(match cell {
        SupergrokMeterCell::PersonalLimits | SupergrokMeterCell::BusinessLimits => {
            MeterSource::Included
        }
        SupergrokMeterCell::PersonalCredits | SupergrokMeterCell::BusinessCredits => {
            MeterSource::DollarCredits
        }
    });
    pins.supergrok_identity = Some(if business {
        SupergrokIdentityPin::Business
    } else {
        SupergrokIdentityPin::Personal
    });
    pins.use_console = false;
    pins.stay_supergrok = true;
    save_limits_pins(&pins)
}

/// Write the included SuperGrok period limits pin for `account` under the live grok home.
///
/// Reads `GROK_HOME` on this call. The click already chose this account.
pub fn apply_included_limits_choice(account: SupergrokIdentityPin) -> std::io::Result<()> {
    apply_included_limits_choice_under(&grok_home_path(), account)
}

/// Write the included SuperGrok period limits pin for `account` under `grok_home`.
///
/// The click already chose included limits for this account. The write sets
/// `meter_source` to included, `supergrok_identity` to `account`,
/// `use_console` to false, and `stay_supergrok` to true. `config.toml`
/// `preferred_method` stays as it is, including `api_key`. The console API
/// key stays unused because `use_console` stays false.
pub fn apply_included_limits_choice_under(
    grok_home: &Path,
    account: SupergrokIdentityPin,
) -> std::io::Result<()> {
    let mut pins = load_limits_pins_under(grok_home);
    pins.meter_source = Some(MeterSource::Included);
    pins.supergrok_identity = Some(account);
    pins.use_console = false;
    pins.stay_supergrok = true;
    save_limits_pins_under(grok_home, &pins)
}

/// Outcome of [`apply_use_personal`] / [`apply_use_business`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityPinApply {
    /// Sidecar `supergrok_identity` pin was written.
    Applied,
    /// Stock `[auth] preferred_method = "api_key"` pins console. Command does
    /// not override that key.
    BlockedByPreferredApiKey,
    /// Pooled mode has no main SuperGrok account. The command prints that
    /// and changes nothing.
    PooledHasNoMainAccount,
}

/// Printed by use-personal / use-business when SuperGrok pooled mode is on.
pub const POOLED_MODE_HAS_NO_MAIN_ACCOUNT: &str = "pooled mode has no main account";

fn pooled_mode_is_on() -> bool {
    let home = grok_home_path();
    let refused = crate::session_bus::config::load_bus_config(&home).refused_sign_in_emails;
    xai_grok_login::pooled_mode(&home, &refused).is_some()
}

/// Persist that the operator wants the console key (sidecar, not `[auth]`).
///
/// Fail loud when no console API key is stored (credentials store, env, or
/// config). Does not write `[auth] preferred_method`. Does not mark SuperGrok
/// used up. A stored key is enough even when it is not already in live
/// failover.
pub fn apply_use_console() -> Result<(), std::io::Error> {
    if stored_console_keys_for_use_console().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "No console API key is stored. Store a console key in the credentials store or config, then retry use-console.",
        ));
    }
    let mut pins = load_limits_pins();
    pins.use_console = true;
    pins.stay_supergrok = false;
    save_limits_pins(&pins)
}

fn console_team_prepaid_available() -> bool {
    let Some(doc) = super::limits_snapshot_hub::read_limits_snapshot_file(grok_home_path()) else {
        return false;
    };
    matches!(
        doc.management.as_ref().and_then(|mgmt| mgmt.prepaid_cents),
        Some(cents) if cents > 0
    )
}

/// True when this config's SuperGrok session has a real HTTP 402 memo.
/// A client 100% printout does not write that memo.
fn supergrok_session_marked_by_real_http_402(config: &xai_grok_sampler::SamplerConfig) -> bool {
    let session = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|secret| !secret.is_empty());
    if let Some(session_key) = session {
        if xai_grok_sampler::is_credential_exhausted(session_key) {
            return true;
        }
    }
    let active = config.api_key.as_deref().unwrap_or("").trim();
    if active.is_empty() {
        return false;
    }
    let active_is_session = session.map(|token| token == active).unwrap_or(true);
    active_is_session && xai_grok_sampler::is_credential_exhausted(active)
}

/// Use limits is on, a real SuperGrok HTTP 402 is memoized, and console API
/// credits are available: the next request uses the console key. Does not set
/// `use_console`. Does not select SuperGrok dollar credits. A missing console
/// balance returns false so the caller stays on included period limits.
fn use_console_api_credits_after_real_supergrok_http_402(
    config: &mut xai_grok_sampler::SamplerConfig,
) -> bool {
    if !console_team_prepaid_available() {
        return false;
    }
    if !supergrok_session_marked_by_real_http_402(config) {
        return false;
    }
    inject_stored_console_keys_into_failover(config);
    xai_grok_sampler::prefer_console_identity_for_use_console_pin(config);
    let active = config.api_key.as_deref().unwrap_or("").trim();
    let session = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .unwrap_or("");
    !session.is_empty()
        && !active.is_empty()
        && active != session
        && config.bearer_resolver.is_none()
}

/// Honor sidecar `stay_supergrok` / `use_console` / SuperGrok identity pin on
/// a reconstructed sampler config. Does not write `[auth] preferred_method`.
/// Stock `preferred_method = "api_key"` still wins over stay and
/// `use-personal` / `use-business`. It does not beat Using limits. An
/// Included pin, or no meter pin, selects the included period session before
/// that stock key returns. `use-console` switches live identity
/// without that stock key. A stored console key is enough even when it is not
/// already in live failover.
/// A Console meter pin selects console API credits when snapshot team prepaid
/// remaining is available, even when that stock key is set, and does not set
/// `use_console`. An Included meter pin, or no meter pin, selects the
/// included period session. When the account the next request would use
/// has stored included usage at or above 100 percent, and the other live
/// account has stored included usage below 100 percent, this installs that
/// other session and included SuperGrok period limits. `use_console` stays
/// false. Stock `preferred_method = "api_key"` does not block that switch
/// and does not select the console key. A missing other percent does not
/// switch. Both stored included percents at or above 100 percent do not
/// switch and do not hop to the console key. When that switch does not
/// apply and the identity pin is Business, that session is the Team
/// session, including when a live personal session is also stored.
/// Otherwise, when both a live personal SuperGrok session and a Team JWT
/// are stored, that choice sends the personal session. A hard-expired
/// personal session is refreshed when it still has refresh credentials.
/// The expired token is not installed. A rejected grant does not leave
/// the business token as the bearer. When that personal row exists and
/// every personal candidate is still hard-expired after that refresh,
/// Personal + Included stays. When no personal credential
/// row is stored, that personal included pin is cleared and the sampler
/// key stays. While the included choice
/// is on, a real SuperGrok HTTP 402 and available console API credits
/// select the console key for the next request. A client 100% printout does
/// not. A missing console balance keeps the included session and does not
/// spend SuperGrok dollar credits. This path does not set `use_console`.
/// When that session and every other key on the config are both refused, the
/// next request is withheld. Personal cents stay put. A 100% printout does not
/// withhold.
pub fn apply_limits_pins_to_sampler_config(config: &mut xai_grok_sampler::SamplerConfig) {
    // Client-wide `[inference]` / GROK_API_* / OPENAI_* already chose a custom
    // host and Bearer key. SuperGrok and console pin swaps must not replace
    // that key with a stored session JWT.
    if xai_grok_config::resolve_configured_inference().is_some() {
        return;
    }
    if xai_grok_sampler::withhold_model_request_when_both_refused(config) {
        return;
    }
    let home = grok_home_path();
    let refused = crate::session_bus::config::load_bus_config(&home).refused_sign_in_emails;
    if xai_grok_login::pooled_mode(&home, &refused).is_some()
        && !load_limits_pins().use_console
        && !disk_preferred_is_console_primary()
    {
        apply_pooled_live_and_failover(config);
        return;
    }
    apply_limits_pins_body(config);
    inject_pool_then_console_into_failover(config);
}

fn apply_limits_pins_body(config: &mut xai_grok_sampler::SamplerConfig) {
    let pins = load_limits_pins();
    // Stock `preferred_method = "api_key"` must not block this switch.
    // An explicit `use_console` pin stays as it is.
    if !pins.use_console
        && let Some(role) = role_the_next_request_would_use_for(&pins)
        && other_included_usage_when_this_account_is_fully_used(role).is_some()
    {
        install_other_included_session_when_this_one_is_fully_used(config, role);
        return;
    }
    let using_included_limits = pins.meter_source == Some(MeterSource::Included)
        || (pins.meter_source.is_none()
            && !pins.use_console
            && !pins.stay_supergrok
            && pins.supergrok_identity.is_none());
    if using_included_limits {
        if use_console_api_credits_after_real_supergrok_http_402(config) {
            return;
        }
        // An Included pin with a Business identity pin sends the Team
        // session. Installing the personal session first would drop that pin.
        // A missing personal session must not clear this business pin.
        if pins.supergrok_identity == Some(SupergrokIdentityPin::Business) {
            apply_supergrok_identity_pin_to_sampler_config(config, SupergrokIdentityPin::Business);
            if let Some(token) = live_role_access_token(SupergrokAccountRole::Business)
                && config
                    .api_key
                    .as_deref()
                    .is_some_and(|key| key.trim() == token)
            {
                let mut kept = load_limits_pins();
                kept.meter_source = Some(MeterSource::Included);
                kept.supergrok_identity = Some(SupergrokIdentityPin::Business);
                kept.use_console = false;
                let _ = save_limits_pins(&kept);
            }
            return;
        }
        // `prefer_supergrok_identity_for_stay_pin` returns early when `api_key`
        // is already `session_identity_key`. A Team JWT in both fields would
        // stay. Point those fields at the live personal session first.
        // A miss that clears a personal included pin must not call prefer:
        // that would replace the team token. A hard-expired personal row
        // keeps Personal + Included and must not install that dead token.
        // A rejected refresh also drops the business bearer.
        // An Included pin with no personal identity still selects the session
        // key already on the sampler. Stock `preferred_method = "api_key"`
        // does not veto this choice.
        let personal_included_before = personal_included_pin(&pins);
        install_live_personal_session_for_included_limits(config);
        let personal_included_after = personal_included_pin(&load_limits_pins());
        if personal_included_before && !personal_included_after {
            return;
        }
        if personal_included_after
            && live_role_access_token(SupergrokAccountRole::Personal).is_none()
        {
            return;
        }
        xai_grok_sampler::prefer_supergrok_identity_for_stay_pin(config);
        return;
    }
    if pins.meter_source == Some(MeterSource::Console) {
        if console_team_prepaid_available() {
            inject_stored_console_keys_into_failover(config);
            xai_grok_sampler::prefer_console_identity_for_use_console_pin(config);
        }
        return;
    }
    if disk_preferred_is_console_primary() {
        return;
    }
    // The personal included pin was cleared because the token was not stored
    // yet. A login has now written a live personal token. Reapply that pin
    // before the next request. Stock `preferred_method = "api_key"` already
    // returned above.
    if reapply_personal_included_pin_after_login(config) {
        return;
    }
    match pins.meter_source {
        Some(MeterSource::Console) => {
            if console_team_prepaid_available() {
                inject_stored_console_keys_into_failover(config);
                xai_grok_sampler::prefer_console_identity_for_use_console_pin(config);
            }
            return;
        }
        Some(MeterSource::Included) => {
            if use_console_api_credits_after_real_supergrok_http_402(config) {
                return;
            }
            xai_grok_sampler::prefer_supergrok_identity_for_stay_pin(config);
            return;
        }
        Some(MeterSource::DollarCredits) => {
            // The identity pin below selects the personal session or the
            // Team session. `use_console` stays false unless the operator
            // chose console.
        }
        Some(MeterSource::Combined) => {
            if use_console_api_credits_after_real_supergrok_http_402(config) {
                return;
            }
        }
        None => {
            if use_console_api_credits_after_real_supergrok_http_402(config) {
                return;
            }
            // Missing meter pin selects included period limits. Do not write
            // the pin file, and do not clear a pin that is already set.
            if !pins.use_console && !pins.stay_supergrok && pins.supergrok_identity.is_none() {
                xai_grok_sampler::prefer_supergrok_identity_for_stay_pin(config);
                return;
            }
        }
    }
    if pins.use_console && pins.supergrok_identity.is_none() && !pins.stay_supergrok {
        inject_stored_console_keys_into_failover(config);
        xai_grok_sampler::prefer_console_identity_for_use_console_pin(config);
        return;
    }
    if pins.stay_supergrok {
        xai_grok_sampler::prefer_supergrok_identity_for_stay_pin(config);
    }
    if let Some(pin) = pins.supergrok_identity {
        apply_supergrok_identity_pin_to_sampler_config(config, pin);
        return;
    }
    if pins.use_console {
        inject_stored_console_keys_into_failover(config);
        xai_grok_sampler::prefer_console_identity_for_use_console_pin(config);
    }
}

/// Using limits spends included SuperGrok period limits on the personal
/// session the product already stores. Install that live token as `api_key`
/// and `session_identity_key`, and set the meter to included SuperGrok
/// period limits for the personal session. A personal token that is already
/// live does not need a refresh. A hard-expired personal row that still has
/// refresh credentials is refreshed on a helper thread before this gives up.
/// On success the fresh personal access token is installed. The business
/// token is not the bearer. `meter_source` stays included, the identity pin
/// stays personal, and `use_console` stays false. A rejected grant does not
/// install the expired token and does not leave the business token as
/// `api_key` or `session_identity_key`. Personal usage percent stays empty.
/// When every personal candidate is still hard-expired and the grant was
/// not rejected, Personal + Included stays and this returns without a
/// bearer. When no personal credential row is stored, a personal included
/// pin is cleared and `api_key` stays as it was. This does not write
/// `[auth] preferred_method`. Stock `preferred_method = "api_key"` does not
/// veto the choice and does not select the console API key. This does not
/// set `use_console`.
pub fn install_live_personal_session_for_included_limits(
    config: &mut xai_grok_sampler::SamplerConfig,
) {
    let refresh_attempt = if live_role_access_token(SupergrokAccountRole::Personal).is_none()
        && personal_credential_is_only_hard_expired()
    {
        refresh_hard_expired_personal_before_install()
    } else {
        PersonalRefreshAttempt::NotNeeded
    };
    let Some(token) = live_role_access_token(SupergrokAccountRole::Personal) else {
        // A stored hard-expired personal row is still that account. Do not
        // drop Personal + Included, and do not copy the dead token.
        if personal_credential_is_only_hard_expired() {
            if refresh_attempt == PersonalRefreshAttempt::Rejected {
                clear_business_bearer_after_rejected_personal_refresh(config);
            }
            return;
        }
        clear_personal_included_pin();
        return;
    };
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    config.session_identity_key = Some(token.clone());
    if active != token {
        config.failover_api_keys.retain(|key| key.trim() != token);
        if !active.is_empty() {
            config.failover_api_keys.retain(|key| key.trim() != active);
            config.failover_api_keys.insert(0, active);
        }
        config.api_key = Some(token);
    }
    let mut pins = load_limits_pins();
    pins.meter_source = Some(MeterSource::Included);
    pins.supergrok_identity = Some(SupergrokIdentityPin::Personal);
    pins.use_console = false;
    let _ = save_limits_pins(&pins);
}

/// True when at least one personal credential row is stored and every one
/// of those rows is hard-expired. No personal row is false, so the caller
/// still clears. A live personal row is false, so the caller installs it.
fn personal_credential_is_only_hard_expired() -> bool {
    let home = grok_home_path();
    let mut saw_personal = false;
    for candidate in super::load_supergrok_session_candidates(&home) {
        if candidate.headroom.role != SupergrokAccountRole::Personal {
            continue;
        }
        if candidate.access_token.trim().is_empty() {
            continue;
        }
        saw_personal = true;
        if !candidate.hard_expired {
            return false;
        }
    }
    saw_personal
}

fn live_role_access_token(role: SupergrokAccountRole) -> Option<String> {
    let home = grok_home_path();
    super::load_supergrok_session_candidates(&home)
        .into_iter()
        .find(|candidate| {
            !candidate.hard_expired
                && candidate.headroom.role == role
                && !candidate.access_token.trim().is_empty()
        })
        .map(|candidate| candidate.access_token.trim().to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PersonalRefreshAttempt {
    NotNeeded,
    Rejected,
    KeptStored,
}

/// Refresh a hard-expired personal row that still has refresh credentials.
///
/// Runs on a helper thread with its own current-thread runtime. Does not
/// `block_on` the calling runtime. A rejected grant is `Rejected`. A stored
/// token kept for retry is `KeptStored`. No refresh credentials is `NotNeeded`.
fn refresh_hard_expired_personal_before_install() -> PersonalRefreshAttempt {
    let home = grok_home_path();
    let mut refreshable = Vec::new();
    for candidate in super::load_supergrok_session_candidates(&home) {
        if candidate.headroom.role != SupergrokAccountRole::Personal || !candidate.hard_expired {
            continue;
        }
        if candidate.access_token.trim().is_empty() {
            continue;
        }
        let Some((_, auth)) =
            super::find_supergrok_auth_entry_for_billing(&home, &candidate.headroom.identity_id)
        else {
            continue;
        };
        if super::session_needs_oidc_refresh_before_billing_poll(&auth) {
            refreshable.push(candidate.headroom.identity_id);
        }
    }
    if refreshable.is_empty() {
        return PersonalRefreshAttempt::NotNeeded;
    }
    let home_for_thread = home;
    let joined = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        Some(runtime.block_on(async move {
            let mut saw_token = false;
            let mut saw_rejection = false;
            for identity_id in refreshable {
                match super::ensure_fresh_access_token_for_supergrok_billing_poll(
                    &home_for_thread,
                    &identity_id,
                )
                .await
                {
                    Some(_) => saw_token = true,
                    None => saw_rejection = true,
                }
            }
            (saw_token, saw_rejection)
        }))
    })
    .join();
    match joined {
        Ok(Some((false, true))) => PersonalRefreshAttempt::Rejected,
        Ok(Some(_)) => PersonalRefreshAttempt::KeptStored,
        _ => PersonalRefreshAttempt::KeptStored,
    }
}

/// A rejected personal grant must not keep the business token or the expired
/// personal token as the request bearer. Personal + Included stays.
/// `use_console` stays false. This does not write a usage percent.
fn clear_business_bearer_after_rejected_personal_refresh(
    config: &mut xai_grok_sampler::SamplerConfig,
) {
    let home = grok_home_path();
    let blocked: Vec<String> = super::load_supergrok_session_candidates(&home)
        .into_iter()
        .filter(|candidate| {
            if candidate.access_token.trim().is_empty() {
                return false;
            }
            candidate.headroom.role == SupergrokAccountRole::Business
                || (candidate.headroom.role == SupergrokAccountRole::Personal
                    && candidate.hard_expired)
        })
        .map(|candidate| candidate.access_token.trim().to_owned())
        .collect();
    let blocked_token = |value: &str| blocked.iter().any(|token| token == value.trim());
    if config.api_key.as_deref().is_some_and(blocked_token) {
        config.api_key = None;
    }
    if config
        .session_identity_key
        .as_deref()
        .is_some_and(blocked_token)
    {
        config.session_identity_key = None;
    }
    let mut pins = load_limits_pins();
    pins.meter_source = Some(MeterSource::Included);
    pins.supergrok_identity = Some(SupergrokIdentityPin::Personal);
    pins.use_console = false;
    let _ = save_limits_pins(&pins);
}

fn personal_included_pin(pins: &LimitsPins) -> bool {
    pins.meter_source == Some(MeterSource::Included)
        && pins.supergrok_identity == Some(SupergrokIdentityPin::Personal)
}

/// Drop Personal + Included when no personal credential row is stored.
/// A hard-expired personal row does not call this. The sampler key is
/// not changed here. `use_console` stays false. The pending marker asks
/// the next apply to install a personal token a later login stores.
fn clear_personal_included_pin() {
    let mut pins = load_limits_pins();
    if !personal_included_pin(&pins) {
        return;
    }
    pins.meter_source = None;
    pins.supergrok_identity = None;
    pins.use_console = false;
    let _ = save_limits_pins(&pins);
    mark_personal_included_token_pending();
}

const PERSONAL_INCLUDED_TOKEN_PENDING_FILE: &str = "personal_included_token_pending";

fn personal_included_token_pending_path() -> PathBuf {
    grok_home_path().join(PERSONAL_INCLUDED_TOKEN_PENDING_FILE)
}

fn mark_personal_included_token_pending() {
    let path = personal_included_token_pending_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&path, b"pending\n");
}

fn personal_included_token_is_pending() -> bool {
    personal_included_token_pending_path().is_file()
}

fn clear_personal_included_token_pending() {
    let _ = fs::remove_file(personal_included_token_pending_path());
}

/// Login stored a personal token after Personal + Included was cleared.
/// Put that token on `api_key` and restore the pin. An explicit meter,
/// identity, or `use_console` choice is left alone.
fn reapply_personal_included_pin_after_login(config: &mut xai_grok_sampler::SamplerConfig) -> bool {
    if !personal_included_token_is_pending() {
        return false;
    }
    let pins = load_limits_pins();
    if pins.use_console || pins.meter_source.is_some() || pins.supergrok_identity.is_some() {
        return false;
    }
    if live_role_access_token(SupergrokAccountRole::Personal).is_none() {
        return false;
    }
    apply_supergrok_identity_pin_to_sampler_config(config, SupergrokIdentityPin::Personal);
    let mut restored = load_limits_pins();
    restored.meter_source = Some(MeterSource::Included);
    restored.supergrok_identity = Some(SupergrokIdentityPin::Personal);
    restored.use_console = false;
    restored.stay_supergrok = true;
    let _ = save_limits_pins(&restored);
    clear_personal_included_token_pending();
    true
}

/// Included percent and SuperGrok dollar cents for the identity pin.
///
/// `None` when the pin is unset. The chip then asks
/// [`included_usage_pct_of_sending_session`] for the session the next
/// request sends. A live candidate for the pinned role wins. A
/// hard-expired stored row is still a reading. A missing credential row
/// leaves both readings `None`. The snapshot row wins when that field is
/// stored. The process cache fills a poll that has not been written yet.
/// This does not read team postpaid Billing Credits or console team prepaid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinnedSupergrokRow {
    pub usage_pct: Option<f64>,
    pub dollar_credits_cents: Option<i64>,
}

/// Stored meters for the SuperGrok identity the pin selected.
pub fn pinned_supergrok_row() -> Option<PinnedSupergrokRow> {
    let role = match load_limits_pins().supergrok_identity {
        Some(SupergrokIdentityPin::Personal) => SupergrokAccountRole::Personal,
        Some(SupergrokIdentityPin::Business) => SupergrokAccountRole::Business,
        None => return None,
    };
    let home = grok_home_path();
    let candidates = super::load_supergrok_session_candidates(&home);
    let same_role = |candidate: &&SupergrokSessionCandidate| {
        candidate.headroom.role == role && !candidate.access_token.trim().is_empty()
    };
    let chosen = candidates
        .iter()
        .find(|candidate| same_role(candidate) && !candidate.hard_expired)
        .or_else(|| {
            candidates
                .iter()
                .find(|candidate| same_role(candidate) && candidate.hard_expired)
        });
    let Some(chosen) = chosen else {
        return Some(PinnedSupergrokRow {
            usage_pct: None,
            dollar_credits_cents: None,
        });
    };
    Some(stored_pinned_row(&home, &chosen.headroom.identity_id))
}

/// Stored included percent and SuperGrok dollar cents for one role.
///
/// A missing live session, a missing poll, or a failed poll leaves both
/// readings absent. This does not copy the other role's numbers. This
/// does not read team postpaid Billing Credits or console team prepaid.
/// SuperGrok is paid.
pub fn stored_supergrok_reading_for_role(role: SupergrokAccountRole) -> PinnedSupergrokRow {
    let home = grok_home_path();
    let candidates = super::load_supergrok_session_candidates(&home);
    let Some(chosen) = candidates.iter().find(|candidate| {
        !candidate.hard_expired
            && candidate.headroom.role == role
            && !candidate.access_token.trim().is_empty()
    }) else {
        return PinnedSupergrokRow {
            usage_pct: None,
            dollar_credits_cents: None,
        };
    };
    if snapshot_poll_failed(&home, &chosen.headroom.identity_id) {
        return PinnedSupergrokRow {
            usage_pct: None,
            dollar_credits_cents: None,
        };
    }
    stored_pinned_row(&home, &chosen.headroom.identity_id)
}

/// Account the next request would use before a fully-used switch.
///
/// A Business pin is Business. A Personal pin is Personal. An unset pin is
/// the role of the active base session. A missing identity does not invent
/// a role.
pub fn role_the_next_request_would_use() -> Option<SupergrokAccountRole> {
    role_the_next_request_would_use_for(&load_limits_pins())
}

fn role_the_next_request_would_use_for(pins: &LimitsPins) -> Option<SupergrokAccountRole> {
    match pins.supergrok_identity {
        Some(SupergrokIdentityPin::Personal) => Some(SupergrokAccountRole::Personal),
        Some(SupergrokIdentityPin::Business) => Some(SupergrokAccountRole::Business),
        None => role_of_sending_session(),
    }
}

fn role_of_sending_session() -> Option<SupergrokAccountRole> {
    let home = grok_home_path();
    let identity_id = sending_session_identity_id(&home)?;
    super::load_supergrok_session_candidates(&home)
        .into_iter()
        .find(|candidate| {
            candidate_is_live(candidate) && candidate.headroom.identity_id == identity_id
        })
        .map(|candidate| candidate.headroom.role)
}

/// Included usage of the other account when `role` is fully used.
///
/// `Some(other_usage_pct)` only when this role's included percent is
/// finite and at least 100, the other role has a live session, and that
/// other included percent is finite and below 100. Otherwise `None`.
/// A finite stored `usage_pct` wins. A failed snapshot poll stays absent
/// and is not filled from poll history. Otherwise the latest finite
/// `creditUsagePercent` from that role's billing poll is the reading.
/// This does not select the console API key. SuperGrok is paid.
pub fn other_included_usage_when_this_account_is_fully_used(
    role: SupergrokAccountRole,
) -> Option<f64> {
    let this_pct = included_pct_for_fully_used_switch(role)?;
    if this_pct < 100.0 {
        return None;
    }
    let other = match role {
        SupergrokAccountRole::Personal => SupergrokAccountRole::Business,
        SupergrokAccountRole::Business => SupergrokAccountRole::Personal,
    };
    live_role_access_token(other)?;
    let other_pct = included_pct_for_fully_used_switch(other)?;
    if other_pct < 100.0 {
        Some(other_pct)
    } else {
        None
    }
}

/// Stored `usage_pct` for `role`, else that role's billing poll history.
///
/// A failed snapshot poll is absent. Poll history does not replace it.
fn included_pct_for_fully_used_switch(role: SupergrokAccountRole) -> Option<f64> {
    let home = grok_home_path();
    let identity_id = super::load_supergrok_session_candidates(&home)
        .into_iter()
        .find(|candidate| {
            !candidate.hard_expired
                && candidate.headroom.role == role
                && !candidate.access_token.trim().is_empty()
        })
        .map(|candidate| candidate.headroom.identity_id)?;
    if snapshot_poll_failed(&home, &identity_id) {
        return None;
    }
    if let Some(pct) = stored_supergrok_reading_for_role(role)
        .usage_pct
        .filter(|pct| pct.is_finite())
    {
        return Some(pct);
    }
    finite_poll_history_usage_pct(&identity_id)
}

fn install_other_included_session_when_this_one_is_fully_used(
    config: &mut xai_grok_sampler::SamplerConfig,
    this_role: SupergrokAccountRole,
) {
    match this_role {
        SupergrokAccountRole::Business => {
            install_live_personal_session_for_included_limits(config);
        }
        SupergrokAccountRole::Personal => {
            apply_supergrok_identity_pin_to_sampler_config(config, SupergrokIdentityPin::Business);
            let mut kept = load_limits_pins();
            kept.meter_source = Some(MeterSource::Included);
            kept.supergrok_identity = Some(SupergrokIdentityPin::Business);
            kept.use_console = false;
            let _ = save_limits_pins(&kept);
        }
    }
}

/// A failed poll is not a figure. `ok` and `never` are not this.
fn snapshot_poll_failed(home: &Path, identity_id: &str) -> bool {
    let Some(doc) = super::limits_snapshot_hub::read_limits_snapshot_file(home) else {
        return false;
    };
    let Some(row) = doc
        .identities
        .iter()
        .find(|row| row.identity_id == identity_id)
    else {
        return false;
    };
    matches!(
        row.poll_outcome.as_str(),
        super::POLL_OUTCOME_AUTH | super::POLL_OUTCOME_NETWORK | super::POLL_OUTCOME_OTHER
    )
}

fn stored_pinned_row(home: &Path, identity_id: &str) -> PinnedSupergrokRow {
    let mut usage_pct = None;
    let mut dollar_credits_cents = None;
    if let Some(doc) = super::limits_snapshot_hub::read_limits_snapshot_file(home) {
        if let Some(row) = doc
            .identities
            .iter()
            .find(|row| row.identity_id == identity_id)
        {
            usage_pct = row.usage_pct.filter(|pct| pct.is_finite());
            dollar_credits_cents = row.dollar_credits_cents;
        }
    }
    if let Some(fields) = super::included_billing_fields_snapshot().get(identity_id) {
        if usage_pct.is_none() {
            usage_pct = fields.usage_pct.filter(|pct| pct.is_finite());
        }
        if dollar_credits_cents.is_none() {
            dollar_credits_cents = fields.prepaid_balance_cents;
        }
    }
    PinnedSupergrokRow {
        usage_pct,
        dollar_credits_cents,
    }
}

/// Included SuperGrok period percent of the session the next request
/// sends when the identity pin is unset.
///
/// `None` means no live sending session was found. `Some(None)` means
/// that session was identified and its percent was not stored. The chip
/// may then use a known view balance percent. A stored percent returned
/// here wins over that view balance, so a personal view percent is not
/// substituted for a Team bearer that already stored its own percent.
/// Do not substitute another session's stored percent. Do not invent
/// `limits 0%`.
///
/// The active base session is the bearer. A Team base uses that business
/// row's `usage_pct`. A personal base uses the personal row. A live
/// personal multi-slot does not replace a live Team base. Snapshot, then
/// the process cache. When both lack the percent, a finite
/// `creditUsagePercent` already stored by the billing read is copied into
/// the process cache. This does not add a URL, rewrite the snapshot, or
/// read team postpaid Billing Credits or console team prepaid.
pub fn included_usage_pct_of_sending_session() -> Option<Option<f64>> {
    if load_limits_pins().supergrok_identity.is_some() {
        return None;
    }
    let home = grok_home_path();
    let identity_id = sending_session_identity_id(&home)?;
    let mut usage_pct = stored_pinned_row(&home, &identity_id)
        .usage_pct
        .filter(|pct| pct.is_finite());
    if usage_pct.is_none()
        && let Some(pct) = finite_poll_history_usage_pct(&identity_id)
    {
        super::remember_supergrok_included_billing(&identity_id, pct, None, None);
        usage_pct = Some(pct);
    }
    Some(usage_pct)
}

fn candidate_is_live(candidate: &SupergrokSessionCandidate) -> bool {
    !candidate.hard_expired && !candidate.access_token.trim().is_empty()
}

/// Identity of the live session the next request sends when the identity
/// pin is unset. The active base wins. A missing or hard-expired base
/// falls back to a live personal session, then a live Team session.
fn sending_session_identity_id(home: &Path) -> Option<String> {
    let candidates = super::load_supergrok_session_candidates(home);
    if let Some(active) = super::active_supergrok_identity_id(home) {
        let active_is_live = candidates.iter().any(|candidate| {
            candidate_is_live(candidate) && candidate.headroom.identity_id == active
        });
        if active_is_live {
            return Some(active);
        }
    }
    if let Some(personal) = candidates.iter().find(|candidate| {
        candidate_is_live(candidate) && candidate.headroom.role == SupergrokAccountRole::Personal
    }) {
        return Some(personal.headroom.identity_id.clone());
    }
    candidates
        .iter()
        .find(|candidate| {
            candidate_is_live(candidate)
                && candidate.headroom.role == SupergrokAccountRole::Business
        })
        .map(|candidate| candidate.headroom.identity_id.clone())
}

/// Latest finite `creditUsagePercent` already stored for this identity.
/// A missing sample or a non-finite field stays absent.
fn finite_poll_history_usage_pct(identity_id: &str) -> Option<f64> {
    let history = super::included_poll_history_for(identity_id);
    let pct = history.last()?.credit_usage_percent;
    pct.is_finite().then_some(pct)
}

fn apply_supergrok_identity_pin_to_sampler_config(
    config: &mut xai_grok_sampler::SamplerConfig,
    pin: SupergrokIdentityPin,
) {
    let wanted = match pin {
        SupergrokIdentityPin::Personal => SupergrokAccountRole::Personal,
        SupergrokIdentityPin::Business => SupergrokAccountRole::Business,
    };
    let home = grok_home_path();
    let candidates = super::load_supergrok_session_candidates(&home);
    let Some(chosen) = candidates.iter().find(|c: &&SupergrokSessionCandidate| {
        !c.hard_expired && c.headroom.role == wanted && !c.access_token.trim().is_empty()
    }) else {
        xai_grok_sampler::prefer_supergrok_identity_for_stay_pin(config);
        return;
    };
    let token = chosen.access_token.trim().to_owned();
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    config.failover_api_keys.retain(|k| k.trim() != token);
    if !active.is_empty() && active != token {
        config.failover_api_keys.retain(|k| k.trim() != active);
        config.failover_api_keys.insert(0, active);
    }
    config.api_key = Some(token.clone());
    config.session_identity_key = Some(token);
    xai_grok_sampler::prefer_supergrok_identity_for_stay_pin(config);
}

/// True when the stored included-period session and the stored console API
/// key each have a real refusal memo. A client 100% printout does not write
/// that memo, so this stays false.
pub fn included_period_and_console_api_credits_both_refused() -> bool {
    let home = grok_home_path();
    let Some(session) = stored_included_period_session_key(&home) else {
        return false;
    };
    let Some(console) = super::read_api_key(&home) else {
        return false;
    };
    let session = session.trim();
    let console = console.trim();
    if session.is_empty() || console.is_empty() || session == console {
        return false;
    }
    xai_grok_sampler::is_credential_exhausted(session)
        && xai_grok_sampler::is_credential_exhausted(console)
}

fn stored_included_period_session_key(home: &Path) -> Option<String> {
    let map = super::read_auth_json(&home.join("auth.json")).ok()?;
    let refused = crate::session_bus::config::load_bus_config(home).refused_sign_in_emails;
    map.iter().find_map(|(scope, auth)| {
        if scope.as_str() == super::model::API_KEY_SCOPE {
            return None;
        }
        if !super::model::is_supergrok_session_mode(auth.auth_mode) {
            return None;
        }
        if let Some(email) = super::model::stored_account_email(auth)
            && super::email_is_refused(&email, &refused)
        {
            return None;
        }
        let key = auth.key.trim();
        if key.is_empty() {
            None
        } else {
            Some(key.to_owned())
        }
    })
}

/// True when `auth.json` holds a SuperGrok Team / Business login.
fn stored_team_login_present() -> bool {
    let path = grok_home_path().join("auth.json");
    let Ok(map) = super::read_auth_json(&path) else {
        return false;
    };
    map.values().any(|auth| {
        super::model::is_supergrok_session_mode(auth.auth_mode) && auth.is_team_principal()
    })
}

/// Env, credentials store, then `auth.json` API key. Unique, first-seen order.
/// Uses [`grok_home_path`] (reads `GROK_HOME` each call) so tests isolate.
fn stored_console_keys_for_use_console() -> Vec<String> {
    let mut keys = Vec::new();
    let mut push = |part: String| {
        if !part.is_empty() && !keys.iter().any(|k| k == &part) {
            keys.push(part);
        }
    };
    if let Ok(raw) = crate::agent::auth_method::read_xai_api_key_env() {
        for part in crate::agent::config::split_api_key_list(&raw) {
            push(part);
        }
    }
    let home = grok_home_path();
    let store = super::credentials_store::CredentialsStore::at_grok_home(&home);
    if let Ok(stored) = super::xai_console::load_stored_console_api_keys(&store) {
        for part in stored {
            push(part);
        }
    }
    if let Some(disk) = super::read_api_key(&home) {
        for part in crate::agent::config::split_api_key_list(&disk) {
            push(part);
        }
    }
    keys
}

fn failover_has_console_candidate(config: &xai_grok_sampler::SamplerConfig) -> bool {
    let active = config.api_key.as_deref().unwrap_or("").trim();
    let sess = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    config.failover_api_keys.iter().any(|k| {
        let t = k.trim();
        !t.is_empty() && t != active && (sess.is_empty() || t != sess)
    })
}

/// Failover keys: usable SuperGrok pool accounts, then console. Skip listed
/// emails and currently limited accounts. Does not delete store items.
fn pool_key_rate_limit_remaining(
    config: &xai_grok_sampler::SamplerConfig,
    key: &str,
) -> std::time::Duration {
    let token = key.trim();
    if token.is_empty() {
        return std::time::Duration::ZERO;
    }
    let rate_key = grok_rate_limit::ProviderKey::from_base_url_and_key_fingerprint(
        &config.base_url,
        &grok_rate_limit::fingerprint_secret(token),
    );
    crate::shared_http_rate_limit::shared_store().remaining(&rate_key)
}

/// First not-limited pool account is the live `api_key`. Remaining pool
/// accounts stay in order as failover. Console keys are last. Pooled mode
/// has no primary: this does not overwrite `session_identity_key`. SuperGrok
/// is paid. When every slot currently has a short reset_time, still pick a
/// usable pool slot so a ranked auth.json login is not the live key. Do not
/// hop to a stored console key.
///
/// Live failover between pool slots runs in the sampler
/// ([xai_grok_sampler::pool_failover]): this fills auth_pool with every
/// usable pool slot, ordered by headroom from the leader's limits snapshot,
/// and wires the slot refresher, the limited-wait observer and the failover
/// log. console_api_key stays None, so a 429, credential rejection or used-up
/// limit on a pool slot moves only to another pool slot and never to a
/// stored console key; with every slot out the request fails with a clear
/// message.
fn apply_pooled_live_and_failover(config: &mut xai_grok_sampler::SamplerConfig) {
    let home = grok_home_path();
    let refused = crate::session_bus::config::load_bus_config(&home).refused_sign_in_emails;
    let pool = super::SuperGrokPool::open(&home);
    let mut accounts = pool.load_for_use(&refused).unwrap_or_default();
    // #322: start on the slot this turn begins on (begin_pool_turn moves it
    // once per turn), so turns rotate across the pool instead of always
    // starting on slot 1, and rebuilds inside one turn keep its slot. The
    // headroom sort below is stable, so slots with no reading keep this order.
    pool.rotate_to_turn_start(&mut accounts);
    let headroom = pool_used_pct_from_snapshot(&home);
    let ordered = order_pool_slots_by_headroom(accounts, |a| a.slot.user_id.as_str(), &headroom);
    let now = jiff::Timestamp::now();
    let live = ordered
        .iter()
        .find(|account| {
            !xai_grok_login::pool::slot_is_dead(&account.slot)
                && !pool_account_is_limited(account, config, now)
        })
        .map(|account| account.key.clone())
        .or_else(|| first_not_limited_pool_key(config))
        .or_else(|| {
            ordered
                .iter()
                .find(|account| {
                    !account.key.trim().is_empty()
                        && !xai_grok_login::pool::slot_is_dead(&account.slot)
                })
                .map(|account| account.key.clone())
        });
    if let Some(live) = live {
        config.api_key = Some(live);
        if let Some(resolver) = config.bearer_resolver.take()
            && config.stashed_bearer_resolver.is_none()
        {
            config.stashed_bearer_resolver = Some(resolver);
        }
        if let Some(url) = config.session_base_url.clone() {
            config.base_url = url;
        }
    }
    // Rebuild failover: remaining pool accounts in file order, console last.
    // In pooled mode the sampler's pool failover handles every pool-key
    // failure first and never walks into the console key.
    config.failover_api_keys.clear();
    inject_pool_into_failover(config, false);
    install_pooled_live_failover(config, &home, &ordered);
}

/// Begin a new pooled turn (#322): the turn starts on the slot after the one
/// the last turn started on. Called once per turn from prepare_sampler_for_turn,
/// before the turn's config is built; does nothing outside pooled mode.
pub fn begin_pool_turn() {
    let home = grok_home_path();
    let refused = crate::session_bus::config::load_bus_config(&home).refused_sign_in_emails;
    if xai_grok_login::pooled_mode(&home, &refused).is_none() {
        return;
    }
    let _ = super::SuperGrokPool::open(&home).begin_turn();
}

/// Fill auth_pool in headroom order and wire the pooled failover hooks.
fn install_pooled_live_failover(
    config: &mut xai_grok_sampler::SamplerConfig,
    home: &std::path::Path,
    ordered: &[super::LoadedPoolAccount],
) {
    config.auth_pool = ordered
        .iter()
        .filter(|account| !account.key.trim().is_empty())
        .map(|account| xai_grok_sampler::auth::AuthEntry {
            email: String::new(),
            api_key: account.key.clone(),
            user_id: account.slot.user_id.clone(),
        })
        .collect();
    // Never a stale auth.json console key in pooled mode.
    config.console_api_key = None;
    let observe_home = home.to_path_buf();
    config.pool_limited_wait_observer = Some(std::sync::Arc::new(
        move |user_id: &str, wait: std::time::Duration| {
            let _ = super::SuperGrokPool::open(&observe_home).observe_limited_wait(user_id, wait);
        },
    ));
    let refresh_home = home.to_path_buf();
    config.pool_token_refresher = Some(std::sync::Arc::new(move |user_id: String| {
        let home = refresh_home.clone();
        Box::pin(async move { refresh_pool_slot_for_live_request(&home, &user_id).await })
            as std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>>
    }));
    // Other sessions' cooldowns: a slot whose reset time is still ahead in the
    // shared pool store is out for every session.
    let health_home = home.to_path_buf();
    config.pool_health_probe = Some(std::sync::Arc::new(Box::new(move |user_id: &str| {
        let now = jiff::Timestamp::now();
        super::SuperGrokPool::open(&health_home)
            .load_slots()
            .ok()
            .is_some_and(|slots| {
                slots.iter().any(|slot| {
                    slot.user_id == user_id && slot.reset_time.is_some_and(|reset| reset > now)
                })
            })
    })));
    let cooldown_home = home.to_path_buf();
    config.pool_cooldown_probe = Some(std::sync::Arc::new(Box::new(move |user_id: &str| {
        let now = jiff::Timestamp::now();
        super::SuperGrokPool::open(&cooldown_home)
            .load_slots()
            .ok()
            .and_then(|slots| {
                slots
                    .iter()
                    .find(|slot| slot.user_id == user_id)
                    .and_then(|slot| slot.reset_time)
            })
            .filter(|reset| *reset > now)
            .and_then(|reset| std::time::Duration::try_from(reset.duration_since(now)).ok())
            .unwrap_or(std::time::Duration::ZERO)
    })));
    // Mid-turn failover order: most headroom first, read when it is needed.
    let headroom_home = home.to_path_buf();
    config.pool_headroom_order = Some(std::sync::Arc::new(Box::new(move || {
        let used = pool_used_pct_from_snapshot(&headroom_home);
        let slots = super::SuperGrokPool::open(&headroom_home)
            .load_slots()
            .unwrap_or_default();
        order_pool_slots_by_headroom(slots, |slot| slot.user_id.as_str(), &used)
            .into_iter()
            .map(|slot| slot.user_id)
            .collect()
    })));
    config.pool_event_observer = Some(std::sync::Arc::new(
        |event: &xai_grok_sampler::pool_failover::PoolFailoverEvent| {
            xai_grok_telemetry::unified_log::info(
                "limits pool: failover",
                None,
                Some(pool_failover_log_fields(event)),
            );
        },
    ));
}

/// unified.jsonl fields for one pooled failover step: slot order and reason
/// only, never a key, token or email.
pub(crate) fn pool_failover_log_fields(
    event: &xai_grok_sampler::pool_failover::PoolFailoverEvent,
) -> serde_json::Value {
    serde_json::json!({
        "action": event.action,
        "from_slot": event.from_slot,
        "to_slot": event.to_slot,
        "reason": event.reason,
        "slots": event.slots,
    })
}

/// Refresh one pool slot for a live request with that slot's own sign-in
/// details, save the new tokens for that slot, and return the new key.
async fn refresh_pool_slot_for_live_request(
    home: &std::path::Path,
    user_id: &str,
) -> Option<String> {
    let refused = crate::session_bus::config::load_bus_config(home).refused_sign_in_emails;
    let pool = super::SuperGrokPool::open(home);
    let account = pool
        .load_for_use(&refused)
        .ok()?
        .into_iter()
        .find(|account| account.slot.user_id == user_id)?;
    let outcome = crate::extensions::billing::refresh_pool_slot_with_backoff(
        &pool,
        &account.slot,
        &account.key,
        account.refresh_token.as_deref(),
        jiff::Timestamp::now(),
    )
    .await;
    xai_grok_telemetry::unified_log::info(
        "limits pool: slot refreshed for live request",
        None,
        Some(serde_json::json!({
            "order": account.slot.order,
            "refresh": outcome.log_name(),
        })),
    );
    match outcome {
        crate::extensions::billing::PoolSlotRefresh::Refreshed { key, refresh_token } => {
            pool.refresh_account(user_id, &key, refresh_token.as_deref())
                .ok()?;
            Some(key)
        }
        _ => None,
    }
}

/// used_pct per pool user id from the leader's limits snapshot (no network).
fn pool_used_pct_from_snapshot(home: &std::path::Path) -> std::collections::HashMap<String, f64> {
    let mut out = std::collections::HashMap::new();
    let Some(doc) = super::limits_snapshot_hub::read_limits_snapshot_file(home) else {
        return out;
    };
    for id in &doc.identities {
        if let Some(pct) = id.usage_pct {
            out.insert(id.identity_id.clone(), pct);
        }
    }
    for row in &doc.pool_accounts {
        if let Some(pct) = row.used_pct {
            out.insert(row.user_id.clone(), pct);
        }
    }
    out
}

/// Order pool slots so ones with headroom come first: known usage under 100%
/// (least used first), then unknown usage (file order), then used up. Stable,
/// so ties keep file order.
pub(crate) fn order_pool_slots_by_headroom<T>(
    mut slots: Vec<T>,
    user_id: impl Fn(&T) -> &str,
    used_pct: &std::collections::HashMap<String, f64>,
) -> Vec<T> {
    let rank = |slot: &T| -> (u8, f64) {
        match used_pct.get(user_id(slot)).copied() {
            Some(pct) if pct < 100.0 => (0, pct),
            Some(pct) => (2, pct),
            None => (1, 0.0),
        }
    };
    slots.sort_by(|a, b| {
        let (ra, pa) = rank(a);
        let (rb, pb) = rank(b);
        ra.cmp(&rb)
            .then(pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal))
    });
    slots
}

fn first_not_limited_pool_key(config: &xai_grok_sampler::SamplerConfig) -> Option<String> {
    not_limited_pool_keys(config).into_iter().next()
}

fn pool_account_is_limited(
    account: &super::LoadedPoolAccount,
    config: &xai_grok_sampler::SamplerConfig,
    now: jiff::Timestamp,
) -> bool {
    if account.key.trim().is_empty() {
        return true;
    }
    let exhausted = xai_grok_sampler::is_credential_exhausted(account.key.trim());
    let until_reset = account.slot.reset_time.is_some_and(|reset| reset > now);
    let wait = pool_key_rate_limit_remaining(config, &account.key);
    exhausted || until_reset || !wait.is_zero()
}

fn not_limited_pool_keys(config: &xai_grok_sampler::SamplerConfig) -> Vec<String> {
    let home = grok_home_path();
    let refused = crate::session_bus::config::load_bus_config(&home).refused_sign_in_emails;
    let pool = super::SuperGrokPool::open(&home);
    let now = jiff::Timestamp::now();
    let mut pool_keys = Vec::new();
    let mut earliest_reset: Option<jiff::Timestamp> = None;
    let mut considered = 0usize;
    let mut limited = 0usize;
    if let Ok(accounts) = pool.load_for_use(&refused) {
        for account in accounts {
            considered += 1;
            if pool_account_is_limited(&account, config, now) {
                limited += 1;
                if let Some(reset) = account.slot.reset_time {
                    earliest_reset = Some(match earliest_reset {
                        Some(current) if current <= reset => current,
                        _ => reset,
                    });
                }
                continue;
            }
            pool_keys.push(account.key);
        }
    }
    if considered > 0 && limited == considered {
        tracing::warn!(
            considered,
            earliest_reset = earliest_reset.map(|t| t.to_string()),
            "every SuperGrok pool account is limited; sampler keeps the live key and injects console failover"
        );
    }
    pool_keys
}

/// Put not-limited pool keys, then (single-login mode only, `include_console`)
/// stored console keys, onto the failover list. Pooled mode passes false: the
/// stored console key is never part of pooled failover.
fn inject_pool_into_failover(config: &mut xai_grok_sampler::SamplerConfig, include_console: bool) {
    let home = grok_home_path();
    let refused = crate::session_bus::config::load_bus_config(&home).refused_sign_in_emails;
    let pool = super::SuperGrokPool::open(&home);
    let now = jiff::Timestamp::now();
    let mut pool_keys = Vec::new();
    let mut earliest_reset: Option<jiff::Timestamp> = None;
    let mut considered = 0usize;
    let mut limited = 0usize;
    if let Ok(accounts) = pool.load_for_use(&refused) {
        for account in accounts {
            considered += 1;
            let exhausted = xai_grok_sampler::is_credential_exhausted(account.key.trim());
            let until_reset = account.slot.reset_time.is_some_and(|reset| reset > now);
            let wait = pool_key_rate_limit_remaining(config, &account.key);
            if exhausted && !until_reset {
                let _ = pool.observe_limited_wait(&account.slot.user_id, super::DEFAULT_LIMIT_WAIT);
            } else if !wait.is_zero() {
                let _ = pool.observe_limited_wait(&account.slot.user_id, wait);
            }
            if exhausted || until_reset || !wait.is_zero() {
                limited += 1;
                if let Some(reset) = account.slot.reset_time.filter(|reset| *reset > now) {
                    earliest_reset = Some(match earliest_reset {
                        Some(current) if current <= reset => current,
                        _ => reset,
                    });
                } else {
                    let secs = i64::try_from(super::DEFAULT_LIMIT_WAIT.as_secs()).unwrap_or(60);
                    let implied = now + jiff::SignedDuration::from_secs(secs);
                    earliest_reset = Some(match earliest_reset {
                        Some(current) if current <= implied => current,
                        _ => implied,
                    });
                }
                continue;
            }
            if !account.key.trim().is_empty() {
                pool_keys.push(account.key);
            }
        }
    }
    if considered > 0 && limited == considered {
        if let Some(reset) = earliest_reset {
            tracing::warn!(
                earliest_reset = %reset,
                "every pool account is rate-limited. Earliest reset: {reset}"
            );
        }
    }

    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    let sess = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();
    let mut ordered: Vec<String> = Vec::new();
    let mut push_unique = |key: String| -> bool {
        let t = key.trim();
        if t.is_empty() || t == active || (!sess.is_empty() && t == sess) {
            return false;
        }
        if ordered.iter().any(|existing| existing.trim() == t) {
            return false;
        }
        ordered.push(key);
        true
    };
    for key in pool_keys {
        push_unique(key);
    }
    let console_keys = if include_console {
        stored_console_keys_for_use_console()
    } else {
        Vec::new()
    };
    let mut added_console = false;
    for key in &console_keys {
        if xai_grok_sampler::is_credential_exhausted(key.trim()) {
            continue;
        }
        if push_unique(key.clone()) {
            added_console = true;
        }
    }
    let existing = std::mem::take(&mut config.failover_api_keys);
    for key in existing {
        push_unique(key);
    }
    config.failover_api_keys = ordered;
    if added_console && config.failover_base_url.is_none() {
        config.failover_base_url = Some(super::xai_console::XAI_CONSOLE_API_URL.to_owned());
    }
}

/// Put not-limited pool keys, then stored console keys, onto the failover list.
/// Pooled apply keeps [`inject_pool_into_failover`] with `include_console: false`.
pub fn inject_pool_then_console_into_failover(config: &mut xai_grok_sampler::SamplerConfig) {
    inject_pool_into_failover(config, true);
}

/// Put stored console keys onto the sampler failover list when live failover
/// has no console candidate, so use-console does not require a prior dual-auth
/// failover entry.
fn inject_stored_console_keys_into_failover(config: &mut xai_grok_sampler::SamplerConfig) {
    if failover_has_console_candidate(config) {
        return;
    }
    let keys = stored_console_keys_for_use_console();
    if keys.is_empty() {
        return;
    }
    let active = config.api_key.as_deref().unwrap_or("").trim().to_owned();
    let sess = config
        .session_identity_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();
    let mut to_add = Vec::new();
    for key in keys {
        let t = key.trim();
        if t.is_empty() || t == active || (!sess.is_empty() && t == sess) {
            continue;
        }
        if xai_grok_sampler::is_credential_exhausted(t) {
            continue;
        }
        if config.failover_api_keys.iter().any(|k| k.trim() == t) {
            continue;
        }
        to_add.push(key);
    }
    for (i, key) in to_add.into_iter().enumerate() {
        config.failover_api_keys.insert(i, key);
    }
    if config.failover_base_url.is_none() {
        config.failover_base_url = Some(super::xai_console::XAI_CONSOLE_API_URL.to_owned());
    }
}

/// Persist `/limits meter` / `grok-oss limits meter` source pin.
pub fn apply_meter_source(source: MeterSource) -> Result<(), std::io::Error> {
    let mut pins = load_limits_pins();
    pins.meter_source = Some(source);
    save_limits_pins(&pins)
}

/// A live SuperGrok session JWT. Hard-expired rows are not live.
fn auth_is_live_supergrok_session(auth: &super::model::GrokAuth) -> bool {
    super::model::is_supergrok_session_mode(auth.auth_mode)
        && !auth.key.trim().is_empty()
        && !super::model::is_expired_with_buffer(auth, jiff::SignedDuration::ZERO)
}

/// `(personal, team)` from `auth.json`. Read-only. An unread meter is not a percent.
fn live_personal_and_team_session_flags() -> (bool, bool) {
    let path = grok_home_path().join("auth.json");
    let Ok(map) = super::read_auth_json(&path) else {
        return (false, false);
    };
    let mut personal = false;
    let mut team = false;
    for auth in map.values() {
        if !auth_is_live_supergrok_session(auth) {
            continue;
        }
        if auth.is_team_principal() {
            team = true;
        } else {
            personal = true;
        }
    }
    (personal, team)
}

/// True when a live Team JWT would be the next request and that request
/// is not the included-period choice. The Included meter pin returns
/// before this, including when the identity pin is Business. Included
/// plus Business is that business row's included percent, not team
/// postpaid Billing Credits.
fn next_request_sends_team_jwt_not_included_period(pins: &LimitsPins) -> bool {
    let (personal, team) = live_personal_and_team_session_flags();
    if !team {
        return false;
    }
    if pins.supergrok_identity == Some(SupergrokIdentityPin::Business) {
        return true;
    }
    if pins.supergrok_identity == Some(SupergrokIdentityPin::Personal) && personal {
        return false;
    }
    !personal
}

/// Whether the next request draws included SuperGrok period limits.
///
/// The status chip and the limits card must use this. Do not paint a limits
/// label when this is false. A DollarCredits pin is SuperGrok dollar credits.
/// A Console pin with team prepaid remaining is console API credits. Neither
/// is included SuperGrok period limits. `use_console` is not that meter.
/// An explicit Included pin is that meter, including beside a Team JWT.
/// Without that pin, a live Team JWT with no live personal SuperGrok session
/// does not draw included SuperGrok period limits, so an unread meter must
/// not paint `limits 0%`. When the fully-used switch applies and
/// `use_console` is false, this is true, including a DollarCredits pin and
/// an unset meter pin while `preferred_method` is `api_key`. A missing
/// other percent does not force `limits 0%`.
pub fn next_request_draws_included_period_limits() -> bool {
    next_request_draws_included_period_limits_for(&load_limits_pins())
}

/// Same rule as [`next_request_draws_included_period_limits`] for a pins value.
pub fn next_request_draws_included_period_limits_for(pins: &LimitsPins) -> bool {
    if pins.use_console {
        return false;
    }
    if let Some(role) = role_the_next_request_would_use_for(pins)
        && other_included_usage_when_this_account_is_fully_used(role).is_some()
    {
        return true;
    }
    let pins_allow = match pins.meter_source {
        // The operator chose included SuperGrok period limits. A Team JWT
        // does not veto that choice, and this does not set `use_console`.
        Some(MeterSource::Included) => return true,
        Some(MeterSource::DollarCredits) => false,
        Some(MeterSource::Console) => !console_team_prepaid_available(),
        None | Some(MeterSource::Combined) => {
            let console_primary_blocks_default = disk_preferred_is_console_primary()
                && (pins.stay_supergrok || pins.supergrok_identity.is_some());
            !console_primary_blocks_default
        }
    };
    pins_allow && !next_request_sends_team_jwt_not_included_period(pins)
}

/// Limits mode is the default. Included SuperGrok period limits are enabled.
///
/// Default pins have no meter pin, `use_console` false, and `stay_supergrok`
/// false. `[auth] auto_use_included_limits` defaults on. That is limits mode,
/// and the next request draws included SuperGrok period limits.
pub fn limits_mode_enables_included_period_limits_by_default() -> bool {
    let pins = LimitsPins::default();
    super::default_auto_use_included_limits()
        && pins.meter_source.is_none()
        && !pins.use_console
        && !pins.stay_supergrok
        && pins.supergrok_identity.is_none()
        && next_request_draws_included_period_limits_for(&pins)
}

/// Stock `[auth] preferred_method = "api_key"` under `$GROK_HOME/config.toml`.
/// Campaign / overlay loaders are not consulted so a temp `$GROK_HOME` stays isolated.
fn disk_preferred_is_console_primary() -> bool {
    let path = grok_home_path().join("config.toml");
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = toml::from_str::<toml::Value>(&text) else {
        return false;
    };
    let method = value
        .get("auth")
        .or_else(|| value.get("grok_com_config"))
        .and_then(|t| t.get("preferred_method"))
        .and_then(|v| v.as_str());
    matches!(method, Some("api_key"))
}

/// Best-effort atomic write (temp + rename), like exhaust memos.
pub fn save_limits_pins(pins: &LimitsPins) -> std::io::Result<()> {
    save_limits_pins_under(&grok_home_path(), pins)
}

/// Same as [`save_limits_pins`], under an explicit home (unit tests).
pub fn save_limits_pins_under(grok_home: &Path, pins: &LimitsPins) -> std::io::Result<()> {
    fs::create_dir_all(grok_home)?;
    let path = grok_home.join(LIMITS_PINS_FILE);
    let data = serde_json::to_vec_pretty(pins)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // Same as exhaust memos: `.with_extension("json.tmp")` replaces `.json`.
    let tmp = path.with_extension("json.tmp");
    let write = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(&data)?;
        let _ = f.sync_all();
        drop(f);
        fs::rename(&tmp, &path)
    })();
    if write.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::config::Config;
    use crate::auth::{GrokComConfig, PreferredAuthMethod};
    use crate::grok_oss::GROK_OSS_DB_FILE;
    use std::fs;
    use tempfile::TempDir;
    use xai_grok_test_support::EnvGuard;

    fn stock_preferred_method_toml() -> toml::Value {
        toml::from_str(
            r#"
[auth]
preferred_method = "api_key"
"#,
        )
        .expect("stock preferred_method toml")
    }

    /// Stock `GrokComConfig` fields only: no stay-SuperGrok or meter-source pin
    /// on `[auth]`. Adding those fields here must fail this destructure.
    fn assert_grok_com_config_has_only_stock_fields(cfg: &GrokComConfig) {
        let GrokComConfig {
            grok_ws_origin: _,
            grok_ws_url: _,
            token_header: _,
            oidc: _,
            oauth2: _,
            auth_provider_command: _,
            auth_provider_label: _,
            auth_token_ttl: _,
            disable_api_key_auth: _,
            force_login_team_uuid: _,
            preferred_method: _,
            auto_use_included_limits: _,
            allow_spend_when_free_period_debit_unproven: _,
        } = cfg;
    }

    #[test]
    #[serial_test::serial]
    fn stock_preferred_method_config_loads_without_surmount_auth_keys() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());

        let cfg = Config::new_from_toml_cfg(&stock_preferred_method_toml())
            .expect("stock [auth] preferred_method = api_key must load");
        assert_eq!(
            cfg.grok_com_config.preferred_method,
            Some(PreferredAuthMethod::ApiKey)
        );
        assert_grok_com_config_has_only_stock_fields(&cfg.grok_com_config);

        assert!(
            !home.path().join(LIMITS_PINS_FILE).exists(),
            "sidecar must be missing for fail-open defaults"
        );
        let pins = load_limits_pins();
        assert!(!pins.stay_supergrok);
        assert_eq!(pins.meter_source, None);
        let under = load_limits_pins_under(home.path());
        assert!(!under.stay_supergrok);
        assert_eq!(under.meter_source, None);
    }

    #[test]
    #[serial_test::serial]
    fn surmount_pin_file_does_not_require_new_auth_keys() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        fs::write(
            home.path().join(LIMITS_PINS_FILE),
            r#"{"stay_supergrok":true,"meter_source":"dollar-credits"}"#,
        )
        .expect("write sidecar");

        let cfg = Config::new_from_toml_cfg(&stock_preferred_method_toml())
            .expect("stock toml still loads when sidecar is present");
        assert_eq!(
            cfg.grok_com_config.preferred_method,
            Some(PreferredAuthMethod::ApiKey)
        );
        assert_grok_com_config_has_only_stock_fields(&cfg.grok_com_config);

        let pins = load_limits_pins_under(home.path());
        assert!(pins.stay_supergrok);
        assert_eq!(pins.meter_source, Some(MeterSource::DollarCredits));
    }

    #[test]
    #[serial_test::serial]
    fn exhaust_memo_stays_under_exhausted_credits_pins_are_sibling_file() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let grok_home = home.path();

        let expected = grok_home.join(LIMITS_PINS_FILE);
        assert_eq!(limits_pins_path(), expected);
        assert_eq!(expected, grok_home.join("limits_pins.json"));
        assert!(
            !expected.starts_with(grok_home.join("exhausted_credits")),
            "pins must not live under exhausted_credits/"
        );
        assert_ne!(
            expected.file_name(),
            Some(std::ffi::OsStr::new(GROK_OSS_DB_FILE)),
            "pins must not be grok_oss.db"
        );

        let exhaust_dir = grok_home.join("exhausted_credits");
        fs::create_dir_all(&exhaust_dir).expect("exhaust dir");
        let memo = exhaust_dir.join("abc123.json");
        let original = "{\n  \"until_unix_ms\": 1\n}";
        fs::write(&memo, original).expect("seed exhaust memo");

        let pins = LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: None,
        };
        save_limits_pins(&pins).expect("save pins");
        save_limits_pins_under(grok_home, &pins).expect("save pins under home");

        assert_eq!(
            fs::read_to_string(&memo).expect("read exhaust memo"),
            original,
            "saving pins must not rewrite exhausted_credits/*.json bodies"
        );
        assert!(
            !exhaust_dir.join(LIMITS_PINS_FILE).exists(),
            "pins must not be a file inside exhausted_credits/"
        );
        assert!(
            expected.exists(),
            "pins must land at $GROK_HOME/limits_pins.json"
        );
    }

    #[test]
    #[serial_test::serial]
    fn missing_limits_pins_file_returns_defaults() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        assert!(!home.path().join(LIMITS_PINS_FILE).exists());
        let pins = load_limits_pins();
        assert!(!pins.stay_supergrok);
        assert_eq!(pins.meter_source, None);
        let under = load_limits_pins_under(home.path());
        assert_eq!(under, LimitsPins::default());
    }

    #[test]
    #[serial_test::serial]
    fn limits_pins_round_trip_save_then_load_under_temp_grok_home() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let pins = LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: Some(MeterSource::Console),
            supergrok_identity: None,
        };
        save_limits_pins_under(home.path(), &pins).expect("save under home");
        assert_eq!(load_limits_pins_under(home.path()), pins);
        save_limits_pins(&LimitsPins {
            stay_supergrok: false,
            use_console: false,
            meter_source: Some(MeterSource::Combined),
            supergrok_identity: None,
        })
        .expect("save via GROK_HOME");
        let loaded = load_limits_pins();
        assert!(!loaded.stay_supergrok);
        assert_eq!(loaded.meter_source, Some(MeterSource::Combined));
    }

    #[test]
    #[serial_test::serial]
    fn corrupt_limits_pins_json_fail_opens_to_defaults() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        fs::write(home.path().join(LIMITS_PINS_FILE), "this is not json {")
            .expect("write corrupt sidecar");
        let pins = load_limits_pins_under(home.path());
        assert!(!pins.stay_supergrok);
        assert_eq!(pins.meter_source, None);
        let via_env = load_limits_pins();
        assert_eq!(via_env, LimitsPins::default());
    }

    /// Stay SuperGrok must persist the sidecar pin and clear a false exhaust
    /// memo so SuperGrok is used again without requiring console credits.
    #[test]
    #[serial_test::serial]
    fn stay_supergrok_clears_false_exhaust_without_console_credits() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        xai_grok_sampler::clear_all_including_durable();

        xai_grok_sampler::mark_exhausted("fp-false-exhaust");
        assert!(
            xai_grok_sampler::is_exhausted("fp-false-exhaust"),
            "precondition: false exhaust memo is live"
        );
        assert!(
            !home.path().join("console").exists(),
            "this recovery must not require console credits on disk"
        );

        let outcome = apply_stay_supergrok().expect("apply stay SuperGrok");
        assert_eq!(outcome, StaySupergrokApply::Applied);

        let pins = load_limits_pins();
        assert!(
            pins.stay_supergrok,
            "sidecar must persist stay SuperGrok without a new [auth] key"
        );
        assert!(
            !xai_grok_sampler::is_exhausted("fp-false-exhaust"),
            "false exhaust memo must be cleared so SuperGrok is used again"
        );

        xai_grok_sampler::clear_all_including_durable();
    }

    fn dual_auth_sampler(session: &str, console: &str) -> xai_grok_sampler::SamplerConfig {
        xai_grok_sampler::SamplerConfig {
            api_key: Some(session.into()),
            failover_api_keys: vec![console.into()],
            base_url: "https://cli-chat-proxy.grok.com/v1".into(),
            model: "grok-4".into(),
            session_identity_key: Some(session.into()),
            failover_base_url: Some("https://api.x.ai/v1".into()),
            session_base_url: Some("https://cli-chat-proxy.grok.com/v1".into()),
            ..Default::default()
        }
    }

    fn seed_pool_account(home: &std::path::Path, user_id: &str, email: &str, key: &str) {
        let pool = crate::auth::SuperGrokPool::open(home);
        pool.add_account(
            &crate::auth::GrokAuth {
                key: key.into(),
                user_id: user_id.into(),
                email: Some(email.into()),
                refresh_token: Some(format!("{key}-refresh")),
                ..Default::default()
            },
            &[],
        )
        .expect("add pool account");
    }

    /// Named contract: sidecar `use_console` switches live identity to the
    /// console key without writing stock `[auth] preferred_method = "api_key"`.
    #[test]
    #[serial_test::serial]
    fn use_console_switches_sampler_without_editing_preferred_method() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        let session = "use-console-session-jwt";
        let console = "use-console-console-key";
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, console).expect("store console key");
        apply_use_console().expect("persist use-console pin");
        assert!(
            !home.path().join("config.toml").exists(),
            "precondition: no stock preferred_method on disk"
        );

        let mut config = dual_auth_sampler(session, console);
        apply_limits_pins_to_sampler_config(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(console),
            "use-console sidecar must switch live identity to console without preferred_method=api_key"
        );
        assert!(
            config.base_url.contains("api.x.ai"),
            "use-console must switch host to console API: {}",
            config.base_url
        );
        assert!(
            config.bearer_resolver.is_none(),
            "console primary must not keep the SuperGrok bearer resolver"
        );
        assert!(
            !home.path().join("config.toml").exists()
                || !fs::read_to_string(home.path().join("config.toml"))
                    .unwrap_or_default()
                    .contains("preferred_method"),
            "use-console must not write [auth] preferred_method"
        );
        let pins = load_limits_pins();
        assert!(pins.use_console);
        assert!(!pins.stay_supergrok);
        assert!(
            !xai_grok_sampler::is_credential_exhausted(session),
            "use-console must not mark SuperGrok used up"
        );
    }

    /// Named contract: sidecar `stay_supergrok` restores SuperGrok as primary
    /// even when reconstruct currently has the console key first. A client
    /// 100% / remaining 0 / SuperGrok dollar credits $0 printout must not
    /// mark SuperGrok used up.
    #[test]
    #[serial_test::serial]
    fn stay_supergrok_keeps_sampler_primary_on_client_100_printout() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        xai_grok_sampler::clear_all_including_durable();
        apply_stay_supergrok().expect("persist stay SuperGrok pin");

        let session = "stay-pin-session-jwt";
        let console = "stay-pin-console-key";
        let marked =
            xai_grok_sampler::sync_allowance_exhaust_from_usage(100.0, Some(session), true);
        assert_eq!(
            marked,
            xai_grok_sampler::AllowanceExhaustAction::None,
            "client 100% printout must not mark SuperGrok used up"
        );
        assert!(
            !xai_grok_sampler::is_credential_exhausted(session),
            "fail-open: remaining 0 printout is not proof SuperGrok is used up"
        );

        let mut config = dual_auth_sampler(session, console);
        config.api_key = Some(console.into());
        config.failover_api_keys = vec![session.into()];
        config.base_url = "https://api.x.ai/v1".into();
        config.bearer_resolver = None;
        apply_limits_pins_to_sampler_config(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(session),
            "stay-supergrok must keep SuperGrok primary"
        );
        assert!(
            config.base_url.contains("cli-chat-proxy"),
            "stay-supergrok must stay on SuperGrok host: {}",
            config.base_url
        );
        assert_eq!(
            xai_grok_sampler::prefer_live_identity_after_credit_exhaust(&mut config),
            None,
            "stay-supergrok fail-open must not hop to console from a client 100% printout"
        );
        assert_eq!(config.api_key.as_deref(), Some(session));
        xai_grok_sampler::clear_all_including_durable();
    }

    /// Stock `[auth] preferred_method = "api_key"` still pins console even
    /// when the sidecar has stay SuperGrok.
    #[test]
    #[serial_test::serial]
    fn stock_preferred_method_api_key_wins_over_stay_sidecar() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"api_key\"\n",
        )
        .expect("write stock preferred_method");
        save_limits_pins(&LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: None,
            supergrok_identity: None,
        })
        .expect("write stay sidecar");

        let session = "api-key-pin-session";
        let console = "api-key-pin-console";
        let mut config = dual_auth_sampler(session, console);
        config.api_key = Some(console.into());
        config.failover_api_keys = vec![session.into()];
        config.base_url = "https://api.x.ai/v1".into();
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some(console),
            "stock preferred_method=api_key must keep console primary"
        );
        assert!(config.base_url.contains("api.x.ai"));
    }

    /// Named contract: `/limits use-console` / `grok-oss limits use-console`
    /// switches live identity to a stored console API key even when that key
    /// is not already in the sampler failover list. Does not write
    /// `[auth] preferred_method`. Does not mark SuperGrok used up.
    #[test]
    #[serial_test::serial]
    fn use_console_switches_to_stored_console_key_not_already_in_failover() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        let session = "use-console-stored-session-jwt";
        let console = "use-console-stored-console-key";
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, console).expect("store console key");

        apply_use_console().expect("use-console with a stored console key");
        assert!(
            !home.path().join("config.toml").exists(),
            "precondition: no stock preferred_method on disk"
        );

        let mut config = dual_auth_sampler(session, "not-the-stored-key");
        config.failover_api_keys.clear();
        assert!(
            config.failover_api_keys.is_empty(),
            "precondition: stored console key is not in live failover"
        );
        apply_limits_pins_to_sampler_config(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(console),
            "use-console must switch to the stored console key even when it was not in failover"
        );
        assert!(
            config.base_url.contains("api.x.ai"),
            "use-console must switch host to console API: {}",
            config.base_url
        );
        assert!(
            config.bearer_resolver.is_none(),
            "console primary must not keep the SuperGrok bearer resolver"
        );
        assert!(
            !home.path().join("config.toml").exists()
                || !fs::read_to_string(home.path().join("config.toml"))
                    .unwrap_or_default()
                    .contains("preferred_method"),
            "use-console must not write [auth] preferred_method"
        );
        let pins = load_limits_pins();
        assert!(pins.use_console);
        assert!(!pins.stay_supergrok);
        assert!(
            !xai_grok_sampler::is_credential_exhausted(session),
            "use-console must not mark SuperGrok used up"
        );
    }

    /// Named contract: use-console fails loud when no console API key is
    /// stored (credentials store / config). Does not write a pin that cannot
    /// switch live identity.
    #[test]
    #[serial_test::serial]
    fn use_console_fails_loud_when_no_console_key_is_stored() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        let err =
            apply_use_console().expect_err("use-console must fail when no console key is stored");
        let msg = err.to_string();
        assert!(
            msg.to_ascii_lowercase().contains("console")
                && (msg.to_ascii_lowercase().contains("stored")
                    || msg.to_ascii_lowercase().contains("store")),
            "fail-loud message must name the missing stored console key: {msg}"
        );
        assert!(
            !home.path().join(LIMITS_PINS_FILE).exists() || !load_limits_pins().use_console,
            "must not persist a use-console pin when no console key is stored"
        );
        assert!(
            !home.path().join("config.toml").exists(),
            "use-console must not write [auth] preferred_method"
        );
    }

    /// Pooled mode has no main SuperGrok account. use-personal and
    /// use-business print that and do not write `limits_pins.json`.
    #[test]
    #[serial_test::serial]
    fn use_personal_in_pooled_mode_changes_nothing() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        seed_pool_account(home.path(), "pool-user-a", "pool-a@example.com", "tok-a");
        let pins_path = home.path().join(LIMITS_PINS_FILE);
        assert!(!pins_path.exists(), "precondition: no pins sidecar");

        assert_eq!(
            apply_use_personal().expect("use-personal"),
            IdentityPinApply::PooledHasNoMainAccount
        );
        assert!(
            !pins_path.exists(),
            "use-personal in pooled mode must not create limits_pins.json"
        );
        assert_eq!(
            apply_use_business().expect("use-business"),
            IdentityPinApply::PooledHasNoMainAccount
        );
        assert!(
            !pins_path.exists(),
            "use-business in pooled mode must not create limits_pins.json"
        );

        let existing = LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: Some(SupergrokIdentityPin::Personal),
        };
        save_limits_pins(&existing).expect("seed pins");
        let before = fs::read(&pins_path).expect("read pins");
        assert_eq!(
            apply_use_personal().expect("use-personal with existing pins"),
            IdentityPinApply::PooledHasNoMainAccount
        );
        assert_eq!(
            fs::read(&pins_path).expect("read pins after use-personal"),
            before,
            "use-personal in pooled mode must not rewrite limits_pins.json"
        );
        assert_eq!(
            apply_use_business().expect("use-business with existing pins"),
            IdentityPinApply::PooledHasNoMainAccount
        );
        assert_eq!(
            fs::read(&pins_path).expect("read pins after use-business"),
            before,
            "use-business in pooled mode must not rewrite limits_pins.json"
        );
    }

    /// Grok OSS: pooled live failover. The shell hands the sampler every
    /// pool slot as a peer, wires the refresher and failover log, and never
    /// hands it the stored console key as a pooled fallback.
    #[test]
    #[serial_test::serial]
    fn pooled_apply_installs_pool_slots_for_live_failover_without_console_key() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        seed_pool_account(home.path(), "pool-a", "a@example.com", "tok-a");
        seed_pool_account(home.path(), "pool-b", "b@example.com", "tok-b");
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, "console-key").expect("store console");

        let mut config = dual_auth_sampler("session-jwt-not-pool", "console-key");
        config.console_api_key = Some("console-key".into());
        apply_limits_pins_to_sampler_config(&mut config);
        let pool: Vec<(&str, &str)> = config
            .auth_pool
            .iter()
            .map(|e| (e.user_id.as_str(), e.api_key.as_str()))
            .collect();
        assert_eq!(pool, vec![("pool-a", "tok-a"), ("pool-b", "tok-b")]);
        assert!(
            config.auth_pool.iter().all(|e| e.email.is_empty()),
            "no email on the sampler config"
        );
        assert_eq!(
            config.console_api_key, None,
            "no console key in pooled mode"
        );
        assert!(config.pool_token_refresher.is_some());
        assert!(config.pool_event_observer.is_some());
        assert!(config.pool_limited_wait_observer.is_some());
    }

    /// Grok OSS: pooled mode wires the shared-store health probe and the
    /// headroom order, so mid-turn failover agrees with other sessions and
    /// prefers slots with headroom.
    #[test]
    #[serial_test::serial]
    fn pooled_apply_installs_health_and_headroom_probes_from_the_shared_store() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        seed_pool_account(home.path(), "pool-a", "a@example.com", "tok-a");
        seed_pool_account(home.path(), "pool-b", "b@example.com", "tok-b");
        let mut config = dual_auth_sampler("session-jwt-not-pool", "console-key");
        apply_limits_pins_to_sampler_config(&mut config);

        let health = config.pool_health_probe.clone().expect("health probe");
        let headroom = config.pool_headroom_order.clone().expect("headroom order");
        assert!(
            !health("pool-a") && !health("pool-b"),
            "both healthy at first"
        );
        crate::auth::SuperGrokPool::open(home.path())
            .observe_limited_wait("pool-b", std::time::Duration::from_secs(3600))
            .expect("another session marks pool-b out");
        assert!(health("pool-b"), "the shared store says pool-b is out");
        assert!(!health("pool-a"));

        let mut doc = crate::auth::LimitsSnapshotDocument::empty(
            crate::auth::limits_snapshot_hub::now_unix_ms(),
        );
        doc.pool_accounts = [("pool-a", 90.0), ("pool-b", 10.0)]
            .into_iter()
            .map(
                |(user, pct)| crate::auth::limits_snapshot_hub::PoolSnapshotAccount {
                    user_id: user.to_owned(),
                    used_pct: Some(pct),
                    period: "weekly".into(),
                    next_reset: None,
                    poll_outcome: crate::auth::POLL_OUTCOME_OK.into(),
                    fetched_at: None,
                },
            )
            .collect();
        crate::auth::write_limits_snapshot_file(home.path(), &doc).expect("snapshot");
        assert_eq!(headroom(), vec!["pool-b".to_string(), "pool-a".to_string()]);
    }

    /// Grok OSS: pooled live failover prefers slots with headroom from the
    /// leader's snapshot: least used first, unknown next, used up last.
    #[test]
    fn order_pool_slots_by_headroom_prefers_slots_with_headroom() {
        let used: std::collections::HashMap<String, f64> = [
            ("slot-1".to_string(), 100.0),
            ("slot-2".to_string(), 80.0),
            ("slot-4".to_string(), 10.0),
        ]
        .into_iter()
        .collect();
        let ordered = order_pool_slots_by_headroom(
            vec!["slot-1", "slot-2", "slot-3", "slot-4"],
            |s| s,
            &used,
        );
        assert_eq!(ordered, vec!["slot-4", "slot-2", "slot-3", "slot-1"]);
        let none = order_pool_slots_by_headroom(
            vec!["slot-1", "slot-2"],
            |s| s,
            &std::collections::HashMap::new(),
        );
        assert_eq!(
            none,
            vec!["slot-1", "slot-2"],
            "no snapshot keeps file order"
        );
    }

    /// Grok OSS: each failover line in unified.jsonl has slot order and
    /// reason only.
    #[test]
    fn pool_failover_log_fields_have_order_and_reason_only() {
        let fields =
            pool_failover_log_fields(&xai_grok_sampler::pool_failover::PoolFailoverEvent {
                action: "failed_over",
                from_slot: 1,
                to_slot: Some(2),
                reason: "rate_limited",
                slots: 4,
            });
        assert_eq!(
            fields,
            serde_json::json!({
                "action": "failed_over",
                "from_slot": 1,
                "to_slot": 2,
                "reason": "rate_limited",
                "slots": 4,
            })
        );
    }

    /// Pooled apply: first not-limited pool account is live. Remaining pool
    /// accounts stay in order as failover. Console keys are last.
    #[test]
    #[serial_test::serial]
    fn pooled_apply_first_not_limited_is_live_rest_failover_console_last() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        seed_pool_account(home.path(), "pool-a", "a@example.com", "tok-a");
        seed_pool_account(home.path(), "pool-b", "b@example.com", "tok-b");
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, "console-key").expect("store console");

        let mut config = dual_auth_sampler("session-jwt-not-pool", "console-key");
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some("tok-a"),
            "first not-limited pool account must be the live key"
        );
        assert_eq!(
            config.session_identity_key.as_deref(),
            Some("session-jwt-not-pool"),
            "pooled mode has no primary; unused auth.json JWT stays session identity"
        );
        assert_eq!(
            config.failover_api_keys,
            vec!["tok-b".to_string()],
            "remaining pool accounts stay in order; the stored console key is not in pooled failover"
        );
    }

    /// A limited first pool account is skipped. The next not-limited account
    /// is live. Console stays last.
    #[test]
    #[serial_test::serial]
    fn pooled_apply_skips_limited_first_account_for_live_key() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        seed_pool_account(home.path(), "pool-a", "a@example.com", "tok-a");
        seed_pool_account(home.path(), "pool-b", "b@example.com", "tok-b");
        let pool = crate::auth::SuperGrokPool::open(home.path());
        pool.observe_limited_wait("pool-a", std::time::Duration::from_secs(3600))
            .expect("mark first pool account limited");
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, "console-key").expect("store console");

        let mut config = dual_auth_sampler("session-jwt-not-pool", "console-key");
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some("tok-b"),
            "first not-limited pool account must skip the limited first slot"
        );
        assert_eq!(
            config.session_identity_key.as_deref(),
            Some("session-jwt-not-pool"),
            "pooled mode has no primary; unused auth.json JWT stays session identity"
        );
        assert!(
            !config.failover_api_keys.iter().any(|k| k == "tok-a"),
            "limited pool account must not be failover"
        );
        assert!(
            !config.failover_api_keys.iter().any(|k| k == "console-key"),
            "the stored console key is not in pooled failover"
        );
    }

    /// Grok OSS: pooled mode keeps a pool slot on api_key even when every
    /// slot currently has a short reset_time, so a ranked auth.json login is
    /// not the live key. Nested reconstruct must not replace that slot.
    #[test]
    #[serial_test::serial]
    fn pooled_mode_keeps_a_pool_slot_when_ranked_login_is_not_in_the_pool() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        let _base = EnvGuard::unset("GROK_API_BASE");
        let _grok_key = EnvGuard::unset("GROK_API_KEY");
        let ranked = "ranked-auth-json-login";
        let pool_keys = ["tok-1", "tok-2", "tok-3", "tok-4"];
        for (i, key) in pool_keys.iter().enumerate() {
            let n = i + 1;
            seed_pool_account(
                home.path(),
                &format!("pool-{n}"),
                &format!("pool-{n}@example.com"),
                key,
            );
        }
        let pool = crate::auth::SuperGrokPool::open(home.path());
        for n in 1..=4 {
            pool.observe_limited_wait(
                &format!("pool-{n}"),
                xai_grok_sampler::pool_failover::SERVER_ERROR_COOLDOWN,
            )
            .expect("mark pool slot limited");
        }
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, "console-key").expect("store console");
        seed_ranked_login_auth_json(home.path(), ranked);

        let mut config = dual_auth_sampler(ranked, "console-key");
        config.api_key = Some(ranked.into());
        config.console_api_key = Some("console-key".into());
        apply_limits_pins_to_sampler_config(&mut config);
        assert!(
            pool_keys
                .iter()
                .any(|key| config.api_key.as_deref() == Some(*key)),
            "pooled mode must keep a pool slot live, got {:?}",
            config.api_key
        );
        assert_ne!(
            config.api_key.as_deref(),
            Some(ranked),
            "ranked auth.json login must not stay live because every slot has a short reset_time"
        );
        assert_eq!(
            config.console_api_key, None,
            "pooled mode must not hop to a stored console key"
        );
        assert_eq!(config.auth_pool.len(), 4);

        crate::agent::inference_override::apply_reconstruct_turn_credentials(
            &mut config,
            Some(home.path()),
        );
        assert!(
            pool_keys
                .iter()
                .any(|key| config.api_key.as_deref() == Some(*key)),
            "nested reconstruct must not replace a pool slot with the ranked login, got {:?}",
            config.api_key
        );
        assert_ne!(config.api_key.as_deref(), Some(ranked));
        assert_eq!(config.console_api_key, None);
    }

    fn seed_ranked_login_auth_json(home: &std::path::Path, token: &str) {
        use crate::auth::{AuthMode, GrokAuth, upsert_supergrok_session};
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(7 * 24);
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            "https://auth.x.ai::ranked-login-not-in-pool",
            GrokAuth {
                key: token.into(),
                auth_mode: AuthMode::Oidc,
                user_id: "u-ranked-login".into(),
                principal_type: Some("User".into()),
                principal_id: Some("u-ranked-login".into()),
                expires_at: Some(live),
                ..GrokAuth::default()
            },
        );
        fs::write(
            home.join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
    }

    /// Named contract: inject_stored_console_keys_into_failover skips keys
    /// already memoized exhausted. A live stored key is still injected.
    #[test]
    #[serial_test::serial]
    fn inject_stored_console_keys_skips_memoized_dead_keys() {
        use grok_rate_limit::fingerprint_secret;

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        xai_grok_sampler::clear_all_including_durable();

        let session = "inject-skip-session-jwt";
        let dead = "inject-skip-dead-console-key";
        let live = "inject-skip-live-console-key";
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, dead).expect("store dead console key");
        assert!(
            crate::auth::add_console_api_key(&store, live).expect("store live console key"),
            "live console key must be newly stored"
        );

        xai_grok_sampler::mark_exhausted(&fingerprint_secret(dead));
        assert!(
            xai_grok_sampler::is_credential_exhausted(dead),
            "precondition: dead console key is memoized exhausted"
        );
        assert!(
            !xai_grok_sampler::is_credential_exhausted(live),
            "precondition: live console key is not exhausted"
        );

        let mut config = dual_auth_sampler(session, "not-a-stored-key");
        config.failover_api_keys.clear();
        assert!(
            config.failover_api_keys.is_empty(),
            "precondition: no console candidate in failover"
        );
        inject_stored_console_keys_into_failover(&mut config);

        assert!(
            !config.failover_api_keys.iter().any(|k| k == dead),
            "inject must skip a memoized-exhausted stored console key"
        );
        assert!(
            config.failover_api_keys.iter().any(|k| k == live),
            "inject must still add a live stored console key"
        );

        xai_grok_sampler::clear_all_including_durable();
    }

    #[test]
    #[serial_test::serial]
    fn inject_pool_then_console_into_failover_orders_pool_keys_then_console() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _force = EnvGuard::set(crate::auth::credentials_store::FORCE_FILE_ENV, "1");
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        seed_pool_account(home.path(), "pool-a", "a@example.com", "tok-a");
        seed_pool_account(home.path(), "pool-b", "b@example.com", "tok-b");
        let store = crate::auth::credentials_store::CredentialsStore::at_grok_home(home.path());
        crate::auth::store_console_api_key(&store, "console-key").expect("store console");

        let mut config = dual_auth_sampler("session-jwt-not-pool", "console-key");
        config.failover_api_keys.clear();
        inject_pool_then_console_into_failover(&mut config);
        let keys = &config.failover_api_keys;
        let pool_a = keys
            .iter()
            .position(|k| k == "tok-a")
            .expect("pool key a is on the failover list");
        let pool_b = keys
            .iter()
            .position(|k| k == "tok-b")
            .expect("pool key b is on the failover list");
        let console = keys
            .iter()
            .position(|k| k == "console-key")
            .expect("stored console key is on the failover list");
        assert!(
            pool_a < console && pool_b < console,
            "pool keys come before stored console keys"
        );
    }

    fn seed_personal_and_team_auth(home: &std::path::Path) {
        use crate::auth::{AuthMode, GrokAuth, upsert_supergrok_session};
        let mut map = std::collections::BTreeMap::new();
        let base = "https://auth.x.ai::client-identity-pin";
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-personal".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "u-personal".into(),
                ..Default::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "tok-business".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "u-biz".into(),
                principal_type: Some("Team".into()),
                principal_id: Some("team-1".into()),
                team_id: Some("team-1".into()),
                ..Default::default()
            },
        );
        fs::write(
            home.join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
    }

    fn dual_identity_candidates() -> Vec<crate::auth::SupergrokSessionCandidate> {
        use crate::auth::{
            SupergrokAccountRole, SupergrokIdentityHeadroom, SupergrokSessionCandidate,
        };
        vec![
            SupergrokSessionCandidate {
                headroom: SupergrokIdentityHeadroom {
                    identity_id: "personal-1".into(),
                    role: SupergrokAccountRole::Personal,
                    included_remaining: 80,
                    reset_at: Some(jiff::Timestamp::from_second(2_000).expect("ts")),
                },
                access_token: "tok-personal".into(),
                prepaid_balance_cents: Some(0),
                hard_expired: false,
            },
            SupergrokSessionCandidate {
                headroom: SupergrokIdentityHeadroom {
                    identity_id: "business-1".into(),
                    role: SupergrokAccountRole::Business,
                    included_remaining: 0,
                    reset_at: None,
                },
                access_token: "tok-business".into(),
                prepaid_balance_cents: Some(12_345),
                hard_expired: false,
            },
        ]
    }

    /// Named contract: personal included SuperGrok period limits that still
    /// have remaining (reset clock known) stay the paying identity. Leftover
    /// Business SuperGrok dollar credits must not win.
    #[test]
    #[serial_test::serial]
    // Grok OSS: personal included SuperGrok period limits that still have remaining stay the paying identity; leftover Business SuperGrok dollar credits must not win. Operators switch SuperGrok identity with use-personal / use-business on limits_pins.json. SuperGrok is paid.
    fn personal_included_period_limits_reset_uses_personal_supergrok_not_leftover_business_credits()
    {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_personal_and_team_auth(home.path());
        assert_eq!(
            apply_use_personal().expect("use-personal"),
            IdentityPinApply::Applied
        );
        let pins = load_limits_pins();
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );
        assert!(
            !home.path().join("config.toml").exists(),
            "use-personal must not write [auth] preferred_method"
        );

        let order = crate::auth::order_credentials_for_preferred_auto(
            &dual_identity_candidates(),
            &["console-leftover".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-personal"),
            "personal included SuperGrok period limits must beat leftover Business dollar credits"
        );
        assert_ne!(order.primary.as_deref(), Some("tok-business"));

        let mut config = dual_auth_sampler("tok-business", "console-leftover");
        config.failover_api_keys = vec!["tok-personal".into(), "console-leftover".into()];
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some("tok-personal"),
            "reconstruct must sample personal SuperGrok, not leftover Business credits"
        );
    }

    /// Named contract: Business SuperGrok with no included period-limits
    /// payload is still switchable via use-business when a Team login exists.
    #[test]
    #[serial_test::serial]
    // Grok OSS: Business SuperGrok with no included period-limits payload is still switchable via use-business when a Team login exists. Operators switch SuperGrok identity with use-personal / use-business on limits_pins.json. SuperGrok is paid.
    fn business_with_no_period_limits_payload_still_switchable_via_use_business() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_personal_and_team_auth(home.path());
        assert_eq!(
            apply_use_business().expect("use-business with Team login"),
            IdentityPinApply::Applied
        );
        let pins = load_limits_pins();
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Business)
        );

        let mut sessions = dual_identity_candidates();
        sessions[1].headroom.included_remaining = 0;
        sessions[1].prepaid_balance_cents = None;
        let order = crate::auth::order_credentials_for_preferred_auto(
            &sessions,
            &["console-must-wait".into()],
        );
        assert_eq!(
            order.primary.as_deref(),
            Some("tok-business"),
            "use-business must select Business SuperGrok even with no period-limits payload"
        );

        let mut config = dual_auth_sampler("tok-personal", "console-must-wait");
        config.failover_api_keys = vec!["tok-business".into(), "console-must-wait".into()];
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(config.api_key.as_deref(), Some("tok-business"));
        assert!(
            !home.path().join("config.toml").exists(),
            "use-business must not write [auth] preferred_method"
        );
    }

    /// Named contract: use-business selects the Team login whose stored
    /// email is hunter@surmount.systems and keeps the other login.
    /// The base slot may still be the personal session. The email is the
    /// label. A user id is not that email.
    #[test]
    #[serial_test::serial]
    fn use_business_selects_hunter_surmount_email_and_keeps_the_other_login() {
        use crate::auth::{AuthMode, GrokAuth, upsert_supergrok_session};

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let base = "https://auth.x.ai::client-email-label";
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "fixture-business-token".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-business".into(),
                email: Some("hunter@surmount.systems".into()),
                principal_type: Some("Team".into()),
                principal_id: Some("team-surmount".into()),
                team_id: Some("team-surmount".into()),
                ..Default::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: "fixture-personal-token".into(),
                auth_mode: AuthMode::Oidc,
                user_id: "user-personal".into(),
                email: Some("other@example.com".into()),
                principal_type: Some("User".into()),
                ..Default::default()
            },
        );
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        assert_eq!(
            apply_use_business().expect("use-business"),
            IdentityPinApply::Applied
        );
        assert_eq!(
            oauth_email_for_next_request(&map, Some(SupergrokIdentityPin::Business)).as_deref(),
            Some("hunter@surmount.systems")
        );
        let line = next_request_oauth_account_line("hunter@surmount.systems");
        assert_eq!(line, "Next request OAuth account: hunter@surmount.systems");
        assert!(!line.contains("other@example.com"));
        assert_ne!(
            oauth_email_for_next_request(&map, Some(SupergrokIdentityPin::Personal)).as_deref(),
            Some("hunter@surmount.systems")
        );

        let mut config = dual_auth_sampler("fixture-personal-token", "console-left-alone");
        config.failover_api_keys =
            vec!["fixture-business-token".into(), "console-left-alone".into()];
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some("fixture-business-token"),
            "the next request uses the Team session for hunter@surmount.systems"
        );

        let stored =
            crate::auth::read_auth_json(&home.path().join("auth.json")).expect("read auth");
        let personal_scope = format!("{base}::personal");
        let team_scope = format!("{base}::team::team-surmount");
        assert_eq!(
            stored
                .get(&personal_scope)
                .and_then(|auth| auth.email.as_deref()),
            Some("other@example.com"),
            "the other login stays"
        );
        assert_eq!(
            stored.get(&personal_scope).map(|auth| auth.key.as_str()),
            Some("fixture-personal-token")
        );
        assert_eq!(
            stored
                .get(&team_scope)
                .and_then(|auth| auth.email.as_deref()),
            Some("hunter@surmount.systems")
        );
        assert_eq!(
            stored.get(&team_scope).map(|auth| auth.key.as_str()),
            Some("fixture-business-token")
        );
    }

    /// Named contract: use-personal switches back from a Business pin.
    #[test]
    #[serial_test::serial]
    // Grok OSS: use-personal switches back from a Business pin on limits_pins.json. SuperGrok is paid.
    fn use_personal_switches_back_from_business_pin() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_personal_and_team_auth(home.path());
        apply_use_business().expect("start on Business pin");
        assert_eq!(
            load_limits_pins().supergrok_identity,
            Some(SupergrokIdentityPin::Business)
        );
        assert_eq!(
            apply_use_personal().expect("switch back"),
            IdentityPinApply::Applied
        );
        assert_eq!(
            load_limits_pins().supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );

        let order = crate::auth::order_credentials_for_preferred_auto(
            &dual_identity_candidates(),
            &["console-k".into()],
        );
        assert_eq!(order.primary.as_deref(), Some("tok-personal"));

        let mut config = dual_auth_sampler("tok-business", "console-k");
        config.failover_api_keys = vec!["tok-personal".into(), "console-k".into()];
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(config.api_key.as_deref(), Some("tok-personal"));
    }

    #[test]
    #[serial_test::serial]
    // Grok OSS: use-business fails loud when auth.json has no Team login and must not persist a Business pin. Operators switch SuperGrok identity with use-personal / use-business on limits_pins.json. SuperGrok is paid.
    fn use_business_fails_loud_when_no_team_login_in_auth_json() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let err = apply_use_business()
            .expect_err("use-business must fail when auth.json has no Team login");
        let msg = err.to_string();
        assert!(
            msg.contains("Team login") && msg.contains("auth.json"),
            "fail-loud message must name the missing Team login: {msg}"
        );
        assert!(
            load_limits_pins().supergrok_identity.is_none(),
            "must not persist a Business pin when no Team login is stored"
        );
    }

    /// Named contract: an Included pin, or no pin so the card says Using
    /// limits, puts the SuperGrok session key on the sampler even when stock
    /// `[auth] preferred_method = "api_key"` would keep the console key.
    #[test]
    #[serial_test::serial]
    fn included_limits_beat_preferred_method_api_key() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"api_key\"\n",
        )
        .expect("write stock preferred_method");

        let session = "included-period-session-token";
        let console = "console-inference-key";
        save_limits_pins(&LimitsPins {
            stay_supergrok: false,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: None,
        })
        .expect("Included pin");

        let mut config = dual_auth_sampler(session, console);
        config.api_key = Some(console.into());
        config.failover_api_keys = vec![session.into()];
        config.base_url = "https://api.x.ai/v1".into();
        config.bearer_resolver = None;
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some(session),
            "Included limits must beat preferred_method=api_key"
        );
        assert_ne!(config.api_key.as_deref(), Some(console));
        assert!(
            config.base_url.contains("cli-chat-proxy"),
            "Included limits stay on the SuperGrok session host: {}",
            config.base_url
        );

        fs::remove_file(home.path().join(LIMITS_PINS_FILE)).expect("clear pin");
        assert_eq!(load_limits_pins().meter_source, None);
        let mut again = dual_auth_sampler(session, console);
        again.api_key = Some(console.into());
        again.failover_api_keys = vec![session.into()];
        again.base_url = "https://api.x.ai/v1".into();
        again.bearer_resolver = None;
        apply_limits_pins_to_sampler_config(&mut again);
        assert_eq!(
            again.api_key.as_deref(),
            Some(session),
            "no meter pin (Using limits) must beat preferred_method=api_key"
        );
        assert_ne!(again.api_key.as_deref(), Some(console));
        assert!(
            again.base_url.contains("cli-chat-proxy"),
            "Using limits stays on the SuperGrok session host: {}",
            again.base_url
        );
    }

    /// The included-limits choice writes the named account even when stock
    /// `preferred_method = "api_key"` is in config.toml. That file stays.
    /// `use_console` stays false.
    #[test]
    fn included_limits_choice_keeps_preferred_method_and_skips_the_console_key() {
        let home = TempDir::new().expect("temp grok home");
        let config_path = home.path().join("config.toml");
        let config_text = "[auth]\npreferred_method = \"api_key\"\n";
        fs::write(&config_path, config_text).expect("write stock preferred_method");
        save_limits_pins_under(
            home.path(),
            &LimitsPins {
                stay_supergrok: true,
                use_console: false,
                meter_source: Some(MeterSource::DollarCredits),
                supergrok_identity: Some(SupergrokIdentityPin::Business),
            },
        )
        .expect("prior pin");
        apply_included_limits_choice_under(home.path(), SupergrokIdentityPin::Personal)
            .expect("personal included pin");
        let personal = load_limits_pins_under(home.path());
        assert_eq!(personal.meter_source, Some(MeterSource::Included));
        assert_eq!(
            personal.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );
        assert!(personal.stay_supergrok);
        assert!(!personal.use_console);
        apply_included_limits_choice_under(home.path(), SupergrokIdentityPin::Business)
            .expect("business included pin");
        let business = load_limits_pins_under(home.path());
        assert_eq!(business.meter_source, Some(MeterSource::Included));
        assert_eq!(
            business.supergrok_identity,
            Some(SupergrokIdentityPin::Business)
        );
        assert!(business.stay_supergrok);
        assert!(!business.use_console);
        let config_after = fs::read_to_string(&config_path).expect("config stays");
        assert_eq!(config_after, config_text);
    }

    /// Owed outcome: both sessions are present. After the Included choice,
    /// the next request authorization is the personal session. The test
    /// fails while the selector still keeps the Team JWT. A hard-expired
    /// printout is not success. SuperGrok is paid.
    #[test]
    #[serial_test::serial]
    fn using_limits_sends_the_personal_supergrok_session_not_the_team_jwt() {
        use crate::auth::{AuthMode, GrokAuth, SupergrokAccountRole, upsert_supergrok_session};

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(7 * 24);
        let base = "https://auth.x.ai::included-choice-personal";
        let personal = "tok-personal-live";
        let team = "tok-team-jwt";
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: personal.into(),
                auth_mode: AuthMode::Oidc,
                user_id: "u-personal-live".into(),
                principal_type: Some("User".into()),
                principal_id: Some("u-personal-live".into()),
                team_id: None,
                expires_at: Some(live),
                ..GrokAuth::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: team.into(),
                auth_mode: AuthMode::Oidc,
                user_id: "u-team-live".into(),
                principal_type: Some("Team".into()),
                principal_id: Some("team-included-choice".into()),
                team_id: Some("team-included-choice".into()),
                expires_at: Some(live),
                ..GrokAuth::default()
            },
        );
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        let candidates = crate::auth::load_supergrok_session_candidates(home.path());
        let personal_session = candidates
            .iter()
            .find(|candidate| candidate.access_token == personal)
            .expect("personal SuperGrok session is stored");
        let team_session = candidates
            .iter()
            .find(|candidate| candidate.access_token == team)
            .expect("Team JWT is stored");
        assert!(
            !personal_session.hard_expired && !team_session.hard_expired,
            "both sessions are live; a hard-expired printout is not this fixture"
        );
        assert_eq!(
            personal_session.headroom.role,
            SupergrokAccountRole::Personal
        );
        assert_eq!(team_session.headroom.role, SupergrokAccountRole::Business);
        assert_ne!(
            personal_session.headroom.identity_id, team_session.headroom.identity_id,
            "the personal session and the Team JWT are different logins"
        );

        save_limits_pins(&LimitsPins {
            stay_supergrok: false,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: None,
        })
        .expect("Included choice");

        let mut config = dual_auth_sampler(team, "console-not-this-request");
        config.api_key = Some(team.into());
        config.session_identity_key = Some(team.into());
        config.failover_api_keys = vec![personal.into()];
        config.bearer_resolver = None;
        assert_eq!(config.api_key.as_deref(), Some(team));
        apply_limits_pins_to_sampler_config(&mut config);

        let pins = load_limits_pins();
        assert!(!pins.use_console);
        assert_eq!(pins.meter_source, Some(MeterSource::Included));
        assert_eq!(
            config.api_key.as_deref(),
            Some(personal),
            "after the Included choice, the next request authorization is the personal SuperGrok session"
        );
        assert_ne!(
            config.api_key.as_deref(),
            Some(team),
            "the Included choice does not keep the Team JWT"
        );
        assert!(
            config.bearer_resolver.is_none()
                || config
                    .bearer_resolver
                    .as_ref()
                    .and_then(|resolver| resolver.current_bearer())
                    .as_deref()
                    == Some(personal),
            "a Team JWT bearer is not the personal session authorization"
        );
    }

    /// After a successful personal refresh, the installed request token is the
    /// fresh personal access token. `use_console` stays false. The business
    /// token is not the bearer.
    #[test]
    #[serial_test::serial]
    fn use_personal_limits_installs_a_fresh_personal_token_and_does_not_keep_the_business_bearer() {
        use crate::auth::{AuthMode, GrokAuth, upsert_supergrok_session};

        const EXPIRED_PERSONAL: &str = "expired-personal-access-token";
        const FRESH_PERSONAL: &str = "fresh-personal-access-token";
        const BUSINESS: &str = "business-session-bearer";
        const PERSONAL_USER: &str = "personal-fresh-install-user";

        let (issuer_tx, issuer_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("oidc runtime");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("oidc listener");
                let port = listener.local_addr().expect("oidc port").port();
                let issuer = format!("http://127.0.0.1:{port}");
                issuer_tx.send(issuer.clone()).expect("issuer");
                let issuer_disc = issuer.clone();
                let app = axum::Router::new()
                    .route(
                        "/.well-known/openid-configuration",
                        axum::routing::get(move || {
                            let iss = issuer_disc.clone();
                            async move {
                                axum::Json(serde_json::json!({
                                    "authorization_endpoint": format!("{iss}/authorize"),
                                    "token_endpoint": format!("{iss}/token"),
                                    "jwks_uri": format!("{iss}/jwks"),
                                    "id_token_signing_alg_values_supported": ["RS256"],
                                }))
                            }
                        }),
                    )
                    .route(
                        "/token",
                        axum::routing::post(|| async {
                            axum::Json(serde_json::json!({
                                "access_token": FRESH_PERSONAL,
                                "refresh_token": "rotated-personal-refresh-token",
                                "expires_in": 3600,
                                "token_type": "Bearer",
                            }))
                        }),
                    );
                axum::serve(listener, app).await.ok();
            });
        });
        let issuer = issuer_rx.recv().expect("mock issuer");

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(7 * 24);
        let expired = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(1);
        let base = "https://auth.x.ai::fresh-personal-install";
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: EXPIRED_PERSONAL.into(),
                auth_mode: AuthMode::Oidc,
                user_id: PERSONAL_USER.into(),
                principal_type: Some("User".into()),
                principal_id: Some(PERSONAL_USER.into()),
                refresh_token: Some("personal-refresh-token".into()),
                oidc_issuer: Some(issuer),
                oidc_client_id: Some("personal-limits-client".into()),
                expires_at: Some(expired),
                ..GrokAuth::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: BUSINESS.into(),
                auth_mode: AuthMode::Oidc,
                user_id: "u-business-fresh-install".into(),
                principal_type: Some("Team".into()),
                principal_id: Some("team-fresh-install".into()),
                team_id: Some("team-fresh-install".into()),
                expires_at: Some(live),
                ..GrokAuth::default()
            },
        );
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
        save_limits_pins(&LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: Some(SupergrokIdentityPin::Personal),
        })
        .expect("personal included pin");

        let mut config = dual_auth_sampler(BUSINESS, "console-not-this-request");
        config.api_key = Some(BUSINESS.into());
        config.session_identity_key = Some(BUSINESS.into());
        config.bearer_resolver = None;
        install_live_personal_session_for_included_limits(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(FRESH_PERSONAL),
            "the installed request token is the fresh personal access token"
        );
        assert_ne!(
            config.api_key.as_deref(),
            Some(BUSINESS),
            "the business token is not the bearer"
        );
        assert_ne!(
            config.session_identity_key.as_deref(),
            Some(BUSINESS),
            "the business token is not the session bearer"
        );
        assert_ne!(
            config.api_key.as_deref(),
            Some(EXPIRED_PERSONAL),
            "the expired personal access token is not installed"
        );
        let pins = load_limits_pins();
        assert!(!pins.use_console);
        assert_eq!(pins.meter_source, Some(MeterSource::Included));
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );
    }

    /// Named contract: Use credits, then Use limits, with
    /// `preferred_method = api_key` puts the SuperGrok session key back.
    #[test]
    #[serial_test::serial]
    fn use_limits_after_console_credits_returns_to_the_supergrok_session_despite_api_key() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"api_key\"\n",
        )
        .expect("write stock preferred_method");

        let session = "included-period-session-token";
        let console = "console-inference-key";
        let mut doc = crate::auth::LimitsSnapshotDocument::empty(1);
        doc.management = Some(crate::auth::LimitsSnapshotManagement {
            prepaid_cents: Some(90035),
            ..Default::default()
        });
        crate::auth::write_limits_snapshot_file(home.path(), &doc).expect("prepaid snapshot");

        save_limits_pins(&LimitsPins {
            stay_supergrok: false,
            use_console: false,
            meter_source: Some(MeterSource::Console),
            supergrok_identity: None,
        })
        .expect("Use credits pin");

        let mut config = dual_auth_sampler(session, console);
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some(console),
            "Use credits must spend the console inference key despite preferred_method=api_key"
        );
        assert!(config.base_url.contains("api.x.ai"), "{}", config.base_url);

        save_limits_pins(&LimitsPins {
            stay_supergrok: false,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: None,
        })
        .expect("Use limits pin");
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some(session),
            "Use limits must return the SuperGrok session key despite preferred_method=api_key"
        );
        assert_ne!(config.api_key.as_deref(), Some(console));
        assert!(
            config.base_url.contains("cli-chat-proxy"),
            "{}",
            config.base_url
        );
        assert!(!load_limits_pins().use_console);
        assert_eq!(load_limits_pins().meter_source, Some(MeterSource::Included));
    }

    fn write_live_session(
        map: &mut std::collections::BTreeMap<String, crate::auth::GrokAuth>,
        base: &str,
        key: &str,
        user_id: &str,
        team: bool,
        expires_at: jiff::Timestamp,
    ) {
        use crate::auth::{AuthMode, GrokAuth, upsert_supergrok_session};
        upsert_supergrok_session(
            map,
            base,
            GrokAuth {
                key: key.into(),
                auth_mode: AuthMode::Oidc,
                user_id: user_id.into(),
                principal_type: team.then(|| "Team".to_string()),
                principal_id: team.then(|| "team-fixture".to_string()),
                team_id: team.then(|| "team-fixture".to_string()),
                expires_at: Some(expires_at),
                ..Default::default()
            },
        );
    }

    /// When limits mode is on, the next model request draws included SuperGrok
    /// period limits, and an unread meter does not paint `limits 0%`.
    /// A live Team JWT with no live personal SuperGrok session does not draw
    /// included SuperGrok period limits until the operator chooses that meter.
    /// An Included pin is that choice, even beside a Team JWT. A live personal
    /// session still draws that meter with no pin.
    #[test]
    #[serial_test::serial]
    fn limits_mode_draws_included_period_limits_unless_the_bearer_is_a_team_jwt() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        fs::write(
            home.path().join("config.toml"),
            "[auth]\npreferred_method = \"oidc\"\nauto_use_included_limits = true\n",
        )
        .expect("preferred oidc");
        save_limits_pins(&LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: None,
            supergrok_identity: None,
        })
        .expect("stay pin");
        assert!(
            next_request_draws_included_period_limits(),
            "a home with no session still draws included SuperGrok period limits in limits mode"
        );

        let base = "https://auth.x.ai::limits-meter-fixture";
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
        let mut map = std::collections::BTreeMap::new();
        write_live_session(&mut map, base, "tok-team-only", "u-team", true, live);
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth json"),
        )
        .expect("write team session");
        assert!(
            !next_request_draws_included_period_limits(),
            "limits mode with only a live Team JWT does not draw included SuperGrok period limits"
        );
        assert!(
            next_request_draws_included_period_limits_for(&LimitsPins {
                meter_source: Some(MeterSource::Included),
                ..LimitsPins::default()
            }),
            "an Included pin makes the next request draw included SuperGrok period limits even beside a Team JWT"
        );

        write_live_session(
            &mut map,
            base,
            "tok-personal-included",
            "u-personal",
            false,
            live,
        );
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth json"),
        )
        .expect("write personal session");
        save_limits_pins(&LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: None,
            supergrok_identity: None,
        })
        .expect("stay pin still limits mode");
        assert!(
            next_request_draws_included_period_limits(),
            "when limits mode is on and a live personal SuperGrok session exists, the next model request draws included SuperGrok period limits"
        );
    }

    const CELL_PERSONAL_TOKEN: &str = "tok-personal-cell";
    const CELL_TEAM_TOKEN: &str = "tok-team-cell";
    const CELL_PERSONAL_ID: &str = "u-personal-cell";
    const CELL_BUSINESS_ID: &str = "team-cell";
    const CELL_PERSONAL_PCT: f64 = 28.0;
    const CELL_BUSINESS_PCT: f64 = 41.0;
    const CELL_PERSONAL_CENTS: i64 = 8_765;
    const CELL_BUSINESS_CENTS: i64 = 2_199;
    const CELL_CONSOLE_CENTS: i64 = 15_420;
    const CELL_POSTPAID_CENTS: i64 = 4_703;

    fn seed_four_meter_cells(home: &std::path::Path) {
        use crate::auth::{AuthMode, GrokAuth, upsert_supergrok_session};

        crate::auth::clear_included_billing_cache();
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(7 * 24);
        let base = "https://auth.x.ai::four-meter-cells";
        let mut map = std::collections::BTreeMap::new();
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: CELL_PERSONAL_TOKEN.into(),
                auth_mode: AuthMode::Oidc,
                user_id: CELL_PERSONAL_ID.into(),
                principal_type: Some("User".into()),
                principal_id: Some(CELL_PERSONAL_ID.into()),
                team_id: None,
                expires_at: Some(live),
                ..GrokAuth::default()
            },
        );
        upsert_supergrok_session(
            &mut map,
            base,
            GrokAuth {
                key: CELL_TEAM_TOKEN.into(),
                auth_mode: AuthMode::Oidc,
                user_id: "u-team-cell".into(),
                principal_type: Some("Team".into()),
                principal_id: Some(CELL_BUSINESS_ID.into()),
                team_id: Some(CELL_BUSINESS_ID.into()),
                expires_at: Some(live),
                ..GrokAuth::default()
            },
        );
        fs::write(
            home.join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        let mut doc = crate::auth::LimitsSnapshotDocument::empty(1_700_000_000_000);
        doc.identities.push(cell_identity(
            CELL_PERSONAL_ID,
            CELL_PERSONAL_PCT,
            CELL_PERSONAL_CENTS,
        ));
        doc.identities.push(cell_identity(
            CELL_BUSINESS_ID,
            CELL_BUSINESS_PCT,
            CELL_BUSINESS_CENTS,
        ));
        doc.management = Some(crate::auth::LimitsSnapshotManagement {
            team_id: Some("mgmt-cell-decoy".into()),
            prepaid_cents: Some(CELL_CONSOLE_CENTS),
            billing_credits_cents: Some(CELL_POSTPAID_CENTS),
            ..Default::default()
        });
        crate::auth::write_limits_snapshot_file(home, &doc).expect("write four meter rows");
    }

    fn cell_identity(
        identity_id: &str,
        usage_pct: f64,
        dollar_credits_cents: i64,
    ) -> crate::auth::LimitsSnapshotIdentity {
        crate::auth::LimitsSnapshotIdentity {
            identity_id: identity_id.to_owned(),
            usage_pct: Some(usage_pct),
            period_end: None,
            period_type: None,
            dollar_credits_cents: Some(dollar_credits_cents),
            grok_build_usage_pct: None,
            is_unified_billing_user: None,
            poll_outcome: crate::auth::POLL_OUTCOME_OK.to_owned(),
        }
    }

    fn assert_four_snapshot_values_still_stored(home: &std::path::Path) {
        let doc = crate::auth::read_limits_snapshot_file(home).expect("snapshot still stored");
        let personal = doc
            .identities
            .iter()
            .find(|row| row.identity_id == CELL_PERSONAL_ID)
            .expect("personal row stays stored");
        let business = doc
            .identities
            .iter()
            .find(|row| row.identity_id == CELL_BUSINESS_ID)
            .expect("business row stays stored");
        assert_eq!(personal.usage_pct, Some(CELL_PERSONAL_PCT));
        assert_eq!(personal.dollar_credits_cents, Some(CELL_PERSONAL_CENTS));
        assert_eq!(business.usage_pct, Some(CELL_BUSINESS_PCT));
        assert_eq!(business.dollar_credits_cents, Some(CELL_BUSINESS_CENTS));
        let management = doc.management.expect("management meters stay stored");
        assert_eq!(management.prepaid_cents, Some(CELL_CONSOLE_CENTS));
        assert_eq!(management.billing_credits_cents, Some(CELL_POSTPAID_CENTS));
    }

    fn sampler_starting_on(token: &str) -> xai_grok_sampler::SamplerConfig {
        let mut config = dual_auth_sampler(token, "console-not-this-cell");
        config.api_key = Some(token.into());
        config.session_identity_key = Some(token.into());
        config.failover_api_keys = vec![CELL_PERSONAL_TOKEN.into(), CELL_TEAM_TOKEN.into()];
        config.bearer_resolver = None;
        config
    }

    /// Personal limits send the personal session. The other three stored
    /// values stay on the snapshot. SuperGrok is paid.
    #[test]
    #[serial_test::serial]
    fn personal_limits_sends_the_personal_session() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_four_meter_cells(home.path());
        select_supergrok_meter_cell(SupergrokMeterCell::PersonalLimits).expect("personal limits");
        let pins = load_limits_pins();
        assert_eq!(pins.meter_source, Some(MeterSource::Included));
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );
        assert!(!pins.use_console);
        assert!(pins.stay_supergrok);
        let mut config = sampler_starting_on(CELL_TEAM_TOKEN);
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(config.api_key.as_deref(), Some(CELL_PERSONAL_TOKEN));
        assert_ne!(config.api_key.as_deref(), Some(CELL_TEAM_TOKEN));
        assert!(!load_limits_pins().use_console);
        let row = pinned_supergrok_row().expect("personal pin selects a row");
        assert_eq!(row.usage_pct, Some(CELL_PERSONAL_PCT));
        assert_four_snapshot_values_still_stored(home.path());
    }

    /// Personal credits stay on the personal session and leave `use_console`
    /// false. The chip reading is that row's dollar cents, not team postpaid
    /// and not console prepaid.
    #[test]
    #[serial_test::serial]
    fn personal_credits_keep_the_personal_session_and_leave_use_console_false() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_four_meter_cells(home.path());
        select_supergrok_meter_cell(SupergrokMeterCell::PersonalCredits).expect("personal credits");
        let pins = load_limits_pins();
        assert_eq!(pins.meter_source, Some(MeterSource::DollarCredits));
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );
        assert!(!pins.use_console);
        let mut config = sampler_starting_on(CELL_TEAM_TOKEN);
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(config.api_key.as_deref(), Some(CELL_PERSONAL_TOKEN));
        assert!(!load_limits_pins().use_console);
        let row = pinned_supergrok_row().expect("personal pin selects a row");
        assert_eq!(row.dollar_credits_cents, Some(CELL_PERSONAL_CENTS));
        assert_ne!(row.dollar_credits_cents, Some(CELL_BUSINESS_CENTS));
        assert_ne!(row.dollar_credits_cents, Some(CELL_CONSOLE_CENTS));
        assert_ne!(row.dollar_credits_cents, Some(CELL_POSTPAID_CENTS));
        assert_four_snapshot_values_still_stored(home.path());
    }

    /// Business limits send the Team session even when a live personal
    /// session exists. The reading is that business row's percent, not
    /// team postpaid.
    #[test]
    #[serial_test::serial]
    fn business_limits_sends_the_team_session_when_a_live_personal_session_exists() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_four_meter_cells(home.path());
        let candidates = crate::auth::load_supergrok_session_candidates(home.path());
        assert!(
            candidates.iter().any(|candidate| {
                candidate.access_token == CELL_PERSONAL_TOKEN && !candidate.hard_expired
            }),
            "a live personal session is stored beside the Team session"
        );
        select_supergrok_meter_cell(SupergrokMeterCell::BusinessLimits).expect("business limits");
        let pins = load_limits_pins();
        assert_eq!(pins.meter_source, Some(MeterSource::Included));
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Business)
        );
        assert!(!pins.use_console);
        assert!(pins.stay_supergrok);
        assert!(next_request_draws_included_period_limits());
        let mut config = sampler_starting_on(CELL_PERSONAL_TOKEN);
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some(CELL_TEAM_TOKEN),
            "business limits send the Team session, not the live personal session"
        );
        assert_ne!(config.api_key.as_deref(), Some(CELL_PERSONAL_TOKEN));
        assert!(!load_limits_pins().use_console);
        let row = pinned_supergrok_row().expect("business pin selects a row");
        assert_eq!(row.usage_pct, Some(CELL_BUSINESS_PCT));
        assert_ne!(row.usage_pct, Some(CELL_PERSONAL_PCT));
        assert_four_snapshot_values_still_stored(home.path());
    }

    /// Business credits send the Team session and read that row's dollar
    /// cents. They do not read team postpaid or console prepaid, and they
    /// do not set `use_console`.
    #[test]
    #[serial_test::serial]
    fn business_credits_send_the_team_session_and_that_rows_dollar_cents() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_four_meter_cells(home.path());
        select_supergrok_meter_cell(SupergrokMeterCell::BusinessCredits).expect("business credits");
        let pins = load_limits_pins();
        assert_eq!(pins.meter_source, Some(MeterSource::DollarCredits));
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Business)
        );
        assert!(!pins.use_console);
        assert!(!next_request_draws_included_period_limits());
        let mut config = sampler_starting_on(CELL_PERSONAL_TOKEN);
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(config.api_key.as_deref(), Some(CELL_TEAM_TOKEN));
        assert_ne!(config.api_key.as_deref(), Some(CELL_PERSONAL_TOKEN));
        assert!(!load_limits_pins().use_console);
        let row = pinned_supergrok_row().expect("business pin selects a row");
        assert_eq!(row.dollar_credits_cents, Some(CELL_BUSINESS_CENTS));
        assert_ne!(row.dollar_credits_cents, Some(CELL_PERSONAL_CENTS));
        assert_ne!(row.dollar_credits_cents, Some(CELL_CONSOLE_CENTS));
        assert_ne!(row.dollar_credits_cents, Some(CELL_POSTPAID_CENTS));
        assert_four_snapshot_values_still_stored(home.path());
    }

    /// Each selection writes pins and the session token. The other three
    /// snapshot values stay stored. Team postpaid and console prepaid stay
    /// the meters they already are.
    #[test]
    #[serial_test::serial]
    fn each_meter_cell_selection_keeps_the_other_three_snapshot_values() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        seed_four_meter_cells(home.path());
        let cells = [
            (
                SupergrokMeterCell::PersonalLimits,
                CELL_PERSONAL_TOKEN,
                MeterSource::Included,
                SupergrokIdentityPin::Personal,
            ),
            (
                SupergrokMeterCell::PersonalCredits,
                CELL_PERSONAL_TOKEN,
                MeterSource::DollarCredits,
                SupergrokIdentityPin::Personal,
            ),
            (
                SupergrokMeterCell::BusinessLimits,
                CELL_TEAM_TOKEN,
                MeterSource::Included,
                SupergrokIdentityPin::Business,
            ),
            (
                SupergrokMeterCell::BusinessCredits,
                CELL_TEAM_TOKEN,
                MeterSource::DollarCredits,
                SupergrokIdentityPin::Business,
            ),
        ];
        for (cell, token, meter, identity) in cells {
            select_supergrok_meter_cell(cell).expect("select cell");
            let mut config = sampler_starting_on(if token == CELL_PERSONAL_TOKEN {
                CELL_TEAM_TOKEN
            } else {
                CELL_PERSONAL_TOKEN
            });
            apply_limits_pins_to_sampler_config(&mut config);
            assert_eq!(config.api_key.as_deref(), Some(token));
            let pins = load_limits_pins();
            assert_eq!(pins.meter_source, Some(meter));
            assert_eq!(pins.supergrok_identity, Some(identity));
            assert!(!pins.use_console);
            assert_four_snapshot_values_still_stored(home.path());
        }
    }

    fn write_stock_preferred_method(home: &std::path::Path) -> String {
        let config_text = "[auth]\npreferred_method = \"api_key\"\n";
        fs::write(home.join("config.toml"), config_text).expect("write stock preferred_method");
        config_text.to_owned()
    }

    fn store_live_oidc_session(
        map: &mut std::collections::BTreeMap<String, crate::auth::GrokAuth>,
        base: &str,
        key: &str,
        user_id: &str,
        team: bool,
    ) {
        use crate::auth::{AuthMode, GrokAuth, upsert_supergrok_session};
        let live = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(7 * 24);
        upsert_supergrok_session(
            map,
            base,
            GrokAuth {
                key: key.into(),
                auth_mode: AuthMode::Oidc,
                user_id: user_id.into(),
                principal_type: Some(if team { "Team" } else { "User" }.into()),
                principal_id: Some(user_id.into()),
                team_id: team.then(|| "team-stored-session".to_string()),
                expires_at: Some(live),
                ..GrokAuth::default()
            },
        );
    }

    fn discovered_live_token(home: &std::path::Path, role: SupergrokAccountRole) -> Option<String> {
        crate::auth::load_supergrok_session_candidates(home)
            .into_iter()
            .find(|candidate| {
                !candidate.hard_expired
                    && candidate.headroom.role == role
                    && !candidate.access_token.trim().is_empty()
            })
            .map(|candidate| candidate.access_token)
    }

    /// Use personal limits loads the personal session the product already
    /// stores. The next request uses that session and included SuperGrok
    /// period limits. Stock `preferred_method = "api_key"` stays on disk
    /// and does not select the console key. SuperGrok is paid.
    #[test]
    #[serial_test::serial]
    fn personal_limits_choice_installs_the_discovered_personal_session_without_a_console_hop() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        let config_text = write_stock_preferred_method(home.path());
        let base = "https://auth.x.ai::personal-limits-install";
        let mut map = std::collections::BTreeMap::new();
        store_live_oidc_session(
            &mut map,
            base,
            "stored-personal-session",
            "u-stored-personal",
            false,
        );
        store_live_oidc_session(&mut map, base, "stored-team-session", "u-stored-team", true);
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        let personal = discovered_live_token(home.path(), SupergrokAccountRole::Personal)
            .expect("product discovery finds the stored personal session");
        let team = discovered_live_token(home.path(), SupergrokAccountRole::Business)
            .expect("product discovery finds the stored Team session");
        assert_ne!(personal, team);
        let console = "console-key-not-this-request";
        assert_ne!(personal, console);
        assert_ne!(team, console);

        let mut config = dual_auth_sampler(&team, console);
        config.api_key = Some(team.clone());
        config.session_identity_key = Some(team.clone());
        config.failover_api_keys = vec![console.into()];
        config.bearer_resolver = None;
        apply_included_limits_choice(SupergrokIdentityPin::Personal)
            .expect("personal limits choice");
        apply_limits_pins_to_sampler_config(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(personal.as_str()),
            "the personal limits choice sends the personal session discovery stored"
        );
        assert_eq!(
            config.session_identity_key.as_deref(),
            Some(personal.as_str())
        );
        assert_ne!(config.api_key.as_deref(), Some(team.as_str()));
        assert_ne!(config.api_key.as_deref(), Some(console));
        let pins = load_limits_pins();
        assert_eq!(pins.meter_source, Some(MeterSource::Included));
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );
        assert!(!pins.use_console);
        assert_eq!(
            fs::read_to_string(home.path().join("config.toml")).expect("config stays"),
            config_text
        );
    }

    /// No stored personal session: the personal included pin is cleared and
    /// the team token stays the sampler key. The choice does not hop to the
    /// console API key. SuperGrok is paid.
    #[test]
    #[serial_test::serial]
    fn missing_personal_session_clears_the_personal_included_pin_and_keeps_the_team_token() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        let config_text = write_stock_preferred_method(home.path());
        let base = "https://auth.x.ai::personal-limits-miss";
        let mut map = std::collections::BTreeMap::new();
        store_live_oidc_session(&mut map, base, "stored-team-only", "u-team-only", true);
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        assert!(
            discovered_live_token(home.path(), SupergrokAccountRole::Personal).is_none(),
            "this home has no live personal session"
        );
        let team = discovered_live_token(home.path(), SupergrokAccountRole::Business)
            .expect("product discovery finds the stored Team session");
        let console = "console-key-not-this-miss";
        assert_ne!(team, console);

        apply_included_limits_choice(SupergrokIdentityPin::Personal)
            .expect("personal limits choice");
        let written = load_limits_pins();
        assert_eq!(written.meter_source, Some(MeterSource::Included));
        assert_eq!(
            written.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );

        let mut config = dual_auth_sampler(&team, console);
        config.api_key = Some(team.clone());
        config.session_identity_key = Some(team.clone());
        config.failover_api_keys = vec![console.into()];
        config.bearer_resolver = None;
        apply_limits_pins_to_sampler_config(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(team.as_str()),
            "a miss leaves the team token as the sampler key"
        );
        assert_eq!(config.session_identity_key.as_deref(), Some(team.as_str()));
        assert_ne!(config.api_key.as_deref(), Some(console));
        assert!(
            !config.base_url.contains("api.x.ai"),
            "a miss must not hop to the console API host: {}",
            config.base_url
        );
        let pins = load_limits_pins();
        assert_ne!(pins.meter_source, Some(MeterSource::Included));
        assert_ne!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Personal)
        );
        assert!(
            !(pins.meter_source == Some(MeterSource::Included)
                && pins.supergrok_identity == Some(SupergrokIdentityPin::Personal)),
            "a miss must not leave Personal + Included on the team token"
        );
        assert!(!pins.use_console);
        assert_eq!(
            fs::read_to_string(home.path().join("config.toml")).expect("config stays"),
            config_text
        );
    }

    /// Personal included pin, `use_console` false. The first apply finds no
    /// personal candidate and leaves the business key. A login then stores
    /// `personal-access-token`. Reapplying the pin in this process sets the
    /// sampler key to that token. A credits poll is not this switch.
    #[test]
    #[serial_test::serial]
    fn personal_pin_sets_the_sampler_api_key_to_the_personal_token() {
        const BUSINESS: &str = "business-access-token";
        const PERSONAL: &str = "personal-access-token";

        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");

        let base = "https://auth.x.ai::personal-pin-sampler-switch";
        let mut map = std::collections::BTreeMap::new();
        store_live_oidc_session(&mut map, base, BUSINESS, "u-business-pin-switch", true);
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");
        save_limits_pins(&LimitsPins {
            stay_supergrok: true,
            use_console: false,
            meter_source: Some(MeterSource::Included),
            supergrok_identity: Some(SupergrokIdentityPin::Personal),
        })
        .expect("personal included pin");

        let mut config = dual_auth_sampler(BUSINESS, "console-not-this-request");
        config.api_key = Some(BUSINESS.into());
        config.session_identity_key = Some(BUSINESS.into());
        config.failover_api_keys = vec!["console-not-this-request".into()];
        config.bearer_resolver = None;
        apply_limits_pins_to_sampler_config(&mut config);
        assert_eq!(
            config.api_key.as_deref(),
            Some(BUSINESS),
            "no personal candidate yet, so the sampler key stays the business token"
        );

        store_live_oidc_session(&mut map, base, PERSONAL, "u-personal-pin-switch", false);
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("login writes the personal token"),
        )
        .expect("rewrite auth.json");
        apply_limits_pins_to_sampler_config(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(PERSONAL),
            "the personal included pin sets the sampler key to the personal token"
        );
        assert_ne!(
            config.api_key.as_deref(),
            Some(BUSINESS),
            "the business token is not the sampler key"
        );
        assert!(!load_limits_pins().use_console);
    }

    /// Use business limits loads the stored Team session and sets included
    /// SuperGrok period limits. A missing personal session does not clear
    /// that pin. Stock `preferred_method = "api_key"` does not select the
    /// console key. SuperGrok is paid.
    #[test]
    #[serial_test::serial]
    fn business_limits_choice_installs_the_discovered_team_session_and_keeps_the_included_meter() {
        let home = TempDir::new().expect("temp grok home");
        let _env = EnvGuard::set("GROK_HOME", home.path());
        let _xai = EnvGuard::unset("XAI_API_KEY");
        let _legacy = EnvGuard::unset("GROK_CODE_XAI_API_KEY");
        let config_text = write_stock_preferred_method(home.path());
        let base = "https://auth.x.ai::business-limits-install";
        let mut map = std::collections::BTreeMap::new();
        store_live_oidc_session(
            &mut map,
            base,
            "stored-business-session",
            "u-stored-business",
            true,
        );
        fs::write(
            home.path().join("auth.json"),
            serde_json::to_vec_pretty(&map).expect("auth.json"),
        )
        .expect("write auth.json");

        assert!(
            discovered_live_token(home.path(), SupergrokAccountRole::Personal).is_none(),
            "a missing personal session must not clear a business included pin"
        );
        let team = discovered_live_token(home.path(), SupergrokAccountRole::Business)
            .expect("product discovery finds the stored Team session");
        let console = "console-key-not-this-business-choice";
        assert_ne!(team, console);

        let mut config = dual_auth_sampler(console, console);
        config.api_key = Some(console.into());
        config.session_identity_key = Some(console.into());
        config.failover_api_keys = vec![team.clone()];
        config.bearer_resolver = None;
        apply_included_limits_choice(SupergrokIdentityPin::Business)
            .expect("business limits choice");
        apply_limits_pins_to_sampler_config(&mut config);

        assert_eq!(
            config.api_key.as_deref(),
            Some(team.as_str()),
            "the business limits choice sends the Team session discovery stored"
        );
        assert_ne!(config.api_key.as_deref(), Some(console));
        let pins = load_limits_pins();
        assert_eq!(pins.meter_source, Some(MeterSource::Included));
        assert_eq!(
            pins.supergrok_identity,
            Some(SupergrokIdentityPin::Business)
        );
        assert!(!pins.use_console);
        assert_eq!(
            fs::read_to_string(home.path().join("config.toml")).expect("config stays"),
            config_text
        );
    }
}
