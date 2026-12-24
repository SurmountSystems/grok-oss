//! Copy a matching unified SuperGrok included percent onto sibling snapshot rows.
//!
//! SuperGrok is paid. grok-oss limits is a client printout, not xAI billing truth.
//! Matching `period_end` is not proof the accounts share a pool.

use super::limits_snapshot_hub::{LimitsSnapshotDocument, LimitsSnapshotIdentity, POLL_OUTCOME_OK};

/// Copy a finite included percent from a matching unified sibling onto `ok` rows that omit it.
///
/// Source: `poll_outcome` ok, finite `usage_pct`, unified billing. Dest: `poll_outcome` ok,
/// `usage_pct` None, unified billing, same `period_end`, same `dollar_credits_cents`,
/// different `identity_id`. Two disagreeing source percents copy none. Never invents 0%.
/// Never copies onto `reauth` / `auth` / `network` / `other`. Does not set a shared-pool flag.
pub fn copy_matching_unified_included_percent(doc: &mut LimitsSnapshotDocument) {
    let percents: Vec<Option<f64>> = doc
        .identities
        .iter()
        .map(|dest| {
            if is_unified_ok_dest(dest) {
                matching_source_percent(dest, &doc.identities)
            } else {
                None
            }
        })
        .collect();
    for (row, pct) in doc.identities.iter_mut().zip(percents) {
        if let Some(pct) = pct {
            row.usage_pct = Some(pct);
        }
    }
}

fn is_unified_ok_dest(row: &LimitsSnapshotIdentity) -> bool {
    row.poll_outcome == POLL_OUTCOME_OK
        && row.usage_pct.is_none()
        && row.is_unified_billing_user == Some(true)
}

fn is_unified_ok_source(row: &LimitsSnapshotIdentity) -> bool {
    row.poll_outcome == POLL_OUTCOME_OK
        && row.usage_pct.is_some_and(f64::is_finite)
        && row.is_unified_billing_user == Some(true)
}

fn matching_source_percent(
    dest: &LimitsSnapshotIdentity,
    identities: &[LimitsSnapshotIdentity],
) -> Option<f64> {
    let dest_end = dest.period_end.as_deref()?;
    let dest_cents = dest.dollar_credits_cents?;
    let mut found: Option<f64> = None;
    for src in identities {
        if src.identity_id == dest.identity_id || !is_unified_ok_source(src) {
            continue;
        }
        let Some(src_end) = src.period_end.as_deref() else {
            continue;
        };
        let Some(src_cents) = src.dollar_credits_cents else {
            continue;
        };
        if src_end != dest_end || src_cents != dest_cents {
            continue;
        }
        let Some(pct) = src.usage_pct.filter(|value| value.is_finite()) else {
            continue;
        };
        match found {
            None => found = Some(pct),
            Some(prev) if prev != pct => return None,
            Some(_) => {}
        }
    }
    found
}
