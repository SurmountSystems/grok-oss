//! 60-minute AUTO 95/98 defer after a successful compact.
//!
//! Hard overflow (`estimated_total > context_window`) does not consult this
//! gate. Stamp [`AutoCompactRegrowthGap::stamp_success`] on successful compact
//! completion (after occupancy reseed), not on compact start.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// AUTO 95/98 must not retrigger inside this window after a successful compact.
pub(crate) const AUTO_COMPACT_REGROWTH_GAP: Duration = Duration::from_secs(60 * 60);

/// Last successful compact Instant plus the one-shot defer notice.
#[derive(Default)]
pub(crate) struct AutoCompactRegrowthGap {
    last_success_at: Cell<Option<Instant>>,
    defer_notice_emitted: AtomicBool,
}

impl AutoCompactRegrowthGap {
    /// Record a successful compact that reseeds occupancy.
    pub(crate) fn stamp_success(&self) {
        self.last_success_at.set(Some(Instant::now()));
        self.defer_notice_emitted.store(false, Ordering::Relaxed);
    }

    pub(crate) fn has_stamp(&self) -> bool {
        self.last_success_at.get().is_some()
    }

    /// True when a successful compact Instant is still inside the 60-minute gap.
    pub(crate) fn is_inside(&self) -> bool {
        self.last_success_at
            .get()
            .is_some_and(|at| at.elapsed() < AUTO_COMPACT_REGROWTH_GAP)
    }

    /// True when this is the first AUTO defer in the current gap.
    pub(crate) fn take_defer_notice(&self) -> bool {
        !self.defer_notice_emitted.swap(true, Ordering::Relaxed)
    }
}
