# Upstream regression filters

**Role:** durable catalog of cargo (and shell) filters that harden Surmount
fork contracts against xAI **import** / **put-history** / **join**.
**Not D0 residual.** RESIDUAL § *Validate honesty* may demote; this file +
[`FORK.md`](../../FORK.md) § *Upstream regression filters* keep the commands.

**Authority for path restore:** `grok-nix-helper import-upstream-export` (`FORK_PATHS`)
+ `grok-nix-helper assert-process-pins`.
**Authority for product seams inside `xai-grok-*`:** cherry-picks on onto +
**these tests** (assert does not run them).

---

## Why these tests exist

Import restores only listed paths. Shared crate trees and the pager user-guide
take the xAI base on import; onto re-applies product via cherry-pick and
conflict resolve. A silent drop of DOGE-as-default, titles-on, stuck-retry
clear, dual-auth hop, or shell-reserved slash names will **not** fail
`assert-process-pins`. Cargo filters below encode the Surmount contracts so
recon cannot ship a hollow tree without a red test.

| Layer | What survives how |
|-------|-------------------|
| Process docs / scripts / packaging | `FORK_PATHS` restore + assert (files only) |
| Seams inside `xai-grok-*` | Cherry-pick + **named cargo tests** (assert does not run them) |
| **Seven land classes** | CLI identity, `/settings` + unread config, grok-oss ledger `/spend`, DOGE/chrome paint, dual-auth hop after included SuperGrok period limits are full, last-session on start, product skills are not a Python runtime. A chrome-only pass is a failed land. |
| **Paint / dogfood** | After catalog: named `fn` still exist, then screenshot / draw list (rails, four idle plan CTAs, included SuperGrok period limits meter, titled composer white frame, SIGUSR1 after a failed install). Screenshots are an operator check, not the only check. |
| Host `~/.agents` / `~/.grok/AGENTS.md` | Outside the tree (untouched by import) |
| Shared user-guide | Conflict resolve on onto (not frozen wholesale). A guide with zero `/limits` hits is a failed land. |

---

## Process pin (shell, not cargo)

| Gate | How |
|------|-----|
| Process pins present | `grok-nix-helper assert-process-pins` or `just upstream-assert-process-pins` (+ optional `HEAD` / onto tip) |

Assert checks required files/dirs and light content sniffs (AGENTS coordinator
pin, FORK upstream words, README Grok OSS). It does **not** check DOGE default,
window-title contracts, CLI first-token identity, `/spend` ingest, `/settings`
rows, or residual filter names.

---

## Required land inventory (seven classes)

After put-history / onto / import / join, do not claim "Surmount seams
survived" until `just upstream-assert-process-pins` **and** the named tests
in this section exist and pass. `just check` cannot fail a deleted catalog
test. A chrome-only inventory is a failed land.

**Helper-green is a failed land.** Forbidden as proof:

| Lie | Why it stayed green after 1.0.3 |
|-----|----------------------------------|
| `--version` stdout contains substring `grok` | `grok 1.0.3 (…)` matches. First token must be `grok-oss`. |
| Catalog file exists / theme file exists | Theme file is not paint. |
| `grok_oss.db` schema v1 exists | Schema without `/spend` ingest writes `DoubleEntryReport::default()`. |
| `hide_header` serde default test | Field deserializes. `/settings` had no row and nothing read it. |
| Dual-auth rank helpers | Ranking is not `sampling_config` hop keys after included SuperGrok period limits are full. |
| Bundle cache still contains `memory.py` | Allowlisted intercept stubs are not a license to ship review helpers or invent new `.py`. |

`rg` each identifier below for a matching `fn` before cargo. Missing `fn` =
land failed. Do not delete a red catalog test to finish a compile mop.

### 1. CLI identity

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `client_identity::product_version_line_uses_grok_oss_not_bare_grok` | `--version` line first token is `grok-oss` (operator saw `grok 1.0.3`) |
| `xai-grok-pager` `client_identity::resume_session_command_uses_grok_oss` | Resume paste is `grok-oss --resume`, not `grok --resume` |
| `xai-grok-pager` `docs::user_guide_resume_and_version_examples_use_grok_oss` | User-guide `--version` / `--resume` examples use `grok-oss` |
| `xai-grok-pager` `docs::user_guide_operator_cli_examples_use_grok_oss` | User-guide leftover operator examples use `grok-oss`, not bare `grok login` / `grok sessions` |
| `xai-grok-pager` `client_identity::product_cli_name_is_grok_oss` | Product CLI name constant is `grok-oss` |
| `xai-grok-pager` `print_exit_resume_hint_writes_expected_lines` | Quit / relaunch hint uses `grok-oss --resume` |
| `xai-grok-pager` `welcome_badge_brands_grok_oss` | Welcome badge says **Grok OSS**, not leftover Grok Build |
| `xai-grok-pager` `hero_subtitle_brands_grok_oss` | Welcome hero thanks-line brands Grok OSS |
| `xai-grok-pager` `tutorial_list_title_brands_grok_oss` | Tutorial list title brands Grok OSS |
| `xai-grok-pager-bin` `--test version_without_tty` | No-TTY `--version` first token is `grok-oss` (`assert_version_ok`; not substring `grok`) |

```bash
cargo test -p xai-grok-pager --lib -- product_version_line_uses_grok_oss_not_bare_grok \
  resume_session_command_uses_grok_oss user_guide_resume_and_version_examples_use_grok_oss \
  user_guide_operator_cli_examples_use_grok_oss product_cli_name_is_grok_oss \
  print_exit_resume_hint_writes_expected_lines welcome_badge_brands_grok_oss \
  hero_subtitle_brands_grok_oss tutorial_list_title_brands_grok_oss
cargo test -p xai-grok-pager-bin --test version_without_tty
```

### 2. Config is a surface, not a field

A toml field that deserializes is not shipped if `/settings` has no row and
no runtime reader. Serde default tests are not this class.

| path::test | Contract |
|------------|----------|
| settings_e2e `hide_header_*` / `always_expand_thinking_*` / `scrub_ascii_punct_*` / `allow_worktree_*` / `bubble_copy_buttons_*` / `plan_approval_park_*` | `/settings` rows dispatch the typed setters (unread restack keys) |
| `xai-grok-pager` `settings::registry::theme_choices_include_doge_and_default_is_doge` | Theme picker includes DOGE; default is `doge` (not `groknight`) |
| `xai-grok-pager` `hide_header_zeroes_*` / `hide_header_zeros_*` | `hide_header` zeros status / welcome / dashboard chrome |
| `xai-grok-pager` `always_expand_thinking_keeps_blocks_expanded` | Always-expand thinking is read at paint |
| `xai-grok-pager` `always_expand_thinking_off_paints_collapsed_headers` | Off paints collapsed Thought-for headers, including while running |
| `xai-grok-pager` `always_expand_thinking_finish_overrides_sticky_collapsed` | Finish honors always-expand over session sticky |
| `xai-grok-pager` `always_expand_thinking_flip_rematerializes_stacked_thinking` | Settings flip rematerializes stacked thinking rows |
| `xai-grok-pager` `set_always_expand_thinking_refolds_live_thinking_in_parent_and_nested_overlay` | Parent and nested overlay thinking rematerialize live |
| `xai-grok-pager` `ctrl_t_expand_is_default_for_next_thinking_block` | Last Ctrl+T expand is the default for the next thought |
| `xai-grok-pager` `ctrl_t_collapse_is_default_for_next_thinking_block` | Last Ctrl+T collapse is the default for the next thought |
| `xai-grok-pager` `ctrl_t_expand_persists_always_expand_thinking` | Ctrl+T expand writes `[ui] always_expand_thinking` |
| `xai-grok-pager` `ctrl_t_collapse_persists_always_expand_thinking_off` | Ctrl+T collapse writes `[ui] always_expand_thinking = false` |
| `xai-grok-pager` `ctrl_t_turns_always_expand_thinking_off_and_collapses` | Ctrl+T can turn always-expand off |
| `xai-grok-pager` `apply_always_expand_thinking_flip_leaves_aborted_collapsed` | Aborted thinking stays collapsed when always-expand turns on |
| `xai-grok-pager-render` `prime_applies_always_expand_thinking_from_ui` | Launch seeds always-expand from `[ui]` so the next session matches Ctrl+T |
| `xai-grok-pager` `bubble_copy_buttons_on_paints_copy_icon` | Bubble copy chrome reads the flag |
| `xai-grok-pager` `bubble_copy_buttons_on_paints_copy_icon_when_first_line_is_full_width` | A full-width first line still paints the always-on copy glyph |
| `xai-grok-pager` `append_bubble_copy_button_paints_when_first_line_fills_content_width` | The paint helper still marks a hit column when the first line fills the width |
| `xai-grok-pager` `clicking_human_bubble_copy_copies_the_prompt` | Clicking the always-on human bubble copy glyph copies that prompt. Paint-only chrome is a failed land |
| `xai-grok-pager` `clicking_assistant_bubble_copy_copies_the_message` | Clicking the always-on assistant bubble copy glyph copies that message |
| `xai-grok-pager` `clicking_wide_human_bubble_copy_still_paints_and_copies` | A full-width first line still paints a clickable copy glyph |
| `xai-grok-pager-render` `prime_applies_scrub_ascii_punct_from_ui` | ASCII scrub is seeded from config at launch |
| `xai-grok-shell` `resolve_subagents_copies_allow_worktree` | `[subagents] allow_worktree` is copied onto the runtime config |

```bash
cargo test -p xai-grok-pager --test settings_e2e -- hide_header always_expand_thinking \
  scrub_ascii_punct allow_worktree bubble_copy_buttons plan_approval_park
cargo test -p xai-grok-pager --lib -- theme_choices_include_doge_and_default_is_doge \
  hide_header_zeroes always_expand_thinking ctrl_t_expand_is_default \
  ctrl_t_collapse_is_default bubble_copy_buttons_on \
  append_bubble_copy_button_paints clicking_human_bubble_copy clicking_assistant_bubble_copy \
  clicking_wide_human_bubble_copy
cargo test -p xai-grok-pager-render --lib -- prime_applies_scrub_ascii_punct_from_ui \
  prime_applies_always_expand_thinking_from_ui
cargo test -p xai-grok-shell --lib -- resolve_subagents_copies_allow_worktree
```

### 3. grok-oss SQL extras (Token Economy ledger `/spend`; extra SQL, not SuperGrok dollar credits)

`$GROK_HOME/grok_oss.db` is the Token Economy ledger, not the session store.
This class is extra SQL in that ledger (more tables than the session store).
It is not SuperGrok dollar credits. The heading keeps `SQL extras` so
`assert-process-pins` still matches. Do not teach extras as a SuperGrok
dollar-credits nickname.
`open_creates_schema_and_version` is not this class.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `token_economy::spend_path_ingests_usage_jsonl_and_records_reconciliation` | Spend path ingests `usage.jsonl` into `local_usage_event` and writes `reconciliation_run` |
| `xai-grok-pager` `show_spend_ingests_usage_jsonl_and_is_not_empty_default` | `/spend` formats the live ledger, not `DoubleEntryReport::default()` |

```bash
cargo test -p xai-grok-shell --lib -- spend_path_ingests_usage_jsonl_and_records_reconciliation
cargo test -p xai-grok-pager --lib -- show_spend_ingests_usage_jsonl_and_is_not_empty_default
```

### 4. DOGE / Surmount chrome (paint)

Theme file existing is not paint. Screenshot/dogfood list stays an operator
check after these `fn`s exist.

| path::test | Contract |
|------------|----------|
| `user_prompt_block_accent_*` + `user_prompt_entry_renderer_paints_green_rail` | Human green left rail actually paints |
| `paint_composer_box_cursor_uses_human_green_not_agent_magenta` + `focused_composer_paints_human_green_box_caret_*` + `doge_human_box_caret_plate_is_rgb_0_255_0` | Box caret is Human green, never agent magenta; DOGE plate is `Rgb(0,255,0)` not named ANSI Green |
| `agent_message_block_accent_is_magenta_rail_under_doge_while_running` | Running agent rail is magenta |
| `info_line_model_name_uses_accent_model_not_gray` | Model label uses `accent_model` (magenta under DOGE) |
| `status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining` | Status row paints `limits 28%`. Hover shows `72% left`. The row does not push `SuperGrok period` |
| `hit_credits_click_dispatches_show_limits` | Click on the compact meter dispatches `ShowLimits` |
| `titled_doge_composer_frame_is_prompt_border_not_context_yellow` | Titled composer frame is `prompt_border_active` (white); title only is yellow |
| `plan_approval_footer_paints_five_cta_vocabulary` | Idle plan panel footer paints Approve / Comment / Revise / Exit. Clarify is only after Comment, not an idle top-level CTA |
| `default_theme_is_doge` | Unset theme resolves to DOGE |
| `forked_session_status_header_paints_switcher_and_dashboard` | Forked-session upper-left status header paints `[‹][›]` plus `[Dashboard]` (11:10 screenshot was git plus cwd only) |
| `forked_session_status_header_clicks_open_dashboard_and_cycle` | Header `[Dashboard]` opens the dashboard; `[‹]`/`[›]` cycle the fork family |
| `load_session_restores_fork_family_from_disk` | Resume of a persisted fork loads the parent and stamps `forked_from` so header paint can run |

Closest existing spinner/glyph neighbors (not a lower-left magenta throbber
paint `fn`; do not catalog the missing names `doge_idle_subagent_still_running`
/ `doge_tool_running_spinner`):
`doge_activity_spinners_use_striped_down_marquee_not_braille`,
`idle_with_subagents_renders_still_running_cue`.

```bash
cargo test -p xai-grok-pager-render --lib -- default_theme_is_doge resolve_from_config_no_config \
  doge_accent_user_is_pure_green as_doge_human_green_named_ansi_is_rgb_0_255_0 \
  osc12_named_ansi_green_is_doge_rgb_0_255_0
cargo test -p xai-grok-pager --lib -- user_prompt_block_accent user_prompt_entry_renderer_paints_green_rail \
  paint_composer_box_cursor_uses_human focused_composer_paints_human_green_box_caret \
  doge_human_box_caret_plate_is_rgb_0_255_0 paint_composer_box_cursor_named_ansi_green_becomes_doge_rgb \
  agent_message_block_accent info_line_model_name_uses_accent_model \
  status_bar_pushes_credits_compact_included_supergrok_period_limits \
  status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining \
  hit_credits_click_dispatches_show_limits \
  titled_doge_composer_frame_is_prompt_border_not_context_yellow \
  plan_approval_footer_paints_five_cta_vocabulary \
  y_copies_the_plan_while_the_comment_overlay_is_open \
  plan_approval_pane_has_a_clickable_copy_control \
  plan_approval_cta_row_does_not_paint_copy \
  plan_approval_copy_button_click_copies_the_plan \
  selected_idle_cta_is_visually_marked \
  enter_submits_the_marked_idle_cta \
  enter_while_composing_a_comment_still_saves_the_comment \
  empty_enter_never_approves_even_when_approve_is_marked \
  click_selects_a_cta_and_first_click_approve_still_submits \
  second_click_on_already_selected_cta_still_submits \
  letter_key_types_and_is_not_the_only_submit \
  forked_session_status_header_paints_switcher_and_dashboard \
  forked_session_status_header_clicks_open_dashboard_and_cycle \
  load_session_restores_fork_family_from_disk
```

### 5. Dual-auth hop after included SuperGrok period limits are full

Rank-only tests in `supergrok_identity_rank.rs` are not this class.

Do not flatten remaining to zero from `usagePct` / `creditUsagePercent` 100
plus missing SuperGrok Heavy. Never invent used-up included SuperGrok period
limits from that snapshot. SuperGrok Heavy ranking optional label is not
this class. Human prose next to `*_extras*` identifiers says SuperGrok
dollar credits.

The personal SuperGrok JWT is the paying identity when personal included
SuperGrok period limits have room. Operators switch SuperGrok identity with
use-personal / use-business on `$GROK_HOME/limits_pins.json`. No new `[auth]`
keys. Stock `preferred_method = "api_key"` still pins console. Automatic
limits and credits fetch is at most once an hour per machine through the
snapshot hub (`limits_snapshot_hub.rs`). ForceRefresh still fetches.
SuperGrok is paid.

| path::test | Contract |
|------------|----------|
| `sampling_config_auto_use_fills_console_hop_after_included_full` | `sampling_config` fills console failover when included SuperGrok period limits are full |
| `sampling_config_auto_use_omits_console` / `sampling_config_auto_use_omits_console_while_supergrok_included_headroom` | While included SuperGrok period limits still have room, stay on SuperGrok (no console hop) |
| `resolve_model_to_sampling_config_auto_use` | Resolve path uses the same auto-use hop policy |
| `sampling_config_auto_use_dollar_credits_keep_session_console_failover` | SuperGrok dollar credits keep session plus console failover (single SuperGrok identity) |
| `sampling_config_hops_to_sibling_included_before_dollar_credits` | Personal included SuperGrok period limits full hops to Business included before SuperGrok dollar credits |
| `sampling_config_hop_team_remaining_personal_exhausted_not_dollars_or_console` | Team included remaining + personal exhausted stays Team, not SuperGrok dollar credits or console |
| `sampling_config_hop_personal_remaining_team_exhausted` | Personal included remaining + Team exhausted hops to personal |
| `sampling_config_hop_both_remaining_team_first_then_personal` | Both included remaining: Team / Business first, then personal |
| `sampling_config_hop_both_included_exhausted_dollar_credits_before_console` | Both included exhausted: SuperGrok dollar credits before console |
| `sampling_config_hop_missing_heavy_false_100_keeps_sibling_included` | usage 100 + missing SuperGrok Heavy does not flatten sibling included remaining |
| `sampling_config_hop_dollar_credits_on_both_missing_heavy_keeps_team` | SuperGrok dollar credits on both + missing Heavy keeps Team included remaining |
| `afterburner_does_not_skip_mark_when_sibling_has_included_remaining` | After-burner skip of the out of included SuperGrok period limits mark only when every distinct included pool is exhausted |
| `align_after_billing_switches_sticky_personal_full_to_business_included` | After billing, `align_to_ranked_free_period_primary` switches sticky personal-full to Business included |
| `prepare_sampler_for_turn_aligns_to_ranked_included_primary` | Per-turn reconstruct uses the ranked included SuperGrok period primary JWT |
| `prepare_sampler_for_turn_does_not_flatten_missing_heavy_100_off_sibling` | Per-turn reconstruct does not flatten remaining from 100% + missing Heavy on the off sibling |
| `prepare_sampler_for_turn_does_not_flatten_dollar_credits_on_both` | Per-turn reconstruct does not flatten remaining when SuperGrok dollar credits sit on both identities |
| `pick_prefers_business_included_before_personal_when_both_have_remaining` | When both stored SuperGrok logins still have included remaining, pick Business / Team first |
| `order_credentials_business_included_before_personal_when_both_have_room` | Credential order spends Business included before personal included while both have room |
| `limits_snapshot_second_process_within_the_hour_does_not_http` | Second grok-oss process within the hour reads `$GROK_HOME/limits_snapshot.json` and does not call SuperGrok credits or Management credits APIs |
| `limits_snapshot_honor_ttl_fresh_within_hour_does_not_http` | HonorTtl with a snapshot younger than one hour does not HTTP SuperGrok credits or Management credits APIs |
| `limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour` | ForceRefresh leader HTTP-fetches even when the snapshot file is younger than one hour (explicit `/limits` / `grok-oss limits`) |
| `limits_snapshot_stale_file_lets_waiter_become_leader_and_fetch_once` | After the hour, a waiter or leader may fetch once. Stale means 3600s, not 60s |
| `limits_snapshot_never_writes_access_tokens` | Shared snapshot never stores JWTs or API keys |
| `billing_handler_uses_snapshot_hub_instead_of_unconditional_sibling_http` | `x.ai/billing` uses the snapshot hub instead of unconditionally HTTP-ing siblings |
| `personal_included_period_limits_reset_uses_personal_supergrok_not_leftover_business_credits` | Personal included SuperGrok period limits that still have remaining stay the paying identity. Leftover Business SuperGrok dollar credits must not win. use-personal does not write `[auth] preferred_method` |
| `business_with_no_period_limits_payload_still_switchable_via_use_business` | Business SuperGrok with no included period-limits payload is still switchable via use-business when a Team login exists. use-business does not write `[auth] preferred_method` |
| `use_personal_switches_back_from_business_pin` | use-personal switches back from a Business pin on `$GROK_HOME/limits_pins.json` |

Rank neighbors (not hop by themselves; do not treat these as class 5 proof):
`hop_does_not_switch_to_console_while_stored_business_included_remaining`,
`hop_team_included_remaining_personal_exhausted_not_dollar_credits_or_console`,
`hop_personal_included_remaining_team_exhausted_to_personal`,
`hop_both_included_remaining_team_business_first_then_personal`,
`hop_both_included_exhausted_supergrok_dollar_credits_before_console`,
`hop_missing_heavy_or_false_100_does_not_exhaust_sibling_with_remaining`,
`hop_dollar_credits_on_both_missing_heavy_keeps_team_remaining`,
`hop_dollar_credits_on_both_missing_heavy_keeps_personal_remaining`.

```bash
cargo test -p xai-grok-shell --lib -- sampling_config_auto_use sampling_config_hops_to_sibling_included_before_dollar_credits \
  sampling_config_hop_team_remaining_personal_exhausted_not_dollars_or_console \
  sampling_config_hop_personal_remaining_team_exhausted \
  sampling_config_hop_both_remaining_team_first_then_personal \
  sampling_config_hop_both_included_exhausted_dollar_credits_before_console \
  sampling_config_hop_missing_heavy_false_100_keeps_sibling_included \
  sampling_config_hop_dollar_credits_on_both_missing_heavy_keeps_team \
  resolve_model_to_sampling_config_auto_use \
  afterburner_does_not_skip_mark_when_sibling_has_included_remaining \
  align_after_billing_switches_sticky_personal_full_to_business_included \
  prepare_sampler_for_turn_aligns_to_ranked_included_primary \
  prepare_sampler_for_turn_does_not_flatten_missing_heavy_100_off_sibling \
  prepare_sampler_for_turn_does_not_flatten_dollar_credits_on_both \
  pick_prefers_business_included_before_personal_when_both_have_remaining \
  order_credentials_business_included_before_personal_when_both_have_room \
  limits_snapshot_second_process_within_the_hour_does_not_http \
  limits_snapshot_honor_ttl_fresh_within_hour_does_not_http \
  limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour \
  limits_snapshot_stale_file_lets_waiter_become_leader_and_fetch_once \
  limits_snapshot_never_writes_access_tokens \
  billing_handler_uses_snapshot_hub_instead_of_unconditional_sibling_http \
  personal_included_period_limits_reset_uses_personal_supergrok_not_leftover_business_credits \
  business_with_no_period_limits_payload_still_switchable_via_use_business \
  use_personal_switches_back_from_business_pin
```

### 5b. Combined remaining included SuperGrok period limits (distinct pools)

These are not hop keys. They lock the sum used by compact chrome and `/limits` driver while a sibling pool still has remaining.

| path::test | Contract |
|------------|----------|
| `combined_included_remaining_sums_distinct_personal_and_business_pools` | Distinct personal + Business pools sum remaining included SuperGrok period limits |
| `combined_included_remaining_does_not_double_count_unified_pool` | Wire `is_unified_billing_user` unified pool counts once (max remaining) |
| `combined_included_remaining_does_not_collapse_matching_percent_and_reset_into_one_pool` | Matching floored used percent and the same reset_at is not one remaining number |
| `matching_percent_and_reset_does_not_collapse_combined_remaining_into_one_pool` | Compact remaining / Active driver do not collapse matching independent polls |
| `compact_meter_stays_included_while_sibling_pool_has_remaining` | Compact chrome stays on included SuperGrok period limits while a sibling pool has remaining |
| `compact_chrome_names_meter_source_not_bare_percent` | Compact chrome names included SuperGrok period limits vs SuperGrok dollar credits vs console vs combined |
| `format_limits_active_line_names_meter_source` | `/limits` Active line names the meter-source pin |
| `active_spend_driver_stays_included_while_any_distinct_pool_has_remaining` | Active spend driver stays included SuperGrok period limits while any distinct pool has remaining |

```bash
cargo test -p xai-grok-shell --lib -- combined_included_remaining_sums_distinct_personal_and_business_pools \
  combined_included_remaining_does_not_double_count_unified_pool \
  combined_included_remaining_does_not_collapse_matching_percent_and_reset_into_one_pool
cargo test -p xai-grok-pager --lib -- compact_meter_stays_included_while_sibling_pool_has_remaining \
  compact_chrome_names_meter_source_not_bare_percent \
  format_limits_active_line_names_meter_source \
  active_spend_driver_stays_included_while_any_distinct_pool_has_remaining \
  matching_percent_and_reset_does_not_collapse_combined_remaining_into_one_pool
```

### 6. Last-session on start

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `materialize_new_auto_opens_last_session_when_one_exists` | Interactive `grok-oss` with a remembered last session for this working directory opens that session (no welcome) |
| `xai-grok-pager` `materialize_new_auto_stays_welcome_when_no_last_session` | First-ever use with no remembered last session stays on Welcome |
| `xai-grok-pager` `materialize_new_auto_does_not_open_last_when_headless` | Headless does not steal last-session |
| `xai-grok-pager` `from_pager_args_opens_last_session_on_start` | Interactive pager args set the last-session-on-start flag |

```bash
cargo test -p xai-grok-pager --lib -- materialize_new_auto_opens_last_session_when_one_exists \
  materialize_new_auto_stays_welcome_when_no_last_session \
  materialize_new_auto_does_not_open_last_when_headless \
  from_pager_args_opens_last_session_on_start
```

### 7. Product skills are not a Python runtime

Surmount land class. See [`FORK.md`](../../FORK.md) § *Land checklist*
item 7 (product skills are not a Python runtime). Tool work is a named
Rust function, an ACP tool, or a shipped CLI bin of that function.
Skills must not generate Python or Bash and exec it. A restack that
installs non-excepted Python under product skills, or that drops the
Rust intercept for the allowlisted CLI forms, is a failed land.
User-guide `08-skills.md` must keep that sentence. The host overlay under
`~/.agents/skills` is operator-owned and is not this class. grok-oss
sqlite session/work ids are ULIDs; UUID stays the Grok Build wire id.

| path::test | Contract |
|------------|----------|
| `xai-grok-bundle` `sanitize_rejects_non_excepted_skill_python` | Surmount. Bundle path sanitize rejects junk `.py`; keep only intercept CLI stubs and office/docx/pptx/xlsx/pdf. [FORK land class 7](../../FORK.md) |
| `xai-grok-bundle` `extract_archive_skips_non_excepted_skill_python` | Surmount. Network archive extract does not write non-excepted `.py` into the bundled cache. [FORK land class 7](../../FORK.md) |
| `xai-grok-bundle` `product_repo_skill_roots_have_no_non_excepted_python` | Surmount. Project `.agents/skills` and `.grok/skills` have no junk `.py`. [FORK land class 7](../../FORK.md) |
| `xai-grok-bundle` `default_product_skills_include_polish_and_subagent` | Surmount. In-tree Grok OSS default skills include polish, subagent, what, and pull-remote-tree. [FORK land class 7](../../FORK.md) |
| `xai-grok-bundle` `default_product_skill_markdown_does_not_tell_agents_to_generate_python_or_bash` | Surmount. Default product skill markdown must not teach write-then-exec Python or Bash. [FORK land class 7](../../FORK.md) |
| `xai-grok-pager` `docs::user_guide_skills_are_not_a_python_runtime` | Surmount. User-guide `08-skills.md` says skills are not a Python runtime, names CLI bins, and names the exceptions. `/polish` and `/subagent` are default Grok OSS skills, not project `.agents/skills` packs. [FORK land class 7](../../FORK.md) |
| `xai-grok-tools` `implement_memory_snapshot_intercept_does_not_spawn_shell` | Surmount. `memory.py` CLI is Rust; no Python process. [FORK land class 7](../../FORK.md) |
| `xai-grok-tools` `plan_validate_intercept_does_not_spawn_shell` | Surmount. `validate-plan.py` CLI is Rust; no Python process. [FORK land class 7](../../FORK.md) |
| `xai-grok-tools` `session_reader_list_intercept_does_not_spawn_shell` | Surmount. `session_reader.py` CLI is Rust; no Python process. [FORK land class 7](../../FORK.md) |
| `xai-grok-tools` `grok_oss_implement_memory_cli_bin_intercept_does_not_spawn_shell` | Surmount. `grok-oss-implement-memory` is the CLI bin of the Rust function; no Python process. [FORK land class 7](../../FORK.md) |
| `xai-grok-tools` `generated_python_payload_is_not_skill_stub_intercept` | Surmount. Generated `python3 -c` is not a skill stub intercept. [FORK land class 7](../../FORK.md) |

