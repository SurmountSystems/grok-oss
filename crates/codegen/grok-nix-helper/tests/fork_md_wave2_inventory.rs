//! Wave 2 inventory: FORK.md Product bullet 7 claims only the cited
//! watchdog and threshold tests, and lists the Wave 2 Surmount decisions.

const FORK: &str = include_str!("../../../../FORK.md");

const BULLET_7_FNS: &[&str] = &[
    "auto_compact_threshold_default_is_80_percent",
    "reasoning_stall_does_not_nudge_or_kill_while_a_tool_is_running",
    "reasoning_stall_after_nudge_a_later_tool_call_does_not_reset_the_kill_clock",
];

const WAVE2_PHRASES: &[&str] = &[
    "Isolated Preview `/plan --soft` plans the requested work",
    "Isolated Preview is a plan of the named feature",
    "`This diverges from upstream xAI` comments are labeled Grok OSS",
    "because-reason already written stays",
];

/// Live `fn` names quoted from the Wave 2 FORK.md decision bullets.
const WAVE2_FNS: &[&str] = &[
    "soft_plan_for_a_dark_theme_toggle_plans_that_work_and_does_not_repeat_the_canned_template",
    "named_diverges_from_upstream_comments_are_labeled_grok_oss",
];

fn product_section(src: &str) -> &str {
    const HEAD: &str = "### Product\n";
    let start = src.find(HEAD).expect("FORK.md contains ### Product");
    let rest = &src[start + HEAD.len()..];
    match rest.find("\n### ") {
        Some(end) => &rest[..end],
        None => rest,
    }
}

/// Product checklist items start at a line `- [`. Wrapped lines stay in that item.
fn product_checklist_items(section: &str) -> Vec<&str> {
    let mut starts = Vec::new();
    if section.starts_with("- [") {
        starts.push(0);
    }
    let mut search = 0;
    while let Some(rel) = section[search..].find("\n- [") {
        starts.push(search + rel + 1);
        search += rel + 1;
    }
    starts
        .iter()
        .enumerate()
        .map(|(i, start)| {
            let end = starts.get(i + 1).copied().unwrap_or(section.len());
            &section[*start..end]
        })
        .collect()
}

fn product_bullet_citing_bullet_7_fns() -> &'static str {
    let product = product_section(FORK);
    let hits: Vec<&str> = product_checklist_items(product)
        .into_iter()
        .filter(|item| BULLET_7_FNS.iter().all(|fn_name| item.contains(fn_name)))
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "FORK.md Product must have exactly one bullet that cites all three watchdog and threshold fn names; found {}",
        hits.len()
    );
    hits[0]
}

#[test]
fn fork_md_bullet_7_claims_only_what_cited_tests_prove() {
    let bullet = product_bullet_citing_bullet_7_fns();
    assert!(
        !bullet.contains("shrinking compaction retry"),
        "Product bullet that cites auto_compact_threshold_default_is_80_percent, reasoning_stall_does_not_nudge_or_kill_while_a_tool_is_running, and reasoning_stall_after_nudge_a_later_tool_call_does_not_reset_the_kill_clock must not claim shrinking compaction retry:\n{bullet}"
    );
    assert!(
        bullet.contains("reasoning-stall watchdog"),
        "that Product bullet must still name the reasoning-stall watchdog:\n{bullet}"
    );
    assert!(
        bullet.contains("80% auto-compact threshold"),
        "that Product bullet must still name the 80% auto-compact threshold:\n{bullet}"
    );
}

#[test]
fn fork_md_lists_wave2_surmount_divergence_inventory() {
    let missing_phrases: Vec<&str> = WAVE2_PHRASES
        .iter()
        .copied()
        .filter(|needle| !FORK.contains(needle))
        .collect();
    assert!(
        missing_phrases.is_empty(),
        "FORK.md What Grok OSS adds is missing distinctive Wave 2 phrases:\n{}",
        missing_phrases.join("\n")
    );
    let missing_fns: Vec<&str> = WAVE2_FNS
        .iter()
        .copied()
        .filter(|needle| !FORK.contains(needle))
        .collect();
    assert!(
        missing_fns.is_empty(),
        "FORK.md What Grok OSS adds is missing live Wave 2 fn names:\n{}",
        missing_fns.join("\n")
    );
}
