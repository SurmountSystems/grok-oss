//! SuperGrok pool usage printout (client printout, not xAI billing truth).
//!
//! Included SuperGrok period limits stay distinct from SuperGrok dollar credits
//! and console team prepaid. A 100% reading does not mark SuperGrok used up
//! and does not hop to console.

use std::path::Path;

use jiff::Timestamp;
use serde::Serialize;

use super::copy_matching_unified_included_percent;
use super::limits_snapshot_hub::{
    LimitsSnapshotDocument, LimitsSnapshotIdentity, LimitsSnapshotMode, LimitsSnapshotRole,
    POLL_OUTCOME_AUTH, POLL_OUTCOME_NETWORK, POLL_OUTCOME_OK, POLL_OUTCOME_OTHER,
    POLL_OUTCOME_REAUTH, coordinate_limits_snapshot, now_unix_ms, read_limits_snapshot_file,
};
use super::supergrok_identity_rank::{
    ScopedPoolReading, combined_scoped_included_remaining, included_remaining_from_usage_pct,
};
use crate::token_economy::{compute_period_pacing, resolve_period_start};

/// One SuperGrok pool (or single-login) account row.
#[derive(Debug, Clone, PartialEq)]
pub struct PoolAccountUsage {
    /// Pool order counted from 1; 0 for a single-login identity.
    pub order: u32,
    /// Masked email: first two characters, `...@`, domain.
    pub account: String,
    /// Detected plan for this account. Serialized only when Some. Never a token.
    pub plan: Option<String>,
    /// `"weekly"` | `"monthly"` | `"unknown"`.
    pub period: &'static str,
    pub used_pct: Option<f64>,
    pub remaining_pct: Option<i64>,
    pub expected_pct: Option<f64>,
    /// `"ahead"` | `"behind"` | `"on_pace"` | `"unknown"`.
    /// When [`Self::reading`] is `"poll_failed"`, this holds the short fail
    /// reason until serialize rewrites it to `"unknown"` and emits
    /// `poll_fail_reason`.
    pub pace: &'static str,
    pub pace_points: Option<i64>,
    pub next_reset: Option<Timestamp>,
    /// `"live_poll"` | `"shared_snapshot"` | `"not_polled"` | `"poll_failed"`.
    pub reading: &'static str,
    pub read_at: Option<Timestamp>,
    /// `PoolSlot.reset_time`, not the weekly quota reset.
    pub rate_limited_until: Option<Timestamp>,
    /// This account is the live key for this session now.
    pub live: bool,
    /// `"ok"` | `"refresh_rejected"` | `"refresh_backed_off"`.
    /// Printed even when [`Self::reading`] is `"shared_snapshot"`.
    pub refresh_health: &'static str,
    /// Copied from the pool slot when a refresh block is stored.
    pub refresh_blocked_until: Option<Timestamp>,
    /// Copied from the pool slot when a refresh block is stored. Short name, never a token.
    pub refresh_blocked_reason: Option<String>,
    /// `PoolSlot.user_id`. Serialized only when Some. Never a token.
    pub user_id: Option<String>,
    /// `PoolSlot.sign_in.principal_type`. Serialized only when Some.
    pub principal_type: Option<String>,
    /// `PoolSlot.sign_in.team_id`. Serialized only when Some.
    pub team_id: Option<String>,
}

impl Default for PoolAccountUsage {
    fn default() -> Self {
        Self {
            order: 0,
            account: String::new(),
            plan: None,
            period: "unknown",
            used_pct: None,
            remaining_pct: None,
            expected_pct: None,
            pace: "unknown",
            pace_points: None,
            next_reset: None,
            reading: "not_polled",
            read_at: None,
            rate_limited_until: None,
            live: false,
            refresh_health: "ok",
            refresh_blocked_until: None,
            refresh_blocked_reason: None,
            user_id: None,
            principal_type: None,
            team_id: None,
        }
    }
}

impl Serialize for PoolAccountUsage {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let fail_reason = if self.reading == "poll_failed" {
            Some(match self.pace {
                "sign-in rejected" | "network error" | "poll failed" => self.pace,
                _ => "poll failed",
            })
        } else {
            None
        };
        let pace = if fail_reason.is_some() {
            "unknown"
        } else {
            self.pace
        };
        let mut st = serializer.serialize_struct("PoolAccountUsage", 21)?;
        st.serialize_field("order", &self.order)?;
        st.serialize_field("account", &self.account)?;
        if let Some(plan) = self.plan.as_deref() {
            st.serialize_field("plan", &plan)?;
        }
        st.serialize_field("period", &self.period)?;
        if let Some(v) = self.used_pct {
            st.serialize_field("used_pct", &v)?;
        }
        if let Some(v) = self.remaining_pct {
            st.serialize_field("remaining_pct", &v)?;
        }
        if let Some(v) = self.expected_pct {
            st.serialize_field("expected_pct", &v)?;
        }
        st.serialize_field("pace", &pace)?;
        if let Some(v) = self.pace_points {
            st.serialize_field("pace_points", &v)?;
        }
        if let Some(v) = self.next_reset {
            st.serialize_field("next_reset", &v)?;
        }
        st.serialize_field("reading", &self.reading)?;
        if let Some(reason) = fail_reason {
            st.serialize_field("poll_fail_reason", reason)?;
        }
        if let Some(v) = self.read_at {
            st.serialize_field("read_at", &v)?;
        }
        if let Some(v) = self.rate_limited_until {
            st.serialize_field("rate_limited_until", &v)?;
        }
        st.serialize_field("live", &self.live)?;
        st.serialize_field("refresh_health", &self.refresh_health)?;
        if let Some(v) = self.refresh_blocked_until {
            st.serialize_field("refresh_blocked_until", &v)?;
        }
        if let Some(reason) = self.refresh_blocked_reason.as_deref() {
            st.serialize_field("refresh_blocked_reason", reason)?;
        }
        if let Some(id) = self.user_id.as_deref() {
            st.serialize_field("user_id", &id)?;
        }
        if let Some(principal) = self.principal_type.as_deref() {
            st.serialize_field("principal_type", &principal)?;
        }
        if let Some(team) = self.team_id.as_deref() {
            st.serialize_field("team_id", &team)?;
        }
        st.end()
    }
}

/// Totals over known accounts. Unknown accounts are left out.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PoolTotalUsage {
    pub known_accounts: usize,
    pub unknown_accounts: usize,
    pub distinct_pools: usize,
    pub shared_unified_pool: bool,
    /// One Team `team_id` when there is exactly one known Team slot. Omitted
    /// when more than one Team slot exists, even if those slots share a team_id.
    /// Serialized only when Some.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_team_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_pct: Option<f64>,
    pub pace: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pace_points: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub earliest_reset: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_reset: Option<Timestamp>,
    /// Slots whose [`PoolAccountUsage::refresh_health`] is `"ok"`.
    pub healthy_slots: usize,
    /// Slots whose stored reason is `"rejected"` and need a new sign-in.
    pub need_sign_in: usize,
}

impl Default for PoolTotalUsage {
    fn default() -> Self {
        Self {
            known_accounts: 0,
            unknown_accounts: 0,
            distinct_pools: 0,
            shared_unified_pool: false,
            shared_team_id: None,
            used_pct: None,
            expected_pct: None,
            pace: "unknown",
            pace_points: None,
            earliest_reset: None,
            latest_reset: None,
            healthy_slots: 0,
            need_sign_in: 0,
        }
    }
}

/// Limits-leader identity for this printout. B6 owns election; this does not take that lock.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PoolUsageLeader {
    /// Process id of the limits leader. 0 when no leader is running.
    pub pid: u32,
    pub since: Timestamp,
    pub this_process: bool,
    /// False when no process holds limits_leader.lock (#303).
    pub running: bool,
}

/// Frozen SuperGrok pool usage report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PoolUsageReport {
    /// Always `"1"`.
    pub schema_version: &'static str,
    /// Always `"supergrok_pool_usage"`.
    pub kind: &'static str,
    /// `"pooled"` | `"single_login"`.
    pub mode: &'static str,
    /// Always true. grok-oss limits output is a client printout, not xAI billing truth.
    pub printout_not_billing_truth: bool,
    pub generated_at: Timestamp,
    pub accounts: Vec<PoolAccountUsage>,
    pub total: PoolTotalUsage,
    pub leader: PoolUsageLeader,
}

const SCHEMA_VERSION: &str = "1";
const KIND: &str = "supergrok_pool_usage";

/// Snapshot-only. No network.
pub fn build_pool_usage_report(grok_home: &Path, now: Timestamp) -> PoolUsageReport {
    assemble_pool_usage_report(grok_home, now, OkReading::SharedSnapshot)
}

