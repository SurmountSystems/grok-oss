//! Live SuperGrok identity for the pool usage printout.

use std::path::Path;
use std::time::Duration;

use jiff::Timestamp;

/// Identity id that is live for this session's pool usage printout.
///
/// Pooled: least used with headroom first, unknown usage next, used-up last
/// (`order_pool_slots_by_headroom`). Single-login:
/// [`crate::auth::active_supergrok_identity_id`].
pub(crate) fn live_identity_id(
    grok_home: &Path,
    now: Timestamp,
    usable: &[xai_grok_login::PoolSlot],
    pooled: bool,
) -> Option<String> {
    let _ = now;
    if pooled {
        let used = pool_used_pct_from_snapshot(grok_home);
        crate::auth::limits_pins::order_pool_slots_by_headroom(
            usable.to_vec(),
            |slot| slot.user_id.as_str(),
            &used,
        )
        .into_iter()
        .next()
        .map(|slot| slot.user_id)
    } else {
        crate::auth::active_supergrok_identity_id(grok_home)
    }
}

/// used_pct per pool user id from the leader's limits snapshot (no network).
fn pool_used_pct_from_snapshot(home: &Path) -> std::collections::HashMap<String, f64> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::{
        LimitsSnapshotDocument, LimitsSnapshotIdentity, POLL_OUTCOME_OK, write_limits_snapshot_file,
    };
    use std::path::Path;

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

    fn identity(id: &str, used: Option<f64>) -> LimitsSnapshotIdentity {
        LimitsSnapshotIdentity {
            identity_id: id.into(),
            usage_pct: used,
            period_end: None,
            period_type: Some("USAGE_PERIOD_TYPE_WEEKLY".into()),
            dollar_credits_cents: None,
            grok_build_usage_pct: None,
            is_unified_billing_user: None,
            poll_outcome: if used.is_some() {
                POLL_OUTCOME_OK.into()
            } else {
                String::new()
            },
        }
    }

    fn write_snap(home: &Path, identities: Vec<LimitsSnapshotIdentity>) {
        let mut doc = LimitsSnapshotDocument::empty(1);
        doc.identities = identities;
        write_limits_snapshot_file(home, &doc).expect("snapshot");
    }

    /// Grok OSS: pooled live identity is the least-used slot that still has
    /// headroom, not the first stored-order unused slot.
    #[test]
    fn live_identity_id_prefers_least_used_headroom_slot() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("a@example.com", "slot-high", 1),
                ("b@example.com", "slot-least", 2),
                ("c@example.com", "slot-unknown", 3),
                ("d@example.com", "slot-full", 4),
            ],
        );
        write_snap(
            home.path(),
            vec![
                identity("slot-high", Some(80.0)),
                identity("slot-least", Some(10.0)),
                identity("slot-unknown", None),
                identity("slot-full", Some(100.0)),
            ],
        );
        let usable = xai_grok_login::SuperGrokPool::open(home.path())
            .load_slots()
            .expect("slots");
        let live = live_identity_id(home.path(), Timestamp::now(), &usable, true);
        assert_eq!(
            live.as_deref(),
            Some("slot-least"),
            "least used with headroom must be live, not stored-order first"
        );
    }

    /// Grok OSS: pooled live identity must not follow pick_failover stored
    /// order when a later slot has more headroom.
    #[test]
    fn live_identity_id_does_not_use_pick_failover_order() {
        let home = tempfile::TempDir::new().expect("temp");
        write_pool(
            home.path(),
            &[
                ("first@example.com", "pool-first", 1),
                ("least@example.com", "pool-least", 2),
            ],
        );
        write_snap(
            home.path(),
            vec![
                identity("pool-first", Some(90.0)),
                identity("pool-least", Some(20.0)),
            ],
        );
        let pool = xai_grok_login::SuperGrokPool::open(home.path());
        let usable = pool.load_slots().expect("slots");
        let now = Timestamp::now();
        let failover = pool
            .pick_failover(&[], now, |_| Duration::ZERO)
            .ok()
            .map(|loaded| loaded.slot.user_id)
            .or_else(|| usable.first().map(|slot| slot.user_id.clone()));
        assert_eq!(
            failover.as_deref(),
            Some("pool-first"),
            "pick_failover stays on stored-order first unused"
        );
        let live = live_identity_id(home.path(), now, &usable, true);
        assert_eq!(live.as_deref(), Some("pool-least"));
        assert_ne!(
            live, failover,
            "live identity must not use pick_failover order"
        );
    }
}
