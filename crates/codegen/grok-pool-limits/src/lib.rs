//! ACP-free SuperGrok pool schema, limits pins, snapshot document, poll history,
//! plan detection, unproven-debit guard, and multi-meter identity ranking.

#![deny(clippy::indexing_slicing)]

pub mod detected_plan;
pub mod pins;
pub mod poll_history;
pub mod pool_schema;
pub mod rank;
pub mod snapshot;
pub mod unproven_guard;

pub use detected_plan::detect_plan;
pub use pins::{
    LIMITS_PINS_FILE, LimitsPins, MeterSource, StaySupergrokApply, limits_pins_path,
    load_limits_pins, load_limits_pins_under, save_limits_pins, save_limits_pins_under,
};
pub use poll_history::{
    DEFAULT_MIN_POLLS, DEFAULT_MIN_WINDOW, DURABLE_SUBDIR, FlatPollEvidence,
    IncludedPollHistoryStore, IncludedPollSample, clear_included_poll_history,
    clear_process_included_poll_history_only, flat_poll_evidence_for_samples,
    flat_poll_evidence_from_history, flat_poll_evidence_from_history_with,
    flat_poll_unproven_debit_from_history, flat_poll_unproven_debit_from_history_with,
    included_debit_unproven, included_poll_history_for, recent_flat_candidate_window,
    record_included_poll_now, record_included_poll_sample,
};
pub use pool_schema::{
    DEFAULT_LIMIT_WAIT, POOL_FILE_NAME, PoolSignIn, PoolSlot, pool_pairing_url, pool_refresh_url,
    pool_secret_url,
};
pub use rank::{
    AutoCredentialOrder, AutoSupergrokOrder, CombinedIncludedRemaining, IncludedBillingFields,
    IncludedPoolReading, PickSupergrokForAuto, ScopedPoolReading, SupergrokAccountRole,
    SupergrokIdentityHeadroom, SupergrokIdentityPin, SupergrokPrincipalSlot,
    SupergrokPrincipalSlotInput, SupergrokSessionCandidate, TEAM_PRINCIPAL_TYPE,
    apply_included_billing_to_headroom, chrome_included_usage_from_combined,
    combined_included_remaining, combined_scoped_included_remaining,
    enrich_candidates_with_included_billing, has_positive_supergrok_dollar_credits,
    included_remaining_from_usage_pct, list_supergrok_principal_slots,
    order_credentials_for_preferred_auto_with_pin_and_auth_filter,
    order_live_supergrok_for_auto_with_pin_and_auth_filter, pick_supergrok_identity_for_auto,
    pick_supergrok_identity_for_auto_with_pin, principal_limits_label, reset_at_from_period_end,
    role_from_session_fields, role_label, role_settles_as_team_oauth,
    session_bearer_should_align_to_ranked_free_period_primary, usage_pct_has_included_headroom,
};
pub use snapshot::{
    LOCK_FILE_NAME, LimitsSnapshotDocument, LimitsSnapshotIdentity, LimitsSnapshotManagement,
    LimitsSnapshotMode, LimitsSnapshotRole, POLL_OUTCOME_AUTH, POLL_OUTCOME_NETWORK,
    POLL_OUTCOME_NEVER, POLL_OUTCOME_OK, POLL_OUTCOME_OTHER, POLL_OUTCOME_REAUTH,
    PoolSnapshotAccount, SNAPSHOT_FILE_NAME, SNAPSHOT_LOCK_FILE_NAME, SNAPSHOT_SCHEMA_VERSION,
    SNAPSHOT_TTL, SNAPSHOT_TTL_SECS, copy_matching_unified_included_percent, now_unix_ms,
    read_limits_snapshot_file, read_snapshot_at, shared_limits_snapshot_disabled,
    snapshot_is_stale, snapshot_json_contains_secrets, snapshot_paths, write_limits_snapshot_file,
    write_snapshot_atomic,
};
pub use unproven_guard::{
    ALLOW_SPEND_WHEN_FREE_PERIOD_DEBIT_UNPROVEN_ENV, FreePeriodHeadroomEvidence,
    free_period_headroom_from_usage_readings, free_period_unproven_spend_block_message,
    should_block_spend_when_free_period_debit_unproven,
};