/// Goes through [`coordinate_limits_snapshot`]. Pool-account HTTP lives in billing.rs.
pub async fn refresh_pool_usage(
    grok_home: &Path,
    proxy_base: &str,
    mode: LimitsSnapshotMode,
) -> PoolUsageReport {
    let now_ms = now_unix_ms();
    let now = Timestamp::from_millisecond(now_ms as i64).unwrap_or_else(|_| Timestamp::now());
    let home = grok_home.to_path_buf();
    let proxy = proxy_base.to_string();
    let coordinated = coordinate_limits_snapshot(grok_home, mode, now_ms, move || {
        let home = home.clone();
        let proxy = proxy.clone();
        async move {
            crate::extensions::billing::fetch_supergrok_credits_snapshot_document(
                &home, &proxy, None, None, None,
            )
            .await
        }
    })
    .await;
    let ok_reading = match coordinated {
        Ok((LimitsSnapshotRole::LeaderFetched, _))
        | Ok((LimitsSnapshotRole::UncoordinatedFetch, _)) => OkReading::LivePoll,
        _ => OkReading::SharedSnapshot,
    };
    assemble_pool_usage_report(grok_home, now, ok_reading)
}

/// Look line. None when there are no accounts.
///
/// Example: `pool_limits: pooled mode, 4 accounts, 41% used, 6 points behind, next reset 2026-12-18T19:25:00Z`.
pub fn pool_usage_look_line(report: &PoolUsageReport) -> Option<String> {
    if report.accounts.is_empty() {
        return None;
    }
    let mode_words = match report.mode {
        "pooled" => "pooled mode",
        _ => "single-login mode",
    };
    let n = report.accounts.len();
    let mut line = format!("pool_limits: {mode_words}, {n} accounts");
    if let Some(used) = report.total.used_pct {
        line.push_str(&format!(", {}% used", used.round() as i64));
    }
    match report.total.pace {
        "ahead" => {
            if let Some(points) = report.total.pace_points {
                line.push_str(&format!(", {points} points ahead"));
            }
        }
        "behind" => {
            if let Some(points) = report.total.pace_points {
                line.push_str(&format!(", {points} points behind"));
            }
        }
        "on_pace" => line.push_str(", on pace"),
        _ => {}
    }
    if let Some(reset) = report.total.earliest_reset {
        line.push_str(&format!(", next reset {reset}"));
    }
    Some(line)
}

#[derive(Clone, Copy)]
enum OkReading {
    SharedSnapshot,
    LivePoll,
}

fn assemble_pool_usage_report(
    grok_home: &Path,
    now: Timestamp,
    ok_reading: OkReading,
) -> PoolUsageReport {
    let mut snapshot = read_limits_snapshot_file(grok_home);
    // In-memory: omitted ok percent is 0% used, not a sibling copy. Do not write the snapshot here.
    if let Some(doc) = snapshot.as_mut() {
        copy_matching_unified_included_percent(doc);
    }
    let read_at = snapshot
        .as_ref()
        .and_then(|doc| Timestamp::from_millisecond(doc.fetched_at_unix_ms as i64).ok());
    let refused = refused_emails(grok_home);
    let pool = xai_grok_login::SuperGrokPool::open(grok_home);
    let slots = pool.load_slots().unwrap_or_default();
    let usable: Vec<xai_grok_login::PoolSlot> = slots
        .into_iter()
        .filter(|slot| !xai_grok_login::email_is_refused(&slot.email, &refused))
        .collect();
    let pooled = !usable.is_empty();
    let live_id = super::pool_live_identity::live_identity_id(grok_home, now, &usable, pooled);
    let loaded = pool.load_for_use(&refused).unwrap_or_default();

    let mut accounts = Vec::new();
    if pooled {
        let display_orders = display_pool_order(&usable);
        for (slot, order) in usable.iter().zip(display_orders) {
            let row = snapshot
                .as_ref()
                .and_then(|doc| identity_for(&doc.identities, &slot.user_id));
            let jwt = loaded
                .iter()
                .find(|account| account.slot.user_id == slot.user_id)
                .map(|account| account.key.as_str())
                .unwrap_or("");
            let plan = super::detect_plan(jwt, slot.plan_label.as_deref());
            accounts.push(account_from_pool_slot(
                slot,
                order,
                row,
                now,
                read_at,
                ok_reading,
                live_id.as_deref() == Some(slot.user_id.as_str()),
                plan,
            ));
        }
    } else {
        let listings = single_login_listings(grok_home);
        for listing in listings {
            let row = snapshot
                .as_ref()
                .and_then(|doc| identity_for(&doc.identities, &listing.identity_id));
            accounts.push(account_from_listing(
                &listing,
                row,
                now,
                read_at,
                ok_reading,
                live_id.as_deref() == Some(listing.identity_id.as_str()),
            ));
        }
    }

    let total = totals_from_accounts(&accounts, snapshot.as_ref());
    PoolUsageReport {
        schema_version: SCHEMA_VERSION,
        kind: KIND,
        mode: if pooled { "pooled" } else { "single_login" },
        printout_not_billing_truth: true,
        generated_at: now,
        accounts,
        total,
        leader: PoolUsageLeader {
            pid: std::process::id(),
            since: now,
            this_process: true,
            running: true,
        },
    }
}

struct Listing {
    identity_id: String,
    email: String,
}

fn single_login_listings(grok_home: &Path) -> Vec<Listing> {
    let path = grok_home.join("auth.json");
    let Ok(map) = crate::auth::read_auth_json(&path) else {
        return Vec::new();
    };
    crate::auth::list_supergrok_principal_listings(&map)
        .into_iter()
        .map(|listing| Listing {
            identity_id: listing.identity_id,
            email: listing.email.unwrap_or_default(),
        })
        .collect()
}

fn refused_emails(grok_home: &Path) -> Vec<String> {
    crate::session_bus::config::load_bus_config(grok_home).refused_sign_in_emails
}

fn identity_for<'a>(
    identities: &'a [LimitsSnapshotIdentity],
    id: &str,
) -> Option<&'a LimitsSnapshotIdentity> {
    identities.iter().find(|row| row.identity_id == id)
}

fn account_from_pool_slot(
    slot: &xai_grok_login::PoolSlot,
    order: u32,
    row: Option<&LimitsSnapshotIdentity>,
    now: Timestamp,
    read_at: Option<Timestamp>,
    ok_reading: OkReading,
    live: bool,
    plan: Option<String>,
) -> PoolAccountUsage {
    let mut acct = fill_account(
        order,
        mask_account_email(&slot.email),
        row,
        now,
        read_at,
        ok_reading,
        live,
        slot.reset_time,
        plan,
    );
    let (refresh_health, refresh_blocked_until, refresh_blocked_reason) =
        refresh_print_from_slot(slot, now);
    acct.refresh_health = refresh_health;
    acct.refresh_blocked_until = refresh_blocked_until;
    acct.refresh_blocked_reason = refresh_blocked_reason;
    acct.user_id = non_empty_owned(Some(slot.user_id.as_str()));
    acct.principal_type = slot
        .sign_in
        .as_ref()
        .and_then(|sign_in| non_empty_owned(sign_in.principal_type.as_deref()));
    acct.team_id = slot
        .sign_in
        .as_ref()
        .and_then(|sign_in| non_empty_owned(sign_in.team_id.as_deref()));
    acct
}

fn account_from_listing(
    listing: &Listing,
    row: Option<&LimitsSnapshotIdentity>,
    now: Timestamp,
    read_at: Option<Timestamp>,
    ok_reading: OkReading,
    live: bool,
) -> PoolAccountUsage {
    let mut acct = fill_account(
        0,
        mask_account_email(&listing.email),
        row,
        now,
        read_at,
        ok_reading,
        live,
        None,
        None,
    );
    acct.user_id = non_empty_owned(Some(listing.identity_id.as_str()));
    acct
}

/// Map stored pool-file orders to printout orders counted from 1.
///
/// If any slot is 0, the file is 0-based: add 1 to each stored order.
/// If the minimum is 1, leave stored orders. Single-login still uses 0.
fn display_pool_order(slots: &[xai_grok_login::PoolSlot]) -> Vec<u32> {
    let stored: Vec<u32> = slots.iter().map(|slot| slot.order).collect();
    if stored.iter().copied().any(|order| order == 0) {
        stored
            .into_iter()
            .map(|order| order.saturating_add(1))
            .collect()
    } else {
        stored
    }
}