```bash
cargo test -p xai-grok-bundle --lib -- sanitize_rejects_non_excepted_skill_python \
  extract_archive_skips_non_excepted_skill_python \
  product_repo_skill_roots_have_no_non_excepted_python \
  default_product_skills_include_polish_and_subagent
cargo test -p xai-grok-pager --lib -- user_guide_skills_are_not_a_python_runtime
cargo test -p xai-grok-tools --lib -- implement_memory_snapshot_intercept_does_not_spawn_shell \
  plan_validate_intercept_does_not_spawn_shell session_reader_list_intercept_does_not_spawn_shell
```

### Extra restack-droppable neighbors (walk if listed; not a second numbered board)

These are not classes 8 through 14. Land still walks them because this catalog
lists the named tests. Paint-only bubble copy is already a failed land under
class 2 (click-to-copy rows).

#### Official serving-path fingerprints

Consumer Grok shows Grok 4.6 with no public checkpoint ID. grok-oss logs and
`/metadata` show Chat Completions `system_fingerprint` and
`GET /v1/language-models` `{id, fingerprint, version, created}`. Fingerprint
is serving-path configuration, not a SHA of the weights. Additive
`grok_oss.db` schema v7. Not on the status bar. Do not invent dated slugs.
**Upstream** owns the Chat Completions JSON field. **Surmount** owns persist,
flip history, language-models snapshot, `/metadata` serving lines, and
user-guide copy.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `show_session_metadata_includes_fingerprint_fields_from_stored_samples` | `/metadata` includes fingerprint fields from stored samples |
| `xai-grok-pager` `format_includes_stored_serving_fingerprint_fields` | Format lists public id, last `system_fingerprint`, language-models fields, observed times |
| `xai-grok-sampling-types` `parse_language_models_json_reads_id_fingerprint_version_created` | Parse language-models JSON for id, fingerprint, version, created |
| `xai-grok-sampling-types` `parse_language_models_json_does_not_invent_dated_slugs` | Parser does not invent dated slugs such as `grok-4.6-20260812` |
| `xai-grok-sampling-types` `chat_completion_response_deserializes_system_fingerprint` | Chat Completions JSON exposes `system_fingerprint` |
| `xai-grok-sampler` `chat_completions_stream_copies_system_fingerprint_onto_assistant` | Stream copies late-chunk `system_fingerprint` onto the assistant item |
| `xai-grok-shell` `record_completion_fingerprint_persists_a_flip` | Persist a flip when completion `system_fingerprint` changes |
| `xai-grok-shell` `persist_language_models_list_upserts_and_records_flip` | Persist language-models JSON and record a fingerprint flip |
| `xai-grok-shell` `migrate_v6_file_to_v7_adds_serving_tables_without_dropping_spend` | Additive v7 does not drop `/spend` schema v1 tables |
| `xai-grok-pager` `user_guide_metadata_documents_serving_fingerprints` | User-guide `/metadata` names fingerprints, not-a-SHA, not status bar |

```bash
cargo test -p xai-grok-pager --lib -- show_session_metadata_includes_fingerprint_fields_from_stored_samples \
  format_includes_stored_serving_fingerprint_fields \
  user_guide_metadata_documents_serving_fingerprints
cargo test -p xai-grok-sampling-types --lib -- parse_language_models_json_reads_id_fingerprint_version_created \
  parse_language_models_json_does_not_invent_dated_slugs \
  chat_completion_response_deserializes_system_fingerprint
cargo test -p xai-grok-sampler --lib -- chat_completions_stream_copies_system_fingerprint_onto_assistant
cargo test -p xai-grok-shell --lib -- record_completion_fingerprint_persists_a_flip \
  persist_language_models_list_upserts_and_records_flip \
  migrate_v6_file_to_v7_adds_serving_tables_without_dropping_spend
```

#### L0 machine console API key for host surmount-1

Laptop coordinator crate `surmount-coordinator-gui`. Action **set remote
host console API key**. The operator creates a machine xAI console API key
at console.x.ai for host surmount-1. That key spends console API credits /
console team prepaid. It is not included SuperGrok period limits. It is not
SuperGrok dollar credits. Paste on stdin. Never print the key. Do not open
git on the guest. Do not generate a GitHub SSH key. L0 is not pager
`/dashboard` and not `/running`. Tests use a fake key and assert it is
absent from Display, Debug, CLI stdout, and SSH argv.

| path::test | Contract |
|------------|----------|
| `surmount-coordinator-gui` `set_remote_host_console_api_key_never_prints_the_key` | L0 never prints the machine console API key |
| `surmount-coordinator-gui` `set_remote_host_console_api_key_documented_workflow_does_not_require_guest_git_remote` | Documented workflow does not require a guest git remote |
| `surmount-coordinator-gui` `set_remote_host_console_api_key_does_not_generate_github_ssh` | Does not generate a GitHub SSH key on the guest |
| `surmount-coordinator-gui` `set_remote_host_console_api_key_is_not_pager_dashboard` | L0 is not pager `/dashboard` and not `/running` |
| `surmount-coordinator-gui` `scp_copy_argv_does_not_include_the_key` | `scp` argv is file paths only |
| `surmount-coordinator-gui` `CoordinatorApp_set_remote_host_console_api_key_never_prints_the_key` | CoordinatorApp action never prints the key |
| `surmount-coordinator-gui` `set_remote_host_console_api_key_cli_never_prints_the_key` | CLI stdout never includes the key |
| `surmount-coordinator-gui` `set_remote_host_console_api_key_cli_refuses_key_on_argv` | Key on argv is refused and not echoed |
| `surmount-coordinator-gui` `set_remote_host_console_api_key_cli_ssh_plan_omits_the_key` | SSH plan omits the key and does not run git or ssh-keygen |
| `xai-grok-pager` `user_guide_machine_console_api_key_for_surmount_1` | User-guide names machine key, grok home, no guest git, GPG on the laptop, SSH + tmux as user grok, L0 ≠ `/dashboard` |

```bash
cargo test -p surmount-coordinator-gui --lib -- \
  set_remote_host_console_api_key_never_prints_the_key \
  set_remote_host_console_api_key_documented_workflow_does_not_require_guest_git_remote \
  set_remote_host_console_api_key_does_not_generate_github_ssh \
  set_remote_host_console_api_key_is_not_pager_dashboard \
  scp_copy_argv_does_not_include_the_key \
  CoordinatorApp_set_remote_host_console_api_key_never_prints_the_key \
  set_remote_host_console_api_key_cli_never_prints_the_key \
  set_remote_host_console_api_key_cli_refuses_key_on_argv \
  set_remote_host_console_api_key_cli_ssh_plan_omits_the_key
cargo test -p xai-grok-pager --lib -- user_guide_machine_console_api_key_for_surmount_1
```

#### Footer context chip names sampling vs catalog

AUTO compact gates on the sampling window. When that window is smaller than
the catalog window, the footer chip must name both. Do not paint unlabeled
catalog 500k as the AUTO gate. Session sampling comes from GetSessionInfo /
AutoCompactStarted. `refresh_context_used` must not copy catalog into that
field.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `context_chip_names_sampling_window_when_catalog_differs` | Chip names sampling and catalog when they differ |
| `xai-grok-pager` `context_chip_hover_percent_uses_sampling_window_when_catalog_differs` | Hover percent is of the sampling window |
| `xai-grok-pager` `footer_chip_uses_session_sampling_window_when_economic_cache_is_off` | Footer chip uses the session sampling window when the pager economic cache is off |
| `xai-grok-pager` `refresh_context_used_does_not_copy_catalog_into_session_sampling` | `refresh_context_used` does not copy catalog 500k into session sampling |
| `xai-grok-shell` `main_session_sampling_window_is_catalog_500k_even_when_economic_is_on` | L1 spawn seeds catalog 500k |
| `xai-grok-shell` `nested_session_sampling_window_stays_200k_when_catalog_is_500k` | Nested spawn stays 200k |

```bash
cargo test -p xai-grok-pager --lib -- context_chip_names_sampling_window_when_catalog_differs \
  context_chip_hover_percent_uses_sampling_window_when_catalog_differs \
  footer_chip_uses_session_sampling_window_when_economic_cache_is_off \
  refresh_context_used_does_not_copy_catalog_into_session_sampling
cargo test -p xai-grok-shell --lib -- main_session_sampling_window_is_catalog_500k_even_when_economic_is_on \
  nested_session_sampling_window_stays_200k_when_catalog_is_500k
```

#### Plan present is not operator Approve

`exit_plan_mode` presents the plan. It is not operator Approve. Soft-park must
not steal mid-compose keys.

| path::test | Contract |
|------------|----------|
| `exit_plan_mode_present_is_not_operator_approve` | Presenting the plan is not operator Approve |
| `exit_plan_mode_tool_result_does_not_claim_operator_approval` | Tool result text does not claim the operator approved |
| `empty_enter_on_revise_prompt_does_not_approve` | Empty Enter on the Revise prompt does not Approve |
| `soft_park_empty_ctrl_c_abandons_plan_approval` | Empty-prompt Ctrl+C abandons the parked plan, not Approve |
| `exit_plan_mode_keeps_mid_compose_draft_and_a_types` | Mid-compose draft stays; `a` types into the composer |
| `exit_plan_mode_modal_park_does_not_steal_mid_compose_keys` | Modal park does not steal mid-compose keys |
| `exit_plan_mode_empty_present_printable_goes_to_composer` | Empty present: printable keys go to the composer |
| `exit_plan_mode_shows_overlay_even_in_yolo` | Always-approve permission mode still presents the plan overlay |

```bash
cargo test -p xai-grok-pager --lib -- exit_plan_mode_present_is_not_operator_approve \
  empty_enter_on_revise_prompt_does_not_approve \
  soft_park_empty_ctrl_c_abandons_plan_approval \
  exit_plan_mode_keeps_mid_compose_draft_and_a_types \
  exit_plan_mode_modal_park_does_not_steal_mid_compose_keys \
  exit_plan_mode_empty_present_printable_goes_to_composer \
  exit_plan_mode_shows_overlay_even_in_yolo
cargo test -p xai-grok-tools --lib -- exit_plan_mode_tool_result_does_not_claim_operator_approval
```

#### `/plan --soft` docks Isolated Preview

Fork-owned. `/plan --soft` docks Isolated Preview on the right. It does
not enter plan mode. It does not park L1. It does not enqueue the
description as a Prompt. Nested L2s stay Working. Soft planning does
not reset the primary plan. It makes a secondary plan. Isolated Preview
does not immediately pull up leftover current `plan.md`. Hard `/plan`
without `--soft` enters plan mode. `--soft` is not the queue hold token.
Present is not Approve. Empty Enter never Approves.

| path::test | Contract |
|------------|----------|
| `plan_soft_flag_dispatches_isolated_preview_dock_not_plan_mode` | Slash `--soft` returns DockIsolatedPreview, not EnterPlanMode |
| `plan_soft_docks_isolated_preview_without_entering_plan_mode` | Dispatch docks Isolated Preview; L1 stays running; nested L2s stay Working |
| `plan_soft_with_feature_seeds_isolated_preview_and_does_not_enqueue_prompt` | `/plan --soft add feature` seeds Isolated Preview and does not grow pending_prompts |
| `plan_soft_is_not_the_queue_hold_token` | `--soft` is not `queue` / `later` |
| `soft_planning_does_not_reset_the_primary_plan_it_makes_a_secondary_plan` | Soft planning does not reset the primary plan. It makes a secondary plan. Isolated Preview does not immediately pull up leftover current `plan.md`. |
| `isolated_preview_soft_planning_does_not_pull_up_leftover_current_plan_md` | `/plan --soft` while mill leftover Isolated Preview is docked must not paint leftover current `plan.md`. Mill stays running. Empty Enter never Approves. |
| `user_guide_plan_soft_docks_isolated_preview` | 04-slash-commands and 19-plan-mode say `--soft` does not enter plan mode |
| `isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit` | Isolated Preview idle plus a non-empty Operator paste plus Enter Approves with those notes. It does not Plan-Exit and leave the paste. Empty Enter never Approves. |
| `isolated_preview_idle_leftover_slash_plus_notes_click_approve_is_approve_with_comment` | Isolated Preview idle: leftover slash-palette `/` plus Operator notes plus click Approve is Approve with comment. Empty Enter never Approves. |
| `isolated_preview_vanished_pane_notes_enter_approves_with_comment` | Isolated Preview vanished with a live waiter: Operator notes plus Enter Approves with those notes. Empty Enter never Approves. |
| `isolated_preview_idle_leftover_slash_plus_notes_enter_approves_with_comment` | Isolated Preview idle leftover slash-palette `/` plus notes plus Enter Approves with those notes. Empty Enter never Approves. |
| `isolated_preview_human_text_enter_is_human_turn_not_only_plan_comment` | Isolated Preview idle plus typed Operator notes plus Enter Approves with those notes. Empty Enter never Approves. |
| `isolated_preview_non_empty_enter_sends_while_ride_approve_chrome_visible` | Comment CTA then notes then Enter Approves with those notes. Empty Enter never Approves. |
| `isolated_preview_send_prompt_is_human_turn_not_only_plan_comment` | Isolated Preview SendPrompt is a Human turn. Empty Enter never Approves. |
| `operator_hello_are_you_stuck_during_plan_present_is_comment_or_interject_not_plan_exit` | Operator text `Hello? Are you stuck?` during plan present is a soft interject or a present-time comment. It does not freeze the UI, does not paint `Plan: Exit` into an empty transcript, and does not leave `Run Plan: Exit 0.0s` on an empty screen. Empty Enter never Approves and never Exits. |
| `isolated_preview_human_text_enter_appends_wal` | Isolated Preview Human send appends prompt WAL. |
| `isolated_preview_after_revise_rereads_plan_md_not_first_draft_snapshot` | After Revise rewrites session plan.md, Isolated Preview paints the current file, not the first-draft snapshot. Opening the panel re-reads the file. |
| `after_plan_exit_idle_ctas_must_not_stay_armed_for_the_exited_present` | After Plan Exit, idle CTAs must not stay armed. Chrome must not keep Plan ready. Side panel open. |
| `after_plan_exit_chrome_must_not_keep_plan_ready_side_panel_open` | After Plan Exit, the turn-status draw must not keep Plan ready. Side panel open. |
| `isolated_preview_must_paint_current_disk_plan_md_after_exit_and_represent` | After Plan Exit and a new present that writes session plan.md, Isolated Preview paints that file, not frozen SQL and not a previous transcript plan body. |
| `isolated_preview_dock_after_exit_paints_disk_and_does_not_rearm_plan_ready` | Isolated Preview dock after Plan Exit paints current disk plan.md and does not re-arm Plan ready. |
| `isolated_preview_after_exit_represent_paints_disk_not_frozen_sql` | Live present after Plan Exit paints current disk plan.md. Isolated Preview must not keep a TECH.md SQL snapshot. |
| `after_plan_exit_esc_closes_isolated_preview` | After Plan Exit, Esc:close leaves parked Isolated Preview. Empty Enter never Approves. |
| `after_plan_exit_start_slash_enter_sends_and_does_not_approve` | After Plan Exit, Isolated Preview types `/start` into the composer. Enter sends `/start`. Empty Enter never Approves. `/start` is not `/resume`. |
| `after_plan_exit_empty_enter_never_approves` | After Plan Exit, empty Enter never Approves. |
| `after_plan_exit_kept_isolated_preview_paints_current_disk_plan_md_not_tech_md` | Kept Isolated Preview after Plan Exit paints this session's current disk plan.md, not a leftover TECH.md snapshot. |
| `after_plan_exit_esc_clears_isolated_preview_open_marker` | Esc:close after Plan Exit clears the Isolated Preview dock marker so `/rebuild` does not re-wedge the pane. |
| `after_plan_exit_closed_isolated_preview_composer_must_not_stay_plan` | After Plan Exit with Isolated Preview closed, composer chrome must not stay plan. Typing a Human sentence after Exit still sends. |
| `after_plan_exit_closed_isolated_preview_draw_must_not_keep_plan_chrome` | After Plan Exit with Isolated Preview closed, the draw must not keep composer plan chrome. |
| `after_plan_exit_slash_plan_docks_isolated_preview_not_ignored` | After Plan Exit, `/plan` paints covering exclusive present (`fullscreen` and not a soft side pane). Compact must not swallow `/plan`. Empty Enter never Approves. Nested implementers are exclusive-blocked. |
| `after_plan_exit_slash_plan_with_body_submits_plan_update_not_only_stale_preview` | After Plan Exit, `/plan` with extra Human text submits a plan-update turn. It does not only dock leftover Isolated Preview. Empty Enter never Approves. |
| `slash_plan_with_args_already_in_plan_submits_plan_update` | `/plan <desc>` already in plan mode submits a plan-update turn, not a `/view-plan` toast |
| `isolated_preview_plan_slash_with_body_submits_plan_update_not_only_stale_preview` | Isolated Preview leftover: `/plan update the plan...` submits a plan-update turn and WAL. Isolated Preview stays docked as rewriting-wait. Empty Enter never Approves. |
| `isolated_preview_plan_slash_with_body_while_turn_running_sends_not_vanish` | Isolated Preview leftover plus a running turn: `/plan update the plan...` Enter:send produces SendPrompt/SendInterject, not consume_input with empty effects. Isolated Preview stays rewriting-wait. |
| `isolated_preview_second_plan_prompt_must_not_paint_stale_plan_as_live_present` | A second plan prompt must not pop leftover mill-69 / first-draft plan.md with idle Approve. Isolated Preview stays rewriting-wait until exit_plan_mode writes current disk. Empty Enter never Approves. Paste-then-Enter Approve works after the new present. |
| `user_guide_isolated_preview_rewrite_wait_on_second_plan_prompt` | 19-plan-mode documents Isolated Preview rewriting-wait on a second plan prompt. `/unstick` is not `/resume`. |
| `leftover_isolated_preview_bare_plan_exclusive_covering_from_current_disk` | Bare `/plan` paints covering exclusive present from current disk plan.md, not leftover Isolated Preview why-the-agent-stopped / TECH.md |
| `bare_plan_exclusive_blocks_nested_implementers_plan_soft_keeps_them_working` | Live nested implementers get `KillSubagent` on bare `/plan` and stay Working on `/plan --soft` |
| `empty_enter_never_approves_exclusive_covering_present_github_122` | GitHub #122. Empty Enter never Approves exclusive covering. Clickable Approve is the only Approve. |
| `isolated_preview_must_not_close_on_nested_specialist_finish` | Nested implementer finish must not vanish Isolated Preview. Stay until Esc, Exit, or Approve. |
| `isolated_preview_must_not_vanish_every_couple_of_minutes_on_nested_occupancy_tick` | Nested occupancy ticks must not close Isolated Preview. There is no Plan Exit wall-clock timer. |
| `isolated_preview_has_no_plan_exit_wall_clock_timer` | Isolated Preview has no Plan Exit wall-clock timer. Stay until Esc, Exit, or Approve. |
| `plan_soft_must_not_close_on_nested_tick` | `/plan --soft` Isolated Preview must not close on nested occupancy tick or specialist finish. |
| `plan_slash_with_body_is_update_turn_bare_and_soft_are_not` | `/plan` with extra Human text is a plan-update turn. Bare `/plan` and `/plan --soft` are not |
| `user_guide_plan_slash_with_body_submits_plan_update` | 04-slash-commands and 19-plan-mode say `/plan` with extra Human text submits a plan-update turn |
| `after_plan_exit_slash_plan_soft_during_autocompact_docks_isolated_preview` | After Plan Exit, `/plan --soft` during auto-compact docks Isolated Preview. Compact must not swallow `/plan`. |
| `after_plan_exit_without_current_disk_closes_leftover_tech_md_when_disk_is_mill` | After Plan Exit, Isolated Preview paints current disk mill plan.md, not leftover TECH.md. |
| `dock_open_must_not_bump_updated_at_over_rewritten_disk_plan_md` | Isolated Preview dock_open must not bump SQL updated_at so leftover TECH.md SQL cannot beat current disk plan.md. |
| `start_leaves_parked_isolated_preview_and_continues_interrupted_work` | `/start` leaves parked Isolated Preview and continues interrupted mill work. Not `/resume`. |
| `start_with_nothing_held_still_leaves_parked_isolated_preview` | `/start` with nothing held still leaves parked Isolated Preview. |
| `unstick_leaves_parked_isolated_preview_when_hung` | `/unstick` on a hung parent prompt leaves parked Isolated Preview. Not `/resume`. |
| `user_guide_plan_exit_start_leaves_isolated_preview` | User-guide says after Plan Exit, Esc:close / `/start` / `/unstick` leave Isolated Preview. `/start` continues interrupted work. Empty Enter never Approves. |

```bash
cargo test -p xai-grok-pager --lib -- plan_soft_flag_dispatches_isolated_preview_dock_not_plan_mode \
  plan_soft_docks_isolated_preview_without_entering_plan_mode \
  plan_soft_with_feature_seeds_isolated_preview_and_does_not_enqueue_prompt \
  plan_soft_is_not_the_queue_hold_token \
  user_guide_plan_soft_docks_isolated_preview \
  isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit \
  isolated_preview_idle_leftover_slash_plus_notes_click_approve_is_approve_with_comment \
  isolated_preview_vanished_pane_notes_enter_approves_with_comment \
  isolated_preview_idle_leftover_slash_plus_notes_enter_approves_with_comment \
  isolated_preview_human_text_enter_is_human_turn_not_only_plan_comment \
  isolated_preview_non_empty_enter_sends_while_ride_approve_chrome_visible \
  isolated_preview_send_prompt_is_human_turn_not_only_plan_comment \
  operator_hello_are_you_stuck_during_plan_present_is_comment_or_interject_not_plan_exit \
  isolated_preview_human_text_enter_appends_wal \
  isolated_preview_after_revise_rereads_plan_md_not_first_draft_snapshot \
  after_plan_exit_idle_ctas_must_not_stay_armed_for_the_exited_present \
  after_plan_exit_chrome_must_not_keep_plan_ready_side_panel_open \
  isolated_preview_must_paint_current_disk_plan_md_after_exit_and_represent \
  isolated_preview_dock_after_exit_paints_disk_and_does_not_rearm_plan_ready \
  isolated_preview_after_exit_represent_paints_disk_not_frozen_sql \
  after_plan_exit_esc_closes_isolated_preview \
  after_plan_exit_start_slash_enter_sends_and_does_not_approve \
  after_plan_exit_empty_enter_never_approves \
  after_plan_exit_kept_isolated_preview_paints_current_disk_plan_md_not_tech_md \
  after_plan_exit_esc_clears_isolated_preview_open_marker \
  after_plan_exit_closed_isolated_preview_composer_must_not_stay_plan \
  after_plan_exit_closed_isolated_preview_draw_must_not_keep_plan_chrome \
  after_plan_exit_slash_plan_docks_isolated_preview_not_ignored \
  after_plan_exit_slash_plan_with_body_submits_plan_update_not_only_stale_preview \
  slash_plan_with_args_already_in_plan_submits_plan_update \
  isolated_preview_plan_slash_with_body_submits_plan_update_not_only_stale_preview \
  isolated_preview_plan_slash_with_body_while_turn_running_sends_not_vanish \
  isolated_preview_second_plan_prompt_must_not_paint_stale_plan_as_live_present \
  user_guide_isolated_preview_rewrite_wait_on_second_plan_prompt \
  leftover_isolated_preview_bare_plan_exclusive_covering_from_current_disk \
  bare_plan_exclusive_blocks_nested_implementers_plan_soft_keeps_them_working \
  empty_enter_never_approves_exclusive_covering_present_github_122 \
  isolated_preview_must_not_close_on_nested_specialist_finish \
  isolated_preview_must_not_vanish_every_couple_of_minutes_on_nested_occupancy_tick \
  isolated_preview_has_no_plan_exit_wall_clock_timer \
  plan_soft_must_not_close_on_nested_tick \
  isolated_preview_soft_planning_does_not_pull_up_leftover_current_plan_md \
  plan_slash_with_body_is_update_turn_bare_and_soft_are_not \
  user_guide_plan_slash_with_body_submits_plan_update \
  after_plan_exit_slash_plan_soft_during_autocompact_docks_isolated_preview \
  after_plan_exit_without_current_disk_closes_leftover_tech_md_when_disk_is_mill \
  dock_open_must_not_bump_updated_at_over_rewritten_disk_plan_md \
  start_leaves_parked_isolated_preview_and_continues_interrupted_work \
  start_with_nothing_held_still_leaves_parked_isolated_preview \
  unstick_leaves_parked_isolated_preview_when_hung \
  user_guide_plan_exit_start_leaves_isolated_preview
```

#### Clickable Approve must not drop the Human-box prompt

Mouse Approve on an isolated present is not Empty Enter on Revise.
`empty_enter_on_revise_prompt_does_not_approve` does not prove this.
Clickable Approve must keep the Human-box prompt and send it on the
implement turn (Interject), not vanish into an empty composer. These
`plan_approve_lost_prompt` names are fork-owned contracts. When the tests
change, keep the stronger assert; synthesize if upstream and Surmount both
have a piece; never fit the contract to a wipe.

| path::test | Contract |
|------------|----------|
| `isolated_present_preview_click_approve_does_not_drop_human_box_prompt` | Isolated present Preview, text already in the Human box; click Approve does not drop it |
| `isolated_present_preview_typed_after_present_click_approve_sends_human_box_prompt` | Empty at present, type in Preview, click Approve still sends the typed string |
| `isolated_present_prompt_focus_click_approve_does_not_drop_human_box_prompt` | Comment then Prompt focus, type, click Approve does not drop the Human-box prompt |
| `isolated_present_click_approve_dispatches_interject_with_prompt_text` | Click Approve dispatches Interject that carries the prompt text |
| `isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit` | Isolated Preview idle plus a non-empty Operator paste plus Enter Approves with those notes. It does not Plan-Exit and leave the paste. Empty Enter never Approves. |
| `isolated_preview_idle_leftover_slash_plus_notes_click_approve_is_approve_with_comment` | Isolated Preview idle: leftover slash-palette `/` plus Operator notes plus click Approve is Approve with comment. Empty Enter never Approves. |
| `isolated_preview_vanished_pane_notes_enter_approves_with_comment` | Isolated Preview vanished with a live waiter: Operator notes plus Enter Approves with those notes. Empty Enter never Approves. |
| `isolated_preview_idle_leftover_slash_plus_notes_enter_approves_with_comment` | Isolated Preview idle leftover slash-palette `/` plus notes plus Enter Approves with those notes. Empty Enter never Approves. |
| `isolated_present_preview_enter_is_human_turn_then_click_approve` | Isolated Preview idle plus typed Operator notes plus Enter Approves with those notes. Empty Enter never Approves. |
| `isolated_preview_approve_with_plan_composer_notes_submits_with_approve_not_as_prompt` | Isolated Preview Approve with notes in the plan composer submits those notes with Approve, not as a queued Prompt, and does not drop them. Empty Enter never Approves. |
| `isolated_preview_stays_after_present_so_comment_then_approve_can_run` | Isolated Preview stays after present so Comment then Approve can run. Empty Enter never Approves. |
| `isolated_preview_comment_cta_then_notes_then_approve_submits_with_approve_not_as_prompt` | Comment CTA then composer notes then Approve submits as Approve-with-notes, not only as a Human SendPrompt. |
| `view_plan_reopens_isolated_preview_from_current_disk_plan_md_after_panel_closed` | `/view-plan` re-opens Isolated Preview from current disk plan.md if the panel was closed. |
| `isolated_preview_human_send_closes_leftover_present_after_mill_continues` | Isolated Preview Human send that is not Comment notes closes leftover present after mill work continues. Empty Enter never Approves. |
| `isolated_preview_implement_closes_leftover_present_after_mill_continues` | `/implement` closes leftover Isolated Preview present. Empty Enter never Approves. |
| `isolated_preview_rereads_current_disk_plan_md_when_mill_rewrote_it` | Isolated Preview re-reads current session plan.md if mill rewrote it. Must not paint leftover present or TECH.md persist overwrite. |
| `isolated_preview_after_mill_completion_must_not_paint_leftover_present_or_tech_md` | After mill completion Isolated Preview must not still paint leftover present / TECH.md persist overwrite. |

