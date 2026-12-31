//! Wave 5 inventory: FORK.md Product lists nested HTTP 500 retry and
//! Isolated Preview unique descriptive ULID markdown under workspace
//! `docs/features/`, with the live named tests.

const FORK: &str = include_str!("../../../../FORK.md");

const WAVE5_PHRASES: &[&str] = &[
    "Isolated Preview `/plan --soft` saves model-drafted Isolated Preview plans as unique descriptive ULID markdown files under workspace `docs/features/` (GitHub #163)",
    "A nested specialist that hits one HTTP 500 after an earlier tool call resends that failed request, writes the later edit once, and finishes the nested turn (GitHub #142)",
];

/// Live `fn` names quoted from the Wave 5 FORK.md Product bullets.
const WAVE5_FNS: &[&str] = &[
    "nested_specialist_http_500_after_an_earlier_tool_call_retries_and_the_nested_edit_lands",
    "soft_plan_writes_unique_descriptive_ulid_markdown_under_docs_features",
];

fn product_section(src: &str) -> &str {
    const HEAD: &str = "### Product\n";
    let start = src.find(HEAD).expect("FORK.md contains ### Product");
    let rest = src
        .get(start + HEAD.len()..)
        .expect("Product heading is not a slice end");
    match rest.find("\n### ") {
        Some(end) => rest.get(..end).expect("Product section end is in range"),
        None => rest,
    }
}

#[test]
fn fork_md_lists_wave5_completed_inventory() {
    let product = product_section(FORK);
    let missing_phrases: Vec<&str> = WAVE5_PHRASES
        .iter()
        .copied()
        .filter(|needle| !product.contains(needle))
        .collect();
    assert!(
        missing_phrases.is_empty(),
        "FORK.md Product still lacks the Wave 5 decision phrases:\n{}",
        missing_phrases.join("\n")
    );
    let missing_fns: Vec<&str> = WAVE5_FNS
        .iter()
        .copied()
        .filter(|needle| !product.contains(needle))
        .collect();
    assert!(
        missing_fns.is_empty(),
        "FORK.md Product still lacks the frozen Wave 5 test names:\n{}",
        missing_fns.join("\n")
    );
}
