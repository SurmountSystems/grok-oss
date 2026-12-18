# Plan: Ship session bus 0015, put eyes on it, enforce 0016

## Read this first

B0 answers are recorded. Approve starts W-1 and F. Group 2 (B1) waits until the 0015 revision that makes TOON the socket wire is on disk at `~/Projects/surmount/specs`. Nothing in this list is still an open question. This session does not edit `~/Projects/surmount/specs`.

The Operator-named repo path `plans/bus-eyes-hardening.md` cannot be written while this plan panel is open. This file is the review copy. After Approve, the first L2 copies this body to `/home/hunter/Projects/surmount/grok-build/plans/bus-eyes-hardening.md`. A second copy is at `/home/hunter/.agents/plans/bus-eyes-hardening.md`.

Recorded Operator answers (2026-12-08):

- **Wire schema.** TOON is the socket wire schema. This overrides 0015 v0.1.0 Clause 4.2 item 16, Clause 4.9 item 4, the TOON term at line 70, Required Conformance item 6 (line 252), and Residual 6.6. Hunter's Surmount Specs grok-oss session is making that 0015 revision for Operator review, including the Lean `spec_check`. Group 2 (B1) waits until that revision is on disk at `~/Projects/surmount/specs`. W-1 and F do not wait. Frame delimiting is whatever that revision specifies. Do not invent a delimiter in this product tree.

- **Grok Bot path.** No tunnel and no network listener in this wave. Grok Bot runs `grok-oss bus <method>` on horizon through its Operator-approved local shell. `grok-oss mcp-serve bus` stays stdio-only (B5).

- **Audit log.** Path is `~/.local/state/grok-oss/bus-audit.jsonl`. Directory mode 0700, file mode 0600, append-only. Not `$XDG_RUNTIME_DIR`, because that is tmpfs and is cleared at logout and reboot. Horizon is not a shared host. The Clause 4.13 sandbox gates surmount-1 only and does not block B1 on horizon.

- **Eyes act tier.** `type` and `key` are act tier and need `[bus] allow_act`. `look`, `expect`, and `score` stay read tier. Remove `touch approve` from the CLI. Eyes never calls approve or deny. The Operator's first keystroke still ends eyes control. Touch labels that remain are revise, comment, and exit.

- **Launch order.** Approved as written, plus this split: E in group 3 is look, expect, and score. Group 4 is B3, then E2 (type and key), then B4, B5, B6. Group 2 is also gated on the 0015 revision on disk.

- **Structured Hierarchical Subagents.** Specification 0016 Clause 4.1 names the L0 through L3 set only. It never replaces the names L1, L2, or L3. Owned by Hunter's Surmount Specs grok-oss session. This session does not edit `~/Projects/surmount/specs` and does not run a stream N.

## Agent notes

