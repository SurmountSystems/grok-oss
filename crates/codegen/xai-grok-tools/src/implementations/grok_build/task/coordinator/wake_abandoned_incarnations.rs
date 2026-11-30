//! Abandoned-incarnation pair-permit release after restore already put the prior Completed back.
//!
//! `finish_child` with no live child is runner-return for that id: the
//! uncommitted wake incarnation is gone. Its pair permits must not keep
//! counting, and `live_run_ids` must drop so a granted re-wake can occupy
//! `pending`. The same helper also runs on the live `start_child` path
//! before the three-begin quota checkpoint (`agent_targets_tests.rs:594`
//! requires `[3]`). That live call must not restore or complete current
//! (those `pairs.remove` the live mint). `begin_wake_incarnation` has
//! already parked the prior Completed key in `displaced_incarnations`.
//! The `completed` exit of `abandoned_incarnations_release_their_pair_permits`
//! admits two messages onto that prior key and finishes without settling
//! them. Promotion `activate_wake_incarnation` only runs on `Started` with
//! `defer_admission` false; this re-wake stays `pending`, so displaced
//! pairs still counted (`[2]` beside the live re-wake `[4]` at 629).
//! `activate_wake_incarnation` here `pairs.remove`s displaced and keeps
//! current. Already-gone restore's None arm (no displaced Completed key)
//! push-backs current and does not `pairs.remove`. `complete_target_incarnation`
//! then abandons that leftover mint and keeps the identity so the granted
//! re-wake can mint. Ordinary Ok still `begin_terminalization` (20:35).
//! Failed-wake hold stays the 18:00 three-set until runner-return. This
//! module does not send every completed run through restore (19:54 hang).

use super::SubagentCoordinator;
use crate::implementations::grok_build::task::coordinator_state::ChildRunner;

impl<R: ChildRunner> SubagentCoordinator<R> {
    /// Live wake: abandon displaced completed pairs, push back current so
    /// live permits stay. Already-gone: restore, abandon leftover current
    /// pairs, push the identity back, drop live-run occupancy so a later
    /// granted re-wake can park.
    pub(super) fn release_abandoned_incarnation_pair_permits(&mut self, id: &str) {
        self.uncommitted_deferred_wakes.remove(id);
        // Live `start_child` of a wake already minted current and parked the
        // prior in `displaced_incarnations`. `restore_completed_incarnation`
        // or `complete_target_incarnation` would `pairs.remove` that mint
        // and leave quota `[2]` at 594. `activate_wake_incarnation` drops
        // only displaced. Line 629 expects `vec![MAX_SENDER_TARGET_IN_FLIGHT]`
        // (`[4]`), not leftover `[2, 4]`.
        if self.pending.contains_key(id) || self.active.contains_key(id) {
            self.activate_wake_incarnation(id);
            self.push_back_taken_target_incarnation(id);
            return;
        }
        // `restore_completed_incarnation` None arm used to
        // `target_incarnations.remove(id)` and `abandon` without insert.
        // That take never pushed the key back. Restore now pushes it.
        self.restore_completed_incarnation(id);
        // None arm does not `pairs.remove`. The uncommitted wake mint then
        // stays in `pair_in_flight_counts` as `[2]` next to the live re-wake
        // `[4]`. Abandon current pairs; `complete_target_incarnation` keeps
        // the identity (`get`, not `remove`). Push that key back.
        self.complete_target_incarnation(id);
        self.push_back_taken_target_incarnation(id);
        self.drop_live_run_id(id);
    }
}
