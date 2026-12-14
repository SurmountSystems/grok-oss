# Session Bus TOON command reference

An outside process runs `grok-oss bus <method>` on the same machine as a live Grok OSS TUI, one process per call, and reads TOON `v: 1` on stdout. Connect arms that session for that client. There is no operator-typed `/bus arm` or `/bus off`. Arm state lives in that live session, not in a client lease file. Every call names the session or reads `GROK_BUS_SESSION`. Act verbs also send the client (`--client` or `GROK_BUS_CLIENT`). An act whose client does not match the connected client fails with `not_armed`.

Frames on the socket are a 4-byte big-endian length plus TOON `v: 1`. L2 and L3 sessions have no socket. The bus does not use `leader.sock`. `grok-oss eyes` keeps the same verbs; when a bus session socket exists, eyes is a client of the bus.

---

## Connect

`grok-oss bus connect NAME --client NAME` resolves a live L1 session title or a session id and arms that one session for that client. Connecting is act-gated: it needs `[bus] allow_act = true`. An exact id match always wins and is never ambiguous. `--client` falls back to `GROK_BUS_CLIENT` when the flag is omitted. The TUI status bar shows a compact agent-magenta modem-light chip `◉ <client>` while it is armed. Bus activity pulses that chip for about 500 ms between `◉` and `◎`, then it settles to filled `◉ <client>`. A title that matches more than one live session errors, arms nothing, and lists each match's `id`, `binary_version`, and `binary_built_at`.

```bash
grok-oss bus connect NAME --client NAME
grok-oss bus connect 01JFNEWSESSION00000000000000 --client elephant
```

Example TOON reply after a successful connect by id:

```
v: 1
ok: connect
id: 01JFNEWSESSION00000000000000
act_armed: true
connected_client: elephant
```

