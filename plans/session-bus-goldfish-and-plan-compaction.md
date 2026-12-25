# Plan: Session Bus goldfish side (S) and plan-mode compaction at 200K+ (K)

## Read this first

Approve starts the trace L2s only. Product writers wait on the trace reports. This session does not edit `~/Projects/surmount/surmount/` or `~/Projects/surmount/specs`. This plan never edits `~/.grok/config.toml`. Grok Bot writes the elephant-side `/connect-session` skill. This tree does not.

- **D1.** Connecting is the arm. `[bus] allow_act = true` and `allow_approve = true` are set once in config. `grok-oss bus connect NAME --client NAME` resolves a session title or a session id and arms that one live session for that client. An exact id match always wins and is never ambiguous. `--client` falls back to `GROK_BUS_CLIENT`. Specification 0015 names an attached client and `[bus: <client>]` attribution. It does not define a CLI client flag, so this plan uses `--client` / `GROK_BUS_CLIENT`. The TUI status bar shows `bus: connected <client>` while it is armed. `grok-oss bus disconnect NAME` disarms by title or by session id. An exact id match always wins. An act whose client does not match the connected client fails with `not_armed`. The elephant runs connect only when the operator tells it to, via its `/connect-session` skill. There is no operator-typed `/bus arm` or `/bus off`. Arm state lives in the session (the TUI), not in a client lease file. `connect` records the client name.
- **D2.** Read = `look`, `expect`, `score`, `subagents`, `transcript`, `owns`, `subscribe`, `events_since`, `bus_wait`, `resolve`. Act = `type`, `key`, `touch`, `scroll`, `interject`, `queue`. `approve`/`deny` need `[bus] allow_approve` as well as the act gate. `connect` is act-gated (it needs `allow_act`). `disconnect` is always allowed. `resolve` stays read.
- **D3.** The operator's first keystroke disarms the session. Acts then fail with `preempted` until the next `bus connect`. No auto re-arm. No immediate re-attach.
- **D4.** The bus reaches every action a human operator has in the TUI, including tool-permission prompts (`approve`/`deny` on a connected session with `allow_approve`). Plan-panel Approve has no bus path.
- **D5.** Stateless addressing. Every call names the session or reads `GROK_BUS_SESSION`. The only state is the session-side arm from D1.
- **D6.** This repo does not edit specs. L3-S-spec-deltas writes the contradiction report for Hunter's Surmount Specs grok-oss session.
- **D7.** Keep the 0015 4.5 default. Output stays denied. Mark withheld rows as `<withheld:CLASS>`. Eyes look still shows the last 3 transcript lines that are allowed.
- **D8, D9, D10** are not operator decisions. L2-K settles them from K0. The 20% figure is the D8 default unless K0 shows a better number. Never loosen a threshold to make a test pass.

## Agent notes

Acceptance S: an outside elephant runs `grok-oss bus <method>` on horizon, one process per call, and reads TOON `v: 1` on stdout. `bus sessions` lists live L1s with `id`, `title`, `act_armed`, `binary_version` (crate version plus git short hash, baked at build time), and `binary_built_at` (RFC 3339 build timestamp). Those two binary fields describe the binary that session recorded at startup, not a newer install. `bus resolve NAME` returns one live session id or a TOON error. `bus connect` and `bus disconnect` take a session title or a session id. An exact id match always wins and is never ambiguous. `bus connect NAME --client NAME` resolves and arms that session when `allow_act` is true. `--client` falls back to `GROK_BUS_CLIENT`. `bus disconnect NAME` disarms it. Read verbs reach the live TUI. Act verbs reach the live TUI only when the session is connected. The named end-to-end test `bus_e2e_second_process_connects_by_title_looks_types_scrolls_expects_and_operator_key_disarms` is green. Eyes uses the same verbs through the bus when a session socket exists. PTY simulation remains only when no L1 socket exists, and it is labeled. The bus does not use `leader.sock`. Plan-panel Approve has no bus path. Error `not_armed` means the session is not connected. This plan does not add a `not_connected` code.

Acceptance K: a fixture that starts at 213,953 and at 240,000 tokens, uses the production prune path, and uses K0's real post-compact floors, stays at most one AUTO compact per eight Revise cycles. Post-compact occupancy sits at least 25 percent of the window below the trigger. Hard-overflow and on-error compaction still fire. The existing 3-hour revise-loop test and the C4 banner tests stay green. No threshold is loosened.

Estimates (wall from spawn to L2 report; nested tokens for that L2 plus its L3s). Those figures are guesses.

| Job | Wall | Nested tokens |
|-----|------|----------------|
| L2-S-trace (S0) | 45 minutes | 400.0k |
| L2-K K0 | 40 minutes | 350.0k |
| L2-S-sock (B1, then B2, B1c, B4, B5) | 2.5 hours then 1.2 hours per later wave, B1c 45 minutes | 2.0m then 900.0k per later wave, B1c 400.0k |
| L2-S-resolve | 1.2 hours | 800.0k |
| L2-S-pager (adapter, E, then S5/E2) | 2.5 hours | 2.0m |
| L2-S-arm (S6) | 1.5 hours | 1.0m |
| L2-S-act (B3, B6) | 2.0 hours | 1.5m |
| L2-S-docs (TOON ref + e2e) | 1.5 hours | 1.0m |
| L2-K K1 then K2 | 2.0 hours | 1.5m |
| L2-runner | 2.0 hours | 0 (runner, not nested sampling) |

Last of-record gate in this session is check-49: named-fail 0, 38479 passed, 646 skipped, install `grok-oss 1.0.45 (c37ac0b8c46b) -dirty`. HEAD this turn is `5e2ca35c` on HB-11.

Intended depth: L1 plans and spawns L2s. Each L2 coordinates only and spawns L3s. An L3 implements, researches, or reviews. An L3 does not spawn. There is no L4. Do not call a layer a parent or a child (0016 4.2). Every L2 report and every L3 report lives under `~/.agents/reports/` and is for L1. Model grok-4.6, xhigh, for L2 and L3. Red-test writer, implementer, and reviewer are three different L3s on each product slice. The reviewer did not write the code it reviews. L2 does not grep, edit, or review.

TDD for every product change:

1. An L3 writes the named test.
2. The red-test L3 runs that named test on HEAD with `nice -n 19 just test-remote -p <crate> -- <exact test name>` (`justfile:763`; the recipe requires a filter and runs the same builder nextest as check-remote). It quotes the failing assert from that output in its report. This laptop does not run cargo. `test-remote` snapshots the working tree, so only one `test-remote` or `check-remote` runs at a time. L1 grants each run in turn. An L3 never starts one without that grant. A filtered `test-remote` does not count as the gate.
3. Only then does an implementer L3 make the same test pass. After the implementer lands, the same `just test-remote` command must pass.
4. The reviewer quotes both runs (red on HEAD, then green after the land) and confirms that no threshold or assertion was loosened.

If a test cannot be made red on HEAD, the L2 reports that to L1. It does not weaken the test. Named tests are contracts. The runner L2's single `just check-remote` is still the record of pass/fail.

Idle plan actions after present: Approve, Comment, Revise, Exit. Clarify is not idle.

### Launch groups

Approve starts group 0 immediately (read-only):

- L2-S-trace
- L2-K (K0 first)

Group 1 starts when L2-S-trace's combined report is on disk and L2-K's K0 report is on disk:

- L2-S-sock (B1)
- L2-S-resolve
- L2-S-pager (extract L3 first, then adapter)
- L2-K continues with K1 (new test file), then K2 after K1's filtered `test-remote` on HEAD quotes a failing assert

Group 2 starts when B1's L2 report says the socket, peer check, `sessions`, `look`, `subagents`, and `owns` client exist, and the pager extract report names the new files:

- L2-S-pager continues with E (look, expect, score as bus clients)
- L2-S-sock continues with B2 (transcript deltas, owns)
- L2-S-arm (S6), after the extract has created `bus_arm.rs` as a stub and added the one status-bar call site in the render file named by S0 (`l3-s0-bus-trace.md`). L2-S-arm then fills `bus_arm.rs` and touches no other file.

Group 3a, serial on act files (does not wait on B4 or B5):

- L2-S-act B3 (interject, queue, attribution, origin bound, audit log)
- then L2-S-pager S5/E2 (type, key, touch revise|comment|exit, scroll on the real TUI)
- then L2-S-act B6 (approve/deny for permission prompts only)

Group 3b, in parallel with 3a on L2-S-sock (does not share files with S5):

- B1c (`bus connect` / `bus disconnect` CLI in `bus_cmd.rs`) after L2-S-arm's report and after B2. Before B4. Own red-test, implementer, and reviewer L3s.
- then B4 (events) after B1c. Writes `xai-grok-shell/src/session_bus/**` only.
- then B5 (`mcp-serve bus`, stdio only) after B4. Writes the new mcp-serve module.

Shared file with B3: `xai-grok-shell/src/session_bus/methods.rs` (method dispatch table). B1c lands connect / disconnect rows first. B4 then lands subscribe / `events_since` / `bus_wait`. B3 then adds interject / queue. B6 then adds approve / deny. B3 may write `session_bus/act.rs` and the audit-log module while B1c and B4 are in flight. B3 does not edit `methods.rs` until B4's report says that file's event methods landed. B3's audit module records `connect` and `disconnect` (red test `bus_audit_log_records_connect_and_disconnect_with_client_and_time`).

Group 4 after S5 and S6 reports:

- L2-S-docs (TOON reference user-guide file, 17-sessions.md eyes section, registered-docs pin, e2e test)

Group 5 after both streams' writer reports say landed:

- L2-runner: `nice -n 19 just check-remote`, then `just install`

An L2 does not spawn another L2. L1 spawns each of those L2s when the gate in this plan is met.

## Context

Traced brief: `/home/hunter/Downloads/bus-prompt.txt`. File:line facts in that file are verified at HEAD `5e2ca35c`. This plan does not re-derive them. Everything under that file's Inferred heading stays unconfirmed until an L3 report says so.

Existing plan `plans/bus-eyes-hardening.md` (committed in `5e2ca35c`) already holds the 2026-12-08 Operator answers, stream names B1 through B6, E, E2, the test names, and audit log `~/.local/state/grok-oss/bus-audit.jsonl`. Those names and decisions stay. This plan adds find-by-name, the full eyes verb set on the bus, real TUI control, per-session arming, a TOON reference doc, an end-to-end test, and stream K.

Gates from the December 8 plan are met: 0015 already makes TOON the wire (0015 4.9 items 4-11, changelog 2026-12-09). 0016 4.1 item 12 has Structured Hierarchical Subagents. The live 0016 file name in the specs working tree is `0016_Structured_Hierarchical_Subagents.md`. The December 8 plan still cites the old name. This session does not edit specs.

W-1 is landed at HEAD: `touch approve` is rejected (`cli.rs:17-18`, test `cli.rs:1929-1950`), subcommands skip the docs rewrite (`cli.rs:26-28`), `17-sessions.md:345-389` is honest, `check-remote` already runs under outer nice 19 (`justfile:535-538`). F is landed (L2 strip including `general-purpose`, check-42). Stream C and R are of-record green (check-49). This plan does not redo W-1, F, C, or R.

B1 through B6, E, and E2 are not started: no `session_bus` dir, and no `SO_PEERCRED`, `allow_act`, `[bus]`, or `mcp-serve` in any `*.rs` or `*.toml`.

