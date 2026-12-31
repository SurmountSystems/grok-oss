//! Pure decision logic for unproven free-period debit honesty and opt-in block.

use crate::rank::usage_pct_has_included_headroom;

/// Env override for allow-spend under unproven free SuperGrok period debit.
pub const ALLOW_SPEND_WHEN_FREE_PERIOD_DEBIT_UNPROVEN_ENV: &str =
    "GROK_ALLOW_SPEND_WHEN_FREE_PERIOD_DEBIT_UNPROVEN";

/// User-facing block copy when opt-in hard block is on.
pub fn free_period_unproven_spend_block_message() -> &'static str {
    "Blocked: included SuperGrok period limits are not debiting (flat poll) while still below 100% used. SuperGrok session traffic can still move team Grok Build / OAuth settlement dollars and SuperGrok dollar credits. Hard block is on because [auth] allow_spend_when_free_period_debit_unproven = false (or env GROK_ALLOW_SPEND_WHEN_FREE_PERIOD_DEBIT_UNPROVEN=0). Set that key to true (or unset the env) to allow turns under unproven included SuperGrok period debit. Run grok limits / multipoll; file the C4 xAI ticket if included SuperGrok period limits never step."
}

/// Pure decision: whether to block a sampler turn.
pub fn should_block_spend_when_free_period_debit_unproven(
    allow_spend_when_unproven: bool,
    preferred_is_console: bool,
    free_period_usage_known: bool,
    free_period_has_headroom: bool,
    flat_poll_unproven: bool,
) -> bool {
    if allow_spend_when_unproven {
        return false;
    }
    if preferred_is_console {
        return false;
    }
    if !flat_poll_unproven {
        return false;
    }
    free_period_usage_known && free_period_has_headroom
}

/// Headroom snapshot for the pure guard (from billing cache and/or poll history).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FreePeriodHeadroomEvidence {
    /// At least one principal has a known free SuperGrok period used %.
    pub usage_known: bool,
    /// Any known principal still has free SuperGrok period room (used < 100%).
    pub has_headroom: bool,
}

/// Pure: combine optional billing usage readings into headroom evidence.
pub fn free_period_headroom_from_usage_readings(
    usage_pcts: &[Option<f64>],
) -> FreePeriodHeadroomEvidence {
    let mut usage_known = false;
    let mut has_headroom = false;
    for pct in usage_pcts {
        if pct.is_some() {
            usage_known = true;
        }
        if usage_pct_has_included_headroom(*pct) {
            has_headroom = true;
        }
    }
    FreePeriodHeadroomEvidence {
        usage_known,
        has_headroom,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_blocks_only_when_opt_in_disabled_and_unproven_with_known_headroom() {
        assert!(!should_block_spend_when_free_period_debit_unproven(
            true, false, true, true, true
        ));
        assert!(!should_block_spend_when_free_period_debit_unproven(
            false, true, true, true, true
        ));
        assert!(!should_block_spend_when_free_period_debit_unproven(
            false, false, false, false, true
        ));
        assert!(should_block_spend_when_free_period_debit_unproven(
            false, false, true, true, true
        ));
    }
}
