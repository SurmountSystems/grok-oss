//! Omitted ok SuperGrok included percent is 0% used, not a sibling copy.
//!
//! SuperGrok is paid. grok-oss limits is a client printout, not xAI billing truth.
//! Matching `period_end` is not proof the accounts share a pool.

use super::limits_snapshot_hub::{LimitsSnapshotDocument, POLL_OUTCOME_OK};

/// In-memory printout only. Do not write the snapshot here.
///
/// Ok rows that omitted `usage_pct` are 0% used. Do not copy a sibling percent onto that row.
/// Failed polls stay `failed_pool_row` with no percent.
pub fn copy_matching_unified_included_percent(doc: &mut LimitsSnapshotDocument) {
    for row in &mut doc.identities {
        if row.poll_outcome == POLL_OUTCOME_OK && row.usage_pct.is_none() {
            row.usage_pct = Some(0.0);
        }
    }
}
