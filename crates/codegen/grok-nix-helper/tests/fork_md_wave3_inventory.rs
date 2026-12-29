//! Wave 3 inventory: FORK.md Product lists the GitHub #111 in-process
//! search decision and the three frozen sidecar-rg tests.

const FORK: &str = include_str!("../../../../FORK.md");

const WAVE3_PHRASES: &[&str] = &[
    "In-process search via the `grep` and `ignore` crates, not a sidecar `rg` process and not `cargo install ripgrep`",
    "(GitHub #111)",
    "Surmount chose this so grok-oss search keeps working when no `rg` binary is on PATH",
    "`just install` does not cargo-install ripgrep",
];

/// Live `fn` names quoted from the Wave 3 FORK.md Product bullet.
const WAVE3_FNS: &[&str] = &[
    "prepare_grep_without_offer_does_not_spawn_sidecar_rg",
    "glob_lists_files_without_sidecar_rg",
    "grep_files_search_without_sidecar_rg",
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
fn fork_md_lists_wave3_embedded_ripgrep_inventory() {
    let product = product_section(FORK);
    let missing_phrases: Vec<&str> = WAVE3_PHRASES
        .iter()
        .copied()
        .filter(|needle| !product.contains(needle))
        .collect();
    assert!(
        missing_phrases.is_empty(),
        "FORK.md Product still lacks the Wave 3 decision phrases:\n{}",
        missing_phrases.join("\n")
    );
    let missing_fns: Vec<&str> = WAVE3_FNS
        .iter()
        .copied()
        .filter(|needle| !product.contains(needle))
        .collect();
    assert!(
        missing_fns.is_empty(),
        "FORK.md Product still lacks the three frozen test names:\n{}",
        missing_fns.join("\n")
    );
}