```bash
cargo test -p xai-grok-pager --lib -- \
  isolated_present_preview_click_approve_does_not_drop_human_box_prompt \
  isolated_present_preview_typed_after_present_click_approve_sends_human_box_prompt \
  isolated_present_prompt_focus_click_approve_does_not_drop_human_box_prompt \
  isolated_present_click_approve_dispatches_interject_with_prompt_text \
  isolated_present_preview_enter_is_human_turn_then_click_approve \
  isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit \
  isolated_preview_idle_leftover_slash_plus_notes_click_approve_is_approve_with_comment \
  isolated_preview_vanished_pane_notes_enter_approves_with_comment \
  isolated_preview_idle_leftover_slash_plus_notes_enter_approves_with_comment \
  isolated_preview_approve_with_plan_composer_notes_submits_with_approve_not_as_prompt \
  isolated_preview_stays_after_present_so_comment_then_approve_can_run \
  isolated_preview_comment_cta_then_notes_then_approve_submits_with_approve_not_as_prompt \
  view_plan_reopens_isolated_preview_from_current_disk_plan_md_after_panel_closed \
  isolated_preview_human_send_closes_leftover_present_after_mill_continues \
  isolated_preview_implement_closes_leftover_present_after_mill_continues \
  isolated_preview_rereads_current_disk_plan_md_when_mill_rewrote_it \
  isolated_preview_after_mill_completion_must_not_paint_leftover_present_or_tech_md
```

#### L2 spawn prompt (GitHub #141, 2026-09-20)

Process law stays in AGENTS. These cargo names keep the product prompt from
teaching easy-work-on-L2 after a restack. An L2 coordinator for implement
work must spawn L3 for greps, reads, and product edits. L2 does not fill
200k implementing. Compact on that L2 is a product miss when the cause is
L2-solo implement tools. `CHILD_TASK_DESCRIPTION` must contain those
Operator strings. It must not teach "Easy work can stay on L2", "Including
implement loops", or "Spawn L3 only if the problem is actually hard" for
greps, reads, or product edits. Hierarchical fast path stays L1-only. Do
not put Hierarchical fast path into `CHILD_TASK_DESCRIPTION`. A restack
can keep AGENTS via `FORK_PATHS` and still drop `CHILD_TASK_DESCRIPTION`.
Product cargo is the seam.

| path::test | Contract |
|------------|----------|
| `xai-grok-agent` `child_task_description_is_concise` | L2 spawn-tool copy says an L2 coordinator for implement work must spawn L3 for greps, reads, and product edits; forbids easy-work-on-L2 licenses |
| `xai-grok-tools` `default_max_allows_l2_to_spawn_l3` | Default max depth lets a depth-1 agent spawn L3 |

```bash
cargo test -p xai-grok-agent --lib -- child_task_description_is_concise
cargo test -p xai-grok-tools --lib -- default_max_allows_l2_to_spawn_l3
```

#### `apply_child_tool_policy` (GitHub #141)

Surmount L2 grok-build/general-purpose implement coordinator
(`allow_nested_subagents` true, `capability_mode` None, toolset ships Edit)
strips Grep/Read/Edit/Write and keeps `spawn_subagent`. SpaceXAI nested L2
is a full-tool worker (grep/read/edit allowed). `SubagentCapabilityMode::All`
is the existing upstream/full-tool escape. Do not invent a second permission
system. Ordinary L2 still AUTO compact at 95% of nested 200k. Do not fold
implement L2 into never_auto_compact. L3 never compact. L3 at max depth keeps
search_replace and grep without Task. KEEP
`l2_auto_compact_still_fires_at_95_percent_of_200k`. KEEP #140:
`click_tasks_open_on_compacting_row_opens_subagent`,
`click_tasks_open_on_last_painted_row_opens_subagent`,
`click_tasks_kill_on_compacting_row_emits_kill`,
`open_subagent_fullscreen_sets_active_while_child_is_auto_compacting`.

| path::test | Contract |
|------------|----------|
| `xai-grok-subagent-resolution` `l2_implement_coordinator_capability_none_strips_search_replace` | L2 implement coordinator with capability_mode None strips search_replace |
| `xai-grok-subagent-resolution` `l2_implement_coordinator_capability_none_strips_grep_and_read_file` | Same policy strips grep and read_file |
| `xai-grok-subagent-resolution` `l2_implement_coordinator_still_keeps_spawn_subagent` | L2 still keeps spawn_subagent |
| `xai-grok-subagent-resolution` `l3_at_max_depth_keeps_search_replace_and_grep_without_task` | L3 at max depth keeps edit/grep; no Task |
| `xai-grok-subagent-resolution` `l2_capability_mode_all_keeps_edit_grep_read` | SubagentCapabilityMode::All is the full-tool escape |

```bash
cargo test -p xai-grok-subagent-resolution --lib -- \
  l2_implement_coordinator_capability_none_strips_search_replace \
  l2_implement_coordinator_capability_none_strips_grep_and_read_file \
  l2_implement_coordinator_still_keeps_spawn_subagent \
  l3_at_max_depth_keeps_search_replace_and_grep_without_task \
  l2_capability_mode_all_keeps_edit_grep_read
```

#### `/goal` parent coordinates (Surmount fork of the injected prompt)

Upstream `goal_instruction` tells the parent to deliver everything itself.
Surmount `/goal` keeps the objective and `update_goal` contract, and tells
L1 to coordinate (spawn L2; L2 MUST spawn L3 for tools). Distinct from
`CHILD_TASK_DESCRIPTION`. There is no bundled goal skill.

| path::test | Contract |
|------------|----------|
| `xai-grok-tools-api` `goal_instruction_parent_coordinates_and_l2_must_spawn_l3_for_tools` | Injected `/goal` prompt carries the objective, spawn L2, L1 does not fill itself, L2 MUST spawn L3 for tools |
| `xai-grok-tools-api` `goal_instruction_carries_objective_and_contract_tokens` | Objective plus `update_goal` contract tokens; not a `system-reminder` |
| `xai-grok-shell` `goal_rules_templates_parent_coordinates_and_l2_must_spawn_l3_for_tools` | Live `goal_rules.md` / `goal_rules_legacy.md` match that depth law |
| `xai-grok-shell` `goal_task_discipline_parent_spawns_l2_not_product_tools` | Live `{DISCIPLINE_BLOCK}` tells L1 to spawn L2, not to read or "just do it" |

```bash
cargo test -p xai-grok-tools-api --lib -- \
  goal_instruction_parent_coordinates_and_l2_must_spawn_l3_for_tools \
  goal_instruction_carries_objective_and_contract_tokens
cargo test -p xai-grok-shell --lib -- \
  goal_rules_templates_parent_coordinates_and_l2_must_spawn_l3_for_tools \
  goal_task_discipline_parent_spawns_l2_not_product_tools
```

#### Parent fire-and-return spawn (no blocking 10-minute wait)

A nested L2 that is a long builder (compile, lake, mill) must not occupy the
parent as a blocking 10-minute `get_command_or_subagent_output` wait loop.
Parent starts it, keeps working, completion is a notification. Parent can
spawn a second L2 while the first is still running without waiting for the
first to exit. Snapshot (`omit` / `0`) is allowed. Positive `timeout_ms`
remains only when the parent must join. Named tests are Surmount / grok-oss
fork contracts.

| path::test | Contract |
|------------|----------|
| `xai-tool-types` `parent_spawn_subagent_second_l2_while_first_still_running_without_wait` | Spawn notice is fire-and-return: keep working, notification, snapshot omit/0; not a blocking positive timeout as the default retrieval |
| `xai-grok-tools` `parent_spawn_subagent_second_l2_while_first_still_running_without_wait` | Two background `spawn_registered` admits while the first L2 is still running; no blocking wait in between |

```bash
cargo test -p xai-tool-types --lib -- parent_spawn_subagent_second_l2_while_first_still_running_without_wait
cargo test -p xai-grok-tools --lib -- parent_spawn_subagent_second_l2_while_first_still_running_without_wait
```

#### Parent follow-up onto a running nested L2 (GitHub #143)

Surmount / grok-oss fork. L1 can enqueue additive work onto a still-running
nested L2. It does not kill that L2, does not respawn it, and does not wait
for it to exit. `resume_from` stays completed-only. Operator overlay typing
stays. Off (`[subagents] parent_follow_up = false`) is SpaceXAI spawn, wait,
and `resume_from` after exit. No new `[auth]` key. Named tests are contracts.
Do not fit tests to code. KEEP fire-and-return spawn, overlay interject, and
`nested_spawner_can_resume_from_completed_reparented_child`.

| path::test | Contract |
|------------|----------|
| `xai-grok-tools` `parent_cannot_talk_to_own_l2s_follow_up_enqueues_interject_on_running_l2_without_kill_or_respawn` | L1 follow-up enqueues Interject on a running L2; no kill, no second spawn |
| `xai-grok-tools` `parent_follow_up_does_not_inject_into_live_l3_unless_operator_targeted_that_specialist` | Live L3 stays unbothered unless the Operator targeted that specialist |
| `xai-grok-tools` `resume_from_of_running_l2_still_fails_active` | `resume_from` of an Active L2 stays the fail-closed completed-only error |
| `xai-grok-tools` `parent_follow_up_off_is_upstream_spawn_wait_resume_from_completed_only` | Off is SpaceXAI spawn/wait/`resume_from` completed-only; no Interject enqueue |
| `xai-grok-tools` `parent_follow_up_onto_running_l2_with_live_l3_hits_l2_not_l3` | Follow-up onto a running L2 that already has a live L3 enqueues Interject on the L2, not the L3; no kill, no second spawn |
| `xai-grok-tools` `parent_cannot_talk_to_own_l2s_task_tool_run_follow_up_returns_queued_and_does_not_spawn` | `TaskTool::run` with `follow_up` set returns queued Text and does not spawn or `spawn_registered` |
| `xai-grok-tools` `parent_cannot_talk_to_own_l2s_task_tool_run_follow_up_and_resume_from_are_mutually_exclusive` | `TaskTool::run` with both `follow_up` and `resume_from` is `invalid_arguments`; no follow-up, no spawn |
| `xai-tool-types` `parent_cannot_talk_to_own_l2s_follow_up_field_is_optional_and_distinct_from_resume_from` | `TaskToolInput.follow_up` is optional and distinct from `resume_from` |
| `xai-grok-shell` `shell_child_follow_up_sends_session_command_interject_on_child_session` | Shell `ChildControl::follow_up` sends `SessionCommand::Interject` on the nested session; not Cancel, not Prompt |
| `xai-grok-shell` `subagents_config_parent_follow_up_false_parses_and_omitted_defaults_true` | Omitted `[subagents] parent_follow_up` parses true; toml false is SpaceXAI spawn/wait/`resume_from` completed-only |
| `xai-grok-shell` `resolve_subagents_copies_parent_follow_up` | `resolve_subagents` copies `parent_follow_up` onto live Config so the coordinator honors toml; omitted stays on |

```bash
cargo test -p xai-tool-types --lib -- \
  parent_cannot_talk_to_own_l2s_follow_up_field_is_optional_and_distinct_from_resume_from
cargo test -p xai-grok-tools --lib -- \
  parent_cannot_talk_to_own_l2s_follow_up_enqueues_interject_on_running_l2_without_kill_or_respawn \
  parent_follow_up_does_not_inject_into_live_l3_unless_operator_targeted_that_specialist \
  resume_from_of_running_l2_still_fails_active \
  parent_follow_up_off_is_upstream_spawn_wait_resume_from_completed_only \
  parent_follow_up_onto_running_l2_with_live_l3_hits_l2_not_l3 \
  parent_cannot_talk_to_own_l2s_task_tool_run_follow_up_returns_queued_and_does_not_spawn \
  parent_cannot_talk_to_own_l2s_task_tool_run_follow_up_and_resume_from_are_mutually_exclusive
cargo test -p xai-grok-shell --lib -- \
  shell_child_follow_up_sends_session_command_interject_on_child_session \
  subagents_config_parent_follow_up_false_parses_and_omitted_defaults_true \
  resolve_subagents_copies_parent_follow_up
```

#### Nested L2 OIDC inherit and `/login` nag (GitHub #203)

Nested spawn must inherit the live parent OIDC session. A missing or
`"default"` ACP method plus a live Oidc credential becomes `oidc`. Nested
401 `reason=no auth context` while the parent session still talks must
not paint `/login`, including the live wire `auth_kind=bearer`
`upstream=PermissionDenied`. Real `auth_kind=bearer` expiry without that
reason still paints once. Do not fit those tests to the old nag.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `inherited_session_auth_method_id_uses_oidc_when_loaded_method_is_default` | `"default"` plus live Oidc becomes `oidc` |
| `xai-grok-shell` `inherited_session_auth_method_id_keeps_explicit_api_key` | Explicit `xai.api_key` stays that method |
| `xai-grok-shell` `unspecified_method_with_live_oidc_session_is_session_based` | Missing ACP method plus live Oidc is session-based |
| `xai-grok-pager` `apply_retry_state_nested_no_auth_context_does_not_paint_login_while_parent_talks` | Nested `no auth context` does not paint `/login` |
| `xai-grok-pager` `apply_retry_state_nested_bearer_no_auth_context_does_not_paint_login_while_parent_talks` | Live `auth_kind=bearer` `PermissionDenied` `no auth context` does not paint `/login` |
| `xai-grok-pager` `nested_missing_auth_formats_the_operator_live_paste` | Nested missing-auth banner is the Operator live paste `Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)` |
| `xai-grok-login` `nested_post_uses_inherited_parent_jwt_as_authorization_bearer` | Nested POST Authorization Bearer is the inherited parent sampler JWT |
| `xai-grok-shell` `nested_spawn_post_uses_parent_sampler_jwt_when_auth_snapshot_is_recovered` | Nested spawn POST Authorization Bearer is the parent sampler JWT when AuthManager has a recovered snapshot |
| `xai-grok-shell` `reconstruct_full_config_nested_does_not_rotate_parent_session_when_live_jwt_is_present` | Nested reconstruct keeps the live sampler JWT as Authorization Bearer |
| `xai-grok-login` `inherited_session_prepare_for_send_does_not_rotate_when_parent_jwt_is_present` | Nested prepare_for_send does not rotate the parent CLI session when the live parent JWT is already the fallback |
| `xai-grok-pager` `apply_retry_state_auth_expiry_is_shown_once_for_a_later_failed_nested_run` | Real bearer expiry paints `/login` once |
| `xai-grok-login` `inherited_session_resolver_prefers_the_parent_key_over_a_wire_valid_auth_manager_token` | Nested POST uses the live parent JWT even when AuthManager has a recovered token |
| `xai-grok-shell` `nested_request_bearer_falls_back_to_the_inherited_parent_key` | Inherited parent JWT wins over AuthManager recovered `current_wire_valid` |
| `xai-grok-pager` `auth_complete_resumes_nested_l2s_that_401d` | After `/login`, a 401'd nested L2 is un-finished and its last prompt is resent; the parent session stays bound |

```bash
cargo test -p xai-grok-shell --lib -- \
  inherited_session_auth_method_id_uses_oidc_when_loaded_method_is_default \
  inherited_session_auth_method_id_keeps_explicit_api_key \
  unspecified_method_with_live_oidc_session_is_session_based
cargo test -p xai-grok-pager --lib -- \
  apply_retry_state_nested_no_auth_context_does_not_paint_login_while_parent_talks \
  apply_retry_state_nested_bearer_no_auth_context_does_not_paint_login_while_parent_talks \
  nested_missing_auth_formats_the_operator_live_paste \
  apply_retry_state_auth_expiry_is_shown_once_for_a_later_failed_nested_run
cargo test -p xai-grok-login --lib -- \
  inherited_session_resolver_prefers_the_parent_key_over_a_wire_valid_auth_manager_token \
  nested_post_uses_inherited_parent_jwt_as_authorization_bearer \
  inherited_session_prepare_for_send_does_not_rotate_when_parent_jwt_is_present
cargo test -p xai-grok-shell --lib -- \
  nested_request_bearer_falls_back_to_the_inherited_parent_key \
  nested_spawn_post_uses_parent_sampler_jwt_when_auth_snapshot_is_recovered \
  reconstruct_full_config_nested_does_not_rotate_parent_session_when_live_jwt_is_present
```

#### Nested explore and implement start after Approve

While `plan_mode_active` is writing or presenting, nested explore and
implement jobs are not started. Nested research and implement start after
Approve. The advertised `spawn_subagent` description says that. Follow-up
to a still-running L2 is not a start. A `plan` type is not explore or
implement. Do not fit those tests to a description that still tells the
model to launch explore during `/plan`.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting` | Gate refuses explore, general-purpose, and implement while writing or presenting |
| `xai-grok-shell` `plan_mode_prepare_tool_call_refuses_explore_spawn_until_approve` | Live `prepare_tool_call` refuses an explore spawn until Approve |
| `xai-tool-types` `build_task_description_does_not_tell_the_model_to_launch_explore_while_writing_or_presenting` | Advertised `spawn_subagent` / `task` description quotes the refuse |
| `xai-grok-agent` `orchestrator_prompt_does_not_tell_the_model_to_launch_explore_while_writing_or_presenting` | Orchestrator prompt quotes the refuse even when it still names explore after Approve |

```bash
cargo test -p xai-grok-shell --lib -- \
  nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting \
  plan_mode_prepare_tool_call_refuses_explore_spawn_until_approve
cargo test -p xai-tool-types --lib -- \
  build_task_description_does_not_tell_the_model_to_launch_explore_while_writing_or_presenting
cargo test -p xai-grok-agent --lib -- \
  orchestrator_prompt_does_not_tell_the_model_to_launch_explore_while_writing_or_presenting
```

#### Wayland doctor finding when wl-copy is present

If `wl-copy` is already on PATH, `grok doctor` / `/doctor` must not emit
`terminal.wayland-data-control`. There is no Issue and no install note.
If `wl-copy` is missing on Wayland without data-control, doctor keeps a
real Issue and a package install hint that names more than one distro
family. Do not hardcode only apt. Data-control present stays quiet. Do
not fit these tests to a finding that still warns when `wl-copy` is
present.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `wayland_no_data_control_warns` | `diagnose_wayland_data_control(true, false, true)` returns None |
| `xai-grok-pager` `wayland_no_data_control_missing_wl_copy_suggests_install` | Missing `wl-copy` is an Issue with a multi-distro install hint, not apt-only |
| `xai-grok-pager` `wayland_with_data_control_is_quiet` | Data-control present stays quiet even when `wl-copy` is missing |
| `xai-grok-pager` `standalone_wayland_with_wl_copy_is_not_an_issue` | Doctor report path does not emit `terminal.wayland-data-control` when `wl-copy` is on PATH |

```bash
cargo test -p xai-grok-pager --lib -- \
  wayland_no_data_control_warns \
  wayland_no_data_control_missing_wl_copy_suggests_install \
  wayland_with_data_control_is_quiet \
  standalone_wayland_with_wl_copy_is_not_an_issue
```

#### File-level infer-from-path verify

After ACP `search_replace` / `apply_patch`, the edit tool formats and
lints a written `.rs` file as that file. Argv must include the path. It
is not `cargo clippy -p <crate> --lib`, not `cargo fmt -p`, not
`just check`. Other extensions do not get Rust cargo. The command-running
tool still rejects crate-wide cargo. Kill switch: `GROK_SKIP_EDIT_VERIFY=1`.
A restack that drops `util/rust_edit_verify.rs` or these tests is a failed
land. Extra class, not one of the seven numbered land classes.

| path::test | Contract |
|------------|----------|
| `xai-grok-tools` `rustfmt_argv_edition_2024_config_and_absolute_files` | rustfmt argv is file-level (`rustfmt --edition 2024 ... <abs.rs>`), not `cargo fmt -p` |
| `xai-grok-tools` `clippy_argv_lints_the_edited_file_not_crate_lib` | clippy-driver argv includes the written path; not `cargo clippy -p ... --lib` |
| `xai-grok-tools` `clippy_argv_includes_bin_path_not_package_lib` | editing `src/bin/<name>.rs` still lints that path, not crate `--lib` |
| `xai-grok-tools` `clippy_argv_includes_integration_test_path_not_package_lib` | editing `tests/<stem>.rs` still lints that path |
| `xai-grok-tools` `clippy_argv_is_file_level_not_package_lib` | no `-p xai-grok-shell --lib` in the lint argv |
| `xai-grok-tools` `several_rust_writes_run_file_level_clippy_per_file` | flush runs file-level clippy-driver per edited file |
| `xai-grok-tools` `clippy_driver_uses_temp_out_dir_not_the_workspace_root` | clippy-driver `--out-dir` and cwd are a temp dir, not the workspace root |
| `xai-grok-tools` `write_refuses_rmeta_at_workspace_root_and_does_not_create_the_file` | `write` refuses `*.rmeta` at workspace root and does not create the file |
| `xai-grok-tools` `write_refuses_a_out_at_workspace_root_and_does_not_create_the_file` | `write` refuses `a.out` at workspace root |
| `xai-grok-tools` `write_refuses_rust_out_at_workspace_root_and_does_not_create_the_file` | `write` refuses `rust_out` at workspace root |
| `xai-grok-tools` `write_refuses_long_type_dump_at_workspace_root_and_does_not_create_the_file` | `write` refuses `*.long-type-*.txt` at workspace root |
| `xai-grok-tools` `search_replace_refuses_a_out_at_workspace_root_and_does_not_create_the_file` | `search_replace` refuses `a.out` at workspace root |
| `xai-grok-tools` `apply_patch_refuses_add_rmeta_at_workspace_root_and_does_not_create_the_file` | `apply_patch` refuses adding `*.rmeta` at workspace root |
| `xai-grok-tools` `rustc_oneshot_without_out_dir_is_refused_and_does_not_spawn_shell` | `rustc foo.rs` is refused; rustc does not spawn |
| `xai-grok-tools` `rustc_stdin_rust_out_is_refused_and_does_not_spawn_shell` | `rustc -` (writes `rust_out`) is refused |
| `xai-grok-tools` `rustc_dash_o_a_out_at_workspace_root_is_refused_and_does_not_spawn_shell` | `rustc -o a.out` at workspace root is refused |
| `xai-grok-tools` `redirect_rmeta_at_workspace_root_is_refused_and_does_not_spawn_shell` | shell redirect to `*.rmeta` at workspace root is refused |
| `xai-grok-tools` `dangerous_cargo_fmt_all_is_refused_and_does_not_spawn_shell` | `cargo fmt --all` is refused; cargo does not spawn |
| `xai-grok-tools` `dangerous_cargo_fmt_package_without_file_list_is_refused_and_does_not_spawn_shell` | `cargo fmt -p` without a file list is refused |
| `xai-grok-tools` `dangerous_cargo_clippy_all_targets_is_refused_and_does_not_spawn_shell` | `cargo clippy --all-targets` is refused |
| `xai-grok-tools` `dangerous_cargo_clippy_package_all_targets_is_refused_and_does_not_spawn_shell` | `cargo clippy -p ... --all-targets` is refused |
| `xai-grok-tools` `dangerous_cargo_clippy_workspace_is_refused_and_does_not_spawn_shell` | `cargo clippy --workspace` is refused |
| `xai-grok-tools` `dangerous_cargo_test_workspace_is_refused_and_does_not_spawn_shell` | `cargo test --workspace` is refused |
| `xai-grok-tools` `dangerous_cargo_nextest_run_without_package_or_filter_is_refused_and_does_not_spawn_shell` | bare `cargo nextest run` is refused |
| `xai-grok-tools` `dangerous_cargo_test_package_lib_filter_is_not_refused` | honest `cargo test -p <crate> --lib <filter>` still runs |
| `xai-grok-tools` `honest_package_lib_filter_is_not_refused` | parser-only: same honest `cargo test -p --lib <filter>` is not refused |
| `xai-grok-tools` `listed_file_fmt_is_not_refused` | parser-only: rustfmt with an explicit file list is not refused |
| `xai-grok-tools` `env_prefixed_fmt_all_is_refused` | parser-only: env-prefixed `cargo fmt --all` is still refused |

```bash
cargo test -p xai-grok-tools --lib rust_edit_verify
cargo test -p xai-grok-tools --lib compiler_probe_junk
cargo test -p xai-grok-tools --lib dangerous_cargo
```

#### `from_config` cold catalog

`resolve_from_config_no_config` is the DOGE theme miss. It is **not** this
contract.

Empty `models_cache.json` is a miss in code (`load_fresh` returns `None` when
`models` is empty). That branch has no named test. Do not claim it is
cargo-proven.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `from_config_without_prefetch_produces_usable_catalog` | `ModelsManager::from_config` with no prefetch still produces a usable bundled catalog and does not claim a real fetched catalog |

```bash
cargo test -p xai-grok-shell --lib -- from_config_without_prefetch_produces_usable_catalog
```

#### `/rebuild` SHA-aware peer relaunch

Fail-does-not-signal alone is not SHA-aware identity.

| path::test | Contract |
|------------|----------|
| `failed_install_must_not_replace_or_signal_peers` | Failed `/rebuild` install must not replace the binary or SIGUSR1 peers |
| `build_fail_does_not_signal_leaders` | A failed `/rebuild` build must not SIGUSR1 leaders |
| `parse_version_output_extracts_identity` | Parses `grok-oss` semver plus git SHA |
| `peer_relaunch_accepts_same_semver_different_sha` | Same semver plus a different SHA is newer |
| `peer_relaunch_declines_equal_identity_on_same_path` | Equal identity on the same path does not loop |
| `peer_relaunch_accepts_deleted_inode_even_when_identity_equal` | Deleted inode still relaunches |
| `leader_is_older_than_same_semver_git_sha_identity` | Leader older-than uses same-semver git SHA identity |
| `rebuild_must_exec_workspace_binary_not_stale_cargo_bin` | Leftover cargo-bin `1.0.3 (157f1746)` is not an acceptable `/rebuild` exec target when this workspace SHA differs |
| `installed_identity_must_match_workspace_git_sha` | Installed identity SHA must equal workspace `git rev-parse --short=12 HEAD` before fleet signal |
| `tui_rebuild_starts_from_session_workspace_not_process_cwd` | TUI `/rebuild` compiles from the session workspace, not process cwd |

```bash
cargo test -p xai-grok-update --lib -- failed_install_must_not_replace_or_signal_peers \
  build_fail_does_not_signal_leaders parse_version_output_extracts_identity \
  peer_relaunch_accepts_same_semver_different_sha \
  peer_relaunch_declines_equal_identity_on_same_path \
  peer_relaunch_accepts_deleted_inode_even_when_identity_equal \
  rebuild_must_exec_workspace_binary_not_stale_cargo_bin \
  installed_identity_must_match_workspace_git_sha
cargo test -p xai-grok-pager --lib -- tui_rebuild_starts_from_session_workspace_not_process_cwd
cargo test -p xai-grok-shell --lib -- leader_is_older_than_same_semver_git_sha_identity
```

#### `/rebuild` signals every live grok-oss PID

SHA-aware fail-does-not-signal plus version-plus-SHA identity can stay green
while the all-PID target list disappears. After a successful install, TUI
`/rebuild` SIGUSR1s every other live grok-oss TUI PID in `active_sessions.json`
(dedupe by PID). Two windows on the same `session_id` both get a signal. Self,
dead, and non-grok PIDs are skipped. These helper tests are recon defense, not
a new implementation. There is no catalog test that
`rebuild_and_relaunch_with_progress` itself calls the peer walk.

| path::test | Contract |
|------------|----------|
| `xai-grok-update` `rebuild_signals_each_pid_after_composite_key` | Two live grok-oss PIDs on the same `session_id` are both signal targets (dedupe by PID, not by session) |
| `xai-grok-update` `peer_pids_to_signal_excludes_self_dead_and_non_grok` | Peer list is other live grok-oss PIDs only (not self, not dead, not non-grok) |

```bash
cargo test -p xai-grok-update --lib -- rebuild_signals_each_pid_after_composite_key \
  peer_pids_to_signal_excludes_self_dead_and_non_grok
