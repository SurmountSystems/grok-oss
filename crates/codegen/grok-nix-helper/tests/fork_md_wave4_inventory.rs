//! Wave 4 inventory: FORK.md Product lists GitHub #360, GitHub #361, and
//! the surmount-2 Nix GC pin, with the frozen named tests.

const FORK: &str = include_str!("../../../../FORK.md");

const WAVE4_PHRASES: &[&str] = &[
    "Main L1 turn silent reasoning stall ends before sixteen minutes (GitHub #360)",
    "worktree_seed tests write post-checkout hooks only under the fixture clone (GitHub #361)",
    "surmount-2 `grok-oss-remote` is pinned at `/home/nixbuilder/grok-oss-gcroots/grok-oss-remote` until manual `gc-remote`",
];

/// Live `fn` names quoted from the Wave 4 FORK.md Product bullets.
const WAVE4_FNS: &[&str] = &[
    "main_turn_reasoning_stall_after_pool_server_errors_and_401_reauth_ends_before_sixteen_minutes",
    "install_post_checkout_hook_never_writes_to_global_hooks_path",
    "install_pins_remote_gc_root_on_builder",
    "gc_remote_is_manual_post_merge_recipe",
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
fn fork_md_lists_wave4_completed_inventory() {
    let product = product_section(FORK);
    let missing_phrases: Vec<&str> = WAVE4_PHRASES
        .iter()
        .copied()
        .filter(|needle| !product.contains(needle))
        .collect();
    assert!(
        missing_phrases.is_empty(),
        "FORK.md Product still lacks the Wave 4 decision phrases:\n{}",
        missing_phrases.join("\n")
    );
    let missing_fns: Vec<&str> = WAVE4_FNS
        .iter()
        .copied()
        .filter(|needle| !product.contains(needle))
        .collect();
    assert!(
        missing_fns.is_empty(),
        "FORK.md Product still lacks the frozen Wave 4 test names:\n{}",
        missing_fns.join("\n")
    );
}