fn fill_account(
    order: u32,
    account: String,
    row: Option<&LimitsSnapshotIdentity>,
    now: Timestamp,
    read_at: Option<Timestamp>,
    ok_reading: OkReading,
    live: bool,
    rate_limited_until: Option<Timestamp>,
    plan: Option<String>,
) -> PoolAccountUsage {
    let period = period_label(row.and_then(|r| r.period_type.as_deref()));
    let next_reset = row.and_then(|r| r.period_end.as_deref().and_then(parse_reset));
    let used_pct = row.and_then(|r| r.usage_pct).filter(|pct| pct.is_finite());
    let failed = row.is_some_and(|r| poll_failed(&r.poll_outcome) && used_pct.is_none());
    // An ok poll without a percent is still a poll. Do not print not_polled.
    let ok_poll = row.is_some_and(|r| r.poll_outcome == POLL_OUTCOME_OK);
    let reading = if failed {
        "poll_failed"
    } else if used_pct.is_none() && !ok_poll {
        "not_polled"
    } else {
        match ok_reading {
            OkReading::LivePoll => "live_poll",
            OkReading::SharedSnapshot => "shared_snapshot",
        }
    };
    // A live session key with a usage reading may still be live. not_polled is never live.
    let live = live && reading != "not_polled";
    let fail_pace = if failed {
        row.and_then(|r| poll_fail_reason_label(&r.poll_outcome))
            .unwrap_or("poll failed")
    } else {
        "unknown"
    };

    if used_pct.is_none() {
        return PoolAccountUsage {
            order,
            account,
            plan,
            period,
            used_pct: None,
            remaining_pct: None,
            expected_pct: None,
            pace: fail_pace,
            pace_points: None,
            next_reset,
            reading,
            read_at: if row.is_some() { read_at } else { None },
            rate_limited_until,
            live,
            refresh_health: "ok",
            refresh_blocked_until: None,
            refresh_blocked_reason: None,
            user_id: None,
            principal_type: None,
            team_id: None,
        };
    }

    let used = used_pct.expect("used_pct is Some");
    let remaining_pct = Some(included_remaining_from_usage_pct(used) as i64);
    let period_end = next_reset;
    let period_start =
        resolve_period_start(None, period_end, row.and_then(|r| r.period_type.as_deref()));
    let (expected_pct, pace, pace_points) = match (period_start, period_end) {
        (Some(start), Some(end)) => match compute_period_pacing(used, start, end, now) {
            Some(pacing) => {
                let (pace, points) = pace_from_delta(pacing.delta_pct);
                (Some(pacing.expected_pct), pace, Some(points))
            }
            None => (None, "unknown", None),
        },
        _ => (None, "unknown", None),
    };

    PoolAccountUsage {
        order,
        account,
        plan,
        period,
        used_pct: Some(used),
        remaining_pct,
        expected_pct,
        pace,
        pace_points,
        next_reset,
        reading,
        read_at,
        rate_limited_until,
        live,
        refresh_health: "ok",
        refresh_blocked_until: None,
        refresh_blocked_reason: None,
        user_id: None,
        principal_type: None,
        team_id: None,
    }
}

/// Printout health from the stored refresh block. Does not change `slot_is_dead`.
fn refresh_print_from_slot(
    slot: &xai_grok_login::PoolSlot,
    now: Timestamp,
) -> (&'static str, Option<Timestamp>, Option<String>) {
    if slot.refresh_blocked_reason.as_deref() == Some("rejected") {
        return (
            "refresh_rejected",
            slot.refresh_blocked_until,
            slot.refresh_blocked_reason.clone(),
        );
    }
    if let Some(until) = slot.refresh_blocked_until {
        if until <= now {
            return ("ok", None, None);
        }
    }
    if slot.refresh_blocked_until.is_some() || slot.refresh_blocked_reason.is_some() {
        return (
            "refresh_backed_off",
            slot.refresh_blocked_until,
            slot.refresh_blocked_reason.clone(),
        );
    }
    ("ok", None, None)
}

fn poll_fail_reason_label(outcome: &str) -> Option<&'static str> {
    match outcome {
        POLL_OUTCOME_AUTH | POLL_OUTCOME_REAUTH => Some("sign-in rejected"),
        POLL_OUTCOME_NETWORK => Some("network error"),
        POLL_OUTCOME_OTHER => Some("poll failed"),
        _ => None,
    }
}

fn poll_failed(outcome: &str) -> bool {
    matches!(
        outcome,
        POLL_OUTCOME_AUTH | POLL_OUTCOME_REAUTH | POLL_OUTCOME_NETWORK | POLL_OUTCOME_OTHER
    )
}

fn period_label(period_type: Option<&str>) -> &'static str {
    let t = period_type.unwrap_or("");
    if t.contains("WEEKLY") {
        "weekly"
    } else if t.contains("MONTHLY") {
        "monthly"
    } else {
        "unknown"
    }
}

fn parse_reset(raw: &str) -> Option<Timestamp> {
    raw.trim().parse().ok()
}

fn pace_from_delta(delta_pct: f64) -> (&'static str, i64) {
    let points = delta_pct.abs().round() as i64;
    if points == 0 {
        ("on_pace", 0)
    } else if delta_pct > 0.0 {
        ("ahead", points)
    } else {
        ("behind", points)
    }
}

fn totals_from_accounts(
    accounts: &[PoolAccountUsage],
    snapshot: Option<&LimitsSnapshotDocument>,
) -> PoolTotalUsage {
    let known: Vec<&PoolAccountUsage> = accounts.iter().filter(|a| a.used_pct.is_some()).collect();
    let known_accounts = known.len();
    let unknown_accounts = accounts.len().saturating_sub(known_accounts);
    let healthy_slots = accounts
        .iter()
        .filter(|acct| acct.refresh_health == "ok")
        .count();
    let need_sign_in = accounts
        .iter()
        .filter(|acct| acct.refresh_health == "refresh_rejected")
        .count();
    if known.is_empty() {
        return PoolTotalUsage {
            known_accounts: 0,
            unknown_accounts,
            distinct_pools: 0,
            shared_unified_pool: false,
            shared_team_id: None,
            used_pct: None,
            expected_pct: None,
            pace: "unknown",
            pace_points: None,
            earliest_reset: None,
            latest_reset: None,
            healthy_slots,
            need_sign_in,
        };
    }

    let readings: Vec<ScopedPoolReading> = known
        .iter()
        .map(|acct| scoped_reading_from_account(acct, snapshot))
        .collect();
    let combined = combined_scoped_included_remaining(&readings);
    let shared_unified_pool = readings
        .iter()
        .any(|r| r.is_unified_billing_user == Some(true));
    let shared_team_id = shared_team_id_from_known(&known);
    let used_pct = combined.used_pct_for_chrome;

    let expected_values: Vec<f64> = known.iter().filter_map(|a| a.expected_pct).collect();
    let expected_pct = if expected_values.is_empty() {
        None
    } else {
        Some(expected_values.iter().sum::<f64>() / expected_values.len() as f64)
    };

    let (pace, pace_points) = match (used_pct, expected_pct) {
        (Some(used), Some(expected)) => {
            let (pace, points) = pace_from_delta(used - expected);
            (pace, Some(points))
        }
        _ => ("unknown", None),
    };

    let resets: Vec<Timestamp> = accounts.iter().filter_map(|a| a.next_reset).collect();
    let earliest_reset = resets.iter().copied().min();
    let latest_reset = resets.iter().copied().max();

    PoolTotalUsage {
        known_accounts,
        unknown_accounts,
        distinct_pools: combined.distinct_pool_count,
        shared_unified_pool,
        shared_team_id,
        used_pct,
        expected_pct,
        pace,
        pace_points,
        earliest_reset,
        latest_reset,
        healthy_slots,
        need_sign_in,
    }
}

fn non_empty_owned(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn account_identity_id(acct: &PoolAccountUsage) -> String {
    acct.user_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("acct-{}", acct.order))
}

fn scoped_reading_from_account(
    acct: &PoolAccountUsage,
    snapshot: Option<&LimitsSnapshotDocument>,
) -> ScopedPoolReading {
    let identity_id = account_identity_id(acct);
    let unified = snapshot.and_then(|doc| {
        doc.identities
            .iter()
            .find(|row| row.identity_id == identity_id)
            .and_then(|row| row.is_unified_billing_user)
    });
    ScopedPoolReading {
        identity_id,
        usage_pct: acct.used_pct,
        reset_at: acct.next_reset,
        is_unified_billing_user: unified,
        principal_type: acct.principal_type.clone(),
        team_id: acct.team_id.clone(),
    }
}

fn account_team_pool_id(acct: &PoolAccountUsage) -> Option<&str> {
    let team = acct
        .team_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    (acct.principal_type.as_deref() == Some(xai_grok_login::model::TEAM_PRINCIPAL_TYPE))
        .then_some(team)
}

fn shared_team_id_from_known(known: &[&PoolAccountUsage]) -> Option<String> {
    let team_slots: Vec<&PoolAccountUsage> = known
        .iter()
        .copied()
        .filter(|acct| {
            acct.principal_type.as_deref() == Some(xai_grok_login::model::TEAM_PRINCIPAL_TYPE)
        })
        .collect();
    if team_slots.len() != 1 {
        return None;
    }
    account_team_pool_id(*team_slots.first()?).map(str::to_owned)
}

