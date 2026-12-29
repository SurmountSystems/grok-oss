//! Wave 1 inventory: FORK.md What Grok OSS adds lists the nine Surmount
//! fork decisions as distinctive phrases.

const FORK: &str = include_str!("../../../../FORK.md");

const WAVE1_PHRASES: &[&str] = &[
    "pooled SuperGrok 402 failover",
    "project-root `.grok/` refuse",
    "`/limits` Personal/Business tabs",
    "CARGO_PROFILE_RELEASE_STRIP",
    "tab-scoped bus quit",
    "newly added pool account polling",
    "reasoning-stall watchdog",
    "[L1]",
    "capitalized `Approve` `Comment` `Revise` `Exit`",
];

/// Live `fn` names quoted from the Wave 1 FORK.md bullets.
const WAVE1_FNS: &[&str] = &[
    "pooled_http_402_on_non_pool_key_fails_over_to_healthy_pool_slot",
    "apply_limits_pins_to_sampler_config",
    "failover_skips_a_slot_another_session_marked_unhealthy",
    "refuse_write_if_workspace_dot_grok",
    "try_parse_workspace_dot_grok_refuse",
    "open_limits_card_shows_personal_and_business_tabs_with_limits_and_credits_sections",
    "business_overview_shows_pace_line_elapsed_percent_and_20_cell_tick",
    "pool_seat_bars_align_with_active_marker_and_trailing_current",
    "limits_modal_height_fits_content_on_a_tall_terminal",
    "grok_oss_remote_skips_check_and_uses_full_remote_codegen",
    "cargo_artifacts_remote_and_grok_oss_remote_share_fingerprint_profile_env",
    "bus_quit_with_two_tabs_closes_only_the_addressed_tab",
    "handle_socket_act_refuses_new_fork_resume_over_bus_type",
    "bus_type_submit_refuses_when_sibling_workspace_has_live_turn",
    "bus_cancel_kills_named_child_through_l1_socket",
    "look_frame_round_trips_with_and_without_started_at",
    "encode_look_frame",
    "newly_added_pool_account_is_polled_and_shown_while_snapshot_is_fresh",
    "unpolled_account_poll_path_and_last_attempt_write_log_failures",
    "last_poll_attempt_recorded_when_snapshot_save_fails",
    "auto_compact_threshold_default_is_80_percent",
    "reasoning_stall_does_not_nudge_or_kill_while_a_tool_is_running",
    "reasoning_stall_after_nudge_a_later_tool_call_does_not_reset_the_kill_clock",
    "top_level_session_header_shows_l1",
    "plan_panel_idle_ctas_are_capitalized_buttons_without_pipes",
    "plan_panel_idle_ctas_do_not_include_clarify",
];

#[test]
fn fork_md_lists_wave1_surmount_divergence_inventory() {
    let missing_phrases: Vec<&str> = WAVE1_PHRASES
        .iter()
        .copied()
        .filter(|needle| !FORK.contains(needle))
        .collect();
    assert!(
        missing_phrases.is_empty(),
        "FORK.md What Grok OSS adds is missing distinctive Wave 1 phrases:\n{}",
        missing_phrases.join("\n")
    );
    let missing_fns: Vec<&str> = WAVE1_FNS
        .iter()
        .copied()
        .filter(|needle| !FORK.contains(needle))
        .collect();
    assert!(
        missing_fns.is_empty(),
        "FORK.md What Grok OSS adds is missing live Wave 1 fn names:\n{}",
        missing_fns.join("\n")
    );
}