Issue 279 is the December 8 bus-eyes plan. Issue 280 is C/R. Approve of this plan files a new GitHub issue with this body.

### Elephant contract (append-only names once merged)

The elephant runs `grok-oss bus <method> ...` on horizon over a remote shell, one process per call, and reads TOON on stdout. Spec form: `grok-oss bus <method> [session] [fields]` (0015 4.2 item 15).

Required methods and fields (L2-S-docs copies this table into the user-guide file):

| Method | Tier | Notes |
|--------|------|-------|
| `sessions` | read | Lists live L1s: `id`, `title`, `cwd`, `repo`, `branch`, `state`, `model`, `pid`, `subagents`, `last_activity`, `act_armed`, `connected_client`, `binary_version`, `binary_built_at`. `binary_version` is crate version plus git short hash, baked at build time (reuse pager-bin `version_stamp.rs` / `VERSION_WITH_COMMIT`). `binary_built_at` is RFC 3339, baked at build time (`SOURCE_DATE_EPOCH` already watched in `build.rs`). The running process records both at startup, so they describe the binary that session is actually running. |
| `resolve NAME` | read | One live session id, or error. Case-insensitive: exact title, then unique title prefix or substring, then session-id prefix. Several matches is an error that lists them (same rule as `--resume` titles, `17-sessions.md:135`). Does not arm. |
| `connect NAME --client NAME` | act (`allow_act`) | NAME is a session title or a session id. An exact id match always wins and is never ambiguous. Resolves and arms that one live session for that client. `--client` falls back to `GROK_BUS_CLIENT`. Status bar shows `bus: connected <client>`. A title that matches more than one session errors, arms nothing, and lists each match's `id`, `binary_version`, and `binary_built_at`. Audit-logged (B3). |
| `disconnect NAME` | always allowed | NAME is a session title or a session id. An exact id match always wins. Disarms. Status bar clears. Audit-logged (B3). |
| `look`, `expect`, `score`, `subagents`, `transcript --since TURN_ID`, `owns PATH`, `subscribe`, `events_since`, `bus_wait` | read | 0015 4.3 and 4.11 plus eyes verbs |
| `type`, `key`, `touch revise\|comment\|exit`, `scroll N`, `interject`, `queue` | act | Need a connected session. |
| `approve`, `deny` | act + `allow_approve` | Permission prompts on a connected session. Plan Approve has no bus path |

Every verb takes the session as a name or id. It also reads `GROK_BUS_SESSION`. Act verbs also send the client (`--client` or `GROK_BUS_CLIENT`). An act whose client does not match `connected_client` fails with `not_armed`. Nothing else is remembered between calls.

Every reply is TOON with `v: 1`. Errors are TOON `error: <code>` plus a nonzero exit. Codes: `not_found`, `ambiguous`, `act_disabled`, `not_armed`, `preempted`, `readonly`, `peer_rejected`, `bad_frame`, `withheld`.

