//! Packed `<rules>` block byte-budget gate.
//!
//! The first user message injects workspace and user rule files verbatim. A
//! 251 KB pack was 43% of a 200k sampling window. Warn once with the byte
//! count when the packed block exceeds [`RULES_BLOCK_BUDGET_BYTES`]. Do not
//! truncate the block.

use std::sync::atomic::{AtomicBool, Ordering};

/// Soft ceiling for the packed `<rules>` block (64 KiB). Over-budget packs
/// still inject in full; the warning fires once per process.
pub const RULES_BLOCK_BUDGET_BYTES: usize = 64 * 1024;

static RULES_BLOCK_OVER_BUDGET_WARNED: AtomicBool = AtomicBool::new(false);

/// Warning text that includes the packed byte count.
pub fn rules_block_over_budget_message(byte_count: usize) -> String {
    format!("rules block over budget: {byte_count} bytes (budget {RULES_BLOCK_BUDGET_BYTES})")
}

/// Warn at most once when `block` is over [`RULES_BLOCK_BUDGET_BYTES`].
/// Returns the byte count on the first over-budget observation.
pub fn warn_rules_block_if_over_budget(block: &str) -> Option<usize> {
    warn_rules_block_if_over_budget_with(&RULES_BLOCK_OVER_BUDGET_WARNED, block)
}

/// Testable once-gate. Same contract as [`warn_rules_block_if_over_budget`].
pub fn warn_rules_block_if_over_budget_with(warned: &AtomicBool, block: &str) -> Option<usize> {
    let byte_count = block.len();
    if byte_count <= RULES_BLOCK_BUDGET_BYTES {
        return None;
    }
    if warned.swap(true, Ordering::Relaxed) {
        return None;
    }
    let message = rules_block_over_budget_message(byte_count);
    tracing::warn!("{message}");
    Some(byte_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::user_message::{RuleEntry, format_rules_section};

    #[test]
    fn rules_block_over_budget_warns_once_with_byte_count() {
        let warned = AtomicBool::new(false);
        let content = "R".repeat(RULES_BLOCK_BUDGET_BYTES);
        let block = format_rules_section(
            &[RuleEntry {
                path: "/repo/AGENTS.md".into(),
                content,
            }],
            &[],
        )
        .expect("over-budget workspace rules must still pack");
        let byte_count = block.len();
        assert!(
            byte_count > RULES_BLOCK_BUDGET_BYTES,
            "fixture must exceed the rules-block budget: {byte_count}"
        );

        let first = warn_rules_block_if_over_budget_with(&warned, &block);
        assert_eq!(
            first,
            Some(byte_count),
            "first over-budget pack must warn with the byte count"
        );
        let message = rules_block_over_budget_message(byte_count);
        assert!(
            message.contains(&byte_count.to_string()),
            "warning must include the byte count: {message}"
        );
        assert!(
            message.contains("rules block over budget"),
            "warning must name the rules block: {message}"
        );

        let second = warn_rules_block_if_over_budget_with(&warned, &block);
        assert_eq!(second, None, "over-budget warning must fire once");

        let under = format_rules_section(
            &[RuleEntry {
                path: "/repo/AGENTS.md".into(),
                content: "tiny".into(),
            }],
            &[],
        )
        .expect("under-budget rules must pack");
        assert!(under.len() <= RULES_BLOCK_BUDGET_BYTES);
        assert_eq!(
            warn_rules_block_if_over_budget_with(&AtomicBool::new(false), &under),
            None,
            "under-budget pack must not warn"
        );
    }
}