There is no `/bus arm`. The elephant runs connect only when the operator tells it to. See [Connect an elephant.](#connect-an-elephant).

---

## Disconnect

`grok-oss bus disconnect NAME` disarms by session title or by session id. Disconnect is always allowed. An exact id match always wins. The status bar chip clears. After disconnect, acts fail with `not_armed` until the next connect.

```bash
grok-oss bus disconnect NAME
grok-oss bus disconnect 01JFNEWSESSION00000000000000
```

Example TOON reply:

```
v: 1
ok: disconnect
id: 01JFNEWSESSION00000000000000
act_armed: false
```

---

## Rest of verbs

Every verb takes the session as a name or id, or reads `GROK_BUS_SESSION`. Replies are TOON `v: 1`. Errors are TOON `error: <code>` plus a nonzero exit. The rest verbs include `look`, `sessions`, `connect`, `disconnect`, `type`, `key`, `touch`, `scroll`, `expect`, `wait`, and `plan`.

### Read

| Verb | Command | Notes |
|------|---------|-------|
| `sessions` | `grok-oss bus sessions` | Lists live L1s. Fields include `id`, `title`, `act_armed`, `binary_version` (crate version plus git short hash, recorded at process startup), and `binary_built_at` (RFC 3339, recorded at startup). Those two binary fields describe the binary that session is running, not a newer install. |
| `resolve` | `grok-oss bus resolve NAME` | Returns one live session id. Does not arm. Case-insensitive: exact title, then unique title prefix or substring, then session-id prefix. Several matches is an error that lists them. |
| `look` | `grok-oss bus look [SESSION] [--depth N]` | Last three allowed transcript lines, goal, plan, pending approval, and look `state` (`idle`, `thinking`, `tool_running`, `plan_ready`, or `children_running`). Isolated Preview or plan approval parked is `plan_ready`. A tool in flight is `tool_running`. A running turn with no tool is `thinking`. Nested L2 or L3 model work, or a still-running background shell command, is `children_running`. That token is valid even without --depth. Otherwise `idle`. `--depth` defaults to 0. Default look (no --depth / depth 0) omits both tables: it does not print a descendants table and does not print a background command table. `--depth 1` is L2 rows plus running background shell commands for the L1 and those L2s. `--depth 2` is L2 and L3 rows plus running background shell commands for the L1 and those descendants. Elapsed is whole seconds. Output class stays denied by default; withheld rows are marked `<withheld:CLASS>`. |
| `expect` | `grok-oss bus expect SESSION TEXT...` | Fail unless the latest look contains every string. |
| `score` | `grok-oss bus score SESSION` | Judge the latest look and change nothing. |
| `subagents` | `grok-oss bus subagents SESSION` | Nested L2 and L3 roster for that L1. Prints `n` equal to the descendant row count, then both tables (`descendants` then `bg_commands`), then `note: nested L2 and L3 agents have no socket of their own`. |
| `transcript` | `grok-oss bus transcript SESSION --since TURN_ID` | Deltas after that turn id, not the full session text. |
| `owns` | `grok-oss bus owns SESSION PATH` | The layer that holds the write set for that path. |
| `subscribe` | `grok-oss bus subscribe SESSION [--client NAME]` | Attach to the session event ring (1024 events). `--client` falls back to `GROK_BUS_CLIENT`. |
| `events_since` | `grok-oss bus events_since SESSION SEQ` | Events after that sequence number. A missing seq emits `gap`. |
| `wait` | `grok-oss bus wait SESSION [--state STATE] [--timeout SECONDS]` | Block until the next matching event, or until look `state` matches `--state`. Client-side wait is `bus_wait`. Not a TUI socket method. `--state` is the same look-state wait as MCP `bus_wait`. `--timeout` is seconds. Default wait timeout stays 60 seconds. |
| `plan` | `grok-oss bus plan SESSION` | Print TOON ok, the plan file path, a blank line, then the raw markdown with real newlines. Reads existing `plan.md` if that file exists in the session directory, else the newest `plan-<ULID>.md` (26 Crockford ULID) by ULID string (time order). Do not mint. Empty body is allowed if no plan file exists. |

Example `look` TOON reply (default look, no `--depth` / depth 0). This reply does not print a descendants table and does not print a background command table:

```
v: 1
ok: look
n: 1
goal: land the TOON command reference
plan: write 28-session-bus.md then enroll USER_GUIDE
pending_approval:
state: idle
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
```

`grok-oss bus look --depth N` adds descendant rows and background command rows. `--depth` is a `u32` flag, default 0. CLI look with no `--depth` (depth 0) omits both tables.

`--depth 1` is L2 rows plus running background shell commands for the L1 and those L2s. `--depth 2` is L2 and L3 rows plus running background shell commands for the L1 and those descendants.

Look `state` tokens are `idle`, `thinking`, `tool_running`, `plan_ready`, and `children_running`. `children_running` is valid even without --depth. A second process that trusts `grok-oss bus look` `state: idle` must not treat an L1 as idle while a nested agent is still making model calls or a background shell command is still running. `children_running` is the token for that.

CLI `--depth 1` / `--depth 2` and `bus subagents` print these TOON tables. The elapsed column is whole seconds:

```
descendants[<n>]{id,layer,parent,state,tool,elapsed}:
  <id>,L2,<parent>,tool_running,<tool>,570
  <id>,L3,<parent>,thinking,<tool>,12
bg_commands[<n>]{owner,command,elapsed}:
  <owner>,<command>,570
```

Example `look` with `--depth 1` while nested work is running:

```text
grok-oss bus look SESSION --depth 1
v: 1
ok: look
n: 1
goal: land the TOON command reference
plan: write 28-session-bus.md then enroll USER_GUIDE
pending_approval:
state: children_running
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
descendants[1]{id,layer,parent,state,tool,elapsed}:
  01JFL20000000000000000000000,L2,01JFL10000000000000000000000,tool_running,bash,570
bg_commands[1]{owner,command,elapsed}:
  01JFL20000000000000000000000,just check-remote,570
```

Example `look` with `--depth 2` while nested L2 and L3 work is running:

```text
grok-oss bus look SESSION --depth 2
v: 1
ok: look
n: 1
goal: land the TOON command reference
plan: write 28-session-bus.md then enroll USER_GUIDE
pending_approval:
state: children_running
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
descendants[2]{id,layer,parent,state,tool,elapsed}:
  01JFL20000000000000000000000,L2,01JFL10000000000000000000000,tool_running,bash,570
  01JFL30000000000000000000000,L3,01JFL20000000000000000000000,thinking,,12
bg_commands[1]{owner,command,elapsed}:
  01JFL20000000000000000000000,just check-remote,570
```

`bus subagents` prints `n` equal to the descendant row count, then both tables, then `note: nested L2 and L3 agents have no socket of their own`.

`grok-oss bus wait --state` / `--timeout` wait for a look state or the next matching event. Default wait timeout stays 60 seconds.

```text
grok-oss bus wait SESSION --state idle --timeout 60
```

`grok-oss bus plan` reads existing `plan.md` if that file exists in the session directory, else the newest `plan-<ULID>.md` (26 Crockford ULID) by ULID string (time order). Do not mint. Empty body is allowed if no plan file exists.

MCP look depth is an optional JSON number, default 0. Depth 0 omits both tables. Depth 1 / 2 include the same descendant and background command objects the CLI prints. MCP subagents returns an array of objects with `id`, `layer`, `parent`, `state`, `tool`, `elapsed`, plus `bg_commands` as an array of objects with `owner`, `command`, `elapsed`. MCP wait (`bus_wait`) takes an optional string `state` and uses the same look-state wait as the CLI. Existing tools only: look, subagents, wait/`bus_wait`, plan, and `mcp-serve bus`. No new MCP tool names.

### Act

Act verbs need a connected session (`allow_act`, then `bus connect`). They send `--client` or `GROK_BUS_CLIENT`. Attribution in the TUI is `[bus: <client>]`. Origin id is bound to 1. `interject` and `queue` may address an L1 or a watched L2, never an L3.

| Verb | Command | Notes |
|------|---------|-------|
| `type` | `grok-oss bus type SESSION TEXT... --client NAME` | Insert text into the composer. Does not press Enter unless `--submit`. `--stdin` reads the typed text from stdin. |
| `key` | `grok-oss bus key SESSION KEY --client NAME` | Send one named key. Enter submits. Tab moves focus. Escape goes back. |
| `touch` | `grok-oss bus touch SESSION LABEL --client NAME` | Activate a visible control. Plan labels are `revise`, `comment`, and `exit`. `approve` needs `[bus] allow_plan_approve = true`. |
| `scroll` | `grok-oss bus scroll SESSION N --client NAME` | Move the plan body or the transcript by a signed line count. |
| `interject` | `grok-oss bus interject SESSION TEXT --client NAME` | Inject a follow-up into a live L1 or a watched L2. |
| `queue` | `grok-oss bus queue SESSION TEXT --client NAME` | Queue a prompt on that session. |

### Permission prompts

| Verb | Command | Notes |
|------|---------|-------|
| `approve` | `grok-oss bus approve SESSION --client NAME` | Answer a tool-permission prompt on a connected session. Needs `[bus] allow_approve` as well as the act gate. |
| `deny` | `grok-oss bus deny SESSION --client NAME` | Same gates as `approve`. |

Plan-panel Approve needs `[bus] allow_plan_approve = true`. Then `grok-oss bus touch SESSION approve --client NAME` clicks Approve, including Isolated Preview after `/view-plan` of a parked plan.md. Default is false, so `touch approve` is rejected. The Operator can still click Approve in the plan panel.

`grok-oss bus` also has `resolve`, `subagents`, `transcript --since`, `owns`, `score`, `subscribe`, `events-since` (also `events_since`), `approve`, and `deny`. Connect arms that session for that client. Plan-panel Approve needs `[bus] allow_plan_approve = true`; otherwise `touch approve` is rejected. Tool-permission `approve` and `deny` go over the live socket. `grok-oss mcp-serve bus` is stdio JSON-RPC only.

Exact session id always wins. Two same-titled sessions use compile-time `binary_built_at` for the title tie. Ambiguous names print TOON `v: 1` / `error: ambiguous` and list both ids. `allow_act = false` prints `v: 1` / `error: act_disabled` on stdout and exits nonzero. TOON errors do not duplicate `bus: ...` on stderr.

```text
grok-oss bus resolve SESSION
v: 1
ok: resolve
id: sess-1
```

```text
grok-oss bus look SESSION
v: 1
ok: look
n: 1
goal: ...
plan: ...
pending_approval: ...
state: idle
turns[1]{id,summary}:
  turn-1,summary
```

```text
grok-oss bus disconnect SESSION --client e2e
v: 1
ok: disconnect
id: sess-1
act_armed: false
```

```text
grok-oss bus subagents SESSION
v: 1
ok: subagents
n: 2
descendants[2]{id,layer,parent,state,tool,elapsed}:
  01JFL20000000000000000000000,L2,01JFL10000000000000000000000,tool_running,bash,570
  01JFL30000000000000000000000,L3,01JFL20000000000000000000000,thinking,,12
bg_commands[1]{owner,command,elapsed}:
  01JFL20000000000000000000000,just check-remote,570
note: nested L2 and L3 agents have no socket of their own
```

```text
grok-oss bus transcript SESSION --since TURN
v: 1
ok: transcript
n: 0
turns[0]{id,text}:
```

```text
grok-oss bus owns SESSION PATH
v: 1
ok: owns
path: crates/foo.rs
layer: L1
write_set: crates/foo.rs
```

```text
grok-oss bus score SESSION
v: 1
ok: score
score: 0
```

```text
grok-oss bus subscribe SESSION --max-tokens-per-min 60
v: 1
ok: subscribe
seq: 0
```

```text
grok-oss bus events-since SESSION 0
v: 1
ok: events_since
seq: 0
n: 0
events[0]{seq,type}:
```

```text
grok-oss bus approve SESSION --client e2e
v: 1
ok: approve
```

```text
grok-oss mcp-serve bus
# stdio JSON-RPC over stdin and stdout
```

MCP look, MCP subagents, and MCP wait (`bus_wait`) are fields on those existing tools, not new MCP tool names. MCP look `depth` is an optional JSON number (default 0). MCP look depth 0 omits both tables. MCP subagents objects are an array of objects with `id`, `layer`, `parent`, `state`, `tool`, `elapsed`, plus `bg_commands` as an array of objects with `owner`, `command`, `elapsed`. Elapsed is whole seconds. MCP wait `state` is an optional string on existing `tool_bus_wait` and uses the same look-state wait as the CLI.

---

## Errors

Every error is TOON `error: <code>` plus a nonzero exit.

```
v: 1
error: not_found
```

| Code | Meaning |
|------|---------|
| `not_found` | No live L1 matched the name or id. |
| `ambiguous` | Several live sessions matched a title. Nothing is armed. The reply lists each match's `id`, `binary_version`, and `binary_built_at`. An exact id is never this code. |
| `act_disabled` | `[bus] allow_act` is false. Connect and other act verbs are refused. |
| `not_armed` | The session is not connected, or the act's client does not match the connected client. This plan does not add a `not_connected` code. |
| `preempted` | One Operator key leaves the `◉ <client>` chip. Pressing the same key twice within 2 seconds takes control back, clears the status bar, and disarms the session. Keys from bus `type` / `key` / `scroll` / `touch` do not count. Acts then fail with `preempted` until the next `bus connect`. No auto re-arm. |
| `readonly` | The session is read-only for this client. Act tier is refused. `look` still works. |
| `peer_rejected` | Peer credentials on the session socket did not match this user. |
| `bad_frame` | The socket frame was not TOON `v: 1`, was malformed, or exceeded 64 KiB. |
| `withheld` | A field is denied by the output-class default. The row is marked `<withheld:CLASS>` rather than leaked. |

---

## Connect an elephant.

The operator adds these `[bus]` lines to `~/.grok/config.toml` themselves. Never edit `~/.grok/config.toml` from this tree or from a nested agent.

```toml
[bus]
allow_act = true
allow_approve = true
allow_plan_approve = true
```

Example TOON reply when those flags are still false:

```
v: 1
error: act_disabled
```

The elephant lists live L1s with `bus sessions`. Example TOON reply when one session is live:

```
v: 1
sessions[1]{id,title,act_armed}:
  01JFONLYSESSION00000000000000,Operator session,false
```

With no name given, the elephant uses its own name (bot "Grok OSS" connects to session "Grok OSS"). On a title tie it picks the newest `binary_built_at` and connects by `id`. If still tied it asks the operator.

Example TOON `sessions` reply with two same-titled entries. The elephant chooses the second row because `binary_built_at` is newer:

```
v: 1
sessions[2]{id,title,act_armed,binary_version,binary_built_at}:
  01JFOLDSESSION00000000000000,Grok OSS,false,1.0.44-c37ac0b8,2026-12-09T12:00:00Z
  01JFNEWSESSION00000000000000,Grok OSS,false,1.0.45-5e2ca35c,2026-12-10T18:00:00Z
```

Matching `connect <id>` reply:

```
v: 1
id: 01JFNEWSESSION00000000000000
act_armed: true
connected_client: elephant
```

The elephant then runs `bus connect NAME --client NAME`. `--client` falls back to `GROK_BUS_CLIENT`.

The TUI status bar shows a compact agent-magenta modem-light chip `◉ <client>` while that session is armed. Bus reads and acts pulse the chip for about 500 ms between `◉` and `◎`, then it settles to filled `◉ <client>`.

Pressing the same key twice within 2 seconds takes control back, clears the status bar, and acts then fail with `preempted` until the next connect. No auto re-arm. No immediate re-attach.

The elephant runs `bus disconnect NAME` to disarm without waiting for the operator to press the same key twice within 2 seconds.

Grok Bot writes `/connect-session` from this section. The elephant runs connect only when the operator tells it to, via that skill. This tree does not write that skill.