Title lookup order: live registry row `title` in `~/.grok/active_sessions.json`, then summary.json `generated_title` (`title_is_manual` true when `/rename`'d), then `session_summary`, then cwd basename. Heartbeat writes registry title from summary.json only (`active_session_heartbeat.rs:75-85`). Some rows have no title.

`grok-oss eyes ...` keeps working with the same verbs and the same output. When a bus session exists, eyes is a client of the bus.

### Verified facts used as given (HEAD `5e2ca35c`)

Eyes verbs at `cli.rs:231-285`. TOON via `eyes_toon_dump.rs:15`. Live mode is a JSON mailbox, not a socket (`live_leader.rs:122-124`, `$GROK_HOME/eyes/live.json`). TUI republishes on tick (`app_view.rs:5433`, `event_loop.rs:2346`). Apply copies only composer text (`live_leader.rs:280-297`). Enter, touch, scroll, Tab act on an in-memory EyesSession (`session.rs:139-165` and following). Enter does `apply_fake_session_response` (`session.rs:261-270`). Touch appends "touched X" (`session.rs:322-325`). User guide agrees (`17-sessions.md:349-353, 389`). `enki-eyes/SKILL.md` disagrees (`:141`, `:123`). `main.rs:2063-2064` says eyes does not attach to an open window; `cli.rs:209-211` says otherwise. Leader is off by default (`app/mod.rs:501-535`). No `leader.sock`, no `~/.grok/eyes`. Eyes on horizon today hits PTY simulation (`session.rs:538-540`). The bus must not depend on `leader.sock`.

Operator preemption: `on_operator_tui_key` on every non-release key (`app_view.rs:2419-2420`), drops attach and refocuses (`live_leader.rs:329-350`). Every eyes verb re-marks attached (`live_leader.rs:256`). `PasteProvenance` at `app_view.rs:2403-2408` is the tag to extend. `eyes touch approve` is rejected by the CLI; `default_controls` still lists approve (`session.rs:494-502`).

Registry: `xai-grok-active-sessions` `lib.rs:19-84`, `list_live_in :135`, `is_pid_alive :313`. Activity is working or idle only. Derive `state: waiting` from the TUI. Subagents: `AgentView.subagent_sessions` (`agent_view/mod.rs:1594`; `subagent.rs:139-160`). Layer = `attempt.depth`: depth >= 2 is L3, otherwise L2 (`dispatch/interject.rs:20-33`).

All live UI state is in AppView in the pager process. Socket life cycle, framing, peer check, and method types go in `xai-grok-shell`. The UI adapter goes in `xai-grok-pager` and is polled from the existing tick.

Command enum has no Bus and no `mcp-serve`. `grok-oss mcp` only manages MCP client config. Leader socket is the anti-pattern 0015 forbids. Do not extend it.

0015 socket rules: `$XDG_RUNTIME_DIR/grok-oss/<session>.sock`, dir 0700, sock 0600, `SO_PEERCRED` on every accept, bind temp then rename, file lock on `<session>.lock` (0015's `flock`, libc `flock(2)`), CLOEXEC, no abstract sockets, 8 subscribers, 64 KiB, backlog 16. L2 and L3 get no socket. Frames: 4-byte big-endian length plus TOON `v: 1`. Act tier off unless `[bus] allow_act`. approve/deny need `allow_approve`. Acts show `[bus: <client>]`. interject/queue may address an L1 or a watched L2, never an L3. Origin bound 1. Output class denied by default, 80-token fields, `<withheld:CLASS>`. Ring of 1024 events, `approval.needed` under 1 s.

Tests in Rust in `xai-grok-shell` in the style of `tests/test_leader_stdio_integration.rs`. No Python driver. Real-TUI harness is `xai-grok-pager-pty-harness` (`lib.rs:1-12`, scenario `plan_approval_resume`). `justfile` check-remote :532, install :2951.

### Spec/code contradictions (report only; do not edit specs)

1. 0015 4.3 has no type, key, touch, scroll, expect or score, and omits `subagents` although 4.3 item 1 and 0016 4.1 item 9 name it.
2. 0015 4.3 item 1 has no `title` in `sessions`.
3. 0015 4.4 item 3 (act off by default) versus the elephant typing into the live session: D1.
4. 0015 4.4 item 5 attribution is defined for interject/queue, not for composer typing or key presses.
5. 0015 4.5 item 3 denies `output` by default; eyes look shows the last 3 transcript lines (`eyes.rs:94-115`). Keep the spec default. Mark withheld rows. D7.
6. `enki-eyes/SKILL.md` versus the CLI and user guide. Fix the guide and tests in this repo. List the SKILL.md lines for Hunter (that file is outside the repo).

### Stream K verified facts

Stream C is in HEAD (`prune.rs`, `prune_elide.rs`, `plan_mode_revise_loop_acceptance.rs`) and installed. The 3-hour fixture starts from system(64 KiB)+user, about 16K tokens (`plan_mode_revise_loop_acceptance.rs:181-185`), 6% of its 256,000 window (`:21`). Its compaction is fake (`:167-175`, `:207-209`). Real AUTO compactions in session 01a10146 (165 events) end at 61,427-126,210 tokens, average 82,305; last was 62,587. Fixture uses 95% trigger (`:205`) = 243,200. Operator config `auto_compact_threshold_percent = 98` (`~/.grok/config.toml:67`) = 250,880 on 256,000. Fixture prune calls `elide_plan_args_and_reasoning` (`:163`), which is `#[cfg(test)]` only (`prune_elide.rs:33-44`). Product calls `elide_plan_args` only (`request_builder.rs:118-121`). Trigger is a bare threshold (`compaction.rs:2551-2619`, `should_auto_compact :2350-2372`). `auto_compact_savings_are_useful` is stored (`:582-600`, `:2822-2824`, reset `:2685`) and nothing in non-test code reads it. Hard-overflow stays: `check_preflight_overflow` (`:2621-2658`) and `should_compact_on_error` (`:2380-2399`). C6 lock tests use tokens_after 88,538, threshold 85%, window 256,000. Production prune: tool results only when `total_tokens > window/2` (`prune.rs:20-22, :29-82`). Newest 3 tool results stay verbatim (`types.rs:83-93`), plus the latest plan.md write (`prune.rs:91-127`). System prompt, rules, user and assistant text, and Reasoning are never pruned. Compaction re-injects the plan-mode full reminder (`compaction.rs:2026-2040`), goal (`:2057-2070`), memory, AGENTS.md, MCP hint (`:2270-2279`).

Logs since the December 9 18:07 MST install do not show the reported 200K+ plan-mode loop. Manual `/compact` in 01a10146 at 01:49:11 Dec 10: 213,953 to 62,587. Pre-install loop shapes size the test: 01a1c269 compacted 17 times Dec 5 22:26 to Dec 6 01:09, gaps 7-14 minutes, tokens_after 84.6K-88.6K. 01a10146 on Dec 1 compacted at 22:06:31, 22:09:23, 22:15:52 (65.3K, 66.4K, 67.3K after). A plan started at 213,953 has about 37K tokens to the 98% trigger. Loop risk is a post-compact floor close to the trigger (floors reached 126K) or newest-tool-result spikes the keep-3 rule leaves verbatim.

Why compaction repeats at a 200K+ start has not been reproduced. K0 must reproduce it on HEAD or report that it cannot.

## Approach

Two independent streams. S is the goldfish Session Bus. K is plan-mode compaction when planning starts at 200K+ tokens. They do not share a write set. One runner L2 owns the quality gate after both land.

Correct the December 8 crate split: socket life cycle, framing, peer check, and method types in `xai-grok-shell` under new `session_bus/`. UI adapter (look, type, key, touch, scroll, attribution, preemption) in `xai-grok-pager`, polled from the existing tick. Name resolve is a pure function over the registry plus live sockets, in a new file, called from the bus client.

Do not extend `leader.sock`. Do not write `live.json` as a bus fallback. PTY simulation stays only when no L1 socket exists, and tests label it.

Trace L3s run first. Product code waits on those reports.

### Parallelism and merge order

```
Approve
  ├─ L2-S-trace ── L3-S0-plan-cta, L3-S0-inject, L3-S0-harness, L3-S0-registry, L3-S-spec-deltas (all read-only, together)
  └─ L2-K ──────── L3-K0 (read-only)

S0 report AND K0 report
  ├─ L2-S-sock     L3 red-tests (new test files) → L3 implementer → L3 reviewer
  ├─ L2-S-resolve  L3 red-tests (new resolve.rs + tests) → L3 implementer → L3 reviewer
  ├─ L2-S-pager    L3 extract (bus_adapter.rs, bus_origin.rs, bus_arm.rs stub, one status-bar call site in the S0-named render file) → L3 red-tests → L3 implementer → L3 reviewer
  └─ L2-K          L3-K1 red-tests (new file next to plan_mode_revise_loop_acceptance.rs)
                   then L3-K2 implementer (compaction.rs) then L3-K-review

Pager extract report
  └─ L2-S-arm      L3 red-tests → L3 implementer → L3 reviewer   [owns bus_arm.rs only]

B1 report + pager adapter
  ├─ L2-S-pager E  (eyes files)
  └─ L2-S-sock B2  (session_bus transcript/owns)

Then two parallel groups
  3a (act files): L2-S-act B3 → L2-S-pager S5/E2 → L2-S-act B6
  3b: L2-S-sock B1c (after arm report and B2) → B4 → B5
  methods.rs merge: B1c connect/disconnect first, then B4, then B3, then B6

S5 + S6 reports
  └─ L2-S-docs     TOON user-guide (new file), 17-sessions.md, e2e test (new file)

S writers landed AND K writers landed
  └─ L2-runner
```

No two concurrent L3s edit the same file. Read-only tracers may read the same files.

### File ownership (writers)

| L2 | Owns (write) | Must not write |
|----|----------------|----------------|
| L2-S-trace | reports only | any product file |
| L2-S-sock | `xai-grok-shell/src/session_bus/**` (new), `xai-grok-shell/tests/test_session_bus_*.rs` (new), `xai-grok-pager/src/app/bus_cmd.rs` (new), `Command::Bus` in `cli.rs`, bus dispatch in `pager-bin/src/main.rs`, `[bus]` config module (new), B2/B1c/B4/B5 later in those same new files plus `mcp-serve` module (new). B1c owns `bus_cmd.rs` connect/disconnect after arm | `app_view.rs`, `live_leader.rs`, `eyes.rs`, `plan_approval_view.rs`, compaction, prune |
| L2-S-resolve | `xai-grok-shell/src/session_bus/resolve.rs` (new) and its tests (new). Pure matchers over registry + summary.json + cwd | `cli.rs`, `bus_cmd.rs` (sock wires the call after resolve lands), pager UI |
| L2-S-pager | extract: `bus_adapter.rs`, `bus_origin.rs`, `bus_arm.rs` (stub only), and the one status-bar call site in the render file named by S0. Then `eyes.rs`, `eyes/live_leader.rs`, `eyes/session.rs`, `eyes_toon_dump.rs`. Tick poll call site in `event_loop.rs` only after extract | `session_bus/**`, `compaction.rs`, `cli.rs` Command enum after sock has added Bus |
| L2-S-arm | `bus_arm.rs` only: connect and disconnect state, keystroke disarm, status-bar text | render files, `session_bus/listen.rs`, eyes PTY simulation. No `/bus arm` or `/bus off`. |
| L2-S-act | `session_bus/act.rs` (new), audit-log module (new), B3/B6 tests (new). Attribution paint in pager through `bus_adapter.rs` only after pager's E report. Interject/queue rows in `session_bus/methods.rs` only after B4's report | `compaction.rs`, resolve.rs, `methods.rs` until B4 lands |
| L2-S-docs | new `docs/user-guide/` TOON reference, `17-sessions.md` eyes section after E, registered-features pin, e2e test new file under pager-pty-harness or shell tests | socket listen, prune |
| L2-K | K1: new test file next to `plan_mode_revise_loop_acceptance.rs`. K2: `compaction.rs` trigger path only | session_bus, pager eyes |
| L2-runner | no product files | n/a |

Merge order when two L2s need the same existing file: sock adds `Command::Bus` first. Resolve lands `resolve.rs` with no CLI. Sock's next L3 calls `resolve::resolve_name` from `bus_cmd.rs`. After L2-S-arm's report, sock's later L3 wires `bus connect` and `bus disconnect` in `bus_cmd.rs` (calls `bus_arm`). Pager extract lands `bus_origin.rs`, `bus_arm.rs`, and the status-bar call site that reads bus_arm state, before S5 touches `app_view.rs`. L2-S-arm never touches `app_view.rs`. After extract, `app_view.rs` is closed to further edits; call sites live in the new files. L2-S-arm never edits a render file. No `/bus arm` or `/bus off`. `17-sessions.md` is pager E first, then docs. Shared dispatch table `xai-grok-shell/src/session_bus/methods.rs`: B1c lands connect / disconnect first. B4 then lands subscribe / `events_since` / `bus_wait`. B3 then adds interject / queue. B6 then adds approve / deny. B3 and B4 run in parallel on every other file. B3's connect/disconnect audit test waits on B1c.

### Default K2 product (gated on K0)

Regrowth hysteresis in `check_auto_compact_needed`. After an AUTO compact, the soft trigger needs both the threshold and `tokens >= tokens_after + max(20% of window, MIN)` (D8). Consume `last_auto_compact_saved_too_little`. Preflight overflow and on-error compaction stay as they are. Manual `/compact`, rewind, and model switch clear the gap (`compaction.rs:2662-2713`). Show one notice when the gap defers a compact. D9 stays off unless K0 says otherwise. D10 stays off unless K0 says reinjection dominates the floor.

## Critical files

| Path | Stream | Role |
|------|--------|------|
| `~/Projects/surmount/specs/0015_Session_Bus.md` | S | Read only. TOON is already the wire. |
| `~/Projects/surmount/specs/0016_Structured_Hierarchical_Subagents.md` | S | Read only. Live 0016 file name. |
| `plans/bus-eyes-hardening.md` | S | Existing names B1-B6, E, E2, audit path. Keep. |
| `justfile:763` `test-remote` | TDD | Filtered builder nextest. Requires a filter. L1 grants each run. Not the of-record gate. |
| `crates/codegen/xai-grok-shell/src/session_bus/` (new) | L2-S-sock | Listen, peer cred, lock, frames, methods |
| `crates/codegen/xai-grok-shell/src/session_bus/methods.rs` (new) | L2-S-sock then L2-S-act | Dispatch table. B1c first, then B4, then B3, then B6. |
| `crates/codegen/xai-grok-shell/src/session_bus/resolve.rs` (new) | L2-S-resolve | Title and id matchers |
| `crates/codegen/xai-grok-shell/tests/test_leader_stdio_integration.rs` | L2-S-sock | Test style to mirror |
| `crates/codegen/xai-grok-pager/src/app/bus_cmd.rs` (new) | L2-S-sock | `grok-oss bus` client |
| `crates/codegen/xai-grok-pager/src/app/cli.rs` | L2-S-sock | `Command::Bus` |
| `crates/codegen/xai-grok-pager-bin/src/main.rs` | L2-S-sock | Early `bus` dispatch |
| `crates/codegen/xai-grok-pager/src/app/bus_adapter.rs` (new) | L2-S-pager | AppView adapter, tick poll |
| `crates/codegen/xai-grok-pager/src/app/bus_origin.rs` (new) | L2-S-pager extract | Bus-origin tag so injected keys skip `on_operator_tui_key` |
| `crates/codegen/xai-grok-pager/src/app/bus_arm.rs` (new) | L2-S-arm | Arming and preemption state |
| `crates/codegen/xai-grok-pager/src/app/eyes.rs` | L2-S-pager E | Eyes entry |
| `crates/codegen/xai-grok-pager/src/app/eyes/live_leader.rs` | L2-S-pager | Delete live.json fallback |
| `crates/codegen/xai-grok-pager/src/app/eyes/session.rs` | L2-S-pager | PTY simulation labeled |
| `crates/codegen/xai-grok-pager/src/views/plan_approval_view.rs` | L3-S0-plan-cta | Trace only until S5 |
| `crates/codegen/xai-grok-pager/src/app/app_view.rs` | extract then closed | `handle_input_at_with_paste_provenance` |
| `crates/codegen/xai-grok-active-sessions/src/lib.rs` | L2-S-resolve | Registry title |
| `crates/codegen/xai-grok-active-sessions/src/active_session_heartbeat.rs` | L3-S0-registry | Title source |
| `crates/codegen/xai-grok-pager-pty-harness/` | L3-S0-harness, L2-S-docs e2e | Real TUI plus second process |
| `crates/codegen/xai-grok-tools/src/util/toon/` | L2-S-sock | Frame encode/decode, pin 0.7.0 |
| `crates/codegen/xai-grok-config/src/` | L2-S-sock | `[bus] allow_act`, `allow_approve` |
| `crates/codegen/xai-grok-pager/docs/user-guide/17-sessions.md` | L2-S-pager E then L2-S-docs | Eyes honesty |
| new `docs/user-guide/` TOON reference | L2-S-docs | Every verb, example TOON, errors, arming, preemption, tiers |
| `crates/codegen/xai-chat-state/src/actor/compaction.rs` | L2-K K2 | Soft trigger hysteresis |
| `crates/codegen/xai-chat-state/src/actor/plan_mode_revise_loop_acceptance.rs` | L2-K keep green | Existing 3-hour test |
| new file next to that acceptance | L2-K K1 | 200K+ fixture |
| `crates/codegen/xai-chat-state/src/actor/prune.rs` | L2-K read | Production prune; do not rewrite C |
| `crates/codegen/xai-chat-state/src/actor/prune_elide.rs` | L2-K read | Test-only reasoning elide stays test-only |
| `crates/codegen/xai-chat-state/src/actor/request_builder.rs` | L2-K read | Product calls `elide_plan_args` only |
| `justfile` | L2-runner | `check-remote` :532, `install` :2951 |
| `FORK.md` | L2-S-sock after B1 | One-sentence Session bus pointer |

## Reuse

| Symbol / module | Path | How |
|-----------------|------|-----|
| `toon-format` 0.7.0 | `xai-grok-tools/src/util/toon/` | Socket and stdio encode/decode. Pin stays. Round-trip every bus message type. |
| `short_toon_look` / `json_to_toon_dump` | `eyes/eyes_toon_dump.rs` | Eyes print. Bus `look` uses the same encoder. |
| `ActiveSession` | `xai-grok-active-sessions` | Cross-check `sessions`. Title for resolve. |
| `test_leader_stdio_integration` | shell tests | Mirror for `grok-oss bus` stdio. Leader JSON frames stay on the leader. |
| Leader file lock reopen | `leader/lock.rs` | Lock-file inode reopen. Bus lock is per-session and is taken before bind. Do not copy unlink-before-lock. |
| `on_operator_tui_key` | `live_leader.rs` | First-keystroke drop. Bus-origin keys skip it (S0 names the tag). |
| `PasteProvenance` | `app_view.rs:2403-2408` | Extend with a bus origin. |
| `xai-grok-pager-pty-harness` | harness crate | E2E if S0 says it can host a real TUI plus a second `grok-oss bus` process. Else in-process AppView plus temp runtime dir. |
| `--resume` title matching | `17-sessions.md:135` | Same ambiguity rule for `bus resolve`. |
| Production prune | `ChatStateActor::prune_items_for_turn_request` | K1 fixture calls this. Does not call test-only reasoning elide. |
| C6 lock tests | `compaction_auto_compact_regression_lock_tests.rs` | Keep green. K1 adds a near-trigger floor case. |
| 3-hour revise loop | `plan_mode_three_hour_revise_loop_stays_under_sixty_percent_with_compaction_gaps_above_sixty_minutes` | Keep green. |
| C4 banner tests | pager tracker | Keep green. |
| `eyes_touch_approve_is_rejected` | `cli.rs:1929-1950` | Keep as a contract. |

## Steps

### 1. Approve

File a GitHub issue on SurmountSystems/grok-oss with this plan body. Label enhancement. Spawn L2-S-trace and L2-K. Do not spawn product writers until the trace reports exist. D1 through D10 are settled in Read this first.

### 2. L2-S-trace (group 0)

Coordinator. First action is spawn the L3 tracers together. Reports: `/home/hunter/.agents/reports/l2-s-trace.md` and `/home/hunter/.agents/reports/l3-s0-bus-trace.md` (L2 synthesis of the L3 reports). No product edits.

L3 specialists:

- **L3-S0-plan-cta** (tracer). Plan panel real Revise/Comment/Exit dispatch, starting at `views/plan_approval_view.rs` and the plan CTA action path, and how to invoke it without a terminal key. Report `/home/hunter/.agents/reports/l3-s0-plan-cta.md`. Cite file:line. Mark each claim verified or inferred.
- **L3-S0-inject** (tracer). Cleanest injection point: `handle_input` with a bus-origin tag versus direct dispatch. It must not trip `on_operator_tui_key`. Quote the status-bar paint file:line; that path is the extract render file for the one `bus: connected <client>` call site. Report `/home/hunter/.agents/reports/l3-s0-inject.md`.
- **L3-S0-harness** (tracer). Whether `xai-grok-pager-pty-harness` can host a real TUI plus a second `grok-oss bus` process for the end-to-end test; otherwise an in-process AppView with the listener bound to a temp runtime dir. Report `/home/hunter/.agents/reports/l3-s0-harness.md`.
- **L3-S0-registry** (tracer). Registry title after `/rename` (heartbeat lag), and where pending-approval state lives for `state: waiting`. Report `/home/hunter/.agents/reports/l3-s0-registry.md`.
- **L3-S-spec-deltas** (tracer). Contradiction list 1-6 plus `enki-eyes/SKILL.md` lines for Hunter. Report `/home/hunter/.agents/reports/l3-s-spec-deltas.md`. Do not edit specs. Do not edit the host skill.

Code is gated on `l3-s0-bus-trace.md`.

S0 results (on disk, L2-S-trace finished): status-bar paint file is `crates/codegen/xai-grok-pager/src/app/agent_view/render.rs` (`AgentView::draw`). E2e home is `crates/codegen/xai-grok-pager-pty-harness/tests` (OS spawn). Rename lag is event-driven and unbounded until the next register, turn start, or global pause toggle. Waiting-state field is bus `state`, derived from `permission_queue` nonempty. Spec contradiction list: `/home/hunter/.agents/reports/l3-s-spec-deltas.md`. Group 1 still waits on K0 (`l3-k0-compaction-trace.md`).

S0 landed (L2-S-trace finished). Combined report: `/home/hunter/.agents/reports/l3-s0-bus-trace.md`. L2 report: `/home/hunter/.agents/reports/l2-s-trace.md`. Product writers still wait on K0.

- Status-bar paint file: `crates/codegen/xai-grok-pager/src/app/agent_view/render.rs` (`AgentView::draw`). Widget: `AgentStatusBar` (`views/agent_status.rs`). Call site: `status.push` into `layout.status_bar` (`render.rs:2013-2019`, `:2185-2196`, `:2245`). Do not invent a new basename. `views/status_bar.rs` is unused.
- Injection: `handle_input` with a bus-origin tag. Do not trip `on_operator_tui_key`.
- E2e home: pty-harness OS spawn, `crates/codegen/xai-grok-pager-pty-harness/tests`. Socket tests may stay in-process in `xai-grok-shell`.
- Rename lag: no heartbeat interval. Unbounded until the next register, turn start, or global pause toggle.
- Waiting-state field: bus `state`. Not registry `activity`. `pending-approval` is a `look` payload, not `summary.json`.
- Spec contradictions: `/home/hunter/.agents/reports/l3-s-spec-deltas.md`.

### 3. L2-K K0 (group 0, with S traces)

Coordinator. First action is spawn L3-K0. Report `/home/hunter/.agents/reports/l2-k.md`.

- **L3-K0** (tracer). Decompose a real post-compact request into SP, rules, reminder, summary, and tail token counts. Read-only sources: session dir `compaction_requests/` (96 files), `chat_history.jsonl`, `compaction/segment_176.md`. Set the fixture constants from that. State the post-compact floor and per-cycle growth with production prune on. Reproduce the 200K+ loop on HEAD or report that it cannot. Report `/home/hunter/.agents/reports/l3-k0-compaction-trace.md`.

K1 and K2 wait on that report.

K0 results (on disk, L2-K finished K0 only): living AUTO check is `GrokSessionActor::check_auto_compact_needed` in `crates/codegen/xai-grok-shell/src/session/compaction.rs`. Path `crates/xai-chat-state/src/actor/compaction.rs` does not exist. The 3-hour fixture starts at 16_384 tokens and uses test-only `elide_plan_args_and_reasoning`. Production `build_request` calls `elide_plan_args` only. Observed compact floors sit under 60% of 256000. Real re-arm is occupancy returning to 250K+ (store prune is request-copy only). Sampled gaps include 389 seconds and 1302 seconds. D8 20% add-on at 88538 is 139738, still under 95%. D9 stays off. D10 stays off: sampled remainder is dominated by the rules user item, not completed-subagent or skill reinjection. K1 writes the named 200K+ tests. If they cannot be made red on HEAD, L2-K reports to L1 rather than weakening them.

### 4. L2-S-sock B1 (group 1, after S0)

S1 = B1. Socket, peer cred, lock, sessions, look, subagents, owns, TOON frames in shell. `grok-oss bus` client. UI adapter is pager (L2-S-pager), not this L2.

L3s:

- **L3-S-sock-red** writes the B1 named tests in new files, then on L1 grant runs each on HEAD with `nice -n 19 just test-remote -p xai-grok-shell -- <exact test name>` and quotes the failing assert.
- **L3-S-sock-impl** makes them pass. Same command must pass after the land.
- **L3-S-sock-review** quotes both runs and confirms no loosened assert.

Red tests first (keep December 8 names, plus the brief's new ones):

- `session_bus_socket_mode_is_0600_and_directory_is_0700`
- `session_bus_so_peercred_rejects_other_uid` (the brief also listed `bus_so_peercred_rejects_other_uid`; that duplicate is dropped. One contract, `session_bus_` prefix, same as the other socket tests)
- `session_bus_world_readable_runtime_dir_is_refused`
- `session_bus_symlinked_socket_path_is_refused`
- `session_bus_bind_temp_then_rename_does_not_unlink_a_live_socket`
- `session_bus_stale_socket_is_removed_when_lock_can_be_taken`
- `session_bus_live_socket_is_not_unlinked_while_lock_is_held`
- `session_bus_l2_and_l3_get_no_socket`
- `grok_oss_bus_sessions_matches_grok_oss_running`
- `bus_sessions_lists_title_and_act_armed`
- `bus_works_with_no_leader_sock_and_leaves_no_live_json`
- `grok_oss_bus_look_returns_last_three_turns_goal_plan_and_pending_approval`
- `session_bus_socket_frames_are_toon_and_validated_before_field_read`
- `session_bus_unknown_event_kind_is_skipped`
- `session_bus_malformed_toon_frame_is_rejected_without_reading_fields`
- `session_bus_message_over_64_kib_is_rejected`
- `session_bus_ninth_subscriber_is_rejected`

Unix-only for this wave. Windows stubs compile.

Later waves on this same L2: B2 after B1, then group 3b B1c after L2-S-arm's report (connect/disconnect CLI in `bus_cmd.rs`), then B4 after B2 and B1c, then B5 after B4. Each wave has its own red-test L3, implementer L3, reviewer L3. Same L2. Serial on `session_bus/` among B2, B4, and B5. B1c writes `bus_cmd.rs` and, if connect is a socket method, `methods.rs` first. B4 and B5 do not wait on S5. They write only under `xai-grok-shell/src/session_bus/**` and the new mcp-serve module.

B1c red tests (crate `xai-grok-pager`, after L2-S-arm's report):

- `grok_oss_bus_connect_requires_allow_act`
- `grok_oss_bus_connect_arms_and_records_client`
- `grok_oss_bus_disconnect_always_allowed`
- `grok_oss_bus_connect_without_client_flag_uses_GROK_BUS_CLIENT`
- `bus_act_from_other_client_is_refused_with_not_armed`
- `grok_oss_bus_connect_ambiguous_name_errors_and_arms_nothing`
- `bus_sessions_reports_id_binary_version_and_built_at`
- `bus_sessions_reports_running_binary_not_installed_binary`
- `grok_oss_bus_connect_by_session_id_arms_that_session`
- `grok_oss_bus_connect_by_id_ignores_duplicate_titles`
- `grok_oss_bus_disconnect_by_session_id`
- `grok_oss_bus_connect_ambiguous_name_error_lists_binary_per_match`

B1c addendum (same wave, same L3 that owns `bus_cmd.rs`, field recording beside the existing `sessions` handler, no new files, merge order unchanged). This block is the canonical contract. Every L2 and L3 reads it from this file.

1. `bus sessions` entries add `id`, `binary_version` (crate version plus git short hash, baked in at build; reuse pager-bin `version_stamp.rs` / `VERSION_WITH_COMMIT`), and `binary_built_at` (RFC 3339, baked at build; `SOURCE_DATE_EPOCH` already watched in `build.rs`). The running process records these at process startup, so they describe the running binary.
2. `bus connect` and `bus disconnect` accept a session title or a session id. An exact id match always wins and is never ambiguous. An ambiguous title errors, arms nothing, and lists each match's `id`, `binary_version`, and `binary_built_at`.
3. The six new tests by name (crate `xai-grok-pager`, same red/green as the rest of B1c: one `nice -n 19 just test-remote -p <crate> -- <exact test name>` at a time, granted by L1):
   - `bus_sessions_reports_id_binary_version_and_built_at`
   - `bus_sessions_reports_running_binary_not_installed_binary`
   - `grok_oss_bus_connect_by_session_id_arms_that_session`
   - `grok_oss_bus_connect_by_id_ignores_duplicate_titles`
   - `grok_oss_bus_disconnect_by_session_id`
   - `grok_oss_bus_connect_ambiguous_name_error_lists_binary_per_match`
4. Docs step in "Connect an elephant" (Step 9, L2-S-docs copies this into the TOON reference). With no name given, the elephant uses its own name (bot "Grok OSS" connects to session "Grok OSS"). On a title tie it picks the newest `binary_built_at` and connects by `id`. If still tied it asks the operator. Include this example TOON `sessions` reply with two same-titled entries, and the matching `connect <id>` reply. The elephant chooses the second row because `binary_built_at` is newer:

```
v: 1
sessions[2]{id,title,act_armed,binary_version,binary_built_at}:
  01JFOLDSESSION00000000000000,Grok OSS,false,1.0.44-c37ac0b8,2026-12-09T12:00:00Z
  01JFNEWSESSION00000000000000,Grok OSS,false,1.0.45-5e2ca35c,2026-12-10T18:00:00Z
```

```
v: 1
id: 01JFNEWSESSION00000000000000
act_armed: true
connected_client: elephant
```

5. E2e extension (same named acceptance test, same temp `GROK_HOME` whose config already has `[bus] allow_act = true` and `allow_approve = true`, never `~/.grok/config.toml`): start two sessions with the same title under that temp `GROK_HOME`, then connect by id with `--client e2e`, and assert that only that session's status bar shows `bus: connected e2e`.
6. Coverage table rows for items 1 and 2 (already in the coverage table as "Item 1: bus sessions reports id, binary_version, binary_built_at from the running binary" and "Item 2: connect and disconnect accept title or session id; exact id always wins; ambiguous title lists id, binary_version, binary_built_at per match"). The six named tests in item 3 each have their own coverage row. The docs step in item 4 and the e2e extension in item 5 also have coverage rows.

B2 red tests:

- `transcript_since_turn_id_returns_deltas_only`
- `transcript_does_not_return_the_full_session_text`
- `owns_returns_the_layer_that_holds_the_write_set_for_a_path`

B4 red tests:

- `event_seq_increases_within_a_session`
- `missing_seq_emits_gap`
- `subscribe_since_seq_replays_missed_events`
- `approval_needed_reaches_subscriber_in_less_than_one_second`
- `slow_subscriber_does_not_stall_the_session`
- `subscribe_without_max_tokens_per_min_is_rejected`

B5 red tests:

- `mcp_serve_bus_exposes_look_sessions_transcript_owns_as_tools`
- `mcp_serve_bus_exposes_events_since_and_bus_wait`
- `mcp_serve_bus_does_not_open_a_network_listener`
- `mcp_tool_results_are_toon`

### 5. L2-S-resolve (group 1, with sock)

Find-by-name. Pure matchers. Sock wires `bus resolve` after this module exists. Sock wires `bus connect` / `disconnect` after the L2-S-arm report, because connect also arms.

L3s: red-test writer, implementer, reviewer.

Red tests first:

- `bus_resolve_matches_title_case_insensitively_and_errors_on_ambiguity`
- `bus_resolve_falls_back_to_summary_generated_title_then_cwd_basename`

Uses S0 registry facts for heartbeat lag. Titles from the live registry row, then `generated_title`, then `session_summary`, then cwd basename. Several matches is an error that lists them.

### 6. L2-S-pager (group 1 extract, then E, then S5)

First L3 is extract: create `bus_arm.rs` as a stub only, and add the one status-bar call site in `crates/codegen/xai-grok-pager/src/app/agent_view/render.rs` (`AgentView::draw`, `status.push` into `layout.status_bar`). That is the S0-named render file. Then that file is closed to arm. Move bus-origin tagging and the tick poll hook into `bus_origin.rs` and `bus_adapter.rs`. L2-S-arm fills `bus_arm.rs` only and never edits a render file.

Then E (S2): eyes `look`/`expect`/`score` become bus clients. Delete the `live.json` fallback. Keep the PTY simulation only when no L1 socket exists, and label it.

Then S5/E2 after B3: `type`, `key`, `touch revise|comment|exit`, `scroll` drive the actual TUI via the S0 injection point, tagged as bus origin.

L3s per wave: red-test writer, implementer, reviewer.

Red tests first:

- `eyes_look_reads_live_l1_through_session_bus_not_leader_sock_exists`
- `eyes_look_over_bus_matches_live_tui_composer_plan_and_queue`
- `eyes_look_prints_toon`
- `eyes_type_and_key_fail_closed_when_allow_act_is_false` (E; stays after E2)
- `eyes_touch_approve_is_rejected` (already green; keep)
- `operator_first_keystroke_ends_eyes_control`
- PTY path remains a named simulation when no L1 socket exists

S5 red tests (after B3 and S0 inject report):

- `bus_type_inserts_into_the_real_composer_without_enter`
- `bus_key_enter_submits_the_real_prompt_when_armed`
- `bus_touch_revise_comment_exit_drive_the_real_plan_panel`
- `bus_touch_approve_is_rejected_and_plan_approve_has_no_bus_path`
- `bus_scroll_moves_the_real_transcript_and_plan_body`
- `bus_injected_keys_do_not_trip_operator_preemption`
- `eyes_type_inserts_into_live_composer_when_allow_act`
- `eyes_key_enter_reaches_live_tui_when_allow_act`
- `eyes_type_and_key_append_to_bus_audit_log`

`default_controls` still listing approve is removed as part of S5 so the CLI and the control list match.

### 7. L2-S-arm (group 2, after pager extract)

S6. Preemption and arming. Owns `bus_arm.rs` only. Connecting is the arm. There is no `/bus arm` or `/bus off`.

L3s: red-test writer, implementer, reviewer.

Red tests first:

- `bus_connect_arms_the_named_session_and_status_bar_shows_connected`
- `bus_act_without_connect_is_refused_with_not_armed`
- `operator_first_keystroke_disarms_until_next_connect`
- `bus_disconnect_disarms_and_clears_the_status_bar`
- `operator_first_keystroke_clears_the_status_bar`
- `bus_connect_is_rejected_when_allow_act_is_false`

### 8. L2-S-act (group 3)

S4 = B3, then later S9 = B6.

B3 red tests:

- `interject_rejected_when_allow_act_is_false`
- `queue_rejected_when_allow_act_is_false`
- `interject_round_trips_and_tui_shows_bus_client_attribution`
- `act_with_reused_origin_id_is_refused`
- `interject_must_not_address_an_l3`
- `bus_audit_log_appends_every_act_with_client_origin_id_and_time`
- `bus_audit_log_is_mode_0600`
- `bus_audit_log_records_type_key_touch_scroll_with_client_and_origin`
- `bus_audit_log_records_connect_and_disconnect_with_client_and_time` (after B1c so connect exists)

Audit path stays `~/.local/state/grok-oss/bus-audit.jsonl`. Directory 0700, file 0600.

B6 red tests:

- `approve_rejected_when_allow_approve_is_false`
- `approve_rejected_when_allow_act_is_false_even_if_allow_approve_is_true`
- `deny_same_gates`
- `bus_readonly_rejects_act_tier_and_allows_look`

Plan-panel Approve stays unreachable.

### 9. L2-S-docs (group 4)

S10. TOON command reference in the user-guide (new file next to `17-sessions.md`), registered where the docs-pin test requires. The basename `registered_features_are_documented.rs` was not found this turn; `config_docs/mod.rs` has `registered_features_have_pin_rows`. The docs L3 finds the live registrar and enrolls the new file. Section order in the TOON reference: connect, disconnect, then the rest of the verbs, then errors, then "Connect an elephant." That last section covers, in this order, each with one example TOON reply: the two `[bus]` lines the operator adds to `~/.grok/config.toml`; `bus sessions`; with no name given, the elephant uses its own name (bot "Grok OSS" connects to session "Grok OSS"); when two live sessions share that title, it picks the newest `binary_built_at` and connects by `id`, and if they are still tied it asks the operator. Copy the example TOON `sessions` reply with two same-titled entries and the matching `connect <id>` reply from the B1c addendum item 4. Then `bus connect NAME --client NAME` and the `GROK_BUS_CLIENT` fallback; what the status bar shows while connected; how the operator's first keystroke takes control back and clears the status bar; `bus disconnect NAME`. Grok Bot writes `/connect-session` from this section. This plan never edits `~/.grok/config.toml`. Fix the `17-sessions.md` eyes section after E. The registered-docs test must pass.

L3s: red-test writer (e2e + docs pin), implementer, reviewer.

Acceptance named test:

- `bus_e2e_second_process_connects_by_title_looks_types_scrolls_expects_and_operator_key_disarms`

The e2e process uses a temp `GROK_HOME` whose config already has `[bus] allow_act = true` and `allow_approve = true`. It never reads or writes `~/.grok/config.toml`. Connect uses `--client e2e`. In a real TUI session titled "E2E Probe", a second `grok-oss bus` process connects by title, runs look, type, key Tab, scroll and expect, and the human-visible TUI shows each effect, including the status bar `bus: connected e2e`. Then a simulated operator keystroke disarms the session, the status bar no longer shows connected, and the next act fails with `preempted`. Same temp `GROK_HOME`, B1c addendum item 5: start two sessions with the same title under that temp `GROK_HOME`, then connect by id with `--client e2e`, and assert that only that session's status bar shows `bus: connected e2e`. Harness choice comes from L3-S0-harness.

### 10. L2-K K1 then K2 (group 1 for K1, K2 after HEAD `test-remote` quotes a fail)

New file next to the existing acceptance, same actor module. The fixture must (a) start at 213,953 and at 240,000 (below the 98% trigger), (b) use the production prune path (`ChatStateActor::prune_items_for_turn_request`, not the test-only reasoning elide) and keep Reasoning growth, (c) use a real compaction result sized by K0 with floors of 62.6K, 88.5K, 109.7K and 126.2K, (d) run both triggers, 95% and 98%, (e) include newest-tool-result spikes of 60K tokens.

L3-K1 red tests:

- `plan_mode_start_over_200k_compacts_at_most_once_per_eight_revise_cycles`
- `plan_mode_start_over_200k_post_compact_occupancy_is_at_least_25_percent_of_window_below_trigger`
- `plan_mode_fixture_uses_the_production_prune_path_not_the_test_only_reasoning_elide`
- `auto_compact_does_not_refire_until_tokens_regrow_after_saved_too_little` (shell level, `create_test_actor`, same style as the C6 lock tests, with a floor near the trigger)
- `auto_compact_hard_overflow_still_fires_inside_the_regrowth_gap`

Keep the existing 3-hour test green. Keep the C4 banner tests green. Do not loosen any threshold.

L3-K1, on L1 grant, runs each new test on HEAD with `nice -n 19 just test-remote -p xai-chat-state -- <exact test name>` and quotes the failing assert. If that run is green on HEAD with K0's real constants, L2-K reports that to L1 and does not start K2. It does not weaken the test.

L3-K2 implementer (only if those HEAD runs quoted a fail): hysteresis as in Approach. L2-K settles D8, D9, and D10 from the K0 report. Default D8 is 20% of the window unless K0 shows a better number. D9 and D10 stay off unless K0 shows they matter. Never loosen a threshold. After the land, the same `just test-remote` commands must pass.

L3-K-review: quotes both runs and confirms no loosened asserts.

### 11. L2-runner (group 5)

After both streams' writer L2 reports say landed: `nice -n 19 just check-remote`, then `just install`. Report named-fail count and why each remaining named test failed (quoted assert or hang). Hung named tests take highest prejudice. Do not restart a live remote compile at five minutes. Writers do not start that recipe. No cargo on this laptop. No commit, no push.

The runner report ends with the exact `[bus]` lines the operator must add to `~/.grok/config.toml` to opt in. This plan never edits that file.

### Operator residual

This session never edits `~/.grok/config.toml`. After install, the operator adds `[bus] allow_act = true` and `allow_approve = true` themselves, from the runner report. L2-S-docs writes a "Connect an elephant" section in the TOON reference from B1c addendum item 4 and Step 9: those two `[bus]` lines, `bus sessions`, with no name given the elephant uses its own name, on a title tie it picks the newest `binary_built_at` and connects by `id`, if still tied it asks the operator, the example TOON `sessions` reply with two same-titled entries and the matching `connect <id>` reply copied from B1c item 4, `bus connect NAME --client NAME` (and the `GROK_BUS_CLIENT` fallback), what the status bar shows while connected, how the operator's first keystroke takes control back and clears the status bar, and `bus disconnect NAME`. Grok Bot writes `/connect-session` from this section.

## Risks

- C1-class trim of a tool result the model still needs is already mitigated in HEAD (keep latest 3, latest plan.md write). K must not loosen those.
- S0 may say the pty-harness cannot host a second process. Then e2e is in-process AppView plus a temp runtime dir, still named `bus_e2e_second_process_connects_by_title_looks_types_scrolls_expects_and_operator_key_disarms` if a second OS process is still spawned against that temp dir. If even that is impossible, L2-S-docs reports BLOCKED to L1 rather than weakening the test.
- Injected keys that are not tagged bus-origin trip `on_operator_tui_key` and look like operator preemption. S0 inject plus the named test `bus_injected_keys_do_not_trip_operator_preemption` own that.
- Immediate re-attach after a keystroke is today's eyes bug. D3 is settled: first keystroke disarms until the next `bus connect`.
- K2 hysteresis can hide a real overflow. Hard-overflow and on-error paths stay ungated. Named test `auto_compact_hard_overflow_still_fires_inside_the_regrowth_gap`.
- If K0 cannot reproduce the 200K+ loop, K2 does not invent a product change. L2-K reports to L1.
- Leader unlink-before-lock copied into the bus.
- Eyes keep `live.json` and look green without a live L1.
- `[bus]` defaults flipped on.
- Audit log placed on tmpfs. Path stays `~/.local/state/grok-oss/bus-audit.jsonl`.
- `toon-format` is pre-1.0. Pin 0.7.0. Round-trip every message type.
- Two L3s editing `cli.rs` or `app_view.rs`. Merge order above. Extract first.
- Grok Bot skill written in this tree. It is not. Grok Bot writes it against the TOON reference doc.
- Specs edited in this session. They are not.

## Verification

Red then green per named test. Observed red is a quoted fail from `nice -n 19 just test-remote -p <crate> -- <exact test name>` on HEAD (`justfile:763`). Observed green is the same command after the land. L1 grants each `test-remote` in turn. One `test-remote` or `check-remote` at a time. File-level rustfmt `--edition 2024 --check` on edited `.rs`. No crate-wide cargo on this laptop. Of-record proof is one `nice -n 19 just check-remote` after S and K writers land, then `just install`. Named-fail count from that run is of-record. A filtered `test-remote` is not that gate.

S acceptance: the e2e named test. K acceptance: at most one AUTO compact per eight Revise cycles from a 213,953 start, occupancy at least 25 percent of the window below the trigger, hard-overflow still fires, existing 3-hour and C4 tests stay green.

## Open questions

None. D1 through D10 are settled in Read this first. Product writers wait on the trace reports.

## Coverage table

Every section and bullet of `/home/hunter/Downloads/bus-prompt.txt` maps to a plan step, an L2, and an L3. Nothing is unmapped.

| Brief item | Plan step | L2 | L3 | Notes |
|------------|-----------|----|----|-------|
| Rules: L1 plans and spawns | Agent notes, Launch groups, Step 1 | L1 | | |
| Rules: L2 coordinates only | Agent notes | every L2 | | |
| Rules: L3 implements or reviews, never spawns | Agent notes | | every L3 | |
| Rules: no L4 | Agent notes | | | |
| Rules: do not call a layer a parent or a child (0016 4.2) | Agent notes | | | |
| Rules: model grok-4.6 xhigh | Agent notes | | | |
| Rules: red test first, watch it fail, then green | Agent notes TDD, Verification | each product L2 | red-test then implementer | Red is quoted `just test-remote` fail on HEAD. Green is the same command after the land. L1 grants each run. |
| Rules: named tests are contracts | Agent notes, Verification | | | |
| Rules: Step 1 files a GitHub issue with this plan body | Step 1 | L1 | | After Approve |
| Rules: no cargo on this laptop | Verification, Step 11, Agent notes TDD | L2-runner | | `test-remote` is the builder, not this laptop. |
| Rules: one runner L2 `nice -n 19 just check-remote` then `just install` | Step 11 | L2-runner | L3 that runs the recipes | |
| Rules: no commit, no push | Agent notes, Step 11 | | | |
| Rules: leave `~/Projects/surmount/surmount/` and specs alone (read only) | Read this first, Context | L2-S-trace | L3-S-spec-deltas | |
| Rules: do not write the elephant-side `/connect-session` skill | Read this first | | | **Dropped.** Grok Bot writes it against the TOON doc. |
| Rules: reports go to `~/.agents/reports/` | Agent notes | every L2 | every L3 | |
| Rules: cite file:line facts; do not re-derive | Context | | | |
| Rules: Inferred confirmed by an L3 first, written to a report before code | Steps 2-3 | L2-S-trace, L2-K | S0 tracers, K0 | |
| Start from existing plan: `plans/bus-eyes-hardening.md` in 5e2ca35c | Context | | | Keep names and decisions |
| Start: Operator answers of 2026-12-08 | Context | | | |
| Start: stream names B1..B6, E, E2 | Steps 4-8 | L2-S-sock, pager, act | | |
| Start: test names from that plan | Steps 4-8 | those L2s | red-test L3s | |
| Start: audit log `~/.local/state/grok-oss/bus-audit.jsonl` | Step 8 | L2-S-act | B3 implementer | |
| Start: keep those names and decisions; do not re-plan from scratch | Context, Approach | | | |
| Start: this plan adds find-by-name | Step 5 | L2-S-resolve | | |
| Start: full eyes verb set on the bus | Step 6 | L2-S-pager | | |
| Start: real TUI control | Step 6 S5 | L2-S-pager | | |
| Start: per-session arming | Step 7 | L2-S-arm | | |
| Start: TOON reference doc | Step 9 | L2-S-docs | | |
| Start: end-to-end test | Step 9 | L2-S-docs | | |
| Start: stream K | Steps 3, 10 | L2-K | | |
| Start: gates met, 0015 TOON wire (4.9 items 4-11, changelog 2026-12-09) | Context | | | B1 no longer waits on specs |
| Start: 0016 4.1 item 12 Structured Hierarchical Subagents | Context | | | Already on disk |
| Start: W-1 landed, cli.rs:17-18, test 1929-1950, subcommands 26-28, 17-sessions.md:345-389, justfile:535-538 | Context | | | **Already landed. Do not redo.** |
| Start: B1-B6, E, E2 not started (no session_bus, no SO_PEERCRED, allow_act, [bus], mcp-serve) | Context, Steps 4-8 | | | |
| Start: specs working tree uncommitted 0016 rename; plan still cites old name | Context, D6 | L2-S-trace | L3-S-spec-deltas | **Deferred.** This repo does not edit specs. Cite the live file name in this plan. |
| Elephant: `grok-oss bus <method>` on horizon, one process per call, TOON stdout | Approach, Step 4 | L2-S-sock | sock-impl | |
| Elephant: spec form 0015 4.2 item 15 | Step 4 | L2-S-sock | | |
| Elephant: `bus sessions` field list | Elephant table, Step 4 | L2-S-sock | | `title` and `act_armed` also resolve/arm |
| Elephant: `bus resolve NAME` (read, does not arm), match rules, 17-sessions.md:135 | Step 5 | L2-S-resolve | | |
| Elephant: `bus connect NAME` (act, resolves and arms), `bus disconnect NAME` (always allowed) | Step 7, Step 4 later | L2-S-arm, L2-S-sock | | Settled D1. Sock wires CLI after arm report. |
| Elephant: title source heartbeat.rs:75-85, fallbacks, idle row with no title | Step 5, S0 registry | L2-S-resolve, L2-S-trace | L3-S0-registry | |
| Elephant: read tier verbs (0015 4.3 and 4.11) | D2, Steps 4, 6, 8 | sock, pager, act | | |
| Elephant: act tier verbs | D2, Steps 6-8 | pager, arm, act | | |
| Elephant: gated approve/deny | D4, Step 8 B6 | L2-S-act | | |
| Elephant: session as name or id, `GROK_BUS_SESSION`, nothing remembered | D5, Steps 4-5 | sock, resolve | | |
| Elephant: TOON `v: 1`, error codes list | Elephant table, Step 9 | L2-S-docs, L2-S-sock | | |
| Elephant: eyes keeps working; bus client when session exists | Step 6 E | L2-S-pager | | |
| Elephant: L1 writes exact field names and error codes into TOON ref | Elephant table + Step 9 | L2-S-docs | docs implementer | L1 records names in this plan. Docs L3 writes the user-guide file. L1 does not edit product. |
| Elephant: elephant skill written against that doc | Read this first | | | **Dropped here.** Grok Bot. |
| Verified: eyes verbs cli.rs:231-285 | Context | L2-S-pager | | |
| Verified: TOON eyes_toon_dump.rs:15, look cap | Context, Reuse | L2-S-pager | | |
| Verified: toon-format 0.7.0 | Reuse, Critical files | L2-S-sock | | |
| Verified: live mode JSON mailbox, leader.sock exists check live_leader.rs:122-124 | Context, Step 6 | L2-S-pager | | Delete live.json fallback |
| Verified: live.json :168-212, :238-263 | Step 6 | L2-S-pager | | |
| Verified: republish tick app_view.rs:5433, event_loop.rs:2346 | Step 6 extract | L2-S-pager | extract L3 | |
| Verified: apply composer only :280-297 | Context | L2-S-pager | | |
| Verified: in-memory EyesSession session.rs:139-165, :247-265, :307-343, :345-376 | Context, Step 6 S5 | L2-S-pager | | Replace with real TUI |
| Verified: apply_fake_session_response :261-270 | Step 6 S5 | L2-S-pager | | |
| Verified: touch appends "touched X" :322-325 | Step 6 S5 | L2-S-pager | | |
| Verified: user guide 17-sessions.md:349-353, 389 | Step 9 | L2-S-docs, L2-S-pager E | | |
| Verified: SKILL.md opposite :141, :123 | Step 2 | L2-S-trace | L3-S-spec-deltas | List for Hunter. Outside repo. |
| Verified: main.rs:2063-2064 vs cli.rs:209-211 | Step 6, 9 | L2-S-pager, docs | | Align copy |
| Verified: leader default off app/mod.rs:501-535 | Context | | | Bus must not depend on leader.sock |
| Verified: no leader.sock, no ~/.grok/eyes, PTY session.rs:538-540 | Step 4, 6 | sock, pager | | `bus_works_with_no_leader_sock_and_leaves_no_live_json` |
| Verified: preemption app_view.rs:2419-2420, live_leader.rs:329-350, re-mark :256, PasteProvenance :2403-2408 | Steps 2, 6, 7 | trace, pager, arm | L3-S0-inject | |
| Verified: touch approve rejected; default_controls still lists approve session.rs:494-502 | Step 6 S5 | L2-S-pager | | |
| Verified: registry lib.rs:19-84, list_live_in :135, is_pid_alive :313, running_sessions.rs:44-69, heartbeat | Steps 4-5 | sock, resolve | L3-S0-registry | |
| Verified: activity working or idle only; derive waiting from TUI | Step 4, S0 | sock | L3-S0-registry | |
| Verified: subagents AgentView.subagent_sessions, depth L2/L3, interject.rs:20-33, 17-sessions.md:39 | Step 4 | L2-S-sock | | |
| Verified: UI state in AppView; December 8 plan put whole bus in shell; correct split | Approach, Critical files | sock vs pager | | |
| Verified: Command enum no Bus, no mcp-serve; mcp_cmd.rs:66-94; xai-grok-mcp is client | Step 4, B5 | L2-S-sock | | |
| Verified: leader anti-pattern, do not extend | Approach | | | |
| Verified: 0015 sockets, modes, peer cred, bind temp rename, lock, CLOEXEC, no abstract, 8 subs, 64 KiB, backlog 16 (4.2 items 2-13) | Step 4 | L2-S-sock | | |
| Verified: L2 and L3 get no socket (4.2 item 18) | Step 4 | L2-S-sock | | `session_bus_l2_and_l3_get_no_socket` |
| Verified: frames 4-byte BE length plus TOON v:1 (4.9 items 4-11) | Step 4 | L2-S-sock | | |
| Verified: act off unless allow_act (4.4 item 3) | D1, Step 7 | L2-S-arm | | |
| Verified: approve/deny need allow_approve (4.4 item 4) | D4, Step 8 | L2-S-act | | |
| Verified: acts show `[bus: <client>]` (4.4 item 5) | Step 8 | L2-S-act | | |
| Verified: interject/queue L1 or watched L2, never L3 (4.4 item 5) | Step 8 | L2-S-act | | `interject_must_not_address_an_l3` |
| Verified: origin bound 1 (4.4 item 10) | Step 8 | L2-S-act | | |
| Verified: output denied, 80-token fields, `<withheld:CLASS>` (4.5 items 2-5) | D7, Step 4 look | sock, pager | | |
| Verified: ring 1024, approval.needed under 1 s (4.10) | Step 4 B4 | L2-S-sock | | |
| Verified: tests in Rust, style test_leader_stdio_integration.rs, no Python (0015 4.8 item 8) | Reuse, Steps 4-9 | | | |
| Verified: harness xai-grok-pager-pty-harness lib.rs:1-12, plan_approval_resume | Step 2, 9 | trace, docs | L3-S0-harness | |
| Verified: justfile check-remote :532, install :2951 | Step 11 | L2-runner | | |
| Contradiction 1 (missing methods in 0015 4.3) | D6, Step 2 | L2-S-trace | L3-S-spec-deltas | Additive spec deltas. This repo implements the verbs. |
| Contradiction 2 (no title in sessions) | D6, Step 4-5 | sock, resolve | L3-S-spec-deltas | Field ids append-only |
| Contradiction 3 (act off vs elephant types) | D1, Operator residual | L2-S-docs, L2-runner | | Settled. Defaults stay off. Operator adds `[bus]` lines from the runner report. This plan never edits `~/.grok/config.toml`. |
| Contradiction 4 (attribution for type/key) | D6, Step 8 | L2-S-act | L3-S-spec-deltas | |
| Contradiction 5 (output denied vs eyes look last 3) | D7 | pager | | Keep spec default, mark withheld |
| Contradiction 6 (SKILL.md vs CLI/guide) | Step 2, 9 | trace, docs | L3-S-spec-deltas | Fix guide and tests. List SKILL.md lines for Hunter |
| Inferred: plan panel Revise/Comment/Exit dispatch | Step 2 | L2-S-trace | L3-S0-plan-cta | Report before S5 code |
| Inferred: injection point vs on_operator_tui_key | Step 2 | L2-S-trace | L3-S0-inject | Report before S5/S6 code |
| Inferred: pty-harness plus second bus process | Step 2 | L2-S-trace | L3-S0-harness | Report before e2e code |
| Inferred: /rename heartbeat lag; pending-approval for state waiting | Step 2 | L2-S-trace | L3-S0-registry | Report before resolve/sessions state field |
| Inferred report path l3-s0-bus-trace.md | Step 2 | L2-S-trace | synthesis | |
| Streams: L2-S one serial chain in the brief | Launch groups, Approach | split into L2-S-sock, resolve, pager, arm, act, docs | | Brief asked one serial L2-S. This plan splits where files are independent, per the Operator's parallelism instruction. Shared files stay serial. |
| S0 trace | Step 2 | L2-S-trace | five L3s | |
| S1 = B1 | Step 4 | L2-S-sock | red, impl, review | |
| S2 = E | Step 6 | L2-S-pager | red, impl, review | |
| S3 = B2 | Step 4 later | L2-S-sock | red, impl, review | |
| S4 = B3 | Step 8, group 3a | L2-S-act | red, impl, review | Does not wait on B4/B5 except `methods.rs` after B4. |
| S5 = E2 plus real control | Step 6 later | L2-S-pager | red, impl, review | Gated on S0 inject + B3 |
| S6 = preemption and arming | Step 7 | L2-S-arm | red, impl, review | |
| S7 = B4 events | Step 4 later, group 3b | L2-S-sock | red, impl, review | After B2 and B1c. Parallel with 3a. Does not wait on S5. |
| S8 = B5 mcp-serve bus stdio | Step 4 later, group 3b | L2-S-sock | red, impl, review | After B4. Parallel with 3a. |
| S9 = B6 approve/deny | Step 8 later | L2-S-act | red, impl, review | Plan Approve never reachable |
| S10 = TOON reference doc | Step 9 | L2-S-docs | red, impl, review | Connect, disconnect, rest, errors, then Connect an elephant (config lines, sessions, no-name uses own name, title tie newest binary_built_at then connect by id, still-tied asks operator, example TOON from B1c item 4, connect --client, status bar, first keystroke, disconnect; one example TOON each). Grok Bot writes /connect-session from that section. |
| Names from Dec 8 plan stay | Context | | | |
| Test: bus_resolve_matches_title_case_insensitively_and_errors_on_ambiguity | Step 5 | L2-S-resolve | red | |
| Test: bus_resolve_falls_back_to_summary_generated_title_then_cwd_basename | Step 5 | L2-S-resolve | red | |
| Test: bus_sessions_lists_title_and_act_armed | Step 4 | L2-S-sock | red | |
| Test: bus_works_with_no_leader_sock_and_leaves_no_live_json | Step 4 | L2-S-sock | red | |
| Test: eyes_look_over_bus_matches_live_tui_composer_plan_and_queue | Step 6 | L2-S-pager | red | |
| Test: bus_type_inserts_into_the_real_composer_without_enter | Step 6 S5 | L2-S-pager | red | |
| Test: bus_key_enter_submits_the_real_prompt_when_armed | Step 6 S5 | L2-S-pager | red | |
| Test: bus_touch_revise_comment_exit_drive_the_real_plan_panel | Step 6 S5 | L2-S-pager | red | Gated on S0 plan-cta |
| Test: bus_touch_approve_is_rejected_and_plan_approve_has_no_bus_path | Step 6 S5 | L2-S-pager | red | |
| Test: bus_scroll_moves_the_real_transcript_and_plan_body | Step 6 S5 | L2-S-pager | red | |
| Test: bus_injected_keys_do_not_trip_operator_preemption | Step 6 S5 | L2-S-pager | red | Gated on S0 inject |
| Test: operator_first_keystroke_ends_bus_control | Step 7 | | | **Dropped.** Replaced by operator_first_keystroke_disarms_until_next_connect. |
| Test: bus_connect_arms_the_named_session_and_status_bar_shows_connected | Step 7 | L2-S-arm | red | |
| Test: bus_act_without_connect_is_refused_with_not_armed | Step 7 | L2-S-arm | red | `not_armed` means not connected |
| Test: operator_first_keystroke_disarms_until_next_connect | Step 7 | L2-S-arm | red | |
| Test: bus_disconnect_disarms_and_clears_the_status_bar | Step 7 | L2-S-arm | red | |
| Test: bus_connect_is_rejected_when_allow_act_is_false | Step 7 | L2-S-arm | red | |
| Test: operator_first_keystroke_clears_the_status_bar | Step 7 | L2-S-arm | red | |
| Test: grok_oss_bus_connect_requires_allow_act | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_connect_arms_and_records_client | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_disconnect_always_allowed | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_connect_without_client_flag_uses_GROK_BUS_CLIENT | Step 4 B1c | L2-S-sock | red | |
| Test: bus_act_from_other_client_is_refused_with_not_armed | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_connect_ambiguous_name_errors_and_arms_nothing | Step 4 B1c | L2-S-sock | red | Name matches more than one live session: `error: ambiguous`, no session armed. |
| Item 1: bus sessions reports id, binary_version, binary_built_at from the running binary | Step 4 B1c | L2-S-sock | | Recorded at process startup. Reuse pager-bin version stamp. No new files. |
| Item 2: connect and disconnect accept title or session id; exact id always wins; ambiguous title lists id, binary_version, binary_built_at per match | Step 4 B1c | L2-S-sock | | Arms nothing on ambiguous title. |
| Test: bus_sessions_reports_id_binary_version_and_built_at | Step 4 B1c | L2-S-sock | red | |
| Test: bus_sessions_reports_running_binary_not_installed_binary | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_connect_by_session_id_arms_that_session | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_connect_by_id_ignores_duplicate_titles | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_disconnect_by_session_id | Step 4 B1c | L2-S-sock | red | |
| Test: grok_oss_bus_connect_ambiguous_name_error_lists_binary_per_match | Step 4 B1c | L2-S-sock | red | |
| Operator addendum: B1c sessions binary fields and connect by id | Step 4 B1c, Step 9 | L2-S-sock, L2-S-docs | | Canonical contract is the B1c addendum items 1 through 6. No other stream. Merge order unchanged. |
| Docs: Connect an elephant default name, title-tie newest binary_built_at, still-tied asks operator, example TOON | Step 9, B1c item 4 | L2-S-docs | | Copy the B1c item 4 TOON sessions and connect <id> example. |
| E2e extension: two same-titled sessions, connect by id --client e2e, only that session shows bus: connected e2e | Step 9, B1c item 5 | L2-S-docs | red then impl | Same temp GROK_HOME. Same named acceptance test. |
| Test: bus_audit_log_records_connect_and_disconnect_with_client_and_time | Step 8 | L2-S-act | red | after B1c |
| Dropped: bus_act_after_preemption_is_refused_until_rearmed | Step 7 | | | Replaced by operator_first_keystroke_disarms_until_next_connect |
| Dropped: bus_act_without_arming_is_refused_with_not_armed | Step 7 | | | Renamed to bus_act_without_connect_is_refused_with_not_armed |
| Test: bus_audit_log_records_type_key_touch_scroll_with_client_and_origin | Step 8 | L2-S-act | red | |
| Test: bus_so_peercred_rejects_other_uid | Step 4 | | | **Dropped as duplicate** of `session_bus_so_peercred_rejects_other_uid`. One contract. |
| Test: session_bus_so_peercred_rejects_other_uid | Step 4 | L2-S-sock | red | Kept. |
| Test: session_bus_socket_mode_is_0600_and_directory_is_0700 | Step 4 | L2-S-sock | red | |
| Test: session_bus_world_readable_runtime_dir_is_refused | Step 4 | L2-S-sock | red | Named. Was a prose bullet. |
| Test: session_bus_symlinked_socket_path_is_refused | Step 4 | L2-S-sock | red | Named. Was a prose bullet. |
| Test: live socket not unlinked | Step 4 | L2-S-sock | red | |
| Acceptance e2e named test | Step 9 | L2-S-docs | red then impl | `bus_e2e_second_process_connects_by_title_looks_types_scrolls_expects_and_operator_key_disarms` |
| Docs: TOON command reference new user-guide file | Step 9 | L2-S-docs | | |
| Docs: registered_features_are_documented.rs | Step 9 | L2-S-docs | | Live pin is `registered_features_have_pin_rows` in config_docs. Docs L3 enrolls there. |
| Docs: fix 17-sessions.md eyes section | Step 6 E then 9 | pager, docs | | Serial on that file |
| D1 | Read this first | L2-S-arm, sock CLI | | **Settled.** Connecting is the arm. --client NAME, fallback GROK_BUS_CLIENT. No `/bus arm` or `/bus off`. |
| D2 | Read this first | sock, pager, act | | **Settled.** connect is act-gated. disconnect always allowed. resolve stays read. |
| D3 | Read this first | L2-S-arm | | **Settled.** First operator keystroke disarms until the next connect. |
| D4 | Read this first | L2-S-act B6 | | **Settled.** An elephant may answer permission prompts. Plan-panel Approve never on the bus. |
| D5 | Read this first | sock, resolve | | **Settled.** Stateless. GROK_BUS_SESSION plus name or id each call. No lease file. |
| D6 | Read this first | L2-S-trace | L3-S-spec-deltas | **Settled.** Contradiction report only. This repo does not edit specs. |
| D7 | Read this first | pager look | | **Settled.** Keep spec default. Mark withheld rows. |
| D8 | Read this first, Step 10 | L2-K | L3-K2 | **Not an operator decision.** L2-K settles from K0. Default 20% of the window. Never loosen a threshold. |
| D9 | Read this first, Step 10 | L2-K | L3-K2 | **Not an operator decision.** L2-K settles from K0. Default off. Never loosen a threshold. |
| D10 | Read this first, Step 10 | L2-K | L3-K2 | **Not an operator decision.** L2-K settles from K0. Default off. Never loosen a threshold. |
| K: Hunter's report, tests do not reproduce | Context, Step 3 | L2-K | L3-K0 | |
| K: C already in HEAD | Context | | | **Already landed. Do not redo C.** |
| K verified: fixture 16K start, fake compact | Context, Step 10 | L2-K | L3-K1 | |
| K verified: real floors 61,427-126,210, last 62,587 | Step 10 | L2-K | L3-K0 then K1 | |
| K verified: 95% vs 98% trigger | Step 10 | L2-K | L3-K1 | |
| K verified: fixture elides reasoning, product does not | Step 10 | L2-K | L3-K1 | `plan_mode_fixture_uses_the_production_prune_path_not_the_test_only_reasoning_elide` |
| K verified: no cooldown, savings flag unread | Step 10 | L2-K | L3-K2 | |
| K verified: hard-overflow paths stay | Step 10 | L2-K | L3-K1, K2 | |
| K verified: C6 lock tests 88,538 / 85% / 256000 | Step 10 | L2-K | keep green | |
| K verified: prune only tool results, keep 3, latest plan.md | Context | L2-K | read prune.rs | Do not rewrite |
| K verified: post-compact assemble + plan-mode reminder reinjection | D10, K0 | L2-K | L3-K0 | |
| K logs: no loop on installed build | Context | L2-K | L3-K0 | |
| K logs: manual /compact 213,953 to 62,587 | Step 10 fixture start | L2-K | L3-K0 | |
| K logs: 01a1c269 17 times, 7-14 min gaps | Step 10 | L2-K | L3-K0 | |
| K logs: 01a10146 Dec 1 3-6 min gaps, 200-264 KB tool results | Step 10 | L2-K | L3-K1 spikes | |
| K arithmetic: 37K to 98% trigger; floor 126K; keep-3 spikes | Step 10 | L2-K | K0, K1 | |
| K Inferred: why it repeats has not been reproduced | Step 3 | L2-K | L3-K0 | Confirm or report cannot |
| K0 report path l3-k0-compaction-trace.md | Step 3 | L2-K | L3-K0 | |
| K1 new file next to existing acceptance | Step 10 | L2-K | L3-K1 | |
| K1 (a) start 213,953 and 240,000 | Step 10 | L2-K | L3-K1 | |
| K1 (b) production prune, keep Reasoning growth | Step 10 | L2-K | L3-K1 | |
| K1 (c) floors 62.6K, 88.5K, 109.7K, 126.2K | Step 10 | L2-K | L3-K1 | From K0 |
| K1 (d) triggers 95% and 98% | Step 10 | L2-K | L3-K1 | |
| K1 (e) newest-tool-result spikes 60K tokens | Step 10 | L2-K | L3-K1 | |
| Test: plan_mode_start_over_200k_compacts_at_most_once_per_eight_revise_cycles | Step 10 | L2-K | L3-K1 | |
| Test: plan_mode_start_over_200k_post_compact_occupancy_is_at_least_25_percent_of_window_below_trigger | Step 10 | L2-K | L3-K1 | |
| Test: plan_mode_fixture_uses_the_production_prune_path_not_the_test_only_reasoning_elide | Step 10 | L2-K | L3-K1 | |
| Test: auto_compact_does_not_refire_until_tokens_regrow_after_saved_too_little | Step 10 | L2-K | L3-K1 | |
| Test: auto_compact_hard_overflow_still_fires_inside_the_regrowth_gap | Step 10 | L2-K | L3-K1 | |
| Keep 3-hour test green | Step 10 | L2-K | reviewer | |
| Keep C4 banner tests green | Step 10 | L2-K | reviewer | |
| Do not loosen any threshold | Agent notes TDD, Step 10 | L2-K | reviewer | |
| If K1 cannot be red on HEAD, report instead of weakening | Step 10 | L2-K | L3-K1 | Red means `test-remote` quoted a fail. Green on HEAD means report to L1, no K2. |
| K2 default: regrowth hysteresis, consume saved_too_little, overflow ungated, manual/rewind/model-switch clear gap, one notice | Approach, Step 10 | L2-K | L3-K2 | compaction.rs:2662-2713 |
| Runner: one L2 after both streams land | Step 11 | L2-runner | | |
| Runner: Hunter reads each L2 report in ~/.agents/reports/ | Agent notes | L1 | | |
| Operator instruction: split S into independent L2s (socket, pager adapter, resolve, preemption/arming, TOON+e2e) | Launch groups, Approach | those L2s | | Brief's single L2-S serial chain is replaced by this split. B2/B4/B5 stay on L2-S-sock. B3/B6 on L2-S-act. B4/B5 are group 3b, parallel with 3a. |
| Operator instruction: tracer, red-test writer, implementer, independent reviewer per L2 | Agent notes, each step | | named L3s | |
| Operator instruction: dependency graph, disjoint files, merge order | Approach | | | |
| Operator instruction: traces first, gate code on reports | Launch groups | | | |
| Operator instruction: TDD four beats, including reviewer checks no loosened assert | Agent notes | | reviewer L3s | Reviewer quotes both `test-remote` runs. |
| Operator instruction: D1-D10 as questions with recommendation, do not settle | Read this first | | | **Superseded 2026-12-10.** Operator answered D1-D7. D8-D10 are L2-K from K0. |
| Operator Revise: real red/green via `just test-remote` with filter, L1 grant, one at a time | Agent notes TDD, Verification, Step 4, Step 10 | L1 grants | red-test L3, then implementer, then reviewer | `justfile:763`. Does not replace the runner's `check-remote`. |
| Operator Revise: B4 and B5 unblocked from pager/S5; groups 3a and 3b | Launch groups, Approach graph | L2-S-act, L2-S-sock | | Shared `methods.rs`: B1c first if connect is a socket method, then B4, then B3. |
| Operator Revise: name unnamed Step 4 tests; drop duplicate peercred name | Step 4 | L2-S-sock | red | `session_bus_world_readable_runtime_dir_is_refused`, `session_bus_symlinked_socket_path_is_refused`. Dropped `bus_so_peercred_rejects_other_uid`. |
| Operator Revise: D1-D10 settled; drop D-answer gates | Read this first, Launch groups | | | Product writers wait on traces only. |
| Operator Revise: connecting is the arm; no `/bus arm` or `/bus off` | Read this first D1, Step 7 | L2-S-arm, L2-S-sock | red | Sock wires connect/disconnect CLI after arm report. |
| Operator Revise: operator residual, never edit `~/.grok/config.toml` | Operator residual, Step 11 | L2-runner, L2-S-docs | | Runner report ends with exact `[bus]` lines. |
| Operator residual | Operator residual, Step 11 | L2-runner, L2-S-docs | | Never edit ~/.grok/config.toml. Runner report ends with exact [bus] lines. |
| Operator Revise: B1c connect/disconnect CLI after arm, before B4 | Launch groups 3b, Step 4 | L2-S-sock | red, impl, review | bus_cmd.rs |
| Operator Revise: --client NAME / GROK_BUS_CLIENT; mismatch is not_armed | Read this first D1 | L2-S-sock, L2-S-arm | | 0015 has no CLI client flag |
| Operator Revise: status-bar tests and extract ownership | Steps 6-7 | L2-S-pager extract, L2-S-arm | | Render file named by S0 |
| Operator Revise: e2e temp GROK_HOME, --client e2e, status bar | Step 9 | L2-S-docs | | Never ~/.grok/config.toml |
| Operator Revise: TOON doc section order connect, disconnect, rest, errors, elephant | Step 9 | L2-S-docs | | |
| Operator Revise: Connect an elephant content and example TOON replies | Step 9, Operator residual | L2-S-docs | | Grok Bot writes /connect-session from that section. |
| Operator Revise: grok_oss_bus_connect_ambiguous_name_errors_and_arms_nothing | Step 4 B1c | L2-S-sock | red | error: ambiguous, arms nothing. |
| Operator Revise: drop duplicate B1c one-line test list | Step 4 | L2-S-sock | | Keep the bulleted list. |
| Operator Revise: merge order, S5 may touch app_view.rs, L2-S-arm never does | Approach merge order | L2-S-pager extract, L2-S-arm | | |
| Operator Revise: D4 wording, Plan-panel Approve never on the bus | Read this first D4 | L2-S-act B6 | | |
| Operator instruction: Plan Approve stays Operator | present | L1 | | |
| Parallel streams S and K | Launch groups | L2-S-*, L2-K | | |
| W-1 / F / C / R product | Context | | | **Already landed.** Mapped so they are not forgotten. Not re-opened. |

### Critical Files for Implementation
- `crates/codegen/xai-grok-shell/src/session_bus/` (new): socket, peer cred, lock, TOON frames, methods
- `crates/codegen/xai-grok-shell/src/session_bus/resolve.rs` (new): title and id matchers
- `crates/codegen/xai-grok-pager/src/app/bus_cmd.rs` (new): `grok-oss bus` client
- `crates/codegen/xai-grok-pager/src/app/bus_adapter.rs` (new): AppView adapter
- `crates/codegen/xai-grok-pager/src/app/bus_origin.rs` (new): bus-origin tag
- `crates/codegen/xai-grok-pager/src/app/bus_arm.rs` (new): arming and preemption
- `crates/codegen/xai-grok-pager/src/app/eyes/live_leader.rs`: drop live.json fallback
- `crates/codegen/xai-grok-pager/src/views/plan_approval_view.rs`: S0 trace, then S5 real CTAs
- `crates/codegen/xai-chat-state/src/actor/compaction.rs`: K2 hysteresis
- new test file next to `plan_mode_revise_loop_acceptance.rs`: K1 200K+ fixture
- new user-guide TOON reference next to `17-sessions.md`
- `~/Projects/surmount/specs/0015_Session_Bus.md`: read only