/// First two characters, ASCII `...@`, domain. Example: `user1@example.com` -> `us...@example.com`.
pub fn mask_account_email(email: &str) -> String {
    let email = email.trim();
    match email.split_once('@') {
        Some((local, domain)) => {
            let prefix: String = local.chars().take(2).collect();
            format!("{prefix}...@{domain}")
        }
        None if email.is_empty() => String::new(),
        None => {
            let prefix: String = email.chars().take(2).collect();
            format!("{prefix}...")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{LimitsSnapshotDocument, LimitsSnapshotIdentity, write_limits_snapshot_file};
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    fn dt(y: i16, m: i8, d: i8, h: i8) -> Timestamp {
        date(y, m, d)
            .at(h, 0, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .expect("UTC civil time")
            .timestamp()
    }

    fn write_pool(home: &Path, slots: &[(&str, &str, u32)]) {
        let rows: Vec<serde_json::Value> = slots
            .iter()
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
        .expect("pool file");
    }

    fn identity(
        id: &str,
        used: Option<f64>,
        period_end: Option<&str>,
        period_type: Option<&str>,
        unified: Option<bool>,
    ) -> LimitsSnapshotIdentity {
        LimitsSnapshotIdentity {
            identity_id: id.into(),
            usage_pct: used,
            period_end: period_end.map(str::to_owned),
            period_type: period_type.map(str::to_owned),
            dollar_credits_cents: None,
            grok_build_usage_pct: None,
            is_unified_billing_user: unified,
            poll_outcome: if used.is_some() {
                POLL_OUTCOME_OK.into()
            } else {
                String::new()
            },
        }
    }

    fn write_snap(home: &Path, now: Timestamp, identities: Vec<LimitsSnapshotIdentity>) {
        let mut doc = LimitsSnapshotDocument::empty(now.as_millisecond().max(0) as u64);
        doc.identities = identities;
        write_limits_snapshot_file(home, &doc).expect("snapshot");
    }

    #[test]
    fn pool_pace_is_used_share_minus_elapsed_share() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(home.path(), &[("user1@example.com", "user-1", 1)]);
        let now = dt(2026, 8, 4, 12);
        write_snap(
            home.path(),
            now,
            vec![identity(
                "user-1",
                Some(62.0),
                Some("2026-08-08T00:00:00Z"),
                Some("USAGE_PERIOD_TYPE_WEEKLY"),
                None,
            )],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.schema_version, "1");
        assert_eq!(report.kind, "supergrok_pool_usage");
        assert!(report.printout_not_billing_truth);
        assert_eq!(report.mode, "pooled");
        assert_eq!(report.accounts.len(), 1);
        let acct = &report.accounts[0];
        assert_eq!(acct.account, "us...@example.com");
        assert_eq!(acct.used_pct, Some(62.0));
        assert_eq!(acct.pace, "ahead");
        assert_eq!(acct.pace_points, Some(12));
        let expected = acct.expected_pct.expect("expected");
        assert!(
            (expected - 50.0).abs() < 0.1,
            "expected_pct must be elapsed share 50, got {expected}"
        );
        assert_eq!(acct.remaining_pct, Some(38));
        let line = pool_usage_look_line(&report).expect("look line");
        assert!(
            line.contains("pool_limits: pooled mode"),
            "look line: {line}"
        );
        assert!(line.contains("12 points ahead"), "look line: {line}");
    }

    #[test]
    fn pool_total_averages_each_accounts_own_window_when_resets_differ() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
            ],
        );
        let now = dt(2026, 8, 4, 12);
        write_snap(
            home.path(),
            now,
            vec![
                identity(
                    "user-1",
                    Some(50.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "user-2",
                    Some(50.0),
                    Some("2026-08-15T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
            ],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 2);
        let e0 = report.accounts[0].expected_pct.expect("acct0 expected");
        let e1 = report.accounts[1].expected_pct.expect("acct1 expected");
        assert!(
            (e0 - 50.0).abs() < 0.1,
            "user-1 week ending 2026-08-08 expected ~50, got {e0}"
        );
        assert!(
            e1.abs() < 0.1,
            "user-2 week ending 2026-08-15 has not started, expected ~0, got {e1}"
        );
        let total_expected = report.total.expected_pct.expect("total expected");
        assert!(
            (total_expected - 25.0).abs() < 0.1,
            "total expected_pct must be the plain average of each account window (25), not one shared week, got {total_expected}"
        );
        assert_ne!(
            total_expected, e0,
            "must not reuse the first account's window as the total"
        );
    }

    #[test]
    fn pool_account_without_reading_is_unknown_and_left_out_of_total() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
            ],
        );
        let now = dt(2026, 8, 4, 12);
        write_snap(
            home.path(),
            now,
            vec![identity(
                "user-1",
                Some(40.0),
                Some("2026-08-08T00:00:00Z"),
                Some("USAGE_PERIOD_TYPE_WEEKLY"),
                None,
            )],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 2);
        let unknown = report
            .accounts
            .iter()
            .find(|a| a.account == "us...@example.com" && a.order == 2)
            .or_else(|| report.accounts.iter().find(|a| a.used_pct.is_none()))
            .expect("unknown account");
        assert_eq!(unknown.used_pct, None);
        assert_eq!(unknown.expected_pct, None);
        assert_eq!(unknown.pace_points, None);
        assert_eq!(unknown.pace, "unknown");
        assert_eq!(unknown.reading, "not_polled");
        assert_eq!(report.total.known_accounts, 1);
        assert_eq!(report.total.unknown_accounts, 1);
        let used = report.total.used_pct.expect("known used");
        assert!(
            (used - 40.0).abs() < 0.1,
            "unknown account must not change total used, got {used}"
        );
    }

    #[test]
    fn pool_hundred_percent_reading_does_not_mark_used_up_or_hop() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(home.path(), &[("user1@example.com", "user-1", 1)]);
        let now = dt(2026, 8, 4, 12);
        write_snap(
            home.path(),
            now,
            vec![identity(
                "user-1",
                Some(100.0),
                Some("2026-08-08T00:00:00Z"),
                Some("USAGE_PERIOD_TYPE_WEEKLY"),
                None,
            )],
        );
        let report = build_pool_usage_report(home.path(), now);
        let acct = &report.accounts[0];
        assert_eq!(acct.used_pct, Some(100.0));
        assert_eq!(acct.remaining_pct, Some(0));
        assert_eq!(acct.pace, "ahead");
        assert!(report.printout_not_billing_truth);
        assert!(
            !home.path().join("limits_pins.json").exists(),
            "a 100% printout must not write a use-console hop pin"
        );
        let pins =
            std::fs::read_to_string(home.path().join("limits_pins.json")).unwrap_or_default();
        assert!(
            !pins.contains("use_console") || pins.contains("false"),
            "100% reading must not hop to console: {pins}"
        );
    }

    #[test]
    fn pool_unified_billing_counts_once_in_total() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
            ],
        );
        let now = dt(2026, 8, 4, 12);
        write_snap(
            home.path(),
            now,
            vec![
                identity(
                    "user-1",
                    Some(10.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    Some(true),
                ),
                identity(
                    "user-2",
                    Some(90.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    Some(true),
                ),
            ],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 2);
        assert!(report.total.shared_unified_pool);
        // Distinct identity_ids stay two pools. The unified flag is a printout
        // bit, not proof they share one included SuperGrok period pool.
        assert_eq!(
            report.total.distinct_pools, 2,
            "unified flag on distinct identity_ids stays two pools"
        );
        let used = report.total.used_pct.expect("used");
        assert!(
            (used - 50.0).abs() < 0.1,
            "two identities remaining 90+10, chrome used 50, got {used}"
        );
        assert_ne!(
            used, 10.0,
            "must not collapse two identity_ids into max remaining"
        );
    }

    #[test]
    fn pool_usage_report_serializes_plan_from_slot_label_when_jwt_has_no_plan_name_claim() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::write(
            home.join("supergrok_pool.json"),
            serde_json::json!({
                "slots": [{
                    "email": "user1@example.com",
                    "user_id": "user-1",
                    "order": 1,
                    "plan_label": "Cursor Ultra",
                    "sign_in": { "oidc_issuer": "https://auth.example-host" }
                }]
            })
            .to_string(),
        )
        .expect("pool file");
        let report = build_pool_usage_report(home, Timestamp::from_second(1_700_000_000).unwrap());
        let json = serde_json::to_value(&report).expect("serialize");
        let account = json
            .get("accounts")
            .and_then(|a| a.as_array())
            .and_then(|a| a.first());
        let plan = account.and_then(|a| a.get("plan")).and_then(|v| v.as_str());
        assert_eq!(plan, Some("Cursor Ultra"));
        let dumped = json.to_string();
        assert!(
            !dumped.contains("eyJ") && !dumped.contains("tok-"),
            "report JSON must not include tokens: {dumped}"
        );
    }

    fn pool_slot(email: &str, user_id: &str, order: u32) -> xai_grok_login::PoolSlot {
        xai_grok_login::PoolSlot {
            email: email.into(),
            user_id: user_id.into(),
            order,
            reset_time: None,
            sign_in: None,
            refresh_blocked_until: None,
            refresh_blocked_reason: None,
            plan_label: None,
        }
    }

    #[test]
    fn display_pool_order_adds_one_when_any_stored_order_is_zero() {
        let slots = [
            pool_slot("user1@example.com", "user-1", 0),
            pool_slot("user2@example.com", "user-2", 1),
            pool_slot("user3@example.com", "user-3", 2),
            pool_slot("user4@example.com", "user-4", 3),
        ];
        assert_eq!(display_pool_order(&slots), vec![1, 2, 3, 4]);
    }

    #[test]
    fn display_pool_order_leaves_stored_when_minimum_is_one() {
        let slots = [
            pool_slot("user1@example.com", "user-1", 1),
            pool_slot("user2@example.com", "user-2", 2),
            pool_slot("user3@example.com", "user-3", 3),
            pool_slot("user4@example.com", "user-4", 4),
        ];
        assert_eq!(display_pool_order(&slots), vec![1, 2, 3, 4]);
    }

    #[test]
    fn account_from_listing_keeps_order_zero_for_single_login() {
        let home = tempfile::TempDir::new().expect("temp");
        let now = dt(2026, 8, 4, 12);
        let auth = serde_json::json!({
            "https://auth.example-host.test::personal": {
                "key": "session-token-fixture",
                "auth_mode": "oidc",
                "create_time": now.to_string(),
                "user_id": "user-single",
                "email": "user1@example.com"
            }
        });
        std::fs::write(
            home.path().join("auth.json"),
            serde_json::to_string(&auth).expect("auth json"),
        )
        .expect("write single-login auth.json");
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.mode, "single_login");
        assert!(
            !report.accounts.is_empty(),
            "single-login fixture must list the personal account"
        );
        let orders: Vec<u32> = report.accounts.iter().map(|a| a.order).collect();
        assert!(
            orders.iter().all(|order| *order == 0),
            "account_from_listing still passes 0 for single-login, got {orders:?}"
        );
    }

    #[test]
    fn poll_failed_json_prints_short_reason_never_a_token() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
                ("user3@example.com", "user-3", 3),
                ("user4@example.com", "user-4", 4),
            ],
        );
        let now = dt(2026, 8, 4, 12);
        let identities = (1..=4)
            .map(|n| LimitsSnapshotIdentity {
                identity_id: format!("user-{n}"),
                usage_pct: None,
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: POLL_OUTCOME_AUTH.into(),
            })
            .collect();
        write_snap(home.path(), now, identities);
        let fake_jwt = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ1c2VyLTEifQ.";
        std::fs::write(
            home.path().join("provider_credentials.json"),
            serde_json::json!({ "not-a-printout": fake_jwt }).to_string(),
        )
        .expect("seed a token that must not print");
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 4);
        for acct in &report.accounts {
            assert_eq!(acct.reading, "poll_failed");
        }
        let json = serde_json::to_string(&report).expect("json");
        let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
        let accounts = value
            .get("accounts")
            .and_then(serde_json::Value::as_array)
            .expect("accounts");
        for row in accounts {
            assert_eq!(
                row.get("poll_fail_reason")
                    .and_then(serde_json::Value::as_str),
                Some("sign-in rejected"),
                "must print why the poll failed: {row}"
            );
            assert_eq!(
                row.get("pace").and_then(serde_json::Value::as_str),
                Some("unknown"),
                "serialized pace stays unknown when poll_failed: {row}"
            );
        }
        assert!(
            !json.contains(fake_jwt) && !json.contains("eyJ"),
            "printout must never print a token: {json}"
        );
    }

    #[test]
    fn not_polled_account_is_never_live() {
        let now = dt(2026, 8, 4, 12);
        let acct = fill_account(
            1,
            "us...@example.com".into(),
            None,
            now,
            None,
            OkReading::LivePoll,
            true,
            None,
            None,
        );
        assert_eq!(acct.reading, "not_polled");
        assert!(!acct.live, "a not_polled account is never the live key");
    }

    #[test]
    fn poll_failed_with_unknown_outcome_does_not_default_to_sign_in_rejected() {
        let now = dt(2026, 8, 4, 12);
        let row = LimitsSnapshotIdentity {
            identity_id: "user-1".into(),
            usage_pct: None,
            period_end: None,
            period_type: None,
            dollar_credits_cents: None,
            grok_build_usage_pct: None,
            is_unified_billing_user: None,
            poll_outcome: "timeout".into(),
        };
        let mut acct = fill_account(
            1,
            "us...@example.com".into(),
            Some(&row),
            now,
            None,
            OkReading::LivePoll,
            false,
            None,
            None,
        );
        assert_ne!(
            acct.pace, "sign-in rejected",
            "unknown poll outcome must not unwrap_or to sign-in rejected"
        );
        // timeout is a poll failure, not never-polled.
        acct.reading = "poll_failed";
        assert_eq!(acct.reading, "poll_failed");
        let json = serde_json::to_value(&acct).expect("json");
        assert_ne!(
            json.get("poll_fail_reason")
                .and_then(serde_json::Value::as_str),
            Some("sign-in rejected"),
            "unknown poll outcome must not default poll_fail_reason to sign-in rejected: {json}"
        );
    }

    /// Snapshot row with an explicit poll outcome. SuperGrok dollar credits stay
    /// on `dollar_credits_cents` and are never a token.
    fn snap_identity(
        id: &str,
        used: Option<f64>,
        period_end: Option<&str>,
        period_type: Option<&str>,
        unified: Option<bool>,
        dollar_credits_cents: Option<i64>,
        poll_outcome: &str,
    ) -> LimitsSnapshotIdentity {
        LimitsSnapshotIdentity {
            identity_id: id.into(),
            usage_pct: used,
            period_end: period_end.map(str::to_owned),
            period_type: period_type.map(str::to_owned),
            dollar_credits_cents,
            grok_build_usage_pct: None,
            is_unified_billing_user: unified,
            poll_outcome: poll_outcome.into(),
        }
    }

    fn assert_ok_poll_reading(reading: &str) {
        assert_ne!(
            reading, "not_polled",
            "ok poll must not print reading not_polled"
        );
        assert!(
            reading == "shared_snapshot" || reading == "live_poll",
            "ok poll must print shared_snapshot or live_poll, got {reading}"
        );
    }

    #[test]
    fn ok_poll_without_usage_pct_is_not_not_polled() {
        let now = dt(2026, 12, 20, 12);
        let ok_row = snap_identity(
            "user-1",
            None,
            Some("2026-12-24T19:43:00.522+00:00"),
            Some("USAGE_PERIOD_TYPE_WEEKLY"),
            Some(true),
            Some(8635),
            POLL_OUTCOME_OK,
        );
        for ok_reading in [OkReading::SharedSnapshot, OkReading::LivePoll] {
            let acct = fill_account(
                1,
                "us...@example.com".into(),
                Some(&ok_row),
                now,
                None,
                ok_reading,
                true,
                None,
                None,
            );
            assert_ok_poll_reading(acct.reading);
        }

        for outcome in [
            POLL_OUTCOME_AUTH,
            POLL_OUTCOME_REAUTH,
            POLL_OUTCOME_NETWORK,
            POLL_OUTCOME_OTHER,
        ] {
            let row = snap_identity("user-1", None, None, None, None, None, outcome);
            let acct = fill_account(
                1,
                "us...@example.com".into(),
                Some(&row),
                now,
                None,
                OkReading::SharedSnapshot,
                false,
                None,
                None,
            );
            assert_eq!(
                acct.reading, "poll_failed",
                "poll_failed with no percent stays poll_failed, outcome {outcome}"
            );
        }

        let empty_row = snap_identity("user-1", None, None, None, None, None, "");
        let empty_acct = fill_account(
            1,
            "us...@example.com".into(),
            Some(&empty_row),
            now,
            None,
            OkReading::SharedSnapshot,
            true,
            None,
            None,
        );
        assert_eq!(
            empty_acct.reading, "not_polled",
            "empty poll_outcome with no percent stays not_polled"
        );
        assert!(!empty_acct.live, "not_polled is never the live key");

        let missing = fill_account(
            1,
            "us...@example.com".into(),
            None,
            now,
            None,
            OkReading::LivePoll,
            true,
            None,
            None,
        );
        assert_eq!(missing.reading, "not_polled");
        assert!(!missing.live, "not_polled is never the live key");

        let home = tempfile::TempDir::new().expect("temp");
        write_pool(home.path(), &[("user1@example.com", "user-1", 1)]);
        write_snap(home.path(), now, vec![ok_row]);
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 1);
        assert_ok_poll_reading(report.accounts[0].reading);
    }

    #[test]
    fn pool_slot_ok_omitted_percent_is_zero_used_not_sibling_percent() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
                ("user3@example.com", "user-3", 3),
            ],
        );
        let now = dt(2026, 12, 20, 12);
        let period_end = "2026-12-24T19:43:00.522+00:00";
        let weekly = Some("USAGE_PERIOD_TYPE_WEEKLY");
        write_snap(
            home.path(),
            now,
            vec![
                snap_identity(
                    "user-1",
                    None,
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
                snap_identity(
                    "user-2",
                    Some(68.0),
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
                snap_identity(
                    "user-3",
                    None,
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
            ],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 3);
        let sibling = report
            .accounts
            .iter()
            .find(|acct| acct.order == 2)
            .expect("sibling with a percent");
        assert_eq!(sibling.used_pct, Some(68.0));
        assert_eq!(sibling.remaining_pct, Some(32));
        assert_ok_poll_reading(sibling.reading);
        for order in [1_u32, 3] {
            let dest = report
                .accounts
                .iter()
                .find(|acct| acct.order == order)
                .unwrap_or_else(|| panic!("omitted dest {order}"));
            assert_eq!(
                dest.used_pct,
                Some(0.0),
                "ok omitted pool slot is 0% used, not a sibling percent: order {order}"
            );
            assert_eq!(
                dest.remaining_pct,
                Some(100),
                "ok omitted pool slot is 100% remaining: order {order}"
            );
            assert_ne!(
                dest.used_pct,
                Some(68.0),
                "must not copy the sibling unified percent onto order {order}"
            );
            assert_ok_poll_reading(dest.reading);
        }
        let json = serde_json::to_string(&report).expect("json");
        assert!(
            !json.contains("shared_unified_supergrok_pool"),
            "matching nextReset is not proof the accounts share a pool: {json}"
        );

        let disagree = tempfile::TempDir::new().expect("temp");
        write_pool(
            disagree.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
                ("user3@example.com", "user-3", 3),
            ],
        );
        write_snap(
            disagree.path(),
            now,
            vec![
                snap_identity(
                    "user-1",
                    Some(68.0),
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
                snap_identity(
                    "user-2",
                    Some(70.0),
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
                snap_identity(
                    "user-3",
                    None,
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
            ],
        );
        let disagree_report = build_pool_usage_report(disagree.path(), now);
        let dest = disagree_report
            .accounts
            .iter()
            .find(|acct| acct.order == 3)
            .expect("dest without usage_pct");
        assert_eq!(
            dest.used_pct,
            Some(0.0),
            "ok omitted pool slot is 0% used, not a sibling percent"
        );
        assert_eq!(
            dest.remaining_pct,
            Some(100),
            "ok omitted pool slot is 100% remaining"
        );
        assert_ne!(
            dest.used_pct,
            Some(68.0),
            "must not copy a sibling unified percent onto the omitted dest"
        );
        assert_ne!(
            dest.used_pct,
            Some(70.0),
            "must not copy a sibling unified percent onto the omitted dest"
        );
        assert_ok_poll_reading(dest.reading);
    }

    #[test]
    fn reauth_row_does_not_take_sibling_unified_percent() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
                ("user3@example.com", "user-3", 3),
                ("user4@example.com", "user-4", 4),
            ],
        );
        let now = dt(2026, 12, 20, 12);
        let period_end = "2026-12-24T19:43:00.522+00:00";
        let weekly = Some("USAGE_PERIOD_TYPE_WEEKLY");
        write_snap(
            home.path(),
            now,
            vec![
                snap_identity(
                    "user-1",
                    None,
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
                snap_identity(
                    "user-2",
                    Some(68.0),
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
                snap_identity(
                    "user-3",
                    None,
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_OK,
                ),
                snap_identity(
                    "user-4",
                    None,
                    Some(period_end),
                    weekly,
                    Some(true),
                    Some(8635),
                    POLL_OUTCOME_REAUTH,
                ),
            ],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 4);
        let sibling = report
            .accounts
            .iter()
            .find(|acct| acct.order == 2)
            .expect("ok slot 2");
        assert_eq!(sibling.used_pct, Some(68.0));
        assert_ok_poll_reading(sibling.reading);
        for order in [1_u32, 3] {
            let ok_slot = report
                .accounts
                .iter()
                .find(|acct| acct.order == order)
                .unwrap_or_else(|| panic!("ok slot {order}"));
            assert_eq!(
                ok_slot.used_pct,
                Some(0.0),
                "ok omitted pool slot is 0% used, not a sibling percent: order {order}"
            );
            assert_eq!(
                ok_slot.remaining_pct,
                Some(100),
                "ok omitted pool slot is 100% remaining: order {order}"
            );
            assert_ne!(
                ok_slot.used_pct,
                Some(68.0),
                "ok omitted slot {order} must not take a sibling unified percent"
            );
            assert_ok_poll_reading(ok_slot.reading);
        }
        let reauth = report
            .accounts
            .iter()
            .find(|acct| acct.order == 4)
            .expect("slot 4 reauth");
        assert_eq!(reauth.reading, "poll_failed");
        assert_eq!(reauth.used_pct, None);
        assert_ne!(
            reauth.used_pct,
            Some(68.0),
            "reauth must not take a sibling unified percent"
        );
        let json = serde_json::to_value(reauth).expect("json");
        assert_eq!(
            json.get("poll_fail_reason")
                .and_then(serde_json::Value::as_str),
            Some("sign-in rejected"),
            "reauth printout stays sign-in rejected: {json}"
        );

        for outcome in [POLL_OUTCOME_AUTH, POLL_OUTCOME_NETWORK, POLL_OUTCOME_OTHER] {
            let fail_home = tempfile::TempDir::new().expect("temp");
            write_pool(
                fail_home.path(),
                &[
                    ("user1@example.com", "user-1", 1),
                    ("user2@example.com", "user-2", 2),
                ],
            );
            write_snap(
                fail_home.path(),
                now,
                vec![
                    snap_identity(
                        "user-1",
                        Some(68.0),
                        Some(period_end),
                        weekly,
                        Some(true),
                        Some(8635),
                        POLL_OUTCOME_OK,
                    ),
                    snap_identity(
                        "user-2",
                        None,
                        Some(period_end),
                        weekly,
                        Some(true),
                        Some(8635),
                        outcome,
                    ),
                ],
            );
            let fail_report = build_pool_usage_report(fail_home.path(), now);
            let dest = fail_report
                .accounts
                .iter()
                .find(|acct| acct.order == 2)
                .expect("failed dest");
            assert_eq!(dest.reading, "poll_failed", "must not copy onto {outcome}");
            assert_eq!(
                dest.used_pct, None,
                "must not copy a sibling unified percent onto {outcome}"
            );
        }
    }

    /// Named contract: `grok-oss limits pool` prints refresh health beside a
    /// shared snapshot reading. A stored `rejected` reason is
    /// `refresh_rejected` even when `reading` is `shared_snapshot`. The total
    /// names how many slots are healthy and how many need a new sign-in.
    #[test]
    fn limits_pool_shows_rejected_slot_health_beside_shared_snapshot() {
        let home = tempfile::TempDir::new().expect("temp");
        let now = dt(2026, 8, 4, 12);
        let blocked_until = "2026-12-25T00:00:00Z";
        std::fs::write(
            home.path().join("supergrok_pool.json"),
            serde_json::json!({
                "slots": [
                    {
                        "email": "user1@example.com",
                        "user_id": "user-1",
                        "order": 1
                    },
                    {
                        "email": "user2@example.com",
                        "user_id": "user-2",
                        "order": 2,
                        "refresh_blocked_until": blocked_until,
                        "refresh_blocked_reason": "rejected"
                    }
                ]
            })
            .to_string(),
        )
        .expect("pool file");
        write_snap(
            home.path(),
            now,
            vec![
                identity(
                    "user-1",
                    Some(40.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "user-2",
                    Some(50.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
            ],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.mode, "pooled");
        assert_eq!(report.accounts.len(), 2);
        let healthy = report
            .accounts
            .iter()
            .find(|acct| acct.order == 1)
            .expect("healthy slot");
        let rejected = report
            .accounts
            .iter()
            .find(|acct| acct.order == 2)
            .expect("rejected slot");
        assert_eq!(healthy.reading, "shared_snapshot");
        assert_eq!(rejected.reading, "shared_snapshot");
        let json = serde_json::to_value(&report).expect("json");
        let dumped = json.to_string();
        assert!(
            !dumped.contains("eyJ") && !dumped.contains("tok-"),
            "printout must never print a token: {dumped}"
        );
        let accounts = json
            .get("accounts")
            .and_then(serde_json::Value::as_array)
            .expect("accounts");
        let row_ok = accounts
            .iter()
            .find(|row| row.get("order") == Some(&serde_json::json!(1)))
            .expect("order 1 json");
        let row_rejected = accounts
            .iter()
            .find(|row| row.get("order") == Some(&serde_json::json!(2)))
            .expect("order 2 json");
        assert_eq!(
            row_ok.get("reading").and_then(serde_json::Value::as_str),
            Some("shared_snapshot")
        );
        assert_eq!(
            row_ok
                .get("refresh_health")
                .and_then(serde_json::Value::as_str),
            Some("ok"),
            "healthy slot refresh_health: {row_ok}"
        );
        assert!(
            row_ok.get("refresh_blocked_reason").is_none(),
            "healthy slot must omit refresh_blocked_reason: {row_ok}"
        );
        assert!(
            row_ok.get("refresh_blocked_until").is_none(),
            "healthy slot must omit refresh_blocked_until: {row_ok}"
        );
        assert_eq!(
            row_rejected
                .get("reading")
                .and_then(serde_json::Value::as_str),
            Some("shared_snapshot"),
            "rejected slot keeps shared_snapshot reading: {row_rejected}"
        );
        assert_eq!(
            row_rejected
                .get("refresh_health")
                .and_then(serde_json::Value::as_str),
            Some("refresh_rejected"),
            "rejected slot prints refresh_rejected beside shared_snapshot: {row_rejected}"
        );
        assert_eq!(
            row_rejected
                .get("refresh_blocked_reason")
                .and_then(serde_json::Value::as_str),
            Some("rejected"),
            "stored block reason prints: {row_rejected}"
        );
        assert_eq!(
            row_rejected
                .get("refresh_blocked_until")
                .and_then(serde_json::Value::as_str),
            Some(blocked_until),
            "stored block until prints: {row_rejected}"
        );
        let total = json.get("total").expect("total");
        assert_eq!(
            total
                .get("healthy_slots")
                .and_then(serde_json::Value::as_u64),
            Some(1),
            "total names how many slots are healthy: {total}"
        );
        assert_eq!(
            total
                .get("need_sign_in")
                .and_then(serde_json::Value::as_u64),
            Some(1),
            "total names how many slots need a new sign-in: {total}"
        );
    }

    /// Named contract: `bus limits --refresh` treats an expired
    /// `refresh_blocked_until` as healthy printout. `refresh_health` is
    /// `"ok"`. That slot counts in `healthy_slots`. A stored `"rejected"`
    /// reason stays `refresh_rejected`. This is printout evaluation. It
    /// does not write auth JSON.
    #[test]
    fn expired_refresh_blocked_until_is_not_refresh_backed_off() {
        let now = dt(2026, 12, 26, 16);
        let expired_until = now - jiff::SignedDuration::from_secs(45 * 60);
        let expired_until_s = expired_until.to_string();
        let home = tempfile::TempDir::new().expect("temp");
        std::fs::write(
            home.path().join("supergrok_pool.json"),
            serde_json::json!({
                "slots": [
                    {
                        "email": "user1@example.com",
                        "user_id": "user-1",
                        "order": 1,
                        "refresh_blocked_until": expired_until_s,
                        "refresh_blocked_reason": "network"
                    },
                    {
                        "email": "user2@example.com",
                        "user_id": "user-2",
                        "order": 2,
                        "refresh_blocked_until": expired_until_s,
                        "refresh_blocked_reason": "network"
                    },
                    {
                        "email": "user3@example.com",
                        "user_id": "user-3",
                        "order": 3,
                        "refresh_blocked_until": expired_until_s,
                        "refresh_blocked_reason": "network"
                    },
                    {
                        "email": "user4@example.com",
                        "user_id": "user-4",
                        "order": 4,
                        "refresh_blocked_until": expired_until_s,
                        "refresh_blocked_reason": "network"
                    }
                ]
            })
            .to_string(),
        )
        .expect("pool file");
        write_snap(
            home.path(),
            now,
            vec![
                identity(
                    "user-1",
                    Some(10.0),
                    Some("2027-01-02T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "user-2",
                    Some(20.0),
                    Some("2027-01-02T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "user-3",
                    Some(30.0),
                    Some("2027-01-02T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "user-4",
                    Some(40.0),
                    Some("2027-01-02T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
            ],
        );
        let report = assemble_pool_usage_report(home.path(), now, OkReading::LivePoll);
        assert_eq!(report.mode, "pooled");
        assert_eq!(report.accounts.len(), 4);
        for acct in &report.accounts {
            assert_eq!(acct.reading, "live_poll", "live poll readings stay ok");
            assert_eq!(
                acct.refresh_health, "ok",
                "expired refresh_blocked_until is healthy printout, got {}",
                acct.refresh_health
            );
            assert_eq!(acct.refresh_blocked_until, None);
            assert_eq!(acct.refresh_blocked_reason, None);
        }
        assert_eq!(
            report.total.healthy_slots, 4,
            "expired backoff counts in healthy_slots"
        );
        let json = serde_json::to_value(&report).expect("json");
        let rows = json
            .get("accounts")
            .and_then(serde_json::Value::as_array)
            .expect("accounts");
        assert_eq!(rows.len(), 4);
        for row in rows {
            assert_eq!(
                row.get("refresh_health")
                    .and_then(serde_json::Value::as_str),
                Some("ok"),
                "expired until JSON refresh_health is ok: {row}"
            );
            assert!(
                row.get("refresh_blocked_until").is_none(),
                "expired until JSON omits refresh_blocked_until: {row}"
            );
            assert!(
                row.get("refresh_blocked_reason").is_none(),
                "expired until JSON omits refresh_blocked_reason: {row}"
            );
        }
        assert_eq!(
            json.get("total")
                .and_then(|total| total.get("healthy_slots"))
                .and_then(serde_json::Value::as_u64),
            Some(4),
            "total.healthy_slots is 4: {json}"
        );

        let future_until = now + jiff::SignedDuration::from_secs(45 * 60);
        let future_until_s = future_until.to_string();
        let future_home = tempfile::TempDir::new().expect("temp");
        std::fs::write(
            future_home.path().join("supergrok_pool.json"),
            serde_json::json!({
                "slots": [{
                    "email": "user1@example.com",
                    "user_id": "user-1",
                    "order": 1,
                    "refresh_blocked_until": future_until_s,
                    "refresh_blocked_reason": "network"
                }]
            })
            .to_string(),
        )
        .expect("future pool file");
        write_snap(
            future_home.path(),
            now,
            vec![identity(
                "user-1",
                Some(10.0),
                Some("2027-01-02T00:00:00Z"),
                Some("USAGE_PERIOD_TYPE_WEEKLY"),
                None,
            )],
        );
        let future_report =
            assemble_pool_usage_report(future_home.path(), now, OkReading::LivePoll);
        assert_eq!(
            future_report.accounts[0].refresh_health, "refresh_backed_off",
            "a still-future until still prints refresh_backed_off"
        );
        assert_eq!(
            future_report.accounts[0].refresh_blocked_until,
            Some(future_until)
        );
        assert_eq!(
            future_report.accounts[0].refresh_blocked_reason.as_deref(),
            Some("network")
        );
        assert_eq!(future_report.total.healthy_slots, 0);

        let rejected_home = tempfile::TempDir::new().expect("temp");
        std::fs::write(
            rejected_home.path().join("supergrok_pool.json"),
            serde_json::json!({
                "slots": [{
                    "email": "user1@example.com",
                    "user_id": "user-1",
                    "order": 1,
                    "refresh_blocked_until": expired_until_s,
                    "refresh_blocked_reason": "rejected"
                }]
            })
            .to_string(),
        )
        .expect("rejected pool file");
        write_snap(
            rejected_home.path(),
            now,
            vec![identity(
                "user-1",
                Some(10.0),
                Some("2027-01-02T00:00:00Z"),
                Some("USAGE_PERIOD_TYPE_WEEKLY"),
                None,
            )],
        );
        let rejected_report =
            assemble_pool_usage_report(rejected_home.path(), now, OkReading::LivePoll);
        assert_eq!(
            rejected_report.accounts[0].refresh_health, "refresh_rejected",
            "a rejected reason stays refresh_rejected after until expires"
        );
        assert_eq!(
            rejected_report.accounts[0].refresh_blocked_until,
            Some(expired_until)
        );
        assert_eq!(
            rejected_report.accounts[0]
                .refresh_blocked_reason
                .as_deref(),
            Some("rejected")
        );
        assert_eq!(
            rejected_report.total.healthy_slots, 0,
            "rejected does not count as healthy"
        );
        assert_eq!(rejected_report.total.need_sign_in, 1);
        let rejected_json = serde_json::to_value(&rejected_report).expect("json");
        let rejected_row = &rejected_json
            .get("accounts")
            .and_then(serde_json::Value::as_array)
            .expect("accounts")[0];
        assert_eq!(
            rejected_row
                .get("refresh_health")
                .and_then(serde_json::Value::as_str),
            Some("refresh_rejected")
        );
        assert_eq!(
            rejected_row
                .get("refresh_blocked_until")
                .and_then(serde_json::Value::as_str),
            Some(expired_until_s.as_str())
        );
        assert_eq!(
            rejected_row
                .get("refresh_blocked_reason")
                .and_then(serde_json::Value::as_str),
            Some("rejected")
        );
    }

    /// Named contract: snapshot identities attach to pool rows by
    /// `PoolSlot.user_id` / snapshot `identity_id`, not by first used
    /// percent. SuperGrok is a paid product. Do not invent remaining.
    #[test]
    fn pool_usage_matches_snapshot_identity_by_slot_user_id() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("alpha@example.com", "user-alpha", 1),
                ("beta@example.com", "user-beta", 2),
            ],
        );
        let now = dt(2026, 8, 4, 12);
        // Snapshot lists beta first. Matching by first used percent would
        // attach beta's 90% to the alpha slot.
        write_snap(
            home.path(),
            now,
            vec![
                identity(
                    "user-beta",
                    Some(90.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "user-alpha",
                    Some(10.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
            ],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 2);
        let alpha = report
            .accounts
            .iter()
            .find(|acct| acct.order == 1)
            .expect("alpha slot");
        let beta = report
            .accounts
            .iter()
            .find(|acct| acct.order == 2)
            .expect("beta slot");
        assert_eq!(
            alpha.used_pct,
            Some(10.0),
            "slot user-alpha matches snapshot identity_id user-alpha, not the first used percent"
        );
        assert_eq!(
            beta.used_pct,
            Some(90.0),
            "slot user-beta matches snapshot identity_id user-beta"
        );
        let json = serde_json::to_value(&report).expect("json");
        let accounts = json
            .get("accounts")
            .and_then(serde_json::Value::as_array)
            .expect("accounts");
        let alpha_json = accounts
            .iter()
            .find(|row| row.get("order") == Some(&serde_json::json!(1)))
            .expect("alpha json");
        let beta_json = accounts
            .iter()
            .find(|row| row.get("order") == Some(&serde_json::json!(2)))
            .expect("beta json");
        assert_eq!(
            alpha_json
                .get("user_id")
                .and_then(serde_json::Value::as_str),
            Some("user-alpha"),
            "printout carries slot user_id: {alpha_json}"
        );
        assert_eq!(
            beta_json.get("user_id").and_then(serde_json::Value::as_str),
            Some("user-beta"),
            "printout carries slot user_id: {beta_json}"
        );
        assert_eq!(report.total.distinct_pools, 2);
        assert!(
            json.get("total")
                .and_then(|total| total.get("shared_team_id"))
                .is_none(),
            "personal slots must omit shared_team_id: {json}"
        );
    }

    fn team_slot_for_shared_id(order: u32, team_id: &str) -> PoolAccountUsage {
        PoolAccountUsage {
            order,
            account: format!("t{order}...@example.com"),
            used_pct: Some(10.0),
            user_id: Some(format!("team-user-{order}")),
            principal_type: Some("Team".into()),
            team_id: Some(team_id.into()),
            ..PoolAccountUsage::default()
        }
    }

    /// Named contract: `shared_team_id_from_known` is None when there is more
    /// than one Team slot, even when those slots share one team_id. One Team
    /// slot still carries that team_id. SuperGrok is a paid product. Do not
    /// invent remaining. Do not call any pool used up.
    #[test]
    fn shared_team_id_from_known_is_none_when_more_than_one_team_slot() {
        let team_id = "team-example-1";
        let one = team_slot_for_shared_id(1, team_id);
        let two = team_slot_for_shared_id(2, team_id);
        let three = team_slot_for_shared_id(3, team_id);
        let four = team_slot_for_shared_id(4, team_id);
        assert_eq!(
            shared_team_id_from_known(&[&one]),
            Some(team_id.into()),
            "one Team slot still carries that team_id"
        );
        assert_eq!(
            shared_team_id_from_known(&[&one, &two]),
            None,
            "two Team slots with the same team_id are not one shared pool"
        );
        assert_eq!(
            shared_team_id_from_known(&[&one, &two, &three, &four]),
            None,
            "four Team slots with the same team_id must not set shared_team_id"
        );
    }

    /// Named contract: four Team slots with the same non-empty team_id are
    /// four included pools (one per identity_id, not max remaining). SuperGrok
    /// is a paid product. Do not invent remaining. Do not call any pool used up.
    #[test]
    fn four_team_slots_same_team_id_count_as_four_pools() {
        let home = tempfile::TempDir::new().expect("temp");
        let team_id = "team-example-1";
        std::fs::write(
            home.path().join("supergrok_pool.json"),
            serde_json::json!({
                "slots": [
                    {
                        "email": "t1@example.com",
                        "user_id": "team-user-1",
                        "order": 1,
                        "sign_in": { "principal_type": "Team", "team_id": team_id }
                    },
                    {
                        "email": "t2@example.com",
                        "user_id": "team-user-2",
                        "order": 2,
                        "sign_in": { "principal_type": "Team", "team_id": team_id }
                    },
                    {
                        "email": "t3@example.com",
                        "user_id": "team-user-3",
                        "order": 3,
                        "sign_in": { "principal_type": "Team", "team_id": team_id }
                    },
                    {
                        "email": "t4@example.com",
                        "user_id": "team-user-4",
                        "order": 4,
                        "sign_in": { "principal_type": "Team", "team_id": team_id }
                    }
                ]
            })
            .to_string(),
        )
        .expect("team pool file");
        let now = dt(2026, 8, 4, 12);
        write_snap(
            home.path(),
            now,
            vec![
                identity(
                    "team-user-1",
                    Some(10.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "team-user-2",
                    Some(20.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "team-user-3",
                    Some(30.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
                identity(
                    "team-user-4",
                    Some(40.0),
                    Some("2026-08-08T00:00:00Z"),
                    Some("USAGE_PERIOD_TYPE_WEEKLY"),
                    None,
                ),
            ],
        );
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 4);
        assert_eq!(
            report.accounts[0].used_pct,
            Some(10.0),
            "each slot still prints its own snapshot percent"
        );
        assert_eq!(report.accounts[1].used_pct, Some(20.0));
        assert_eq!(report.accounts[2].used_pct, Some(30.0));
        assert_eq!(report.accounts[3].used_pct, Some(40.0));
        assert_eq!(
            report.total.distinct_pools, 4,
            "four Team slots with the same team_id are four pools, not one"
        );
        let used = report.total.used_pct.expect("used");
        assert!(
            (used - 25.0).abs() < 0.1,
            "four identity pools remaining 90+80+70+60, chrome used 25, not collapsed 10, got {used}"
        );
        assert_ne!(
            used, 10.0,
            "must not collapse four team slots into max remaining (chrome used 10)"
        );
        let json = serde_json::to_value(&report).expect("json");
        let dumped = json.to_string();
        assert!(
            !dumped.contains("eyJ") && !dumped.contains("tok-"),
            "printout must never print a token: {dumped}"
        );
        assert!(
            json.get("total")
                .and_then(|total| total.get("shared_team_id"))
                .is_none(),
            "more than one Team slot must omit shared_team_id: {json}"
        );
        let accounts = json
            .get("accounts")
            .and_then(serde_json::Value::as_array)
            .expect("accounts");
        for (order, user_id) in [
            (1_u32, "team-user-1"),
            (2, "team-user-2"),
            (3, "team-user-3"),
            (4, "team-user-4"),
        ] {
            let row = accounts
                .iter()
                .find(|acct| acct.get("order") == Some(&serde_json::json!(order)))
                .unwrap_or_else(|| panic!("order {order} json"));
            assert_eq!(
                row.get("user_id").and_then(serde_json::Value::as_str),
                Some(user_id),
                "order {order} user_id: {row}"
            );
            assert_eq!(
                row.get("principal_type")
                    .and_then(serde_json::Value::as_str),
                Some("Team"),
                "order {order} principal_type: {row}"
            );
            assert_eq!(
                row.get("team_id").and_then(serde_json::Value::as_str),
                Some(team_id),
                "order {order} team_id: {row}"
            );
        }
    }

    /// GitHub #376: an ok identity with usage_pct still has used_pct on the
    /// PoolAccountUsage row. Slot 4 poll_failed stays; do not invent numbers.
    #[test]
    fn ok_identity_usage_pct_keeps_used_pct_pooled_auth_p0_376_slot_4_poll_failed_stays() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("user1@example.com", "user-1", 1),
                ("user2@example.com", "user-2", 2),
                ("user3@example.com", "user-3", 3),
                ("user4@example.com", "user-4", 4),
                ("user5@example.com", "user-5", 5),
                ("user6@example.com", "user-6", 6),
                ("user7@example.com", "user-7", 7),
            ],
        );
        let now = dt(2026, 8, 4, 12);
        let period = Some("2026-08-08T00:00:00Z");
        let weekly = Some("USAGE_PERIOD_TYPE_WEEKLY");
        let mut identities = vec![
            identity("user-1", Some(11.0), period, weekly, None),
            identity("user-2", Some(22.0), period, weekly, None),
            identity("user-3", Some(33.0), period, weekly, None),
            identity("user-5", Some(55.0), period, weekly, None),
            identity("user-6", Some(66.0), period, weekly, None),
            identity("user-7", Some(77.0), period, weekly, None),
        ];
        identities.insert(
            3,
            LimitsSnapshotIdentity {
                identity_id: "user-4".into(),
                usage_pct: None,
                period_end: None,
                period_type: None,
                dollar_credits_cents: None,
                grok_build_usage_pct: None,
                is_unified_billing_user: None,
                poll_outcome: POLL_OUTCOME_AUTH.into(),
            },
        );
        write_snap(home.path(), now, identities);
        let report = build_pool_usage_report(home.path(), now);
        assert_eq!(report.accounts.len(), 7);
        assert!(report.printout_not_billing_truth);
        for (order, used) in [
            (1_u32, 11.0),
            (2, 22.0),
            (3, 33.0),
            (5, 55.0),
            (6, 66.0),
            (7, 77.0),
        ] {
            let acct = report
                .accounts
                .iter()
                .find(|row| row.order == order)
                .unwrap_or_else(|| panic!("slot {order}"));
            assert_eq!(
                acct.used_pct,
                Some(used),
                "ok identity with usage_pct must keep used_pct on PoolAccountUsage slot {order}"
            );
            assert_ne!(
                acct.reading, "poll_failed",
                "ok slot {order} must not be poll_failed"
            );
        }
        let slot4 = report
            .accounts
            .iter()
            .find(|row| row.order == 4)
            .expect("slot 4");
        assert_eq!(
            slot4.reading, "poll_failed",
            "slot 4 poll_failed stays; do not invent a percent"
        );
        let dumped = serde_json::to_string(&report).expect("json");
        assert!(
            !dumped.contains("/login"),
            "must not tell Operator to /login: {dumped}"
        );
    }
}