```

#### `/rebuild` restarts every running grok-oss process and resumes in-flight tasks

Sending SIGUSR1 is not enough when the peer never claims that signal. The
default action kills the process. `/rebuild` gracefully restarts every
running grok-oss process, including peers that did not receive the command.
Each peer claims SIGUSR1, re-execs onto the new binary, and resumes every
in-flight task the same way a network interruption resumes it. The relaunch
continues that task. A session that has restored its context still continues
the task that was in flight. Prompt write-ahead log, unsent composer draft,
and `pending_prompts.json` stay. Unstaged work is not the rebuild source.
This test was not executed in the session that added it.

| path::test | Contract |
|------------|----------|
| `rebuild_restarts_every_running_grok_oss_process_and_resumes_in_flight_tasks_like_a_network_interruption` | `/rebuild` restarts every running grok-oss process and each in-flight task resumes like a network interruption |

```bash
cargo test -p xai-grok-pager --lib -- rebuild_restarts_every_running_grok_oss_process_and_resumes_in_flight_tasks_like_a_network_interruption
```

#### Nucleo reuse-per-root

Per-matcher pool size `NUM_NUCLEO_THREADS = 2` is shipped in code. No `fn`
asserts `Some(2)`.

| path::test | Contract |
|------------|----------|
| `repeated_open_without_close_keeps_one_search_per_root` | Many opens without `close` keep one live matcher per root |
| `distinct_roots_each_keep_one_search` | Distinct roots each keep one search |
| `get_results_does_not_keep_a_stale_search_alive` | Poll-only `get_results` does not refresh the stale timer |

```bash
cargo test -p xai-grok-workspace --lib -- repeated_open_without_close_keeps_one_search_per_root \
  distinct_roots_each_keep_one_search get_results_does_not_keep_a_stale_search_alive
```

#### Aborted thinking is not the live turn

Pause with no `[stop]` must not freeze a truncated user-facing draft inside
an expanded thought. Empty instant leftovers must not paint `Thought for 0.0s`.
Internal "the user is asking me..." is reasoning, not the answer.

| path::test | Contract |
|------------|----------|
| `abort_turn_does_not_present_aborted_user_facing_draft_as_the_live_turn` | Thinking chrome must not present an aborted user-facing draft as the live turn |
| `abort_turn_omits_instant_empty_thinking_so_thought_for_zero_does_not_paint` | Thought for 0.0s must not paint as a real thought block (omit or merge) |
| `abort_turn_collapses_truncated_draft_out_of_expanded_thinking` | After pause, do not leave a truncated assistant draft in expanded thinking |
| `abort_turn_keeps_internal_reasoning_out_of_the_assistant_answer` | Internal reasoning must not leak as the assistant answer |
| `thought_chunk_peels_trailing_user_facing_draft_while_streaming` | A reply that leaked into thought chunks is peeled while streaming |
| `collapsed_header_never_paints_thought_for_zero_point_zero_seconds` | Collapsed header never paints `0.0s` |
| `aborted_thinking_finished_display_mode_is_collapsed_even_when_always_expand_is_on` | Aborted thinking collapses even when always-expand is on |
| `peel_trailing_user_facing_draft_keeps_internal_reasoning` | Peel keeps "the user is asking me..." and drops "Hey, sorry..." |
| `aborted_mixed_thought_expanded_body_omits_user_facing_draft` | Expanded aborted body does not include the half-apology |

```bash
cargo test -p xai-grok-pager --lib -- abort_turn_does_not_present_aborted_user_facing_draft_as_the_live_turn \
  abort_turn_omits_instant_empty_thinking_so_thought_for_zero_does_not_paint \
  abort_turn_collapses_truncated_draft_out_of_expanded_thinking \
  abort_turn_keeps_internal_reasoning_out_of_the_assistant_answer \
  thought_chunk_peels_trailing_user_facing_draft_while_streaming \
  collapsed_header_never_paints_thought_for_zero_point_zero_seconds \
  aborted_thinking_finished_display_mode_is_collapsed_even_when_always_expand_is_on \
  peel_trailing_user_facing_draft_keeps_internal_reasoning \
  aborted_mixed_thought_expanded_body_omits_user_facing_draft
```

#### Pause / Clear finished chrome

| path::test | Contract |
|------------|----------|
| `work_control_chrome_matrix_pause_not_cancel_stop_not_pause` | Pause is not cancel; stop is not pause |
| `pause_button_click_dispatches_global_pause_not_cancel` | Pause click is global pause, not cancel |
| `idle_with_subagents_paints_pause_and_stop_hits` | Idle with live subagents still paints pause and stop hits |
| `global_paused_idle_paints_resume_not_stop` | Global-paused idle paints resume, not stop |
| `clear_finished_action_idle_is_quiet_not_neon_green_or_magenta` | Clear finished idle paint is quiet secondary, not neon green or magenta |
| `clear_finished_click_does_not_open_subagent` | Clear finished click does not open a subagent |

```bash
cargo test -p xai-grok-pager --lib -- work_control_chrome_matrix_pause_not_cancel_stop_not_pause \
  pause_button_click_dispatches_global_pause_not_cancel \
  idle_with_subagents_paints_pause_and_stop_hits \
  global_paused_idle_paints_resume_not_stop \
  clear_finished_action_idle_is_quiet_not_neon_green_or_magenta \
  clear_finished_click_does_not_open_subagent