Acceptance: a live L1 owns `$XDG_RUNTIME_DIR/grok-oss/<session>.sock` with mode 0600, directory 0700, `SO_PEERCRED` on every accept, bind-temp-then-rename, and a live `flock` on `<session>.lock` (specification 0015's name for that Unix lock). Socket frames are TOON as the revised 0015 defines them. `grok-oss bus sessions` matches `grok-oss running` for the live L1 set. `grok-oss eyes look` reads that L1 through the bus and prints TOON. After E, type and key fail closed. After E2, key and type reach the live TUI while eyes is attached and `[bus] allow_act` is true. The first Operator keystroke ends eyes. Eyes never answers Approve. `[bus] allow_act` and `[bus] allow_approve` default false. L2 and L3 get no socket. One `just check-remote` at a time, nice 19, after a landed wave. Named tests stay contracts. No commit, no push, no delete. Leave `~/Projects/surmount/surmount/` alone. No cargo on this laptop.

Estimates (wall from spawn to L2 report; nested tokens for that L2 plus its L3s):

| Job | Wall | Nested tokens |
|-----|------|----------------|
| W-1 Housekeeping | 40 minutes | 350.0k |
| F 0016 enforce + nice 19 | 1.5 hours | 1.0m |
| B1 socket + read methods | 2.5 hours | 2.0m |
| E eyes look, expect, score | 1.5 hours | 1.2m |
| B2 transcript + owns | 1.2 hours | 900.0k |
| B3 interject + queue | 1.5 hours | 1.1m |
| E2 eyes type and key | 40 minutes | 350.0k |
| B4 events ring | 1.5 hours | 1.1m |
| B5 `mcp-serve bus` | 1.5 hours | 1.2m |
| B6 approve + deny gates | 1.2 hours | 900.0k |
| One `just check-remote` per wave | 2.0 hours | 0 (runner, not nested sampling) |

Calendar at two L2s on W-1 and F: about 1.5 hours plus the first check. Bus waves after the 0015 revision lands: about 1.2 days of serial B1 then E+B2 then B3 then E2 then B4 then B5 then B6, with one check after each wave that ships product. Those day and hour figures are guesses from check-41 class gates, not a measured rate. E2's 40 minutes and 350.0k nested tokens are a guess.

Intended depth: one L2 coordinator per stream. That L2's first action is spawn an L3 implementer. After the land, that same L2 spawns one L3 reviewer. An L3 does not spawn. There is no L4. Model grok-4.6, xhigh. L2 and L3 specialist prompts use the same model. Reports under `~/.agents/reports/`. L2 does not grep, edit, or review.

Idle plan actions after present: Approve, Comment, Revise, Exit. Clarify is not idle.

### Launch groups

Approve starts group 1 immediately:

- L2 W-1 Housekeeping (also copies this plan body to `plans/bus-eyes-hardening.md`)
- L2 F 0016 enforce and `just check-remote` nice 19

Group 1 does not wait on the 0015 revision.

Group 2 starts when the 0015 revision that makes TOON the socket wire is on disk at `~/Projects/surmount/specs`:

- L2 B1 session socket and read methods

Group 3 starts when B1's L2 report says the socket, `SO_PEERCRED`, `sessions`, `look`, `subagents`, and `owns` client exist:

- L2 E eyes look, expect, and score on the bus (type and key fail closed)
- L2 B2 transcript deltas (B2's `owns` product if B1 shipped only the read stub; otherwise B2 is transcript only)

Group 4 is serial on the shared bus server files:

- L2 B3 interject and queue
- then L2 E2 eyes type and key
- then L2 B4 events ring
- then L2 B5 `grok-oss mcp-serve bus`
- then L2 B6 approve and deny

One runner L2 owns `just check-remote` then `just install` after a wave whose writers have landed. Writers do not start that recipe. Do not restart a live remote compile at five minutes.

B0 answers are recorded above. Hunter's Surmount Specs grok-oss session owns the 0016 Structured Hierarchical Subagents sentence and the 0015 TOON-on-wire revision. This session does not spawn a stream N.

## Context

Specification 0015 Session Bus (`~/Projects/surmount/specs/0015_Session_Bus.md`, v0.1.0 20261024) is spec-only in this product tree. Verified this turn:

- `Command` in `crates/codegen/xai-grok-pager/src/app/cli.rs` has Eyes, Mcp, Running, Leader, Gui. It has no `Bus` and no `mcp-serve`.
- Grep of `SO_PEERCRED` / `PeerCred` in `*.rs` returned no matches.
- `[bus]` / `allow_act` returned no matches in this tree.
- Each L1 does not own `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`.
- `toon-format` 0.7.0 is already a workspace dependency in `crates/codegen/xai-grok-tools/Cargo.toml` (`default-features = false`).

0015 v0.1.0 currently forbids TOON as the socket wire (Clause 4.2 item 16, Clause 4.9 item 4, line 70, Required Conformance item 6, Residual 6.6). The Operator overrode that on 2026-12-08. Hunter's Surmount Specs grok-oss session is making that 0015 revision. B1 waits until that revision is on disk at `~/Projects/surmount/specs`. Product code follows the revision, not v0.1.0's ban.

`grok-oss eyes` exists. Live mode in `live_leader.rs` treats a leader as running when `$GROK_HOME/leader.sock` (or `GROK_LEADER_SOCKET`) exists, then reads and writes `$GROK_HOME/eyes/live.json`. `apply_newer_snapshot` copies only `snap.composer` into the Operator box. Key and touch do not reach the TUI. PTY mode writes `eyes/session.json` and is a simulation. `on_operator_tui_key` already ends eyes and focuses the Operator box.

Leader IPC is a different product: `~/.grok/leader.sock`, `use_leader` defaults false (`use_leader_from_toml` unwrap_or false). `run_leader_server` at `server.rs:1649` does `remove_file` on the socket path, then binds. The comment at 1631 says the caller cleans the stale socket before bind and takes the lock after the socket exists. Unix `LeaderListener` is a `tokio::net::UnixListener` alias. No chmod 0600. No `SO_PEERCRED`. That is the anti-pattern 0015 Clause 4.2 item 8 forbids for the session bus (do not unlink a live socket; file lock first; bind temp; rename). Leader IPC stays JSON and unchanged.

Docs extraction: `xai-grok-pager-bin/src/main.rs:2142` calls `extract_user_guide_docs` on every process that gets past the early version/doctor/eyes returns. `limits`, `running`, `sessions`, `mcp`, and other subcommands rewrite `~/.grok/docs/user-guide/`.

`docs/user-guide/17-sessions.md` in this repo is under the pager crate: `crates/codegen/xai-grok-pager/docs/user-guide/17-sessions.md`. It still says the first verb starts a PTY, later verbs load `eyes/session.json`, and the session does not attach to an already-open window. That text is stale against `live_leader.rs`. It also lists `touch approve`.

`xai-grok-pager-bin/build.rs` sets `VERSION_WITH_COMMIT={version} ({commit})` with a 12-hex SHA. No dirty flag. Grep of `describe-dirty` / `git.*dirty` in `build.rs` files returned no matches.

`xai-grok-tools/src/util/toon/` encodes model-facing TOON. Eyes already prints TOON through `json_to_toon_dump` / `short_toon_look`. The bus socket will use this same crate for frames.

`xai-grok-mcp` quarantines rmcp and owns MCP client transports. It is not a session bus server.

`xai-grok-active-sessions` writes `~/.grok/active_sessions.json` with pid, cwd, activity. `grok-oss running` already lists live TUIs. B1 `sessions` should match that list via the runtime-dir sockets, with this registry as a cross-check.

0016 plan gate already has `nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting`. L2 implement coordinators strip Grep, Read, Edit, Write when `capability_mode` is None and the definition is builtin grok-build. `general-purpose` keeps those tools. F extends the strip so every L2 coordinator matches 0016 Clause 4.5.

Operator evidence, unverified this turn: four running TUIs use deleted pre-12:42 binaries and are not leader mode. `use_leader` default false is verified in config. The four PIDs and deleted binaries were not sampled.

Last of-record quality gate in this session was check-41, named-fail 0, install `grok-oss 1.0.45 (c37ac0b8c46b)`. That count was not re-run this turn.

## Approach

New session-bus module in `xai-grok-shell`, new CLI dispatch next to eyes, eyes become a bus client. Do not grow `leader/server.rs` into the session bus. Leader stays the cluster socket at `~/.grok/leader.sock` and keeps JSON framing.

Socket life cycle (B1), copied from 0015 Clause 4.2:

1. Ensure `$XDG_RUNTIME_DIR/grok-oss/` exists at 0700.
2. Take an exclusive `flock` on `<session>.lock`. If the lock can be taken on an existing socket, that socket is stale and is cleaned. A live socket is not unlinked.
3. Bind a temporary path, `fchmod` 0600, `CLOEXEC`, listen backlog 16.
4. Rename atomically to `<session>.sock`.
5. On every accept, `SO_PEERCRED`; reject a peer uid that is not the socket owner.
6. At most 8 subscribers. 64 KiB max message. No abstract namespace. No network listener. No ZeroMQ. No broker.

Wire: TOON frames as the revised 0015 defines them. Validate the frame before reading any field. Field identifiers are append-only. Unknown event kinds are skipped. Each frame is capped at 64 KiB. Use the frame delimiting the 0015 revision specifies. Do not invent one. Encode and decode through `xai-grok-tools/src/util/toon` (`toon-format` 0.7.0). Do not reuse leader `write_message` JSON framing for the bus.

Read methods first: `sessions`, `look` (last 3 turns), `subagents`, `owns`. Client: `grok-oss bus <method> [session] [fields]` stdio TOON (same notation as the socket once the revision lands).

Eyes after that socket exists: E's `look` / `expect` / `score` call `bus look`. E keeps `type` / `key` failing closed. After B3, E2 wires `type` / `key` to the B3 act methods and each eyes act appends to the bus audit log. Eyes never Approve. CLI touch is revise, comment, exit.

Config in `~/.grok/config.toml`: `[bus] allow_act = false`, `[bus] allow_approve = false`. `bus.readonly` rejects the act tier.

Audit: every act appends to `~/.local/state/grok-oss/bus-audit.jsonl` with client, origin id, and time. Directory 0700, file 0600.

Tests are Rust in `xai-grok-shell`, same style as `test_leader_stdio_integration`. No Python driver.

Grok Bot on this wave: `grok-oss bus <method>` on horizon via Operator-approved local shell. No tunnel.

## Critical files

| Path | Why |
|------|-----|
| `~/Projects/surmount/specs/0015_Session_Bus.md` | Contract. B1 waits for the TOON-on-wire revision. |
| `~/Projects/surmount/specs/0016_Hierarchical_Subagents.md` | Layers, plan gate 4.8, L2 bans 4.5, nice 19 in 4.10. |
| `crates/codegen/xai-grok-pager-bin/src/main.rs` | Extract at 2142. Early dispatch at 2100 for eyes. B1 adds `bus` next to that. |
| `crates/codegen/xai-grok-pager/src/docs.rs` | `extract_user_guide_docs`. |
| `crates/codegen/xai-grok-pager/src/app/cli.rs` | `Command` enum. Add `Bus`, later `McpServe`. Eyes help: touch is revise, comment, exit. |
| `crates/codegen/xai-grok-pager-bin/build.rs` | Version stamp. Dirty flag. |
| `crates/codegen/xai-grok-pager/docs/user-guide/17-sessions.md` | Stale eyes text. W-1 then E (shared file, serial). Touch list. |
| `crates/codegen/xai-grok-pager/src/app/eyes.rs` | Eyes entry, TOON look. |
| `crates/codegen/xai-grok-pager/src/app/eyes/live_leader.rs` | Leader.sock exists check, live.json, composer-only apply. |
| `crates/codegen/xai-grok-pager/src/app/eyes/session.rs` | PTY simulation. |
| `crates/codegen/xai-grok-pager/src/app/eyes/eyes_toon_dump.rs` | TOON print. |
| `crates/codegen/xai-grok-shell/src/leader/server.rs` | Unlink-before-lock anti-pattern. Do not copy. |
| `crates/codegen/xai-grok-shell/src/leader/lock.rs` | Leader lock pairing. Mirror the lock-then-bind order, invert the unlink. |
| `crates/codegen/xai-grok-shell/src/leader/transport.rs` | UnixListener alias, no mode, no peer cred. Leader JSON stays. |
| `crates/codegen/xai-grok-shell/tests/test_leader_stdio_integration.rs` | Test style for bus stdio. |
| `crates/codegen/xai-grok-tools/src/util/toon/` | Socket encode/decode and client TOON. `toon-format` 0.7.0. |
| `crates/codegen/xai-grok-mcp/src/` | MCP client crate. B5 adds a stdio server beside this, or a new module. |
| `crates/codegen/xai-grok-active-sessions/src/lib.rs` | Live TUI registry. Cross-check for `sessions`. |
| `crates/codegen/xai-grok-config/src/` | New `[bus]` keys. |
| `crates/codegen/xai-grok-subagent-resolution/src/definition.rs` | L2 tool strip. F. |
| `crates/codegen/xai-grok-shell/src/session/acp_session_impl/tool_calls.rs` | Plan gate test. F. |
| `crates/codegen/xai-grok-shell/src/agent/subagent/handle_request.rs` | Applies child tool policy. F. |
| `justfile` | `check-remote` recipe. Outer process is not `nice -n 19`. Inner cargo is. |
| **New** `crates/codegen/xai-grok-shell/src/session_bus/` | Socket, peer cred, lock, TOON frames, methods, events. Prefer new files. |
| **New** `crates/codegen/xai-grok-pager/src/app/bus_cmd.rs` | `grok-oss bus` client. |
| `FORK.md` | One-sentence product pointer under a Session bus heading after B1 ships. |

## Reuse

| Symbol / module | Path | How |
|-----------------|------|-----|
| `toon-format` 0.7.0 | `xai-grok-tools/src/util/toon/` | Socket encode and decode, plus `grok-oss bus` stdio. Pin stays 0.7.0. Round-trip every bus message type. |
| `short_toon_look` / `json_to_toon_dump` | `eyes/eyes_toon_dump.rs` | Keep for eyes print. Feed bus `look` through the same encoder. |
| `maybe_encode_for_llm` | `xai-grok-tools/src/util/toon/` | MCP tool results (B5). |
| `ActiveSession` | `xai-grok-active-sessions` | Cross-check `sessions` against pid/cwd. |
| `test_leader_stdio_integration` | shell tests | Mirror for `grok-oss bus` stdio. Do not reuse leader `write_message` JSON frames on the bus socket. |
| Leader file lock reopen | `leader/lock.rs` | Lock-file inode reopen. Bus lock is per-session and must be taken before bind. |
| `apply_child_tool_policy` | `xai-grok-subagent-resolution` | Extend L2 strip. |
| Plan gate | `tool_calls.rs` | Keep existing named test. Add follow-up coverage if missing. |
| `enable_live_publisher` / `on_operator_tui_key` | `live_leader.rs` | First-keystroke drop stays. Publisher becomes bus events. |
| `nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting` | `tool_calls.rs` | Keep. F does not rewrite the assert. |

## Steps

### W-1 Housekeeping

**L2 W-1.** L3 implementer, then one L3 reviewer. Reports: `~/.agents/reports/l2-w1-housekeeping.md` and `l3-w1-*.md`.

Files: `xai-grok-pager-bin/src/main.rs` (extract call), `xai-grok-pager/src/docs.rs`, `xai-grok-pager-bin/build.rs`, `xai-grok-pager/src/app/cli.rs` (`EyesCommand` / touch labels), `xai-grok-pager/docs/user-guide/17-sessions.md`, and after Approve the copy of this plan to `plans/bus-eyes-hardening.md`. Types: docs extract, version env, clap enum, markdown.

Red tests first:

- `extract_user_guide_docs_is_skipped_for_running_subcommand` (or equivalent): a `Command::Running` (and `Limits`, `Sessions`) path does not write `NN-*.md` under a temp grok home. Interactive TUI / Dashboard still extracts. Existing `extract_writes_docs_and_cleans_stale` stays.
- `version_with_commit_marks_dirty_when_git_tree_is_dirty`: with a stub or documented git state, `VERSION_WITH_COMMIT` contains `-dirty` when `git status --porcelain` is non-empty. Clean tree keeps `{version} ({sha})`.
- `eyes_touch_approve_is_rejected`: `grok-oss eyes touch approve` fails. The CLI no longer lists approve as a touch label. E keeps this named test as a contract and does not re-remove the verb.
- Docs: a named test or a file assert that `17-sessions.md` no longer says the first verb starts a PTY and does not attach. Replacement text: live look uses the session bus once B1 exists; until then, state the actual live.json / leader.sock behavior and that type/key do not reach the TUI except composer text. Touch list is revise, comment, exit.

Acceptance:

- Subcommands do not rewrite `~/.grok/docs`.
- Dirty binaries print a dirty stamp.
- `touch approve` is gone from `EyesCommand` and from `17-sessions.md`.
- User-guide eyes section matches the code that ships in this wave.
- Note in the W-1 report (complete thoughts): four running TUIs, Operator evidence, use deleted pre-12:42 binaries and are not leader mode (`use_leader` defaults false). Unverified PIDs unless sampled. Those processes will not show W-1 until a new binary.

Risks: `main.rs` is also the B1 dispatch file. W-1 only changes the extract call at 2142. B1 adds an early dispatch near 2100. Sequence those two lines if they race. `cli.rs` is also B1's `Command::Bus` file and E's help text: W-1 only edits `EyesCommand` touch labels. `17-sessions.md` is also E's file: W-1 fixes stale PTY text and drops `touch approve`; E rewrites onto the bus later.

### B1 Specification 0015 W1: one socket per L1

**L2 B1.** Starts only after the 0015 TOON-on-wire revision is on disk at `~/Projects/surmount/specs`. New files under `crates/codegen/xai-grok-shell/src/session_bus/` (listen, peercred, lock, encode, methods). `bus_cmd.rs` in pager. `Command::Bus` in `cli.rs`. Config keys. Unix-only for this wave unless Windows named-pipe mapping is required for compile; Windows can stub compile.

Types: UnixListener, `libc::ucred` / `SO_PEERCRED`, `flock` on `<session>.lock` (comment: this is the session-bus live lock named in 0015), TOON frames via `xai-grok-tools` toon.

Red tests first (names are contracts):

- `session_bus_socket_mode_is_0600_and_directory_is_0700`
- `session_bus_so_peercred_rejects_other_uid` (or skip-if-cannot-drop-priv; still a named contract)
- `session_bus_bind_temp_then_rename_does_not_unlink_a_live_socket`
- `session_bus_stale_socket_is_removed_when_lock_can_be_taken`
- `session_bus_live_socket_is_not_unlinked_while_lock_is_held`
- `session_bus_l2_and_l3_get_no_socket`
- `grok_oss_bus_sessions_matches_grok_oss_running`
- `grok_oss_bus_look_returns_last_three_turns_goal_plan_and_pending_approval`
- `session_bus_socket_frames_are_toon_and_validated_before_field_read`
- `session_bus_unknown_event_kind_is_skipped`
- `session_bus_malformed_toon_frame_is_rejected_without_reading_fields`
- `session_bus_message_over_64_kib_is_rejected`
- `session_bus_ninth_subscriber_is_rejected`

Acceptance: `grok-oss bus sessions` lists each live L1. `look` returns the last 3 turns plus goal, plan, todos, pending approval, dirty files. `owns` returns the layer that holds a path. `subagents` exposes L1/L2/L3 with stable ids. Socket path, modes, peer check, lock order, no network listener. Socket frames are TOON, validated before any field is read. L2/L3 spawn does not bind a session socket. B1 has no act methods. Audit-log tests live in B3, where acts first exist.

Risks: copying leader unlink-before-lock. Abstract namespace. Horizon `XDG_RUNTIME_DIR` empty in some tests (use a temp runtime dir). `SO_PEERCRED` tests need Unix. Do not vendor a crates.io tree for framing. `toon-format` is pre-1.0, so pin it and keep a round-trip test of every bus message type. B1 started before the 0015 revision lands.

### E Eyes look, expect, and score on the bus

**L2 E.** Group 3, after B1's report. Files: `eyes.rs`, `eyes/live_leader.rs`, `eyes/session.rs`, `eyes_toon_dump.rs`, `cli.rs` Eyes help text if W-1 already removed approve, `17-sessions.md` (after W-1). Keep first-keystroke drop. Help text lists touch as revise, comment, exit only. W-1 already removed `touch approve` from the CLI; E does not re-remove it. `look`, `expect`, and `score` go through `bus look`. `type` and `key` fail closed. Delete the `live.json` fallback once bus look is green.

Red tests first:

- `eyes_look_reads_live_l1_through_session_bus_not_leader_sock_exists`
- `eyes_type_and_key_fail_closed_when_allow_act_is_false`
- `eyes_touch_approve_is_rejected` (keep as a contract; W-1 landed the product change)
- `operator_first_keystroke_ends_eyes_control`
- `eyes_look_prints_toon`
- PTY path remains a named simulation when no L1 socket exists (keep existing PTY tests).

Acceptance: live look is the real L1. `expect` and `score` use that same bus look. `type` and `key` fail closed. Eyes never Approve. First Operator keystroke ends eyes. TOON print stays. `eyes_touch_approve_is_rejected` still passes. The `live.json` fallback is gone once bus look is green.

Risks: racing W-1 on `17-sessions.md`. A leftover `live.json` fallback would hide a bus miss. `enable_live_publisher` currently gates publish; bus publish is the L1 listener, not a JSON file. Type and key reaching the TUI belongs to E2 after B3.

### B2 Specification 0015 W2: transcript deltas and owns

**L2 B2.** Files: `session_bus` transcript cursor, owns index (write-path map from live L2 `write_paths`).

Red tests first:

- `transcript_since_turn_id_returns_deltas_only`
- `transcript_does_not_return_the_full_session_text`
- `owns_returns_the_layer_that_holds_the_write_set_for_a_path`

Acceptance: an attached agent can tell which layer owns a repository path. Transcript is cursor deltas.

Risks: turn_id stability across compact. Dirty-files from `look` vs `owns` disagreement.

### B3 Interject and queue

**L2 B3.** Files: bus act methods, TUI attribution `[bus: <client>]`, origin id bound 1, `allow_act`, audit log writes.

Red tests first:

- `interject_rejected_when_allow_act_is_false`
- `queue_rejected_when_allow_act_is_false`
- `interject_round_trips_and_tui_shows_bus_client_attribution`
- `act_with_reused_origin_id_is_refused`
- `interject_must_not_address_an_l3`
- `bus_audit_log_appends_every_act_with_client_origin_id_and_time`
- `bus_audit_log_is_mode_0600`

Acceptance: interject is typing during the current turn. Queue runs after the current turn. Attribution visible. Default install injects nothing. Each act appends to `~/.local/state/grok-oss/bus-audit.jsonl`.

Risks: colliding with Operator interject (`dispatch/interject.rs`). Origin bound 1 is easy to over-reject legitimate sequential acts from the same client; origin is per-act id, not per-client id. Audit log placed on tmpfs (the `$XDG_RUNTIME_DIR` miss). The chosen path is under `~/.local/state`.

### E2 Eyes type and key on B3 act methods

**L2 E2.** Starts right after B3, before B4, in the same serial chain. Files: `eyes.rs`, `eyes/live_leader.rs`, the B3 act client, audit log writes. `type` and `key` call the B3 act methods. Each eyes act appends to the bus audit log. Eyes never Approve. First Operator keystroke still ends eyes.

Red tests first:

- `eyes_type_inserts_into_live_composer_when_allow_act`
- `eyes_key_enter_reaches_live_tui_when_allow_act`
- `eyes_type_and_key_append_to_bus_audit_log`

Acceptance: composer type and key reach the live TUI when `[bus] allow_act` is true. Each eyes act appends to `~/.local/state/grok-oss/bus-audit.jsonl`. Eyes still cannot Approve. `eyes_type_and_key_fail_closed_when_allow_act_is_false` from E still passes.

Risks: starting E2 before B3's act methods exist. Eyes writing Approve through a touch leftover. Audit log skipped for eyes acts because they are not named interject.

### B4 Events ring

**L2 B4.** Files: ring of 1024, kinds in 0015 4.10, `subscribe since:<seq>`, gap, ping 30s, `approval.needed` under one second.

Red tests first:

- `event_seq_increases_within_a_session`
- `missing_seq_emits_gap`
- `subscribe_since_seq_replays_missed_events`
- `approval_needed_reaches_subscriber_in_less_than_one_second`
- `slow_subscriber_does_not_stall_the_session`
- `subscribe_without_max_tokens_per_min_is_rejected`

Acceptance: kinds include `l2.spawned`, `l2.report_written`, `l3.finished`, `exit.without_report`. Ring 1024. Loss is a gap.

Risks: one-second bound needs a real session-to-subscriber test, not a mock clock that always passes. Slow subscriber merge must not drop `approval.needed`.

### B5 `grok-oss mcp-serve bus`

**L2 B5.** New subcommand. Stdio MCP server exposing every bus method plus `events_since` and `bus_wait`. TOON tool results. Notifications for clients that can receive them. No network listener. Grok Bot on this wave uses `grok-oss bus` on the local shell; this stdio server is the MCP extra.

Red tests first:

- `mcp_serve_bus_exposes_look_sessions_transcript_owns_as_tools`
- `mcp_serve_bus_exposes_events_since_and_bus_wait`
- `mcp_serve_bus_does_not_open_a_network_listener`
- `mcp_tool_results_are_toon`

Acceptance: an MCP client can call `look` through stdio. No extra listener. No tunnel in this wave.

Risks: `xai-grok-mcp` is a client quarantine for rmcp. A server may need a distinct module so reqwest 0.13 stays quarantined. Do not copy a crates.io tree.

### B6 Approve and deny

**L2 B6.** Files: act methods `approve` / `deny`, `[bus] allow_approve`, `bus.readonly`.

Red tests first:

- `approve_rejected_when_allow_approve_is_false`
- `approve_rejected_when_allow_act_is_false_even_if_allow_approve_is_true`
- `deny_same_gates`
- `bus_readonly_rejects_act_tier_and_allows_look`

Acceptance: default install cannot answer a permission prompt. Eyes still cannot Approve.

Risks: confusing bus approve with plan-panel Approve. Plan CTAs stay Operator-only.

### F Parallel: 0016 in code, nice 19

**L2 F.** Starts with W-1.

Files: `xai-grok-subagent-resolution/src/definition.rs`, `handle_request.rs`, plan-gate in `tool_calls.rs`, `justfile`, existing `test-check-remote-uses-builder-cores`.

Red tests first:

- Extend L2 strip so a coordinator L2 cannot Grep, ReadFile, SearchReplace, or Write even when the definition is `general-purpose`. Keep spawn_subagent, wait, kill. Keep `SubagentCapabilityMode::All` as the explicit escape. Do not rewrite `l2_implement_coordinator_capability_none_strips_grep_and_read_file`; add a sibling named test for general-purpose L2.
- Keep `nested_explore_and_implement_are_not_started_while_plan_mode_active_is_writing_or_presenting`. Add coverage if follow-up to a running L2 is wrongly refused, or if explore starts during present.
- `test-check-remote-outer-recipe-is-nice-19`: a justfile contract test that the `check-remote:` recipe itself invokes `nice -n 19` for the outer work (rsync/ssh/quality), not only inner cargo. Inner `nice -n 19 cargo fmt` / `nextest` already exist at justfile:712 and :728.

Acceptance: 0016 Clause 4.5 L2 bans are product, not only prose. `just check-remote` runs at nice 19 from the recipe the Operator types. One check at a time. This L2 does not start that check while other writers are in flight; the runner L2 starts it after the wave.

Risks: stripping tools from general-purpose L2 will fail jobs that still grep at L2. That is the point. `SubagentCapabilityMode::All` remains. Outer nice 19 on rsync/ssh may slow the gate; still required by 0016 4.10.

### After each product wave

One runner: `nice -n 19 just check-remote`, then `just install`. Named-fail count in the runner report. Hung named tests take highest prejudice. Do not run cargo on this laptop.

## Risks

- Leader unlink-before-lock copied into the bus.
- Eyes keep live.json and look green without a live L1.
- `[bus]` defaults flipped on for convenience.
- Eyes `touch approve` left in the CLI after W-1.
- W-1 and B1 both edit `main.rs`; W-1 and E both edit `17-sessions.md`.
- Second `just check-remote` while the first is live.
- Audit log placed on tmpfs (`$XDG_RUNTIME_DIR`). The chosen path is `~/.local/state/grok-oss/bus-audit.jsonl`.
- `toon-format` is pre-1.0, so pin it and keep a round-trip test of every bus message type.
- B1 started before the 0015 revision lands.
- Grok Bot tunnel work expanding into a network listener.
- `~/Projects/surmount/surmount/` copies edited by mistake.

## Verification

Red then green per stream. File-level rustfmt `--edition 2024 --check` on edited `.rs`. No crate-wide cargo on this laptop. Of-record proof is `just check-remote` (nice 19) after a landed wave, then `just install`. Manual: `grok-oss bus sessions` against a live TUI, `grok-oss eyes look` prints TOON of that L1, type with `allow_act`, first keystroke drops eyes, Approve still requires the Operator.

Unverified this turn and still unverified until sampled: four TUI PIDs and deleted pre-12:42 binaries; whether `enable_live_publisher` is on in every TUI register path; check-41 named-fail 0 as a live count (last recorded, not re-run); whether the 0015 revision is already on disk (B1 samples `~/Projects/surmount/specs/0015_Session_Bus.md` before it starts).

## Open questions

Nothing is blocked. Structured Hierarchical Subagents is decided: the name in 0016 Clause 4.1, owned by Hunter's Surmount Specs grok-oss session.

### Critical Files for Implementation
- `crates/codegen/xai-grok-shell/src/session_bus/` (new): socket, `SO_PEERCRED`, lock, TOON frames, methods
- `crates/codegen/xai-grok-tools/src/util/toon/`: socket encode and decode (`toon-format` 0.7.0)
- `crates/codegen/xai-grok-pager/src/app/bus_cmd.rs` (new): `grok-oss bus` client
- `crates/codegen/xai-grok-pager/src/app/eyes/live_leader.rs`: move live look off leader.sock exists
- `crates/codegen/xai-grok-pager-bin/src/main.rs`: TUI-only docs extract; later `bus` dispatch
- `crates/codegen/xai-grok-subagent-resolution/src/definition.rs`: L2 tool strip
- `justfile`: outer `check-remote` nice 19
- `crates/codegen/xai-grok-pager/src/app/cli.rs`: W-1 removes `touch approve`; B1 adds `Command::Bus`
- `~/Projects/surmount/specs/0015_Session_Bus.md`: B1 gate, TOON-on-wire revision (Hunter's Surmount Specs grok-oss session). This session does not edit that tree.
