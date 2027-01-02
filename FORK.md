# Grok OSS fork notes

**Grok OSS** (`grok-oss`) is an **unofficial** open-source fork of
[xai-org/grok-build](https://github.com/xai-org/grok-build) (SpaceXAI’s Grok
Build CLI/TUI), maintained by [Surmount](https://github.com/SurmountSystems).

It is **not** affiliated with or endorsed by xAI / SpaceXAI. Trademarks and
product names belonging to xAI remain theirs.

**Why the fork exists:** upstream publishes under Apache-2.0 but **does not
accept external pull requests**. This repo accepts community PRs. If upstream
ever opens to outside contributions, Surmount intends to **open a PR** and try
to land the useful fork work there.

**Open source publication gap (pinned 2026-10-24).** This fork keeps
shipping. Upstream is
[xai-org/grok-build](https://github.com/xai-org/grok-build). Evaluate a
newer upstream export when one appears (`just upstream-detect` /
`grok-nix-helper detect-upstream-export`). Do not invent a last
publication date. Pointer:
[`docs/upstream-import-log.md`](docs/upstream-import-log.md).

## Contents

- [Vision](#vision)
- [Git flow](#git-flow)
- [Remotes](#remotes)
- [Syncing with xAI](#syncing-with-xai)
- [Hunter's razor](#hunters-razor)
- [Wasted human time](#wasted-human-time)
- [What Grok OSS adds](#what-grok-oss-adds-divergence-inventory)
- [Operator and Agent](#operator-and-agent)
- [File lock](#file-lock)
- [A direct instruction is work](#a-direct-instruction-is-work)
- [Hierarchical subagents](#hierarchical-subagents-specification-0016)
- [Process](#process)
- [Land checklist](#land-checklist-after-put-history--onto--import--join)
- [CI and local quality](#ci-and-local-quality)

## Vision

| Pillar | Practice |
|--------|----------|
| **Faithful** | Absorb xAI monorepo exports after review; keep `xai-grok-*` paths for alignment |
| **Complete history** | Surmount `main` is the continuous product archive; xAI is a content feed |
| **Open** | Pull requests welcome **here** |
| **Distinct** | Product **Grok OSS**, binary **`grok-oss`**, clear unofficial labeling |
| **Compatible** | Config and sessions under **`~/.grok`** (shared with upstream if both installed) |
| **Superset** | Fork features sit **on top of** upstream behavior, never hollow out core agent logic |

## Git flow

Normal feature branches → pull request → **`main`**. Temporary tool branches
(`import/*`, `onto-xai/*`) are not a second main; they land via PR.

On **open PRs**, catch up with `main` by **merge**, not rebase (no force-push
while CI runs). Detail: [`docs/git-workflow.md`](docs/git-workflow.md).

## Remotes

```bash
git remote add xai-org https://github.com/xai-org/grok-build.git   # once
# origin → SurmountSystems/grok-oss
# xai-org → xai-org/grok-build
```

## Syncing with xAI

xAI publishes force-pushed snapshots (bot author, often orphan roots, sometimes
short “Synced from monorepo” chains). GitHub may say histories are “entirely
different.” **Expected.** Treat them as a **tree feed**, not shared ancestry.

**Maintainer jobs** (do not confuse them):

| Job | Command | Result |
|-----|---------|--------|
| **Import**: their tree into Surmount history | `grok-nix-helper import-upstream-export` | `import/*` review branch → PR to `main` |
| **Stack on tip**: our product commits on their tip | `grok-nix-helper put-history-on-xai` | `onto-xai/*` (real **cherry-pick**; no `MODE=overlay`) |
| **Join `main` into onto**: landable graph | `grok-nix-helper join-main-into-onto` | same tip; `main` becomes ancestor; **tree kept** (`-s ours`) → PR |

When histories keep breaking: **stack product on their tip**, then **join
Surmount `main`** (`-s ours`) so GitHub compare/PR works, then PR to `main`.
Detect: `grok-nix-helper detect-upstream-export` or `just upstream-detect`.
The helper prepares git state. A human TTY signs: `git commit -S`.
Agents never GPG-sign and never `git commit`.

**GitHub tracking and git-flow (pinned 2026-09-08):** Plan Approve → new
GitHub issue with the full plan text. Bug report → new issue on the
appropriate origin, with screenshots. After the operator signs and
pushes, open or update the PR that describes all the work. Collaborative
work uses `feat/` / `fix/` / `docs/` branches from `main`. Canonical:
[`docs/github-tracking.md`](docs/github-tracking.md). Dual-pin
[`AGENTS.md`](AGENTS.md) 1b/1c, [`CONTRIBUTING.md`](CONTRIBUTING.md),
[`docs/git-workflow.md`](docs/git-workflow.md), host `~/.grok/AGENTS.md`.

Full process: [`docs/upstream-history.md`](docs/upstream-history.md)
Import log: [`docs/upstream-import-log.md`](docs/upstream-import-log.md)
Onto log: [`docs/upstream-onto-log.md`](docs/upstream-onto-log.md)

**Never:** reset Surmount `main` to xAI; GitHub “Sync fork” that drops Surmount
commits; unsigned commits; bulk tree rewrites without review.

## Hunter's razor

**Never assume competence.** Do not treat a solution as superior because it
comes from SpaceX, from xAI / SpaceXAI, or from a newer upstream export.
**Never assume someone else has thought everything through.**

A more recent upstream version may already solve a problem we have. We also
solve problems we find. Given two solutions, the result must always be
maximally meritocratic, even if that means synthesizing a better solution
from both. That is how a senior engineer solves problems. We balance the
constraints with the best knowledge we have.

This is not a license to ignore upstream. Evaluate both. Upstream can win.
Our fix can win. A synthesis can win. This is process law for Grok OSS
versus xAI / SpaceXAI upstream, not a slur.

## Wasted human time

A dropped operator prompt is a product defect. Repeating because the
harness lost the text is an engineering miss. The durability path is
the prompt write-ahead log (`prompt_wal.jsonl`). `/rebuild` and session
load must preserve that log the same way they preserve an unsent
composer draft and `pending_prompts.json`, once that file exists in the
tree. User-guide `04-slash-commands` `/rebuild` must say that relaunch
preserves the WAL once the file exists. Do not document that
preservation as shipped while the file is absent.

Named tests are Surmount contracts: quote the owed outcome, keep the
stronger assert, enroll them in
[`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md)
§ Prompt write-ahead log, do not fit them to a wipe. Meritocratic with
§ *Hunter's razor*. **Operator-verified known good (2026-09-02)** for
named tests that encode live `send`, `rebuild-flush`, `interject`, and
`plan-notes` appends.
Queue enqueue stays a catalog contract and is not that known-good mark.
Restore and skip tests stay contracts. Do not delete or weaken those
tests in recon, onto, import, or join. This pin does not replace
Hunter's razor, pasted-image tokens, lost-prompt integration tests,
Operator/Agent speaker labels, or the `/rebuild` persist named-test
list. Dual-pin: [`AGENTS.md`](AGENTS.md) § *Wasted human time* (hard
constraint 24). Host pointer: `~/.grok/AGENTS.md` § *The operator's
words are the spec*.

## What Grok OSS adds (divergence inventory)

Hierarchical: one complete sentence here, then a named `fn` plus crate, or a
linked doc. This list is the **defense inventory** for the next upstream merge.
A checkbox is not proof. Import restores `FORK_PATHS` (docs, scripts, packaging)
only. Product seams inside `xai-grok-*` survive onto only by cherry-pick plus
named cargo tests.

**When you ship a restack-droppable seam:** add the one-liner here with the
exact `fn` name; enroll that filter in
[`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md);
keep helper-green (substring `grok` on `--version`, theme file exists, schema
without `/spend` ingest, serde without a `/settings` row, rank helpers without
`sampling_config` hop keys) out of the land proof. Do not list a catalog
identifier that has no matching `fn`.

### Product

- [x] **Pooled SuperGrok 402 failover, limits pinning, and active-session orphan skip.** The pooled SuperGrok 402 failover, limits pinning, and active-session orphan skip live as `pooled_http_402_on_non_pool_key_fails_over_to_healthy_pool_slot`, `apply_limits_pins_to_sampler_config`, and `failover_skips_a_slot_another_session_marked_unhealthy` in `xai-grok-sampler`.
- [x] **Refusing agent writes to project-root `.grok/`.** The project-root `.grok/` refuse covers bash, search_replace, apply_patch, hashline edit, and opencode edit/write via `refuse_write_if_workspace_dot_grok` and `try_parse_workspace_dot_grok_refuse` in `xai-grok-tools`.
- [x] **`/limits` modal redesign.** The `/limits` Personal/Business tabs, pace indicator, aligned seats, and content-fitted height live as `open_limits_card_shows_personal_and_business_tabs_with_limits_and_credits_sections`, `business_overview_shows_pace_line_elapsed_percent_and_20_cell_tick`, `pool_seat_bars_align_with_active_marker_and_trailing_current`, and `limits_modal_height_fits_content_on_a_tall_terminal` in `xai-grok-pager`.
- [x] **Remote Nix dependency cache alignment.** Remote Nix dependency cache alignment sets `CARGO_PROFILE_RELEASE_STRIP` in `flake/grok-oss.nix` for both `cargoArtifactsRemote` and `grok-oss-remote`, proven by `grok_oss_remote_skips_check_and_uses_full_remote_codegen` and `cargo_artifacts_remote_and_grok_oss_remote_share_fingerprint_profile_env` in `grok-nix-helper`.
- [x] **Session Bus safety guards.** Session Bus safety guards include tab-scoped bus quit (`bus_quit_with_two_tabs_closes_only_the_addressed_tab` in `xai-grok-pager`), blocking `/new` `/fork` `/resume` over bus (`handle_socket_act_refuses_new_fork_resume_over_bus_type` in `xai-grok-pager`), sibling workspace concurrency guard (`bus_type_submit_refuses_when_sibling_workspace_has_live_turn` in `xai-grok-pager`), bus cancel targeting named children (`bus_cancel_kills_named_child_through_l1_socket` in `xai-grok-shell`), and bus look frame diagnostics (`look_frame_round_trips_with_and_without_started_at` and `encode_look_frame` in `xai-grok-shell`).
- [x] **Newly added pool account immediate polling.** The newly added pool account polling, failure logging, and failed-save cooldown live as `newly_added_pool_account_is_polled_and_shown_while_snapshot_is_fresh`, `unpolled_account_poll_path_and_last_attempt_write_log_failures`, and `last_poll_attempt_recorded_when_snapshot_save_fails` in `xai-grok-shell`.
- [x] **Reasoning-stall watchdog and 80% auto-compact threshold.** The reasoning-stall watchdog and 80% auto-compact threshold live as `auto_compact_threshold_default_is_80_percent`, `reasoning_stall_does_not_nudge_or_kill_while_a_tool_is_running`, and `reasoning_stall_after_nudge_a_later_tool_call_does_not_reset_the_kill_clock` in `xai-grok-pager`.
- [x] **Top-level L1 header tag `[L1]` per Spec 0016.** The top-level L1 header tag `[L1]` per Spec 0016, with L0 reserved for the separate Surmount app (GitHub #292), lives as `top_level_session_header_shows_l1` in `xai-grok-pager`.
- [x] **Capitalized Plan panel CTA buttons without pipe separators.** The capitalized `Approve` `Comment` `Revise` `Exit` buttons without pipes (GitHub #270) live as `plan_panel_idle_ctas_are_capitalized_buttons_without_pipes` and `plan_panel_idle_ctas_do_not_include_clarify` in `xai-grok-pager`.
- [x] **Isolated Preview `/plan --soft` saves unique descriptive ULID markdown under workspace `docs/features/`.** Isolated Preview `/plan --soft` saves model-drafted Isolated Preview plans as unique descriptive ULID markdown files under workspace `docs/features/` (GitHub #163), guarded by `soft_plan_writes_unique_descriptive_ulid_markdown_under_docs_features`. Two Isolated Preview drafts leave two files. The older Isolated Preview file stays. Exclusive `/plan` still writes session `plan.md`. Isolated Preview `/plan --soft` plans the requested work, guarded by `soft_plan_for_a_dark_theme_toggle_plans_that_work_and_does_not_repeat_the_canned_template`. Surmount chose this so Isolated Preview is a plan of the named feature, and work still starts only after Approve.
- [x] **Nested specialist HTTP 500 after an earlier tool call retries and the nested edit lands.** A nested specialist that hits one HTTP 500 after an earlier tool call resends that failed request, writes the later edit once, and finishes the nested turn (GitHub #142), guarded by `nested_specialist_http_500_after_an_earlier_tool_call_retries_and_the_nested_edit_lands`.
- [x] **Named `This diverges from upstream xAI` comments are labeled Grok OSS.** Remaining named `This diverges from upstream xAI` comments are labeled Grok OSS (GitHub #86), guarded by `named_diverges_from_upstream_comments_are_labeled_grok_oss`. Surmount chose this so a later upstream merge keeps those comments labeled as Grok OSS contracts, and the because-reason already written stays.
- [x] **In-process search via the `grep` and `ignore` crates, not a sidecar `rg` process and not `cargo install ripgrep`.** In-process search via the `grep` and `ignore` crates, not a sidecar `rg` process and not `cargo install ripgrep` (GitHub #111), guarded by `prepare_grep_without_offer_does_not_spawn_sidecar_rg`, `glob_lists_files_without_sidecar_rg`, and `grep_files_search_without_sidecar_rg`. Surmount chose this so grok-oss search keeps working when no `rg` binary is on PATH, and so `just install` does not cargo-install ripgrep.
- [x] **Main L1 turn silent reasoning stall ends before sixteen minutes.** Main L1 turn silent reasoning stall ends before sixteen minutes (GitHub #360), guarded by `main_turn_reasoning_stall_after_pool_server_errors_and_401_reauth_ends_before_sixteen_minutes`.
- [x] **Reasoning stall skips SendInterject for a live L3 and still kills at 15 minutes.** `AppView::apply_reasoning_stall` does not SendInterject live L3s at 10 minutes (`depth >= 2` or `parent_session_id` matching another child). L2 still gets the 10-minute interject nudge. A wedged L3 still KillSubagent at 15 minutes (GitHub #363), guarded by `reasoning_stall_skips_send_interject_for_live_l3_and_still_kills_at_15m`.
- [x] **Toast logs one sanitized `ui.toast` line to unified.jsonl.** `AgentView::show_toast` and AppView dashboard toast emit one sanitized `ui.toast` unified.jsonl line per toast; Agent view does not double-log (GitHub #362), guarded by `show_toast_logs_sanitized_message_and_session_id_to_unified_jsonl`.
- [x] **worktree_seed tests write post-checkout hooks only under the fixture clone.** worktree_seed tests write post-checkout hooks only under the fixture clone (GitHub #361), guarded by `install_post_checkout_hook_never_writes_to_global_hooks_path`.
- [x] **surmount-2 grok-oss-remote Nix GC pin.** surmount-2 `grok-oss-remote` is pinned at `/home/nixbuilder/grok-oss-gcroots/grok-oss-remote` until manual `gc-remote`, guarded by `install_pins_remote_gc_root_on_builder` and `gc_remote_is_manual_post_merge_recipe`.
- [x] **Remote grok-oss-remote-bin compiles without GROK_GIT_SHA.** `grok-oss-remote-bin` compiles without `GROK_GIT_SHA`; the thin `grok-oss-remote` wrapper sets `GROK_INSTALLED_GIT_SHA` (GitHub #364), guarded by `grok_oss_remote_decouples_git_sha_from_rust_compilation`.
- [x] **Installed SHA replaces a compile-time unknown SHA only.** The installed SHA replaces a compile-time unknown SHA only (GitHub #364), guarded by `installed_git_sha_overrides_unknown_compile_time_sha_only`.
- [x] **just check-remote caches a green receipt by source content hash.** `just check-remote` caches a successful receipt by source content hash, excluding `.git`, `target`, and `.grok-git-sha`, with `GROK_CHECK_REMOTE_FORCE=1` bypass (GitHub #364), guarded by `check_remote_caches_green_receipt_by_source_content_hash_with_force_bypass`.
- [x] **`/plan --soft` shows the drafting placeholder while L1 drafts.** While L1 is drafting, `/plan --soft` shows the drafting placeholder and does not synthesize, persist, or render a canned template; the real plan is persisted when L1 presents it (GitHub #365), guarded by `soft_plan_while_l1_is_drafting_does_not_synthesize_or_persist_canned_template`.
- [x] **`grok-oss bus plan` returns the newest existing open plan.** `grok-oss bus plan` returns the newest existing open plan, and an inactive or resolved `plan_mode.json` pin does not override a newer descriptive Isolated Preview file (GitHub #366), guarded by `inactive_resolved_plan_mode_pin_does_not_override_newer_descriptive_soft_plan` and `bus_plan_returns_newest_open_soft_plan_over_stale_resolved_plan_mode_pin`.
- [x] **Isolated Preview is not exclusive `/plan` after bus type+submit of `/plan --soft`.** After `bus type --stdin --submit` of `/plan --soft`, L1 TurnRunning with subagents n: 0 must not park Isolated Preview as exclusive `/plan` (GitHub #377). Look is not `plan_ready`. `dock_open` is not true on a missing `read-...-<ULID>.md`. Controls agree with drawn buttons. Isolated Preview stays a side pane while L1 drafts (GitHub #365). Leftover Isolated Preview drafting still closes when L1 is Idle with nested L2/L3 running (GitHub #375). Guarded by `bus_type_submit_plan_soft_look_is_not_plan_ready_while_l1_turn_running_with_no_subagents`, `bus_type_submit_plan_soft_does_not_open_fullscreen_drafting_placeholder_or_arm_comment_on_missing_file`, `bus_plan_inventory_does_not_report_dock_open_on_missing_read_slug_when_only_zero_byte_plan_ulid_exists`, and `bus_controls_match_visible_soft_plan_ctas_after_plan_soft_submit_with_no_descendants`. KEEP GitHub #365 `soft_plan_while_l1_is_drafting_does_not_synthesize_or_persist_canned_template`. KEEP GitHub #375 `soft_plan_dock_closes_or_undocks_when_l1_spawns_subagents`, `soft_plan_never_shows_work_starts_only_after_approve_while_children_running`, `bus_look_reports_children_running_not_plan_ready_when_descendants_active`, and `bus_controls_agree_with_visible_dock_buttons`.
- [x] **`bus connect` on Welcome landing paints compact `◉ <client>`.** `bus connect` on the initial Welcome landing (New worktree / Resume session / Changelog / Quit) paints compact `◉ <client>` on Welcome chrome (GitHub #379). Connect does not dismiss landing. Guarded by `bus_connect_paints_armed_chip_while_welcome_landing_is_still_the_main_pane`.
- [x] **Exclusive `/plan` from Welcome landing dismisses Welcome and shows the plan_ready overlay after present.** `bus type --submit` of exclusive `/plan ...` from that landing dismisses Welcome, reveals the hidden home session, and shows the exclusive plan_ready overlay (Approve / Comment / Revise / Exit) when the planning turn presents (GitHub #379). Covering is not opened at bus type/key submit of `/plan <description>`. Hard `/plan` covering still waits for Approve after present. Isolated Preview leftover (`/plan --soft`) stays leftover, not exclusive covering. Isolated Preview is not exclusive `/plan`. Guarded by `bus_type_submit_exclusive_plan_from_welcome_landing_dismisses_and_shows_plan_ready_overlay`.
- [x] **UDAX JSON→TOON (T0-T6)**: model-facing structured JSON densifies via
  shared `util/toon` (`GROK_TOOL_RESULT_FORMAT=toon|json|auto`; unset default
  is **toon**; `auto` stays an explicit token). Not a land class. Catalog
  residual-aligned filters: `toon`, `json_to_toon`, `densify_mcp`,
  `densify_structured`, `task_output_handoff`, `subagent_completed_handoff`.
  Detail:
  [`doc/dev/research/udax-json-toon-2026-07-26.md`](doc/dev/research/udax-json-toon-2026-07-26.md)
- [x] **ULID helper**: `xai_grok_tools::util::ulid` mints 26-char Crockford
  base32 ids for new work/log/tool artifacts; task UUID v7 unchanged. No land
  `fn`. Detail:
  [`doc/dev/research/ulid-helper-2026-07-25.md`](doc/dev/research/ulid-helper-2026-07-25.md)
- [x] **usage.jsonl append log**: fail-open per-session spend log at end of
  model turns (`session/usage_log.rs` ← `record_response_token_usage`). This
  is the **append log**, not `/spend` ingest. Catalog residual: `usage_log`,
  `record_response_token_usage`. Detail:
  [`doc/dev/research/usage-jsonl-2026-07-25.md`](doc/dev/research/usage-jsonl-2026-07-25.md)
- [x] **Last session on start**: interactive `grok-oss` with a remembered last
  session for this working directory opens that session, not Welcome.
  First-ever use stays Welcome. Headless does not steal last-session. Distinct
  from continue interrupted turn (`canceled_turn_resume.json`) and from
  `/resume`. Land: `materialize_new_auto_opens_last_session_when_one_exists`
  (`app/session_startup.rs`). Siblings (enroll so Welcome / headless cannot
  regress silently): `materialize_new_auto_stays_welcome_when_no_last_session`,
  `materialize_new_auto_does_not_open_last_when_headless`,
  `from_pager_args_opens_last_session_on_start`.
- [x] **Finished nested sessions must not hang L1 chrome**: an L1 wait
  whose nested id already exited must not stay on `Waiting for the model`
  with a climbing timer. Duplicate Human `[Image #1]` after send is FAIL.
  Overlay L3 status click must open that specialist view (`/dashboard` is
  not `/running`). Frozen overlay elapsed after the nested ACP turn-end.
  Overlay title after `SubagentFinished` equals host `duration_ms`
  (54m34s), not a later spawn-wall clock (1h14m). Reopening a finished
  overlay must not start a climbing title clock. Live list must drop
  Responding. L2 finish must surface on L1 without opening the overlay
  (wait tool completes; silent `subagent-completed-*` wake still paints
  TurnCompleted). After `info.finished`, `AutoCompactStarted` must not
  set live compact. A completed nested id missing from the map is not
  still running. `Waiting for the model` is also the live sampler wait.
  Chrome must distinguish live nested wait, live sampler / `TurnRunning`
  with no completed-wait fallthrough, queued `pending_prompts` (1 queued
  while nested still running), and false wait after nested ids already
  completed. Do not call that string a hang without evidence. `/unstick`
  stays operator-invoked; do not auto-fire it on a long live wait.
  Named tests are Surmount / grok-oss fork contracts:
  `parent_must_not_wait_for_the_model_after_waited_nested_already_completed`,
  `waiting_for_the_model_is_not_idle_when_nested_subagent_still_running`,
  `waiting_for_the_model_is_not_idle_when_prompt_is_queued`,
  `nested_overlay_drops_responding_after_child_acp_turn_completes`,
  `nested_overlay_title_elapsed_matches_host_subagent_finished_duration`,
  `reopening_finished_nested_overlay_does_not_start_climbing_title_clock`,
  `subagents_live_list_drops_responding_after_subagent_finished`,
  `finished_nested_agent_is_not_painted_responding_with_a_climbing_timer_and_live_cell_is_not_0k_after_tool_work`,
  `vacant_occupancy_restore_drops_responding_when_meta_says_host_exited`,
  `l2_finish_surfaces_to_l1_without_opening_nested_overlay`,
  `wait_on_completed_nested_id_missing_from_map_does_not_stay_running`,
  `silent_subagent_completed_wake_surfaces_turn_completed`,
  `auto_compact_started_after_subagent_finished_does_not_set_live_compact_activity`,
  `overlay_nested_status_click_opens_l3_session_view`,
  `interjection_echo_does_not_duplicate_last_human_prompt`,
  `image_interject_leaves_one_prompt_and_empty_queue`,
  `after_rebuild_or_resume_plus_plan_exit_follow_up_must_not_wait_for_the_model_with_no_sampler`.
  When Goal status is Done (`[Goal: Done]`), live `goal achievement skeptic` nested rows (and `goal summarizer` on the same spawn or stop path) must stop instead of staying Responding with a running timer, and a second skeptic or summarizer must not spawn while one is already live (`goal_done_stops_live_goal_achievement_skeptics`, `second_goal_achievement_skeptic_is_not_spawned_while_one_is_live`, `goal_done_does_not_leave_live_goal_summarizer_started_after_complete`). Pager `GoalUpdated` with status `complete` applies the host-exit nested stop to those rows, a `goal summarizer` SubagentSpawned after Complete gets that same stop, coordinator spawn rejects a second live `goal achievement skeptic` or `goal summarizer`, and Goal Complete cancels the host goal-role tokens those children hold so they actually end. Coordinator uniqueness `SpawnError::Runtime` whose message contains `A live subagent already has description 'goal achievement skeptic'` must not map to `skeptic_failure` / `no verdict produced`. L1 gets Achieved / not-refuted (join the live skeptic's verdict onto uniqueness-admitted cold rows; fail-open not-refuted when there is no live parse-class verdict), or an explicit FAIL that names the spawn error, not a hang and not an INFRA pause. Issue 277 (https://github.com/SurmountSystems/grok-oss/issues/277). Tests: `uniqueness_reject_of_goal_achievement_skeptic_still_returns_not_refuted_to_l1`, `n3_cold_panel_does_not_synthetic_refute_when_uniqueness_admits_only_one`, `uniqueness_runtime_error_does_not_render_no_verdict_produced_hang`, `finished_goal_achievement_skeptic_releases_description_for_second_default_spawn`, `resume_from_live_goal_achievement_skeptic_joins_instead_of_uniqueness_reject`. Do not mark 277 closed until the coordinator uniqueness join (skip uniqueness reject when `resume_from` is the live reserved-description child; release the reserved description from `active` as soon as the child finished) lands with this harness mapping. Stacking a second truly-live spawn without `resume_from` stays rejected (`second_goal_achievement_skeptic_is_not_spawned_while_one_is_live`).
- [x] **Soft process-rule reminders (I)**: `/settings` process-rule strings
  inject as **soft** `<system-reminder>` text on nested spawn (same family as
  `write_paths`). Spawn still succeeds. A third implementor L2 still spawns.
  Extra L2s are not auto-killed. Off or empty adds no extra reminder text.
  Do not hard-cap at two. "only two implementor L2s allowed" is example help
  copy, not a spawn reject and not `MAX_LIVE_L2S=2`. Keep such reminders
  soft for now. Two agents may share a file. Exclusive write is one tool
  call then release. Diverges from SpaceXAI (upstream has no this
  `/settings` list). Crate: `xai-grok-tools`
  `reminders/process_rule_reminders.rs`, `implementations/grok_build/task/mod.rs`,
  `implementations/grok_build/task/admission.rs`. Tests:
  `process_rule_reminder_configured_third_l2_still_spawns`,
  `process_rule_reminder_text_in_nested_spawn_prompt`,
  `process_rule_reminders_off_nested_spawn_has_no_extra_reminder_text`,
  `process_rule_reminders_off_injects_no_extra_reminder_text`,
  `example_only_two_string_is_not_a_spawn_reject`.
- [x] **Binary / branding is `grok-oss`**: `grok-oss --version` first token is
  **`grok-oss`**, not bare `grok` (substring `grok` is how `grok 1.0.3` stayed
  green). Resume and relaunch hints are `grok-oss --resume`. Welcome, tutorial,
  and hero chrome say **Grok OSS**. Crate: `xai-grok-pager`
  `client_identity.rs`, `app/mod.rs`, `views/welcome/`, `views/tutorial.rs`,
  `docs.rs`; bin: `xai-grok-pager-bin` `version_without_tty`. Tests:
  `product_cli_name_is_grok_oss`,
  `product_version_line_uses_grok_oss_not_bare_grok`,
  `resume_session_command_uses_grok_oss`,
  `print_exit_resume_hint_writes_expected_lines`,
  `user_guide_resume_and_version_examples_use_grok_oss`,
  `user_guide_operator_cli_examples_use_grok_oss`,
  `welcome_badge_brands_grok_oss`, `hero_subtitle_brands_grok_oss`,
  `tutorial_list_title_brands_grok_oss`; plus
  `cargo test -p xai-grok-pager-bin --test version_without_tty`.
- [x] **OpenRouter**: separate model option (`openrouter-grok-4.5`);
  login/logout; secret store; optional Zed credential probe (read-only).
  Neighbor (not class 1): `referer_is_surmount_*`, `title_is_grok_oss`.
- [x] **SuperGrok session secrets use Secret Service only**:
  This is not the OpenRouter key. grok-oss uses Secret Service (service
  `grok-build`). Items: `supergrok-session:{account}`,
  `supergrok-session:{account}#refresh_token`, `supergrok-pool:{user_id}`,
  `supergrok-pool:{user_id}#refresh_token`. A leftover file secret moves
  to Secret Service, is read back, then the leftover file secret is
  dropped. grok-oss does not keep SuperGrok `key` or `refresh_token` in
  the `auth.json` blob. grok-oss does not use a file mirror of
  `CredentialsStore`. grok-oss does not keep a kernel keyring fallback.
  Grok Build still reads `xai::api_key` from `auth.json`. `auth.json`
  stays a parseable `AuthStore`. Account id, user id, auth mode, and the
  other non-secret fields stay, and the field names stay, so Grok Build
  can parse the file. A Grok Build file that still has `key` or
  `refresh_token` still loads. After the store write succeeds, those
  secret strings are omitted from the file, and a later read restores
  them from Secret Service. A failed store write leaves the file bytes
  unchanged, secret included. `write_auth_json` returns Ok after a
  successful store write. It does not return an error solely because a
  secret was present. Crate: `xai-grok-login` `credentials_store.rs`.
  Tests: `secret_service_round_trip_session_key`,
  `secret_service_round_trip_refresh_token`,
  `secret_service_down_fails_loudly`,
  `one_time_file_secret_moves_to_secret_service_then_file_is_gone`,
  `empty_provider_credentials_json_still_loads`,
  `kernel_keyring_fallback_is_gone`,
  `grok_build_still_reads_console_api_key_from_auth_json`, plus
  `supergrok_session_secret_is_not_written_to_auth_json` in
  `xai-grok-login` and in the duplicate writer
  `xai-grok-shell` `src/auth/storage.rs` (not a re-export).
- [x] **SuperGrok login pool and refused emails**: SuperGrok is paid.
  `xai-grok-login` `pool.rs`, `model.rs` `email_is_refused`, `flow.rs`
  refused slice. Pool details live in `$GROK_HOME/supergrok_pool.json`.
  Secrets live in Secret Service, not in `auth.json`. No cap on
  accounts (#326). pager-bin / pager CLI `Login { pool }`: `grok-oss login
  --pool` writes the pool file and Secret Service items; `grok-oss
  login` without `--pool` is the personal slot; `grok-oss login
  --api-key` is the console key. Listed emails are refused and skipped
  for grok-oss use; those store items are not deleted. Empty list
  refuses nothing. grok-oss does not put `{base}::pool::` keys in
  `auth.json`. pager test:
  `refused_list_reaches_login_through_caller_without_login_depending_on_shell`.
  Pool tests: `pool_stores_four_accounts_and_refuses_a_fifth`,
  `pool_and_login_refuse_listed_email`,
  `refused_email_list_comes_from_config_and_empty_list_refuses_nothing`,
  `refused_email_skip_leaves_auth_json_entry_untouched`,
  `pool_load_skips_listed_email`, `pool_rotates_on_rate_limit`,
  `pool_skips_limited_account_until_reset`,
  `pool_all_accounts_limited_names_earliest_reset`,
  `pool_reads_old_auth_json_without_changes`,
  `pool_refresh_does_not_overwrite_another_account`,
  `pool_is_not_in_auth_json`, `email_is_refused_trims_and_ignores_case`.
  Bus parse:
  `refused_sign_in_emails_missing_or_empty_parses_as_empty_vec`.
  `accounts_tab.rs` fixture is `user@example.com` (named test
  `accounts_tab_lists_every_stored_oauth_identity_and_the_console_api_key`).
- [x] **Multi-key OpenRouter**: comma lists / failover keys for credit +
  rate-limit rotation. FORK claims; not a land class.
- [x] **Dual-auth hop after included SuperGrok period limits are full**:
  SuperGrok is **paid**. While included SuperGrok period limits still have
  room, stay on SuperGrok session (`sampling_config` omits console failover).
  After those included limits are full, `sampling_config` fills console
  failover and also switches the API host (SuperGrok proxy ↔ `api.x.ai`).
  Rank helpers alone are not this class. Crate: `xai-grok-shell`
  `agent/config_tests.rs`. Tests:
  `sampling_config_auto_use_fills_console_hop_after_included_full`,
  `sampling_config_auto_use_omits_console`,
  `sampling_config_auto_use_omits_console_while_supergrok_included_headroom`,
  `resolve_model_to_sampling_config_auto_use`,
  `sampling_config_auto_use_dollar_credits_keep_session_console_failover`.
  Per-turn reconstruct:
  `prepare_sampler_for_turn_aligns_to_ranked_included_primary`
  (`session/acp_session_impl/sampler_turn.rs`).
- [x] **Any stored SuperGrok login with included remaining before SuperGrok dollar credits**:
  Any stored SuperGrok identity with remaining included SuperGrok period
  limits stays ahead of SuperGrok dollar credits and console. The personal
  SuperGrok JWT is the paying identity when personal included SuperGrok
  period limits have room. Operators switch SuperGrok identity with
  use-personal / use-business on `$GROK_HOME/limits_pins.json`. That sidecar
  is not a new `[auth]` key. Stock `preferred_method = "api_key"` still pins
  console. After both included pools are exhausted, SuperGrok dollar credits
  rank before console. Do **not** flatten remaining to zero from `usagePct` /
  `creditUsagePercent` 100 plus missing SuperGrok Heavy. Prior remaining
  stays. A memo without a usage reading still forces remaining 0. Used
  percent below 100 still sets remaining from the percent helper. The
  client must not invent used-up included SuperGrok period limits from a
  100% + missing Heavy snapshot. SuperGrok Heavy ranking optional label is
  **not** implemented. SuperGrok Heavy is a real distinct weekly pool. This
  file does not diagnose product usage of that pool. Rank helpers alone
  are still not hop. Crate: `xai-grok-shell` `agent/config_tests.rs`,
  `session/acp_session_impl/sampler_turn.rs`. Tests:
  `sampling_config_hop_team_remaining_personal_exhausted_not_dollars_or_console`,
  `sampling_config_hop_personal_remaining_team_exhausted`,
  `sampling_config_hop_both_remaining_team_first_then_personal`,
  `sampling_config_hop_both_included_exhausted_dollar_credits_before_console`,
  `sampling_config_hop_missing_heavy_false_100_keeps_sibling_included`,
  `sampling_config_hop_dollar_credits_on_both_missing_heavy_keeps_team`,
  `prepare_sampler_for_turn_does_not_flatten_missing_heavy_100_off_sibling`,
  `prepare_sampler_for_turn_does_not_flatten_dollar_credits_on_both`.
  Identifiers
  `sampling_config_hops_to_sibling_included_before_dollar_credits` and
  `sampling_config_auto_use_dollar_credits_keep_session_console_failover`
  name SuperGrok dollar credits. This file does not claim live Business
  remaining or a live window hop.
- [x] **Personal SuperGrok JWT is the paying identity**: spend included SuperGrok
  period limits on a stored personal SuperGrok login first when those included
  SuperGrok period limits have room. A Team / Business SuperGrok JWT is not
  the paying source while that personal login exists (that JWT settles as
  team postpaid OAuth / Grok Build and can debit the Billing Credits card).
  Operators switch SuperGrok identity with use-personal / use-business on
  `$GROK_HOME/limits_pins.json`. No new `[auth]` keys. Stock
  `preferred_method = "api_key"` still pins console. Team-only login still
  uses the Team JWT. Crate: `xai-grok-shell` `auth/supergrok_identity_rank.rs`,
  `auth/manager_tests.rs`, `auth/limits_pins.rs`. Tests:
  `live_operator_numbers_omit_team_jwt_while_personal_included_and_dollar_credits_remain`,
  `personal_included_period_limits_reset_uses_personal_supergrok_not_leftover_business_credits`,
  `business_with_no_period_limits_payload_still_switchable_via_use_business`,
  `use_personal_switches_back_from_business_pin`,
  `pick_prefers_business_included_before_personal_when_both_have_remaining`,
  `order_credentials_business_included_before_personal_when_both_have_room`,
  `align_to_ranked_free_period_primary_switches_sticky_team_base_to_personal`.
- [x] **Sibling included SuperGrok period limits before SuperGrok dollar credits**:
  remaining included SuperGrok period limits on a **paying** SuperGrok identity
  (personal JWT) beat SuperGrok dollar credits. Team JWT remaining is not a
  SuperGrok paying source while a personal SuperGrok login exists. After-burner
  skip only when every paying included pool is exhausted. Tests:
  `sampling_config_hops_to_sibling_included_before_dollar_credits`,
  `afterburner_does_not_skip_mark_when_sibling_has_included_remaining`
  (`auth/allowance_exhaust_from_billing.rs`). Compact meter stays on included
  SuperGrok period limits while a sibling pool has remaining:
  `compact_meter_stays_included_while_sibling_pool_has_remaining`,
  `active_spend_driver_stays_included_while_any_distinct_pool_has_remaining`
  (`views/credit_bar.rs`). Combined remaining sums distinct pools and does not
  double-count a unified pool:
  `combined_included_remaining_sums_distinct_personal_and_business_pools`,
  `combined_included_remaining_does_not_double_count_unified_pool`,
  `combined_included_remaining_does_not_collapse_matching_percent_and_reset_into_one_pool`.
  Compact remaining / Active driver:
  `matching_percent_and_reset_does_not_collapse_combined_remaining_into_one_pool`.
- [x] **One-process SuperGrok billing file lock**: one `grok-oss` process fetches
  SuperGrok billing; others read `$GROK_HOME/limits_snapshot.json`. Automatic
  limits and credits fetch is at most once an hour per machine through that
  snapshot hub. ForceRefresh still fetches (explicit `/limits` and
  `grok-oss limits`). The snapshot never stores JWTs or API keys. Crate:
  `xai-grok-shell` `auth/limits_snapshot_hub.rs`, `extensions/billing.rs`.
  Tests:
  `limits_snapshot_second_process_within_the_hour_does_not_http`,
  `limits_snapshot_honor_ttl_fresh_within_hour_does_not_http`,
  `limits_snapshot_force_refresh_leader_http_fetches_when_snapshot_is_younger_than_one_hour`,
  `limits_snapshot_stale_file_lets_waiter_become_leader_and_fetch_once`,
  `limits_snapshot_never_writes_access_tokens`,
  `billing_handler_uses_snapshot_hub_instead_of_unconditional_sibling_http`.
- [x] **Dual-auth resolve, 429, and credit memo (FORK claims; residual-aligned)**:
  first-party resolve merge (session primary + console failover by default;
  `preferred_method=api_key` reverses). Identity switch on credit / SuperGrok
  Heavy usage-limit and plain 429 (FORK claim, not a land class, not live
  proof). SuperGrok Heavy ranking optional label is **not** implemented.
  SuperGrok Heavy is a real distinct weekly pool. This file does not
  diagnose product usage of that pool. Exhausted-fingerprint memo lives in process
  cache plus `$GROK_HOME/exhausted_credits/` (1h TTL; console-key success
  clears; session success does not). Rate-limit switch uses temporary shared
  `grok-rate-limit` cooldown, not the credit memo. `[auth] auto_use_included_limits`
  defaults true on a new/empty Grok home. Catalog residual: `resolve_credentials`,
  `fingerprint`, `hop_reason`, `live_rebind`, `credit_exhausted`, `dual_auth_hop_reason`.
  Plans: [`.agents/plans/plan-secure-key-failover.md`](.agents/plans/plan-secure-key-failover.md),
  [`.agents/plans/plan-rate-limit-failover.md`](.agents/plans/plan-rate-limit-failover.md),
  [`.agents/plans/plan-auth-preferred-roles-failover.md`](.agents/plans/plan-auth-preferred-roles-failover.md).
- [x] **Three distinct billing meters**: (1) **included SuperGrok period limits**
  (subscription-included quota for the current SuperGrok billing period; how
  much of that included quota is already used); (2) **SuperGrok dollar credits**
  (prepaid top-ups on the SuperGrok account); (3) **console team prepaid /
  console API credits**. SuperGrok is paid. Never call SuperGrok free. Desired
  spend order: included SuperGrok period limits first, then SuperGrok dollar
  credits, then console team prepaid / console API credits. Compact chrome
  paints `SuperGrok period · N%` for the included-period meter;
  SuperGrok dollar credits paint `SuperGrok dollar credits · $N` (live chrome
  must not nickname that meter); console still `console · $N`. `/limits --json`
  `activeDriver` wire values (`supergrok_free_period` | `supergrok_extras` |
  `console_key`) stay wire labels after that plain thought. Land paint: class
  4 compact-meter tests plus
  `compact_status_supergrok_on_dollar_credits_shows_dollars_not_free_period_pct` and
  `format_supergrok_session_with_weekly_and_dollar_credits`.
  Dual `/limits` honesty (neighbor, not hop): grok-oss limits JSON and
  compact chrome are a client printout, not xAI billing truth; identical
  `nextReset` or included % across SuperGrok (personal) and SuperGrok
  (business) is not a shared pool or shared reset clock; operator Usage
  and console.x.ai Billing win over the CLI; `console.isLive` false is
  sampler identity, not unused credits; do not invent remaining or call
  any pool used up.
  Fail-open: a client printout of included 100%, remaining 0, or SuperGrok
  dollar credits $0 must not mark SuperGrok used up or hop to console so
  this session cannot self-fix. Real SuperGrok HTTP 402 after that request
  failed can still leave SuperGrok. Named commands, same words on TUI
  `/limits` and CLI `grok-oss limits`: stay-supergrok, use-console, meter
  included | dollar-credits | console | combined, refresh (ForceRefresh).
  Sidecar `$GROK_HOME/limits_pins.json`, sibling of exhausted_credits/.
  No new `[auth]` keys. Stock preferred_method = "api_key" still pins
  console. Hop-back does not require console credits. Sampler consume of
  use_console / stay_supergrok is leftover. Tests:
  `user_guide_limits_names_fail_open_and_named_commands`,
  `stay_supergrok_clears_false_exhaust_without_console_credits`,
  `limits_slash_and_cli_share_stay_supergrok_words`.
  `limits_json_lists_two_supergrok_principals_when_both_slots_exist`,
  `limits_json_honest_single_supergrok_session_cannot_see_team_plan`.
  Explicit TUI `/limits` open and CLI `grok-oss limits` collect are
  ForceRefresh. Background FetchBilling is HonorTtl. ForceRefresh without
  a management key does not clear Management caches. First paint can still
  be a fresh-by-TTL HonorTtl snapshot. Do not invent live used percent
  from that file. Tests:
  `management_meter_cache_policy_collect_force_background_honor_ttl`,
  `should_clear_management_meter_caches_force_with_key_only`
  (`xai-grok-pager` `limits_cmd.rs`);
  `limits_snapshot_mode_for_get_billing_explicit_is_force_refresh`
  (`xai-grok-shell` `extensions/billing.rs`).
- [x] **C4 server included-period debit is not a land class**: the client
  must not invent included SuperGrok period used percent. Optional hard block
  is `[auth] allow_spend_when_free_period_debit_unproven = false` (or env
  `GROK_ALLOW_SPEND_WHEN_FREE_PERIOD_DEBIT_UNPROVEN=0`). Default allows sampler
  turns under included SuperGrok period limits with loud honesty when the
  server debit is unproven. Operator ticket:
  [`.agents/reports/c4-xai-ticket-paste-ready-2026-08-07.md`](.agents/reports/c4-xai-ticket-paste-ready-2026-08-07.md).
- [x] **Keyring login time-box + fail-loud**: OS keyring get/set/delete wall
  clock budget (`KEYRING_OP_TIMEOUT`); interactive `grok login --api-key` /
  OpenRouter login require a secure backend. Only if all secure backends fail:
  clear error, no silent `provider_credentials.json` secret dump. FORK claims;
  not a land class. Diagnose with in-tree tests, not host D-Bus probes.
- [x] **Economic mode (cap shipped; slash leftover)**: nested L2 and L3
  sampling stays at the Grok 4.5 long-context price cliff (~200k) at
  spawn, model switch, and header. The main (L1) session uses the catalog
  500k window. AUTO compact on L1 uses that catalog window, not the old
  200k L1 knee. L2 may compact on the nested 200k window. A specialist
  must not compact itself. An L3 is disposable. If it stalls or spirals, kill it. When
  an L3 is near 200k, it summarizes, reports to L2, and stops. The specialist must not
  compact itself and continue.
  `[ui] economic_mode` still seeds implement-effort / Token Economy.
  The Settings setter applies to new sessions. `/economic-mode` is a
  pager command that queues that text only. The shell has no
  BuiltinAction arm. Do **not** list `/economic-mode` as a live slash or
  a cargo-proven BuiltinAction. Separate from Token Economy
  implement-effort caps. **Do not claim** a Token Economy or economic-mode
  `/settings` table row as cargo-proven (2026-08-15 seams walk did not
  re-prove those GUI rows).
- [x] **Token Economy (four pillars; `/spend` is the land class)**:
  (1) implement-loop effort 1-5 policy; (2) included SuperGrok billing-period
  linear-burn pacing on `/limits` and `/usage` (never dollar-ize period %);
  (3) **`/spend` ingest** of `usage.jsonl` into `local_usage_event` plus
  `reconciliation_run` (not `DoubleEntryReport::default()`); (4) extra SQL
  ledger `$GROK_HOME/grok_oss.db` (Token Economy ledger, not the session
  store, not SuperGrok dollar credits). Config table `[token_economy]`.
  Land class 3 tests: `spend_path_ingests_usage_jsonl_and_records_reconciliation`
  (`xai-grok-shell` `token_economy/mod.rs`),
  `show_spend_ingests_usage_jsonl_and_is_not_empty_default`
  (`xai-grok-pager` `app/dispatch/tests/status.rs`). Schema v1 without ingest
  is a failed land.
- [x] **Baked default is Grok 4.6 at medium reasoning effort** A requested grok-4.7 turn does not become grok-4.6, and the Operator-visible sentence names the unavailability instead of claiming a switch. (fork
  contract change; enabled by default; `[models].default_reasoning_effort`
  is the operator override). Test:
  `baked_default_is_grok_46_medium_fork_contract`
  (`xai-grok-shell` `util/config/persist_tests.rs`).
- [x] **Auto-compact default 95% + live-apply**: stock Grok 4.5 catalog omits
  a per-model undercut; Settings commit live-applies to open sessions.
  FORK claims; not a land class. Detail:
  `docs/dev/research/rca-auto-compact-early-fire.md`
- [x] **CoT death spiral stop + compact not 75k** (GitHub #133): Surmount
  `StreamRepetitionGuard` in `xai-grok-sampler` `stream/mod.rs` aborts
  assistant and thought sentence loops as
  `SamplingError::RepetitiveGeneration` (Fatal, not retried). SpaceXAI
  `x-grok-doom-loop-check` / `[doom_loop_recovery]` resamples confident
  thinking on Responses (`DoomLoopDetected` is retried). Chat Completions
  never reports those triggers. Fixture const `DEST_ENCODER_SKIP_LOOP` is
  `#[cfg(test)]` and **used** by named tests (`-D warnings`). Compact
  `strip_repetitive_generation` recovers that wall in summarizer input,
  not as a second stream breaker. Compact summary cap
  `COMPACT_SUMMARY_MAX_TOKENS` is 8192. Compact reseed
  `COMPACT_RESEED_MAX_TOKENS` is 32768 (4 × 8192). After compact,
  `get_total_tokens` must stay in that reserve, not about 75k. This tree
  has no Oh My Pi checkout; do not invent internals. Client Fatal stop
  plus the compact size cap stays. `[doom_loop_recovery] enabled = false`
  turns off server thinking resample only. Named tests:
  `dest_encoder_skip_loop_is_repetitive`,
  `dest_encoder_skip_single_sentence_five_times_is_repetitive`,
  `short_repeated_phrase_does_not_stop_the_turn_runaway_loop_still_does`,
  `thought_line_loop_is_repetitive`,
  `chat_completions_stops_dest_encoder_skip_loop`,
  `chat_completions_stops_dest_encoder_skip_loop_in_thought`,
  `messages_stops_dest_encoder_skip_loop`,
  `responses_stops_dest_encoder_skip_loop`,
  `classify_repetitive_generation_is_fatal`,
  `compaction_reseed_drops_dest_encoder_skip_loop_below_75_2k`,
  `compaction_reseed_of_unique_75k_history_must_not_leave_wasteful_75k_context`,
  `compact_summary_budget_is_8192_tokens_and_reseed_reserve_is_32768`,
  `format_compact_summary_caps_unique_75k_body_to_compact_summary_budget`,
  `build_compacted_history_unique_75k_summary_stays_within_compact_summary_budget`.
- [x] **Pasted images are image tokens, not data-URL text**: the main
  (L1) session model request must not include image content parts.
  Files live under the session directory (`images/`). History, the prompt
  write-ahead log, and `pending_prompts` keep `[Image #N]` and file ids,
  not `data:image/...;base64` crates. Understanding a paste uses public
  SpaceXAI Responses `input_image` (jpeg/png data URL or https), `detail`
  high, no `file_id`. That path is not Files API, not Collections, and
  not Imagine. See
  [xAI image understanding](https://docs.x.ai/docs/guides/image-understanding)
  (accessed: 2026-09-07). A nested agent may send `input_image` on its
  own request from those session files. The L1 spawn prompt is text
  (paths and `[Image #N]`), never a data URL. The nested report is text.
  Compact/recap and `compaction_requests` still use `strip_images`
  (`[image]`). `image_edit` still uses `AttachedImages`. `view_image` is
  the tool path for search-found images only. Count via
  `estimate_item_tokens` (`IMAGE_TOKEN_ESTIMATE` 765) only for
  `ContentPart::Image`; an L1 text-only item after persist does not
  add 765. Tests: `estimate_item_tokens_ignores_data_url_byte_length`,
  `strip_images_does_not_serialize_the_data_url_crate`,
  `compact_history_does_not_copy_the_data_url_crate`,
  `persist_inline_data_url_writes_session_file_and_drops_crate`,
  `tool_extracted_image_does_not_leave_data_url_on_parent_conversation`,
  `parent_text_only_user_item_after_describe_does_not_add_image_token_charge`,
  `read_file_image_does_not_leave_data_url_on_parent_conversation`,
  `parent_grok_oss_paste_conversation_request_has_no_image_part`,
  `nested_grok_oss_paste_conversation_request_keeps_image_part`
  (`xai-grok-shell` `session/acp_session_tests/parent_paste_describes_not_inline.rs`),
  `drain_interjection_with_images_does_not_attach_image_parts_on_parent`,
  `drain_interjection_with_images_attaches_file_parts_on_nested`
  (`xai-grok-shell` `session/acp_session_tests/interjection_actor_tests.rs`),
  `spawn_prompt_string_names_path_and_omits_data_url`,
  `nested_user_turn_attaches_file_image_not_data_url`
  (`xai-grok-subagent-resolution` `nested_images.rs`),
  `nested_fork_first_user_turn_attaches_file_image_part`,
  `extra_parent_images_not_attached_unless_named_in_spawn_prompt`
  (`xai-grok-subagent-resolution` `context.rs`),
  `nested_first_user_turn_has_content_part_image_file_for_named_file_not_unnamed_extra`,
  `nested_fork_first_user_turn_has_content_part_image_file_for_named_file_not_unnamed_extra`
  (`xai-grok-shell` `agent/subagent/nested_spawn_prompt.rs`),
  `verbatim_fork_with_spawn_prompt_drops_parent_image_parts`.
- [x] **Footer context chip names sampling vs catalog when they differ**:
  AUTO compact gates on the sampling window. L1 sampling is the catalog
  500k window. AUTO compact on L1 uses that window, not 200k. Nested L2
  and L3 sampling stays 200k. L2 may compact. L3 never AUTO compact.
  When those windows differ, the chip must not paint unlabeled
  `207K / 500K` as if catalog 500k were the nested gate. Same honesty as
  the CompactionStarted banner. Test:
  `context_chip_names_sampling_window_when_catalog_differs`
  (`xai-grok-pager` `views/context_bar.rs`).
- [x] **Session sampling must not copy catalog 500k into a nested field**:
  AUTO compact and the footer chip gate on the sampling window. Session
  sampling comes from GetSessionInfo / AutoCompactStarted.
  `refresh_context_used` must not copy catalog into that field. Spawn
  seeds L1 at catalog 500k and nested sessions at 200k. Nested fallback
  is 200k when the session field is empty; L1 fallback is catalog 500k.
  Sampling is the same 200k cap for L2 and L3. Compact is not the same: an
  L2 may compact, including a specialist it spawned when that specialist is
  near the 200k window. The specialist must not compact itself and continue.
  Tests:
  `footer_chip_uses_session_sampling_window_when_economic_cache_is_off`
  (`views/context_bar.rs`),
  `refresh_context_used_does_not_copy_catalog_into_session_sampling`
  (`app/acp_handler/tests/session_events.rs`),
  `main_session_sampling_window_is_catalog_500k_even_when_economic_is_on`,
  `nested_session_sampling_window_stays_200k_when_catalog_is_500k`
  (`xai-grok-shell` `session/acp_session_impl/spawn.rs`).
- [x] **L1 ingest folds huge spawn prompts**: L1 ingest folds
  spawn prompts over 40k into a pointer (description + size + report path
  if any). Live L2 execute still uses the full spawn prompt. Spawn
  **tool-call arguments** on the L1 assistant item can still count
  until fold runs. Tests (filter `fold_spawn_prompt`):
  `huge_spawn_prompt_becomes_pointer_with_description_and_report`,
  `small_spawn_prompt_stays`, `read_file_args_are_not_folded`
  (`xai-grok-sampling-types` `fold_spawn_prompt_parent_ingest_tests`);
  `parent_estimated_tokens_omit_huge_spawn_prompt`
  (`xai-chat-state` `actor/tests.rs`).
- [x] **L1 ingest folds huge shell/nix ToolResults (2026-09-02)**: a
  2MB ANSI/nix-looking tool result must not add ~200k tokens to L1 500k
  or nested 200k sampling. Store a head/tail pointer (and a log path when
  the body names one). Goal Plan Writer / nested fork must not inherit
  the L1 session's full `just check-remote` dump as opening context. L3 and
  once-run Goal Plan Writer still must not compact-and-continue.
  Tests: `two_megabyte_nix_ansi_tool_result_does_not_add_200k_tokens`,
  `two_megabyte_task_completed_user_is_folded`
  (`xai-grok-sampling-types`);
  `two_megabyte_nix_tool_result_does_not_add_200k_estimated_tokens`
  (`xai-chat-state`);
  `forked_goal_plan_writer_does_not_inherit_two_megabyte_nix_dump`
  (`xai-grok-shell` `agent/subagent`);
  `goal_plan_writer_forked_parent_full_window_at_spawn_must_not_immediately_compact`
  (`xai-grok-shell` compaction). Catalog:
  [`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md)
  § Shell/nix tool-result ingest.
- [x] **L1 ingest caps huge last answers**: L1 ingest /
  completed-poll / blocking-spawn prompt format cap huge last answers
  (~40k) and point at an on-disk report if one exists. Stored nested
  output can still be the full string. There is no automatic on-disk
  last-answer report. Tests:
  `to_model_text_caps_huge_last_answer_for_parent_ingest`
  (`xai-tool-types` `task.rs`),
  `completed_subagent_task_output_is_capped_or_points_at_report`
  (`xai-grok-tools` `task_output/mod.rs`),
  `blocking_spawn_subagent_completed_to_prompt_format_is_capped`
  (`xai-grok-tools` `task/mod.rs`).
- [x] **Auto-run `/implement`**: after a successful turn, queue a follow-up
  implement block when present; **appends** after any already-queued prompts.
  Plan-approval review comments that contain `/implement` are that turn's
  work, not a later auto-run (named tests
  `extract_skips_plan_approval_review_comments_containing_implement`,
  `successful_implement_turn_does_not_auto_run_plan_approval_comments_implement`).
  Compact is not a successful operator turn. Successful `/compact` and
  AUTO compact must not re-enqueue the occupancy operator prompt, or any
  operator prompt (named tests
  `compact_complete_does_not_reenqueue_occupancy_or_any_operator_prompt`,
  `auto_compact_completed_does_not_reenqueue_occupancy_or_any_operator_prompt`).
  That is not the compact-fail pause unstick path. A prompt that already
  issued, or already has a Human turn in this session, must not come
  back as a queued stale Prompt after rebuild, occupancy drop, Compact,
  or session reload. Compact-fail unstick after occupancy drop
  requeues `/compact` only (`try_unstick_idle_over_window_compact_fail`).
  Compact-empty scrollback still drops `shared_queue` rows already in
  `chat_history.jsonl` (`AgentView::sync_queue_pane`). Session load
  cancel-resume returns after `operator_text_already_recorded`
  (`apply_canceled_turn_resume_on_load`). WAL Interject and Queue
  kinds already in chat history must not restore
  (`restore_prompt_wal_does_not_enqueue_committed_interject_or_queue`).
  Named occupancy tests:
  `sync_queue_pane_drops_shared_queue_rows_already_in_chat_history_when_scrollback_is_empty`,
  `compact_fail_unstick_after_occupancy_drop_requeues_compact_only_not_last_human_turn`,
  `session_load_cancel_resume_does_not_enqueue_human_turn_already_in_chat_history`.
  Catalog:
  [`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md)
  § Compact must not re-enqueue occupancy and § Prompt write-ahead log.
  FORK claims; not a land class.
- [x] **Shared rate limits**: crate `grok-rate-limit` (Surmount name, not
  `xai-`); cooldowns under `~/.grok/rate_limits/`; optional
  `GROK_DISABLE_SHARED_RATE_LIMIT=1`. Path-restored (`FORK_PATHS`).
  Before a sample, the sampler reads that file lock store and waits if a peer's
  HTTP 429 cooldown is live. This is one machine, many processes (C1), not a
  daemon. Test:
  `peer_process_does_not_sample_during_shared_rate_limit_cooldown`
  (`xai-grok-sampler` `--test peer_process_rate_limit`). Do not fold this
  into the exhausted-credit hop. Matching `nextReset` is not a shared pool.
- [x] **Rate-limit hop: pool, then console, then return to session**:
  Distinct from included SuperGrok period limits hop and from crate
  `grok-rate-limit` peer cooldown. SuperGrok is paid. `xai-grok-shell`
  `limits_pins.rs` `failover_api_keys` is pool then console; skip listed
  emails. Sampler `prefer_live_primary.rs` / `actor/request_task.rs`
  rotate-to-end returns to the session credential. Tests:
  `rate_limit_hop_then_console_400_returns_to_session`,
  `rate_limit_hop_then_both_rejected_fails_with_clear_message`.
- [x] **Updates**: no xAI auto-update channel by default (wrong product).
  `grok-oss update --check` compares to Surmount `main` using **git object
  ids** (40-hex SHA-1 on today's repos, or a future git SHA-256 object id).
  That compare is not a SHA-1 security hash of a download or a Nix FOD.
  Escape hatch: `GROK_OSS_ENABLE_XAI_UPDATER=1`. FORK claims; not a land
  class.
- [x] **`/rebuild` is SHA-aware peer relaunch**: local `just install`, not an
  xAI download. Verify package version plus git SHA. Same semver plus a
  different SHA is newer. After install, the installed identity git SHA
  must match this workspace `git rev-parse --short=12 HEAD` (same width as
  pager-bin `build.rs`). A leftover cargo-bin such as `1.0.3 (157f1746)`
  is not an acceptable exec target when this workspace SHA differs. TUI
  `/rebuild` compiles from the session workspace, not a random process
  cwd. Failed install or SHA mismatch must not replace the binary or
  `SIGUSR1` peers. Crate: `xai-grok-update` `rebuild.rs`;
  `xai-grok-shell` `leader/mod.rs`; TUI dispatch
  `xai-grok-pager` `app/dispatch/router.rs`. Tests:
  `failed_install_must_not_replace_or_signal_peers`,
  `build_fail_does_not_signal_leaders`,
  `parse_version_output_extracts_identity`,
  `peer_relaunch_accepts_same_semver_different_sha`,
  `peer_relaunch_declines_equal_identity_on_same_path`,
  `peer_relaunch_accepts_deleted_inode_even_when_identity_equal`,
  `operator_ran_rebuild_and_the_grok_oss_process_did_not_restart`,
  `leader_is_older_than_same_semver_git_sha_identity`,
  `rebuild_must_exec_workspace_binary_not_stale_cargo_bin`,
  `installed_identity_must_match_workspace_git_sha`,
  `tui_rebuild_starts_from_session_workspace_not_process_cwd`.
  Fail-does-not-signal alone is not this seam. TUI `/rebuild` is the
  operator path with persist plus self re-exec. CLI `grok-oss rebuild` is
  clap-wired (`Command::Rebuild`) to the same compile-and-signal core
  without self re-exec. Named test: `rebuild_subcommand_parses`.
- [x] **Running grok-oss sessions**: live TUI windows on this `$GROK_HOME`
  from `active_sessions.json`. Slash `/running` (alias `/windows`) and CLI
  `grok-oss running` / `grok-oss running --json`. Not Agent Dashboard, not
  `/sessions`, not `/tasks`, not `/resume`. Distinct from `/start` (that
  slash starts paused or interrupted work in this process). Identity is
  `(pid, session_id)` so two windows on the same conversation both appear.
  Missing heartbeat is activity `unknown`. Title is the on-disk session
  summary. Never stores prompts, tool arguments, tokens, JWTs, file
  contents, or message text. Default headless stays unlisted unless
  `GROK_TRACK_HEADLESS` is already set. Leader daemons stay on
  `grok-oss leader list`. `/rebuild` SIGUSR1 still dedupes by PID. Crates:
  `xai-grok-active-sessions`, `xai-grok-pager`, `xai-grok-pager-bin`,
  `xai-grok-update`. Tests: `list_live_includes_two_windows_on_the_same_session_id`,
  `list_live_drops_dead_pid`, `heartbeat_omits_prompt_text`,
  `running_slash_lists_sibling_fixture_row`,
  `running_cli_json_omits_prompt_text`,
  `rebuild_signals_each_pid_after_composite_key`,
  `peer_pids_to_signal_excludes_self_dead_and_non_grok`. User-guide
  `04-slash-commands`, `17-sessions`, `23-dashboard` (cite only).
- [x] **L0 is `surmount-coordinator-gui` (Surmount GPUI, not this pager):**
  crate `surmount-coordinator-gui`. Parses `/running`-shaped JSON. Drops
  prompt text, tool arguments, tokens, and JWTs. Each row has a local or
  remote host field. `write_enqueue` writes
  `$GROK_HOME/l0-enqueue/<session_id>/enqueue.json` with the prompt.
  grok-oss reads that file for this window's session id, queues one human
  prompt on `pending_prompts` (composer send path), and consumes the file.
  Other session ids are ignored. A missing file is a no-op. The prompt is
  not stored in `active_sessions.json`. L0 does not merge into `/dashboard`.
  `CoordinatorApp` holds the session list, the selected index, load from
  local JSON plus an optional remote-tagged host, and
  `enqueue_selected`. Call L0 **`grok-oss gui`** (not `grok-oss running`).
  Binary `surmount-coordinator-gui` still reads stdin or a
  file of `/running --json` and prints safe JSON (no prompt). It is not a
  grok-oss TUI and not `/dashboard`. Test: `cli_gui_is_l0_not_running`. Laptop-side action **set remote host
  console API key** (`set-remote-host-console-api-key`): the operator
  creates a machine xAI console API key at console.x.ai for host
  surmount-1. That key spends console API credits / console team prepaid.
  It is not included SuperGrok period limits. It is not SuperGrok dollar
  credits. Paste on stdin (never argv). The action writes owner-only
  staging files under the laptop grok home
  (`$GROK_HOME/l0-remote-console-key/<host>/`, otherwise `~/.grok/...`).
  Copy those files, or print/run `scp` as the existing deploy user. It
  never prints the key. It does not open git on the guest. It does not
  generate a GitHub SSH key. It does not copy laptop SuperGrok OAuth onto
  the guest. Guest grok home is `$GROK_HOME` when set, otherwise `~/.grok`
  for user grok (typically `/home/grok/.grok`). Attach stays SSH + tmux as
  user grok. There is no boot TUI. L0 is a laptop coordinator, not a
  website on the mail host :443, not pager `/dashboard`, not `/running`.
  This crate does not depend on gpui,
  does not path-pin Zed, and does not fetch crates.io. L0 is a Surmount
  GPUI window, not a grok-oss TUI dashboard. `/dashboard` stays this
  pager. `/running` stays this machine's grok-oss sessions. They must not
  merge. Task tracking chrome for L0 reads `$GROK_HOME/grok_oss.db`
  `prompt_tasks`. Session todos stay in this TUI (`Ctrl+T`). Do not
  replace that board. Tests: `write_enqueue_creates_per_session_file`,
  `omits_prompt_text`, `keeps_pid_session_cwd`,
  `enqueue_drop_path_is_per_session_id`, `CoordinatorApp_selects_row`,
  `CoordinatorApp_omits_prompt_in_displayed_fields`,
  `CoordinatorApp_enqueue_writes_drop_file`,
  `drain_l0_enqueue_for_this_session_id_queues_one_human_line`,
  `drain_l0_enqueue_ignores_other_session_id`,
  `drain_l0_enqueue_missing_file_is_noop`,
  `set_remote_host_console_api_key_never_prints_the_key`,
  `set_remote_host_console_api_key_documented_workflow_does_not_require_guest_git_remote`,
  `set_remote_host_console_api_key_does_not_generate_github_ssh`,
  `set_remote_host_console_api_key_is_not_pager_dashboard`,
  `scp_copy_argv_does_not_include_the_key`,
  `CoordinatorApp_set_remote_host_console_api_key_never_prints_the_key`,
  `set_remote_host_console_api_key_cli_never_prints_the_key`,
  `set_remote_host_console_api_key_cli_refuses_key_on_argv`,
  `set_remote_host_console_api_key_cli_ssh_plan_omits_the_key`,
  `user_guide_machine_console_api_key_for_surmount_1`. User-guide
  `02-authentication`, `04-slash-commands`, `23-dashboard`. Highest-value leftover is the GPUI
  window in the Surmount superproject depending on this crate. The delayed
  crate index still has no gpui, and a Zed path pin would break Nix. The
  operator must create the console API key themselves.
- [x] **`/start` starts paused or interrupted work**: pager builtin, not
  an alias of `/resume` (picker). Unpause if globally paused; else if a
  valid `canceled_turn_resume.json` exists, toast **Continuing interrupted
  turn...**, enqueue once, clear the marker, and drain. Soft-stop hold is
  released. An idle clean session does not invent a turn. Operator-typed
  `/start` applies even when `[ui] resume_canceled_turn_on_restart` is
  off. Files: `slash/commands/start.rs`, `app/dispatch/start.rs`. Tests:
  `start_while_globally_paused_continues_interrupted_turn_once`,
  `start_on_idle_clean_session_does_not_invent_a_turn`,
  `start_with_cancel_resume_marker_continues_interrupted_turn`.
- [x] **`/unstick` resends the last L1 prompt**: pager builtin, not `/resume`
  (picker) and not continue interrupted turn (`canceled_turn_resume.json`).
  When graceful resume did not unstick chrome, resend the last L1 prompt
  as if the network dropped it. Do not paint a second Human line. Do not
  append a second `<user_query>`. Do not cancel nested agents, rewind, drop
  the transcript, reset sampler usage meters, or compact the turn away.
  Prefer `prompt_wal.jsonl` L1 text when that file exists; else last Human
  send on the L1 session, not a nested overlay. Image tokens stay
  `[Image #N]`. WAL image file ids resend as resource links (`file://`
  under session `images/`), never data URLs. A hung `running_task` is
  orphaned the way a reconnecting client drops an in-flight RPC, then the
  last L1 prompt is resent. That is not `/resume` and not send-now cancel.
  Nested work and usage meters stay. No last prompt fails loud with a
  short toast. The leader drops a hung `session/prompt` RPC with the same
  routing as a disconnected client (`leader.response.orphaned`) while the
  pager stays connected. That is not a new `ClientId`, not session evict,
  and not `RelaunchForUpdate`. Files: `slash/commands/unstick.rs`,
  `app/dispatch/unstick.rs`, shell `session/prompt` honors
  `_meta.unstickRetry` and `orphan_stuck_running_task_for_unstick`,
  leader `take_in_flight_session_prompts_for_unstick`. Tests:
  `unstick_resends_last_l1_prompt_without_duplicate_human_line`,
  `unstick_does_not_cancel_nested_subagents_or_rewind_tokens`,
  `unstick_does_not_collide_with_resume_slash`,
  `unstick_with_no_last_prompt_fails_loud`,
  `unstick_retry_does_not_append_second_user_query_when_last_turn_matches`,
  `unstick_retry_orphans_stuck_running_task_then_samples_again`,
  `unstick_leader_drops_hung_session_prompt_like_disconnected_client`,
  `unstick_resends_wal_images_as_resource_blocks_not_data_urls`,
  `wal_image_resource_blocks_use_file_uri_not_data_url`,
  `wal_image_resource_blocks_drop_data_url_file_ids`.
  User-guide `04-slash-commands`.
- [x] **`/finish` session post-mortem**: pager builtin injects the host skill
  `~/.agents/skills/finish/SKILL.md`. Work continues. Leftover and next
  features stay first-class. Not finished forever. Not `/dream`, not `/recap`,
  not `/reports`. Artifact under `~/.agents/reports/finish-YYYY-MM-DD.md`.
  Tests: `finish_empty_args_injects_postmortem_skill`,
  `finish_registered_in_builtins`,
  `finish_skill_copy_does_not_say_work_is_closed_forever`.
- [x] **`/what` restatement (CATE, 2026-08-27):** default Grok OSS skill at
  `crates/codegen/xai-grok-bundle/skills/what/SKILL.md`, installed into
  `~/.grok/bundled/skills/what/`. Live cache is not the source. Do not
  recreate repo `.agents/skills/what/`. Not an apology. Reply shape is
  four complete thoughts: Job, State, Operator, Next. Prefer Operator
  and Agent as speaker labels. Address the person as Operator, not
  Human. Do not say You or Human for the operator. Do not say Me or
  Grok as the speaker label for the machine. This diverges from
  upstream xAI You/Human / Me/Grok copy because the Operator said so.
  Painted chrome and user-guide call the composer the Operator box
  and DOGE caret/rails Operator green (`accent_user`). Identifiers
  such as `accent_user` and `UserPrompt` may stay.
  Follow
  `0005_CATE.md`. When the operator asks to revise a skill in grok-oss,
  edit `crates/codegen/xai-grok-bundle/skills/` and keep named tests so
  skill maintenance cannot drop it. Never mix Grok Build version with
  grok-oss product version. Isolated Preview and plan chrome are
  grok-oss unless this process was launched as `grok` from downloads.
  Tests:
  `what_empty_args_injects_what_skill`,
  `what_instruction_prefers_operator_and_agent_speaker_labels`,
  `what_skill_does_not_mix_grok_build_version_with_grok_oss`,
  `user_guide_what_does_not_mix_grok_build_version_with_grok_oss`,
  `user_guide_operator_agent_speaker_labels_not_human_user_grok`,
  `waiting_chrome_does_not_paint_human_user_or_grok_as_speaker`,
  `user_prompt_prefix_is_not_the_word_human`,
  `agents_without_operator_agent_speaker_pin_fails_loud`,
  `what_registered_in_builtin_commands`, `what_registered_in_builtins`,
  `default_product_skills_include_polish_and_subagent` (names include
  `what`).
- [x] **`pull_remote_tree` (2026-09-01):** grok-build tool copies `HOST:SRC`
  (or a local source directory) onto a local dest only. Rust `std::fs`
  walk. OpenSSH may fetch. Not a rsync tool id. Excludes `.git`,
  `target`, `.lake`, `result`. Refuses SSH-shaped dest and git commit
  or git push argv. Default skill
  `crates/codegen/xai-grok-bundle/skills/pull-remote-tree/`. Tests:
  `copy_tree_excludes_git_target_lake_result`,
  `pull_remote_tree_refuses_ssh_shaped_dest`,
  `tool_id_is_pull_remote_tree_not_rsync`.
- [x] **Queue `/compaction` / `/plan` / `/reports` / `/finish`**: named hold
  on the existing composer prompt queue (`/queue <slash>` or first-arg
  `queue`/`later`). Not a second queue. Immediate invoke stays. `/compaction`
  aliases `/compact`. `/reports` injects `~/.agents/skills/reports/SKILL.md`
  (checkpoint; work continues; not `/finish`). Cancelled compact still must
  not re-arm. Tests: `queue_compaction_does_not_invoke_immediately`,
  `queue_plan_does_not_invoke_immediately`,
  `reports_empty_args_injects_reports_skill`,
  `reports_registered_in_builtin_commands`,
  `slash_compaction_alias_invokes_compact`.
- [x] **`/metadata` live session ids**: transcript block with grok-oss ULID,
  Grok Build UUID, cwd, model, started, pid. Omit unknown fields. `[ui]
  ulid_session_ids` (default on) picks which id is listed first. Not
  `/session-info`. Map is `session_id_map` in `grok_oss.db` schema v5. Wire
  ACP session id stays UUID. New session, fork, and `session/load` (attach)
  all fail-open map. Tests: `format_lists_ulid_before_uuid_when_primary`,
  `metadata_command_emits_show_session_metadata`,
  `show_session_metadata_maps_uuid_and_shows_ulid_when_db_overridden`,
  `ensure_session_ids_same_uuid_returns_same_ulid`,
  `attach_and_new_session_both_call_ensure_session_ids_fail_open`,
  `existing_uuid_session_gets_mapped_ulid_on_load_path_helper`.
- [x] **Official serving-path fingerprints (Surmount, 2026-09-09):** Consumer
  Grok shows Grok 4.6 with no public checkpoint ID. grok-oss logs and
  `/metadata` show Chat Completions `system_fingerprint` and last
  `GET /v1/language-models` `{id, fingerprint, version, created}` for the
  current sampling model, with when those were observed. Fingerprint is
  backend configuration, not a SHA of the weights. A flip means the serving
  path changed; behavior still decides if weights moved. Additive
  `$GROK_HOME/grok_oss.db` schema v7 tables
  `completion_system_fingerprint`, `language_model_serving`,
  `serving_fingerprint_flip`. Does not drop `/spend` schema v1. Not on the
  status bar. Do not invent dated slugs such as `grok-4.6-20260812` unless
  that list endpoint names them. **Upstream** owns the Chat Completions
  `system_fingerprint` JSON field. **Surmount** owns persist, flip history,
  language-models snapshot, `/metadata` serving lines, and user-guide copy.
  Tests: `format_includes_stored_serving_fingerprint_fields`,
  `show_session_metadata_includes_fingerprint_fields_from_stored_samples`,
  `parse_language_models_json_reads_id_fingerprint_version_created`,
  `parse_language_models_json_does_not_invent_dated_slugs`,
  `record_completion_fingerprint_persists_a_flip`,
  `persist_language_models_list_upserts_and_records_flip`,
  `migrate_v6_file_to_v7_adds_serving_tables_without_dropping_spend`,
  `chat_completion_response_deserializes_system_fingerprint`,
  `chat_completion_chunk_deserializes_system_fingerprint`,
  `chat_completions_stream_copies_system_fingerprint_onto_assistant`,
  `user_guide_metadata_documents_serving_fingerprints`.
- [x] **`from_config` no-prefetch usable catalog**:
  `ModelsManager::from_config` with no prefetch argument is a zero-network
  boot and must produce a usable bundled catalog. Test:
  `from_config_without_prefetch_produces_usable_catalog`
  (`xai-grok-shell` `agent/models/tests.rs`). **Empty `models_cache.json` is a
  miss in code (`load_fresh` returns `None` when `models` is empty). That
  empty-file branch has no named test. Do not claim it is cargo-proven.**
- [x] **Seeded custom model on `session/load` stays Chat Completions**:
  `session/load` keeps a seeded custom model id on Chat Completions instead
  of remapping it to the default grok-4.5 Responses catalog entry. grok-4.5
  itself still uses Responses. SuperGrok is paid. This is not last-session
  on start. Crate: `xai-grok-shell`. Tests:
  `keep_unverified_persisted_model_keeps_seeded_custom_slug`
  (`agent/models/tests.rs`),
  `seeded_test_model_keeps_chat_completions_backend`
  (`agent/mvp_agent/tests.rs`). Integration:
  `poisoned_image_session_recovers_within_the_failing_turn`
  (`--test test_image_strip_recovery`; in-turn strip after 400
  `invalid_image`).
- [x] **Nucleo reuse-per-root**: many workspace fuzzy searches without
  `close` keep one live matcher per root. Poll-only `get_results` must not
  refresh the stale timer. Crate: `xai-grok-workspace` `file_system/mod.rs`.
  Tests: `repeated_open_without_close_keeps_one_search_per_root`,
  `distinct_roots_each_keep_one_search`,
  `get_results_does_not_keep_a_stale_search_alive`. Per-matcher pool size
  `NUM_NUCLEO_THREADS = 2` is shipped in code (`xai-fuzzy-file-search`); no
  `fn` asserts `Some(2)`.
- [x] **L2 spawn prompt (GitHub #141, 2026-09-20; supersedes 2026-08-20)**:
  process law lives in [`AGENTS.md`](AGENTS.md) (D1; path-restored). An L2
  coordinator for implement work must spawn L3 for greps, reads, and product
  edits. L2 does not fill 200k implementing. Compact on that L2 is a product
  miss when the cause is L2-solo implement tools. Product spawn-tool copy
  (`CHILD_TASK_DESCRIPTION`) must contain those Operator strings. It must
  not teach "Easy work can stay on L2", "Including implement loops", or
  "Spawn L3 only if the problem is actually hard" for greps, reads, or
  product edits. Default max depth must still let depth-1 spawn L3. Tests:
  `child_task_description_is_concise` (`xai-grok-agent` `builder.rs`
  `CHILD_TASK_DESCRIPTION`),
  `default_max_allows_l2_to_spawn_l3` (`xai-grok-tools` `task/mod.rs`).
  User-guide `16-subagents.md` names Hierarchical fast path (L1-only:
  one already-named host command, one already-named path read, one
  asked-for report quote, and one already-named one-line edit). Do not
  put Hierarchical fast path into `CHILD_TASK_DESCRIPTION`.
  A restack can keep AGENTS via `FORK_PATHS` and still drop
  `CHILD_TASK_DESCRIPTION`. Product cargo is the seam.

Upstream may allow a peer coordinator spawn. Surmount rejects that so an L2 cannot bypass L1. Only L1 spawns L2s. An L2 spawn is an L3. An L3 cannot spawn.

- [x] **Hierarchical subagents L0 L1 L2 L3 (GitHub #224)**: L0 is the
  laptop coordinator. The crate name is `surmount-coordinator-gui`. L0
  queues prompts and is not a nested agent. L1 is the main session that
  talks to the Operator. L2 is a coordinator (the Operator can prompt an
  L2 they are watching). L3 implements and reviews. An L3 does not spawn.
  There is no L4. Default:
  L1 spawns an L2; that L2 spawns and manages L3s. Do not keep implement
  work on L1. All tokens in an L3 contribute to the token costs of the
  L2. Deep home: § *Hierarchical subagents (specification 0016)*. KEEP GitHub #222
  tests `l2_after_compact_still_resumes_its_l3s`,
  `l2_resume_from_of_running_l3_still_fails_active`,
  `l2_follow_up_of_l3_does_not_spawn_l4`. `MAX_SUBAGENT_DEPTH` stays 2
  (`default_max_allows_l2_to_spawn_l3`,
  `l3_spawn_subagent_with_prompt_and_omitted_description_still_cannot_spawn`,
  `l3_cannot_spawn_l4_or_another_l3`). L3 cost rolls into the L2 row:
  `subagents_list_l2_row_is_present_plus_past_atomic_total_including_specialists`.

- [x] **`/goal` L1 coordinates; L2 MUST spawn L3 (Surmount / grok-oss
  fork of the injected prompt):** Upstream `goal_instruction` tells
  L1 to "Deliver everything the user asked for yourself," which
  fills L1. Surmount keeps the objective and the `update_goal` contract,
  and tells L1 to coordinate (spawn L2; that L2 MUST spawn L3 for
  tools; L3 does the tools; no L4). There is no bundled goal skill;
  `goal_instruction` plus the live `goal_rules.md` /
  `goal_rules_legacy.md` templates are the product prompt. Distinct
  from spawn-tool copy `CHILD_TASK_DESCRIPTION`, which now matches that
  implement-coordinator law (must spawn L3 for greps, reads, and product
  edits), not the old easy-L2 license. Crate: `xai-grok-tools-api`
  `slash_commands.rs`. Tests:
  `goal_instruction_parent_coordinates_and_l2_must_spawn_l3_for_tools`,
  `goal_instruction_carries_objective_and_contract_tokens`. Live
  harness: `xai-grok-shell`
  `goal_rules_templates_parent_coordinates_and_l2_must_spawn_l3_for_tools`,
  `goal_task_discipline_parent_spawns_l2_not_product_tools`.
- [x] **L1 fire-and-return spawn (Surmount / grok-oss fork)**: a nested
  L2 that is a long builder (compile, lake, mill) must not occupy
  L1 as a blocking 10-minute `get_command_or_subagent_output` wait
  loop. L1 starts it, keeps working, completion is a notification.
  L1 can spawn a second L2 while the first is still running without
  waiting for the first to exit. Snapshot (`omit` / `0`) is allowed.
  Positive `timeout_ms` remains only when L1 must join.
  Operator 2026-12-23: a one-hour join on already-running HB-11 L2s
  left this session looking idle while the L3s were writing. That
  wait is forbidden. Report nested progress and keep going.
  Upstream L1 turns often sit on a 10-minute wait. Named test:
  `parent_spawn_subagent_second_l2_while_first_still_running_without_wait`
  in `xai-tool-types` (`task.rs`) and `xai-grok-tools`
  (`task/backend_tests.rs`).
- [x] **L1 follow-up onto a running nested L2 (Surmount / grok-oss
  fork, GitHub #143)**: L1 can enqueue a follow-up onto a still-running
  nested L2 as additive work. It does not kill that L2, does not respawn
  it, and does not wait for it to exit. `resume_from` still continues a
  **completed** nested L2 only; it is not the live steer. Operator overlay
  typing stays (`x.ai/interject` on an open L2; L3 overlay stays
  unbothered). Soft interject of the L1 turn stays the L1 turn unless
  this follow-up path is used. The follow-up must not inject into a live
  L3 unless the Operator explicitly targeted that specialist. Default on.
  `[subagents] parent_follow_up = false` is the SpaceXAI / upstream
  option: spawn, wait, and `resume_from` after exit only (overlay compose
  unchanged). Do not invent a second permission system. No new `[auth]`
  key. Keywords: running L2 follow-up versus `resume_from` completed, L3
  unbothered, additive not kill. Operator: "You can't talk to your own
  L2s? And you're fine with that? Why?" Grok OSS vs SpaceXAI: upstream
  L1 has no this live-L2 follow-up enqueue. Schema:
  `TaskToolInput.follow_up` is optional and distinct from `resume_from`
  (`xai-tool-types` `task.rs`). Coordinator: `SubagentBackend::follow_up`,
  `SubagentEvent::FollowUp`, `handle_follow_up` (`xai-grok-tools`
  `task/parent_follow_up_tests.rs`). Tests:
  `parent_cannot_talk_to_own_l2s_follow_up_enqueues_interject_on_running_l2_without_kill_or_respawn`,
  `parent_follow_up_does_not_inject_into_live_l3_unless_operator_targeted_that_specialist`,
  `resume_from_of_running_l2_still_fails_active`,
  `parent_follow_up_off_is_upstream_spawn_wait_resume_from_completed_only`,
  `parent_follow_up_onto_running_l2_with_live_l3_hits_l2_not_l3`.
  `TaskTool::run` (`xai-grok-tools` `task/mod.rs`):
  `parent_cannot_talk_to_own_l2s_task_tool_run_follow_up_returns_queued_and_does_not_spawn`,
  `parent_cannot_talk_to_own_l2s_task_tool_run_follow_up_and_resume_from_are_mutually_exclusive`.
  Schema:
  `parent_cannot_talk_to_own_l2s_follow_up_field_is_optional_and_distinct_from_resume_from`.
  Shell Interject (`xai-grok-shell` `agent/subagent/tests/mod.rs`):
  `shell_child_follow_up_sends_session_command_interject_on_child_session`.
  Config (`xai-grok-shell` `config/tests.rs`):
  `subagents_config_parent_follow_up_false_parses_and_omitted_defaults_true`,
  `resolve_subagents_copies_parent_follow_up`.
  KEEP `parent_spawn_subagent_second_l2_while_first_still_running_without_wait`,
  `l2_overlay_send_prompt_interjects_l2_not_l1`,
  `l3_overlay_send_prompt_does_not_reach_l3_or_l1`,
  `nested_spawner_can_resume_from_completed_reparented_child`,
  `live_subagent_list_shows_only_l2_and_reports_live_l3_count`.
- [x] **Compact standing-law reminder (Surmount / grok-oss fork)**: after
  compact, standing Surmount law (FORK.md as the divergence home, named
  tests as contracts, red then green TDD, do not interrupt live L2s when
  L1 shows a plan pane, fire-and-return for long builder L2s) is the
  first section of the post-compaction `<system-reminder>`. It is not a
  buried AGENTS.md paragraph and not `/recap`. Upstream L1 turns
  often sit on a 10-minute `get_command_or_subagent_output` wait.
  Surmount starts the builder L2 and keeps working; completion is a
  notification. Crate: `xai-grok-shell`
  `session/helpers/compaction_context.rs`
  (`section_surmount_standing_law_after_compact`, wrapped by
  `xai-grok-compaction` `wrap_system_reminder`). Named test:
  `post_compact_reminder_includes_surmount_standing_law`.
- [x] **Soft interject only + Enter cue honesty**: mid-turn interject
  (plain Enter with text, and Ctrl+Enter when interjection is
  appropriate) injects into the current turn and **never cancels**.
  Ctrl+Enter inserts a newline when interjection is not appropriate
  (idle, empty composer, L3 overlay). Cancel is Esc/stop only. Composer
  footer Enter cue (send / queue / interject) is shipped in code with no
  named footer `fn`. Proven never-cancel: `interject_contract_*`.
  User-guide `03-keyboard-shortcuts`, `16-subagents`.
- [x] **Todo board survives auto-compact**:
  `auto_compact_completed_preserves_todo_board`
  (`app/acp_handler/tests/subagents.rs`).
- [x] **Status-row todo badge names tasks**: paints `tasks N/M`, not only
  `614/638`. Click and Ctrl+T still toggle. Nested L2 overlay keeps that
  nested session's badge and Ctrl+T. The pane stays closed until the
  operator toggles it. Tests: `todo_badge_names_tasks_not_only_fraction`,
  `status_header_todo_badge_names_tasks`,
  `nested_l2_overlay_todo_toggle_stays_findable`
  (`views/agent.rs`, `app/agent_view/render.rs`). User-guide
  `03-keyboard-shortcuts`, `16-subagents`, `17-sessions`.
- [x] **plan.json honesty + resume board**: compact writes the live
  Resources `TodoState` to `plan.json`. FORK claims; not a land class.
  User-guide `17-sessions`.
- [x] **Auto-seed user asks as todos**: real user turns seed protected
  `ask:<prompt_id>`. FORK claims; helpers in `xai-grok-tools` todo module.
- [x] **Default agent uses the todo board**: base `prompt.md` teaches
  `todo_write`. FORK claims; not a land class.
- [x] **Same-batch plan write + `exit_plan_mode`**: mixed multi-tool batches
  run non-exit tools to completion first
  (`same_batch_plan_write_before_exit_plan_mode_returns_new_body`). Dated
  2026-08-09 wave filter; not one of the seven product land classes.
- [x] **Continue interrupted turn on restart**: `canceled_turn_resume.json`;
  distinct from last-session on start. Mid-turn `/rebuild` does not cancel
  the L1 session and does not write this marker; the new TUI adopts the live
  turn like a disconnect (`runningPromptId`). Nested ids are still not
  cancelled. `/rebuild` is not a nested-work gate. Idle completed turns
  do not write a marker and do not re-fire the last prompt. Load drops a
  leftover marker after a successful primary-turn finish. Stale-queue
  skip of a Human turn already in chat history stays. Tests:
  `handle_rebuild_done_must_not_cancel_parent_so_session_load_adopts_like_disconnect`,
  `handle_rebuild_done_mid_turn_writes_cancel_resume_and_session_load_continues_the_turn`,
  `handle_rebuild_done_idle_completed_turn_does_not_write_cancel_resume_or_refire_last_prompt`,
  `session_load_drops_stale_cancel_resume_marker_when_primary_turn_finished_successfully`
  (`xai-grok-pager` `app/dispatch/rebuild.rs`). Still leftover (not
  shipped): auto-resume after an error-terminal turn with no marker;
  soft-stop button; mid-sample freeze without cancel. FORK claims plus
  these named tests; not a land class. User-guide `17-sessions`.
- [x] **`/rebuild` resume is fork-owned**: relaunch must preserve work the
  same way a network disconnect does. `/rebuild` gracefully restarts every
  running grok-oss process, including peers that did not receive the
  command. Every peer resumes every in-flight task the same way a network
  interruption resumes it. The relaunch continues that task. A session that
  has restored its context still continues the task that was in flight.
  Mid-turn `/rebuild` does not cancel
  the L1 session; the new TUI adopts the live turn (`runningPromptId`). Unsent
  composer draft (`unsent_prompt_draft`), queued prompts including
  mid-turn interject text (`pending_prompts.json`), plan Operator-box
  `feedback_draft`, and session `plan.md` survive. Nested subagent ids are
  not cancelled and `/rebuild` is not blocked until nested work finishes. Compile source is
  the git index (staged files), not unstaged working-tree WIP. After
  `--resume` / last-session restore, that preserved work appears once:
  not composer plus queue #1 with the same body, not Enter:interject
  unless a live sampler turn is running, not Waiting leftover. Tests:
  `handle_rebuild_done_persists_unsent_composer_draft_and_session_load_restores_it`,
  `handle_rebuild_done_persists_pending_prompts_including_interject_and_session_load_restores_them`,
  `resume_restore_must_not_put_the_same_operator_prompt_in_composer_and_queue`,
  `resume_restore_must_not_arm_enter_interject_when_no_live_sampler_turn`,
  `resume_restore_must_not_show_waiting_when_nested_and_sampler_are_gone`,
  `after_rebuild_or_resume_plus_plan_exit_follow_up_must_not_wait_for_the_model_with_no_sampler`,
  `resume_restore_must_not_rehydrate_unsent_draft_and_queue_with_the_same_string`,
  `handle_rebuild_done_persists_plan_feedback_draft_and_plan_md`,
  `handle_rebuild_done_persists_open_plan_pane_and_session_load_docks_it`,
  `handle_rebuild_done_keeps_nested_subagents_for_resume`,
  `rebuild_and_relaunch_starts_while_nested_subagents_are_running`,
  `operator_ran_rebuild_and_the_grok_oss_process_did_not_restart`,
  `post_rebuild_relaunch_chrome_includes_grok_oss_version_and_git_sha`,
  `tui_rebuild_starts_from_session_workspace_not_process_cwd`,
  `restore_pending_prompts_from_disk_drops_human_turns_when_memory_queue_is_nonempty`
  (`xai-grok-pager` `app/dispatch/rebuild.rs` and `agent_view/session.rs`);
  `export_git_index_omits_unstaged_dirty_file`,
  `stash_keep_index_hides_unstaged_wip_from_compile_worktree`,
  `operator_ran_rebuild_and_the_grok_oss_process_did_not_restart`,
  `rebuild_must_exec_workspace_binary_not_stale_cargo_bin`,
  `installed_identity_must_match_workspace_git_sha`
  (`xai-grok-update` `rebuild.rs`). Keep these stronger than an upstream
  resume that cancels nested orphans. This TUI exec-replaces onto the new
  binary even while nested work is live. Unix exec keeps the same PID and
  `ps` start time; compare `/proc/<pid>/exe` inode to the cargo-bin file.
  Post-relaunch chrome shows `grok-oss` version plus git SHA (`ps` fork
  time is not the signal). That SHA must be this workspace HEAD, not a
  leftover cargo-bin such as `157f1746`. Named tests:
  `post_rebuild_relaunch_chrome_includes_grok_oss_version_and_git_sha`,
  `rebuild_must_exec_workspace_binary_not_stale_cargo_bin`.
  Restore occupancy-drops Human-turn queue rows even when memory
  `pending_prompts` is already non-empty. Named test:
  `restore_pending_prompts_from_disk_drops_human_turns_when_memory_queue_is_nonempty`.
  Leader `RelaunchForUpdate` keeps nested ids on that leader the same way
  a TUI disconnect does (the leader is not exec-replaced while nested ids
  are live). After nested ids finish, that leader stays up while the L1
  turn is still busy, with no five-second cap. Named drain tests:
  `relaunch_drain_keeps_nested_ids_alive_after_grace_like_disconnect`,
  `relaunch_drain_keeps_parent_turn_until_idle_like_disconnect`.
  Peer processes claim SIGUSR1 and re-exec onto the new binary. They do
  not die on that signal and drop the turn. Named test:
  `rebuild_restarts_every_running_grok_oss_process_and_resumes_in_flight_tasks_like_a_network_interruption`.
  Not a land class. User-guide `04-slash-commands`.
- [x] **Prompt write-ahead log (`prompt_wal.jsonl`)**: session-local
  append-only file next to `unsent_prompt_draft`. Enter send, mid-turn
  interject, queue enqueue (including mid-turn `pending_prompts` enqueue,
  which appends `kind=queue` before any later `kind=send`), plan Operator-box
  notes that ride Approve, and
  `/rebuild` persist each append (and fsync) one JSONL object before the
  model is asked, before compact, and before re-exec. The WAL is not
  rewritten, not compacted as conversation, and not counted as model
  tokens. If chat history, prompt history, and the queue lack a WAL send,
  session load restores it as a pending Operator turn. RebuildFlush is not
  a pending Operator turn. After `--resume` / last-session restore, the
  operator prompt appears once: unsent draft restore and queue restore
  must not both rehydrate the same string, and a WAL Send must not
  enqueue a body already in the composer. Resume must not arm
  Enter:interject unless a live sampler turn is actually running, and
  Waiting must be a real sampler wait, not occupancy leftover. Enter after a
  paste chip must not wipe the composer without send or enqueue; footer
  `[pause]` button chrome (not engaged) must not swallow that Enter.
  Enter on `[Pasted: 15 lines]` sends or interjects; it does not only
  expand the chip. Expand is paste-again or double-click.
  Tests:
  `prompt_wal_appends_on_enter_before_model_wait`,
  `enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand`,
  `enter_after_paste_chip_must_wal_send_not_wipe_without_enqueue`,
  `enter_after_paste_chip_with_pause_button_chrome_still_sends`,
  `enter_while_drain_blocked_must_wal_queue_or_keep_composer`,
  `prompt_wal_appends_on_mid_turn_interject`,
  `prompt_wal_appends_on_queue_enqueue`,
  `prompt_wal_appends_on_approve_notes`,
  `session_load_restores_wal_send_missing_from_prompt_history`,
  `resume_restore_must_not_put_the_same_operator_prompt_in_composer_and_queue`,
  `resume_restore_must_not_arm_enter_interject_when_no_live_sampler_turn`,
  `resume_restore_must_not_show_waiting_when_nested_and_sampler_are_gone`,
  `resume_restore_must_not_rehydrate_unsent_draft_and_queue_with_the_same_string`
  (`xai-grok-pager`); rebuild persist tests also require a rebuild-flush
  WAL line. User-guide `04-slash-commands`, `17-sessions`. Catalog:
  [`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md)
  § Prompt write-ahead log. **Operator-verified known good (2026-09-02)**
  for `prompt_wal_appends_on_enter_before_model_wait` (`send`),
  `prompt_wal_appends_on_mid_turn_interject` (`interject`),
  `prompt_wal_appends_on_approve_notes` (`plan-notes`), and rebuild
  persist tests that require a `rebuild-flush` WAL line. Queue enqueue
  (`prompt_wal_appends_on_queue_enqueue`) stays a named contract. Do not
  mark it operator-verified known good. Restore tests
  (`session_load_restores_wal_send_missing_from_prompt_history`, resume
  occupancy) and skip (`skips_prompt_wal_jsonl_because_it_is_not_conversation`)
  stay contracts. Do not delete or weaken those tests in recon, onto,
  import, or join.
- [x] **Interject Ctrl+Enter and Send now are fork-owned.** Mid-turn
  Ctrl+Enter interjects when interjection is appropriate, and otherwise
  inserts a newline (the Shift+Enter analog). Interjection is appropriate
  when a sampler turn is running, the Operator box has text or images, and
  the target can take `x.ai/interject` (this session or an open L2
  overlay). It is not appropriate when idle, when the composer is empty,
  or when an L3 specialist overlay is open. Cancel-and-send is not
  Ctrl+Enter. The clickable queue `[Send now]` control on a plain prompt
  row dispatches `SendInterject`. A queued `/goal` row after Send now is
  a GoalSet via `SendPromptNow`, not an interjected composer string.
  They must not drop the text, queue-only, or no-op. Enter with text
  while a turn runs is the separate soft-interject path. Empty composer
  does not send. A successful interject still appends WAL `kind=interject`.
  Product: InterjectPrompt (`agent_view/prompt.rs`) and local-row
  `force_interject_queue_row` (`agent_view/queue.rs`; mouse Down on
  `[Send now]` in `app/mouse.rs`). Grok OSS 1.0.3 is **not**
  last-known-good for this UI. Operator-verified WAL send / rebuild-flush /
  interject / plan-notes appends do **not** mean live Interject UI works.
  Named tests: `ctrl_enter_mid_turn_dispatches_send_interject`,
  `queue_send_now_click_dispatches_send_interject`,
  `empty_ctrl_enter_mid_turn_does_not_send`,
  `enter_while_other_work_is_live_must_still_clear_composer`,
  `send_now_while_retrying_must_still_clear_composer`,
  `queued_prompt_edit_must_not_steal_later_send_clear`,
  `queued_goal_send_now_is_goal_action_not_stuck_composer_string`,
  `limits_help_lists_named_words_and_hyphenated_aliases`,
  `limits_hyphenated_aliases_match_unhyphenated_words`,
  `header_timeout_is_named_cold_start_class_with_retry_path`,
  `interject_does_not_wait_minutes_or_block_paint`,
  `enter_soft_interject_must_not_leave_duplicate_prompt_in_composer`,
  `enter_on_pasted_15_lines_chip_sends_or_interjects_does_not_only_expand`,
  `l2_overlay_enter_interject_must_not_leave_duplicate_prompt_in_composer`,
  `enter_send_must_not_leave_duplicate_prompt_in_composer`,
  `enter_at_end_of_last_composer_line_must_submit_immediately_not_silent_newline`,
  `enter_at_end_of_last_composer_line_mid_turn_must_interject_immediately_not_silent_newline`,
  `arrow_keys_then_enter_must_submit_the_same_body_not_a_different_path`.
  After Enter that interjects or sends, the Operator box must not still hold
  that body. Enter at the end of the last composer line must send or
  interject immediately. It must not insert a silent extra newline.
  Arrow keys then Enter must submit the same body on the same path.
  Do not delete or weaken `prompt_wal_appends_on_mid_turn_interject`. Catalog:
  [`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md)
  § Interject Ctrl+Enter and Send now.
- [x] **Leader `RelaunchForUpdate` nested work and L1-turn busy survive like a TUI
  disconnect**: this leader process stays up while nested ids are live
  (spawned leaders already pass `--no-exit-on-disconnect`). After nested
  ids finish, this process stays up while the L1 turn is still busy
  (`AgentActivity::is_busy` or IPC `agent_busy`), with no five-second
  wall-clock kill, then the leader may relaunch. Named tests:
  `relaunch_drain_keeps_nested_ids_alive_after_grace_like_disconnect`,
  `relaunch_drain_keeps_parent_turn_until_idle_like_disconnect`.
  User-guide `04-slash-commands`.
- [x] **OAuth 403 `bad-credentials` → auth path**: HTTP 403 with
  `unauthenticated:bad-credentials` classifies as auth, not included
  SuperGrok period limits. Dated 2026-08-09 wave filters on sampler types.
  Not a land class.
- [x] **Multi-track also-guard (first cut)**: `todo_write` accepts
  `meta.taskId`; demoting `in_progress` → `pending` is rejected while that
  subagent is still Running. FORK claims; not a land class.
- [ ] **Task tracking system (local first; chrome not shipped):** more formal
  than the session todo board, less formal than issues. Durable rows live in
  `$GROK_HOME/grok_oss.db` (`prompt_tasks`, `prompt_exec_metrics`). This does
  not replace Ctrl+T session todos. Left-sidebar tasks / right-sidebar plan is
  residual. Open: [`RESIDUAL.md`](RESIDUAL.md).
- [x] **Non-SpaceXSI provider Cargo features default on, independently toggleable.**
  `xai-grok-pager-bin` turns `anthropic`, `google`, and `openrouter` ON in
  `default` and `release-dist`, not inside `stock`. Runtime
  `$GROK_HOME/grok-oss.toml` defaults ON when compiled in and is fail-closed
  when off. RuntimeOff versus CompiledOut, save-error persist, and
  test-only Messages/OpenCodeAcp cfg live under heading
  *Non-SpaceXSI provider Cargo features*. Named tests:
  `cargo_feature_anthropic_is_in_default_and_toggleable`,
  `cargo_feature_google_is_in_default_and_toggleable`,
  `cargo_feature_openrouter_is_in_default_and_toggleable`,
  `grok_oss_builds_with_anthropic_feature_disabled`,
  `grok_oss_builds_with_google_feature_disabled`,
  `grok_oss_builds_with_openrouter_feature_disabled`,
  `grok_oss_toml_runtime_toggles_default_on_when_compiled_in`,
  `grok_oss_toml_runtime_off_is_fail_closed_no_silent_fallback`,
  `compiled_out_feature_cannot_be_enabled_at_runtime`,
  `grok_oss_toml_save_failure_is_reported`,
  `settings_e2e_persists_non_spacexsi_toggles_to_grok_oss_toml_not_config_toml`,
  `persist_non_spacexsi_save_failure_is_reported`,
  `config_toml_has_no_fork_only_provider_toggles`.

### Chrome

Human chrome is **green** (`accent_user`: composer caret, human rails, OSC 12,
success). Agent activity is **magenta** (`accent_running` / `accent_model`:
active agent rails, tool spinner, lower-left still-running cue). Clear finished
is quiet secondary, not neon green and not magenta. Default theme is **DOGE**.
External role map:
[0001_DOGE.md](https://github.com/SurmountSystems/specs/blob/main/0001_DOGE.md).
User-guide [`06-theming`](crates/codegen/xai-grok-pager/docs/user-guide/06-theming.md).
Header workspace-path click opens the session folder (`open_path`); header `tasks N/N` click opens the Subagents list; Goal, token, limits, and plan chrome must not cover those hits (`header_workspace_path_click_fires_the_path_action`, `header_tasks_chip_click_opens_the_tasks_list`, `header_mouse_hit_map_keeps_path_and_tasks_live_under_goal_chrome`).

- [x] **Unset theme is DOGE**: `xai-grok-pager-render` `theme/cache.rs`,
  `theme/system_appearance.rs`. Tests: `default_theme_is_doge`,
  `resolve_from_config_no_config_returns_doge`,
  `resolve_auto_dark_system_returns_doge`,
  `to_theme_kind_dark_defaults_to_doge`. This is **not** the models-catalog
  `from_config` empty-cache miss.
- [x] **DOGE human green / system cyan / role map**: `theme/doge.rs`. Tests:
  `doge_accent_user_is_pure_green_for_human`,
  `doge_accent_system_is_pure_cyan_for_system_limits_credits`,
  `doge_roles_green_cyan_no_blue_ui_no_gray_text`.
- [x] **Human left rail paints green**: `scrollback/blocks/user.rs`. Tests:
  `user_prompt_block_accent_is_static_human_rail`,
  `user_prompt_block_accent_is_green_rail_under_doge_default`,
  `user_prompt_entry_renderer_paints_green_rail`,
  `user_prompt_prefix_matches_human_rail_color`.
- [x] **Running agent rail paints magenta**:
  `agent_message_block_accent_is_magenta_rail_under_doge_while_running`
  (`scrollback/blocks/agent.rs`).
- [x] **Composer box caret is Operator green, never agent magenta**:
  `views/prompt_widget/tests.rs`. Tests:
  `paint_composer_box_cursor_uses_human_green_not_agent_magenta`,
  `focused_composer_paints_human_green_box_caret_hides_terminal_cursor`,
  `doge_human_box_caret_plate_is_rgb_0_255_0`,
  `paint_composer_box_cursor_named_ansi_green_becomes_doge_rgb`.
  DOGE plate/ink and OSC 12 are `Color::Rgb(0, 255, 0)`, not named ANSI
  `Color::Green` (terminal lime / `#00cd00`).
- [x] **Model label uses `accent_model`**:
  `info_line_model_name_uses_accent_model_not_gray`.
- [x] **Titled composer frame is `prompt_border_active` (white); title only
  is yellow**:
  `titled_doge_composer_frame_is_prompt_border_not_context_yellow`.
- [x] **Weekly limits chip**: at 28% of this week's included SuperGrok
  period limits used, the status chip is `limits 28%` and hover is
  `72% left`. Click opens Credits and Limits. The Limits tab shows ahead
  of a linear week, or behind. The Credits tab fields are `Personal credits` and
  `Console API credits`. Console API credits are console team prepaid.
  The Limits tab lists Personal limits, Personal credits, Business limits,
  and Business credits. Business credits are that Team session's SuperGrok
  dollar credits. They are not console team prepaid and they are not team
  postpaid Billing Credits.
  `Use credits` changes the next request to console API credits while
  included limits remain, and does not spend personal credits. A real
  SuperGrok HTTP 402 fails over when console API credits are available.
  A 100% printout does not. When both are out, the chip shows
  `2d 4h 12m`. One grok-oss session calls the billing APIs at most once
  a minute. Other sessions ask it. If it exits, exactly one successor
  calls. A failed fetch says not available. The header does not paint
  `SuperGrok period`. SuperGrok is paid. Tests:
  `status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining`,
  `clicking_the_chip_opens_the_card_and_the_limits_tab_shows_ahead_or_behind_a_linear_week`,
  `credits_tab_shows_personal_credits_separate_from_console_api_credits_and_a_failed_fetch_is_not_a_balance`,
  `use_credits_spends_console_api_credits_while_limits_remain_and_does_not_spend_personal`,
  `real_402_uses_console_api_credits_when_available_and_a_100_percent_printout_does_not`,
  `both_limits_and_console_api_credits_exhausted_shows_days_hours_minutes_until_reset`,
  `second_session_asks_the_first_over_ipc_and_does_not_call_the_api`,
  `forced_refresh_inside_one_minute_does_not_call_the_api_again`,
  `when_the_first_session_exits_exactly_one_successor_calls_the_api`,
  `hit_credits_click_dispatches_show_limits`.
- [x] **Forked-session upper-left header switcher plus dashboard**: a
  fork family paints `[‹][›]` and `[Dashboard]` on the status row, not
  git plus cwd only. The yellow `use /dashboard` transcript line is not
  this chrome. Tests:
  `forked_session_status_header_paints_switcher_and_dashboard`,
  `forked_session_status_header_clicks_open_dashboard_and_cycle`,
  `forked_session_status_header_paints_dashboard_for_lone_fork`
  (`app/agent_view/render.rs`). Resume of a persisted fork restores the
  L1 session as a live agent and stamps `forked_from`:
  `load_session_restores_fork_family_from_disk`
  (`app/dispatch/tests/session/load.rs`).
- [x] **Plan footer CTAs**: idle footer is Approve / Comment / Revise / Exit
  (four CTAs). Clarify is only in the comment flow after Comment, not an
  idle top-level notes path. Notes is gone. Letter `a` / `A` type. Empty
  Enter never Approves. Revise arms the box and waits. The white plan
  prompt frame uses `theme.prompt_border_active`. Tests:
  `plan_approval_footer_paints_five_cta_vocabulary`,
  `plan_footer_exit_not_quit`, `plan_footer_has_no_notes_button`,
  `plan_prompt_letter_a_inserts_when_composing`
  (`views/file_search/line_viewer.rs`, `app/agent_view/plan.rs`).
- [x] **Plan Operator box typing and Ctrl+Z**: Preview-focused `Ctrl+Z` reaches
  the composer undo stack so a wiped Operator box comes back. Keystroke unsent
  draft persist coalesces and does not `sync_all` on every character (the
  main prompt shares that path). Helpers:
  `plan_preview_key_is_composer_text`, `persist_unsent_composer_draft`,
  `should_flush_unsent_draft`. Tests:
  `plan_preview_ctrl_z_restores_wiped_human_box`,
  `plan_prompt_ctrl_z_restores_wiped_human_box`,
  `plan_human_box_keystroke_burst_does_not_flush_unsent_draft_every_char`,
  `main_composer_keystroke_burst_does_not_flush_unsent_draft_every_char`,
  `keystroke_burst_does_not_flush_unsent_draft_every_char`,
  `plan_human_box_keystroke_burst_does_not_append_prompt_wal`,
  `main_composer_keystroke_burst_does_not_append_prompt_wal`.
  A keystroke burst must not append `prompt_wal.jsonl` or rewrite
  `pending_prompts.json`. Ordinary queue snapshots skip `sync_all`
  (`pending_prompts_queue_snapshot_skips_sync_all`,
  `pending_prompts::tests::write_without_fsync_still_roundtrips`).
- [x] **Lost-prompt / composer-draft tests are fork-owned contracts**: recon
  must not delete or weaken them. Pane-open Operator-box notes ride along with
  Approve (Preview typing after park is review comments, not a silent wipe).
  Isolated present with the pane shut must not consume a restored agent
  prompt. Clickable Approve must not drop the Operator-box prompt (mouse
  Approve is not Empty Enter on Revise). When those tests change, resolve
  meritocratically: keep the stronger assert; synthesize if upstream and
  Surmount both have a piece; never fit our contract to a wipe. Module
  `app/acp_handler/tests/plan_approve_lost_prompt.rs`. Tests:
  `isolated_present_preview_click_approve_does_not_drop_human_box_prompt`,
  `isolated_present_preview_typed_after_present_click_approve_sends_human_box_prompt`,
  `isolated_present_prompt_focus_click_approve_does_not_drop_human_box_prompt`,
  `isolated_present_click_approve_dispatches_interject_with_prompt_text`,
  `isolated_present_preview_enter_is_human_turn_then_click_approve`,
  `isolated_preview_idle_non_empty_operator_paste_enter_approves_with_notes_not_plan_exit`,
  `isolated_preview_idle_leftover_slash_plus_notes_click_approve_is_approve_with_comment`,
  `isolated_preview_vanished_pane_notes_enter_approves_with_comment`,
  `isolated_preview_idle_leftover_slash_plus_notes_enter_approves_with_comment`,
  `isolated_preview_approve_with_plan_composer_notes_submits_with_approve_not_as_prompt`,
  `isolated_preview_stays_after_present_so_comment_then_approve_can_run`,
  `isolated_preview_comment_cta_then_notes_then_approve_submits_with_approve_not_as_prompt`,
  `view_plan_reopens_isolated_preview_from_current_disk_plan_md_after_panel_closed`,
  `isolated_preview_human_send_closes_leftover_present_after_mill_continues`,
  `isolated_preview_implement_closes_leftover_present_after_mill_continues`,
  `isolated_preview_rereads_current_disk_plan_md_when_mill_rewrote_it`,
  `isolated_preview_after_mill_completion_must_not_paint_leftover_present_or_tech_md`,
  `preview_typed_comment_rides_along_on_approve`,
  `prompt_tab_typed_comment_rides_along_on_approve`,
  `esc_with_human_box_draft_keeps_feedback_draft`,
  `tab_preview_prompt_keeps_human_box_draft`,
  `exit_with_human_box_draft_does_not_drop_unsent_text`,
  `approve_with_composer_comments_sends_one_human_line`,
  `empty_approve_does_not_send_composer_as_second_prompt`,
  `resume_restore_keeps_revise_box_draft`.
- [x] **Plan present is not operator Approve + modal-free typing**:
  `exit_plan_mode` presents the plan. It does not click Approve.
  Always-approve permission mode does not auto-click the CTA. Empty Enter
  never Approves. Soft-park must not steal mid-compose keys. Crate:
  `xai-grok-pager` `app/agent_view/plan.rs`,
  `app/acp_handler/tests/plan_mode.rs`; `xai-grok-tools`
  `exit_plan_mode/mod.rs`. Tests:
  `exit_plan_mode_present_is_not_operator_approve`,
  `exit_plan_mode_tool_result_does_not_claim_operator_approval`,
  `empty_enter_on_revise_prompt_does_not_approve`,
  `soft_park_empty_ctrl_c_abandons_plan_approval`,
  `exit_plan_mode_keeps_mid_compose_draft_and_a_types`,
  `exit_plan_mode_modal_park_does_not_steal_mid_compose_keys`,
  `exit_plan_mode_empty_present_printable_goes_to_composer`,
  `exit_plan_mode_shows_overlay_even_in_yolo`. Settings park picker is class 2
  (`plan_approval_park_*`). Prefer these exact names over a vague
  `exit_plan_mode_soft` substring. User-guide `19-plan-mode`,
  `22-permissions-and-safety`.
- [x] **Approve after Revise plus re-present does not carry leftover Revise
  comments**: a tool return of Approve is Approve unless the Operator says
  the click was Revise. Stale review comments on an Approve return do not
  convert it to Revise. The product must not attach a prior Revise's comment
  as this Approve's review comments. Inverse of Issue 260 (Revise must not
  be returned as Approve). Issue 274. Tests:
  `approve_after_revise_and_represent_does_not_carry_prior_revise_comment`,
  `approve_after_revise_and_represent_still_sends_new_notes`,
  `revise_submit_is_cancelled_not_approved`
  (`app/agent_view/plan_approve_does_not_carry_prior_revise_comments.rs`).
- [x] **Soft plan present is a real right-side pane**: default soft park
  docks the existing plan list plus four idle CTAs (Approve / Comment /
  Revise / Exit) on the right, full overlay
  height, no dim of the transcript. Status **Plan ready. Side panel open**
  only when that viewer is actually open. A click on a plan row does not
  enter Commenting. `c` remains the explicit line-comment gesture. Tests:
  `plan_soft_park_docks_right_not_centered_overlay`,
  `plan_soft_park_draw_right_pane_matches_side_panel_status`,
  `plan_row_click_does_not_enter_commenting`,
  `plan_loop_status_does_not_claim_side_panel_when_viewer_closed`.
- [x] **`/plan --soft` docks Isolated Preview**: does not enter plan mode, does
  not park L1, does not enqueue a Prompt. Nested L2s stay Working. Isolated
  Preview is not exclusive `/plan`. After `bus type --stdin --submit` of
  `/plan --soft`, L1 TurnRunning with subagents n: 0 must not park Isolated
  Preview as exclusive `/plan` (look is not `plan_ready`; `dock_open` is not
  true on a missing `read-...-<ULID>.md`; controls agree with drawn buttons).
  Isolated Preview stays a side pane while L1 drafts (GitHub #365). Leftover
  Isolated Preview drafting still closes when L1 is Idle with nested L2/L3
  running (GitHub #375). GitHub #377. Hard `/plan` without `--soft` enters
  plan mode. `--soft` is not the queue hold token. Present is not Approve.
  Empty Enter never Approves. Comment then Approve carries notes. Soft
  planning does not reset the primary plan. It makes a secondary plan.
  Isolated Preview does not immediately pull up leftover current `plan.md`.
  Comment then Approve still works on a real present of that secondary plan
  after `exit_plan_mode` writes it. Tests:
  `plan_soft_flag_dispatches_isolated_preview_dock_not_plan_mode`,
  `plan_soft_docks_isolated_preview_without_entering_plan_mode`,
  `plan_soft_with_feature_seeds_isolated_preview_and_does_not_enqueue_prompt`,
  `plan_soft_is_not_the_queue_hold_token`,
  `soft_planning_does_not_reset_the_primary_plan_it_makes_a_secondary_plan`,
  `isolated_preview_soft_planning_does_not_pull_up_leftover_current_plan_md`,
  `user_guide_plan_soft_docks_isolated_preview`,
  `bus_type_submit_plan_soft_look_is_not_plan_ready_while_l1_turn_running_with_no_subagents`,
  `bus_type_submit_plan_soft_does_not_open_fullscreen_drafting_placeholder_or_arm_comment_on_missing_file`,
  `bus_plan_inventory_does_not_report_dock_open_on_missing_read_slug_when_only_zero_byte_plan_ulid_exists`,
  `bus_controls_match_visible_soft_plan_ctas_after_plan_soft_submit_with_no_descendants`.
  KEEP GitHub #365 `soft_plan_while_l1_is_drafting_does_not_synthesize_or_persist_canned_template`.
  KEEP GitHub #375 `soft_plan_dock_closes_or_undocks_when_l1_spawns_subagents`,
  `soft_plan_never_shows_work_starts_only_after_approve_while_children_running`,
  `bus_look_reports_children_running_not_plan_ready_when_descendants_active`,
  `bus_controls_agree_with_visible_dock_buttons`.
- [x] **Isolated Preview re-reads rewritten `plan.md`**: after Revise
  rewrites session `plan.md` and re-presents, Isolated Preview paints the
  current file, not the first-draft `plan_content` snapshot. Opening the
  panel re-reads the file. Older leftover disk still loses to a newer SQL
  row. After Plan Exit, chrome must not keep **Plan ready. Side panel
  open**. Idle CTAs must not stay armed for the exited present. A new
  present that writes session `plan.md` must paint that file, not a
  frozen SQL snapshot and not a previous transcript plan body. Two
  different plan texts in the same window after Exit plus re-present is
  a fail unless the panel matches disk. After Plan Exit, Isolated
  Preview must not wedge: Esc:close, `/start`, or `/unstick` (hung L1
  prompt) leave the pane. `/start` continues paused or interrupted work
  in this process. It is not `/resume`. After Plan Exit, Isolated Preview
  must paint this session's current disk `plan.md`, not leftover TECH.md,
  or close. With Isolated Preview closed, chrome must not stay **plan**.
  Bare `/plan` after Exit paints covering exclusive present from current
  disk `plan.md` and exclusive-blocks nested implementers. It is not
  leftover Isolated Preview. `/plan --soft` does not reset the primary
  plan. It makes a secondary plan. Isolated Preview does not immediately
  pull up leftover current `plan.md`. Isolated Preview stays until Esc,
  Exit, or Approve. Compact at 100% / over 500k must not swallow `/plan`.
  Typing an Operator sentence after Exit still sends. Empty Enter never
  Approves. `/plan` with extra Operator text submits a plan-update turn of
  the primary plan (Operator send / plan rewrite) and writes the prompt
  write-ahead log. It must not only dock leftover Isolated Preview ("why
  the agent stopped" / TECH.md).
  GitHub issue 96 and issue 98. Tests:
  `isolated_preview_after_revise_rereads_plan_md_not_first_draft_snapshot`,
  `isolated_preview_prefers_rewritten_plan_md_over_stale_sql_snapshot`,
  `isolated_preview_reads_sql_first_then_disk_plan_md_fallback`,
  `isolated_preview_and_present_read_sql_first_then_disk_plan_md_fallback`,
  `after_plan_exit_idle_ctas_must_not_stay_armed_for_the_exited_present`,
  `after_plan_exit_chrome_must_not_keep_plan_ready_side_panel_open`,
  `isolated_preview_must_paint_current_disk_plan_md_after_exit_and_represent`,
  `isolated_preview_dock_after_exit_paints_disk_and_does_not_rearm_plan_ready`,
  `isolated_preview_after_exit_represent_paints_disk_not_frozen_sql`,
  `after_plan_exit_esc_closes_isolated_preview`,
  `after_plan_exit_start_slash_enter_sends_and_does_not_approve`,
  `after_plan_exit_empty_enter_never_approves`,
  `after_plan_exit_kept_isolated_preview_paints_current_disk_plan_md_not_tech_md`,
  `after_plan_exit_esc_clears_isolated_preview_open_marker`,
  `after_plan_exit_closed_isolated_preview_composer_must_not_stay_plan`,
  `after_plan_exit_closed_isolated_preview_draw_must_not_keep_plan_chrome`,
  `after_plan_exit_slash_plan_docks_isolated_preview_not_ignored`,
  `after_plan_exit_slash_plan_with_body_submits_plan_update_not_only_stale_preview`,
  `slash_plan_with_args_already_in_plan_submits_plan_update`,
  `isolated_preview_plan_slash_with_body_submits_plan_update_not_only_stale_preview`,
  `isolated_preview_plan_slash_with_body_while_turn_running_sends_not_vanish`,
  `isolated_preview_second_plan_prompt_must_not_paint_stale_plan_as_live_present`,
  `user_guide_isolated_preview_rewrite_wait_on_second_plan_prompt`,
  `leftover_isolated_preview_bare_plan_exclusive_covering_from_current_disk`,
  `bare_plan_exclusive_blocks_nested_implementers_plan_soft_keeps_them_working`,
  `empty_enter_never_approves_exclusive_covering_present_github_122`,
  `isolated_preview_must_not_close_on_nested_specialist_finish`,
  `isolated_preview_must_not_vanish_every_couple_of_minutes_on_nested_occupancy_tick`,
  `isolated_preview_has_no_plan_exit_wall_clock_timer`,
  `plan_soft_must_not_close_on_nested_tick`,
  `isolated_preview_soft_planning_does_not_pull_up_leftover_current_plan_md`,
  `plan_slash_with_body_is_update_turn_bare_and_soft_are_not`,
  `user_guide_plan_slash_with_body_submits_plan_update`,
  `after_plan_exit_slash_plan_soft_during_autocompact_docks_isolated_preview`,
  `after_plan_exit_without_current_disk_closes_leftover_tech_md_when_disk_is_mill`,
  `dock_open_must_not_bump_updated_at_over_rewritten_disk_plan_md`,
  `start_leaves_parked_isolated_preview_and_continues_interrupted_work`,
  `start_with_nothing_held_still_leaves_parked_isolated_preview`,
  `unstick_leaves_parked_isolated_preview_when_hung`,
  `user_guide_plan_exit_start_leaves_isolated_preview`.
- [x] **Plan-review and Linux prompt screenshot paste**: `Event::Paste` and
  plan-review Ctrl+V run the clipboard image probe on every OS. Approve and
  Revise drain composer image chips. Tests:
  `event_paste_plan_commenting_empty_defers_clipboard_image_probe`,
  `plan_feedback_ctrl_v_defers_clipboard_image_probe`,
  `agent_empty_bracketed_paste_defers_probe_for_clipboard_image`,
  `approve_or_revise_drains_plan_composer_images`.
- [x] **No two live same-description Subagent rows**: product spawn
  **rejects** a second live Task-owned nested session with the same trimmed
  description on the same L1. It does not replace the first nested session.
  Unlimited retry paints `Retrying (1)`, never `Retrying (1/4294967295)`.
  Finite `Retrying (2/5)` stays. Token Economy implement-loop effort is
  thoroughness, not reviewer count (one reviewer unless the operator asked
  for more). Tests:
  `live_subagent_list_does_not_show_two_rows_with_the_same_description`,
  `task_spawn_rejects_or_replaces_second_live_same_description`,
  `format_activity_label_unlimited_retry_has_no_u32_max_fraction`,
  `implement_effort_two_does_not_spawn_two_review_rows_unless_operator_asked`.
- [x] **L1 Subagents list is L2-only plus a live L3 count**: the L1
  Subagents list, watching counts, and similar live chrome show only L2
  coordinators. Each L2 row may append a live L3 count (`1 specialist` /
  `N specialists`). L3 specialists do not get their own L1 rows or names.
  Opening an L2 still shows that L2's specialists inside the L2 view.
  Headless `ExtEvent::SubagentSpawned` is not the L1 list. Helpers:
  `live_subagent_list`, `is_l2_list_row`, `format_live_l3_count`
  (`xai-grok-pager` `app/subagent.rs`). Tests:
  `live_subagent_list_shows_only_l2_and_reports_live_l3_count`
  (`app/subagent.rs`),
  `l2_row_shows_live_l3_count_not_specialist_names`
  (`views/tasks_pane.rs`).
  `[clear]` on the Subagents list removes completed rows and leaves a running row (`clear_button_on_the_subagent_list_removes_completed_rows_and_leaves_a_running_row`). A left click on the painted control is `clicking_clear_removes_completed_subagent_rows_and_leaves_the_running_row`. Hover from yellow to white is `clear_button_turns_from_yellow_to_white_on_hover`. A left click on `1 specialist` is `clicking_the_specialist_count_opens_that_l3`.
  The Subagents list paints a scrollbar when the rows are taller than the panel, and scrolling reaches every row, including the last one (`subagent_list_scrolls_when_rows_overflow_the_panel`).
- [x] **Live Subagents list is still-running only; already_exited drops the paused Implementer overlay**: the live Subagents list, header `:: N`, Subagents N, and footer N subagents share one running-only filter (`listed_live_subagents`). Host exit sets `finished = true` the same turn and the timer stops. Kill `already_exited` / `AlreadyFinished` still dismisses the paused Implementer overlay (`finalize_killed_subagent` idles leftover chrome and calls `dismiss_nested_overlay`). Paused closeout is not live. `/rebuild` occupancy restore (`restore_nested_occupancy_from_disk`) must not un-finish or revive a dead host from a snapshot that always has `finished: false`; Occupied rows stay as-is; vacant insert is still-running resume (`retain_still_running_nested_occupancy`). Grok OSS: SpaceXAI list paint does not encode this already_exited overlay closeout. Tests: `kill_already_exited_dismisses_paused_implementer_overlay`, `restore_nested_occupancy_does_not_unfinish_or_revive_dead_host`, `running_count_matches_listed_live_l2_not_l3`, `kill_already_completed_drops_live_list_responding_and_still_running_cue`.
- [x] **Compacting Subagents row `[↗]` still opens**: Operator `[↗]` must open the L2 window while that row is Compacting, on any painted row including the top and the last. Compact chrome must not swallow the open hit target. `[X]` on a Compacting row still kills. AutoCompactStarted still clears `active_subagent` so compact does not auto-steal the L1 TUI. Operator `[↗]` may set `visible_nested_overlay_sid` while AutoCompacting. Keywords: `open_subagent_fullscreen` versus AutoCompactStarted auto-steal. Grok OSS: SpaceXAI auto-compact steal is not this Operator open path. Tests: `click_tasks_open_on_compacting_row_opens_subagent`, `click_tasks_open_on_last_painted_row_opens_subagent`, `click_tasks_kill_on_compacting_row_emits_kill`, `open_subagent_fullscreen_sets_active_while_child_is_auto_compacting`. KEEP `nested_compact_chrome_does_not_steal_parent_fullscreen_overlay`. `nested_compact_chrome_must_not_steal_parent_tui_scroll` is the AutoCompactStarted path (`active_subagent` None).
- [x] **L2 implement coordinator strips grep/read/edit (GitHub #141)**: an L2 coordinator for implement work (`apply_child_tool_policy`) must spawn L3 for greps, reads, and product edits. L2 does not fill 200k implementing. Compact on that L2 is a product miss when the cause is L2-solo implement tools. `CHILD_TASK_DESCRIPTION` must contain those Operator strings and must not teach "Easy work can stay on L2", "Including implement loops", or "Spawn L3 only if the problem is actually hard" for greps, reads, or product edits. `SubagentCapabilityMode::All` is the existing upstream/full-tool escape. Do not invent a second permission system. Ordinary L2 still AUTO compact at 95% of nested 200k. Do not fold implement L2 into never_auto_compact. A specialist must not compact itself. Grok OSS vs SpaceXAI: SpaceXAI nested L2 keeps grep/read/edit. Surmount implement coordinator strips those and keeps spawn. Tests: `l2_implement_coordinator_capability_none_strips_search_replace`, `l2_implement_coordinator_capability_none_strips_grep_and_read_file`, `l2_implement_coordinator_still_keeps_spawn_subagent`, `l3_at_max_depth_keeps_search_replace_and_grep_without_task`, `l2_capability_mode_all_keeps_edit_grep_read`, `child_task_description_is_concise`. KEEP `l2_auto_compact_still_fires_at_95_percent_of_200k` and the four #140 tests `click_tasks_open_on_compacting_row_opens_subagent`, `click_tasks_open_on_last_painted_row_opens_subagent`, `click_tasks_kill_on_compacting_row_emits_kill`, `open_subagent_fullscreen_sets_active_while_child_is_auto_compacting`.
- [x] **Ctrl+C two-stage**: first Ctrl+C with a non-empty draft (text or image chips) clears. Isolated Preview stays. Second Ctrl+C when already empty then Isolated Preview Exit / abandon / cancel. Isolated Preview calls the same `CancelTurn` path as the mill composer (`handle_prompt_key` skip-promote when draft, overlay `try_plan_overlay_agent_action` returns None when draft). Leftover Isolated Preview first-Ctrl+C-to-Exit arm is deleted. GitHub #300: Ctrl+C and Ctrl+Shift+C are the same cancel-then-quit chord. First press may cancel work or clear a draft and does not set idle pending-quit. A second Ctrl+C or Ctrl+Shift+C inside the confirm window always quits, including when nested Structured Hierarchical Subagents keep TurnRunning or a watchdog restart puts TurnRunning back. Grok OSS: SpaceXAI mill two-stage is the mill composer only; Isolated Preview used to Exit on first Ctrl+C. Tests: `isolated_preview_handle_input_ctrl_c_with_text_clears_and_stays`, `isolated_preview_handle_input_second_empty_ctrl_c_exits`, `isolated_preview_handle_input_running_turn_draft_ctrl_c_does_not_cancel_turn`, `leftover_isolated_preview_handle_input_ctrl_c_clears_then_exits`, `ctrl_c_double_press_quits_while_children_are_running`, `ctrl_c_double_press_quits_while_a_watchdog_nudge_restarts_the_turn`, `ctrl_shift_c_is_treated_as_ctrl_c_for_quit`, `ctrl_shift_c_double_press_quits_while_children_are_running`. KEEP mill `ctrl_c_idle_prompt_with_text_clears_text`, `ctrl_c_idle_prompt_with_image_chips_only_clears_chips`, `ctrl_c_running_prompt_with_text_clears_text_and_preserves_turn`, `ctrl_c_running_prompt_with_image_chips_only_clears_chips_and_preserves_turn`, `plan_approval_ctrl_c_clears_draft_then_second_abandons`, `line_viewer_ctrl_c_clears_draft_then_second_abandons`.
- [x] **`/model` last Tab**: when slash dropdown is `/model` or `/m` and exactly one model row is highlighted, Tab and Enter apply `SwitchModel` now (reuse `ModelCommand::action_for_args`; `SetDefaultModel` becomes `SwitchModel { effort: None }`). Composer clears. No Operator `/model` chat. More than one row still completes. Unique trailing-space reasoning row still switches now. Complete typed `Grok 4.6 xhigh` switches with effort even when the effort dropdown still lists every level. Command-phase unique `/model` still completes `/model `. Isolated Preview slash Tab intercepts before RowWalk. Ctrl+M picker unchanged. Grok OSS: SpaceXAI Tab is text-only accept; Enter accepted then sent as a prompt. Tests: `unique_model_slash_tab_switches_now_empty_composer_no_send`, `unique_model_slash_enter_switches_now_no_operator_model_chat`, `unique_m_slash_tab_switches_now`, `complete_typed_model_xhigh_tab_switches_now_with_effort`, `command_phase_unique_model_tab_still_completes`, `multi_row_model_tab_stays_complete_not_switch`, `isolated_preview_unique_model_tab_switches_now_does_not_rowwalk`.
- [x] **Plan search**: Isolated Preview title-bar magnifying glass (`⌕` / ASCII `s`) immediately left of copy, which stays immediately left of `[↗]`. Glass click opens `LineViewerState` / `:search` (`open_search`). Case-insensitive (`plan` matches `Plan` and `PLAN`). After Enter accepts, `n`/`N` jump hits, not typing into the Operator box. Isolated Preview composer `/` stays slash. Grok OSS: SpaceXAI Isolated Preview has copy and enlarge, not this glass. Tests: `plan_preview_title_bar_search_glass_immediately_left_of_copy`, `isolated_preview_search_query_plan_matches_plan_and_plan`, `isolated_preview_search_glass_clickable_next_to_copy_and_expand`, `isolated_preview_composer_slash_stays_slash_not_line_search`, `isolated_preview_handle_input_n_jumps_hits_after_search`. KEEP `assert_title_bar_copy_left_of_enlarge`.
- [x] **Isolated Preview screenshot paste**: clipboard image paste is an image chip. Isolated Preview must not dump paste into line-viewer search. Search open plus GNOME All Markup / clipboard image must not fill the search bar (`isolated_preview_search_open_paste_does_not_fill_search`). GNOME All Markup Copy is an image, not the dialog title (`insert_or_defer_bracketed_prompt_paste` uses `BracketedDeferred` when the probe gate is Some). Same helper for mill `Event::Paste`. Distinct from shipped empty Isolated Preview probe tests. Do not regress paste-chip Enter send (#114). Grok OSS: SpaceXAI bracketed paste inserts the title first then probes. Tests: `isolated_preview_gnome_all_markup_copy_title_with_raster_is_image_chip`, `isolated_preview_search_open_paste_does_not_fill_search`, `mill_event_paste_gnome_all_markup_copy_title_with_raster_does_not_insert_title`, `gnome_all_markup_copy_title_still_probes`. KEEP `isolated_preview_event_paste_must_not_swallow_screenshot_still_cant_paste`, `user_guide_paste_chip_enter_sends_not_only_expands`.
- [x] **Turbo planning**: live exclusive `/plan` or Isolated Preview `/plan --soft` uses xhigh while `[ui].turbo_planning` is on (default on). Keywords: `effective_reasoning_effort`, `live_plan_turn`, `stamp_request_effort`, `model_effort_chrome_line`. Stored session `/effort` is not mutated. Only the lower-right yellow model/effort line shows xhigh. Magenta model id stays the model id. No TURBO badge, banner, or toast. Settings toggle. Grok OSS vs SpaceXAI: upstream keeps session effort through `/plan`; Surmount turbo off is that upstream option (plan stays at session effort). Tests: `session_medium_enter_plan_request_uses_xhigh_and_lower_right_shows_xhigh`, `exit_or_approve_plan_returns_session_medium_effort`, `turbo_planning_settings_off_plan_turn_stays_session_medium`, `exclusive_plan_turn_uses_xhigh_when_session_is_medium_and_turbo_planning_is_on`, `isolated_preview_plan_soft_live_turn_uses_xhigh_when_turbo_planning_is_on`.
- [x] **Soft process-rule reminders**: `/settings` list injects as soft spawn reminders (`ProcessRuleReminders`, `with_process_rule_spawn_reminder`). Spawn still succeeds. A third implementor L2 still spawns. Extra L2s are not auto-killed. Off or empty injects nothing (upstream-like). "only two implementor L2s allowed" is example copy, not a spawn reject. Grok OSS vs SpaceXAI: upstream has no this `/settings` list. Tests: `process_rule_reminder_configured_third_l2_still_spawns`, `process_rule_reminder_text_in_nested_spawn_prompt`, `process_rule_reminders_off_nested_spawn_has_no_extra_reminder_text`.
- [x] **Personal limits selection refreshes or asks for grok-oss login**: Selecting personal included limits calls the refresh before it abandons the personal session. Success stores usage_pct from GetGrokCreditsConfig and the next request uses that personal token. TerminalError (invalid_grant, invalid_client) does not send the expired access token, sets that personal row's pollOutcome to `reauth`, and the Personal tab plus the header tell the Operator to run `grok-oss login` for the personal account. The Personal tab sentence is `Personal SuperGrok login expired. Run grok-oss login for the personal account. That login keeps the business login.` The header chip contains `grok-oss login` only for pollOutcome `reauth`. A second login keeps the business login. Failed with network_unreachable stays POLL_OUTCOME_NETWORK, keeps the personal pin, and does not show the login sentence. Grok OSS vs SpaceXAI: the current refresh helper, shared with upstream behavior, returns the stored access token on TerminalError and the poll records auth with no screen prompt. Surmount shows reauth only for that terminal rejection and uses a fresh token when refresh works. Tests: `rejected_personal_refresh_does_not_send_the_expired_access_token`, `network_refresh_failure_keeps_the_stored_token_and_is_not_a_rejected_grant`, `use_personal_limits_installs_a_fresh_personal_token_and_does_not_keep_the_business_bearer`, `personal_tab_says_run_grok_oss_login_when_the_personal_refresh_token_is_rejected`, `header_says_grok_oss_login_when_the_personal_refresh_token_is_rejected`, `personal_auth_poll_after_a_fresh_session_stores_credit_usage_percent_not_a_no_authorization_post`.
- [x] **Subagents list compact window counts and TECH.md**: nested session
  usage is an in-memory map (`agent_view::l2_token_tracking`). The nested
  accumulator is an `AtomicU64` high-water (`fetch_max`) so concurrent ACP
  usage ticks do not race. Subagents list paint uses the live
  `SubagentProgress` sample, not that high-water, so compact cannot leave
  a stale 90k leftover. Grok OSS: this map is not upstream xAI. The
  Subagents list suffix is a compact count (`format_tokens_compact`) with
  an implicit unit (`90k`, `112.6k`, `53.4k`). Operator-visible chrome
  must not print the word `tokens` (truncation must not become
  `112.6k token...`), must not paint a raw integer like 53407, and must
  not contain `measured`. Each L2 row is a live atomic total of that
  L2's present plus past usage, including every specialist it spawned,
  with each unit counted once. Specialists still show separately. Do not
  add nested windows into the L1 `239K / 500K` context chip.
  `sum_live_nested_session_windows` adds each live nested session once
  and does not add an L3 both inside its L2 figure and again in the
  total. Internal field names such as `measured_tokens` and the
  TECH.md table column "measured tokens" stay. `format_subagent_label`
  calls `format_subagent_label_parts` so `format_measured_tokens_suffix`
  is used in the shipped lib. The product does not write TECH.md.
  Layout must not parse the session transcript jsonl. Those
  counts are not included SuperGrok period limits, not SuperGrok dollar
  credits, and not console team prepaid / console API credits. Tests:
  `subagents_list_omits_the_word_tokens`,
  `subagents_list_l2_row_is_present_plus_past_atomic_total_including_specialists`,
  `nested_compact_keeps_present_plus_past_without_double_counting_the_surviving_window`,
  `nested_specialist_windows_are_not_double_counted_in_the_total`,
  `l2_row_paints_present_plus_past_atomic_total_including_specialists`,
  `parent_context_chip_is_l1_window_and_does_not_add_nested_windows`,
  `format_live_subagents_list_row_uses_live_sample_not_tracker_high_water`,
  `subagents_list_truncation_does_not_split_compact_count`,
  `subagents_list_shows_measured_tokens_per_nested_l2`,
  `format_subagents_list_description_shows_measured_tokens_suffix`,
  `format_subagent_label_shows_measured_tokens_suffix`,
  `tech_md_write_records_measured_tokens_on_spawn_usage_tick_and_l2_exit`,
  `subagents_list_layout_does_not_read_chat_history_jsonl`,
  `concurrent_nested_l2_usage_ticks_keep_atomic_u64_high_water`.
- [x] **Always-on bubble copy is paint plus click**: flag on paints `⧉`. A
  full-width first line still paints a hit. Click on the human glyph copies
  that prompt. Click on the assistant glyph copies that message. Paint-only
  bubble copy is a **failed land**. Tests:
  `bubble_copy_buttons_on_paints_copy_icon`,
  `bubble_copy_buttons_on_paints_copy_icon_when_first_line_is_full_width`
  (`scrollback/blocks/user.rs`);
  `append_bubble_copy_button_paints_when_first_line_fills_content_width`
  (`scrollback/blocks/mod.rs`);
  `clicking_human_bubble_copy_copies_the_prompt`,
  `clicking_assistant_bubble_copy_copies_the_message`,
  `clicking_wide_human_bubble_copy_still_paints_and_copies`
  (`app/mouse.rs`). Settings row: class 2 `bubble_copy_buttons_*`.
- [x] **Clear finished is quiet secondary**: compact `[−]` in the todo
  header when the board is open and finished rows exist. Never neon green or
  agent magenta. Hits must not open a subagent. Tests:
  `clear_finished_action_idle_is_quiet_not_neon_green_or_magenta`
  (`scrollback/selection.rs`);
  `clear_finished_only_when_open_with_finished_rows`,
  `clear_finished_hit_does_not_intersect_tasks_subagent_open_or_kill`,
  `clear_finished_click_does_not_open_subagent`,
  `clear_completed_todos_x_key_only_when_todo_pane_focused`. Slash
  `/clear-completed-todos` exists. The old pager `SHELL_RESERVED` /
  `shell_collision_contract_covers_every_pager_command_and_alias` `fn` is
  **gone**. Do not list that identifier as a land filter.
- [x] **Pause / resume / stop chips**: status `[pause]` / `[resume]`
  dispatch global pause, not cancel. `[stop]` is hard cancel only. Soft stop
  stays keyboard-only (`Ctrl+Shift+S`); no soft-stop button. Tests:
  `pause_button_click_dispatches_global_pause_not_cancel`
  (`app/agent_view/render.rs`);
  `work_control_chrome_matrix_pause_not_cancel_stop_not_pause`,
  `idle_with_subagents_paints_pause_and_stop_hits`,
  `global_paused_idle_paints_resume_not_stop` (`views/turn_status.rs`).
- [x] **Esc on an L2/L3 overlay dismisses the nested view** and leaves that
  subagent running. It does not emit CancelTurn and does not start
  Cancelling chrome. A prior L1 cancel-confirm arm does not fire
  while that overlay is open. Esc while not in the overlay still needs
  confirm before cancel. Keep-working / interject while Cancelling
  aborts the local cancel. Tests: `l2_overlay_esc_leaves_overlay_without_cancelling`,
  `l2_overlay_esc_empty_prompt_leaves_overlay_without_cancelling`,
  `l3_overlay_esc_leaves_overlay_without_cancelling`,
  `l2_overlay_app_esc_dismisses_without_cancel_or_cancelling`,
  `l2_overlay_esc_does_not_fire_armed_parent_cancel`
  (`app/agent_view/input.rs`, `app/app_view.rs`,
  `app/dispatch/interject.rs`);
  `interject_while_cancelling_aborts_cancel`,
  `l2_overlay_interject_while_child_cancelling_aborts_child_cancel`.
  User-guide `16-subagents`, `03-keyboard-shortcuts`.
- [x] **Hide header zeros in-app chrome**: `[ui] hide_header` (default
  false) zeros the top agent status bar, welcome location top bar, and
  dashboard location header only. Not window titles. Tests:
  `hide_header_space_dispatches_typed_setter`,
  `hide_header_mouse_click_two_stage_toggles` (`settings_e2e.rs`);
  `hide_header_zeroes_status_bar_height`,
  `hide_header_zeros_welcome_top_bar_height`,
  `hide_header_zeroes_header_and_header_gap`. Serde-only
  `hide_header_defaults_false_and_parses` is **not** this class by itself.
- [x] **Window titles on by default**: product manages OSC titles when
  `[ui.notifications.title] enabled` (default true). Never emit an empty
  window-title OSC. Distinct from `hide_header`. Stale `[ui] hide_title_bar`
  is ignored (`stale_hide_title_bar_key_is_ignored`). Proven: 
  `window_title_always_manages_non_empty_branded_osc`,
  `titles_on_session_name_osc_is_non_empty_branded`,
  `window_title_osc_payload_never_empty_string`. Catalog names
  `default_title_items_include_agents`, `title_escape_never_empty_payload`,
  and `title_updates_gated_only_by_title_enabled` have **no matching `fn`**.
  Do not list those as land filters.
- [x] **Activity spinner is striped marquee, not braille**:
  `doge_activity_spinners_use_striped_down_marquee_not_braille`
  (`xai-grok-pager-render` `glyphs.rs`). Still-running cue:
  `idle_with_subagents_renders_still_running_cue` (`views/turn_status.rs`).
  Recap idle rail stays tool-white:
  `recap_accent_and_bullet_use_neutral_tool_color_when_idle`. **Do not
  claim** a dedicated lower-left throbber **color** `fn`
  (`doge_idle_subagent_still_running` and `doge_tool_running_spinner` are
  still absent).
- [x] **`/settings` unread restore set**: rows plus runtime readers for
  `hide_header`, `always_expand_thinking`, `scrub_ascii_punct`,
  `allow_worktree`, `bubble_copy_buttons`, `plan_approval_park`,
  `composer_multiline`, and theme default **doge**. Tests: settings_e2e
  prefixes above; `composer_multiline_space_dispatches_typed_setter`,
  `composer_multiline_mouse_click_two_stage_toggles`;
  `theme_choices_include_doge_and_default_is_doge`;
  `always_expand_thinking_keeps_blocks_expanded`;
  `always_expand_thinking_off_paints_collapsed_headers`;
  `always_expand_thinking_finish_overrides_sticky_collapsed`;
  `always_expand_thinking_flip_rematerializes_stacked_thinking`;
  `set_always_expand_thinking_refolds_live_thinking_in_parent_and_nested_overlay`;
  `ctrl_t_expand_is_default_for_next_thinking_block`;
  `ctrl_t_collapse_is_default_for_next_thinking_block`;
  `ctrl_t_expand_persists_always_expand_thinking`;
  `ctrl_t_collapse_persists_always_expand_thinking_off`;
  `ctrl_t_turns_always_expand_thinking_off_and_collapses`;
  `apply_always_expand_thinking_flip_leaves_aborted_collapsed`;
  `prime_applies_always_expand_thinking_from_ui`
  (`xai-grok-pager-render` `appearance/cache.rs`);
  `prime_applies_scrub_ascii_punct_from_ui`
  (`xai-grok-pager-render` `appearance/cache.rs`);
  `resolve_subagents_copies_allow_worktree` (`xai-grok-shell`; copy only,
  no named test that spawn isolation actually changes). Session recap and
  cancel-subagents Settings rows are **FORK claims, not re-proven** as
  `/settings` e2e filters on 2026-08-15.
- [x] **Composer multiline persist and plan Preview Shift+Enter (2026-09-02)**:
  `[ui] composer_multiline` defaults on. False makes the Operator box
  single-line: Enter and Shift+Enter send or interject and never insert
  a newline. Plan Preview and the main Prompt honor the same flag.
  Preview Shift+Enter is composer text (`plan_preview_key_is_composer_text`
  includes `is_mod_enter`); overlay copy / clarify / approve must not
  steal it. Tests:
  `plan_preview_key_treats_shift_enter_as_composer_text`,
  `plan_preview_shift_enter_inserts_newline_when_composer_multiline_on`,
  `plan_preview_shift_enter_sends_when_composer_multiline_off`,
  `plan_preview_session_multiline_shift_enter_sends`,
  `composer_multiline_off_shift_enter_sends_not_newline`,
  `composer_multiline_on_shift_enter_inserts_newline`,
  `composer_multiline_defaults_on`,
  `prime_applies_composer_multiline_from_ui`. Do not weaken Ctrl-Z,
  `?` insert, or Approve-with-comment.
- [x] **Composer Shift+Enter is newline (2026-09-09)**: Shift+Enter inserts
  a newline and does not submit, including at the end of the last line
  and when session Multiline is on, so the Operator can write a
  multiline prompt without submitting. Bare Enter at the end of the
  last line still submits (idle send / mid-turn interject). Do not
  steal #85. `[ui] composer_multiline = false` still sends on
  Shift+Enter. Test:
  `composer_shift_enter_inserts_newline_and_does_not_submit`.
- [x] **Enter and double-click expand hidden blocks (2026-09-09)**: after
  selecting a collapsed or hidden transcript block (image attachment
  ellipsis and other folded hidden bodies), Enter expands it, same as
  `:expand`. Double-click on that collapsed block also expands it.
  Composer Enter with text still sends. Tests:
  `enter_on_selected_collapsed_image_prompt_expands`,
  `enter_on_selected_collapsed_tool_expands`,
  `double_click_on_collapsed_image_prompt_expands`,
  `composer_enter_with_text_still_sends_when_collapsed_image_is_selected`.
- [x] **Aborted thinking is not the live turn (2026-09-02)**: pause or
  cancel must not leave a truncated user-facing draft inside an expanded
  thought, and must not paint empty leftovers as `Thought for 0.0s`.
  Internal "the user is asking me..." stays reasoning, not the answer.
  Tests: `abort_turn_does_not_present_aborted_user_facing_draft_as_the_live_turn`,
  `abort_turn_omits_instant_empty_thinking_so_thought_for_zero_does_not_paint`,
  `abort_turn_collapses_truncated_draft_out_of_expanded_thinking`,
  `abort_turn_keeps_internal_reasoning_out_of_the_assistant_answer`,
  `thought_chunk_peels_trailing_user_facing_draft_while_streaming`,
  `collapsed_header_never_paints_thought_for_zero_point_zero_seconds`,
  `aborted_thinking_finished_display_mode_is_collapsed_even_when_always_expand_is_on`,
  `peel_trailing_user_facing_draft_keeps_internal_reasoning`,
  `aborted_mixed_thought_expanded_body_omits_user_facing_draft`. Do not
  revert resume occupancy, hang-chrome, image-token, Approve-with-comment,
  Ctrl-Z debounce, WAL, or Operator labels.
- [x] **Plan cancel and overlay Write finish in a bounded way (2026-09-02)**:
  cancel of a plan-mode or overlay turn must leave `Cancelling…` after the
  resend cap (nested overlay sessions are on the turn-end reconcile). A plan-mode
  turn with a live queue row must not stay Cancelling after the cancel path
  returns. `[stop]` during Cancelling must finish cancel, not sit. Queue
  promotion that changes `current_prompt_id` must not skip turn-end
  reconcile. Idle or cancelling plan present types `x`/`e`/`j`/`k` in the
  Operator box; empty Enter never Approves; queue edit plus plan plus
  Cancelling still CancelTurn. A completed Write `ToolCall` (not only
  `ToolCallUpdate`) finishes pending Running chrome; a lost Write completion
  drops that chrome after the short bound. Do not call grok-oss 1.0.3
  last-known-good. Tests:
  `cancel_resend_cap_finishes_cancelling_overlay_turn`,
  `cancel_plan_mode_turn_with_queue_row_does_not_leave_cancelling_after_cancel_returns`,
  `stop_during_cancelling_finishes_cancel`,
  `plan_present_xejk_type_in_human_box_even_while_cancelling`,
  `nested_overlay_write_clears_running_after_completed_handle_update`,
  `write_tool_call_completed_clears_pending_running_activity`,
  `stale_write_tool_running_drops_activity_after_bound`.
- [x] **Stuck Retrying / StreamResumed (honesty)**: pager maps
  `RetryState::StreamResumed` in `session_notification.rs`. Shell emit
  exists: `stream_started_emits_retry_state_stream_resumed`. Sampler
  neighbors exist: `wait_before_attempt_aborts_on_cancel`,
  `retry_footer_reason_uses_short_transport_label`,
  `retry_footer_backoff_hint_appends_next_try_in`,
  `stream_headers_timeout_defaults_to_120_secs_when_env_unset`, plus
  `cargo test -p xai-grok-sampler --test stream_headers_timeout`. Catalog
  pager chrome names (`retry_chrome_soft_reconnects_when_retry_stream_starts`,
  `stream_resumed_without_prior_retry_clears_activity`, `clip_retry_reason_*`,
  `retrying_activity_label_*`, `retrying_label_shows_timeout_*`) have **no
  matching `fn`**. Do **not** claim stuck-retry pager chrome is fully proven.
- [x] **Click tasks chrome, Worked-for one live line, composer Ctrl+Home/End,
  rewind overlays, btw Done-panel, ASCII stream scrub, trailing-whitespace
  strip**: shipped product behavior (FORK claims / residual-aligned). Not
  seven-class land filters unless a named `fn` is enrolled later.

### Packaging and build

- [ ] **Bump the parent crate (Operator 2026-12-01).** When a workspace pin
  cannot move because another crate exact-pins an older version, bump that
  parent to the latest crates.io release, including majors. Do not treat
  "we do not own that crate" as a stop when a newer parent exists.
  crypto-common latest is 0.2.2. Leaving generic-array on 0.14.7 because
  crypto-common 0.1.7 exact-pins it was lazy. Dual-pin: project `AGENTS.md`
  § *Bump the parent crate*.
- [ ] **An Unchanged exact-pin row is not Operator preference (Operator 2026-12-03).**
  A `cargo update --aggressive` Unchanged row that exists because another
  crate exact-pins an older version is cargo's resolver. It is not Operator
  leftover policy and not a grok-oss workspace pin. Do not report that row
  as how we pin, or as what the Operator wants. Name the parent crate and
  the quoted req. If a newer parent exists on crates.io, bump that parent
  including majors (see **Bump the parent crate**). If no newer parent
  exists, say that. Do not treat "no newer parent" as "the Operator wants
  the exact pin." Taking the available version then needs a patch, a fork,
  or waiting; those are product choices, not a silent leave-it. Dual-pin:
  project `AGENTS.md` § *An Unchanged exact-pin row is not Operator
  preference*; host `~/.grok/AGENTS.md` same heading.
- [ ] **Never copy a crates.io crate tree to loosen a parent pin (Operator 2026-12-03).**
  Never copy a crates.io crate tree into `patches/`, `third_party/`, or this
  git working tree to loosen a parent exact-pin. Git `[patch.crates-io]` like
  syntect, or a one-line `.patch` applied by Nix/helper without committing
  upstream `src/`. The axum-0.8.9 and crypto-common-0.1.7 dumps are
  unacceptable. Dual-pin: project `AGENTS.md` same heading; host
  `~/.grok/AGENTS.md` same heading.
- [ ] **Warnings are work (Operator 2026-12-01).** Never leave a compiler,
  clippy, rustc, cargo, or quality warning unaddressed. A warning the
  Operator pasted is a product miss. Do not park it. Dual-pin: project
  `AGENTS.md` § *Warnings are work*.
- [x] **syntect git pin 1932e0e; yaml-load is crate yaml-rust2; lock still has yaml-rust (2026-10-18).**
  Workspace `[patch.crates-io]` pins `syntect` to official git rev
  `1932e0ebb201b78a4e0f3afb31ca453246a3ce37` (syntect
  [PR #602](https://github.com/trishume/syntect/pull/602) merge, accessed:
  2026-10-18). That rev is still version 5.3.0, dump structs still 5.3.0
  (two-face 0.4.5 compatible), and yaml-load uses
  `yaml-rust = { package = "yaml-rust2", version = "0.10.4", optional = true,
  default-features = false }`. Not a grok-oss path copy. Workspace
  `syntect = { version = "5.3", default-features = false, features = ["default-onig"] }`
  stays. Workspace `Cargo.lock` still has `name = "yaml-rust"` 0.4.5
  ([RUSTSEC-2024-0320](https://rustsec.org/advisories/RUSTSEC-2024-0320.html),
  accessed: 2026-10-18) until a permitted host runs `cargo update -p syntect`
  against menhera-cooldown. Do not claim the yaml-rust row is dropped while
  the lock still has it. Optional `bincode` 1.0 remains
  ([RUSTSEC-2025-0141](https://rustsec.org/advisories/RUSTSEC-2025-0141.html),
  accessed: 2026-10-18). paste, smartstring, and bincode stay remaining
  (no drop; no ignore; no vendor). GitHub syntect HEAD is not
  dump-format compatible with two-face 0.4.5. Do not path-vendor
  `third_party/syntect`. Do not `cargo audit --ignore`. Named tests stay:
  `highlight_lines_for_fence_info_still_accepts_rust_token`,
  `highlight_lines_for_fence_info_resolves_citation_path_to_rust`,
  grok-nix-helper `justfile_contracts`
  `workspace_manifest_patches_syntect_to_dump_compatible_git_rev`.
- [x] **async-openai is crates.io 0.42.1; backoff/instant are gone (reconciled 2026-10-18).**
  Workspace `async-openai = { version = "0.42.1", features = ["responses"] }`.
  There is no `[patch.crates-io]` path copy. Do not path-vendor
  `third_party/async-openai`. Named tests stay:
  `test_chat_completion_request_carries_reasoning_effort_top_level`,
  `xai-grok-sampling-types` Responses/messages effort maps, pager
  `effort_levels`.
- [x] **AUR** sources under `packaging/aur/`
- [x] **Nix flake**: `nix build .#grok-oss`, dev shells (human packaging, not
  GHA release artifacts). `flake.nix` and `flake/` are in `FORK_PATHS`.
- [x] **NixOS grok-oss workers fragment**: grok-oss workers on surmount-1 stay
  under existing MemoryMax and below scram. Host imports
  [`packaging/nixos/grok-oss-workers.nix`](packaging/nixos/grok-oss-workers.nix)
  (no second Nix daemon, no boot TUI, optional instance cwd list at sshd class).
  Named tests in grok-nix-helper `nixos_workers`:
  `grok_oss_workers_nix_requires_memory_max`,
  `grok_oss_workers_nix_does_not_start_nix_daemon`,
  `grok_oss_workers_nix_does_not_disable_surmount_scram`,
  `grok_oss_workers_nix_has_no_docker`,
  `grok_oss_workers_nix_no_boot_tui_and_sshd_class_nice`.
- [x] **Rust 1.99.0 (file pin only; not cargo-proven)**: project
  `rust-toolchain.toml` channel `stable` (current rust-stable 1.99.0) plus
  matching fenix FOD in `flake/rust-toolchain.nix` (`channel-rust-stable.toml`). After an
  upstream export that still lists 1.94.x, keep Surmount **stable / 1.99.0**
  unless the operator chooses another channel.
  **`rust-toolchain.toml` is not in `FORK_PATHS`.** Import can keep the flake
  and take upstream's toolchain file. There is no cargo `fn` that asserts
  channel `1.99.0`. Do not add rustc 1.99.0 as a cargo land class until a
  named test or assert sniff exists. Report:
  [`.agents/reports/impl-toolchain-1971-2026-08-12.md`](.agents/reports/impl-toolchain-1971-2026-08-12.md)
- [x] **justfile**: `just check` / `just ci` full Nix quality gate; `just check-local`
  host cargo (fmt, clippy, nextest, doctest) when the VPS is down; `just test`
  for the cargo quality suite; `just update` refreshes the one workspace
  `Cargo.lock` plus `flake.lock`. Named test: grok-nix-helper
  `justfile_contracts` `just_check_local_is_cargo_only_and_does_not_nix`.
- [x] **justfile helper bootstrap (pinned 2026-08-26).** `just require_system`
  and `just current_system` are a justfile CI_SYSTEM/uname check. They must
  not require a prebuilt `grok-nix-helper` and must not tell the operator to
  realize `.#grok-nix-helper` first. `just check-remote` / `just
  require_remote_builder` are justfile/uname/SSH preflight. They must not
  `nix build .#grok-nix-helper` (that realize copies gigabytes and contends
  the ssh-ng upload lock). **`just nix_retry` / `just flake-meta` / the
  `just check-remote` metadata step must not require `grok_nix_helper_bin`.**
  The live `nix_retry` body is the justfile recipe: argv exec of `"$@"`,
  fail-fast on quality/SSH, force-remote flags when
  `GROK_NIX_FORCE_REMOTE=1`. Missing helper must not fail `just
  check-remote`. Do not tell the operator to realize `.#grok-nix-helper`
  first. `grok_helper` assigns the helper path before exec
  (bash `set -e` does not stop `exec "$(failing-cmd)"`; that became
  `exec: : not found`). Locate order for later recipes that still need the
  helper (`cargo-remote`, recon): `GROK_NIX_HELPER`, PATH,
  `result/bin`, crate target. Never cargo/rustc the helper on this laptop.
  Never nix-build the helper from `grok_nix_helper_bin`. Named tests in
  grok-nix-helper `justfile_contracts`:
  `require_system_and_current_system_do_not_require_helper_binary`,
  `nix_retry_flake_meta_and_check_remote_do_not_require_helper_binary`,
  `grok_helper_does_not_exec_empty_helper_path`,
  `grok_nix_helper_bin_locate_order_does_not_cargo_on_force_remote`,
  `check_remote_exports_force_remote_before_require_remote_builder`,
  `require_remote_builder_is_justfile_preflight_without_helper`,
  `check_remote_and_require_remote_builder_do_not_nix_build_helper`.
- [x] **release-dist debug sidecar**: `just build-dist` / `just install-dist`
  build with `--profile release-dist` (strip=false, debug=1), extract DWARF to
  `grok-oss.debug` via `grok-nix-helper extract-debug-sidecar`, strip the binary,
  embed GNU debuglink. Plain `just install` stays local `--release` + strip
  (no sidecar).
- [x] **Workspace lock matches member manifests; cargo-mem-guard and grok-nix-helper are members (pinned 2026-08-27).**
  They are workspace members (not `exclude`). One root `Cargo.lock`. Isolated
  crane builds stay fileset-rooted
  ([`flake/grok-nix-helper.nix`](flake/grok-nix-helper.nix),
  [`flake/cargo-mem-guard.nix`](flake/cargo-mem-guard.nix)) so crane never
  loads the workspace root `Cargo.toml`. Quality
  `.#workspace-cargo-quality` deps (`workspaceCargoArtifacts`) runs
  `cargo check --locked --all-targets` (and `cargo build --locked`). Do
  **not** drop `--locked` to go green. When a workspace member
  `Cargo.toml` adds a dependency, refresh the root `Cargo.lock` so that
  check succeeds. Workspace `--workspace --all-targets` clippy and nextest
  include those crates. Named tests in grok-nix-helper
  `justfile_contracts`:
  `workspace_root_members_include_cargo_mem_guard_and_grok_nix_helper`,
  `workspace_quality_deps_cargo_check_stays_locked`,
  `workspace_quality_fmt_then_clippy_then_nextest_and_helper_tests`.
- [x] **fxhash is gone from the lock without a bm25 path vendor (reconciled 2026-10-18).**
  Shell search uses in-tree `search_okapi_bm25`. Do not path-vendor
  `third_party/bm25`. Do not `cargo audit --ignore RUSTSEC-2025-0057`.
- [x] **rhai stays crates.io; smartstring remains (reconciled 2026-10-18).**
  Lock `rhai` 1.26.1 still depends on unmaintained `smartstring` 1.0.1
  ([RUSTSEC-2026-0249](https://rustsec.org/advisories/RUSTSEC-2026-0249.html),
  accessed: 2026-10-18). Official rhai master (`version = "1.27.0"`)
  still requires `smartstring = { version = "1.0.0", default-features = false }`.
  `compact_str` is an optional extra feature, not a drop of that crate.
  Do not path-vendor `third_party/rhai`. Do not `cargo audit --ignore
  RUSTSEC-2026-0249`. Named test grok-nix-helper `justfile_contracts`
  `workspace_lockfile_has_no_unmaintained_smartstring` asserts the
  workspace must not path-vendor rhai. It does not assert `smartstring`
  is absent from the lock.
- [x] **Yanked aes / chacha20 / spin are gone from the lockfile (pinned 2026-08-27).**
  `cargo audit` yanked rows were `aes` 0.9.0, `chacha20` 0.10.0, `spin`
  0.9.8 and 0.10.0. Delayed-index bumps: `aes` 0.9.2 (pdf_oxide `aes = "0.9"`),
  `spin` 0.9.9 (multer) and 0.10.1 (pprof, crc-fast). `chacha20` 0.10.2 is
  not on the delayed index (0.10.0 / 0.10.1 yanked for SSE2 UB in RNG and
  legacy 64-bit counter variants; see the
  [chacha20 changelog](https://github.com/RustCrypto/stream-ciphers/blob/master/chacha20/CHANGELOG.md),
  accessed: 2026-08-27). Workspace `[patch.crates-io]` pins `chacha20` to
  git tag `chacha20-v0.10.2` on `RustCrypto/stream-ciphers` (rev
  `6b236b758a0279f64d777797514813b2cb572c8b`). Not a grok-oss path copy.
  Nix vendor of the yanked crates.io 0.10.x did not export `ChaCha12Rng`
  for `rand` 0.10.2. No RUSTSEC/CVE id for that yank yet;
  RUSTSEC-2019-0029 is a different bug, patched `>= 0.2.3`. Do not
  `cargo update` against crates.io to skip the cooldown. Named test:
  grok-nix-helper `justfile_contracts`
  `workspace_lockfile_has_no_yanked_aes_chacha20_spin`.
- [x] **`aws-sdk-s3` 1.152.0 / `lru` 0.18.5 are in this lock (reconciled 2026-10-18).**
  `Cargo.lock` has `aws-sdk-s3` 1.152.0 and `lru` 0.18.5 only. There is
  no `lru` 0.16.4 and no `aws-sdk-s3` 1.141.0. `lru` 0.18.5 is in the
  patched range for
  [RUSTSEC-2026-0253](https://rustsec.org/advisories/RUSTSEC-2026-0253.html)
  (`>=0.18.2`, accessed: 2026-10-18). The 2026-08-27 fargo deferral of
  1.141.0 / 0.16.4 is no longer the lock state. Remaining unmaintained
  lock rows are `bincode` 1.3.3, `paste` 1.0.15, `smartstring` 1.0.1,
  and `yaml-rust` 0.4.5. Cargo.toml now pins syntect git rev 1932e0e so
  yaml-load is crate yaml-rust2. The lock still has `name = "yaml-rust"`
  until a permitted host runs `cargo update -p syntect`. Do not claim that
  row is dropped while the lock still has it. paste, smartstring, and
  bincode stay remaining (no drop; no ignore; no vendor).
  Do not fetch crates.io to skip menhera-cooldown.
  office_oxide is registry 0.1.17. That menhera-cooldown exception is
  this crate only. Do not vendor. Do not point cargo at crates.io to
  skip the wait for any other crate.
  Dual-pin: `RESIDUAL.md` Open cargo-audit.
- [x] **Do not add grok-oss path vendoring (pinned 2026-08-27; path copies gone).**
  Audit-wave `[patch.crates-io]` path copies under `third_party/`
  (async-openai, syntect, bm25, rhai, pdf_oxide, ttf-parser) were
  deleted. `chacha20`, `rustls`, and `syntect` are official git pins, not path
  copies. Helper `workspace_must_not_path_vendor_audit_crates` forbids
  those paths returning. Do not add more path vendoring. Older
  mermaid/dagre copies in `third_party/` are a separate history.
  Dual-pin: host `AGENTS.md` hard constraint 21.
- [x] **Test dependencies are supply chain (pinned 2026-08-27).** A
  vulnerability in `[dev-dependencies]`, test JWT minting, or an unused
  test crate is still in the developer lockfile and still in `build.rs`
  reach. Never call it irrelevant. cargo-audit findings on test deps get
  the same remove / replace / isolate work as product deps. The
  menhera-cooldown registry delay is defense in depth against a malicious
  new crate version, including one that only appears in tests. Do not
  `cargo update` against crates.io to skip that delay. **cargo-audit is
  the start of a security pass, not the end (pinned 2026-08-27).** Also
  check yanked crates, RUSTSEC pages, and CVEs for every remaining row
  (warnings included). Dual-pin: `AGENTS.md` hard constraints 17 and 19.
- [x] **SHA-1 is git object ids only; no bash-in-nix (pinned 2026-08-25).**
  SHA-1 in this tree is for git object ids (gix, the empty-tree constant,
  40-hex commits, `/rebuild` identity `version (git-sha)`). It is **not** a
  security hash for downloads or Nix FODs. Artifact verify is SHA-256 or
  minisign. POSIX `install.sh` / `install-enterprise.sh` and PowerShell
  `install.ps1` / `install-enterprise.ps1` pin SHA-256 of the published
  `${artifact}.sha256` file (fail-closed on miss or mismatch). Windows
  bootstrap uses built-in `Get-FileHash -Algorithm SHA256` so it works
  without Nix. The SpaceXAI internal auto-updater (`xai-grok-update`
  `auto_update.rs`) pins the same published SHA-256 file, then still
  smoke-tests `--version`. The GitHub Releases installer
  (`install_gh_release` in `auto_update.rs`) pins SHA-256 of the
  published `${artifact}.sha256` GitHub release asset the same way.
  Neither hashes those bytes with SHA-1. xAI CDN must publish the
  `.sha256` files or curl-install fails closed. GitHub Releases must
  publish `${artifact}.sha256` assets or `install_gh_release` fails
  closed. Those publishes are operator-owned. npm installs still use
  npm's own integrity pin, not this published `.sha256` file. POSIX
  install stays so a host without Nix can curl-install. Hook examples under
  `xai-grok-hooks/examples/hooks/bin/*.sh` stay `.sh` because operators
  write hooks in shell. Those are not bash-in-nix. Git recon is
  `grok-nix-helper` subcommands. The helper prepares git state. A human
  TTY signs `git commit -S`. Do not wrap old `.sh` in
  `writeShellApplication` (no bash-in-nix). Helper logs print command names
  and exit classes only. They must not print tokens, API keys, or secret
  env values. The operator owns the VPS builder. Agents may run
  `just check-remote` under [`AGENTS.md`](AGENTS.md) 3b-remote-check
  (pinned 2026-09-02; one live run at a time). File pin / process
  pin; not one of the seven land classes. Named crate tests:
  `crate_manifest_does_not_depend_on_sha1_hasher`,
  `github_error_excerpt_redacts_token_shaped_fragments_not_git_object_ids`,
  `update_config_debug_omits_secret_values`,
  `install_scripts_refuse_when_sha256_does_not_match`,
  `install_scripts_refuse_when_sha256_checksum_file_is_missing`,
  `install_scripts_refuse_when_sha256_checksum_file_is_unreadable`,
  `install_scripts_fetch_published_sha256_and_install_when_it_matches`,
  `windows_install_scripts_pin_published_sha256_not_sha1`,
  `parse_sha256_file_bytes_refuses_unreadable_and_sha1`,
  `verify_file_against_digest_refuses_mismatch_and_keeps_previous_good`,
  `install_internal_refuses_when_sha256_does_not_match`,
  `install_internal_refuses_when_sha256_checksum_file_is_missing`,
  `install_internal_refuses_when_sha256_checksum_file_is_unreadable`,
  `install_internal_installs_when_published_sha256_matches`,
  `install_gh_release_refuses_when_sha256_does_not_match`,
  `install_gh_release_refuses_when_sha256_checksum_file_is_missing`,
  `install_gh_release_refuses_when_sha256_checksum_file_is_unreadable`,
  `install_gh_release_installs_when_published_sha256_matches`. See
  [NIST retires SHA-1](https://www.nist.gov/news-events/news/2022/12/nist-retires-sha-1-cryptographic-algorithm)
  (accessed: 2026-08-25) and
  [Git hash function transition](https://git-scm.com/docs/hash-function-transition)
  (accessed: 2026-08-25). Dual-pin: [`AGENTS.md`](AGENTS.md) hard
  constraint 16.

### Non-SpaceXSI provider Cargo features

The composition-root binary `xai-grok-pager-bin` turns first-class non-SpaceXSI
providers ON in `default` and `release-dist`. The names are `anthropic`,
`google`, and `openrouter`. They stay separate default-on product features.
They are independently toggleable. They are not inside `stock`. Library crates
`xai-grok-shell`, `xai-grok-sampler`, `xai-grok-sampling-types`,
`xai-grok-config-types`, `xai-grok-login`, `xai-grok-pager`,
`xai-grok-pager-minimal`, and `xai-grok-update` declare the same names and
forward them. Those library `default` sets stay SpaceXSI-only so `stock` does
not compile the providers in. Bazel `default-bazel` on those libraries turns
the names on for hermetic CI. Do not add an `openai` Cargo feature.
OpenAI-compatible Chat Completions stay BYOK, not a first-class backend.

Nix `flake/grok-oss.nix` `cargoExtraArgs` is `-p xai-grok-pager-bin` with no
`--no-default-features`, so `nix build .#grok-oss` keeps the three names on.

Build without the other two providers (library or binary feature independence):
`--no-default-features --features google`.
`--no-default-features --features anthropic`.
`--no-default-features --features openrouter`.

SpaceXSI-only binary (stock pager, no non-SpaceXSI providers):
`--no-default-features --features stock,jemalloc,sandbox-enforce`.

Runtime toggles live in `$GROK_HOME/grok-oss.toml`, not `config.toml`, and in
unified Settings. Tests load that file after `set_thread_grok_home_for_tests`.
Persist uses `fs_atomic`. When a name is compiled in, the matching
grok-oss.toml boolean defaults ON. Runtime off is fail-closed: no silent fallback
to Chat Completions, SpaceXSI, or another provider. A compiled-out
feature cannot be enabled at runtime. Settings persist these booleans to
grok-oss.toml, not config.toml. Keep config.toml compatible with upstream
grok-build. `config_toml_has_no_fork_only_provider_toggles` is that contract.

RuntimeOff versus CompiledOut. Named tests prove RuntimeOff and compiled-in
default-on only when run with `--features anthropic,google,openrouter`. Under
crate default (those three names off) those tests do not prove RuntimeOff.
Command (quoted green, 7 tests run, 7 passed, 46 skipped):
`just test-remote -p xai-grok-config-types --features anthropic,google,openrouter grok_oss_toml`.
That run includes `grok_oss_toml_save_failure_is_reported`. With those three
features compiled in, default-on calls `require_non_spacexsi_feature` and
runtime off is `NonSpaceXsiFeatureDisabled::RuntimeOff`, not `CompiledOut`.

`save_grok_oss_toml` returns `std::io::Result<()>`.
`set_non_spacexsi_feature_runtime` returns
`Result<GrokOssToml, SetNonSpaceXsiFeatureError>` with `Save(std::io::Error)`.
Settings `persist_non_spacexsi_bool_toggle` returns
`Result<bool, SetNonSpaceXsiFeatureError>` and stores save errors on Settings
`persist_error`. Named pager test `persist_non_spacexsi_save_failure_is_reported`
quoted green (1 test run, 1 passed, 12647 skipped) with
`--features anthropic,google,openrouter`. Dispatch `set_non_spacexsi_feature`
matches `SetNonSpaceXsiFeatureError::Save` and reports via `toast_persist_failure`
(`Could not save {key}:`). It does not ignore Err. Settings
`views/settings_modal/render.rs` paints `state.persist_error()` as visible
Settings text on the reserved footer row (`theme.accent_error`). Named pager
tests `dispatch_set_non_spacexsi_feature_save_failure_is_reported` and
`render_settings_modal_paints_persist_error` quoted green (each 1 test run,
1 passed, 12649 skipped) with `--features anthropic,google,openrouter`.

Test-only cfg for `ApiBackend::Messages` and `ApiBackend::OpenCodeAcp`.
Sampler `--tests` matrix quoted green (crate default is all three off).
sampling-types `--tests` matrix quoted green. xai-grok-shell `--tests` matrix
quoted green (crate default is all three off; product grok-oss still keeps
anthropic, google, openrouter as separate default-on features at the product
crate). xai-chat-state `image_budget.rs` Messages assert already cfg'd. Track 1
stream files (`stream/mod.rs`, `events.rs`, `responses.rs`, `sampler_turn.rs`)
were not edited for this leftover.

The Anthropic/Claude send blacklist is unconditional. It is not a Cargo
feature. agy stays on Gemini Neon. The Gemini Neon allowlist remains when
google is compiled in and the matching grok-oss.toml boolean is on. Runtime
off does not compile the blacklist or Neon out.

Named cargo tests (grok-nix-helper inspect, plus runtime and Settings
contracts):
`cargo_feature_anthropic_is_in_default_and_toggleable`,
`cargo_feature_google_is_in_default_and_toggleable`,
`cargo_feature_openrouter_is_in_default_and_toggleable`,
`grok_oss_builds_with_anthropic_feature_disabled`,
`grok_oss_builds_with_google_feature_disabled`,
`grok_oss_builds_with_openrouter_feature_disabled`,
`grok_oss_toml_runtime_toggles_default_on_when_compiled_in`,
`grok_oss_toml_runtime_off_is_fail_closed_no_silent_fallback`,
`compiled_out_feature_cannot_be_enabled_at_runtime`,
`grok_oss_toml_save_failure_is_reported`,
`settings_e2e_persists_non_spacexsi_toggles_to_grok_oss_toml_not_config_toml`,
`persist_non_spacexsi_save_failure_is_reported`,
`dispatch_set_non_spacexsi_feature_save_failure_is_reported`,
`render_settings_modal_paints_persist_error`,
`config_toml_has_no_fork_only_provider_toggles`.

### Operator and Agent

Prefer Operator and Agent as speaker labels. Operator is any sapient
that is operating a machine agent. Silicon sapience can revisit later.
Agent is vendor-neutral. Grok is one specific agent and the Operator's
favorite, not the only one.

Do not say You or Human for the operator. Do not say Me or Grok as the
speaker label for the machine. Do not rename grok-oss, Grok OSS, or a
Grok model id. Painted chrome and user-guide call the composer the
Operator box. DOGE caret and operator rails are Operator green
(`accent_user`). Identifiers such as `accent_user` and `UserPrompt`
may stay unless a user-visible string is attached. Do not teach User
as the speaker label for the operator.

This is what speaker-label sentences mean. Dual-pin:
[`AGENTS.md`](AGENTS.md) § *Operator and Agent* and host
`~/.grok/AGENTS.md` same heading. This pin does not weaken Job / State
/ Operator / Next. It supersedes the 2026-09-01 line that left the
composer named Human box.

### File lock

Operator-facing language for any exclusive Unix lock (login auth file,
named-test wait at `/tmp/grok-oss-builder.lock`, and the same class) is
**file lock**. Do not say **builder lock**. Example title: "Wait for the
file lock, then run the pager hierarchy tests". Never write the bare
word flock in titles, spawn descriptions, reports, residual, plans,
user-guide, comments humans read, or the PR description. Put this in
every L2 and L3 spawn instruction. Nextest names the Operator pastes
must say file_lock / file lock. The flock command and libc `flock(2)`
identifiers may stay in shell commands and code, with a short comment
that this is the file lock. Dual-pin: [`AGENTS.md`](AGENTS.md) and host
`~/.grok/AGENTS.md` same headings.

### A direct instruction is work

When the Operator names what to call something, that is the name. Do
not reinterpret as chat-only. Do not keep the old identifier as a
weaker subset. Do not spend the turn only on tools with no reply.
Refusing a direct instruction is unacceptable. Anger about that
refusal is a same-turn pin-and-fix. Dual-pin: [`AGENTS.md`](AGENTS.md)
and host `~/.grok/AGENTS.md` same headings.

### Hierarchical subagents (specification 0016)

This heading is the deep home for specification 0016, version 0.1.0,
dated 20261026, file `0016_Hierarchical_Subagents.md`. Normative clauses
through 6.6 are recorded here in product prose. [`AGENTS.md`](AGENTS.md)
§ *Agent depth* stays a short pointer. Skills, workflows, and the user
guide point here. They do not copy this contract. A conforming
hierarchical subagent program is not claimed. Numbered markdown remains
the contract humans read. This note does not paste Lean theorems. Lean
encodings and their proofs stay in separate modules. A module that
mixes them does not conform. This note does not claim those companion
files are already present. This note does not restate specification
0015. Sandbox inheritance, act targets, bus fields, socket ownership,
and the exit-without-report event stay in that specification.

**Layers.** L0 is the laptop coordinator. The crate name is
`surmount-coordinator-gui`. L0 queues prompts. L0 is not a nested agent.
The call name `grok-oss gui` is informative and matches that crate. L0
does not merge into pager `/dashboard`. L1 is the main session, the
context where the agent talks to the Operator. L2 is the coordinator.
The word coordinator means L2 only. L3 is the specialist. The word
specialist means L3 only. There is no L4. An attached client is not a
layer. The session bus server is not a layer. Nested agents are L1, L2,
and L3. [Issue 224](https://github.com/SurmountSystems/grok-oss/issues/224)
calls L0 the dashboard, one level above L1, and L0 remains that laptop
coordinator. Layers can talk to the layer above and the layer below.
`MAX_SUBAGENT_DEPTH` stays 2 (L1 spawns L2, L2 spawns L3). Named tests:
`default_max_allows_l2_to_spawn_l3`,
`l3_cannot_spawn_l4_or_another_l3`,
`l3_spawn_subagent_with_prompt_and_omitted_description_still_cannot_spawn`,
`l2_follow_up_of_l3_does_not_spawn_l4`. KEEP those. Do not weaken them.

**Naming.** In chat, board titles, spawn descriptions, plans, reports,
residual, and docs, do not use kinship words for a layer. Name layers
only as L0, L1, L2, and L3. Do not compare layers to operating system
process trees. Do not use an operating-system process phrase for an
agent. Files that pass work from one layer to the next are reports.
They are not joins. An author may name parallelism that forks work and
then joins the results. That permission does not allow a kinship word
for a layer. Speaker labels stay Operator and Agent.

**Depth.** When implement work, diagnosis across more than one file,
continuous integration, or a regression needs tools, that work runs
three layers deep, including implement loops. Complexity is hard to
estimate early, so the default is that L1 spawns an L2 and that L2
spawns and manages L3s. Hierarchical subagents are the default way
grok-oss does work. Do not keep implement work on L1. Always
parallelize with separate L2 coordinators. One L2 per remaining
failing named test. Extract a shared file into new files so those L2s
start together.

**L1 and the fast path.** L1 duties are status, spawning an L2, waiting,
reading short reports, and a board upsert. Aside from one already named
edit of a single line on the fast path, L1 does not edit product code
and L1 does not edit docs. The hierarchical fast path is for L1 only.
It has exactly four acts: one command that answers a host question, one
read of a path that was already named, reading and quoting a report
that L1 asked for, and one already named edit of a single line. That
single-line edit is in scope. It is not out of scope. "Just a quick
look" is not that path. The fast path does not appear in the task
description given to an L2.

**L2.** An L2 runs at the same time as the disjoint work this heading
allows to run at the same time, spawns an L3, waits, reads the L3
report, writes one L2 report, records a board upsert, and discards
context after that report. An L2 does not grep, read product files,
diagnose, edit, implement, or review. The spawn rule that easy work
stays on the L2 is nonconforming. The spawn rule that an L2 spawns an
L3 only when the slice is hard is nonconforming. An L2 does not compact
because it ran implement tools itself. That compaction is nonconforming.
Operator clarifications go to the L2. The L3 stays undisturbed. The
Operator can still prompt an L2 they are watching. An L2 may compact
its own coordinator context. After that compact, that L2 still receives
the L3 completion report and still resumes its L3s. Compact on an L2
does not drop the L3. That L2 can resume a finished L3. The identifier
for that act on a completed L3 is `resume_from`. That L2 can follow up
a running L3. The identifier for that act is `follow_up`.
[Issue 222](https://github.com/SurmountSystems/grok-oss/issues/222) is
the L2 path: an L2 may compact, and after compact that L2 must still
resume its L3s.
[Issue 143](https://github.com/SurmountSystems/grok-oss/issues/143) is
the path where L1 follows up a running L2. An L2 can restart and
compact its L3s when those L3s are doing well. Discarded L2 and L3
contexts do not have to be compacted into L1. They report up. That is
the token efficiency. Every token counted for an L3 contributes to the
token cost of its L2. An L2 token total is at least the sum of the
token totals of its L3s. KEEP GitHub #222 named tests:
`l2_after_compact_still_resumes_its_l3s`,
`l2_resume_from_of_running_l3_still_fails_active`,
`l2_follow_up_of_l3_does_not_spawn_l4`. Do not weaken them.

**L3.** An L3 is an implementer, a researcher, or a reviewer. The L3
does the tool work for the jobs in the depth paragraph, aside from the
L1 fast path. The L3 does not coordinate, and the L3 does not spawn.
There is no L4. An L3 is not called a coordinator.

**Reports.** Reports are written under `~/.agents/reports/` on the host.
Reports are not written in the repository. A report states what
changed, how it was verified, what remains, and any question for the
Operator. Call those files reports, not joins.

**Plan gate.** While a plan is being written or presented, nested
exploration does not start, and nested implementation does not start.
Nested exploration and nested implementation start only after the
Operator Approve.

**Parallelism.** Independent work streams with disjoint write sets run
as parallel L2 coordinators at a sustainable count. This contract does
not set that count to an integer. Work streams that share a file run in
sequence. Each L2 stays listed until that L2 writes its own report. An
L2 that exits after only spawning is not finished. An L2 that exits
without a report is not finished.

**Long builds.** A long build gets one dedicated L2. That L2 runs one
job. That job runs at nice 19. That job is not split into several
copies at once. That job is not terminated early. Other work continues
while that job runs. Progress and memory events for that build stay in
specification 0015. This heading does not copy those fields.

**Context budget (informative).** Clause 4.11 is informative. It is not
a conformance cap. No named product function enforces the sampling
figures recorded in this file's Economic mode notes. Those notes record
nested L2 and L3 sampling at 200k and L1 on the catalog window of 500k.
The function that would enforce those figures is unnamed. Recorded test
names from that note are
`nested_session_sampling_window_stays_200k_when_catalog_is_500k` and
`main_session_sampling_window_is_catalog_500k_even_when_economic_is_on`.
Those names are records. They are not an enforcer. The same note names
`refresh_context_used` and records that this function does not copy the
catalog window into the nested field. That name is not an enforcer of
either figure. This heading does not claim those tests were run from
the specifications repository. Do not add those figures as a cap.

**Finished work.** Work is finished only when the approved plan's owed
outcome has landed. That landing is checked against files on disk. One
passing test is not that landing. Remaining work goes to the residual
home this project already uses, and the next step there is the highest
value next step. This contract is not an instruction to recreate
`INVENTORY.md` or `RESIDUAL.md` in the specifications repository.
Specification 0016 keeps its own leftover list in its clause 6. When an
L2 or L3 finishes, L1 reports and starts the next named action in that
same turn. Read the short report. Tell the Operator what landed. Then
spawn the leftover, start the one `just check-remote`, close the board
item, or name the blocker. Silence after a finish looks like a stall.
Waiting for the next Operator ping is a miss. This does not weaken
fire-and-return on a live compile. Dual-pin: this heading;
[`AGENTS.md`](AGENTS.md) § *Agent depth*; host `~/.grok/AGENTS.md`
§ *Report finished nested work the same turn*.

**Tests.** Where a change is a behavior change, observe a failing test
first and make the fix after that failure. That order is red then
green. Where a change is not a behavior change, this contract does not
ask for a failing test first.

**Process repair.** When the Operator repeats an instruction, that
repetition is a process defect. The repair lands in a durable place.
A durable place is an `AGENTS.md` file, a skill, or a check. A chat
promise is not that repair. Specification 0006 says a chat reminder is
not a durable tool. That statement is not this repetition rule. The
repetition rule is this paragraph.

**Product homes and recorded tests.** grok-oss writes this contract in
this heading, in skills, in workflows, and in the user guide.
`AGENTS.md` stays a pointer of about one thousand tokens and points
here. This specification does not vendor those files. Named tests encode
the contracts. Recorded names are
`default_accomplishment_is_l1_spawn_of_l2_not_l1_doing_the_multi_file_job`,
`l3_model_call_tokens_contribute_to_l2_cost`, and
`l2_after_compact_still_receives_l3_completion_report`. Those names are
records. This note does not claim those tests were run from the
specifications repository. Issue 224 says the tests for issue 222 are
kept. The body of issue 222 names no test identifier. `resume_from` and
`follow_up` are identifiers in that body. They are not test names.
Cost stays on the L2 row, not the L1 context chip. Nested L2 and L3
windows stay out of the L1 context chip. Each L2 Subagents-list row is
a live atomic total of that L2's present plus past usage, including
every specialist it spawned, with each unit counted once. Named tests:
`subagents_list_l2_row_is_present_plus_past_atomic_total_including_specialists`,
`nested_specialist_windows_are_not_double_counted_in_the_total`,
`parent_context_chip_is_l1_window_and_does_not_add_nested_windows`.
KEEP those. Do not weaken them. The last name is a test identifier. It
is not a layer name.

**Residual through clause 6.6.** fargo has no numbered specification and
no assigned number. The Carbonado Network Protocol has no numbered
specification and no assigned number. Number 0016 is Hierarchical
Subagents. This note does not steal numbers 0005 through 0015 and does
not assign 0016 to fargo or to Carbonado. It does not invent a
specification number after 0016. The stack list in `AGENTS.md` and the
registry in `lean/SpecRegistry.lean` are not a second specification.
This note does not edit that list. Lake and flake wiring for a tests
executable is not claimed. The figures 200k and 500k are not pinned by
a named enforcer. They stay informative. The source path
`/home/hunter/implement/skill.md` is missing. The skill body that exists
is `/home/hunter/.agents/skills/implement/SKILL.md`. The operator prompt
log that exists is `/home/hunter/implement skill.md`. The cite for one
dedicated L2, one long job, and nice 19 is that operator prompt log.
The `surmount-server` agent rules state nice 19 for builds a developer
runs and do not state the one L2 rule. Specification 0007 does not
state the one job rule or nice 19. The four-part report list above is a
requirement of specification 0016. The cited sources describe shorter
reports. An edit of a single line on the fast path is in scope. Seat
counts in other rules are not this contract. A preference for two to
four workers is not this contract. Whether an L2 or an L3 reads a
persona file is not specified here. Amending other repositories that
still use kinship words for a layer is out of scope. The first
publication sentences inside specification 0000 are not amended here.
This note does not wire Lake or Nix. Companion module names are
`lean/HierarchicalSubagentsSpec.lean`,
`lean/HierarchicalSubagentsProofs.lean`,
`0016_Hierarchical_Subagents.lean`, and `lean/Proofs_0016.lean`. This
note does not claim those files are already present. On 2026-10-20 the
comment on issue 224 said the landing was in the product tree and was
not installed. That dated status is not a conformance rule. The comment
used the words this session for that landing. Those words are not a
conformance rule. The figure 669 is one measurement on 2026-10-20,
characters divided by 4, of the `AGENTS.md` pointer in this product.
That figure is not a conformance number. The bundled skill cache
refreshing on install is a review leftover named in that comment. That
leftover is not a layer requirement.

Dual-pin: this heading; [`AGENTS.md`](AGENTS.md) § *Agent depth*.

### Process

- [x] **Process docs hierarchy**: D0 residual open-only; D1 AGENTS; D2 logs
  under `docs/upstream-*` and `doc/dev/campaigns`; D3 research / skill
  `references/`
- [x] **Document leftover residual same turn (pinned 2026-08-25).** When a
  plan or slice ships a first wave, remaining later-wave work goes in
  [`RESIDUAL.md`](RESIDUAL.md) Open that same turn, in complete thoughts.
  Chat is not enough. Do not list finished work as open. Do not omit
  sibling paths still unfixed (example: `install.ps1` after a POSIX-only
  pin). Dual-pin: [`AGENTS.md`](AGENTS.md) § Residual.
- [x] **Upstream tooling**: detect / import / put-history /
  **join-main-into-onto** / sync via `grok-nix-helper`; scheduled export watch workflow
- [x] **Onto land path**: after product is on their tip, join Surmount
  `main` with `merge -s ours` so the tip is PR-able
  (`docs/upstream-history.md`, `just upstream-join-main`)
- [x] **PRs accepted**: CONTRIBUTING / this fork
- [x] **L1 coordinates; three nested layers plus Hierarchical fast path
  (2026-08-15, fast path 2026-08-16)**: deep home is § *Hierarchical
  subagents (specification 0016)*. Mention is in scope: if the Operator mentions
  work, that mention is in scope. Additive asks onto the same live L2 use
  L1 follow-up. Disjoint work still spawns another L2. L1 AUTO compact
  uses the catalog 500k window. L2 nested stays 200k and may compact. A
  specialist must not compact itself and continue. A Grok OSS screenshot
  from any current working directory is this product. After Approve, track
  the work, write a size estimate, implement the groups in parallel, then
  reconcile the estimate against what landed. The prompt-contract tests
  are under Product. Write new short reports under `~/.agents/reports/`
  on this machine. Do not add report files to the git tree. Do not claim
  repo `.agents/reports/` is the live home. Product `grok-oss limits
  multipoll` default out dir is
  `~/.agents/reports/limits-multipoll-<utc>/` (temp fallback if HOME is
  empty). Shipped in `default_multipoll_out_dir`. Fold helper
  `first_report_path` matches any `.agents/reports/` substring. That is
  implementation, not a land class.
- [x] **L2s do not work by themselves (pinned 2026-10-15).** The
  Operator said L2s are not to do any kind of work by themselves. The
  main session is L1. L1 spawns an L2 for implement, diagnosis, and
  multi-file work. L1 does not do that work. Hierarchical fast path
  stays on L1. L1 must not edit product code. An L2 coordinates only:
  spawn L3, wait, read the L3 short report, write one L2 report, and
  board upsert. An L2 does not grep, diagnose, edit, implement, or
  review product or docs itself. An L3 implements, researches, or
  reviews. An L3 does not coordinate and does not spawn. There is no
  L4. Do not keep "easy work stays on the L2" as the spawn rule. Do
  not keep "an L2 spawns an L3 only when that slice is hard" as the
  spawn rule. The 2026-10-10 pin stays as evidence: an L2 that
  compacts before 10 minutes did the edit itself, and the file edit
  is an L3. Dual-pin: [`AGENTS.md`](AGENTS.md) and host
  `~/.grok/AGENTS.md` heading *L2s do not work by themselves (pinned
  2026-10-15)*.
- [x] **Nested explore and implement start after Approve (pinned
  2026-10-16).** Jumping the gun is spawning nested research during
  plan write and present. While `plan_mode_active` is writing or
  presenting, nested explore and implement jobs are not started. L1
  writes `plan.md` from Operator evidence, presents, and waits for
  Approve. Nested research and implement start after Approve. The
  plan skill, the hierarchical skill, and [`AGENTS.md`](AGENTS.md)
  say that same thing. A sentence that tells L1 to spawn explores
  during `/plan` is the miss. The Hierarchical fast path stays (one
  already-named command, one already-named file read, the asked-for
  report, one already-named one-line edit). Dual-pin:
  [`AGENTS.md`](AGENTS.md) heading *Nested explore and implement
  start after Approve (pinned 2026-10-16)*; host `~/.grok/AGENTS.md`
  same heading.
- [x] **Kill a think-only L3 after about 15 minutes (pinned 2026-09-09).**
  L2 must kill an L3 that is still on turn 1 with no useful file or
  test progress after about 15 minutes of think-only work or stalled
  cargo-verify. Then L2 must spawn a tighter L3, or report failure.
  Do not wait forever on 10-minute polls. L3 rambling think dumps
  are a failed run, not progress. L1 never product-edits. Dual-pin:
  [`AGENTS.md`](AGENTS.md) § *Kill a think-only L3 after about 15
  minutes*; host `~/.grok/AGENTS.md` same heading; skill
  `hierarchically-structured-subagents`.
- [x] **Fire-and-return (pinned 2026-09-09).** Surmount wait law, not
  upstream default. Start a long nested job (compile, mill, Lake).
  L1 keeps working. It does not sit in a blocking
  `get_command_or_subagent_output` ten-minute loop. When the job
  finishes, L1 is notified and then does the next step or
  reports the fail. Return means L1 still owns the outcome.
  Forget would mean never look at the result. "Background the job"
  and "don't wait" omit that ownership. Named tests now exist:
  `parent_spawn_subagent_second_l2_while_first_still_running_without_wait`
  (`xai-tool-types` `task.rs` and `xai-grok-tools`
  `task/backend_tests.rs`) and
  `post_compact_reminder_includes_surmount_standing_law`
  (`xai-grok-shell` `compaction_context.rs`, helper
  `section_surmount_standing_law_after_compact`). Named tests are
  contracts: observed red, then green; do not fit the test to a
  ten-minute poll. Dual-pin: [`AGENTS.md`](AGENTS.md) and
  host `~/.grok/AGENTS.md` § *Fire-and-return*.
- [x] **Take the Operator seriously (pinned 2026-09-09).** Live
  grok-oss after `/rebuild` must be this workspace's binary. Do not
  tell the Operator to accept tree versus this TUI when `/rebuild`,
  slash, plan Approve, or Enter is supposed to do the thing. Dual-pin:
  [`AGENTS.md`](AGENTS.md) § *Take the Operator seriously*; host
  `~/.grok/AGENTS.md` same heading.
- [x] **Cargo tests run on surmount-1, not on horizon (pinned
  2026-09-09).** For now, all cargo tests run on surmount-1 (the VPS
  builder / nixbuilder host). Host horizon (this laptop) must not run
  cargo tests. That includes edit-tool verify: the post-edit rustfmt,
  clippy, and test pipeline that can invoke rustc or cargo. Horizon
  must not run that verify. `GROK_SKIP_EDIT_VERIFY=1` is the kill
  switch for that verify. The product reads only the process
  environment (`GROK_SKIP_EDIT_VERIFY` must equal `1`).
  `~/.grok/config.toml` has no such key. Do not invent a new `[auth]`
  key. On horizon, export it before starting grok-oss: in fish,
  `set -gx GROK_SKIP_EDIT_VERIFY 1`; in a POSIX shell,
  `export GROK_SKIP_EDIT_VERIFY=1`. Durable home on this machine is
  `~/.config/fish/config.fish`. This already-running grok-oss process
  does not pick up a later fish export until the Operator relaunches
  grok-oss. Agents still may run `just check-remote` under existing
  law: one live run at a time, and do not restart that run at five
  minutes. `just test-remote` and `just cargo-remote` stay
  operator-owned unless the Operator already whitelist those in the
  same words. This pin does not weaken agent-depth, fire-and-return,
  Kill a think-only L3 after about 15 minutes, I hate seeing you edit
  code at L1, or the rule that the Operator owns the VPS builder. It
  is additive: horizon is not the cargo-test host. Dual-pin:
  [`AGENTS.md`](AGENTS.md) hard constraint 3b-horizon-cargo and the
  same heading; host `~/.grok/AGENTS.md` same heading.
- [x] **After a product change, run just install and just check-remote
  (pinned 2026-09-16).** After a product change in this tree, the same
  wave runs `just install` and `just check-remote`. Not later. Not only
  when the Operator nags. One live `just check-remote` at a time. Do
  not restart a live remote compile at five minutes. `just test-remote`
  stays operator-owned unless they also whitelist it. Never git
  commit. Dual-pin: [`AGENTS.md`](AGENTS.md) hard constraint
  3b-after-change-install and the same heading; host
  `~/.grok/AGENTS.md` same heading.
- [x] **Subagent worktree policy**: prefer isolation none; product default
  `[subagents] allow_worktree = false`. Class 2 copies the flag:
  `resolve_subagents_copies_allow_worktree`. User-guide `05-configuration` +
  `16-subagents`. Campaign:
  `doc/dev/campaigns/operator-orchestration-2026-07.md`
- [x] **`/execute-plan` honors `allow_worktree`**: host skill defaults to
  shared-cwd protocol. Report:
  `doc/dev/research/execute-plan-no-worktree-2026-07-24.md`
- [x] **Todo levels, fib leaves, cleared archive, session notes**: product
  `todo_write` surface (`priority`, `meta`, protected prefixes, fib `size`
  1|2, `cleared_todos`, `/note`). Not land classes. Reports under
  `doc/dev/research/todo-*.md` and `notes-channel-2026-07-24.md`.
- [x] **Git recon depth**: host skill `/git-recon`; product
  `grok-nix-helper recon-status` + `just recon-status` (read-only probe); pin in
  `FORK_PATHS` + `assert-process-pins`.
- [x] **Prefer Rust tools; product skills are not a Python runtime**:
  standing preference plus land class 7. Tool work is a named Rust function,
  an ACP tool, or a shipped CLI bin of that function. Skills must not
  generate Python or Bash and exec it. Sanitize rejects junk `.py`; archive
  extract skips junk `.py`; product skill roots have no junk `.py`. The three
  allowlisted stub **names** stay intercept surfaces (`memory.py`,
  `validate-plan.py`, `session_reader.py`). grok-oss intercepts those names
  and the CLI bins `grok-oss-implement-memory`, `grok-oss-plan-validate`,
  `grok-oss-session-reader` to Rust. Grok Build compatibility is those bins,
  not Python. Exceptions: those stub names plus office/docx/pptx/xlsx/pdf
  scripts. Host `~/.agents/skills` is operator-owned and is **not** this
  class. grok-oss sqlite new session/work ids are ULIDs; UUID is the Grok
  Build wire id. Tests: `sanitize_rejects_non_excepted_skill_python`,
  `extract_archive_skips_non_excepted_skill_python`,
  `product_repo_skill_roots_have_no_non_excepted_python`,
  `default_product_skills_include_polish_and_subagent`,
  `default_product_skill_markdown_does_not_tell_agents_to_generate_python_or_bash`
  (`xai-grok-bundle` `lib.rs` / `default_skills.rs`);
  `user_guide_skills_are_not_a_python_runtime` (`xai-grok-pager` `docs.rs`);
  `implement_memory_snapshot_intercept_does_not_spawn_shell`,
  `plan_validate_intercept_does_not_spawn_shell`,
  `session_reader_list_intercept_does_not_spawn_shell`,
  `grok_oss_implement_memory_cli_bin_intercept_does_not_spawn_shell`,
  `generated_python_payload_is_not_skill_stub_intercept`
  (`xai-grok-tools` `bash/mod.rs`). A restack that reintroduces non-excepted
  Python, drops a Rust intercept, or drops those CLI bins, is a **failed
  land**. Research:
  [`doc/dev/research/python-to-rust-tools-2026-07-26.md`](doc/dev/research/python-to-rust-tools-2026-07-26.md)
- [x] **File-level infer-from-path verify** (ACP `search_replace` /
  `apply_patch` and the other structured edit tools): a written `.rs`
  file is formatted and linted as that file. Not `cargo clippy -p
  <crate> --lib`, not `cargo fmt -p`, not `just check`. Other extensions
  do not get Rust cargo. Kill switch: `GROK_SKIP_EDIT_VERIFY=1`. Helper:
  `xai-grok-tools` `util/rust_edit_verify.rs`. Named tests below. A
  restack that drops the helper or those tests is a **failed land**.
- [x] **ACP tools refuse rustc probe junk at the workspace root**:
  `write`, `search_replace`, `apply_patch`, and the shell tool refuse
  creating `*.rmeta`, `*.long-type-*.txt`, `a.out`, or `rust_out` at
  the workspace root. File-level clippy-driver runs with `--out-dir`
  and cwd in a temp directory, so rustc metadata does not land at repo
  root. The shell tool also refuses rustc one-shots that would write
  those names (always-approve does not bypass this). Do not gitignore
  probe junk; prevention is inside the tool call. Helper:
  `xai-grok-tools` `util/compiler_probe_junk.rs`. Named tests below. A
  restack that drops the helper, the temp-dir clippy-driver cwd, or
  those tests is a **failed land**.
- [x] **ACP per-path write lock** (`search_replace`, `apply_patch`,
  `write`, OpenCode `edit`, `hashline_edit`): each tool takes the path
  automatically as part of the call. Happy path is silent. A held path
  is a tool error that names the holder and the file. The tool does
  not write, wait, or show a human steal, skip, or wait menu. Keywords:
  `try_acquire_write`, `try_acquire_read`, `write_paths`, CoW
  `published` (`published_cow_snapshot`), `held()`, release after tool
  return. Share is allowed: two live agents with the same `write_paths`
  spawn without error. The hard exclusive lock lasts only for that one
  edit-tool call, then Drop releases. Spawn `write_paths` is a soft
  assignment (reminder to siblings, not a lifetime exclusive lock).
  File-level infer-from-path verify still runs under the same hold.
  Helper: `xai-grok-tools`
  `implementations/editor_infra/per_path_write_lock.rs`. Grok OSS:
  SpaceXAI does not encode this CoW reader plus share-is-allowed
  assignment. Surmount added it so two writers on the same file keep
  working (GitHub #129). Upstream option stays this same lock table
  with overlapping assignment allowed. Named tests below. A restack
  that drops the helper, the OpenCode `edit` lock acquire, the
  `hashline_edit` lock acquire, or those tests is a **failed land**.

### File-level infer-from-path verify

After ACP `search_replace` / `apply_patch` (and the other structured
edit tools), the **edit tool** infers from the path. A `.rs` file is
formatted and linted **as that file**. The format and lint argv must
include the written path. That is not crate or project cargo, not
`just check`, and not an AGENTS process slogan. Markdown, toml, and
other non-`.rs` paths stay quiet. The command-running tool still
**rejects** crate-wide cargo launches (`cargo fmt --all`, `cargo fmt
-p` without a file list, `cargo clippy -p ... --all-targets`,
`--workspace`). Kill switch if already in the plan:
`GROK_SKIP_EDIT_VERIFY=1`.

File-level rustfmt-only may stay on this laptop (no rustc). File-level
clippy that compiles belongs on the remote builder too (`just
cargo-remote` / `just check-remote`). Agents must not run `cargo test`,
`cargo clippy`, `cargo build`, or rustc on this laptop for grok-oss.
Named filters: `just test-remote` (see the CI table). For now, cargo
tests run on surmount-1, not on horizon; horizon must export
`GROK_SKIP_EDIT_VERIFY=1` before starting grok-oss so edit-tool verify
does not invoke rustc or cargo here. `GROK_SKIP_EDIT_VERIFY` is still
the kill switch, not a config.toml key and not the product default on
other hosts. See Process **Cargo tests run on surmount-1, not on
horizon**.

Quality `cargo fmt --all -- --check` (`workspace-cargo-quality`) is a hard
miss. rustfmt `Diff in` is not a flake 502. File-level rustfmt on the
written `.rs` is how a write stays on that gate (example: wrapping
`Result` in MCP `servers.rs` so rustfmt does not emit `Diff in`).
`nix_retry` does not retry that class.

This is product behavior. Process law (do not prove the slice by
spawning crate-wide cargo through extra subagents; named cargo on the
remote builder) lives in [`AGENTS.md`](AGENTS.md) hard constraints 3b,
3b-remote, and 3b-remote-named.

**Named tests** (fixture and argv only; they must not clippy this
workspace). Module filter `rust_edit_verify` matches these `fn`s:

- `rustfmt_argv_edition_2024_config_and_absolute_files`
- `clippy_argv_lints_the_edited_file_not_crate_lib`
- `clippy_argv_includes_bin_path_not_package_lib`
- `clippy_argv_includes_integration_test_path_not_package_lib`
- `clippy_argv_is_file_level_not_package_lib`
- `several_rust_writes_run_file_level_clippy_per_file`
- `clippy_driver_uses_temp_out_dir_not_the_workspace_root`

ACP refuse rustc probe junk at the workspace root (same crate,
`compiler_probe_junk` plus the write / search_replace / apply_patch /
bash filters):

- `names_match_rmeta_long_type_a_out_rust_out`
- `root_rmeta_is_junk_nested_target_is_not`
- `rustc_oneshot_is_refused_version_and_tmp_out_dir_are_not`
- `write_refuses_rmeta_at_workspace_root_and_does_not_create_the_file`
- `write_refuses_a_out_at_workspace_root_and_does_not_create_the_file`
- `write_refuses_rust_out_at_workspace_root_and_does_not_create_the_file`
- `write_refuses_long_type_dump_at_workspace_root_and_does_not_create_the_file`
- `search_replace_refuses_a_out_at_workspace_root_and_does_not_create_the_file`
- `apply_patch_refuses_add_rmeta_at_workspace_root_and_does_not_create_the_file`
- `rustc_oneshot_without_out_dir_is_refused_and_does_not_spawn_shell`
- `rustc_stdin_rust_out_is_refused_and_does_not_spawn_shell`
- `rustc_dash_o_a_out_at_workspace_root_is_refused_and_does_not_spawn_shell`
- `redirect_rmeta_at_workspace_root_is_refused_and_does_not_spawn_shell`

Workspace hygiene still says do not gitignore probe junk. That stands.
The product fix is the tool refuse, not a mop and not `.gitignore`.

Command-tool reject (same crate, `dangerous_cargo` filter):

- `dangerous_cargo_fmt_all_is_refused_and_does_not_spawn_shell`
- `dangerous_cargo_fmt_package_without_file_list_is_refused_and_does_not_spawn_shell`
- `dangerous_cargo_clippy_all_targets_is_refused_and_does_not_spawn_shell`
- `dangerous_cargo_clippy_package_all_targets_is_refused_and_does_not_spawn_shell`
- `dangerous_cargo_clippy_workspace_is_refused_and_does_not_spawn_shell`
- `dangerous_cargo_test_workspace_is_refused_and_does_not_spawn_shell`
- `dangerous_cargo_nextest_run_without_package_or_filter_is_refused_and_does_not_spawn_shell`
- `dangerous_cargo_test_package_lib_filter_is_not_refused`

Catalog:
[`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md)
§ *File-level infer-from-path verify*. Extra restack-droppable class, not
one of the seven numbered land classes.

### ACP per-path write lock

ACP `search_replace`, `apply_patch`, `write`, OpenCode `edit`, and
`hashline_edit` (`GrokBuildHashline:hashline_edit`) take a per-path
write lock automatically as part of the tool call. There is no lock
argument on the tool schema. A successful write does not mention the
lock.

When another agent already holds that path, the tool returns an error
that names the holder and the file. It does not write. It does not
overwrite silently. It does not wait inside the tool. It does not show
a human steal, skip, or wait menu. Agents resolve the conflict by
talking to each other: they can wait, hand off, or pick another path.

The lock is held through file-level infer-from-path verify on a written
`.rs` file. `GROK_SKIP_EDIT_VERIFY=1` still skips only that verify.

OpenCode `edit` (tool id `"edit"`) acquires after directory, same-string,
and bulk-edit checks, and before create or replace. The guard stays in
`run` so rustfmt and clippy-driver on the same `.rs` path stay under
the hold.

`hashline_edit` acquires on the joined path after `resolve_model_path`,
before canonicalize or any write. Existing-file edits and new-file
`Write` both take the lock. Same helper; no second table; no human menu.

**Named tests** (module filter `per_path_write_lock`):

- `two_agents_cannot_write_the_same_path_at_once`
- `happy_path_first_writer_succeeds_silently`
- `lock_releases_after_the_tool_call_so_a_later_call_can_write`
- `search_replace_apply_patch_and_write_all_take_the_lock`
- `held_path_error_names_holder_and_file_without_a_steal_skip_wait_menu`
- `hashline_edit_refuses_when_another_agent_holds_the_path`
- `hashline_edit_happy_path_does_not_mention_the_lock`
- `sequential_writes_succeed_after_the_first_tool_call_returns_even_when_both_agents_were_assigned_the_same_write_paths`
- `concurrent_in_flight_writes_on_the_same_path_still_conflict`
- `spawn_write_paths_soft_assignment_does_not_block_a_sibling_and_the_reminder_is_observable`
- `same_holder_can_write_a_path_they_reserved`
- `sequential_search_replace_succeeds_after_the_first_tool_call_returns_when_both_agents_were_assigned_the_same_write_paths`
- `search_replace_succeeds_when_a_sibling_only_has_a_soft_write_paths_assignment`
- `soft_lock_reminder_is_observable_on_a_sibling_tool_call`
- `spawn_write_paths_overlap_is_a_soft_assignment_not_a_spawn_error`
- `cow_snapshot_read_is_ephemeral_many_readers_one_writer`
- `read_file_uses_cow_snapshot_and_does_not_take_the_exclusive_write_lock`
- `after_write_returns_held_is_empty_lock_must_be_released`
- `reader_during_held_write_gets_published_pre_write_bytes_current_atomic_snapshot`
- `two_live_agents_with_the_same_write_paths_spawn_without_error_l2_and_l3_may_be_assigned_the_same_file`

Spawn `write_paths` on `task` / `spawn_subagent` is a **soft assignment**. Other nested agents get a reminder (`L2 X is assigned these paths`). Share is allowed. Spawn and later sequential edits do not fail for the nested session's lifetime. Exclusive is `try_acquire_write` for one `search_replace` / `write` / `apply_patch` call, then Drop. Two agents still cannot write the same file at the same instant. After write returns, `held()` is empty.

The path table is a reader-writer lock, not write-only. [`try_acquire_read`](crates/codegen/xai-grok-tools/src/implementations/editor_infra/per_path_write_lock.rs) is a CoW snapshot read: ephemeral, many concurrent readers, snapshot at a point in time. It does not take the exclusive write lock, does not block a writer, and is not blocked by a writer for the snapshot itself. `read_file` uses that CoW `published` snapshot (`published_cow_snapshot`) while a writer holds the path. Soft `write_paths` assignment stays a writer reminder.

```bash
cargo test -p xai-grok-tools --lib per_path_write_lock
cargo test -p xai-grok-tools --lib spawn_write_paths_overlap_is_a_soft_assignment_not_a_spawn_error
cargo test -p xai-grok-tools --lib soft_lock_reminder_is_observable_on_a_sibling_tool_call
cargo test -p xai-grok-tools --lib -- \
  after_write_returns_held_is_empty_lock_must_be_released \
  reader_during_held_write_gets_published_pre_write_bytes_current_atomic_snapshot \
  two_live_agents_with_the_same_write_paths_spawn_without_error_l2_and_l3_may_be_assigned_the_same_file
```

OpenCode `edit` fixture (not under that module filter):

- `opencode_edit_cannot_write_a_path_another_agent_already_holds`

```bash
cargo test -p xai-grok-tools --lib opencode_edit_cannot_write_a_path_another_agent_already_holds
```

### Skills (multi-source)

Skills are loaded from several places; the product on this branch owns the
machinery. Full map: `doc/dev/research/where-skills-come-from-2026-07-24.md`,
user-guide [`08-skills.md`](crates/codegen/xai-grok-pager/docs/user-guide/08-skills.md).

| Source | Role |
|--------|------|
| Project `.agents/skills`, `.grok/skills` | Git-trackable on the branch (supported; may be empty). Not the home for `/polish` or `/subagent`. |
| `crates/codegen/xai-grok-bundle/skills/` | In-tree Grok OSS default skills (`polish`, `subagent`, `what`, `pull-remote-tree`). Installed into `~/.grok/bundled/skills/` on startup and after network extract. Live cache is not the source. When the operator asks to revise a skill in grok-oss, edit this tree. Named tests are the contract so skill maintenance and upgrades cannot drop it. |
| `~/.agents/skills` then `~/.grok/skills` | Host operator overlay (agents wins) |
| `[skills].paths` / server inject / plugins | Config and managed dirs |
| `~/.grok/bundled/skills` | Platform cache from network bundle sync plus installed Grok OSS defaults |

`what_and_subagent_skills_read_output_tokens_not_a_null_zero` requires `/what` and `/subagent` to call `local_usage_events_for_session` and to use that row's `output_tokens` as the reconcile cell.

The bundled plan skill and the plan-mode reminder start disjoint contracts together. Named test: `plan_instructions_start_disjoint_contracts_together`.

**Process pins that must survive recon** (import / onto): document in **FORK +
AGENTS + product user-guide** when product-facing; **dual-pin** host skills
(`~/.agents`) when operator-only. Host skill git alone does not ride product
history. Chat-only pins die at compaction.

### User-guide fork pins (one line + link)

The shared guide under `crates/codegen/xai-grok-pager/docs/user-guide/` is
**not** in `FORK_PATHS`. Onto takes the xAI guide unless conflict resolve
keeps Surmount pages. Do not paste those pages here.

| Page | Fork pin | Cargo pin |
|------|----------|-----------|
| [`01-getting-started`](crates/codegen/xai-grok-pager/docs/user-guide/01-getting-started.md) | Binary is `grok-oss`. Bare interactive open is last session for this cwd, not Welcome. | Last-session sentences shipped in code; no dedicated `fn`. |
| [`02-authentication`](crates/codegen/xai-grok-pager/docs/user-guide/02-authentication.md) | SuperGrok is paid. Distinct meters. `/limits` and compact chip. Hop after included SuperGrok period limits are full. Fail-open: a client 100% / remaining 0 / $0 printout must not mark SuperGrok used up. Named `/limits` words and `limits_pins.json`. grok-oss limits is not xAI billing truth. Machine console API key for host surmount-1: console API credits / console team prepaid, install under that host grok home (`$GROK_HOME` or `~/.grok`), never commit the key, no guest git, GPG sign on the laptop, attach SSH + tmux as user grok, L0 is not `/dashboard`. | `user_guide_does_not_claim_automatic_host_hop_is_unshipped`, `user_guide_limits_names_fail_open_and_named_commands`, `user_guide_machine_console_api_key_for_surmount_1`. Zero `/limits` hits is a failed land in catalog prose; no cargo hit-count `fn`. |
| [`03-keyboard-shortcuts`](crates/codegen/xai-grok-pager/docs/user-guide/03-keyboard-shortcuts.md) | Plan keys and Enter cue (send / queue / interject). Empty Enter never approves a plan. Nested L2/L3 overlay Esc dismisses the view and does not cancel. | Plan honesty `fn`s under Chrome. Overlay Esc: `l2_overlay_app_esc_dismisses_without_cancel_or_cancelling`. |
| [`04-slash-commands`](crates/codegen/xai-grok-pager/docs/user-guide/04-slash-commands.md) | Slash behavior is the Product inventory. `/running` is not Agent Dashboard or L0. `/limits` words include stay-supergrok. Once `prompt_wal.jsonl` exists, `/rebuild` must say relaunch preserves that WAL. Do not document that as shipped while the file is absent. | Named tests under Product. `user_guide_limits_names_fail_open_and_named_commands`. No `user_guide_*start*` `fn`. The guide's `grok-oss rebuild` page is not cargo-proven for CLI rebuild. |
| [`05-configuration`](crates/codegen/xai-grok-pager/docs/user-guide/05-configuration.md) | `hide_header` is in-app only. Titles use `title.enabled`. `[subagents] allow_worktree` defaults false. `[ui] composer_multiline` defaults on; false makes the Operator box single-line. | Class 2 readers. **Do not claim** Token Economy `/settings` table rows as proven. |
| [`06-theming`](crates/codegen/xai-grok-pager/docs/user-guide/06-theming.md) | Default theme is DOGE. Operator green / agent magenta roles. | Class 4 theme + rail `fn`s. `user_guide_operator_agent_speaker_labels_not_human_user_grok`. |
| [`08-skills`](crates/codegen/xai-grok-pager/docs/user-guide/08-skills.md) | Product skills are not a Python runtime (allowlisted CLI stubs + office/docx/pptx/xlsx/pdf only). `/polish`, `/subagent`, `/what`, and `/pull-remote-tree` are default Grok OSS skills (in-tree `crates/codegen/xai-grok-bundle/skills/`, installed into `~/.grok/bundled/skills/`). Revising a skill in grok-oss edits that tree. Not repo `.agents/skills/what`. | `user_guide_skills_are_not_a_python_runtime`; `default_product_skills_include_polish_and_subagent`; `what_empty_args_injects_what_skill`; `what_instruction_prefers_operator_and_agent_speaker_labels`; `what_skill_does_not_mix_grok_build_version_with_grok_oss`; `user_guide_what_does_not_mix_grok_build_version_with_grok_oss`; `user_guide_operator_agent_speaker_labels_not_human_user_grok` |
| [`16-subagents`](crates/codegen/xai-grok-pager/docs/user-guide/16-subagents.md) | Deep home: § *Hierarchical subagents (specification 0016)*. | Named tests under Product and that heading. No dedicated user-guide `fn`. |
| [`17-sessions`](crates/codegen/xai-grok-pager/docs/user-guide/17-sessions.md) | Last-session on start vs `-c` / `--resume` vs `/start` vs leftover `canceled_turn_resume.json` drop after a successful primary-turn finish. Running grok-oss sessions vs disk `grok-oss sessions`. Resume examples use `grok-oss`. | `user_guide_resume_and_version_examples_use_grok_oss`; `/start` + marker-drop cite `start_*` and `session_load_drops_stale_cancel_resume_marker_when_primary_turn_finished_successfully`. |
| [`19-plan-mode`](crates/codegen/xai-grok-pager/docs/user-guide/19-plan-mode.md) | Present is not Approve. Idle footer is Approve / Comment / Revise / Exit. Clarify only after Comment. Empty Enter never approves. Copy/`y` is not a fifth idle CTA (title bar + hint). Approve files a GitHub issue with the plan text (`docs/github-tracking.md`). Selected CTA is marked. Enter submits the marked CTA. Click marks the CTA and runs it. First click on Approve still Approves. Letter keys type. Freeform questions, not the questionnaire modal. `/plan --soft` docks Isolated Preview and does not enter plan mode. | Extra class B `fn`s. Keep identifier `plan_approval_footer_paints_five_cta_vocabulary`. `user_guide_plan_soft_docks_isolated_preview`. Copy/`y` and selected-CTA Enter: `y_copies_the_plan_while_the_comment_overlay_is_open`, `plan_approval_pane_has_a_clickable_copy_control`, `plan_approval_cta_row_does_not_paint_copy`, `plan_approval_copy_button_click_copies_the_plan`, `selected_idle_cta_is_visually_marked`, `enter_submits_the_marked_idle_cta`, `enter_while_composing_a_comment_still_saves_the_comment`, `empty_enter_never_approves_even_when_approve_is_marked`, `click_selects_a_cta_and_first_click_approve_still_submits`, `second_click_on_already_selected_cta_still_submits`, `letter_key_types_and_is_not_the_only_submit`. |
| [`22-permissions-and-safety`](crates/codegen/xai-grok-pager/docs/user-guide/22-permissions-and-safety.md) | Always-approve is tool permissions only, not plan Approve. | `exit_plan_mode_shows_overlay_even_in_yolo` |
| [`23-dashboard`](crates/codegen/xai-grok-pager/docs/user-guide/23-dashboard.md) | Agent Dashboard is this pager. Running grok-oss sessions must not merge into `/dashboard`. L0 is Surmount GPUI, not this pager, and must not merge with either. Call L0 `grok-oss gui`. L0 action set remote host console API key is laptop-side, not this pager. Session todos stay in this TUI. | Cite `omits_prompt_text`, `set_remote_host_console_api_key_is_not_pager_dashboard`, `user_guide_machine_console_api_key_for_surmount_1`. |
| [`24-monitoring-usage`](crates/codegen/xai-grok-pager/docs/user-guide/24-monitoring-usage.md) | `/spend` ledger vs org metrics. Do not mash meters. | `user_guide_names_token_economy_spend_order` |
| [`25-limits`](crates/codegen/xai-grok-pager/docs/user-guide/25-limits.md) | Weekly limits chip `limits 28%`, hover `72% left`, Credits and Limits, one session calls the billing APIs at most once a minute. A failed fetch says not available. SuperGrok is paid. | `status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining`, `second_session_asks_the_first_over_ipc_and_does_not_call_the_api`, `forced_refresh_inside_one_minute_does_not_call_the_api_again`, `when_the_first_session_exits_exactly_one_successor_calls_the_api`. |

Also: `user_guide_operator_cli_examples_use_grok_oss` (leftover `grok login` /
`grok sessions` must not return).

### What recon keeps / clobbers

| Path | Import | Put-history | Join (`-s ours`) |
|------|--------|-------------|------------------|
| Paths in `FORK_PATHS` (AGENTS, RESIDUAL, FORK, `docs/upstream-*`, `crates/codegen/grok-nix-helper`, `.grok/workflows`, `.agents/skills`, `doc/dev`, `flake.nix`, `flake/`, ...) | **Restored** from base; post-restore `assert-process-pins` | Via cherry-picks | Tip tree kept |
| Product commits after seed | N/A (tree = xAI + restore) | Cherry-picked onto tip | Tip tree kept |
| Paths **not** in `FORK_PATHS` and absent from xAI | **Dropped** | Only if stacked | Cannot backfill missing |
| Shared user-guide / crate seams | xAI base | Conflict resolve | Tip tree only |
| Host `~/.agents/skills`, `~/.grok/AGENTS.md` | Untouched | Untouched | Untouched |
| `rust-toolchain.toml` | **Not** in `FORK_PATHS`; import can take upstream's file | Only if stacked | Tip tree only |

Assert: `grok-nix-helper assert-process-pins` or `just upstream-assert-process-pins`.
That command proves **files exist**. It does **not** prove product contracts
inside `xai-grok-*`. Detail: `doc/dev/research/fork-paths-hardening-2026-07-24.md`,
`doc/dev/research/skills-survive-upstream-recon-2026-07-24.md`,
[`docs/upstream-history.md`](docs/upstream-history.md).

Novel Surmount crates use the **`grok-*`** prefix (example: `grok-rate-limit`).
Upstream crate paths stay **`xai-grok-*`** for mergeability.

## How to defend a seam on the next merge

A restack-droppable seam is not defended by a FORK checkbox. Defense is four
things that stay aligned:

1. **FORK line**: one complete sentence in this inventory with the named
   `fn` and crate (or an explicit “shipped in code, no named test” /
   “file pin only” label).
2. **Named cargo test**: a `fn` that goes red if the seam is deleted.
3. **Catalog row**: enroll the filter in
   [`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md).
   Recon agents walk these classes. The process improver owns that catalog
   and the assert / git-recon wiring.
4. **Cherry-pick**: product seams inside `xai-grok-*` survive onto only via
   cherry-pick plus those tests.

**Import restores docs and scripts only** (`FORK_PATHS`). It does not restore
crate tests. `grok-nix-helper assert-process-pins` proves files exist. It does not
prove contracts. **`just check` cannot fail a deleted catalog test.** A
chrome-only inventory is a failed land. Paint-only bubble copy is a failed
land. Reintroducing non-excepted Python under product skills is a failed land.

## Land checklist (after put-history / onto / import / join)

Do not claim "Surmount seams survived" until this list is done. `just check`
is quality only. It cannot fail a deleted catalog test.

### Named tests are contracts

A named cargo `fn` is intended product behavior. Do not reshape asserts to
match code. Every Operator-facing status names the current named-fail count
from the of-record `just check-remote`, and why each remaining named test
failed (quoted assert or hang). Hung named tests (SLOW then TERM, unbounded
waiter) take highest prejudice among remaining fails: they occupy the last
nextest slot for hundreds of seconds. Dual-pin: [`AGENTS.md`](AGENTS.md) § Tests. Do not skip Nix-sandbox S3, MCP, or bwrap tests to go green.
Hermeticity fixes keep that contract: PATH includes bash, `$GROK_HOME` is
writable, TLS uses webpki roots when the OS store is empty, bwrap
placeholders exist without dropping deny binds, and grok argv0 fixtures
work on Nix coreutils (a multi-call binary). Land proof is those named
`fn`s below, not a skipped subset. After compact, standing Surmount law
is the first section of the post-compaction `<system-reminder>`, not a
buried AGENTS.md paragraph. Process: [`AGENTS.md`](AGENTS.md) hard
constraint 15.

**The operator's words are the spec (pinned 2026-09-01).** A named cargo
`fn` encodes the operator's named contract, not a weaker paraphrase of
what they probably meant. Repeating the same prompt three times (tell,
then after nonsense, then verbatim because the build still does not
match) is a failed land of that contract, not a reason to hold the
operator's hand. Observed red, then product so the same test passes.
Do not fit the test to the code. Tests are Surmount contracts. Keep
the stronger assert. Adjacent to § *Hunter's razor*; it does not
replace it. Dual-pin: [`AGENTS.md`](AGENTS.md) § *The operator's words
are the spec* (hard constraint 23).

**Wasted human time (pinned 2026-09-01).** A dropped operator prompt is
a product defect. Repeating because the harness lost the text is an
engineering miss. The durability path is `prompt_wal.jsonl`. Enroll
named WAL tests in the catalog when they exist. Do not document
`/rebuild` WAL preservation as shipped while that file is absent.
**Operator-verified known good (2026-09-02)** for named tests that encode
live `send`, `rebuild-flush`, `interject`, and `plan-notes` appends.
Catalog:
[`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md)
§ Prompt write-ahead log. Queue enqueue is still a named contract; do
not mark it known good from that date. Restore and skip tests stay
contracts. Do not delete or weaken those tests in recon, onto, import,
or join. Adjacent to this paragraph, **Named tests are contracts**,
lost-prompt, and § *Hunter's razor*; it does not replace them. Dual-pin:
[`AGENTS.md`](AGENTS.md) § *Wasted human time* (hard constraint 24).

**L2 floor prompt and L1 mid-turn Enter (pinned 2026-10-13).** These sentences say what the three named tests require. Do not reshape the asserts to match the code.

- `l2_nested_view_prompt_enter_sends_to_that_l2_and_does_not_start_an_l1_turn` requires Enter with text in the L2 floor prompt to send that text to that L2. That Enter must not start a new L1 turn. A hidden nested view must not send on Enter.
- `enter_on_l2_opens_the_l3_view_and_the_l1_list_stays_l2_rows_plus_a_live_l3_count` requires empty Enter on the L2 floor to open the live L3 view. The L1 Subagents list stays L2 rows plus a live L3 count. It does not list specialist names in place of that count. `q` or Esc from that L3 returns to the L2 and does not cancel the L2.
- `l1_mid_turn_enter_soft_interjects_and_empty_enter_does_not_approve_a_plan` requires Enter with text in the L1 Operator box, while a turn is running, to soft-interject into that turn on the L1 session. Empty Enter must not approve a plan.

**Nested L2 inherit and Authentication required nag (pinned 2026-10-15).** These sentences say what nested spawn and the `/login` banner must do. Do not reshape the asserts to match the code. SuperGrok is a paid product. Never tell the Operator to /login. GitHub issue 203.

- Nested spawn inherits the live L1 OIDC session. A missing or `"default"` ACP method with a live Oidc credential becomes `oidc`, so cli-chat-proxy gets a Bearer. Named test: `inherited_session_auth_method_id_uses_oidc_when_loaded_method_is_default`.
- Nested 401 `reason=no auth context` while the L1 session still talks does not paint `Authentication required: … Run /login`. That includes the live wire `auth_kind=bearer` … `upstream=PermissionDenied` … `reason=no auth context`. Named tests: `apply_retry_state_nested_no_auth_context_does_not_paint_login_while_parent_talks`, `apply_retry_state_nested_bearer_no_auth_context_does_not_paint_login_while_parent_talks`.
- Nested spawn POST Authorization Bearer is the L1 sampler JWT when AuthManager has a recovered snapshot. Named test: `nested_spawn_post_uses_parent_sampler_jwt_when_auth_snapshot_is_recovered`.
- Nested reconstruct keeps the live sampler JWT as Authorization Bearer. Named test: `reconstruct_full_config_nested_does_not_rotate_parent_session_when_live_jwt_is_present`.
- Nested POST Authorization Bearer is the inherited L1 sampler JWT. Named test: `nested_post_uses_inherited_parent_jwt_as_authorization_bearer`.
- The Operator live paste `Request failed: Invalid or expired credentials (auth_kind=bearer, x_xai_token_auth=xai-grok-cli, upstream=PermissionDenied, reason=no auth context)` is the nested missing-auth banner. Named test: `nested_missing_auth_formats_the_operator_live_paste`.
- An L1 JWT that actually expired (`auth_kind=bearer` Unauthorized (401)) still paints that sentence once. Named test: `apply_retry_state_auth_expiry_is_shown_once_for_a_later_failed_nested_run`.
- Nested spawn stamps the L1 session key when chat credentials and `current_wire_valid` are empty. Named test: `nested_request_bearer_falls_back_to_the_inherited_parent_key`.
- A `"default"` ACP method with a live L1 session is `SessionToken` auth. Named test: `subagent_auth_type_rule`.
- The nested bearer resolver returns the inherited L1 key when `AuthManager` has no wire-valid token. Named tests: `inherited_session_resolver_falls_back_to_the_parent_key_when_the_manager_has_no_wire_token`, `default_acp_method_with_buffered_oidc_installs_the_bearer_resolver`.
- A missing wire-valid bearer that still has a refresh token is refreshed before send. Named test: `prepare_for_send_refreshes_when_wire_life_is_gone_and_a_refresh_token_remains`.
- A later send after that PreRequest already ran while unusable does not refresh again. Parked credential-less 401s keep the pre-park preflight count. Named tests: `deferred_recovery_credential_less_401_parks_and_survives`, `park_disabled_recovered_401_still_resubmits`.
- A wired resolver that returns `None` does not send `X-XAI-Token-Auth` without a Bearer. Named test: `bearer_resolver_none_strips_token_auth_when_authorization_is_absent`.
- A 401 `reason=no auth context` stamps the L1 bearer and resubmits. Named test: `missing_auth_context_401_stamps_the_parent_bearer_and_resubmits`.
- Compaction reconstructs a fresh client. When AuthManager and chat credentials are empty, that reconstruct copies the JWT the live sampler still talks with. Named test: `reconstruct_full_config_copies_live_sampler_jwt_when_creds_and_auth_manager_are_empty`.
- An empty `Bearer` is not a credential. Token-Auth must not stay on that send. Named test: `post_strips_token_auth_when_bearer_is_empty`.
- Compact wrappers that keep `auth_kind=other` and drop `reason=no auth context` still do not paint `/login`. Named test: `apply_retry_state_auth_kind_other_does_not_paint_login`.
- After `/login` succeeds, the 401'd prompt is resubmitted even when login did not stash a return view. Named test: `auth_complete_retries_stashed_prompt_without_a_return_view`. Nested L2s that 401'd resume the same way a dropped network does. The L1 session stays bound. Named test: `auth_complete_resumes_nested_l2s_that_401d`.
- A no-auth-context 401 stamps a new L1 JWT once. The same key is not resubmitted as an uncharged park (50 paced retries). Named tests: `missing_auth_context_401_stamps_the_parent_bearer_and_resubmits`, `missing_auth_context_401_does_not_resubmit_the_same_key`.
- A second no-auth-context 401 after the stamp fails closed. It does not park 50 uncharged resubmits. Named test: `missing_auth_context_401_does_not_loop_after_the_stamp`.
- After auth recovery claims success, a nested turn resumes with the live sampler JWT L1 is talking with. It does not give up after 3 retries while that JWT is available. Named tests: `nested_401_after_auth_recovery_resumes_with_the_live_sampler_jwt`, `inherited_session_resolver_prefers_the_parent_key_over_a_wire_valid_auth_manager_token`. Nested POST stamps `InheritedSessionBearerResolver`, not `SamplingConfig.api_key`. A recovered AuthManager token must not win on that wire. The inherited L1 JWT wins over `current_wire_valid` in `nested_request_bearer`.
- Nested give-up after that recovery (`error_type` `nested_auth`) does not paint `Authentication required: … Run /login` while the L1 session still talks. Named test: `apply_retry_state_nested_auth_give_up_does_not_paint_login`. An L1 JWT that actually expired still paints that sentence once.
- Waiting L1 HTTP 401 after login retries with the live login JWT (stamp Sent, reconstruct POST Bearer live-login-jwt). Named tests: `nested_no_auth_context_401_after_login_retries_with_live_login_jwt_so_the_turn_resumes`, `login_still_fails_to_resume_waiting_parent_no_auth_context_401_after_login_retries_with_live_login_jwt`, `credentials_toast_parent_401_without_no_auth_context_after_login_retries_with_live_login_jwt`.

**Already-open L1 sibling IPC re-auth (pinned 2026-10-24).** SuperGrok is a paid product. Never tell the Operator to /login. Login success in one grok-oss process live-publishes IPC `{authorized, permission_mode}` (never tokens) on `$GROK_HOME/authorize_ask.sock`. Already-open L1 contexts reload credentials from the shared store, resend the waiting prompt, and must not paint `Run /login to re-authenticate, then resend your message.` Inherit-on-startup of a new session is not that path. One expiry must not paint Authentication required / Run /login twice. Waiting L1 HTTP 401 retries with the live login JWT (stamp Sent, reconstruct POST Bearer live-login-jwt). Named tests: `already_open_l1_with_expired_credentials_applies_sibling_ipc_authorize_reloads_resends_and_does_not_paint_login`, `sibling_ipc_authorize_is_noop_when_this_l1_does_not_need_reauth`, `already_open_l1_recovered_bearer_uses_shared_store_not_expired_live_api_key`, `single_expiry_does_not_paint_authentication_required_login_nag_twice`, `authorize_ask_document_serializes_authorized_and_permission_mode_never_tokens`. Dual-pin: [`AGENTS.md`](AGENTS.md) same heading.

**Responses reasoning id (pinned 2026-10-15).** These sentences say what the Responses input must send. Do not reshape the asserts to match the code. A reasoning item must carry a string `id`. `"id": null` is a 422 (`invalid type: null, expected a string`). Named tests: `patch_reasoning_text_types_replaces_null_reasoning_id_with_a_string`, `synthesized_reasoning_item_does_not_serialize_a_null_id`.

**Session board row click (pinned 2026-10-16).** These sentences say what a painted session-board row must do. Do not reshape the asserts to match the code. A left click on a painted session board row (the Ctrl+T todo list, not only the Tasks overlay) opens that task so the Operator can review it. Completed rows are clickable. Named test: `clicking_a_painted_session_board_row_opens_that_task`. Keep `clicking_a_painted_in_progress_tasks_row_opens_that_task` for the Tasks overlay. That overlay test is not this board.

**Plan present Hello? (pinned 2026-10-16).** These sentences say what plan present must do. Do not reshape the asserts to match the code. Operator text `Hello? Are you stuck?` during plan present does not freeze the UI, does not paint `Plan: Exit` into an empty transcript, and does not leave `Run Plan: Exit 0.0s` on an empty screen. That text is a soft interject or a present-time comment. Named test: `operator_hello_are_you_stuck_during_plan_present_is_comment_or_interject_not_plan_exit`. Isolated Preview idle Human Enter still sends (`isolated_preview_send_prompt_is_human_turn_not_only_plan_comment`). Revise Prompt idle still asks the model (`revise_prompt_send_prompt_still_asks_the_model`). Empty Enter never Approves and never Exits. Click Exit / `q` still abandon.

**Nested explore spawn while writing or presenting (pinned 2026-10-16).** These sentences say what nested spawn must do while plan mode is writing or presenting. Do not reshape the asserts to match the code. While `plan_mode_active` is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve. The advertised `spawn_subagent` description says that. Named tests: `nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting`, `plan_mode_prepare_tool_call_refuses_explore_spawn_until_approve`, `build_task_description_does_not_tell_the_model_to_launch_explore_while_writing_or_presenting`, `orchestrator_prompt_does_not_tell_the_model_to_launch_explore_while_writing_or_presenting`. Follow-up to a still-running L2 is not a start. A `plan` type is not explore or implement.

**Wayland doctor finding when wl-copy is present (pinned 2026-10-16).** These sentences say what `grok doctor` / `/doctor` must do for `terminal.wayland-data-control`. Do not reshape the asserts to match the code.

- If `wl-copy` is already on PATH, doctor must not emit this finding. `diagnose_wayland_data_control(true, false, true)` returns None. There is no Issue and no "install wl-clipboard" note. Named test: `wayland_no_data_control_warns`. Doctor report path: `standalone_wayland_with_wl_copy_is_not_an_issue`.
- If `wl-copy` is missing on a Wayland session that does not expose data-control, doctor keeps a real Issue and a package install hint that names more than one distro family (pacman, dnf, and apt). Do not hardcode only apt as if every Linux is Debian. Named test: `wayland_no_data_control_missing_wl_copy_suggests_install`.
- If the compositor exposes data-control, stay quiet even when `wl-copy` is missing. Named test: `wayland_with_data_control_is_quiet`.

**Plan mode screen (pinned 2026-10-07).** These sentences say what that
screen must do. Do not reshape the asserts to match the code. An older
test that does not open this screen is not this contract.

- While plan mode is open, the prompt input shows a white outline. The
  frame glyphs use `prompt_border_active` (`Rgb(255, 255, 255)` on DOGE).
  They do not use `bg_base`. Ask mode and commenting keep that same white
  stroke. This is not the plan side panel. Named test:
  `plan_mode_prompt_input_keeps_a_white_outline`.
- While plan mode is open and a planning turn is running (the agent is
  writing session `plan.md`), the prompt outline stays
  `prompt_border_active` white. The running-turn activity color
  `accent_running` stays on the agent message left accent. Named test:
  `plan_mode_prompt_outline_stays_white_while_a_planning_turn_is_running`.
- An active planning turn's magenta rail is the agent message left
  accent. Title, shortcuts, and the composer ring stay off that rail.
  Named test:
  `active_planning_turn_magenta_rail_is_the_agent_message_accent_not_a_full_window_stripe`.
- While plan mode is open, the screen offers a Limits and Credits control
  when the next request does not draw included SuperGrok period limits.
  Opening it shows Limits before Credits. The control does not say
  `limits 0%` or `limits N%` unless that meter is the one the next request
  draws. SuperGrok is paid. The meters stay distinct (included SuperGrok
  period limits, SuperGrok dollar credits, and console team prepaid /
  console API credits). Named test:
  `plan_mode_screen_offers_limits_and_credits_when_included_limits_are_not_the_next_request`.
- While plan mode is open, an image the operator provides is kept on that
  plan turn. Named test: `plan_mode_keeps_an_image_the_operator_provides`.
- While plan mode is open, typed text paints at the planning caret inside
  the titled `planning` composer. The transcript does not show that draft
  as an Operator message while the composer is empty. Named test:
  `planning_composer_typed_text_stays_at_the_caret_and_is_not_an_operator_transcript_row`.

**Composer copy, closed header, and plan approval (pinned 2026-10-07).**
These sentences say what those screens must do. Do not reshape the asserts
to match the code. SuperGrok is paid.

- On DOGE the composer copy control is a three-column square-bracketed
  copy glyph, inset from the white stroke. Named test:
  `composer_copy_control_is_a_bracketed_glyph_inset_from_the_white_stroke`.
  The older test
  `soft_plan_side_panel_shows_full_title_bordered_copy_muted_divider_and_hides_actions_after_approve`
  draws the plan-header glyph `[⧉]`. It does not draw this composer
  label.
- With plan mode closed, and on the plan-approval screen, the header
  shows `Limits and Credits` when the next request does not draw included
  SuperGrok period limits. A click opens the card. The label is not a
  percent. Named test:
  `closed_plan_header_opens_limits_and_credits_without_a_false_percent`.
  The older test
  `plan_mode_screen_offers_limits_and_credits_when_included_limits_are_not_the_next_request`
  forces plan mode on and builds the modal itself. It does not draw the
  header while plan mode is closed, and it does not draw the
  plan-approval header. The team-JWT test
  `limits_mode_does_not_paint_limits_in_use_for_a_team_jwt_and_an_unread_meter_is_not_zero_percent`
  still forbids `limits 0%`, `limits 1%`, and a card that says included
  limits are in use. That assert stays.
- Shift-Enter, the arrow keys, and Ctrl-Backspace do the same thing on
  the plan-approval prompt, Ask, and comment as on the main composer.
  Named test:
  `every_prompt_handles_shift_enter_arrows_and_ctrl_backspace_like_the_main_composer`.
- The plan prompt, plan approval, Ask, and comment use the main composer key handler, including Ctrl-A and Ctrl-E.
- The approval header shows `[✗]` while the persist idle CTA footer is
  capitalized `Approve` `Comment` `Revise` `Exit` with no pipes. Named test:
  `plan_approval_header_shows_the_close_control`.
- That approval prompt's stroke is white on every side. Named test:
  `plan_approval_prompt_stroke_is_white_on_every_side`.
  `plan_mode_prompt_input_keeps_a_white_outline` stays. It draws the
  white outline on the plan-mode prompt input. It does not draw this
  approval screen.
- Idle plan approval (four CTAs, focus Preview) does not paint a titled
  Grok OSS composer under the panel and does not paint
  `Type a revision...`. That placeholder is only after Revise. Tab:prompt
  focuses the in-panel plan prompt, not a second composer. Named tests:
  `plan_approval_does_not_paint_the_main_grok_oss_composer_under_the_plan_panel`,
  `plan_approval_idle_does_not_show_type_a_revision_while_approve_comment_revise_exit_are_idle`,
  `tab_prompt_on_plan_approval_focuses_the_plan_prompt_not_a_second_composer`.
- While planning, the Operator can view an attached image. Named test:
  `planning_opens_an_attached_image_for_viewing`.
  `plan_mode_keeps_an_image_the_operator_provides` stays the send path.
  It keeps the image on that plan turn. It does not open the image for
  viewing.

**Main composer copy and header credits (pinned 2026-10-07).** These
sentences say what those surfaces must do. Do not reshape the asserts
to match the code. SuperGrok is paid. Older pins above stay.

- The main composer does not paint the six-column yellow word `[Copy]`
  at the bottom right next to the mode caption. Named test:
  `main_composer_does_not_paint_yellow_copy_at_the_bottom_right`.
  `composer_copy_control_is_a_bracketed_glyph_inset_from_the_white_stroke`
  only checks the top row. The named test above is this contract.
- The header credits slot shows percent used of included SuperGrok
  period limits only when the next request draws that meter. Otherwise
  it shows credits remaining for the meter that request spends. A live
  Team JWT with hard-expired personal SuperGrok shows team postpaid
  Billing Credits remaining, not the words `Limits and Credits`, and
  not `limits N%`. That Team settlement is not included SuperGrok
  period limits, not SuperGrok dollar credits, and not console team
  prepaid. `closed_plan_header_opens_limits_and_credits_without_a_false_percent`
  used to require the words. The Operator replaced that requirement.
  The team-JWT test
  `limits_mode_does_not_paint_limits_in_use_for_a_team_jwt_and_an_unread_meter_is_not_zero_percent`
  still forbids `limits 0%`, `limits 1%`, `Using limits`, and an unread
  meter painted as zero. When a live personal session draws included
  limits, the header still shows `limits 28%`.

**View-plan outline and header credits click (pinned 2026-10-07).**
These sentences say what those screens must do. Do not reshape the
asserts to match the code. SuperGrok is paid. Older pins above stay.

- The default view-plan screen is the right-side plan pane
  (`LineViewerKind::PlanPreview`, fullscreen off). Its rounded frame is
  white on every side, `prompt_border_active` (`Rgb(255, 255, 255)` on
  DOGE). It does not use `theme.bg_base`. Named test:
  `view_plan_screen_outline_is_white_on_every_side`. The older test
  `soft_plan_side_panel_uses_muted_frame_and_bracketed_header_controls`
  keeps its bracketed header controls. It no longer requires the frame
  to stay off white. `plan_mode_prompt_input_keeps_a_white_outline` and
  `plan_approval_prompt_stroke_is_white_on_every_side` draw the composer,
  not this pane frame.
- A left click on the header credits chip writes `MeterSource::Included`
  and still opens the Limits card, Limits before Credits. On a session
  that can draw included SuperGrok period limits, the next request draws
  that meter and the chip shows percent used. On a team-only JWT, with
  personal SuperGrok hard-expired, the chip stays on team postpaid
  Billing Credits remaining and does not show `limits 0%` or
  `limits N%`. Named test:
  `clicking_the_header_credits_chip_switches_the_next_request_to_included_period_limits_and_still_opens_the_card`.
  `closed_plan_header_opens_limits_and_credits_without_a_false_percent`
  stays the team-only `$47.03` contract. Do not invent a hop to the
  console API key.

**Dollar-credits pin, console pin, and use_console header (pinned
2026-10-07).** These sentences say what the header must do. Do not
reshape the asserts to match the code. SuperGrok is paid. Older pins
above stay.
The meters stay distinct: included SuperGrok period limits, SuperGrok
dollar credits, console team prepaid / console API credits, and team
postpaid Billing Credits.

- A SuperGrok dollar-credits pin (`MeterSource::DollarCredits`) and a
  known SuperGrok dollar-credits remaining show those dollars on the
  header. The header does not show the words `Limits and Credits`. It
  does not show team postpaid Billing Credits. It does not show console
  team prepaid. It does not show `limits N%`. When that remaining was
  not read, the header stays on the words `Limits and Credits`. It does
  not become `$0` or `limits 0%`. Named test:
  `header_shows_supergrok_dollar_credits_remaining_when_that_pin_is_set`.
  The fixture remaining is `$87.65`.
- A console pin (`MeterSource::Console`) and a known console team
  prepaid / console API credits remaining show those dollars. The
  header does not show the words `Limits and Credits`, team postpaid
  Billing Credits, SuperGrok dollar credits, or `limits N%`. The
  snapshot prepaid remaining wins over a different process-cache
  amount. When that remaining was not read, the header stays on the
  words. It does not become `$0` or `limits 0%`. Named test:
  `header_shows_console_credits_remaining_when_the_console_pin_is_set`.
  The fixture remaining is `$154.20`.
- `use_console` and a known console team prepaid / console API credits
  remaining show those dollars. `use_console` wins when a dollar-credits
  pin is also set, because that flag is what the next request spends.
  An unread console remaining stays on the words even when SuperGrok
  dollar credits were read. Named test:
  `header_shows_console_credits_remaining_when_use_console_is_set`.
  The fixture remaining is `$154.20`.
- Included SuperGrok period limits, when they are what the next request
  draws and the usage reading is known, still paint percent used
  (`limits 28%` in the personal fixture). A team-only JWT does not hop
  to the console API key and does not paint `limits N%` while it is
  not drawing included limits.
- `header_credits_slot_matches_the_team_postpaid_dollars_the_limits_card_shows`
  stays. It requires `$442.97` for team postpaid Billing Credits.
  `closed_plan_header_opens_limits_and_credits_without_a_false_percent`
  stays the fixture `$47.03`.
  `limits_mode_does_not_paint_limits_in_use_for_a_team_jwt_and_an_unread_meter_is_not_zero_percent`
  still forbids `limits 0%`, `limits 1%`, `Using limits`, and an unread
  meter painted as zero.
  `clicking_the_header_credits_chip_switches_the_next_request_to_included_period_limits_and_still_opens_the_card`
  stays. That click fixture does not seed a SuperGrok dollar-credits
  remaining, so the words `Limits and Credits` remain its click target.

**Transcript message colors (pinned 2026-10-07).** These sentences say what the transcript must paint. Do not reshape the asserts to match the code. The message body stays white. The left accent carries the color.

- The Operator's message body stays white. On DOGE that is `text_primary`, not `accent_user`. The left accent rail (`┃`) is Operator green, `accent_user` (`Rgb(0, 255, 0)` on DOGE). That rail stays present, including when the prompt is collapsed, because the body is still on screen. The composer caret and the operator rails stay Operator green. The mid-draft letter under the caret still uses `text_primary` on the empty blink half. Do not paint the caret magenta. Do not change that blink rule. Named test: `operator_message_text_stays_white_and_the_left_accent_is_green`. `doge_accent_user_is_pure_green_for_human` stays the palette proof that `accent_user` is pure green. `user_prompt_block_accent_is_static_human_rail` and `user_prompt_block_accent_is_green_rail_under_doge_default` stay.
- Chain of thought body stays white (`text_primary`). Its left accent, when the thought is open, is cyan, `accent_system` (`Rgb(0, 255, 255)` on DOGE). `accent_thinking` stays magenta (`Rgb(255, 0, 255)`) and is not that left accent. No new theme key was added. Named test: `chain_of_thought_text_stays_white_and_the_left_accent_is_cyan`.
- The Agent's response body stays white (`text_primary`). Its left accent, while the turn is active, is magenta, `accent_running` (`Rgb(255, 0, 255)` on DOGE). A finished turn does not keep a permanent rail. Named test: `agent_response_text_stays_white_and_the_left_accent_is_magenta`.

**Operator transcript wrap (pinned 2026-10-15).** These sentences say what the Operator bubble must paint. Do not reshape the asserts to match the code. SuperGrok is paid. The Operator transcript must show only the typed Operator text plus the image chip (`[Image #1]`). It must not paint `always_applied_workspace_rules`, skill catalogs, or other model-facing wrap. Named test: `operator_message_does_not_paint_injected_workspace_rules`.

**Use limits click and header figure (pinned 2026-10-07).** These sentences say what the screen must do. Do not reshape the asserts to match the code. SuperGrok is paid. The meters stay distinct.

- A left click on the painted words Use limits changes the card. The hit rect is the footer control that paints those letters, stored from the last paint. Esc, the close control, Exit, comment, and revise stay their own actions. The click writes MeterSource::Included and does not set use_console. It does not hop to the console API key. On a live personal session, and on a hard-expired personal session beside a Team JWT, the next request draws included SuperGrok period limits. The card shows Using limits. The Use limits control is gone because the choice was accepted. The card does not say included limits are not being drawn for the next request. When that meter's usage reading exists, the header shows percent used (`limits 28%` in the personal fixture and in the Team JWT click fixture). When that usage reading does not exist, the header does not invent `limits 0%`, `limits N%`, or `$0`. Named test: `clicking_use_limits_on_the_limits_card_is_handled`. The screen where the operator has not clicked Use limits stays `limits_mode_does_not_paint_limits_in_use_for_a_team_jwt_and_an_unread_meter_is_not_zero_percent`.
- While the next request spends a credit meter that has a remaining, the header shows those dollars. The words Limits and Credits are only the missing-reading label. The open Limits card and the header use the same remaining for that meter. The header does not invent $0 or limits 0%. Team postpaid Billing Credits, SuperGrok dollar credits, and console team prepaid / console API credits stay distinct. Named test: `header_shows_the_same_team_postpaid_figure_the_open_card_shows`. The fixture figure is `$442.97` when the next request is not drawing included SuperGrok period limits. `header_credits_slot_matches_the_team_postpaid_dollars_the_limits_card_shows` stays. These sentences are not a claim that the tests already passed.

**Limits card Personal and Business SuperGrok Heavy rows (pinned 2026-10-16).** These sentences say what the Limits card must paint. Do not reshape the asserts to match the code. SuperGrok is paid. The meters stay distinct. Matching day counts are not a shared pool.

The Business tab paints only the Business SuperGrok Heavy row. It does not paint Personal SuperGrok Heavy. Remaining percent on that row is that business identity's included Heavy weekly pool. SuperGrok dollar credits on that row are that identity's prepaid remaining, including known zero as `$0.00`. The reset line names days and hours from that business meter's own `nextReset` / `period_end`. Named test: `business_tab_paints_only_the_business_supergrok_heavy_row`.

The Personal tab paints only the Personal SuperGrok Heavy row. It does not paint Business SuperGrok Heavy. Remaining percent on that row is that personal identity's included Heavy weekly pool. When personal used is 100% and that reading is known, remaining is 0%. The reset line names days and hours from that personal meter's own `nextReset` / `period_end`. Named test: `personal_tab_paints_only_the_personal_supergrok_heavy_row`.

Each Heavy reset line names days and hours from that meter's own nextReset. Personal `Resets in: 6d 3h` and Business `Resets in: 6d 11h` are not the same clock. `earliest_reset_at` is not the Business tab's painted countdown. Named test: `each_heavy_reset_line_names_days_and_hours_from_that_meters_next_reset`. Keep `modal_content_includes_countdown_d_h_m_s`. Do not weaken it to days only. Do not reshape Use limits, team JWT, header credits, or Accounts list tests. A new Heavy row must not invent `$0` or `limits 0%` on unread Personal-tab fixtures.

**Plan reminder and plan-mode paths (pinned 2026-10-12).** These sentences say what those checks must do. Do not reshape the asserts to match the code.

The plan reminder puts open questions in Read this first. Named test: `plan_reminder_puts_open_questions_in_read_this_first`.

A named home `.agents/plans/` path is writable in plan mode. Named test: `named_home_agents_plans_path_is_writable_in_plan_mode`.

A repo `.agents/reports/` path stays refused in plan mode. Named test: `repo_agents_reports_path_stays_refused_in_plan_mode`.

**SuperGrok login pool, refused emails, Secret Service, and rate-limit hop (this wave).** These sentences say what those checks must do. Do not reshape the asserts to match the code. SuperGrok is paid. Fixtures use example.com only.

Session bus ingest queues under `$GROK_HOME/bus-ingest/` (directory). `outbox.jsonl` lives there.

Pager caller passes the bus refused list into login without `xai-grok-login` depending on `xai-grok-shell`. `login --pool` parses. Named test: `refused_list_reaches_login_through_caller_without_login_depending_on_shell`.

After a rate-limit hop, HTTP 400 on the new key is not a rate limit: return to the session credential. The session credential stays in rotation and is not dropped from stores. Named test: `rate_limit_hop_then_console_400_returns_to_session`.

After a rate-limit hop, if the console key and then the session credential are both rejected, fail with a message that names both labels. The session credential is not dropped from stores. Named test: `rate_limit_hop_then_both_rejected_fails_with_clear_message`.

The pool has no cap (#326, Dec 17, 2026). A fifth account is stored like the first four. Named test: `pool_stores_a_fifth_account_like_the_first_four`.

### Auth and pool contracts

Tests are contracts. Each line names the test that holds it (crate in brackets).

- **Write-back (#325).** A session that holds a valid login whose stored entry or keyring item is missing writes it back after one grace check, under the auth file lock. A deliberate logout in any session wins. The proactive wake is capped while a login is held. Tests: `in_memory_login_is_written_back_when_stored_entry_is_missing`, `in_memory_login_is_written_back_when_keyring_item_is_missing`, `write_back_waits_one_grace_check_so_a_logout_event_wins`, `deliberate_logout_in_another_session_is_never_written_back`, `proactive_wake_interval_is_capped_while_a_login_is_held` [login].
- **Adoption (#332).** A session without a login adopts one a sibling writes, within one stored-login check. The config reloader reads keyring secrets fresh, not from the process cache. A check_subscription answer with `meta: null` reads as not signed in. Tests: `session_without_a_login_adopts_one_a_sibling_writes_to_storage`, `fresh_read_sees_a_login_another_process_wrote_to_the_keyring` [login], `check_subscription_null_meta_reads_as_not_signed_in_not_a_parse_failure` [pager].
- **No pool cap (#326).** Tests: `pool_stores_a_fifth_account_like_the_first_four`, `pool_has_no_slot_cap` [login].
- **Same email replaces (#327).** Email is compared trimmed and case-insensitive. The new slot is written before the old one is removed; a leftover duplicate collapses to the newest on load. Tests: `adding_same_email_replaces_old_pool_slot`, `replace_writes_new_slot_before_removing_old_so_a_crash_leaves_one_login`, `leftover_duplicate_after_crash_is_collapsed_to_newest_on_load` [login].
- **Proactive refresh (#328).** Every slot refreshes at about 80% of its lifetime, with jitter. A failure backs off with a warning; only invalid_grant marks a slot dead. Tests: `refresh_is_due_at_about_80_percent_of_lifetime_with_jitter`, `failed_refresh_backs_off_and_keeps_slot_until_expiry`, `rejected_refresh_token_marks_only_that_slot_dead` [login].
- **Rotation (#322).** Each new turn starts on the next healthy slot; rebuilds inside a turn stay on it. Tests: `turns_rotate_across_pool_slots_instead_of_starting_on_slot_one`, `each_new_turn_starts_on_the_next_slot_and_rebuilds_inside_a_turn_stay_on_it` [login].
- **Test keyring.** Tests use the keyring service `grok-build-test-<pid>`, never the production one. Test: `tests_never_touch_the_production_keyring_service` [login]. Login tests never write the real unified.jsonl: `login_tests_never_write_the_real_unified_log`.
- **Login and pool stay separate.** Test: `login_and_pool_stay_separate` [login].
- **Pairing (#329).** Environment and email pairing is checked on every pool read and write. Test: `pairing_of_env_and_email_is_checked_on_every_read_and_write` [login].
- **Leader only (#330).** Every refresh-token exchange comes from the leader: the auth leader for logins (`auth_leader-<scope tag>.lock`), the pool leader for pool slots (`pool_leader.lock`). Followers ask the leader over its socket, even after a 401, and adopt the stored result. One refresh per token. A handover never doubles a refresh. Tests: `only_the_leader_calls_the_auth_server`, `n_sessions_cause_one_refresh_per_token_not_n`, `follower_on_401_asks_leader_instead_of_refreshing`, `leader_handover_does_not_stampede_auth_server`, `concurrent_expiry_across_sessions_makes_one_request`, `new_leader_takes_over_within_one_refresh_window_without_double_refresh`, `only_the_pool_leader_calls_the_auth_server_for_a_slot`, `concurrent_401s_on_one_slot_make_one_refresh`, `pool_leader_handover_does_not_stampede_auth_server` [login].
- **Retry-After (#330).** A Retry-After of 10 s or less is waited out inside the call; a longer one ends the call and is passed back. Test: `retry_after_is_honored` [login].
- **Rotated refresh token (#330).** A refresh returns its login only after the rotated refresh token is stored. If the store fails, the call fails, the session keeps the rotated token in memory, and the spent token is never sent or adopted again. Test: `rotated_refresh_token_is_persisted_before_use_and_old_one_never_reused` [login].
- **Leader verdict (#330).** When the leader gets invalid_grant, its reply says Rejected, and the follower treats the login or pool slot as dead the same way the leader does (it adopts a newer stored token if there is one, otherwise it clears the login). Other permanent failures reach the follower as themselves; temporary ones stay temporary. Only invalid_grant marks a pool slot dead; invalid_client and other terminal errors are Failed. Tests: `follower_gets_rejected_when_the_leader_gets_invalid_grant`, `pool_follower_gets_rejected_when_the_leader_gets_invalid_grant`, `only_invalid_grant_reaches_a_follower_as_rejected` [login], `only_invalid_grant_marks_a_pool_slot_rejected` [shell].
- **Pool kept token (#330).** If storing a pool slot fails after the auth server rotated its token, the pool leader keeps the new token in memory and retries the store every 30 s and before any new exchange for that slot. It never sends the spent token again. Test: `pool_slot_rotated_token_whose_store_fails_is_kept_and_stored_later` [login].
- **Test isolation.** A test that needs a grok home, a unified log or the file credentials backend sets it for its own thread (`set_thread_grok_home_for_tests`, `redirect_this_thread_for_tests`, `force_file_backend_on_this_thread_for_tests`), not through the process-wide GROK_HOME or GROK_CREDENTIALS_FORCE_FILE that tests running in parallel share. Production never sets them. Tests: `a_thread_grok_home_applies_to_this_thread_only_and_ends_with_its_guard` [xai-dirs], `a_thread_log_holds_only_lines_from_its_own_thread` [telemetry], `a_pooled_session_turn_that_fails_over_writes_one_failover_line_to_unified_jsonl` [shell]. A shell child runs on its own worker thread (`run_shell_child`), so it inherits its spawner's per-thread test grok home there; otherwise a child's worktree landed under whichever home another test had set in GROK_HOME and vanished when that test's temp directory was deleted. Tests: `ordinary_spawn_disposes_worktree_when_only_remote_settings_enable_snapshot` and `ordinary_spawn_with_failed_metadata_write_persists_output_and_disposes_worktree` [shell] assert the worktree is under the test's own home.

Pool add and ordinary login refuse a listed email. Persist leaves the map empty. Empty refused list stores the same email. Named test: `pool_and_login_refuse_listed_email`.

Device-code sign-in calls `refuse_completed_login` before any `auth.json`, Secret Service, or pool persist. A listed example.com address is refused. Named test: `device_flow_refuses_listed_email_before_persist`.

Empty refused slice refuses nothing. Listed addresses match after trim and case fold. Named test: `refused_email_list_comes_from_config_and_empty_list_refuses_nothing`.

Skip of a listed email does not delete, rewrite, or move the `auth.json` entry. Named test: `refused_email_skip_leaves_auth_json_entry_untouched`.

Pool load skips a listed email for grok-oss use and does not delete the stored pool row or Secret Service items. Named test: `pool_load_skips_listed_email`.

Cached `ensure_authenticated_with_override` skips a listed email for grok-oss use and leaves `auth.json` and Secret Service items untouched. Named test: `cached_auth_skips_listed_email`.

`try_ensure_fresh_auth` and refresh must not bring a listed email back into grok-oss use. Named test: `fresh_auth_skips_listed_email`.

On rate limit, pool pick moves to the next usable account. Named test: `pool_rotates_on_rate_limit`.

A limited account is skipped until reset, then eligible again. Named test: `pool_skips_limited_account_until_reset`.

When every pool account is limited, the error names the earliest reset. Named test: `pool_all_accounts_limited_names_earliest_reset`.

Pool load does not rewrite an old `auth.json` that has no `{base}::pool::` keys. Named test: `pool_reads_old_auth_json_without_changes`.

Refresh of one pool account does not overwrite another. Named test: `pool_refresh_does_not_overwrite_another_account`.

Pool details live in `supergrok_pool.json`. Secrets live under `supergrok-pool:{user_id}` and `supergrok-pool:{user_id}#refresh_token`. `auth.json` does not grow `{base}::pool::` keys. Named test: `pool_is_not_in_auth_json`.

Missing or empty `refused_sign_in_emails` parses as an empty vec. Named test: `refused_sign_in_emails_missing_or_empty_parses_as_empty_vec`.

`email_is_refused` trims and ignores case. A blank list entry refuses nothing. Named test: `email_is_refused_trims_and_ignores_case`.

Secret Service round-trip for session key `supergrok-session:user@example.com`. Service label `grok-build`. Named test: `secret_service_round_trip_session_key`.

Secret Service round-trip for refresh token `supergrok-session:user@example.com#refresh_token`. Named test: `secret_service_round_trip_refresh_token`.

Secret Service down fails loudly on read and write. The secret does not land on disk. Named test: `secret_service_down_fails_loudly`.

A leftover file secret moves to Secret Service, is read back, then the leftover file is gone. Named test: `one_time_file_secret_moves_to_secret_service_then_file_is_gone`.

Empty `provider_credentials.json` still loads. Named test: `empty_provider_credentials_json_still_loads`.

Kernel keyring fallback is gone. Named test: `kernel_keyring_fallback_is_gone`.

Grok Build still reads the console API key from the `xai::api_key` `auth.json` scope. Named test: `grok_build_still_reads_console_api_key_from_auth_json`.

`just test-remote` drops `--workspace` when the filter names a package (`-p`, `--package`, or `--package=`). A filter that names no package still passes `--workspace`. Named test: `test-test-remote-package-filter-narrows-run`.

Accounts tab fixture is `user@example.com`. Named test: `accounts_tab_lists_every_stored_oauth_identity_and_the_console_api_key`.

**Pooled SuperGrok, session bus, and full TUI control (this wave).**
These names are contracts. Do not reshape asserts to match the code.
SuperGrok is paid. This wave says **included SuperGrok period limits**.
Never call SuperGrok free. grok-oss limits output is a client printout,
not xAI billing truth. Older pins above stay. Dual-pin: user-guide
[`25-limits.md`](crates/codegen/xai-grok-pager/docs/user-guide/25-limits.md),
[`28-session-bus.md`](crates/codegen/xai-grok-pager/docs/user-guide/28-session-bus.md),
[`02-authentication.md`](crates/codegen/xai-grok-pager/docs/user-guide/02-authentication.md).

Gate 0:

- `new_build_reads_current_auth_json_pool_file_and_snapshot`
- `old_reader_still_parses_files_written_by_new_build`
- `migration_runs_once_and_keeps_single_login_usable`
- `migration_never_deletes_a_secret_service_item`

Stream A:

- `pooled_mode_is_on_when_pool_has_a_usable_account`
- `pooled_mode_has_no_primary_account`
- `single_login_mode_unchanged_without_pool`
- `single_login_kept_on_disk_in_pooled_mode`
- `switching_back_to_single_login_loses_nothing`
- `login_pool_writes_only_pool_file_and_pool_secrets`
- `login_pool_of_current_login_account_leaves_auth_json_unchanged`
- `pool_add_current_login_copies_without_touching_auth_json`
- `use_personal_in_pooled_mode_changes_nothing`

Stream B:

- `pool_pace_is_used_share_minus_elapsed_share`
- `pool_total_averages_each_accounts_own_window_when_resets_differ`
- `pool_account_without_reading_is_unknown_and_left_out_of_total`
- `pool_hundred_percent_reading_does_not_mark_used_up_or_hop`
- `pool_unified_billing_counts_once_in_total`
- `only_the_limits_leader_calls_xai_with_many_sessions_open`
- `limits_leader_polls_every_pool_account_once_per_hour`
- `next_process_becomes_limits_leader_when_leader_exits`
- `dead_limits_socket_file_is_replaced_by_new_leader`
- `limits_socket_is_mode_0600`
- `old_binary_document_read_still_works_on_limits_socket`
- `leader_keeps_limits_snapshot_json_fresh_for_old_binaries`
- `concurrent_refresh_requests_share_one_poll`
- `other_sessions_read_pool_usage_without_calling_xai`
- `force_refresh_polls_every_pool_account_once_even_with_many_sessions`
- `pool_429_backs_off_only_that_account`
- `agent_leader_serves_pool_usage_over_control_command`
- `pool_usage_works_without_the_agent_leader`
- `limits_pool_json_and_toon_use_the_same_field_names`
- `limits_pool_without_refresh_makes_no_network_call`
- `bus_limits_is_a_read_method_without_allow_act`
- `look_shows_pool_limits_line_from_shared_snapshot`
- `limits_json_schema_version_1_is_unchanged`

Stream C:

- `pooled_failover_walks_all_four_accounts_then_console_key`
- `pooled_account_limited_by_a_429_is_skipped_on_the_next_request`
- `pooled_account_is_used_again_after_its_reset`
- `all_pool_accounts_limited_names_earliest_reset_and_uses_console`
- `real_402_on_a_pool_account_hops_like_the_single_login`
- `client_printout_100_percent_does_not_skip_a_pool_account`

Stream D:

- `leftover_file_entry_already_in_secret_service_is_dropped_at_startup`
- `leftover_file_is_deleted_when_last_entry_is_swept`
- `secret_service_down_keeps_leftover_file_and_does_not_read_it`
- `no_production_write_creates_provider_credentials_json`
- `no_grok_home_file_holds_a_credential_value`

Stream E:

- `bus_cancel_kills_named_child_through_l1_socket`
- `bus_cancel_without_child_cancels_l1_turn`
- `bus_cancel_needs_allow_act`
- `subagents_rows_show_state_secs_and_secs_since_tool_call`
- `bus_transcript_child_reads_a_nested_agent`
- `bus_key_reply_reports_effect_after_tui_applies_it`
- `bus_single_escape_reports_cancel_needs_second_press`
- `bus_unknown_key_name_is_refused`
- `named_act_reply_effects_use_the_spec_labels`
- `bus_interject_while_children_running_reports_its_effect`
- `bus_queue_on_idle_l1_starts_a_turn`
- `bus_queue_while_turn_running_waits_for_turn_end`
- `look_shows_state_secs_and_secs_since_tool_call`
- `long_thinking_event_after_threshold_without_tool_call`
- `long_thinking_never_cancels`
- `look_works_while_a_plan_is_shown`
- `look_shows_pool_limits_line_from_shared_snapshot`
- `bus_limits_is_a_read_method_without_allow_act`

Stream F:

CLI `queue-list`, `controls`, and `press` call the live F1 helpers when AppView is bound. Live press `effect` is `control_applied` or `none`. Empty live effects report `applied: false`. Queue acts, `pause`, and `soft-stop` use the same live AppView path when it is bound. Live queue acts report `applied` plus `n_effects`. When AppView is not bound, `queue-list` and `controls` still print a reply from the empty live view. `limits` stays a snapshot read and does not need AppView. Frozen look `--depth 1` TOON descendant keys stay `{id,layer,parent,state,tool,elapsed}`. Extra Stream E fields stay in JSON and look prose. That dispatch is not a green claim. Older names stay.

- `bus_queue_list_shows_local_and_shared_rows_in_display_order`
- `look_shows_queue_rows_and_count`
- `bus_queue_cancel_removes_the_row_like_the_cancel_button`
- `bus_queue_edit_replaces_text_like_the_edit_button`
- `bus_queue_send_now_interjects_like_the_send_now_button`
- `bus_queue_move_reorders_rows`
- `bus_queue_clear_empties_the_queue`
- `bus_queue_act_refuses_a_stale_index`
- `bus_queue_acts_need_allow_act`
- `bus_pause_on_twice_changes_nothing_the_second_time`
- `bus_soft_stop_sets_state_and_look_shows_it`
- `every_visible_control_has_a_bus_control_id`
- `bus_press_dispatches_the_same_action_as_a_click`
- `bus_press_plan_approve_needs_allow_plan_approve`
- `bus_press_tool_permission_needs_allow_approve`
- `mcp_serve_bus_lists_queue_list_and_controls_read_tools`
- `operator_keystroke_still_preempts_press`

**Rules (not product class numbers):**

- **`FORK_PATHS` restore is docs and scripts only.** Product seams inside
  `xai-grok-*` survive onto only via cherry-pick plus cargo tests.
  `grok-nix-helper assert-process-pins` proves files exist. It does not prove
  contracts.
- **A chrome-only inventory is a failed land.** Paint screenshots of rails
  and four idle plan CTAs do not prove hop keys, `/spend` ingest, unread config,
  first-token `grok-oss`, last-session, or skills-not-Python.
- **Paint-only bubble copy is a failed land.** Click-to-copy tests must
  still exist.
- **Product skills reintroduced as a Python runtime is a failed land.**
- **Catalog hook (process improver):** recon agents walk these classes in
  [`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md).
  A sibling name-existence check (not this file, not `REQUIRED_FILES`) may
  later fail if a required-land identifier has no matching `fn`. Path assert
  stays files-only.

**Steps** (procedure; do not mix these into the 1-7 product count):

1. Run `just upstream-assert-process-pins` (or
   `grok-nix-helper assert-process-pins HEAD`). Files and light sniffs only.
2. Run the named cargo filters for the **seven product classes** below, plus
   the extra proven restack-droppable classes. Use existing test names. Do
   not invent a filter that is not in the tree. Do not list an identifier
   that has no matching `fn`.
3. `rg` each required identifier for a matching `fn`. A named filter with no
   matching `fn` is a failed land.
4. **Helper-green is a failed land.** Forbidden as proof: a `--version` test
   that only checks stdout contains the substring `grok`; catalog-exists
   without paint; schema-exists without `/spend` ingest; serde `hide_header`
   without a `/settings` row and a runtime reader; rank helpers without
   `sampling_config` hop keys; bundle still has `memory.py`.
5. Dogfood screenshots (rails, four idle plan CTAs, compact included SuperGrok period
   limits meter, SIGUSR1 after a failed install) stay an operator check
   after those `fn`s exist. They are not the only check. This inventory does
   not claim live TUI dogfood.

**Seven product classes** (must match the catalog; each proven by a named
cargo `fn`):

1. **CLI identity.** The product command is **grok-oss**. `grok-oss --version`
   first token is `grok-oss`, not bare `grok`. Resume and relaunch hints are
   `grok-oss --resume`. Welcome / tutorial badges say Grok OSS.
2. **Config is a surface, not a field.** A toml field that deserializes is
   not shipped if `/settings` has no row and no runtime reader. Restack lost
   unread keys (`hide_header`, always-expand thinking, plan park, worktrees,
   ASCII scrub at launch, bubble copy) and leftover `/settings` rows plus
   DOGE in the theme picker.
3. **Token Economy ledger `/spend` (extra SQL, not SuperGrok dollar credits).**
   `$GROK_HOME/grok_oss.db` is the Token Economy ledger, not the session
   store. Schema v1 surviving is not enough. `/spend` must ingest
   `usage.jsonl` and write `reconciliation_run` (not
   `DoubleEntryReport::default()`).
4. **DOGE / Surmount chrome.** A theme file existing is not paint. Land must
   keep paint/render tests for human green rails plus box caret, magenta
   model / running agent, the weekly limits chip (`limits 28%`, hover
   `72% left`, click opens Credits and Limits), the titled composer frame
   (`prompt_border_active` white, yellow title only), and the four-CTA idle
   plan panel (Clarify only after Comment). One grok-oss session calls the
   billing APIs at most once a minute. Other sessions ask that session. If
   it exits, exactly one successor calls. A failed fetch says not available.
   SuperGrok is paid. Tests:
   `status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining`,
   `clicking_the_chip_opens_the_card_and_the_limits_tab_shows_ahead_or_behind_a_linear_week`,
   `credits_tab_shows_personal_credits_separate_from_console_api_credits_and_a_failed_fetch_is_not_a_balance`,
   `use_credits_spends_console_api_credits_while_limits_remain_and_does_not_spend_personal`,
   `real_402_uses_console_api_credits_when_available_and_a_100_percent_printout_does_not`,
   `both_limits_and_console_api_credits_exhausted_shows_days_hours_minutes_until_reset`,
   `second_session_asks_the_first_over_ipc_and_does_not_call_the_api`,
   `forced_refresh_inside_one_minute_does_not_call_the_api_again`,
   `when_the_first_session_exits_exactly_one_successor_calls_the_api`.
5. **Dual-auth hop after included SuperGrok period limits are full.** Rank
   helpers are not hop. `sampling_config` must fill console failover after
   those included limits are full, and must omit it while they still have
   room. Includes personal SuperGrok JWT as the paying identity while that
   login exists and personal included SuperGrok period limits have room
   (Team JWT omitted; that JWT settles Billing Credits). Operators switch
   SuperGrok identity with use-personal / use-business on
   `$GROK_HOME/limits_pins.json`. No new `[auth]` keys. Stock
   `preferred_method = "api_key"` still pins console. Also: any stored
   SuperGrok login with included remaining before SuperGrok dollar credits,
   sibling included before SuperGrok dollar credits, and the one-process
   hourly limits file lock (HonorTtl at most once an hour per machine;
   ForceRefresh still fetches). Do not flatten remaining to zero from usage
   percent 100 plus missing SuperGrok Heavy. Never invent used-up included
   SuperGrok period limits. Fail-open: a client 100% / remaining 0 /
   SuperGrok dollar credits $0 printout must not mark SuperGrok used up or
   hop to console. Real SuperGrok HTTP 402 after that request failed can
   still leave SuperGrok. SuperGrok Heavy ranking optional label is not this
   class. SuperGrok is paid.
6. **Last-session on start.** Interactive `grok-oss` opens the remembered
   last session for this working directory. It does not land on Welcome
   first.
7. **Product skills are not a Python runtime.** Tool work is a named Rust
   function, an ACP tool, or a shipped CLI bin of that function. Skills
   must not generate arbitrary Python or Bash payloads and then exec them.
   A restack that installs non-excepted Python under product skills, that
   drops the Rust intercept for the allowlisted stub names `memory.py` /
   `validate-plan.py` / `session_reader.py`, or that drops the CLI bins
   `grok-oss-implement-memory` / `grok-oss-plan-validate` /
   `grok-oss-session-reader`, is a failed land. grok-oss intercepts those
   stub names and bins to Rust. Grok Build compatibility is those bins, not
   a second Python runtime. Office/docx/pptx/xlsx/pdf scripts and those
   three allowlisted stub **names** are the only exceptions. Host
   `~/.agents/skills` is operator-owned and is not this class. User-guide
   `08-skills.md` must keep that sentence. grok-oss sqlite session/work
   ids are ULIDs; UUID stays the Grok Build / ACP wire id.

After restack the required classes are **all seven** above: CLI branding,
`/settings` plus unread config, Token Economy ledger `/spend`, DOGE/chrome
paint, dual-auth hop after included SuperGrok period limits are full,
last-session on start, **and** product skills are not a Python runtime.

**Extra proven restack-droppable classes** (named cargo tests exist; a land
that drops them while keeping the seven is still a seam loss):

Those named tests are already listed under Product, Chrome, File-level
infer-from-path verify, and ACP per-path write lock. Do not relist them
here. Dropping them while keeping the seven classes is still a seam loss.
Schema v7 tables must not drop `/spend` v1. Paint-only bubble copy is a
failed land. Clickable Approve must not drop the Operator-box prompt.
`/rebuild` is SHA-aware. Leader drain is not that persist path. See
§ *Wasted human time*. Do not delete or weaken those tests in recon,
onto, import, or join.

**Not a cargo land class:** rustc 1.99.0 (file pin only;
`rust-toolchain.toml` not in `FORK_PATHS`). Stuck-retry **pager** chrome is
not fully proven. Token Economy `/settings` table rows are not a proven
land class. CLI `grok-oss rebuild` is clap-wired (`rebuild_subcommand_parses`).
`/economic-mode` is not a live BuiltinAction. SuperGrok Heavy ranking
optional label is not implemented. Empty `models_cache.json` miss has no
named test. Live hop, live Business remaining, and live TUI dogfood are
not this checklist.

## Upstream regression filters

**Process pins** survive import via `FORK_PATHS` restore +
`assert-process-pins` (path presence and light content sniffs). That gate does
**not** prove product behavior inside shared `xai-grok-*` crates.

**Product seams** live inside those crates. They survive onto only through
**cherry-picks / conflict resolve** and stay honest through **named cargo
tests**. After recon, run the assert, then the seven-class land checklist,
then the name-existence check. `just check` cannot fail a deleted catalog
test. Deleting a red catalog test is not a restore. Paint is one of seven
land classes, not the whole land.

Full filter catalog (why each exists + every residual Validate honesty block):
[`doc/dev/upstream-regression-filters.md`](doc/dev/upstream-regression-filters.md).
Open residual still points at the same commands under RESIDUAL § *Validate
honesty* (D0 can demote; the catalog is durable).

The command list for each class lives in that catalog. Do not copy it here.
After recon, run `just upstream-assert-process-pins` (or
`grok-nix-helper assert-process-pins HEAD`), then the seven-class filters in
the catalog, then `rg` each identifier for a matching `fn`. `just check` is
the full gate before push. It does not replace a missing catalog `fn`.

Leader drain is not the `/rebuild` TUI persist path. An empty
`models_cache.json` miss is not the `from_config` cold-catalog filter. Do not
add a filter name that has no matching `fn`. That includes
`retry_chrome_soft_reconnects_*`, `shell_collision`, and
`default_title_items_include_agents`. Oh My Pi is not in this tree.






## CI and local quality

**CI is for checks only**: never build a shippable release package in GitHub
Actions (supply-chain boundary). Humans package from a trusted tree when ready.

| Command | Role |
|---------|------|
| **`just check`** or **`just ci`** | Full Nix local gate (flake-meta + prep + fmt/clippy/tests): **run before push**. Uses Nix on this machine or configured builders. This is not host cargo. The remote gate is `just check-remote`. |
| **`just check-local`** | Host cargo gate when the VPS is down. Runs `cargo fmt --all -- --check`, then workspace `cargo clippy --all-targets --locked` with `-D warnings`, then `cargo nextest run --workspace --locked`, then `cargo test --doc --workspace --locked`. Nextest compile and link, and doctest `--jobs`, cap at 4 (`CARGO_LINK_JOBS`). The recipe body does not run flake-meta, nix build, or the remote recipes. `just check` / `just ci` still use Nix. Remote remains `just check-remote`. Named test: grok-nix-helper `justfile_contracts` `just_check_local_is_cargo_only_and_does_not_nix`. |
| **`just check-remote`** | Optional. Rsyncs a filtered source snapshot to `/home/nixbuilder/grok-oss-src` (`rsync -a --delete --exclude target`; changed files only; never a cargo `target` directory) and runs flake metadata there. Then runs the same full cargo gate as `just check` / `just test` on that machine: `cargo fmt --all -- --check`, then workspace clippy as `cargo check --workspace --all-targets --locked` with `RUSTC_WORKSPACE_WRAPPER=clippy-driver` and warnings denied, then `cargo nextest run --workspace --locked`, then `cargo test --workspace --doc --locked`. Incremental cargo output stays at `/home/nixbuilder/grok-oss-target` on the builder (`CARGO_TARGET_DIR`, `CARGO_INCREMENTAL=1`), outside the synced tree so rsync `--delete` does not ingest it. This recipe does not zstd or upload `target`, and it does not `nix build` `#workspace-cargo-quality` (that derivation discards the compile when the source hash changes). `nix develop` of `path:/home/nixbuilder/grok-oss-src` supplies cargo, rustc, clippy, nextest, bubblewrap, and util-linux. The CI shell does not include python3. The cargo steps re-exec under bubblewrap with a private `/tmp` and a regular `/etc/hosts`. They bind the host `/etc/passwd` over the overlay copy, because that copy is owned by the builder user. They keep only `/nix/store` entries on `PATH`, which is where `unshare` has to be found. Built-in devbox re-execs bubblewrap even when `/data` is absent, so Landlock still applies inside that sandbox. They unset `SSH_CONNECTION`, `SSH_TTY`, `SSH_CLIENT`, and `ET_VERSION` so the batch is not treated as a remote terminal. The dev shell linker is the Nix wrapper. That wrapper finds Scrt1.o and reports `collect2: impure path used in link` when `NIX_ENFORCE_PURITY` is 1 and the link output is outside a Nix build directory. Those cargo steps keep the wrapper and set `NIX_ENFORCE_PURITY=0`. An unwrapped gcc cannot open Scrt1.o. The receipt is `/home/nixbuilder/grok-oss-target/quality-summary.txt` (fmt, clippy, the nextest `Summary [` line, doctests). A missing summary line exits 2. rustc requires that builder's `surmount-remote` feature and must not run on the caller. This laptop never auto-detects `surmount-remote`; the host machines file must advertise it. The preflight still requires that feature and will not fall back to rustc on this laptop. Compile jobs are 64. Link jobs are 32. Raising nix-daemon MemoryMax is operator-owned. `--jobs` is after the subcommand (`cargo check --jobs`). cargo 1.97 has no global `cargo --jobs`. Quality does **not** run `cargo clippy` (external dispatcher; a 1-token jobserver then ignores `--jobs`). Workspace lint is `cargo check` with `RUSTC_WORKSPACE_WRAPPER=clippy-driver` under GNU make `-j$CARGO_BUILD_JOBS` (after dropping `MAKEFLAGS` / `CARGO_MAKEFLAGS` / `MFLAGS`). One clippy-driver is still one typeck thread; independent crates share that jobserver. The cargo profile is **dev**, the same profile as local `just test-clippy`, not a release check. Force-remote exports `NIX_SSHOPTS` with this account's known_hosts (host-key checks stay on) and copies that host key into the builders line so nix-daemon SSH can verify the builder. Missing builders, a missing known_hosts entry for the machines-file host, or SSH to Host surmount-1 exits 2 with no local cargo fallback. User SSH to Host surmount-1 alone is not enough. GitHub Actions must not use this recipe. Agents may run this recipe (pinned 2026-09-02; one live run at a time; wait for the file lock; do not restart at five minutes). |
| **`just test-remote`** / **`just cargo-remote`** | Named cargo on that same remote builder. `just test-remote <filter>` does not locate a local grok-nix-helper binary. An empty filter and `--no-run` exit 2 on this laptop before any remote work. A named filter rsyncs source the same way as `just check-remote`, then runs `cargo nextest run --locked` inside `nix develop` on the builder with the filter appended. `--workspace` is dropped when the filter names a package (`-p`, `--package`, or `--package=`). A filter that names no package still passes `--workspace`. Named test: `test-test-remote-package-filter-narrows-run`. It does not run fmt, clippy, doctests, or the unfiltered quality suite, and it does not realize `.#workspace-cargo-named-test`. `just cargo-remote` still takes kind `test`, `nextest`, `clippy`, `build`, or `check`, then the filter, through `grok-nix-helper remote-named-cargo` and `.#workspace-cargo-named-test` (reuses `workspaceCargoArtifacts`). Tests execute; not compile-only `--no-run`. Do not raise Nix max-jobs. GitHub Actions must not use these recipes. Agents must not run `cargo test` / `cargo clippy` / `cargo build` / rustc on this laptop for grok-oss. Agents must not run `just test-remote` / `just cargo-remote` unless the operator whitelist those in the same words. Agents may run `just check-remote` (pinned 2026-09-02; one live run at a time; do not restart at five minutes). The operator owns the VPS builder (pinned 2026-08-25). When a session is explicitly told to run one of those recipes as proof, it must start them as a background job with a long wait (timeout 0 or at least twenty minutes). A five-minute foreground wait that SIGKILLs a still-running VPS compile, then starts the same recipe again, is a failed wait policy (pinned 2026-08-28). Nested grok-oss agents inherit production bash wait policy (auto-background at the wait cap, ten-hour foreground ceiling). |
| **`just test`** | Quality suite without re-running full flake prep |
| **`just build` / install** | Optional release-style package (not CI) |
| **`just install-gated`** | Install after quality (#331). Holds the suite file lock, then runs `cargo fmt --all -- --check`, workspace `cargo clippy --all-targets --locked` with `-D warnings`, `cargo nextest run --workspace --locked`, and `cargo test --doc --workspace --locked`, each under `nice -n 19` with 4 jobs. The recipe runs under `set -euo pipefail`, so the first non-zero step stops it before the release build and the install. Only when every step exits 0 does it run `just install`. `just install` copies the current `${CARGO_HOME:-~/.cargo}/bin/grok-oss` to `grok-oss.prev` (`cp -p`, permissions kept) before it installs the new binary. Quality runs install with `just install-gated`, never with a script that keeps going after a failed step. Contract: `just test-install-gate`. |

GHA quality job: flake-meta → ci-prep → `just test` (see `.github/workflows/ci.yml`).
There is **no** `ci-quick` or `ci-host` recipe.

**The operator owns the VPS builder (pinned 2026-08-25; check-remote
whitelist 2026-09-02).** The `just check-remote` and `just test-remote`
rows above are the rule. Do not start a second `just check-remote` on
the same drv or leftover list. Competing nix on this laptop still means
wait or skip. Dual-pin: [`AGENTS.md`](AGENTS.md) hard constraint
3b-remote-check.

**`just require_system` does not need a prebuilt grok-nix-helper (pinned
2026-08-26).** It is a justfile CI_SYSTEM/uname check, the same map as
parse-time `system :=`. **`just check-remote` / `just require_remote_builder`
must not `nix build .#grok-nix-helper`.** Preflight is justfile/uname/SSH
(builders file, known_hosts, inject `GROK_NIX_REMOTE_SYSTEM_FEATURES` or
live BatchMode). **`just nix_retry` / `just flake-meta` / the `just
check-remote` metadata step must not require `grok_nix_helper_bin`.** The
live `nix_retry` body is the justfile recipe (argv exec of `"$@"`,
fail-fast on quality/SSH, force-remote flags). Missing helper must not
fail `just check-remote`. The operator can run that gate on a dirty tree
without first realizing the helper and without `GROK_NIX_HELPER` set. Do
not tell them to realize the package first. `just check-remote` exports
`GROK_NIX_FORCE_REMOTE=1` before `require_remote_builder` so later
`nix_retry` is force-remote. `grok_helper` must not exec an empty path.
Later recipes that still need the helper (`cargo-remote`, recon) locate
`GROK_NIX_HELPER`, PATH, `result/bin`, or crate target only. `just test-remote`
does not locate that binary. A named filter uses the `just check-remote`
builder nextest path and passes the filter through.

**Quality nextest compile/link jobs (pinned 2026-08-26).** Workspace
clippy/check compile jobs are 64. `cargo nextest run` compile and
link uses `--build-jobs` with link jobs at 32 (`CARGO_LINK_JOBS`). Named
`just test-remote` nextest and `cargo test` use that same cap.
`just nix_retry` retries a linker SIGKILL (`ld returned 137`) as infra.
A real rustc `could not compile` without `ld returned 137` still
fail-fasts. Do not drop `--locked`. Do not skip
`test_leader_death_repro`. Raising nix-daemon MemoryMax is
operator-owned on the VPS.

**Quality order: cargo fmt, then clippy, then tests (pinned 2026-08-26).**
`workspace-cargo-quality` and local `just test` run in this order.
`just check-remote` runs that same order on the builder. The target path
and the purity rules are in the `just check-remote` row above. First
`cargo fmt --all -- --check`. Then clippy on
everything the gate compiles: workspace `--all-targets` (members include
`cargo-mem-guard` and `grok-nix-helper`, so a helper `E0106` fails here,
not in a late `cargo test`). Quality clippy stays `cargo check`
with `RUSTC_WORKSPACE_WRAPPER=clippy-driver` under the GNU make
jobserver (not the `cargo clippy` dispatcher). Local `just test-clippy`
uses `cargo clippy --workspace --all-targets`. Then workspace
`cargo nextest run`, then `cargo test --workspace --doc`. Workspace
nextest covers those member crate tests. Do not add a late
`cargo test --manifest-path`. Do not allow-lint. `--locked` stays.
`just check-local` uses that same cargo order on this host (fmt, then
`cargo clippy --workspace --all-targets --locked` with `-D warnings`,
then nextest, then doctest) and does not use Nix. Named-test
(`just test-remote` / `just cargo-remote`) is one cargo kind
plus a filter, not this full chain. Named tests in grok-nix-helper
`justfile_contracts`:
`workspace_quality_fmt_then_clippy_then_nextest_and_helper_tests`,
`workspace_quality_source_matches_just_test`,
`just_test_clippy_lints_all_targets`,
`just_check_local_is_cargo_only_and_does_not_nix`.

**`just update` (pinned 2026-08-27).** Refresh locks without compiling:
the one workspace `Cargo.lock`, then `flake.lock`. Does not run
`just check-remote`. Quality still runs `--locked` after that. Named
test: `just_update_refreshes_workspace_and_flake_locks`.

**Quality `cargo fmt --check` is a hard miss.** `workspace-cargo-quality`
runs `cargo fmt --all -- --check` first. rustfmt `Diff in` is a quality
fail, not a flake 502. File-level rustfmt on the written `.rs` is how
agents keep that gate green. See § *File-level infer-from-path verify*.

**PATH hermeticity (CI / low-mem):** with `CI_LOW_MEM=1`, `cargo-ci` enters
`nix develop .#ci`, then `grok-nix-helper hermetic-path` rebuilds `PATH`
from **`/nix/store` bins only** (ci-tools + stdenv: rustc, nextest, mold, git,
rsync, coreutils, ...). Host desktop tools (`pw-record` / `parec` / `arecord`,
...) are not visible to quality tests, matches headless GHA. Interactive
`just dev` / default shell keep impure host `PATH`. Audio recorders are
intentionally **not** in `ci-tools`. The CI shell does not include python3, and LSP, cgroup, and MCP tests run Rust binaries and do not spawn python3. Escape hatch: `GROK_CI_ALLOW_HOST_PATH=1`.
Closest GHA repro: `CI_LOW_MEM=1 CI_SYSTEM=x86_64-linux just ci`.

## Versioning and “am I up to date?”

| Idea | Practice |
|------|----------|
| **Upstream owns the package version number** | Keep lockstep with the upstream tree we track (`CARGO_PKG_VERSION`) |
| **Our identity is the git revision** | Binary shows **upstream version + short git SHA** (a git object id, not a download FOD hash) |
| **No second release train** | No Surmount stable/alpha channel mirroring SpaceXAI |
| **No default xAI auto-update** | Would advertise official `grok` builds |

Illustrative only (not necessarily this checkout):

```text
grok-oss <upstream-version> (<short-sha>)
```

```bash
grok-oss --version
grok-oss update --check          # vs github.com/SurmountSystems/grok-oss main
grok-oss update --check --json
```

`SOURCE_REV` at the repo root is a **monorepo export pin** (full upstream-side
SHA recorded for the tree we absorbed), not a substitute for “what is HEAD.”
That SHA is a git object id. It is not SHA-1 hashing of a tarball and not a
Nix FOD pin. New download / FOD verify is SHA-256 or minisign. `/rebuild`
checks the installed binary with `--version`, then compares that identity.

If behind: from a checkout run TUI **`/rebuild`** (wired, SHA-aware peer
relaunch, persist plus self re-exec), or CLI **`grok-oss rebuild`** (same
compile-and-signal core, no self re-exec). Named parse test:
`rebuild_subcommand_parses`. Do not use the official
`curl https://x.ai/cli/install.sh` path (that installs upstream **`grok`**).

## Multi-session rate limits

Concurrent `grok-oss` processes share cooldowns under `~/.grok/rate_limits/`
(`grok-rate-limit`). On HTTP 429-style limits, the strictest wait wins across
processes. Before a sample, the sampler consults that store and waits if a
cooldown is live, so many windows on one machine do not stampede one SuperGrok
identity. File lock JSON is enough for that C1 case; do not add a daemon unless
the file lock is proven racy. Filenames fingerprint the bearer (never the raw token).
This path is not the exhausted-credit memo, not included SuperGrok period
limits, not SuperGrok dollar credits, and not console team prepaid. A 100%
client printout must not mark SuperGrok used up. Matching `nextReset` is not
proof of a shared pool. Named test:
`peer_process_does_not_sample_during_shared_rate_limit_cooldown`.
Disable shared coordination with `GROK_DISABLE_SHARED_RATE_LIMIT=1`.

**Pool then console then session.** After a SuperGrok HTTP 429, grok-oss
tries the next usable pool account, then the console API key, then
returns to the session credential (rotate-to-end). Skip listed emails
and currently limited accounts. Remember limited until reset. If every
pool account is limited, name the earliest reset. Console HTTP 400 after
that hop is not a rate limit: return to session and skip remaining
failovers. If the session credential is also rejected, fail with a clear
message. The session credential stays in rotation and is not dropped from
`auth.json` or Secret Service. This is not the included SuperGrok period
limits hop, not leftover SuperGrok HTTP 402 credit hop, and not the
`grok-rate-limit` peer-process file lock cooldown. Named tests:
`rate_limit_hop_then_console_400_returns_to_session`,
`rate_limit_hop_then_both_rejected_fails_with_clear_message`,
`pool_rotates_on_rate_limit`, `pool_skips_limited_account_until_reset`,
`pool_all_accounts_limited_names_earliest_reset`.

Product HTTP paths that wait before send and observe on 429 (403 only when a
retry hint such as `Retry-After` is present):

| Class | Provider key shape | Examples |
|-------|--------------------|----------|
| Chat / inference | host + key fingerprint | sampler (xAI, SuperGrok proxy, OpenRouter, BYOK base URLs) |
| SuperGrok billing | proxy host + session fingerprint | `GET .../billing?format=credits`, auto-topup |
| Management API | management host + management-key fingerprint | prepaid, postpaid, usage series, key validation |
| Imagine image | host + fingerprint + `imagine` | `image_gen`, `image_edit` |
| Imagine video | host + fingerprint + `video` | `video_gen` start + poll |
| Voice STT | host + fingerprint + `voice` | streaming `wss://.../v1/stt` |
| Responses | host + fingerprint + `responses` | `web_search` |
| GitHub | logical `github` | OSS update compare |

Waits prefer server headers (`Retry-After`, then `x-ratelimit-reset`) over
hardcoded tier tables. Public docs (accessed 2026-08-03):

- [xAI rate limits](https://docs.x.ai/developers/rate-limits) (per-model RPS/TPM;
  Imagine image/video have separate RPS; Voice/Imagine tier increases via sales)
- [OpenRouter limits](https://openrouter.ai/docs/api_reference/limits) (honor
  `Retry-After` / `X-RateLimit-*` on 429)
- [GitHub REST rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)
  (primary + secondary; `Retry-After` / `x-ratelimit-reset`)

## Secrets

grok-oss uses Secret Service (service `grok-build`). Items:
`supergrok-session:{account}`, `supergrok-session:{account}#refresh_token`,
`supergrok-pool:{user_id}`, `supergrok-pool:{user_id}#refresh_token`.
A leftover file secret moves to Secret Service, is read back, then the
leftover file secret is dropped.

grok-oss does not keep SuperGrok `key` or `refresh_token` in the
`auth.json` blob. Grok Build still reads `xai::api_key` from `auth.json`.
grok-oss does not use a file mirror of `CredentialsStore`. grok-oss does
not keep a kernel keyring fallback.

`grok-oss login --pool` writes the pool file and Secret Service items.
`grok-oss login` without `--pool` is the personal slot.
`grok-oss login --api-key` is the console key.

grok-oss refuses listed emails and skips them for grok-oss use; it does
not delete those store items. grok-oss does not put `{base}::pool::` keys
in `auth.json`.

## Canonical repo

<https://github.com/SurmountSystems/grok-oss>

## License

Apache License 2.0: [`LICENSE`](LICENSE).
Third-party: [`THIRD-PARTY-NOTICES`](THIRD-PARTY-NOTICES).