```

#### Enter and double-click expand hidden blocks

After selecting a collapsed or hidden transcript block (image attachment
ellipsis, and other hidden blocks the product folds), Enter expands it, same
as `:expand`. Double-click on that collapsed block also expands it. Composer
Enter with text still sends.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `enter_on_selected_collapsed_image_prompt_expands` | Enter on a selected collapsed `[Image #1]` user prompt expands it, same as `:expand` |
| `xai-grok-pager` `enter_on_selected_collapsed_tool_expands` | Enter on a selected collapsed tool block expands it |
| `xai-grok-pager` `double_click_on_collapsed_image_prompt_expands` | Double-click on a collapsed `[Image #1]` block expands hidden content |
| `xai-grok-pager` `composer_enter_with_text_still_sends_when_collapsed_image_is_selected` | Composer Enter with text still sends and does not expand the selected collapsed image |

```bash
cargo test -p xai-grok-pager --lib -- enter_on_selected_collapsed_image_prompt_expands \
  enter_on_selected_collapsed_tool_expands \
  double_click_on_collapsed_image_prompt_expands \
  composer_enter_with_text_still_sends_when_collapsed_image_is_selected
```

#### User-guide fork pins (beyond class 1 resume and class 7 skills)

The shared guide is not in `FORK_PATHS`. A guide with zero `/limits` hits is a
failed land (prose sniff; no dedicated hit-count `fn`). SuperGrok is paid.

| path::test | Contract |
|------------|----------|
| `user_guide_does_not_claim_automatic_host_hop_is_unshipped` | Guide does not claim hop after included SuperGrok period limits are full is unshipped |
| `user_guide_names_token_economy_spend_order` | Guide names spend order: included SuperGrok period limits, then SuperGrok dollar credits, then console team prepaid / console API credits |
| `user_guide_limits_names_fail_open_and_named_commands` | Guide names fail-open (client 100% / remaining 0 / $0 must not mark SuperGrok used up) plus stay-supergrok, use-console, meter, refresh, and limits_pins.json. grok-oss limits is not xAI billing truth |

```bash
cargo test -p xai-grok-pager --lib -- user_guide_does_not_claim_automatic_host_hop_is_unshipped \
  user_guide_names_token_economy_spend_order \
  user_guide_limits_names_fail_open_and_named_commands
```

#### Seeded custom model on `session/load` stays Chat Completions

`session/load` keeps a seeded custom model id on Chat Completions. It does
not remap that slug onto the default grok-4.5 Responses catalog entry.
grok-4.5 itself still uses Responses. SuperGrok is paid. This is not
last-session on start.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `keep_unverified_persisted_model_keeps_seeded_custom_slug` | A persisted slug that is not in the catalog and is not `grok-*` stays as-is |
| `xai-grok-shell` `seeded_test_model_keeps_chat_completions_backend` | Seeded `test-model` sampling config and apply fallback stay Chat Completions |
| `xai-grok-shell` **integration** `test_image_strip_recovery::poisoned_image_session_recovers_within_the_failing_turn` | After `session/load`, a 400 `invalid_image` strips in the same turn |

```bash
cargo test -p xai-grok-shell --lib -- keep_unverified_persisted_model_keeps_seeded_custom_slug \
  seeded_test_model_keeps_chat_completions_backend
cargo test -p xai-grok-shell --test test_image_strip_recovery -- \
  poisoned_image_session_recovers_within_the_failing_turn
```

#### Baked default is Grok 4.6 at medium

Fork contract change. Upstream baked default is still grok-4.5 plus high.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `baked_default_is_grok_46_medium_fork_contract` | Baked `default_model()` is `grok-4.6` at medium reasoning effort |

```bash
cargo test -p xai-grok-shell --lib -- baked_default_is_grok_46_medium_fork_contract
```

#### Soft plan present is a real right-side pane

A 75% centered overlay is a failed land for default soft park.

| path::test | Contract |
|------------|----------|
| `plan_soft_park_docks_right_not_centered_overlay` | Soft park docks on the right, not a 75% centered overlay |
| `plan_soft_park_draw_right_pane_matches_side_panel_status` | Right-pane geometry matches **Side panel open** |
| `plan_row_click_does_not_enter_commenting` | A plan row click does not enter Commenting |
| `plan_loop_status_does_not_claim_side_panel_when_viewer_closed` | Status does not claim Side panel open when the viewer is closed |
| `plan_preview_ctrl_z_restores_wiped_human_box` | Preview-focused Ctrl+Z restores a wiped Human box |
| `plan_preview_key_treats_shift_enter_as_composer_text` | Preview Shift+Enter reaches the Human box; overlay copy/clarify/approve do not steal it |
| `plan_preview_shift_enter_inserts_newline_when_composer_multiline_on` | Preview Shift+Enter inserts a newline when `[ui] composer_multiline` is on |
| `plan_preview_shift_enter_sends_when_composer_multiline_off` | Preview Shift+Enter sends when `[ui] composer_multiline` is false |
| `plan_preview_session_multiline_shift_enter_sends` | Preview session Multiline Shift+Enter sends; Enter still inserts a newline |
| `composer_multiline_off_shift_enter_sends_not_newline` | Main Human box Shift+Enter sends when `[ui] composer_multiline` is false |
| `composer_multiline_on_shift_enter_inserts_newline` | Main Human box Shift+Enter inserts a newline when the persist flag is on |
| `composer_shift_enter_inserts_newline_and_does_not_submit` | Composer Shift+Enter inserts a newline and does not submit, including at the end of the last line and when session Multiline is on. Bare Enter at the end of the last line still submits (idle send / mid-turn interject). Do not steal #85. After Shift+Enter the composer still has the text plus newline |
| `kitty_csi_u_shift_enter_inserts_newline_and_does_not_submit` | Kitty CSI-u Shift+Enter (`CSI 13;2u` / crossterm Enter+SHIFT) inserts a newline and does not submit. Bare Enter at the end of the last line still submits. Do not steal #85 |
| `remote_tmux_alacritty_et_still_requests_keyboard_enhancement` | Remote ET_VERSION + tmux + alacritty still requests kitty keyboard flags so SHIFT survives et+tmux, even when the live probe fails and global `extended-keys` is off |
| `local_probe_failure_still_skips_keyboard_enhancement` | Local (non-SSH) probe miss still skips pushing kitty flags |
| `vscode_over_et_still_skips_keyboard_enhancement` | VS Code integrated terminal still skips kitty flags even over Eternal Terminal |
| `enable_extended_keys_uses_session_set_option` | Session-level `tmux set-option extended-keys on` (no `-g`); doctor still offers the global tmux.conf fix |
| `shift_enter_csi_u_is_kitty_encoding` | Product constant for Shift+Enter CSI-u is `CSI 13;2u` |
| `kitty_disambiguate_event_types_push_is_tracked` | wrap tracks child CSI > 3u PushKeyboardEnhancementFlags and restores CSI < u |
| `kitty_csi_u_shift_enter_key_report_is_not_a_push` | wrap treats CSI 13;2u as a key report, not a kitty stack push |
| `csi_kitty_disambiguate_push_and_shift_enter_report_pass_through` | wrap forwards CSI > 3u and CSI 13;2u; only the push is restored |
| `plan_prompt_ctrl_z_restores_wiped_human_box` | Prompt-focused Ctrl+Z restores a wiped Human box |
| `preview_typed_comment_rides_along_on_approve` | Preview type-after-park notes ride along with Approve |
| `prompt_tab_typed_comment_rides_along_on_approve` | Tab to Prompt then Approve still sends typed notes |
| `esc_with_human_box_draft_keeps_feedback_draft` | Esc/close keeps a Human-box draft |
| `tab_preview_prompt_keeps_human_box_draft` | Tab Preview and Prompt keeps a Human-box draft |
| `exit_with_human_box_draft_does_not_drop_unsent_text` | Exit does not silently drop unsent Human-box text |
| `approve_with_composer_comments_sends_one_human_line` | Approve with notes is one wrapped Human line |
| `empty_approve_does_not_send_composer_as_second_prompt` | Empty Approve does not invent review comments |
| `resume_restore_keeps_revise_box_draft` | Isolated present Approve does not consume a restored draft |
| `plan_human_box_keystroke_burst_does_not_flush_unsent_draft_every_char` | Plan Human-box typing does not persist every character |
| `main_composer_keystroke_burst_does_not_flush_unsent_draft_every_char` | Main prompt typing does not persist every character |
| `plan_human_box_keystroke_burst_does_not_append_prompt_wal` | Plan Human-box typing does not append WAL or rewrite the queue |
| `main_composer_keystroke_burst_does_not_append_prompt_wal` | Main prompt typing does not append WAL or rewrite the queue |
| `idle_plan_overlay_does_not_demand_fast_ticks` | Idle parked plan pane does not spin the 30fps loop |
| `plan_overlay_repeat_prepare_at_same_width_does_not_rebuild_markdown` | Same-width paints do not re-scan a 240k plan |
| `xai-grok-shell` `keystroke_burst_does_not_flush_unsent_draft_every_char` | Unsent-draft debounce skips writes inside the window |

```bash
cargo test -p xai-grok-pager --lib -- \
  plan_soft_park_docks_right_not_centered_overlay \
  plan_soft_park_draw_right_pane_matches_side_panel_status \
  plan_row_click_does_not_enter_commenting \
  plan_loop_status_does_not_claim_side_panel_when_viewer_closed \
  plan_preview_ctrl_z_restores_wiped_human_box \
  plan_preview_key_treats_shift_enter_as_composer_text \
  plan_preview_shift_enter_inserts_newline_when_composer_multiline_on \
  plan_preview_shift_enter_sends_when_composer_multiline_off \
  plan_preview_session_multiline_shift_enter_sends \
  composer_multiline_off_shift_enter_sends_not_newline \
  composer_multiline_on_shift_enter_inserts_newline \
  composer_shift_enter_inserts_newline_and_does_not_submit \
  kitty_csi_u_shift_enter_inserts_newline_and_does_not_submit \
  plan_prompt_ctrl_z_restores_wiped_human_box \
  preview_typed_comment_rides_along_on_approve \
  prompt_tab_typed_comment_rides_along_on_approve \
  esc_with_human_box_draft_keeps_feedback_draft \
  tab_preview_prompt_keeps_human_box_draft \
  exit_with_human_box_draft_does_not_drop_unsent_text \
  approve_with_composer_comments_sends_one_human_line \
  empty_approve_does_not_send_composer_as_second_prompt \
  resume_restore_keeps_revise_box_draft \
  plan_human_box_keystroke_burst_does_not_flush_unsent_draft_every_char \
  main_composer_keystroke_burst_does_not_flush_unsent_draft_every_char \
  plan_human_box_keystroke_burst_does_not_append_prompt_wal \
  main_composer_keystroke_burst_does_not_append_prompt_wal \
  idle_plan_overlay_does_not_demand_fast_ticks \
  plan_overlay_repeat_prepare_at_same_width_does_not_rebuild_markdown
cargo test -p xai-grok-shell --lib -- keystroke_burst_does_not_flush_unsent_draft_every_char
cargo test -p xai-grok-shared --lib -- composer_multiline_defaults_on
cargo test -p xai-grok-pager-render --lib -- prime_applies_composer_multiline_from_ui \
  remote_tmux_alacritty_et_still_requests_keyboard_enhancement \
  local_probe_failure_still_skips_keyboard_enhancement \
  vscode_over_et_still_skips_keyboard_enhancement \
  enable_extended_keys_uses_session_set_option \
  shift_enter_csi_u_is_kitty_encoding
cargo test -p xai-grok-pager --test settings_e2e -- composer_multiline
```

#### Plan-review and Linux prompt screenshot paste

| path::test | Contract |
|------------|----------|
| `event_paste_plan_commenting_empty_defers_clipboard_image_probe` | Empty plan-comment `Event::Paste` defers a clipboard image probe |
| `plan_feedback_ctrl_v_defers_clipboard_image_probe` | Plan-review Ctrl+V defers a clipboard image probe |
| `agent_empty_bracketed_paste_defers_probe_for_clipboard_image` | Empty agent `Event::Paste` defers a probe on every OS |
| `approve_or_revise_drains_plan_composer_images` | Approve / Revise drain composer image chips |

```bash
cargo test -p xai-grok-pager --lib -- \
  event_paste_plan_commenting_empty_defers_clipboard_image_probe \
  plan_feedback_ctrl_v_defers_clipboard_image_probe \
  agent_empty_bracketed_paste_defers_probe_for_clipboard_image \
  approve_or_revise_drains_plan_composer_images
```

#### Live chrome names SuperGrok dollar credits

Wire JSON field `supergrok_extras` may stay. Human chrome must not nickname SuperGrok dollar credits.

| path::test | Contract |
|------------|----------|
| `compact_status_supergrok_on_dollar_credits_shows_dollars_not_free_period_pct` | Compact meter paints SuperGrok dollar credits, not a nickname |
| `format_supergrok_session_with_weekly_and_dollar_credits` | `/limits` human text says SuperGrok dollar credits |

```bash
cargo test -p xai-grok-pager --lib -- \
  compact_status_supergrok_on_dollar_credits_shows_dollars_not_free_period_pct \
  format_supergrok_session_with_weekly_and_dollar_credits
```

#### No two live same-description Subagent rows

Product spawn rejects a second live same-description Task child. Unlimited retry never paints `4294967295`.

| path::test | Contract |
|------------|----------|
| `live_subagent_list_does_not_show_two_rows_with_the_same_description` | Live Subagents list keeps one same-description row |
| `task_spawn_rejects_or_replaces_second_live_same_description` | Second live same-description spawn is rejected |
| `format_activity_label_unlimited_retry_has_no_u32_max_fraction` | Unlimited retry paints `Retrying (1)`, not `1/4294967295` |
| `implement_effort_two_does_not_spawn_two_review_rows_unless_operator_asked` | Implement effort 2 is thoroughness, not two Review rows |

```bash
cargo test -p xai-grok-pager --lib -- \
  live_subagent_list_does_not_show_two_rows_with_the_same_description \
  format_activity_label_unlimited_retry_has_no_u32_max_fraction
cargo test -p xai-grok-tools --lib -- task_spawn_rejects_or_replaces_second_live_same_description
cargo test -p xai-grok-agent --lib -- implement_effort_two_does_not_spawn_two_review_rows_unless_operator_asked
```

#### L1 Subagents list is L2-only

L1 live chrome shows L2 coordinators only. Each L2 row may append a live
L3 count. L3 specialists do not get their own L1 rows or names.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `live_subagent_list_shows_only_l2_and_reports_live_l3_count` | Live list is L2-only and reports a live L3 count |
| `xai-grok-pager` `l2_row_shows_live_l3_count_not_specialist_names` | Tasks pane L2 row shows `N specialists`, not L3 names |

```bash
cargo test -p xai-grok-pager --lib -- \
  live_subagent_list_shows_only_l2_and_reports_live_l3_count \
  l2_row_shows_live_l3_count_not_specialist_names
```

#### Live Subagents list is still-running only

Host exit sets `finished` the same turn. Kill `already_exited` still
dismisses the paused Implementer overlay. `/rebuild` occupancy restore
must not un-finish or revive a dead host. Header, Subagents N, and footer
N subagents share one running-only filter.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `kill_already_exited_dismisses_paused_implementer_overlay` | already_exited kill drops the paused Implementer overlay |
| `xai-grok-pager` `restore_nested_occupancy_does_not_unfinish_or_revive_dead_host` | occupancy restore does not un-finish or revive a dead host |
| `xai-grok-pager` `running_count_matches_listed_live_l2_not_l3` | one count: listed live L2 rows, not L2 plus L3 |

```bash
cargo test -p xai-grok-pager --lib -- \
  kill_already_exited_dismisses_paused_implementer_overlay \
  restore_nested_occupancy_does_not_unfinish_or_revive_dead_host \
  running_count_matches_listed_live_l2_not_l3
```

#### Compacting Subagents row `[↗]` still opens

A Compacting row still opens on `[↗]` on any painted row, including the
top and the last. `[X]` on a Compacting row still kills. AutoCompactStarted
does not auto-steal the parent TUI.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `click_tasks_open_on_compacting_row_opens_subagent` | Compacting `[↗]` opens the L2 window |
| `xai-grok-pager` `click_tasks_open_on_last_painted_row_opens_subagent` | last painted `[↗]` still opens |
| `xai-grok-pager` `click_tasks_kill_on_compacting_row_emits_kill` | Compacting `[X]` still kills |
| `xai-grok-pager` `open_subagent_fullscreen_sets_active_while_child_is_auto_compacting` | Operator open sets the overlay while AutoCompacting |

```bash
cargo test -p xai-grok-pager --lib -- \
  click_tasks_open_on_compacting_row_opens_subagent \
  click_tasks_open_on_last_painted_row_opens_subagent \
  click_tasks_kill_on_compacting_row_emits_kill \
  open_subagent_fullscreen_sets_active_while_child_is_auto_compacting
```

#### Nested L2 measured tokens (not billing meters)

Subagents list shows a compact count with an implicit unit (for example
`53.4k`, `90k`, `112.6k`) from present plus past nested usage. Operator-visible
chrome must omit the word `tokens` (truncation must not become `112.6k
token...`; Iso must not show `112.6k tokens`), must not contain `measured`,
and must not paint a raw integer like 53407. Each L2 row is a live atomic
total of that L2's present plus past usage, including every specialist it
spawned, with each unit counted once. Specialists still show separately.
Parent `239K / 500K` is the L1 window and must not add nested windows.
`sum_live_nested_session_windows` adds each live nested session once and
does not double-count an L3 that already has its own window. List paint
uses the live `SubagentProgress` sample, not the tracker high-water, so
compact cannot leave a stale leftover. The next paint live-updates from
the current atomic token counters and is not a snapshot frozen until spawn
or exit. The L1 footer stays the L1 window (`270K` / `↓270k`) and must not
sum L2 plus L3 twice. grok-oss sqlite ULID session rows record nested
spend once (an L3 already inside the L2 total is not a second row, and
there is no third summed row). The nested
accumulator is still an `AtomicU64` high-water (`fetch_max`) for TECH.md so
concurrent ACP usage ticks do not race. Grok OSS: this map is not upstream
xAI. Layout must not read the session transcript jsonl. TECH.md records
spawn, usage tick, and L2 exit, including the measured number in the table.
Those counts are not included SuperGrok period limits, not SuperGrok dollar
credits, and not console team prepaid / console API credits.
`format_subagent_label` calls `format_subagent_label_parts` so
`format_measured_tokens_suffix` is used in the shipped lib.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `subagents_list_omits_the_word_tokens` | Subagents list paints `112.6k` and omits the word tokens |
| `xai-grok-pager` `subagents_list_l2_row_is_present_plus_past_atomic_total_including_specialists` | L2 row is `140k` for present 25000 plus past 65000 plus specialist 50000; specialist row stays `50k`; not 190000 |
| `xai-grok-pager` `nested_compact_keeps_present_plus_past_without_double_counting_the_surviving_window` | Compact 90000 to 25000 keeps past 65000 so present plus past is 90000, then 40000 present is 105000 |
| `xai-grok-pager` `nested_specialist_windows_are_not_double_counted_in_the_total` | Live nested sum is 140000 (L2 90k plus L3 50k), not 190000 |
| `xai-grok-pager` `l2_row_paints_present_plus_past_atomic_total_including_specialists` | Subagents list L2 paint is `140k` including specialists; L3 paint stays `50k` |
| `xai-grok-pager` `parent_context_chip_is_l1_window_and_does_not_add_nested_windows` | Parent chip is `239K / 500K` and is not `379K / 500K` |
| `xai-grok-pager` `format_live_subagents_list_row_uses_live_sample_not_tracker_high_water` | After a 90000 high-water, a live 40100 sample paints `40.1k`, not a stale `90k` |
| `xai-grok-pager` `subagents_list_truncation_does_not_split_compact_count` | Long job name plus activity still paints `112.6k` in its own span and never `token...` |
| `xai-grok-pager` `subagents_list_shows_measured_tokens_per_nested_l2` | After spawn and a 53407 usage tick, the Subagents list row contains `53.4k`, does not contain `tokens`, does not contain `measured`, and does not contain `53407` |
| `xai-grok-pager` `format_subagents_list_description_shows_measured_tokens_suffix` | Shared description helper paints `12.4k` after a 12400 usage tick, does not contain `tokens` or `measured`, and omits the suffix before the first tick |
| `xai-grok-pager` `format_subagent_label_shows_measured_tokens_suffix` | Operator-visible `format_subagent_label` description contains `12.4k` after an in-memory 12400 usage tick and does not contain `tokens` or `measured` |
| `xai-grok-pager` `tech_md_write_records_measured_tokens_on_spawn_usage_tick_and_l2_exit` | Temp TECH.md has the measured number, L1 to L2 to L3 tree, aspect table columns, and the not-billing-meters sentence |
| `xai-grok-pager` `subagents_list_layout_does_not_read_chat_history_jsonl` | Paint takes in-memory counts only and does not open the session transcript file |
| `xai-grok-pager` `concurrent_nested_l2_usage_ticks_keep_atomic_u64_high_water` | Concurrent 10232 and 8000 usage ticks keep high-water 10232 on AtomicU64; Subagents row contains `10.2k`, does not contain `tokens` or `measured`, and does not contain `10232` |
| `xai-grok-pager` `subagents_list_and_compact_chrome_live_update_from_current_atomic_counters_not_a_frozen_snapshot` | After 90000, the next paint of a 40100 live sample is `40.1k`, not a frozen `90.0k`. live-update from the current atomic token counters. Not a snapshot |
| `xai-grok-pager` `footer_down_arrow_270k_is_l1_window_and_does_not_sum_l2_plus_l3_twice` | L1 chip and footer stay `270K` / `270k` when nested L2 is 442200 and L3 is 85600. must not sum L2 plus L3 twice |
| `xai-grok-shell` `grok_oss_sqlite_ulid_rows_record_nested_l2_and_l3_spend_once` | ULID session rows. Nested spend is recorded once. No third summed row |

```bash
cargo test -p xai-grok-pager --lib -- \
  subagents_list_omits_the_word_tokens \
  subagents_list_l2_row_is_present_plus_past_atomic_total_including_specialists \
  nested_compact_keeps_present_plus_past_without_double_counting_the_surviving_window \
  nested_specialist_windows_are_not_double_counted_in_the_total \
  l2_row_paints_present_plus_past_atomic_total_including_specialists \
  parent_context_chip_is_l1_window_and_does_not_add_nested_windows \
  format_live_subagents_list_row_uses_live_sample_not_tracker_high_water \
  subagents_list_truncation_does_not_split_compact_count \
  subagents_list_shows_measured_tokens_per_nested_l2 \
  format_subagents_list_description_shows_measured_tokens_suffix \
  format_subagent_label_shows_measured_tokens_suffix \
  tech_md_write_records_measured_tokens_on_spawn_usage_tick_and_l2_exit \
  subagents_list_layout_does_not_read_chat_history_jsonl \
  concurrent_nested_l2_usage_ticks_keep_atomic_u64_high_water \
  subagents_list_and_compact_chrome_live_update_from_current_atomic_counters_not_a_frozen_snapshot \
  footer_down_arrow_270k_is_l1_window_and_does_not_sum_l2_plus_l3_twice
```

The sqlite test is `just test-remote -p xai-grok-shell --lib grok_oss_sqlite_ulid_rows_record_nested_l2_and_l3_spend_once` because that contract lives in `xai-grok-shell` and the filter above is pager-only.

#### Nested overlay hang, duplicate prompt, L3 click (Surmount / grok-oss fork)

Finished nested L2/L3 must not leave L1 on `Waiting for the model` with a
running timer. That string is also the live sampler wait. Chrome must
distinguish live nested wait, live sampler / `TurnRunning` with no
completed-wait fallthrough, queued `pending_prompts` (1 queued while
nested still running), and false wait after nested ids already
completed. Do not call that string a hang without evidence. `/unstick`
stays operator-invoked. The same Human prompt, including `[Image #1]`,
must paint once after send. Overlay chrome that names a live L3 must
open that session view on click. `/dashboard` must not merge with
`/running`. Finished overlay elapsed must freeze at host
`SubagentFinished.duration_ms` (54m34s), not a later spawn-wall clock
(1h14m). L2 finish must surface on L1 without opening the overlay.
After `info.finished`, `AutoCompactStarted` must not set live compact.
Named tests are Surmount / grok-oss fork contracts.

| path::test | Contract |
|------------|----------|
| `parent_must_not_wait_for_the_model_after_waited_nested_already_completed` | Parent wait on a completed nested id must not stay Waiting for the model |
| `waiting_for_the_model_is_not_idle_when_nested_subagent_still_running` | Live nested wait is not idle and is not the sampler hang string |
| `waiting_for_the_model_is_not_idle_when_prompt_is_queued` | 1 queued plus nested still running is not idle |
| `task_output_wait_clears_after_waited_nested_agent_completes` | Satisfied nested wait must not fall through to Waiting for the model |
| `named_task_output_wait_clears_after_waited_nested_agent_completes` | Named finished nested wait must not paint Waiting for the model |
| `nested_overlay_drops_responding_after_child_acp_turn_completes` | Finished nested overlay freezes elapsed and drops live Responding / pause-stop |
| `nested_overlay_write_clears_running_after_completed_handle_update` | Overlay Write of remaining-work markdown must not keep Running after completed handle_update |
| `write_tool_call_completed_clears_pending_running_activity` | Write ToolCall Completed (not only ToolCallUpdate) finishes pending Running |
| `stale_write_tool_running_drops_activity_after_bound` | Lost Write completion drops Running chrome after the short bound |
| `cancel_resend_cap_finishes_cancelling_overlay_turn` | Cancel of a plan-mode or overlay turn finishes in a bounded way after the resend cap |
| `cancel_plan_mode_turn_with_queue_row_does_not_leave_cancelling_after_cancel_returns` | Plan-mode cancel with a live queue row must not leave Cancelling after the cancel path returns |
| `stop_during_cancelling_finishes_cancel` | `[stop]` during Cancelling finishes cancel; Human box takes typing; queue #1 does not pin Cancelling |
| `plan_present_xejk_type_in_human_box_even_while_cancelling` | Idle or cancelling plan present types x/e/j/k in the Human box; empty Enter never Approves; stop still stops |
| `nested_overlay_title_elapsed_matches_host_subagent_finished_duration` | Overlay title elapsed equals host `duration_ms` (54m34s), not spawn-wall 1h14m |
| `reopening_finished_nested_overlay_does_not_start_climbing_title_clock` | Reopening a finished overlay must idle the child and keep host duration |
| `subagents_live_list_drops_responding_after_subagent_finished` | Live Subagents list must not keep Responding after `SubagentFinished` |
| `finished_nested_agent_is_not_painted_responding_with_a_climbing_timer_and_live_cell_is_not_0k_after_tool_work` | Finished nested agent is not painted Responding with a climbing timer; live status cell is not 0K/0K after tool work when usage.jsonl has input_tokens |
| `vacant_occupancy_restore_drops_responding_when_meta_says_host_exited` | Vacant occupancy restore of a host that already exited must not stay painted Responding |
| `l2_finish_surfaces_to_l1_without_opening_nested_overlay` | L2 finish surfaces on the parent session; wait tool completes |
| `wait_on_completed_nested_id_missing_from_map_does_not_stay_running` | Completed nested id missing from the map is not treated as still running |
| `silent_subagent_completed_wake_surfaces_turn_completed` | Silent `subagent-completed-*` wake still paints TurnCompleted |
| `auto_compact_started_after_subagent_finished_does_not_set_live_compact_activity` | Finished nested session must not apply a new AutoCompactStarted |
| `overlay_nested_status_click_opens_l3_session_view` | Overlay L3 status click opens that specialist view |
| `interjection_echo_does_not_duplicate_last_human_prompt` | Optimistic Human line plus echo must not duplicate `[Image #1]` |
| `image_interject_leaves_one_prompt_and_empty_queue` | After image interject the prompt appears once and is not leftover in the queue |
| `after_rebuild_or_resume_plus_plan_exit_follow_up_must_not_wait_for_the_model_with_no_sampler` | After /rebuild or resume plus Plan Exit, a plan-composer follow-up must not leave Waiting for the model with no sampler / no first token |

```bash
cargo test -p xai-grok-pager --lib -- \
  parent_must_not_wait_for_the_model_after_waited_nested_already_completed \
  waiting_for_the_model_is_not_idle_when_nested_subagent_still_running \
  waiting_for_the_model_is_not_idle_when_prompt_is_queued \
  task_output_wait_clears_after_waited_nested_agent_completes \
  named_task_output_wait_clears_after_waited_nested_agent_completes \
  nested_overlay_drops_responding_after_child_acp_turn_completes \
  nested_overlay_write_clears_running_after_completed_handle_update \
  write_tool_call_completed_clears_pending_running_activity \
  stale_write_tool_running_drops_activity_after_bound \
  cancel_resend_cap_finishes_cancelling_overlay_turn \
  cancel_plan_mode_turn_with_queue_row_does_not_leave_cancelling_after_cancel_returns \
  stop_during_cancelling_finishes_cancel \
  plan_present_xejk_type_in_human_box_even_while_cancelling \
  nested_overlay_title_elapsed_matches_host_subagent_finished_duration \
  reopening_finished_nested_overlay_does_not_start_climbing_title_clock \
  subagents_live_list_drops_responding_after_subagent_finished \
  l2_finish_surfaces_to_l1_without_opening_nested_overlay \
  wait_on_completed_nested_id_missing_from_map_does_not_stay_running \
  silent_subagent_completed_wake_surfaces_turn_completed \
  auto_compact_started_after_subagent_finished_does_not_set_live_compact_activity \
  overlay_nested_status_click_opens_l3_session_view \
  interjection_echo_does_not_duplicate_last_human_prompt \
  image_interject_leaves_one_prompt_and_empty_queue \
  after_rebuild_or_resume_plus_plan_exit_follow_up_must_not_wait_for_the_model_with_no_sampler
```

#### `/start` plus leftover cancel-resume marker

`/start` is not `/resume`. Idle clean sessions do not invent a turn.
Mid-turn `/rebuild` does not cancel the parent and does not write
`canceled_turn_resume.json`. The new TUI adopts the live turn like a
disconnect. Idle completed turns do not write a marker and do not re-fire
the last prompt. Load drops a leftover marker after a successful
primary-turn finish.

| path::test | Contract |
|------------|----------|
| `start_while_globally_paused_continues_interrupted_turn_once` | Global pause plus `/start` continues the interrupted turn once |
| `start_on_idle_clean_session_does_not_invent_a_turn` | Idle clean `/start` does not invent a turn |
| `start_with_cancel_resume_marker_continues_interrupted_turn` | Marker present: `/start` continues that turn |
| `handle_rebuild_done_must_not_cancel_parent_so_session_load_adopts_like_disconnect` | Mid-turn `/rebuild` does not cancel; load adopts like disconnect |
| `handle_rebuild_done_mid_turn_writes_cancel_resume_and_session_load_continues_the_turn` | Mid-turn `/rebuild` continues the turn via adopt, not cancel-resume |
| `handle_rebuild_done_idle_completed_turn_does_not_write_cancel_resume_or_refire_last_prompt` | Idle completed `/rebuild` does not write a marker or re-fire |
| `session_load_drops_stale_cancel_resume_marker_when_primary_turn_finished_successfully` | Load drops a leftover marker after a successful primary-turn finish |

```bash
cargo test -p xai-grok-pager --lib -- \
  start_while_globally_paused_continues_interrupted_turn_once \
  start_on_idle_clean_session_does_not_invent_a_turn \
  start_with_cancel_resume_marker_continues_interrupted_turn \
  handle_rebuild_done_must_not_cancel_parent_so_session_load_adopts_like_disconnect \
  handle_rebuild_done_mid_turn_writes_cancel_resume_and_session_load_continues_the_turn \
  handle_rebuild_done_idle_completed_turn_does_not_write_cancel_resume_or_refire_last_prompt \
  session_load_drops_stale_cancel_resume_marker_when_primary_turn_finished_successfully
```

#### `/unstick` resends the last L1 prompt (Surmount / grok-oss fork)

`/unstick` is not `/resume`. It resends the last parent prompt as if the
network dropped it. It must not paint a second Human line, cancel nested
agents, rewind tokens, or invent text when there is no last prompt. A hung
`running_task` is orphaned (reconnect analog), then the retry samples.
The leader drops a hung `session/prompt` RPC with the same routing as a
disconnected client (`leader.response.orphaned`) while the pager stays
connected. WAL image file ids resend as `file://` resource links, never data URLs.

| path::test | Contract |
|------------|----------|
| `unstick_resends_last_l1_prompt_without_duplicate_human_line` | Resend last L1 prompt; no second Human line |
| `unstick_does_not_cancel_nested_subagents_or_rewind_tokens` | Do not cancel nested work, rewind, or reset usage meters |
| `unstick_does_not_collide_with_resume_slash` | `/unstick` is not `/resume` (picker) |
| `unstick_with_no_last_prompt_fails_loud` | No last prompt: short toast, do not invent text |
| `unstick_retry_does_not_append_second_user_query_when_last_turn_matches` | Shell skip-append on `_meta.unstickRetry` when last user turn matches; sample again |
| `unstick_retry_orphans_stuck_running_task_then_samples_again` | Orphan hung `running_task`, then sample; no second user query; not send-now cancel |
| `unstick_leader_drops_hung_session_prompt_like_disconnected_client` | Leader drops hung `session/prompt` via `leader.response.orphaned` while connected; retry is a new RPC; not cancel, not evict |
| `unstick_resends_wal_images_as_resource_blocks_not_data_urls` | WAL file ids resend as resource links; never data URLs |
| `wal_image_resource_blocks_use_file_uri_not_data_url` | Resource link is `file://` to the session `images/` file |
| `wal_image_resource_blocks_drop_data_url_file_ids` | `data:` file ids are not sent |

```bash
cargo test -p xai-grok-pager --lib -- \
  unstick_resends_last_l1_prompt_without_duplicate_human_line \
  unstick_does_not_cancel_nested_subagents_or_rewind_tokens \
  unstick_does_not_collide_with_resume_slash \
  unstick_with_no_last_prompt_fails_loud \
  unstick_resends_wal_images_as_resource_blocks_not_data_urls \
  wal_image_resource_blocks_use_file_uri_not_data_url \
  wal_image_resource_blocks_drop_data_url_file_ids
cargo test -p xai-grok-shell --lib -- \
  unstick_retry_does_not_append_second_user_query_when_last_turn_matches \
  unstick_retry_orphans_stuck_running_task_then_samples_again \
  session_prompt_is_unstick_retry_reads_params_meta \
  take_in_flight_session_prompts_for_unstick_leaves_other_sessions \
  response_is_orphaned_for_unstick_while_client_connected
cargo test -p xai-grok-shell --test test_leader_stdio_integration -- \
  unstick_leader_drops_hung_session_prompt_like_disconnected_client
```

#### `/rebuild` TUI persist like a network interrupt

Fork-owned. TUI `/rebuild` persist must keep unsent composer draft, queued
prompts (including mid-turn interject text), plan Human-box notes, and
`plan.md` the same way a disconnect restore does. Nested subagent ids are
not cancelled in that persist path and `/rebuild` is not blocked until
nested work finishes. Compile source is the git index, not unstaged WIP.
Keep these stronger than an upstream resume that cancels nested orphans.

Leader `RelaunchForUpdate` keeps nested ids on that leader the same way a
TUI disconnect does: this process is not exec-replaced while nested ids
are live. After nested ids finish, this process stays up while the parent
turn is still busy, with no five-second cap.

| path::test | Contract |
|------------|----------|
| `handle_rebuild_done_persists_unsent_composer_draft_and_session_load_restores_it` | Unsent composer draft survives `/rebuild` and session load |
| `handle_rebuild_done_persists_pending_prompts_including_interject_and_session_load_restores_them` | Queued / interject prompts survive `/rebuild` |
| `handle_rebuild_done_persists_plan_feedback_draft_and_plan_md` | Plan Human-box notes and `plan.md` survive `/rebuild` |
| `handle_rebuild_done_keeps_nested_subagents_for_resume` | Nested ids are not cancelled in TUI persist; after persist + session load they stay live from occupancy |
| `after_rebuild_nested_implementors_resume_from_occupancy_pending_or_wal` | After `/rebuild`, nested implementors resume from occupancy / pending / WAL; two live nested rows plus a Lake-runner-class row stay live |
| `after_rebuild_composer_is_not_a_canned_apology_unless_that_was_the_unsent_draft` | Composer after `/rebuild` is the unsent draft, not a canned resume line, unless that exact text was the draft |
| `still_running_nested_work_is_not_occupancy_dropped_after_rebuild` | Occupancy drop after rebuild must not wipe still-running nested work |
| `rebuild_and_relaunch_starts_while_nested_subagents_are_running` | Nested work is not a `/rebuild` gate |
| `tui_rebuild_starts_from_session_workspace_not_process_cwd` | TUI `/rebuild` compiles from the session workspace, not process cwd |
| `relaunch_drain_keeps_nested_ids_alive_after_grace_like_disconnect` | Nested ids still exist after rebuild/relaunch intent; drain does not exec-replace while they are live |
| `relaunch_drain_keeps_parent_turn_until_idle_like_disconnect` | Parent-turn busy keeps this leader up; drain does not AutoUpdate while `AgentActivity::is_busy` or IPC `agent_busy` |
| `rebuild_subcommand_parses` | CLI `grok-oss rebuild` is clap-wired |
| `export_git_index_omits_unstaged_dirty_file` | Staged compile snapshot is the git index |
| `stash_keep_index_hides_unstaged_wip_from_compile_worktree` | Unstaged WIP is not the `just install` source |

```bash
cargo test -p xai-grok-pager --lib -- \
  handle_rebuild_done_persists_unsent_composer_draft_and_session_load_restores_it \
  handle_rebuild_done_persists_pending_prompts_including_interject_and_session_load_restores_them \
  handle_rebuild_done_persists_plan_feedback_draft_and_plan_md \
  handle_rebuild_done_keeps_nested_subagents_for_resume \
  after_rebuild_nested_implementors_resume_from_occupancy_pending_or_wal \
  after_rebuild_composer_is_not_a_canned_apology_unless_that_was_the_unsent_draft \
  still_running_nested_work_is_not_occupancy_dropped_after_rebuild \
  rebuild_and_relaunch_starts_while_nested_subagents_are_running \
  tui_rebuild_starts_from_session_workspace_not_process_cwd \
  rebuild_subcommand_parses
cargo test -p xai-grok-shell --lib -- \
  relaunch_drain_keeps_nested_ids_alive_after_grace_like_disconnect \
  relaunch_drain_keeps_parent_turn_until_idle_like_disconnect
cargo test -p xai-grok-update --lib -- export_git_index_omits_unstaged_dirty_file \
  stash_keep_index_hides_unstaged_wip_from_compile_worktree
```

#### Prompt write-ahead log (`prompt_wal.jsonl`)

Fork-owned Surmount/grok-oss contract. Session-local append-only file next to
`unsent_prompt_draft`. Enter send, mid-turn interject, queue enqueue (L0
drain and mid-turn `pending_prompts` enqueue both append `kind=queue` before
the model is asked; a later drain may still append `kind=send`), plan
Human-box notes that ride Approve, and `/rebuild` persist each append (fsync
that line) before the model is asked, before compact, and before re-exec.
The WAL is not rewritten, not compacted as conversation, and not counted as
model tokens. If chat history, prompt history, and the queue lack a WAL
send, session load restores it as a pending Human turn. Nested work on the
leader survives `/rebuild` the same way a TUI disconnect does. After
`--resume` / last-session restore, the operator prompt appears once. Unsent
draft restore and queue restore must not both rehydrate the same string. A
WAL Send must not enqueue a body already in the composer. Resume must not
arm Enter:interject unless a live sampler turn is actually running.
Waiting after resume must be a real sampler wait, not occupancy leftover.

Land: [`FORK.md`](../../FORK.md) Land checklist **Named tests are contracts**,
§ *Wasted human time*, lost-prompt, and the Prompt write-ahead log inventory.
Do not delete or weaken these tests in recon, onto, import, or join.
Attention dilution and compaction during upstream merge must keep this
subsection and those FORK bullets.

**Operator-verified known good (2026-09-02).** These named tests encode live
`prompt_wal.jsonl` kinds the operator confirmed on this machine. They are
operator-verified known good because live session files contained those
kinds, not because of a nickname for the set. Do not delete or weaken them
in recon:

- `prompt_wal_appends_on_enter_before_model_wait` (`send`)
- `prompt_wal_appends_on_mid_turn_interject` (`interject`)
- `prompt_wal_appends_on_approve_notes` (`plan-notes`)
- rebuild persist tests that require a `rebuild-flush` WAL line:
  `handle_rebuild_done_persists_unsent_composer_draft_and_session_load_restores_it`,
  `handle_rebuild_done_persists_pending_prompts_including_interject_and_session_load_restores_them`

`prompt_wal_appends_on_queue_enqueue` stays in this catalog as a named
contract. Do **not** mark it operator-verified known good. A live session
on 2026-09-02 wrote `pending_prompts.json` and had no `prompt_wal.jsonl`.

Restore and skip tests stay contracts, not operator-verified known good from
this date: `session_load_restores_wal_send_missing_from_prompt_history`,
`append_fsyncs_a_line_and_does_not_rewrite_prior_lines`,
`skips_prompt_wal_jsonl_because_it_is_not_conversation`, and the resume
occupancy tests in the table below.

| path::test | Contract |
|------------|----------|
| `prompt_wal_appends_on_enter_before_model_wait` | Enter send appends WAL before `Effect::SendPrompt`. Operator-verified known good (2026-09-02): live `send` records. |
| `enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand` | Enter on `[Pasted: 15 lines]` sends or interjects; it does not only expand the chip. Expand is paste-again or double-click. Composer clears only after the send lands. A live mill turn is interject. Catalog contract. |
| `enter_after_paste_chip_must_wal_send_not_wipe_without_enqueue` | Enter after a 15-line paste chip must WAL Send (or Queue with visible enqueue). Composer must not wipe when neither send nor enqueue landed. Do not fit tests to a wipe. Catalog contract. |
| `enter_after_paste_chip_with_pause_button_chrome_still_sends` | Footer `[pause]` button chrome (not engaged; engaged paints `[resume]`) must not swallow Enter after a paste chip. Still `Effect::SendPrompt` + WAL Send. Catalog contract. |
| `enter_while_drain_blocked_must_wal_queue_or_keep_composer` | `TurnCancelling` / drain_blocked Enter must WAL Queue and enqueue, or keep the composer. No silent wipe. Catalog contract. |
| `prompt_wal_appends_on_mid_turn_interject` | Mid-turn interject appends WAL before `SendInterject`. Operator-verified known good (2026-09-02): live `interject` records. |
| `prompt_wal_appends_on_queue_enqueue` | Queue enqueue (L0 drain and mid-turn `pending_prompts` enqueue) appends `kind=queue`. Catalog contract. Not operator-verified known good (2026-09-02): a live session wrote `pending_prompts.json` without `prompt_wal.jsonl`. |
| `prompt_wal_appends_on_approve_notes` | Plan Human-box notes that ride Approve append a `PlanNotes` WAL line. Operator-verified known good (2026-09-02): live `plan-notes` records. |
| `session_load_restores_wal_send_missing_from_prompt_history` | Missing WAL send restores as a pending Human turn. Catalog contract, not operator-verified known good from 2026-09-02. |
| `wal_goal_slash_is_already_recorded_when_history_has_a_goal_has_been_set` | WAL `/goal <rest>` is already recorded when parsed user text has `A goal has been set: <rest>` after unwrapping `<user_query>`. Catalog contract. |
| `wal_body_with_real_quotes_is_already_recorded_when_jsonl_has_escaped_quotes` | WAL body with real quotes is already recorded when JSONL has escaped quotes. Catalog contract. |
| `wal_send_whose_body_is_truly_absent_from_parsed_user_text_still_restores` | A WAL send whose body is not a parsed user turn still restores. Assistant substring is not a match. Catalog contract. |
| `wal_sends_missing_from_history_skips_goal_and_quoted_and_keeps_absent` | Combined helper: skip `/goal` and quoted committed sends, restore a truly absent send. Catalog contract. |
| `restore_prompt_wal_does_not_enqueue_committed_goal_slash_or_quoted_send` | Pager bind must not enqueue those two committed WAL sends; a missing send still restores. Catalog contract. |
| `restore_prompt_wal_does_not_enqueue_committed_interject_or_queue` | WAL Interject and Queue kinds already parsed as user turns in `chat_history.jsonl` must not restore into the pager queue. A truly absent Interject still restores. Catalog contract. Do not weaken Send, `/goal`, or quoted-body skip tests. |
| `restore_pending_prompts_skips_bodies_already_recorded_in_chat_history` | `pending_prompts.json` rows already in chat history must not restore after `/rebuild`. Catalog contract. |
| `handle_rebuild_done_persists_unsent_composer_draft_and_session_load_restores_it` | Rebuild flush also writes a WAL line (existing persist test, not weakened). Operator-verified known good (2026-09-02): live `rebuild-flush` records. |
| `handle_rebuild_done_persists_pending_prompts_including_interject_and_session_load_restores_them` | Rebuild flush WAL line for queued bodies (existing persist test, not weakened). Operator-verified known good (2026-09-02): live `rebuild-flush` records. |
| `resume_restore_must_not_put_the_same_operator_prompt_in_composer_and_queue` | Resume restore: operator prompt appears once, not composer plus queue #1. Catalog contract, not operator-verified known good from 2026-09-02. |
| `resume_restore_must_not_arm_enter_interject_when_no_live_sampler_turn` | Resume must not arm Enter:interject unless a live sampler turn is running. Catalog contract, not operator-verified known good from 2026-09-02. |
| `resume_restore_must_not_show_waiting_when_nested_and_sampler_are_gone` | Waiting after resume is a real sampler wait, not occupancy leftover. Catalog contract, not operator-verified known good from 2026-09-02. |
| `after_rebuild_or_resume_plus_plan_exit_follow_up_must_not_wait_for_the_model_with_no_sampler` | After /rebuild or resume plus Plan Exit, a plan-composer follow-up must not leave Waiting for the model with no sampler / no first token. Parked Preview + default Revise with the pane shut must hold as a comment, not start a Prompt the shell will not sample. Catalog contract. |
| `resume_restore_must_not_rehydrate_unsent_draft_and_queue_with_the_same_string` | Unsent draft and queue restore must not both rehydrate the same string. Catalog contract, not operator-verified known good from 2026-09-02. |
| `append_fsyncs_a_line_and_does_not_rewrite_prior_lines` | WAL append fsyncs a line and does not rewrite prior lines. Catalog contract, not operator-verified known good from 2026-09-02. |
| `skips_prompt_wal_jsonl_because_it_is_not_conversation` | Persistence collect skips `prompt_wal.jsonl` because it is not conversation. Catalog contract, not operator-verified known good from 2026-09-02. |

```bash
cargo test -p xai-grok-pager --lib -- \
  prompt_wal_appends_on_enter_before_model_wait \
  enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand \
  enter_after_paste_chip_must_wal_send_not_wipe_without_enqueue \
  enter_after_paste_chip_with_pause_button_chrome_still_sends \
  enter_while_drain_blocked_must_wal_queue_or_keep_composer \
  prompt_wal_appends_on_mid_turn_interject \
  prompt_wal_appends_on_queue_enqueue \
  prompt_wal_appends_on_approve_notes \
  session_load_restores_wal_send_missing_from_prompt_history \
  restore_prompt_wal_does_not_enqueue_committed_goal_slash_or_quoted_send \
  restore_prompt_wal_does_not_enqueue_committed_interject_or_queue \
  restore_pending_prompts_skips_bodies_already_recorded_in_chat_history \
  handle_rebuild_done_persists_unsent_composer_draft_and_session_load_restores_it \
  handle_rebuild_done_persists_pending_prompts_including_interject_and_session_load_restores_them \
  resume_restore_must_not_put_the_same_operator_prompt_in_composer_and_queue \
  resume_restore_must_not_arm_enter_interject_when_no_live_sampler_turn \
  resume_restore_must_not_show_waiting_when_nested_and_sampler_are_gone \
  after_rebuild_or_resume_plus_plan_exit_follow_up_must_not_wait_for_the_model_with_no_sampler \
  resume_restore_must_not_rehydrate_unsent_draft_and_queue_with_the_same_string
cargo test -p xai-grok-shell --lib -- \
  append_fsyncs_a_line_and_does_not_rewrite_prior_lines \
  skips_prompt_wal_jsonl_because_it_is_not_conversation \
  wal_goal_slash_is_already_recorded_when_history_has_a_goal_has_been_set \
  wal_body_with_real_quotes_is_already_recorded_when_jsonl_has_escaped_quotes \
  wal_send_whose_body_is_truly_absent_from_parsed_user_text_still_restores \
  wal_sends_missing_from_history_skips_goal_and_quoted_and_keeps_absent
```

#### Interject Ctrl+Enter and Send now

Fork-owned. Mid-turn Ctrl+Enter and the clickable queue `[Send now]`
control dispatch `SendInterject` (`x.ai/interject`). They must not drop
the text, queue-only, no-op, or cancel-and-send. Enter with text while a
turn runs is the separate soft-interject path. Empty composer does not
send. A successful interject still appends WAL `kind=interject`
(`prompt_wal_appends_on_mid_turn_interject`). Grok OSS 1.0.3 is **not**
last-known-good. Operator-verified WAL send / rebuild-flush / interject /
plan-notes appends do **not** mean live Interject UI works. Do not delete
or weaken these tests in recon.

| path::test | Contract |
|------------|----------|
| `ctrl_enter_mid_turn_dispatches_send_interject` | Mid-turn Ctrl+Enter with text dispatches `SendInterject` when interject is appropriate, not newline and not `SendPromptNow`. Not last-known-good. |
| `queue_send_now_click_dispatches_send_interject` | Mouse Down on queue `[Send now]` for a local row dispatches `SendInterject`. Key and click must not diverge. Not last-known-good. |
| `empty_ctrl_enter_mid_turn_does_not_send` | Empty composer does not send. Not last-known-good. |
| `enter_while_other_work_is_live_must_still_clear_composer` | Human Enter still clears the composer when a turn and queue row are live. Not last-known-good. |
| `send_now_while_retrying_must_still_clear_composer` | Send-now still clears the composer while Retrying chrome is up. Not last-known-good. |
| `queued_prompt_edit_must_not_steal_later_send_clear` | Editing a queued prompt must not steal a later send clear. Not last-known-good. |
| `queued_goal_send_now_is_goal_action_not_stuck_composer_string` | Queued `/goal` after Send now is GoalSet via send-now, not an interjected string. Not last-known-good. |
| `limits_help_lists_named_words_and_hyphenated_aliases` | `/limits --help` lists named words and hyphenated aliases. Not last-known-good. |
| `limits_hyphenated_aliases_match_unhyphenated_words` | Hyphenated `/limits` words match unhyphenated, including `--use-credits`. Not last-known-good. |
| `header_timeout_is_named_cold_start_class_with_retry_path` | Header-timeout chrome names cold start and keeps Retrying. Not last-known-good. |
| `xai-grok-shell` `image_attach_must_not_fail_human_turn_when_describe_http_error_sending_request` | Image attach must not fail the whole Human turn when describe HTTP gets `error sending request`. Quotes the operator 10s transcription fail. Fail-open with named chrome. Not billing. |
| `image_transcription_error_sending_request_is_named_transport_miss` | Fail-closed transcription ACP text is named transport miss, not generic Request failed. Not billing. |
| `request_error_stream_error_sending_request_is_named_transport_miss` | `request error stream: error sending request` is a transport miss, not a silent hang. Not billing. |
| `request_error_stream_error_sending_request_does_not_wipe_human_image_line` | That stream send miss must not wipe the Human `[Image #1]` line. |
| `user_guide_ctrl_enter_interjects_when_appropriate` | User-guide defines when Ctrl+Enter interjects vs newline. Not last-known-good. |
| `user_guide_paste_chip_enter_sends_not_only_expands` | User-guide says Enter on a `[Pasted: N lines]` chip sends or interjects; expand is paste-again or double-click. |
| `prompt_wal_appends_on_mid_turn_interject` | WAL `kind=interject` still appends. Operator-verified known good for the WAL line, not for live Interject UI. |
| `interject_does_not_wait_minutes_or_block_paint` | Interject returns `SendInterject` and paints without waiting a minute. Performance contract; not last-known-good. |
| `enter_soft_interject_must_not_leave_duplicate_prompt_in_composer` | After bare mid-turn Enter soft-interjects, the Human box must not still hold that body. Not last-known-good. |
| `enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand` | Enter on `[Pasted: 15 lines]` sends or interjects; it does not only expand the chip. Expand is paste-again or double-click. Composer clears only after the send lands. |
| `l2_overlay_enter_interject_must_not_leave_duplicate_prompt_in_composer` | L2 overlay Enter interject clears the parent Human box on success. Not last-known-good. |
| `enter_send_must_not_leave_duplicate_prompt_in_composer` | Idle Enter send clears the Human box on success. Not last-known-good. |
| `enter_at_end_of_last_composer_line_must_submit_immediately_not_silent_newline` | Enter at the end of the last Human-box line must send immediately. It must not insert a silent extra newline. Not last-known-good. |
| `enter_at_end_of_last_composer_line_mid_turn_must_interject_immediately_not_silent_newline` | Mid-turn Enter at the end of the last Human-box line must interject immediately. Not last-known-good. |
| `arrow_keys_then_enter_must_submit_the_same_body_not_a_different_path` | Left then Right then Enter must submit the same body on the same send or interject path. Not last-known-good. |

```bash
cargo test -p xai-grok-pager --lib -- \
  ctrl_enter_mid_turn_dispatches_send_interject \
  queue_send_now_click_dispatches_send_interject \
  empty_ctrl_enter_mid_turn_does_not_send \
  enter_while_other_work_is_live_must_still_clear_composer \
  send_now_while_retrying_must_still_clear_composer \
  queued_prompt_edit_must_not_steal_later_send_clear \
  queued_goal_send_now_is_goal_action_not_stuck_composer_string \
  limits_help_lists_named_words_and_hyphenated_aliases \
  limits_hyphenated_aliases_match_unhyphenated_words \
  header_timeout_is_named_cold_start_class_with_retry_path \
  image_transcription_error_sending_request_is_named_transport_miss \
  request_error_stream_error_sending_request_is_named_transport_miss \
  request_error_stream_error_sending_request_does_not_wipe_human_image_line \
  user_guide_ctrl_enter_interjects_when_appropriate \
  user_guide_paste_chip_enter_sends_not_only_expands \
  prompt_wal_appends_on_mid_turn_interject \
  interject_does_not_wait_minutes_or_block_paint \
  enter_soft_interject_must_not_leave_duplicate_prompt_in_composer \
  enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand \
  l2_overlay_enter_interject_must_not_leave_duplicate_prompt_in_composer \
  enter_send_must_not_leave_duplicate_prompt_in_composer \
  enter_at_end_of_last_composer_line_must_submit_immediately_not_silent_newline \
  enter_at_end_of_last_composer_line_mid_turn_must_interject_immediately_not_silent_newline \
  arrow_keys_then_enter_must_submit_the_same_body_not_a_different_path
cargo test -p xai-grok-shell --lib -- \
  image_attach_must_not_fail_human_turn_when_describe_http_error_sending_request
```

#### TUI performance (typing, cancel, interject)

Performance contracts are fork-owned. They are not last-known-good until
typing, cancel, and interject stay responsive. Hang/cancel, Interject Send
now, WAL, and queue-snapshot tests are in the tree. The live TUI may still
be 1.0.3. Do not treat 1.0.3 as last-known-good.

A keystroke burst must not `sync_all` every character, must not append
`prompt_wal.jsonl` per letter, and must not rewrite `pending_prompts.json`
on each key. Ordinary queue snapshots skip `sync_all`. Writes without
fsync still roundtrip. Idle parked plan must not spin the 30fps loop.
Same-width paints must not re-scan a 240k plan body. Cancel recovery must
not sit a minute-plus. Mid-turn Interject must paint and return
`SendInterject` without waiting a minute and without cancel-and-send.

Do not delete or weaken image-token, lost-prompt, Operator/Agent speaker
label, WAL append, or `/rebuild` persist tests. Debounce and idle-plan
paint names already listed under Soft plan present stay contracts.

Land: [`FORK.md`](../../FORK.md) Land checklist extra restack-droppable
**TUI performance**.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `pending_prompts_queue_snapshot_skips_sync_all` | Ordinary `pending_prompts.json` snapshots skip `sync_all` |
| `xai-grok-shell` `pending_prompts::tests::write_without_fsync_still_roundtrips` | Queue snapshot without fsync still roundtrips (pending_prompts variant) |
| `plan_human_box_keystroke_burst_does_not_append_prompt_wal` | Plan Human-box typing does not append WAL or rewrite the queue |
| `main_composer_keystroke_burst_does_not_append_prompt_wal` | Main prompt typing does not append WAL or rewrite the queue |
| `plan_human_box_keystroke_burst_does_not_flush_unsent_draft_every_char` | Plan Human-box typing does not persist every character (already under Soft plan present) |
| `main_composer_keystroke_burst_does_not_flush_unsent_draft_every_char` | Main prompt typing does not persist every character (already under Soft plan present) |
| `xai-grok-shell` `keystroke_burst_does_not_flush_unsent_draft_every_char` | Unsent-draft debounce skips writes inside the window (already under Soft plan present) |
| `idle_plan_overlay_does_not_demand_fast_ticks` | Idle parked plan pane does not spin the 30fps loop (already under Soft plan present) |
| `plan_overlay_repeat_prepare_at_same_width_does_not_rebuild_markdown` | Same-width paints do not re-scan a 240k plan (already under Soft plan present) |
| `cancel_does_not_wait_minutes` | Cancel recovery bound is under a minute; dispatch does not sleep that bound |
| `interject_does_not_wait_minutes_or_block_paint` | Interject returns `SendInterject` and paints without waiting a minute |

```bash
cargo test -p xai-grok-pager --lib -- \
  plan_human_box_keystroke_burst_does_not_append_prompt_wal \
  main_composer_keystroke_burst_does_not_append_prompt_wal \
  plan_human_box_keystroke_burst_does_not_flush_unsent_draft_every_char \
  main_composer_keystroke_burst_does_not_flush_unsent_draft_every_char \
  idle_plan_overlay_does_not_demand_fast_ticks \
  plan_overlay_repeat_prepare_at_same_width_does_not_rebuild_markdown \
  cancel_does_not_wait_minutes \
  interject_does_not_wait_minutes_or_block_paint
cargo test -p xai-grok-shell --lib -- \
  pending_prompts_queue_snapshot_skips_sync_all \
  pending_prompts::tests::write_without_fsync_still_roundtrips \
  keystroke_burst_does_not_flush_unsent_draft_every_char
```

#### Operator and Agent speaker labels (2026-09-09)

Speaker labels are Operator and Agent. Operator is any sapient that is
operating a machine agent. Agent is vendor-neutral. Do not say You or
Human for the operator. Do not say Me or Grok as the speaker label for
the machine. This diverges from upstream xAI You/Human / Me/Grok copy
because the Operator said so. Painted chrome and user-guide call the
composer the Operator box and DOGE caret/rails Operator green
(`accent_user`). Identifiers such as `accent_user` and `UserPrompt` may
stay. Do not weaken Job / State / Operator / Next. Do not delete or
weaken these named tests in recon, onto, import, or join. Surmount
contracts: quote the Operator. Catalog rows below are labeled Surmount
with FORK pointers.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `what_instruction_prefers_operator_and_agent_speaker_labels` | Surmount. `/what` instruction and the in-tree what skill prefer Operator and Agent, name the Operator box, and forbid You or Human / Me or Grok as speaker labels. FORK `/what` restatement. |
| `xai-grok-pager` `what_skill_does_not_mix_grok_build_version_with_grok_oss` | Surmount. `/what` skill never mixes Grok Build `grok --version` with grok-oss `grok-oss --version`. Isolated Preview and plan chrome are grok-oss unless launched as `grok`. Probe this turn. Do not reuse leftover Grok Build 1.0.13 as grok-oss. FORK `/what` restatement. |
| `xai-grok-pager` `what_and_subagent_skills_read_output_tokens_not_a_null_zero` | Surmount. `/what` and `/subagent` call `local_usage_events_for_session`. The reconcile cell is that row's `output_tokens`, not `total_tokens`, and not the standing estimate. A null `output_tokens` is not printed as `0`. Chain of thought is `reasoning_tokens` and is not added again. Do not write `not_fetched` when `output_tokens` is present. The Billing Credits card wire `not_fetched` stays a different meter. |
| `xai-grok-pager` `user_guide_what_does_not_mix_grok_build_version_with_grok_oss` | Surmount. User-guide `/what` keeps grok-oss and Grok Build versions distinct. Isolated Preview chrome is grok-oss unless launched as `grok`. Probe this turn. FORK user-guide table `04-slash-commands`. |
| `xai-grok-pager` `user_guide_operator_agent_speaker_labels_not_human_user_grok` | Surmount. User-guide theming and composer copy paint Operator, not Human/User/Grok as speaker. Keep Isolated Preview leftover-present, Comment then Approve, `/plan` extra text, empty Enter never Approves. FORK user-guide table `06-theming`. |
| `xai-grok-pager` `waiting_chrome_does_not_paint_human_user_or_grok_as_speaker` | Surmount. Waiting chrome names the model request and does not paint Human, User, or Grok as a speaker. FORK `/what` restatement. |
| `xai-grok-pager` `user_prompt_prefix_is_not_the_word_human` | Surmount. Operator prompt prefix is the prompt arrow, not the word Human, User, or Grok. FORK land class 4 rails. |
| `grok-nix-helper` `agents_without_operator_agent_speaker_pin_fails_loud` | Surmount. `assert-process-pins` requires Operator and Agent speaker labels and rejects the old Human box rename ban. FORK process pins. |

```bash
cargo test -p xai-grok-pager --lib -- \
  what_instruction_prefers_operator_and_agent_speaker_labels \
  what_skill_does_not_mix_grok_build_version_with_grok_oss \
  what_and_subagent_skills_read_output_tokens_not_a_null_zero \
  user_guide_what_does_not_mix_grok_build_version_with_grok_oss \
  user_guide_operator_agent_speaker_labels_not_human_user_grok \
  waiting_chrome_does_not_paint_human_user_or_grok_as_speaker \
  user_prompt_prefix_is_not_the_word_human
cargo test -p grok-nix-helper --lib -- \
  agents_without_operator_agent_speaker_pin_fails_loud
```

#### Compact must not re-enqueue occupancy

Fork-owned. Successful `/compact` and AUTO compact must not copy the
occupancy operator prompt, or any operator prompt, onto
`pending_prompts`. Compact is not a successful agent turn, so auto-run
`/implement` must not fire. Drain already-queued work only. This is not
the compact-fail pause unstick path.

A prompt that already issued, or already has a Human turn in this
session, must not come back as a queued stale Prompt after rebuild,
occupancy drop, Compact, or session reload. Compact-fail unstick after
occupancy drop requeues `/compact` only. Session load cancel-resume
must not enqueue a Human turn already in chat history.

| path::test | Contract |
|------------|----------|
| `mill_turn_end_auto_runs_same_body_next_implement_prompt_without_operator_paste` | After mill paints a Next implement prompt whose body starts with `/implement`, grok-oss sends that turn. The Operator does not paste it. Same standing mill `/implement` body under that heading still auto-runs. |
| `mill_nested_finish_auto_runs_next_implement_prompt_without_operator_paste` | Nested mill L2 never receives PromptResponse. After mill paints a Next implement prompt whose body starts with `/implement`, grok-oss sends that turn on the parent. Occupancy still running on a sibling L2 does not skip the send. The Operator does not paste it. |
| `mill_nested_finish_auto_runs_painted_heading_without_hashes` | Painted mill `## Next implement prompt` still auto-runs. |
| `mill_nested_finish_does_not_auto_run_bare_implement_without_slash` | Auto-run does not fire on bare `implement` without the slash. |
| `mill_nested_finish_auto_run_does_not_approve_isolated_preview` | Mill auto-run `/implement` must not Approve leftover Isolated Preview. Empty Enter never Approves. |
| `mill_nested_failed_finish_does_not_auto_run_next_implement` | Failed mill L2 must not auto-run leftover `/implement`. |
| `compact_complete_does_not_reenqueue_occupancy_or_any_operator_prompt` | `/compact` complete must not re-enqueue occupancy or auto-run leftover `/implement` |
| `auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt` | AUTO compact must not re-enqueue occupancy or any operator prompt |
| `sync_queue_pane_drops_shared_queue_rows_already_in_chat_history_when_scrollback_is_empty` | After Compact empties live scrollback, the painted queue still drops `shared_queue` Prompt wires whose text is already a parsed user turn in `chat_history.jsonl` |
| `compact_fail_unstick_after_occupancy_drop_requeues_compact_only_not_last_human_turn` | Compact-fail unstick after occupancy drop requeues `/compact` only, not the last Human turn |
| `session_load_cancel_resume_does_not_enqueue_human_turn_already_in_chat_history` | `apply_canceled_turn_resume_on_load` must not enqueue a Human turn already recorded in chat history |
| `handle_queue_changed_drops_shared_queue_rows_matching_issued_human_text` | `handle_queue_changed` must drop stale `[Send now]` / `shared_queue` rows whose text already issued as a Human turn |

```bash
cargo test -p xai-grok-pager --lib -- \
  mill_turn_end_auto_runs_same_body_next_implement_prompt_without_operator_paste \
  mill_nested_finish_auto_runs_next_implement_prompt_without_operator_paste \
  mill_nested_finish_auto_runs_painted_heading_without_hashes \
  mill_nested_finish_does_not_auto_run_bare_implement_without_slash \
  mill_nested_finish_auto_run_does_not_approve_isolated_preview \
  mill_nested_failed_finish_does_not_auto_run_next_implement \
  compact_complete_does_not_reenqueue_occupancy_or_any_operator_prompt \
  auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt \
  sync_queue_pane_drops_shared_queue_rows_already_in_chat_history_when_scrollback_is_empty \
  compact_fail_unstick_after_occupancy_drop_requeues_compact_only_not_last_human_turn \
  session_load_cancel_resume_does_not_enqueue_human_turn_already_in_chat_history \
  handle_queue_changed_drops_shared_queue_rows_matching_issued_human_text
```

#### Compact standing-law reminder (not AGENTS.md)

Surmount / grok-oss fork. After compact, standing Surmount law must be
the first section of the post-compaction `<system-reminder>` (first
screen). FORK.md is the divergence home. Named tests are contracts. Do
not fit tests to code. Behavior work is red then green TDD. Do not
interrupt live L2s when L1 shows a plan pane. Long builder L2s
(compile, lake, mill) are fire-and-return. Upstream parent turns often
sit on a 10-minute `get_command_or_subagent_output` wait. This is not a
buried AGENTS.md paragraph and not `/recap`. Named `fn`
`section_surmount_standing_law_after_compact` in `xai-grok-shell`
`compaction_context.rs`, wrapped by `xai-grok-compaction`
`wrap_system_reminder`. Distinct Extra row from nested-wait hang, compact
occupancy re-enqueue, and L2 spawn prompt.

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `post_compact_reminder_includes_surmount_standing_law` | Empty live-state still injects standing law as the first `<system-reminder>` section |

```bash
cargo test -p xai-grok-shell --lib -- post_compact_reminder_includes_surmount_standing_law
```

#### `/view-plan` never samples

Fork-owned. Resume `--continue` can submit `/view-plan` before slash
dispatch is ready. PassThrough would steal the next scripted implement
turn (`plan_approval_restored_after_resume`). Trailing slash is the
same command.

| path::test | Contract |
|------------|----------|
| `send_prompt_view_plan_never_sends_to_model` | `/view-plan` and `/view-plan/` must not `SendPrompt` / `SendInterject` |
| `parses_view_plan_with_trailing_slash` | `/view-plan/` parses as token `view-plan` |
| `plan_approval_restored_after_resume` | After resume, panel Approve starts the scripted implement sentinel |

```bash
cargo test -p xai-grok-pager --lib -- send_prompt_view_plan_never_sends_to_model
cargo test -p xai-grok-pager --lib -- parses_view_plan_with_trailing_slash
cargo test -p xai-grok-pager-pty-harness --test plan_approval_resume
```

#### Sticky message timestamps and reconnect banner

Fork-owned. Message clocks stay on the first visible row when the original
timestamp line has scrolled above the fold. Leader disconnect paints a
sticky `Disconnected. Reconnecting...` banner until reconnect completes.

| path::test | Contract |
|------------|----------|
| `timestamp_stays_visible_when_first_line_scrolls_above_fold` | Clipped message still paints the clock on the first visible row |
| `live_prompt_task_pauses_honest_clock_at_disconnect_toast` | Disconnect toast plus sticky banner; sticky clears after reconnect |

```bash
cargo test -p xai-grok-pager --lib -- timestamp_stays_visible_when_first_line_scrolls_above_fold
cargo test -p xai-grok-pager --lib -- live_prompt_task_pauses_honest_clock_at_disconnect_toast
```

#### ForceRefresh on explicit `/limits`

Explicit TUI `/limits` open and CLI `grok-oss limits` collect are
ForceRefresh. Background FetchBilling is HonorTtl. ForceRefresh without
a management key does not clear Management caches.

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `management_meter_cache_policy_collect_force_background_honor_ttl` | Collect is ForceRefresh; background poll is HonorTtl |
| `xai-grok-pager` `should_clear_management_meter_caches_force_with_key_only` | ForceRefresh without a management key does not clear Management caches |
| `xai-grok-shell` `limits_snapshot_mode_for_get_billing_explicit_is_force_refresh` | Explicit get-billing snapshot mode is ForceRefresh |
| `xai-grok-shell` `limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour` | ForceRefresh leader HTTP-fetches even when the snapshot is younger than one hour |

```bash
cargo test -p xai-grok-pager --lib -- \
  management_meter_cache_policy_collect_force_background_honor_ttl \
  should_clear_management_meter_caches_force_with_key_only
cargo test -p xai-grok-shell --lib -- \
  limits_snapshot_mode_for_get_billing_explicit_is_force_refresh \
  limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour
```

#### Spawn-prompt fold plus last-answer caps

Parent ingest only. Live L2 still executes the full spawn prompt. Stored
child output can still be the full last answer. No automatic on-disk
last-answer report. Filter `fold_spawn_prompt` matches the fold `fn`s.

| path::test | Contract |
|------------|----------|
| `xai-grok-sampling-types` `huge_spawn_prompt_becomes_pointer_with_description_and_report` | Spawn prompt over 40k becomes a pointer (description + size + report path if any) |
| `xai-chat-state` `parent_estimated_tokens_omit_huge_spawn_prompt` | Parent estimated tokens omit the huge spawn prompt body |
| `xai-tool-types` `to_model_text_caps_huge_last_answer_for_parent_ingest` | Huge last answers are capped for parent ingest |
| `xai-grok-tools` `completed_subagent_task_output_is_capped_or_points_at_report` | Completed poll output is capped or points at a report |
| `xai-grok-tools` `blocking_spawn_subagent_completed_to_prompt_format_is_capped` | Blocking-spawn prompt format is capped |

```bash
cargo test -p xai-grok-sampling-types --lib -- fold_spawn_prompt
cargo test -p xai-chat-state --lib -- parent_estimated_tokens_omit_huge_spawn_prompt
cargo test -p xai-tool-types --lib -- to_model_text_caps_huge_last_answer_for_parent_ingest
cargo test -p xai-grok-tools --lib -- \
  completed_subagent_task_output_is_capped_or_points_at_report \
  blocking_spawn_subagent_completed_to_prompt_format_is_capped
```

#### Compact image_url (2026-09-03)

AUTO compact, recap, and turn HTTP must send each `image_url` as a base64
data URL or an `http(s)` URL. A local session asset path, a `file://`
handle, an `[Image #N]` token, or an empty value 400s
(`invalid_image`: "image_url must either be a base64-encoded image or a
URL."). Compact still strips user images to `[image]` so it does not
re-inline the data URL crate. Request clones convert or omit leftover
Image parts. Stored `chat_history.jsonl` is not rewritten. An
`invalid_image` retry must not drop valid data URL siblings. Do not
delete or weaken image-token, lost-prompt, Operator/Agent speaker-label,
prompt write-ahead log, or `/rebuild` persist tests when editing this
file.

| path::test | Contract |
|------------|----------|
| `xai-chat-state` `repair_encodes_raw_session_asset_path_as_data_url` | Raw session asset path becomes a data URL on the request clone |
| `xai-chat-state` `repair_omits_image_token_empty_and_missing_path` | `[Image #N]`, empty, and missing paths are omitted, not sent |
| `xai-grok-sampling-types` `path_image_token_and_empty_are_not_api_image_urls` | Path, `[Image #N]`, and empty are not API `image_url` values |
| `xai-grok-shell` `compact_request_must_not_send_session_asset_path_or_image_token_as_image_url` | Compact HTTP JSON has no path / token / `file://` `image_url` |
| `xai-grok-sampler` `invalid_image_retry_drops_path_shaped_urls_and_keeps_valid_data_url` | `invalid_image` retry drops paths and tokens, keeps a valid data URL |

```bash
cargo test -p xai-chat-state --lib -- \
  repair_encodes_raw_session_asset_path_as_data_url \
  repair_omits_image_token_empty_and_missing_path
cargo test -p xai-grok-sampling-types --lib -- \
  path_image_token_and_empty_are_not_api_image_urls
cargo test -p xai-grok-shell --lib -- \
  compact_request_must_not_send_session_asset_path_or_image_token_as_image_url
cargo test -p xai-grok-sampler --test test_actor -- \
  invalid_image_retry_drops_path_shaped_urls_and_keeps_valid_data_url
```

#### Shell/nix tool-result ingest (2026-09-02)

A 2MB ANSI/nix-looking shell ToolResult must not add ~200k tokens to nested
200k or L1 500k sampling. Truncate, elide, or keep a log path. Goal Plan
Writer / nested fork must not receive the parent's full `just check-remote`
dump as opening context. L3 and once-run Goal Plan Writer must not
compact-and-continue. Do not delete or weaken these tests in recon, onto,
import, or join. Do not drop the Prompt write-ahead log, image-token,
lost-prompt, Operator/Agent speaker-label, or `/rebuild` persist bullets
when editing this file.

| path::test | Contract |
|------------|----------|
| `xai-grok-sampling-types` `two_megabyte_nix_ansi_tool_result_does_not_add_200k_tokens` | A 2MB ANSI/nix ToolResult does not add ~200k tokens after fold |
| `xai-grok-sampling-types` `two_megabyte_task_completed_user_is_folded` | Auto-wake TaskCompleted user text is folded the same way |
| `xai-grok-sampling-types` `tool_result_pointer_keeps_log_path` | Pointer keeps a named full-output log path |
| `xai-chat-state` `two_megabyte_nix_tool_result_does_not_add_200k_estimated_tokens` | Push ingest does not add ~200k estimated tokens |
| `xai-grok-shell` `forked_goal_plan_writer_does_not_inherit_two_megabyte_nix_dump` | Nested fork opening context does not contain the parent dump |
| `xai-grok-shell` `goal_plan_writer_once_run_must_not_auto_compact_when_nested_window_is_full` | Once-run Goal Plan Writer does not AUTO compact at 95% of 200k |
| `xai-grok-shell` `goal_plan_writer_forked_parent_full_window_at_spawn_must_not_immediately_compact` | Full nested window at spawn does not compact-and-continue |

```bash
cargo test -p xai-grok-sampling-types --lib -- two_megabyte_nix_ansi_tool_result_does_not_add_200k_tokens
cargo test -p xai-chat-state --lib -- two_megabyte_nix_tool_result_does_not_add_200k_estimated_tokens
cargo test -p xai-grok-shell --lib -- \
  forked_goal_plan_writer_does_not_inherit_two_megabyte_nix_dump \
  goal_plan_writer_once_run_must_not_auto_compact_when_nested_window_is_full \
  goal_plan_writer_forked_parent_full_window_at_spawn_must_not_immediately_compact
```

---

## Product filter catalog

Paths below are crate-relative module paths as rustc / `cargo test` see them;
use the filter substring for nextest. Prefer the **filter blocks** at the end
of each section for day-to-day recon.

### shell_collision / SHELL_RESERVED

**Honesty (not required land):**
`shell_collision_contract_covers_every_pager_command_and_alias` has **no**
matching `fn` in this tree. The slash command `/clear-completed-todos` exists.
Pager `SHELL_RESERVED` as a land identifier is gone. Do not `rg` that old name
as a required-land test.

Keep the slash command itself. Do not treat a silent `cargo test -- shell_collision`
as proof.

### Stuck retry / StreamResumed / headers timeout / transport footer

**Honesty (not required land).** These pager identifiers have **no** matching
`fn` in this tree. Do not treat them as required-land names:
`retry_chrome_soft_reconnects_when_retry_stream_starts`,
`stream_resumed_without_prior_retry_clears_activity`,
`clip_retry_reason_*`, `retrying_activity_label_*`,
`retrying_label_shows_timeout_*`. Shell emit exists. Pager chrome for stuck
retry is not catalog-proven.

**Still present neighbors** (required land for this neighbor seam):

| path::test | Contract |
|------------|----------|
| `xai-grok-shell` `session::acp_session_tests::replay_buffer_send_update_tests::stream_started_emits_retry_state_stream_resumed` | Stream start emits StreamResumed retry state |
| `xai-grok-sampler` `actor::request_task::wait_before_attempt_aborts_on_cancel` | Esc cancels shared cooldown wait |
| `xai-grok-sampler` **integration** `peer_process_rate_limit::peer_process_does_not_sample_during_shared_rate_limit_cooldown` | Process B must not fire sampling HTTP while process A's file lock 429 cooldown is live on disk; filename fingerprints the bearer |
| `xai-grok-sampler` `actor::request_task::retry_footer_reason_uses_short_transport_label` | Short transport footer (not opaque `Transport error: error`) |
| `xai-grok-sampler` `actor::request_task::retry_footer_backoff_hint_appends_next_try_in` | Backoff suffix `· next try in Ns` |
| `xai-grok-sampler` `client::tests::stream_headers_timeout_defaults_to_120_secs_when_env_unset` | Default stream headers timeout is **120s** when env unset (`0` / invalid → 120; positive override honored) |
| `xai-grok-sampler` **integration** `stream_headers_timeout::streaming_execute_times_out_waiting_for_headers` | Hang after accept, no headers → fail within headers budget (`GROK_STREAM_HEADERS_TIMEOUT_SECS=1` in that binary) |

```bash
cargo test -p xai-grok-shell --lib -- stream_started_emits_retry_state_stream_resumed
cargo test -p xai-grok-sampler --lib -- wait_before_attempt_aborts_on_cancel retry_footer_reason retry_footer_backoff stream_headers_timeout_defaults
cargo test -p xai-grok-sampler --test stream_headers_timeout
cargo test -p xai-grok-sampler --test peer_process_rate_limit -- peer_process_does_not_sample_during_shared_rate_limit_cooldown
```

**Note:** unit locks the **default** headers timeout constant (**120s** when env
unset). Integration proves timeout *works* under env=1. Do not treat env=1
alone as proof of the product default.

### hide_header vs window titles (+ title items)

| path::test | Contract |
|------------|----------|
| `xai-grok-shared` `ui_config::hide_header_defaults_false_and_parses` | `hide_header` default false + serde |
| `xai-grok-shared` `ui_config::stale_hide_title_bar_key_is_ignored` | Removed key ignored on deserialize |
| `xai-grok-pager` `app::window_title_always_manages_non_empty_branded_osc` | Always manage OSC; branded non-empty |
| `xai-grok-pager` `app::window_title_osc_payload_never_empty_string` | Never empty OSC payload |
| `xai-grok-pager` `app::titles_on_session_name_osc_is_non_empty_branded` | Session OSC branded |
| `xai-grok-pager` `views::agent::hide_header_zeroes_status_bar_height` | In-app status bar height 0 |
| `xai-grok-pager` `views::welcome::hide_header_zeros_welcome_top_bar_height` | Welcome top bar |
| `xai-grok-pager` `views::dashboard::layout::hide_header_zeroes_header_and_header_gap` | Dashboard header |
| settings_e2e `hide_header_*` | Settings registry + UI toggle (in-app only) |

**Honesty (not required land).** These title identifiers have **no** matching
`fn` in this tree: `title_updates_gated_only_by_title_enabled`,
`default_title_items_include_agents`, `title_escape_never_empty_payload`. Keep
the branded `window_title_*` / `titles_on_session_*` neighbors above.

```bash
cargo test -p xai-grok-shared --lib -- hide_header stale_hide_title
cargo test -p xai-grok-pager --lib -- hide_header window_title titles_on_session
cargo test -p xai-grok-pager --test settings_e2e -- hide_header
```

### DOGE default theme

| path::test | Contract |
|------------|----------|
| `xai-grok-pager-render` `theme::cache::default_theme_is_doge` | Unset → DOGE |
| `xai-grok-pager-render` `theme::cache::resolve_from_config_no_config_returns_doge` | No config → DOGE |
| `xai-grok-pager-render` `theme::cache::resolve_auto_dark_system_returns_doge` | Auto dark → DOGE |
| `xai-grok-pager-render` `theme::system_appearance::to_theme_kind_dark_defaults_to_doge` | Dark map → DOGE |
| Plus many `theme::doge::*` / `syntax::*doge*` purity tests | Palette contracts |

```bash
cargo test -p xai-grok-pager-render --lib -- default_theme_is_doge resolve_from_config_no_config theme doge
```

### Human green rail + DOGE semantic roles

| path::test | Contract |
|------------|----------|
| `xai-grok-pager` `user_prompt_block_accent_is_static_human_rail` | All Human prompt kinds return static left accent |
| `xai-grok-pager` `user_prompt_block_accent_is_green_rail_under_doge_default` | DOGE Human rail pure green |
| `xai-grok-pager` `user_prompt_prefix_matches_human_rail_color` | Pointer and rail share Human token |
| `xai-grok-pager` `recap_accent_and_bullet_use_neutral_tool_color_when_idle` | Recap idle rail stays `accent_tool` (white on DOGE) |
| `xai-grok-pager-render` `doge_accent_user_is_pure_green_for_human` | `accent_user` = `#00FF00` |
| `xai-grok-pager-render` `doge_accent_system_is_pure_cyan_for_system_limits_credits` | `accent_system` = `#00FFFF` |
| `xai-grok-pager-render` `doge_roles_green_cyan_no_blue_ui_no_gray_text` | Role map + no gray UI slots |

```bash
cargo test -p xai-grok-pager --lib -- user_prompt_block_accent user_prompt_prefix_matches recap_accent
cargo test -p xai-grok-pager-render --lib -- doge_accent_user_is_pure_green doge_accent_system_is_pure_cyan doge_roles
```

### Clear completed todos (fork-adjacent)

| path::test | Contract |
|------------|----------|
| tools `todo::clear_completed_archives_done_and_cancelled_leaves_open` (+ siblings) | Archive math |
| pager `dispatch::tests::router::clear_completed_todos_*` | Effect not merge:false wipe |
| pager `agent_view::panes::clear_completed_todos_x_key_only_when_todo_pane_focused` | Focused X |

`shell_collision` is honesty leftover, not required land (see above).

```bash
cargo test -p xai-grok-pager --lib -- clear_completed_todos
```

### Always-on bubble copy / one-click copy

A restack that keeps the paint-only `bubble_copy_buttons_on_paints_copy_icon`
test and drops click-to-copy is a failed land.

| path::test | Contract |
|------------|----------|
| `bubble_copy_buttons_on_paints_copy_icon` | Flag on paints the glyph |
| `bubble_copy_buttons_on_paints_copy_icon_when_first_line_is_full_width` | Full-width first line still paints the glyph |
| `append_bubble_copy_button_paints_when_first_line_fills_content_width` | Helper still marks a hit when the first line fills the width |
| `clicking_human_bubble_copy_copies_the_prompt` | Human bubble `⧉` click copies that prompt |
| `clicking_assistant_bubble_copy_copies_the_message` | Assistant bubble `⧉` click copies that message |
| `clicking_wide_human_bubble_copy_still_paints_and_copies` | Full-width first line still paints a clickable `⧉` |

```bash
cargo test -p xai-grok-pager --lib -- bubble_copy_ append_bubble_copy_button_paints \
  clicking_human_bubble_copy clicking_assistant_bubble_copy clicking_wide_human_bubble_copy
```

### Surmount / OSS identity (first token)

Land class 1 above is required. Do not treat OpenRouter attribution alone as
CLI identity. A test that only checks stdout contains substring `grok` is
forbidden.

| path::test | Contract |
|------------|----------|
| `product_version_line_uses_grok_oss_not_bare_grok` | First token `grok-oss` |
| `resume_session_command_uses_grok_oss` | `grok-oss --resume` |
| `user_guide_resume_and_version_examples_use_grok_oss` | Guide examples |
| `user_guide_operator_cli_examples_use_grok_oss` | Guide leftover operator CLI examples |
| `welcome_badge_brands_grok_oss` | Welcome badge Grok OSS |
| `hero_subtitle_brands_grok_oss` | Hero thanks-line Grok OSS |
| `tutorial_list_title_brands_grok_oss` | Tutorial list title Grok OSS |
| `product_cli_name_is_grok_oss` | CLI name constant |
| `version_without_tty` (`assert_version_ok`) | No-TTY first token |
| `xai-grok-shell` openrouter `referer_is_surmount_*` / `title_is_grok_oss` | OpenRouter attribution (neighbor, not class 1) |

### Other high-value fork contracts (keep)

Dual-auth hop + multi SuperGrok + `/limits`; `interject_contract_*`;
`auto_compact_completed_preserves_todo_board`;
`compact_complete_does_not_reenqueue_occupancy_or_any_operator_prompt`;
`auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt`;
`sync_queue_pane_drops_shared_queue_rows_already_in_chat_history_when_scrollback_is_empty`;
`compact_fail_unstick_after_occupancy_drop_requeues_compact_only_not_last_human_turn`;
`session_load_cancel_resume_does_not_enqueue_human_turn_already_in_chat_history`;
skills order
(`agents_home_skills_shadow_grok_user_skills`,
`local_agents_skills_shadow_local_grok_skills`); UDAX toon filters; plan
soft-park filters. Extra restack-droppable neighbors live under *Required land
inventory* (plan present is not Approve, three-layer product prompt,
`from_config` cold catalog, SHA-aware `/rebuild`, all-PID `/rebuild` SIGUSR1, nucleo, Pause / Clear
finished, aborted thinking is not the live turn, TUI performance (typing, cancel, interject), user-guide hop and spend-order pins, seeded custom model on
`session/load` stays Chat Completions). Full residual-aligned blocks
below.

### Paint filters (restack land)

Helper tests are not paint. If a named filter has no matching `fn`, land
failed. Do not delete a red catalog test to finish a compile mop. SuperGrok
is paid: the compact meter is **included SuperGrok period limits**.
Do not call SuperGrok free.

| Filter identifier | Contract | Land |
|-------------------|----------|------|
| `status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining` | Status row paints `limits 28%`. Hover shows `72% left`. It does not push `SuperGrok period` | **Keep** |
| `hit_credits_click_dispatches_show_limits` | Click on the compact meter dispatches `Action::ShowLimits` | **Keep** |
| `titled_doge_composer_frame_is_prompt_border_not_context_yellow` | Titled composer frame is white (`prompt_border_active`); title only is yellow | **Keep** |
| `plan_approval_footer_paints_five_cta_vocabulary` | Idle plan panel footer paints Approve / Comment / Revise / Exit. Clarify is only after Comment, not an idle top-level CTA | **Keep** (old `soft_park_draw_paints_panel_*` names are gone; do not revive them) |
| `y_copies_the_plan_while_the_comment_overlay_is_open` | Focused plan comment composer inserts y. Bare y does not copy. | **Keep** |
| `plan_approval_pane_has_a_clickable_copy_control` | Copy is a clickable title-bar glyph left of `[↗]`, not a fifth idle CTA | **Keep** |
| `plan_approval_cta_row_does_not_paint_copy` | Approve / Comment / Revise / Exit row must not paint copy | **Keep** |
| `plan_approval_copy_button_click_copies_the_plan` | Clicking the copy control copies the plan | **Keep** |
| `selected_idle_cta_is_visually_marked` | Selected CTA is marked; leftover recorded-choice is not | **Keep** |
| `enter_submits_the_marked_idle_cta` | Enter submits the marked idle CTA; empty Enter never Approves | **Keep** |
| `enter_while_composing_a_comment_still_saves_the_comment` | Enter while commenting saves the line comment | **Keep** |
| `empty_enter_never_approves_even_when_approve_is_marked` | Empty Enter never Approves, even with Approve marked | **Keep** |
| `click_selects_a_cta_and_first_click_approve_still_submits` | Click marks the CTA and runs it; first Approve click still Approves | **Keep** |
| `second_click_on_already_selected_cta_still_submits` | Second click on the already-selected CTA still submits | **Keep** |
| `letter_key_types_and_is_not_the_only_submit` | Letter keys type; they are not the only submit | **Keep** |
| `sampling_config_auto_use_*` | `sampling_config_for_model` / `prepare_sampling_config_for_model` fills console failover when included SuperGrok period limits are full | **Keep** |
| `sampling_config_hops_to_sibling_included_before_dollar_credits` | Next stored SuperGrok login's included SuperGrok period limits beat this login's SuperGrok dollar credits | **Keep** |
| `limits_snapshot_second_process_within_the_hour_does_not_http` | Second grok-oss process within the hour reads the file lock snapshot and does not HTTP SuperGrok credits or Management credits APIs | **Keep** |
| `limits_snapshot_honor_ttl_fresh_within_hour_does_not_http` | HonorTtl with a snapshot younger than one hour does not HTTP | **Keep** |
| `limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour` | ForceRefresh still fetches when the snapshot is younger than one hour | **Keep** |
| `personal_included_period_limits_reset_uses_personal_supergrok_not_leftover_business_credits` | Personal included SuperGrok period limits stay the paying identity over leftover Business SuperGrok dollar credits | **Keep** |
| `compact_meter_stays_included_while_sibling_pool_has_remaining` | Compact meter stays on included SuperGrok period limits while a distinct sibling pool has remaining | **Keep** |
| `auto_compact_completed_preserves_todo_board` | AutoCompact does not wipe the UI todo board | **Keep** |
| `compact_complete_does_not_reenqueue_occupancy_or_any_operator_prompt` | `/compact` complete must not re-enqueue occupancy or any operator prompt | **Keep** |
| `auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt` | AUTO compact must not re-enqueue occupancy or any operator prompt | **Keep** |
| `sync_queue_pane_drops_shared_queue_rows_already_in_chat_history_when_scrollback_is_empty` | Compact-empty scrollback still drops painted `shared_queue` rows already in chat history | **Keep** |
| `compact_fail_unstick_after_occupancy_drop_requeues_compact_only_not_last_human_turn` | Compact-fail unstick requeues `/compact` only, not the last Human turn | **Keep** |
| `session_load_cancel_resume_does_not_enqueue_human_turn_already_in_chat_history` | Session load cancel-resume must not enqueue a Human turn already in chat history | **Keep** |
| `todo_badge_names_tasks_not_only_fraction` | Status-row badge names tasks, not only `614/638` | **Keep** |
| `status_header_todo_badge_names_tasks` | Agent status header paints `tasks N/M` and does not auto-open the pane | **Keep** |
| `nested_l2_overlay_todo_toggle_stays_findable` | Nested L2 overlay keeps that nested session's tasks badge and Ctrl+T | **Keep** |
| `hide_header_zeroes_*` | `hide_header` zeros status / welcome / dashboard chrome | **Keep** (serde default tests are not paint) |
| `forked_session_status_header_paints_switcher_and_dashboard` | Forked-session status header paints switcher plus `[Dashboard]`, not git plus cwd only | **Keep** (the yellow `/dashboard` banner is not this paint) |
| `forked_session_status_header_clicks_open_dashboard_and_cycle` | Header chips open the dashboard and cycle the fork family | **Keep** |
| `load_session_restores_fork_family_from_disk` | Resume of a persisted fork restores the parent as a live agent and stamps `forked_from` | **Keep** (paint tests alone cannot catch load dropping the family) |
| `failed_install_must_not_replace_or_signal_peers` | Failed `/rebuild` install must not replace the binary or SIGUSR1 peers | **Keep** |
| `version_without_tty` | `--version` first token is `grok-oss` with no TTY | **Keep** (substring `grok` is forbidden) |

```bash
# Prove the names still exist (missing fn = land failed), then run:
cargo test -p xai-grok-pager --lib -- status_bar_pushes_credits_compact_included_supergrok_period_limits \
  status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining \
  hit_credits_click_dispatches_show_limits \
  titled_doge_composer_frame_is_prompt_border_not_context_yellow \
  plan_approval_footer_paints_five_cta_vocabulary \
  auto_compact_completed_preserves_todo_board \
  compact_complete_does_not_reenqueue_occupancy_or_any_operator_prompt \
  auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt \
  sync_queue_pane_drops_shared_queue_rows_already_in_chat_history_when_scrollback_is_empty \
  compact_fail_unstick_after_occupancy_drop_requeues_compact_only_not_last_human_turn \
  session_load_cancel_resume_does_not_enqueue_human_turn_already_in_chat_history \
  todo_badge_names_tasks_not_only_fraction \
  status_header_todo_badge_names_tasks \
  nested_l2_overlay_todo_toggle_stays_findable hide_header_zeroes \
  forked_session_status_header_paints_switcher_and_dashboard \
  forked_session_status_header_clicks_open_dashboard_and_cycle \
  load_session_restores_fork_family_from_disk
cargo test -p xai-grok-shell --lib -- sampling_config_auto_use sampling_config_hops_to_sibling_included_before_dollar_credits \
  limits_snapshot_second_process_within_the_hour_does_not_http \
  limits_snapshot_honor_ttl_fresh_within_hour_does_not_http \
  limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour \
  personal_included_period_limits_reset_uses_personal_supergrok_not_leftover_business_credits \
  business_with_no_period_limits_payload_still_switchable_via_use_business \
  use_personal_switches_back_from_business_pin
cargo test -p xai-grok-pager --lib -- compact_meter_stays_included_while_sibling_pool_has_remaining
cargo test -p xai-grok-update --lib -- failed_install_must_not_replace_or_signal_peers
cargo test -p xai-grok-pager-bin --test version_without_tty
```

### SuperGrok session secret omitted from auth.json

The shell row is the duplicate writer in `xai-grok-shell` `src/auth/storage.rs`. It is not a re-export of login `storage`. This catalog entry is the named filter. It is not a claim that the full suite passed.

| path::test | Contract |
|------------|----------|
| `xai-grok-login` `storage::write_fallback_tests::supergrok_session_secret_is_not_written_to_auth_json` | A successful `CredentialsStore` write omits the SuperGrok session secret from `auth.json`. A failed store write leaves the file unchanged, secret included. A Grok Build file that still has `key` or `refresh_token` still loads. The service label stays `grok-build`. `write_auth_json` does not return an error solely because a secret was present. |
| `xai-grok-shell` `auth::shell_auth_storage::write_fallback_tests::supergrok_session_secret_is_not_written_to_auth_json` | The shell duplicate writer follows the same contract. |

```bash
cargo test -p xai-grok-login --lib -- supergrok_session_secret_is_not_written_to_auth_json
cargo test -p xai-grok-shell --lib -- supergrok_session_secret_is_not_written_to_auth_json
```

---

## Residual-aligned filter blocks (Validate honesty mirror)

Same commands as RESIDUAL § *Validate honesty* so open residual and this catalog
stay in sync when residual still lists them. Prefer editing **this file** when
a shipped neighbor leaves D0.

### Open residual + dual-auth regression

```bash
# 1. UDAX T0–T6
cargo test -p xai-grok-tools --lib -- toon json_to_toon dynamic_to_prompt free_text densify_mcp densify_structured task_output_handoff subagent_completed_handoff

# 2. Dual-auth (session ↔ console key hop + live re-bind + multi-add)
cargo test -p xai-grok-shell --lib -- resolve_credentials enforce_disable_api_key store_and_load_round_trip fingerprint_is_not_raw_key multi_add
cargo test -p xai-grok-sampler --lib -- rotate_ exhausted memo fingerprint hop_reason live_rebind
cargo test -p xai-grok-pager --lib -- login_ dual_auth_hop_reason
cargo test -p xai-grok-sampling-types --lib -- credit_exhausted

# 2b. Multi SuperGrok principals + live ranking + dual /limits + sibling poll
cargo test -p xai-grok-shell --lib -- upsert_personal_then_business team_login_then_personal_keeps dual_supergrok load_supergrok_candidates two_principals_billing enrich_candidates principal_limits_label non_active_poll_targets remember_both_principals included_usage poll_non_active_remembers
cargo test -p xai-grok-pager --lib -- format_dual_principals live_console_omits extra_principals_hook show_limits format_supergrok_session footer_names_live_principal limits_json_lists_two_supergrok_principals_when_both_slots_exist limits_json_honest_single_supergrok_session_cannot_see_team_plan

# 2c. Dual SuperGrok billing poll honesty (role fail notes, fill provenance, rank, doctor)
cargo test -p xai-grok-shell --lib -- auth_failed_poll billing_fail_note remember_poll_ok order_live_prefers_poll_ok format_human_dual_poll sibling_poll_skips_after_n session_needs_oidc_refresh ensure_fresh_refreshes_expired find_and_persist_refreshed
cargo test -p xai-grok-pager --lib -- dual_fill_provenance compact_status_active_auth_failed format_unified_fills format_dual limits_honesty

# 3. DOGE default / Human green rail + role map / hide_header / window titles / title items + bubble + clear-done
cargo test -p xai-grok-shared --lib -- hide_header stale_hide_title
cargo test -p xai-grok-pager-render --lib -- default_theme_is_doge resolve_from_config_no_config theme doge doge_accent_user_is_pure_green doge_accent_system_is_pure_cyan
cargo test -p xai-grok-pager --lib -- user_prompt_block_accent user_prompt_prefix_matches recap_accent
cargo test -p xai-grok-pager --lib -- hide_header window_title titles_on_session
cargo test -p xai-grok-pager --test settings_e2e -- hide_header
cargo test -p xai-grok-pager --lib -- bubble_copy_ append_bubble_copy_button_paints \
  clicking_human_bubble_copy clicking_assistant_bubble_copy clicking_wide_human_bubble_copy \
  clear_completed_todos

# 4. Plan soft-park A
cargo test -p xai-grok-pager --lib -- plan softer_park toast focus_plan plan_approval soft_park

# 5. session_reader / plan_validate / bulk_edit intercepts
cargo test -p xai-grok-tools --lib -- session_reader plan_validate bulk_edit_policy implement_memory opencode edit

# 5b. TUI self-screenshot
cargo test -p xai-grok-pager-render --lib -- tui_screenshot
cargo test -p xai-grok-pager --lib -- screenshot:: capture_tui_screenshot try_attach_tui_screenshot

# 5c. StreamResumed emit + stream headers timeout + transport footer
# Pager retry_chrome / clip_retry_reason / retrying_* and shell_collision have
# no matching fn (honesty leftover; not required land).
cargo test -p xai-grok-shell --lib -- stream_started_emits_retry_state_stream_resumed
cargo test -p xai-grok-sampler --lib -- wait_before_attempt_aborts_on_cancel retry_footer_reason retry_footer_backoff stream_headers_timeout_defaults
cargo test -p xai-grok-sampler --test stream_headers_timeout
cargo test -p xai-grok-sampler --test peer_process_rate_limit -- peer_process_does_not_sample_during_shared_rate_limit_cooldown
```

### Shipped neighbors (smoke if touching shared files)

```bash
# 6–8. Soft interject + btw + plan entry
cargo test -p xai-grok-shell --lib -- interject handle_interject
cargo test -p xai-grok-pager --lib -- interject force_interject cancel_turn
cargo test -p xai-grok-pager --lib -- btw
cargo test -p xai-grok-tools --lib -- enter_plan_mode
cargo test -p xai-grok-workspace --lib -- enter_plan_mode_not_auto enter_plan_mode_fast_path

# 9. usage.jsonl
cargo test -p xai-grok-shell --lib -- usage_log record_response_token_usage

# 10–11. Full gate + process pins
just check
grok-nix-helper assert-process-pins
```

---

## Operator cheat sheet (post-recon)

Minimum after import restore or onto tip land. Same seven classes as FORK
§ *Land checklist*, plus extra neighbors this catalog lists. Chrome-only is a
failed land. `just upstream-land-filters` reminds after assert. It does not
replace the cargo blocks or `just check`.

```bash
just upstream-assert-process-pins
grok-nix-helper assert-process-pins HEAD   # or onto tip
just upstream-land-filters              # assert + reminder; then run this sheet

# 1. CLI identity (first token grok-oss; substring "grok" is not enough)
cargo test -p xai-grok-pager --lib -- product_version_line_uses_grok_oss_not_bare_grok \
  resume_session_command_uses_grok_oss user_guide_resume_and_version_examples_use_grok_oss \
  user_guide_operator_cli_examples_use_grok_oss product_cli_name_is_grok_oss \
  print_exit_resume_hint_writes_expected_lines welcome_badge_brands_grok_oss \
  hero_subtitle_brands_grok_oss tutorial_list_title_brands_grok_oss
cargo test -p xai-grok-pager-bin --test version_without_tty

# 2. Config is a surface
cargo test -p xai-grok-pager --test settings_e2e -- hide_header always_expand_thinking \
  scrub_ascii_punct allow_worktree bubble_copy_buttons plan_approval_park
cargo test -p xai-grok-pager --lib -- theme_choices_include_doge_and_default_is_doge \
  hide_header_zeroes always_expand_thinking ctrl_t_expand_is_default \
  ctrl_t_collapse_is_default bubble_copy_buttons_on \
  append_bubble_copy_button_paints clicking_human_bubble_copy clicking_assistant_bubble_copy \
  clicking_wide_human_bubble_copy
cargo test -p xai-grok-shared --lib -- hide_header stale_hide_title
cargo test -p xai-grok-pager-render --lib -- prime_applies_scrub_ascii_punct_from_ui \
  prime_applies_always_expand_thinking_from_ui
cargo test -p xai-grok-shell --lib -- resolve_subagents_copies_allow_worktree

# 3. Token Economy ledger /spend (extra SQL, not SuperGrok dollar credits)
cargo test -p xai-grok-shell --lib -- spend_path_ingests_usage_jsonl_and_records_reconciliation
cargo test -p xai-grok-pager --lib -- show_spend_ingests_usage_jsonl_and_is_not_empty_default

# 4. DOGE / chrome paint
cargo test -p xai-grok-pager-render --lib -- default_theme_is_doge resolve_from_config_no_config \
  doge_accent_user_is_pure_green
cargo test -p xai-grok-pager --lib -- user_prompt_block_accent user_prompt_entry_renderer_paints_green_rail \
  paint_composer_box_cursor_uses_human focused_composer_paints_human_green_box_caret \
  doge_human_box_caret_plate_is_rgb_0_255_0 paint_composer_box_cursor_named_ansi_green_becomes_doge_rgb \
  agent_message_block_accent info_line_model_name_uses_accent_model \
  status_bar_pushes_credits_compact_included_supergrok_period_limits \
  status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining \
  hit_credits_click_dispatches_show_limits \
  titled_doge_composer_frame_is_prompt_border_not_context_yellow \
  plan_approval_footer_paints_five_cta_vocabulary \
  auto_compact_completed_preserves_todo_board \
  compact_complete_does_not_reenqueue_occupancy_or_any_operator_prompt \
  auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt \
  sync_queue_pane_drops_shared_queue_rows_already_in_chat_history_when_scrollback_is_empty \
  compact_fail_unstick_after_occupancy_drop_requeues_compact_only_not_last_human_turn \
  session_load_cancel_resume_does_not_enqueue_human_turn_already_in_chat_history \
  todo_badge_names_tasks_not_only_fraction \
  status_header_todo_badge_names_tasks \
  nested_l2_overlay_todo_toggle_stays_findable

# 5. Dual-auth hop after included SuperGrok period limits are full
cargo test -p xai-grok-shell --lib -- sampling_config_auto_use sampling_config_hops_to_sibling_included_before_dollar_credits \
  sampling_config_hop_team_remaining_personal_exhausted_not_dollars_or_console \
  sampling_config_hop_personal_remaining_team_exhausted \
  sampling_config_hop_both_remaining_team_first_then_personal \
  sampling_config_hop_both_included_exhausted_dollar_credits_before_console \
  sampling_config_hop_missing_heavy_false_100_keeps_sibling_included \
  sampling_config_hop_dollar_credits_on_both_missing_heavy_keeps_team \
  resolve_model_to_sampling_config_auto_use \
  afterburner_does_not_skip_mark_when_sibling_has_included_remaining \
  align_after_billing_switches_sticky_personal_full_to_business_included \
  prepare_sampler_for_turn_aligns_to_ranked_included_primary \
  prepare_sampler_for_turn_does_not_flatten_missing_heavy_100_off_sibling \
  prepare_sampler_for_turn_does_not_flatten_dollar_credits_on_both \
  pick_prefers_business_included_before_personal_when_both_have_remaining \
  order_credentials_business_included_before_personal_when_both_have_room \
  limits_snapshot_second_process_within_the_hour_does_not_http \
  limits_snapshot_honor_ttl_fresh_within_hour_does_not_http \
  limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour \
  limits_snapshot_stale_file_lets_waiter_become_leader_and_fetch_once \
  limits_snapshot_never_writes_access_tokens \
  billing_handler_uses_snapshot_hub_instead_of_unconditional_sibling_http \
  personal_included_period_limits_reset_uses_personal_supergrok_not_leftover_business_credits \
  business_with_no_period_limits_payload_still_switchable_via_use_business \
  use_personal_switches_back_from_business_pin \
  combined_included_remaining_sums_distinct_personal_and_business_pools \
  combined_included_remaining_does_not_double_count_unified_pool \
  combined_included_remaining_does_not_collapse_matching_percent_and_reset_into_one_pool
cargo test -p xai-grok-pager --lib -- compact_meter_stays_included_while_sibling_pool_has_remaining \
  active_spend_driver_stays_included_while_any_distinct_pool_has_remaining \
  matching_percent_and_reset_does_not_collapse_combined_remaining_into_one_pool

# 6. Last-session on start
cargo test -p xai-grok-pager --lib -- materialize_new_auto_opens_last_session_when_one_exists \
  materialize_new_auto_stays_welcome_when_no_last_session \
  materialize_new_auto_does_not_open_last_when_headless \
  from_pager_args_opens_last_session_on_start

# 7. Product skills are not a Python runtime
cargo test -p xai-grok-bundle --lib -- sanitize_rejects_non_excepted_skill_python \
  extract_archive_skips_non_excepted_skill_python \
  product_repo_skill_roots_have_no_non_excepted_python \
  default_product_skills_include_polish_and_subagent \
  default_product_skill_markdown_does_not_tell_agents_to_generate_python_or_bash
cargo test -p xai-grok-pager --lib -- user_guide_skills_are_not_a_python_runtime
cargo test -p xai-grok-tools --lib -- implement_memory_snapshot_intercept_does_not_spawn_shell \
  plan_validate_intercept_does_not_spawn_shell session_reader_list_intercept_does_not_spawn_shell \
  grok_oss_implement_memory_cli_bin_intercept_does_not_spawn_shell \
  generated_python_payload_is_not_skill_stub_intercept

# Extra neighbors this catalog lists (not a second numbered board)
cargo test -p xai-grok-pager --lib -- exit_plan_mode_present_is_not_operator_approve \
  empty_enter_on_revise_prompt_does_not_approve \
  soft_park_empty_ctrl_c_abandons_plan_approval \
  exit_plan_mode_keeps_mid_compose_draft_and_a_types \
  exit_plan_mode_modal_park_does_not_steal_mid_compose_keys \
  exit_plan_mode_empty_present_printable_goes_to_composer \
  exit_plan_mode_shows_overlay_even_in_yolo \
  work_control_chrome_matrix_pause_not_cancel_stop_not_pause \
  pause_button_click_dispatches_global_pause_not_cancel \
  idle_with_subagents_paints_pause_and_stop_hits \
  global_paused_idle_paints_resume_not_stop \
  clear_finished_action_idle_is_quiet_not_neon_green_or_magenta \
  clear_finished_click_does_not_open_subagent \
  user_guide_does_not_claim_automatic_host_hop_is_unshipped \
  user_guide_names_token_economy_spend_order \
  user_guide_limits_names_fail_open_and_named_commands window_title titles_on_session
cargo test -p xai-grok-tools --lib -- exit_plan_mode_tool_result_does_not_claim_operator_approval \
  default_max_allows_l2_to_spawn_l3 rust_edit_verify dangerous_cargo
# GitHub #141: child_task_description_is_concise is L2 must spawn L3 for greps/reads/edits (not easy-work-on-L2)
cargo test -p xai-grok-agent --lib -- child_task_description_is_concise
cargo test -p xai-grok-tools-api --lib -- \
  goal_instruction_parent_coordinates_and_l2_must_spawn_l3_for_tools \
  goal_instruction_carries_objective_and_contract_tokens
cargo test -p xai-grok-tools --lib -- \
  sequential_search_replace_succeeds_after_the_first_tool_call_returns_when_both_agents_were_assigned_the_same_write_paths \
  search_replace_succeeds_when_a_sibling_only_has_a_soft_write_paths_assignment \
  spawn_write_paths_overlap_is_a_soft_assignment_not_a_spawn_error \
  after_write_returns_held_is_empty_lock_must_be_released \
  reader_during_held_write_gets_published_pre_write_bytes_current_atomic_snapshot \
  two_live_agents_with_the_same_write_paths_spawn_without_error_l2_and_l3_may_be_assigned_the_same_file
cargo test -p xai-grok-shell --lib -- \
  migrate_v5_file_to_v6_adds_session_plans_without_dropping_v5_tables \
  plan_soft_sets_dock_open_without_requiring_markdown_write_lock \
  soft_planning_does_not_reset_the_primary_plan_it_makes_a_secondary_plan \
  present_upserts_session_plan_body_without_rewriting_plan_md \
  isolated_preview_and_present_read_sql_first_then_disk_plan_md_fallback \
  isolated_preview_prefers_rewritten_plan_md_over_stale_sql_snapshot \
  grok_oss_db_session_plans_are_not_the_token_economy_spend_ledger
cargo test -p xai-grok-shell --lib -- from_config_without_prefetch_produces_usable_catalog \
  baked_default_is_grok_46_medium_fork_contract \
  stream_started_emits_retry_state_stream_resumed \
  keep_unverified_persisted_model_keeps_seeded_custom_slug \
  seeded_test_model_keeps_chat_completions_backend \
  leader_is_older_than_same_semver_git_sha_identity \
  goal_rules_templates_parent_coordinates_and_l2_must_spawn_l3_for_tools \
  goal_task_discipline_parent_spawns_l2_not_product_tools
cargo test -p xai-grok-pager --lib -- \
  plan_soft_park_docks_right_not_centered_overlay \
  plan_soft_park_draw_right_pane_matches_side_panel_status \
  plan_row_click_does_not_enter_commenting \
  plan_loop_status_does_not_claim_side_panel_when_viewer_closed \
  plan_preview_ctrl_z_restores_wiped_human_box \
  plan_preview_key_treats_shift_enter_as_composer_text \
  plan_preview_shift_enter_inserts_newline_when_composer_multiline_on \
  plan_preview_shift_enter_sends_when_composer_multiline_off \
  plan_preview_session_multiline_shift_enter_sends \
  composer_multiline_off_shift_enter_sends_not_newline \
  composer_multiline_on_shift_enter_inserts_newline \
  composer_shift_enter_inserts_newline_and_does_not_submit \
  kitty_csi_u_shift_enter_inserts_newline_and_does_not_submit \
  plan_prompt_ctrl_z_restores_wiped_human_box \
  preview_typed_comment_rides_along_on_approve \
  prompt_tab_typed_comment_rides_along_on_approve \
  esc_with_human_box_draft_keeps_feedback_draft \
  tab_preview_prompt_keeps_human_box_draft \
  exit_with_human_box_draft_does_not_drop_unsent_text \
  approve_with_composer_comments_sends_one_human_line \
  empty_approve_does_not_send_composer_as_second_prompt \
  resume_restore_keeps_revise_box_draft \
  kitty_disambiguate_event_types_push_is_tracked \
  kitty_csi_u_shift_enter_key_report_is_not_a_push \
  csi_kitty_disambiguate_push_and_shift_enter_report_pass_through \
  isolated_present_preview_click_approve_does_not_drop_human_box_prompt \
  isolated_present_preview_typed_after_present_click_approve_sends_human_box_prompt \
  isolated_present_prompt_focus_click_approve_does_not_drop_human_box_prompt \
  isolated_present_click_approve_dispatches_interject_with_prompt_text \
  isolated_present_preview_enter_is_human_turn_then_click_approve \
  isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit \
  isolated_preview_idle_leftover_slash_plus_notes_click_approve_is_approve_with_comment \
  isolated_preview_vanished_pane_notes_enter_approves_with_comment \
  isolated_preview_idle_leftover_slash_plus_notes_enter_approves_with_comment \
  isolated_preview_approve_with_plan_composer_notes_submits_with_approve_not_as_prompt \
  isolated_preview_after_revise_rereads_plan_md_not_first_draft_snapshot \
  after_plan_exit_idle_ctas_must_not_stay_armed_for_the_exited_present \
  after_plan_exit_chrome_must_not_keep_plan_ready_side_panel_open \
  isolated_preview_must_paint_current_disk_plan_md_after_exit_and_represent \
  isolated_preview_dock_after_exit_paints_disk_and_does_not_rearm_plan_ready \
  isolated_preview_after_exit_represent_paints_disk_not_frozen_sql \
  after_plan_exit_esc_closes_isolated_preview \
  after_plan_exit_start_slash_enter_sends_and_does_not_approve \
  after_plan_exit_empty_enter_never_approves \
  after_plan_exit_kept_isolated_preview_paints_current_disk_plan_md_not_tech_md \
  after_plan_exit_esc_clears_isolated_preview_open_marker \
  after_plan_exit_closed_isolated_preview_composer_must_not_stay_plan \
  after_plan_exit_closed_isolated_preview_draw_must_not_keep_plan_chrome \
  after_plan_exit_slash_plan_docks_isolated_preview_not_ignored \
  after_plan_exit_slash_plan_with_body_submits_plan_update_not_only_stale_preview \
  slash_plan_with_args_already_in_plan_submits_plan_update \
  isolated_preview_plan_slash_with_body_submits_plan_update_not_only_stale_preview \
  isolated_preview_plan_slash_with_body_while_turn_running_sends_not_vanish \
  isolated_preview_second_plan_prompt_must_not_paint_stale_plan_as_live_present \
  user_guide_isolated_preview_rewrite_wait_on_second_plan_prompt \
  leftover_isolated_preview_bare_plan_exclusive_covering_from_current_disk \
  bare_plan_exclusive_blocks_nested_implementers_plan_soft_keeps_them_working \
  empty_enter_never_approves_exclusive_covering_present_github_122 \
  isolated_preview_must_not_close_on_nested_specialist_finish \
  isolated_preview_must_not_vanish_every_couple_of_minutes_on_nested_occupancy_tick \
  isolated_preview_has_no_plan_exit_wall_clock_timer \
  plan_soft_must_not_close_on_nested_tick \
  isolated_preview_soft_planning_does_not_pull_up_leftover_current_plan_md \
  plan_slash_with_body_is_update_turn_bare_and_soft_are_not \
  user_guide_plan_slash_with_body_submits_plan_update \
  after_plan_exit_slash_plan_soft_during_autocompact_docks_isolated_preview \
  after_plan_exit_without_current_disk_closes_leftover_tech_md_when_disk_is_mill \
  dock_open_must_not_bump_updated_at_over_rewritten_disk_plan_md \
  start_leaves_parked_isolated_preview_and_continues_interrupted_work \
  start_with_nothing_held_still_leaves_parked_isolated_preview \
  unstick_leaves_parked_isolated_preview_when_hung \
  user_guide_plan_exit_start_leaves_isolated_preview \
  plan_human_box_keystroke_burst_does_not_flush_unsent_draft_every_char \
  main_composer_keystroke_burst_does_not_flush_unsent_draft_every_char \
  plan_human_box_keystroke_burst_does_not_append_prompt_wal \
  main_composer_keystroke_burst_does_not_append_prompt_wal \
  idle_plan_overlay_does_not_demand_fast_ticks \
  plan_overlay_repeat_prepare_at_same_width_does_not_rebuild_markdown \
  cancel_does_not_wait_minutes \
  event_paste_plan_commenting_empty_defers_clipboard_image_probe \
  plan_feedback_ctrl_v_defers_clipboard_image_probe \
  agent_empty_bracketed_paste_defers_probe_for_clipboard_image \
  approve_or_revise_drains_plan_composer_images \
  compact_status_supergrok_on_dollar_credits_shows_dollars_not_free_period_pct \
  format_supergrok_session_with_weekly_and_dollar_credits \
  live_subagent_list_does_not_show_two_rows_with_the_same_description \
  format_activity_label_unlimited_retry_has_no_u32_max_fraction \
  live_subagent_list_shows_only_l2_and_reports_live_l3_count \
  l2_row_shows_live_l3_count_not_specialist_names \
  kill_already_exited_dismisses_paused_implementer_overlay \
  restore_nested_occupancy_does_not_unfinish_or_revive_dead_host \
  running_count_matches_listed_live_l2_not_l3 \
  click_tasks_open_on_compacting_row_opens_subagent \
  click_tasks_open_on_last_painted_row_opens_subagent \
  click_tasks_kill_on_compacting_row_emits_kill \
  open_subagent_fullscreen_sets_active_while_child_is_auto_compacting \
  parent_must_not_wait_for_the_model_after_waited_nested_already_completed \
  waiting_for_the_model_is_not_idle_when_nested_subagent_still_running \
  waiting_for_the_model_is_not_idle_when_prompt_is_queued \
  task_output_wait_clears_after_waited_nested_agent_completes \
  named_task_output_wait_clears_after_waited_nested_agent_completes \
  nested_overlay_drops_responding_after_child_acp_turn_completes \
  nested_overlay_write_clears_running_after_completed_handle_update \
  write_tool_call_completed_clears_pending_running_activity \
  stale_write_tool_running_drops_activity_after_bound \
  cancel_resend_cap_finishes_cancelling_overlay_turn \
  cancel_plan_mode_turn_with_queue_row_does_not_leave_cancelling_after_cancel_returns \
  stop_during_cancelling_finishes_cancel \
  plan_present_xejk_type_in_human_box_even_while_cancelling \
  nested_overlay_title_elapsed_matches_host_subagent_finished_duration \
  reopening_finished_nested_overlay_does_not_start_climbing_title_clock \
  subagents_live_list_drops_responding_after_subagent_finished \
  l2_finish_surfaces_to_l1_without_opening_nested_overlay \
  wait_on_completed_nested_id_missing_from_map_does_not_stay_running \
  silent_subagent_completed_wake_surfaces_turn_completed \
  auto_compact_started_after_subagent_finished_does_not_set_live_compact_activity \
  overlay_nested_status_click_opens_l3_session_view \
  interjection_echo_does_not_duplicate_last_human_prompt \
  image_interject_leaves_one_prompt_and_empty_queue \
  start_while_globally_paused_continues_interrupted_turn_once \
  start_on_idle_clean_session_does_not_invent_a_turn \
  start_with_cancel_resume_marker_continues_interrupted_turn \
  handle_rebuild_done_must_not_cancel_parent_so_session_load_adopts_like_disconnect \
  handle_rebuild_done_mid_turn_writes_cancel_resume_and_session_load_continues_the_turn \
  handle_rebuild_done_idle_completed_turn_does_not_write_cancel_resume_or_refire_last_prompt \
  session_load_drops_stale_cancel_resume_marker_when_primary_turn_finished_successfully \
  handle_rebuild_done_keeps_nested_subagents_for_resume \
  after_rebuild_nested_implementors_resume_from_occupancy_pending_or_wal \
  after_rebuild_composer_is_not_a_canned_apology_unless_that_was_the_unsent_draft \
  still_running_nested_work_is_not_occupancy_dropped_after_rebuild \
  rebuild_and_relaunch_starts_while_nested_subagents_are_running \
  rebuild_subcommand_parses \
  prompt_wal_appends_on_enter_before_model_wait \
  enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand \
  enter_after_paste_chip_must_wal_send_not_wipe_without_enqueue \
  enter_after_paste_chip_with_pause_button_chrome_still_sends \
  enter_while_drain_blocked_must_wal_queue_or_keep_composer \
  prompt_wal_appends_on_mid_turn_interject \
  prompt_wal_appends_on_queue_enqueue \
  prompt_wal_appends_on_approve_notes \
  ctrl_enter_mid_turn_dispatches_send_interject \
  queue_send_now_click_dispatches_send_interject \
  empty_ctrl_enter_mid_turn_does_not_send \
  enter_while_other_work_is_live_must_still_clear_composer \
  send_now_while_retrying_must_still_clear_composer \
  queued_prompt_edit_must_not_steal_later_send_clear \
  queued_goal_send_now_is_goal_action_not_stuck_composer_string \
  limits_help_lists_named_words_and_hyphenated_aliases \
  limits_hyphenated_aliases_match_unhyphenated_words \
  header_timeout_is_named_cold_start_class_with_retry_path \
  image_transcription_error_sending_request_is_named_transport_miss \
  request_error_stream_error_sending_request_is_named_transport_miss \
  request_error_stream_error_sending_request_does_not_wipe_human_image_line \
  user_guide_ctrl_enter_interjects_when_appropriate \
  user_guide_paste_chip_enter_sends_not_only_expands \
  interject_does_not_wait_minutes_or_block_paint \
  enter_soft_interject_must_not_leave_duplicate_prompt_in_composer \
  enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand \
  l2_overlay_enter_interject_must_not_leave_duplicate_prompt_in_composer \
  enter_send_must_not_leave_duplicate_prompt_in_composer \
  enter_at_end_of_last_composer_line_must_submit_immediately_not_silent_newline \
  enter_at_end_of_last_composer_line_mid_turn_must_interject_immediately_not_silent_newline \
  arrow_keys_then_enter_must_submit_the_same_body_not_a_different_path \
  session_load_restores_wal_send_missing_from_prompt_history \
  restore_prompt_wal_does_not_enqueue_committed_goal_slash_or_quoted_send \
  restore_prompt_wal_does_not_enqueue_committed_interject_or_queue \
  restore_pending_prompts_skips_bodies_already_recorded_in_chat_history \
  resume_restore_must_not_put_the_same_operator_prompt_in_composer_and_queue \
  resume_restore_must_not_arm_enter_interject_when_no_live_sampler_turn \
  resume_restore_must_not_show_waiting_when_nested_and_sampler_are_gone \
  after_rebuild_or_resume_plus_plan_exit_follow_up_must_not_wait_for_the_model_with_no_sampler \
  resume_restore_must_not_rehydrate_unsent_draft_and_queue_with_the_same_string \
  context_chip_names_sampling_window_when_catalog_differs \
  context_chip_hover_percent_uses_sampling_window_when_catalog_differs \
  footer_chip_uses_session_sampling_window_when_economic_cache_is_off \
  refresh_context_used_does_not_copy_catalog_into_session_sampling \
  management_meter_cache_policy_collect_force_background_honor_ttl \
  should_clear_management_meter_caches_force_with_key_only
cargo test -p xai-grok-tools --lib -- task_spawn_rejects_or_replaces_second_live_same_description \
  completed_subagent_task_output_is_capped_or_points_at_report \
  blocking_spawn_subagent_completed_to_prompt_format_is_capped
cargo test -p xai-grok-agent --lib -- implement_effort_two_does_not_spawn_two_review_rows_unless_operator_asked
cargo test -p xai-grok-update --lib -- failed_install_must_not_replace_or_signal_peers \
  build_fail_does_not_signal_leaders parse_version_output_extracts_identity \
  peer_relaunch_accepts_same_semver_different_sha \
  peer_relaunch_declines_equal_identity_on_same_path \
  peer_relaunch_accepts_deleted_inode_even_when_identity_equal \
  rebuild_must_exec_workspace_binary_not_stale_cargo_bin \
  installed_identity_must_match_workspace_git_sha \
  rebuild_signals_each_pid_after_composite_key \
  peer_pids_to_signal_excludes_self_dead_and_non_grok
cargo test -p xai-grok-pager --lib -- tui_rebuild_starts_from_session_workspace_not_process_cwd
cargo test -p xai-grok-workspace --lib -- repeated_open_without_close_keeps_one_search_per_root \
  distinct_roots_each_keep_one_search get_results_does_not_keep_a_stale_search_alive
cargo test -p xai-grok-shell --test test_image_strip_recovery -- \
  poisoned_image_session_recovers_within_the_failing_turn
cargo test -p xai-grok-shell --lib -- \
  image_attach_must_not_fail_human_turn_when_describe_http_error_sending_request \
  limits_snapshot_mode_for_get_billing_explicit_is_force_refresh \
  main_session_sampling_window_is_catalog_500k_even_when_economic_is_on \
  nested_session_sampling_window_stays_200k_when_catalog_is_500k \
  relaunch_drain_keeps_nested_ids_alive_after_grace_like_disconnect \
  relaunch_drain_keeps_parent_turn_until_idle_like_disconnect \
  pending_prompts_queue_snapshot_skips_sync_all \
  pending_prompts::tests::write_without_fsync_still_roundtrips \
  keystroke_burst_does_not_flush_unsent_draft_every_char
cargo test -p xai-grok-sampling-types --lib -- fold_spawn_prompt
cargo test -p xai-chat-state --lib -- parent_estimated_tokens_omit_huge_spawn_prompt
cargo test -p xai-tool-types --lib -- to_model_text_caps_huge_last_answer_for_parent_ingest
cargo test -p xai-grok-sampler --lib -- wait_before_attempt_aborts_on_cancel retry_footer_reason \
  retry_footer_backoff stream_headers_timeout_defaults
cargo test -p xai-grok-sampler --test stream_headers_timeout
cargo test -p xai-grok-sampler --test peer_process_rate_limit -- peer_process_does_not_sample_during_shared_rate_limit_cooldown

just check   # full gate before push/PR; cannot fail a deleted catalog test
```

**Name check before cargo:** `rg` each cheat-sheet identifier for a matching
`fn`. Helper-only green is a lie. Do not `rg` honesty leftovers that have no
`fn` (`retry_chrome_soft_reconnects_when_retry_stream_starts`,
`stream_resumed_without_prior_retry_clears_activity`, `clip_retry_reason_*`,
`retrying_activity_label_*`, `retrying_label_shows_timeout_*`,
`shell_collision_contract_covers_every_pager_command_and_alias`,
`default_title_items_include_agents`, `title_escape_never_empty_payload`,
`title_updates_gated_only_by_title_enabled`,
economic-mode
slash BuiltinAction, SuperGrok Heavy ranking optional label,
`default_multipoll_out_dir`, Hierarchical fast path cargo `fn`).

**Dogfood screenshot list** (after assert + catalog; operator check, not the
only check): Human/agent rails, titled composer white frame with yellow title
only, plan four idle CTAs (Approve / Comment / Revise / Exit), included SuperGrok period limits compact meter (click
opens `/limits`), SIGUSR1 fleet still alive after a **failed** install. Do not
accept "compile mop re-applied seams" without the seven-class cargo list.

**User-guide on onto:** shared path under
`crates/codegen/xai-grok-pager/docs/user-guide/` is **not** in `FORK_PATHS`.
Resolve conflicts for `/limits`, DOGE default, window titles / `title.enabled`
vs `hide_header`, and Grok OSS branding sections; do not wholesale-pin the
guide to Surmount. A guide with zero `/limits` hits is a failed land.

#### Vendored bm25 has no fxhash

crates.io `bm25` 2.3.2 pulled unmaintained `fxhash` 0.2.1
([RUSTSEC-2025-0057](https://rustsec.org/advisories/RUSTSEC-2025-0057.html),
accessed: 2026-08-27). Land must keep the path patch and lockfile without
that package.

| path::test | Contract |
|------------|----------|
| grok-nix-helper `justfile_contracts` `workspace_lockfile_has_no_unmaintained_fxhash` | `Cargo.lock` has no `fxhash` package; workspace patches `bm25` to `third_party/bm25` (rustc-hash) |

```bash
cargo test -p grok-nix-helper --lib -- workspace_lockfile_has_no_unmaintained_fxhash
```

Shell haystack ranking tests stay named (`haystack_bm25_*` in
`xai-grok-shell` `session/tool_index_tests.rs`). Do not
`cargo audit --ignore RUSTSEC-2025-0057`.

#### Vendored rhai has no smartstring

crates.io `rhai` 1.25.1 / 1.26.0 pulled unmaintained `smartstring` 1.0.1
([RUSTSEC-2026-0249](https://rustsec.org/advisories/RUSTSEC-2026-0249.html),
accessed: 2026-08-27). Land must keep the path patch and lockfile without
that package.

| path::test | Contract |
|------------|----------|
| grok-nix-helper `justfile_contracts` `workspace_lockfile_has_no_unmaintained_smartstring` | `Cargo.lock` has no `smartstring` package; workspace patches `rhai` to `third_party/rhai` (compact_str) |

```bash
cargo test -p grok-nix-helper --lib -- workspace_lockfile_has_no_unmaintained_smartstring
```

xai-workflow named tests stay. Do not
`cargo audit --ignore RUSTSEC-2026-0249`.

### CoT death spiral stop + compact not 75k (GitHub #133)

Surmount fork of SpaceXAI stream + compact. Isolated Preview looped
`Spawn dests of dest encoder skip` for 19m18s; compact then painted
`75.2k → 75.2k`. Client `StreamRepetitionGuard` is Fatal
(`RepetitiveGeneration`). Fixture `DEST_ENCODER_SKIP_LOOP` must be used
by tests. Compact summary 8192, reseed 32768. Oh My Pi is not in this
tree; do not invent internals. Upstream `[doom_loop_recovery]` stays
the SpaceXAI thinking-resample option.

| path::test | Contract |
|------------|----------|
| `xai-grok-sampler` `stream::dest_encoder_skip_repetition_tests::dest_encoder_skip_loop_is_repetitive` | Three copies of `DEST_ENCODER_SKIP_LOOP` count as a loop |
| `xai-grok-sampler` `stream::dest_encoder_skip_repetition_tests::dest_encoder_skip_single_sentence_five_times_is_repetitive` | Five copies of the first dest-encoder-skip sentence count as a loop |
| `xai-grok-sampler` `stream::dest_encoder_skip_repetition_tests::short_repeated_phrase_does_not_stop_the_turn_runaway_loop_still_does` | Four copies of a short phrase do not stop; five copies and the dest-encoder-skip pair three times still do (GitHub #223) |
| `xai-grok-sampler` `stream::dest_encoder_skip_repetition_tests::thought_line_loop_is_repetitive` | Thought-line copies of `DEST_ENCODER_SKIP_LOOP` count as a loop |
| `xai-grok-sampler` `stream::chat_completions::tests::chat_completions_stops_dest_encoder_skip_loop` | Chat Completions stops the dest-encoder-skip wall (Fatal) |
| `xai-grok-sampler` `stream::messages_tests::messages_stops_dest_encoder_skip_loop` | Messages stream uses the same Fatal breaker |
| `xai-grok-sampler` `stream::responses::tests::responses_stops_dest_encoder_skip_loop` | Responses stream uses the same Fatal breaker |
| `xai-grok-sampler` `retry::tests::classify_repetitive_generation_is_fatal` | Sentence loop is Fatal, not resample |
| `xai-chat-state` `actor::tests::compaction_reseed_of_unique_75k_history_must_not_leave_wasteful_75k_context` | Unique 75k history reseeds at most 32768 |
| `xai-chat-state` `compaction_utils_tests::compact_summary_budget_is_8192_tokens_and_reseed_reserve_is_32768` | Caps are 8192 and 32768 |

```bash
cargo test -p xai-grok-sampler --lib -- dest_encoder_skip_loop_is_repetitive \
  dest_encoder_skip_single_sentence_five_times_is_repetitive \
  short_repeated_phrase_does_not_stop_the_turn_runaway_loop_still_does \
  thought_line_loop_is_repetitive \
  chat_completions_stops_dest_encoder_skip_loop \
  chat_completions_stops_dest_encoder_skip_loop_in_thought \
  messages_stops_dest_encoder_skip_loop \
  responses_stops_dest_encoder_skip_loop \
  classify_repetitive_generation_is_fatal
cargo test -p xai-chat-state --lib -- \
  compaction_reseed_drops_dest_encoder_skip_loop_below_75_2k \
  compaction_reseed_of_unique_75k_history_must_not_leave_wasteful_75k_context \
  compact_summary_budget_is_8192_tokens_and_reseed_reserve_is_32768 \
  format_compact_summary_caps_unique_75k_body_to_compact_summary_budget \
  build_compacted_history_unique_75k_summary_stays_within_compact_summary_budget
```

### ACP per-path write lock CoW + share is allowed (GitHub #129)

Keywords: `try_acquire_write`, `try_acquire_read`, `write_paths`, CoW
`published` (`published_cow_snapshot`), `held()`, release after tool
return. Share is allowed. Exclusive is one edit-tool call, then Drop.
Surmount vs SpaceXAI: SpaceXAI does not encode this CoW reader plus
share-is-allowed assignment.

| path::test | Contract |
|------------|----------|
| `xai-grok-tools` `after_write_returns_held_is_empty_lock_must_be_released` | After write returns, `held()` is empty |
| `xai-grok-tools` `reader_during_held_write_gets_published_pre_write_bytes_current_atomic_snapshot` | Reader during held write gets CoW published pre-write bytes |
| `xai-grok-tools` `two_live_agents_with_the_same_write_paths_spawn_without_error_l2_and_l3_may_be_assigned_the_same_file` | Two live agents with the same `write_paths` spawn without error |

```bash
cargo test -p xai-grok-tools --lib -- \
  after_write_returns_held_is_empty_lock_must_be_released \
  reader_during_held_write_gets_published_pre_write_bytes_current_atomic_snapshot \
  two_live_agents_with_the_same_write_paths_spawn_without_error_l2_and_l3_may_be_assigned_the_same_file
```

### Personal refresh and plan instructions

This list does not mark the tests passed.

- `rejected_personal_refresh_does_not_send_the_expired_access_token`
- `network_refresh_failure_keeps_the_stored_token_and_is_not_a_rejected_grant`
- `use_personal_limits_installs_a_fresh_personal_token_and_does_not_keep_the_business_bearer`
- `personal_tab_says_run_grok_oss_login_when_the_personal_refresh_token_is_rejected`
- `header_says_grok_oss_login_when_the_personal_refresh_token_is_rejected`
- `plan_reminder_puts_open_questions_in_read_this_first`
- `named_home_agents_plans_path_is_writable_in_plan_mode`
- `repo_agents_reports_path_stays_refused_in_plan_mode`
- `personal_auth_poll_after_a_fresh_session_stores_credit_usage_percent_not_a_no_authorization_post`
- `plan_instructions_start_disjoint_contracts_together`

---

## Related

| Path | Role |
|------|------|
| [`FORK.md`](../../FORK.md) § *Upstream regression filters* | D1 one-page cheat + recon table |
| [`RESIDUAL.md`](../../RESIDUAL.md) § *Validate honesty* | D0 open residual mirror (may demote) |
| [`docs/upstream-history.md`](../../docs/upstream-history.md) | Import review checklist |
| `grok-nix-helper assert-process-pins` | Path presence gate (catalog file + seven class titles; not crate `fn`s) |
| `just upstream-land-filters` | Assert plus reminder to walk this catalog. Not a second inventory. |
| `doc/dev/research/fork-paths-hardening-2026-07-24.md` | Why FORK_PATHS + assert (list authority = grok-nix-helper import-upstream-export) |

*Catalog created 2026-07-30 from explore join inventory.*
