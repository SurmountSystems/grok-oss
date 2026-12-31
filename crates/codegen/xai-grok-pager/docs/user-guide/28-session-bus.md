# Session Bus TOON command reference

SuperGrok is a paid product. Never call SuperGrok free. grok-oss limits output is a client printout, not xAI billing truth. Speaker labels are Operator and Agent. Nested agents are L1, L2, and L3.

An outside process runs `grok-oss bus <method>` on the same machine as a live Grok OSS TUI, one process per call, and reads TOON `v: 1` on stdout by default (`--format toon`). `--format json` prints one JSON object with the same fields and rows. `--verbosity` is `quiet`, `normal` (default), or `full`. Connect arms that session for that client. There is no operator-typed `/bus arm` or `/bus off`. Arm state lives in that live session, not in a client lease file. Every call names the session or reads `GROK_BUS_SESSION`. Act verbs also send the client (`--client` or `GROK_BUS_CLIENT`). An act whose client does not match the connected client fails with `not_armed`.

Frames on the socket are a 4-byte big-endian length plus TOON `v: 1`. L2 and L3 sessions have no socket. The bus does not use `leader.sock`. `grok-oss eyes` keeps the same verbs; when a bus session socket exists, eyes is a client of the bus. `grok-oss bus screen` and `grok-oss eyes screen` do not need `[bus] allow_act`. Look stays semantic. A closed stdout on `grok-oss bus` is a clean exit 0 with nothing on stderr.

---

## Connect

`grok-oss bus connect NAME` connects a live L1 session title or a session id. `--client` is optional. When it is omitted, identity is `$GROK_HOME/bus_client.json` (client id plus display name), then `GROK_BUS_CLIENT`. A non-empty `--client` is both the id and the display name. Connecting is act-gated: it needs `[bus] allow_act = true`. An exact id match always wins and is never ambiguous. Connect takes `--format` and `--verbosity` like every other bus command. It does not take `--depth`. The TUI status indicator shows `◉ <display name>` while the session is connected. A rename in the identity file, or a bus frame `client_label`, updates that status indicator live. Auth stays on the client id. Bus activity pulses the status indicator for about 500 ms between `◉` and `◎`, then it settles to filled `◉ <display name>`. A title that matches more than one live session errors, connects nothing, and lists each match's `id`, `binary_version`, and `binary_built_at`.

```bash
grok-oss bus connect NAME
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

`grok-oss bus disconnect NAME` disarms by session title or by session id. Disconnect is always allowed. An exact id match always wins. Disconnect takes `--format` and `--verbosity` like every other bus command. It does not take `--depth`. The status bar chip clears. After disconnect, acts fail with `not_armed` until the next connect.

In the live TUI, `/disconnect` does the same for this session. Ctrl+Shift+B takeback also disarms, but acts then fail with `preempted` until the next connect. `/disconnect` and `grok-oss bus disconnect` leave acts `not_armed`, not `preempted`.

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

Every verb takes the session as a name or id, or reads `GROK_BUS_SESSION`. Replies are TOON `v: 1` by default (`--format toon`). Errors are TOON `error: <code>` plus a nonzero exit. `--format json` prints one JSON object with the same fields and rows as TOON, including errors with the same error code. The rest verbs include `look`, `screen`, `sessions`, `connect`, `disconnect`, `type`, `key`, `touch`, `scroll`, `expect`, `wait`, `plan`, `limits`, `cancel`, `quit`, `queue-list`, `queue-cancel`, `queue-edit`, `queue-send-now`, `queue-move`, `queue-clear`, `pause`, `soft-stop`, `controls`, and `press`. When the live TUI AppView is bound, `queue-list`, `controls`, and `press` call the live F1 helpers. `limits` stays a snapshot read and does not need AppView. `cancel` needs `[bus] allow_act` (`--child` optional). `transcript --child` reads a nested agent. This page does not claim those named tests green.

### Output options

Every `grok-oss bus` command takes `--format toon|json` (default `toon`) and `--verbosity quiet|normal|full` (default `normal`). `look` and `subagents` also take `--depth`. Every other bus command takes format and verbosity only. Look default is 0. Subagents default is 2. 0 omits nested tables, 1 is L2, 2 or more is L2 and L3. Quiet look still respects `--depth` for which descendant ids appear. Depth 0 omits descendant ids.

JSON is one object with the same fields and rows as TOON. Errors are valid JSON with the same error code. Example JSON error: `{"v":1,"error":"unknown_turn"}`.

Quiet is a projection of what normal prints:

- `sessions`: `id`
- `look`: `state`, turn ids, descendant ids with `layer` and `state` (depth still applies)
- `screen`: `width` and `height`
- `subagents`: `id`, `layer`, `state`
- `transcript`: turn ids
- `plan`: plan path only
- `wait`: `ok` or `error` only
- `owns`: `layer` and `write_set`
- `resolve`: the resolved session id
- `subscribe`: `seq`
- `events_since`: `seq` and the event seq numbers
- `type`, `key`, `touch`, `interject`, `queue`, `connect`, `disconnect`, `scroll`, `approve`, `deny`: `ok` or `error` only
- `quit`: `ok` or `error` only
- `cancel`, `queue-cancel`, `queue-edit`, `queue-send-now`, `queue-move`, `queue-clear`, `pause`, `soft-stop`, `press`: `ok` or `error` only
- `limits`: `mode` and `printout_not_billing_truth`
- `queue-list`: queue ids
- `controls`: control ids
- `score` and `expect`: the verdict only

Normal is exactly today's fields and layout.

Full look and transcript print full-length turn text with newlines kept, `started_at` when present, and every field that exists including look `todos` and `dirty_files`. Full `resolve`, `subscribe`, `owns`, `wait`, and `events_since` print exactly what normal prints, with no extra fields.

Each registered command names `--format` and `--verbosity` on one line. `look` and `subagents` also name `--depth` on that line. Every other bus command takes format and verbosity only.

| Command | `--format` | `--verbosity` | `--depth` |
|---------|------------|---------------|-----------|
| `connect` | `--format` | `--verbosity` | format and verbosity only |
| `disconnect` | `--format` | `--verbosity` | format and verbosity only |
| `sessions` | `--format` | `--verbosity` | format and verbosity only |
| `resolve` | `--format` | `--verbosity` | format and verbosity only |
| `look` | `--format` | `--verbosity` | `--depth` (default 0) |
| `screen` | `--format` | `--verbosity` | format and verbosity only |
| `expect` | `--format` | `--verbosity` | format and verbosity only |
| `score` | `--format` | `--verbosity` | format and verbosity only |
| `subagents` | `--format` | `--verbosity` | `--depth` (default 2) |
| `transcript` | `--format` | `--verbosity` | format and verbosity only |
| `owns` | `--format` | `--verbosity` | format and verbosity only |
| `subscribe` | `--format` | `--verbosity` | format and verbosity only |
| `events_since` | `--format` | `--verbosity` | format and verbosity only |
| `bus_wait` | `--format` | `--verbosity` | format and verbosity only |
| `type` | `--format` | `--verbosity` | format and verbosity only |
| `key` | `--format` | `--verbosity` | format and verbosity only |
| `touch` | `--format` | `--verbosity` | format and verbosity only |
| `scroll` | `--format` | `--verbosity` | format and verbosity only |
| `interject` | `--format` | `--verbosity` | format and verbosity only |
| `queue` | `--format` | `--verbosity` | format and verbosity only |
| `wait` | `--format` | `--verbosity` | format and verbosity only |
| `plan` | `--format` | `--verbosity` | format and verbosity only |
| `approve` | `--format` | `--verbosity` | format and verbosity only |
| `deny` | `--format` | `--verbosity` | format and verbosity only |
| `limits` | `--format` | `--verbosity` | format and verbosity only |
| `cancel` | `--format` | `--verbosity` | format and verbosity only |
| `quit` | `--format` | `--verbosity` | format and verbosity only |
| `queue-list` | `--format` | `--verbosity` | format and verbosity only |
| `queue-cancel` | `--format` | `--verbosity` | format and verbosity only |
| `queue-edit` | `--format` | `--verbosity` | format and verbosity only |
| `queue-send-now` | `--format` | `--verbosity` | format and verbosity only |
| `queue-move` | `--format` | `--verbosity` | format and verbosity only |
| `queue-clear` | `--format` | `--verbosity` | format and verbosity only |
| `pause` | `--format` | `--verbosity` | format and verbosity only |
| `soft-stop` | `--format` | `--verbosity` | format and verbosity only |
| `controls` | `--format` | `--verbosity` | format and verbosity only |
| `press` | `--format` | `--verbosity` | format and verbosity only |

### Read

| Verb | Command | Notes |
|------|---------|-------|
| `sessions` | `grok-oss bus sessions` | Lists live L1s. Fields include `id`, `title`, `act_armed`, `binary_version` (crate version plus git short hash, recorded at process startup), and `binary_built_at` (RFC 3339, recorded at startup). Those two binary fields describe the binary that session is running, not a newer install. |
| `resolve` | `grok-oss bus resolve NAME` | Returns one live session id. Does not arm. Case-insensitive: exact title, then unique title prefix or substring, then session-id prefix. Several matches is an error that lists them. |
| `look` | `grok-oss bus look [SESSION] [--format toon|json] [--verbosity quiet|normal|full] [--depth N]` | Last three allowed transcript lines, goal, plan, pending approval, and look `state` (`idle`, `thinking`, `tool_running`, `plan_ready`, or `children_running`). Isolated Preview or plan approval parked is `plan_ready`. A tool in flight is `tool_running`. A running turn with no tool is `thinking`. Nested L2 or L3 model work, or a still-running background shell command, is `children_running`. That token is valid even without --depth. Otherwise `idle`. `--depth` defaults to 0. Default look (no --depth / depth 0) omits both tables: it does not print a descendants table and does not print a background command table. Quiet look still respects `--depth` for which descendant ids appear. Depth 0 omits descendant ids. `--depth 1` is L2 rows plus running background shell commands for the L1 and those L2s. `--depth 2` is L2 and L3 rows plus running background shell commands for the L1 and those descendants. Elapsed is whole seconds. Look also prints `pool_limits` from the shared snapshot (no network), L1 `state_secs`, L1 `secs_since_tool_call` (absent when the L1 never called a tool), `paused` (`true` or `false`), `soft_stop` (`off`, `on`, or `holding`), `queue_count`, and at most 10 queue rows. JSON look objects also carry descendant `state_secs`, descendant `secs_since_tool_call` (absent when that nested agent never called a tool), and descendant `last_line` (at most 120 characters). The TOON descendant table keys stay `{id,layer,parent,state,tool,elapsed}`. Look works while a plan is shown. It does not return `no_session` for that. Look turns no longer show `<system-reminder>` text. A prompt that is only reminders is not a turn. Mixed prompts keep the remaining operator text. `<withheld:CLASS>` stays. Output class stays denied by default; withheld rows are marked `<withheld:CLASS>`. Look stays semantic. |
| `screen` | `grok-oss bus screen SESSION [--format toon|json] [--verbosity quiet|normal|full] [--ansi] [--png PATH]` | Read-only cell grid of the last presented ratatui Buffer (Isolated Preview, overlays, dock, `[↗]`). `--ansi` is SGR. `--png PATH` must be absolute and outside the git working tree. Does not need `[bus] allow_act`. Look stays semantic. |
| `expect` | `grok-oss bus expect SESSION TEXT...` | Fail unless the latest look contains every string. |
| `score` | `grok-oss bus score SESSION` | Judge the latest look and change nothing. |
| `subagents` | `grok-oss bus subagents SESSION [--format toon|json] [--verbosity quiet|normal|full] [--depth N]` | Nested L2 and L3 roster for that L1. `--depth` defaults to 2. 0 omits nested tables, 1 is L2, 2 or more is L2 and L3. Prints `n` equal to the descendant row count, then both tables (`descendants` then `bg_commands`), then `note: nested L2 and L3 agents have no socket of their own`. Each descendant row also has `state_secs`, `secs_since_tool_call` (absent when that nested agent never called a tool), and `last_line` (at most 120 characters). |
| `transcript` | `grok-oss bus transcript SESSION [--since TURN_ID] [--child ID]` | Live turns look already lists, not `n: 0`. Empty `--since` returns every turn. A known id returns the turns strictly after it. An unknown id is `unknown_turn`. `--child <id>` reads that nested agent's turns, not the L1 dump. The CLI prints the real error code (`no_session`, `no_transcript`, `unknown_turn`, `transcript_too_large`) instead of `n: 0`. Look and transcript turns have no `<system-reminder>` text. |
| `limits` | `grok-oss bus limits SESSION [--refresh] [--format toon\|json]` | Read. Does not need `[bus] allow_act`. Same snake_case fields as `grok-oss limits pool`. grok-oss limits output is a client printout, not xAI billing truth. `--refresh` asks the limits leader to poll now. Without `--refresh`, no network. |
| `queue-list` | `grok-oss bus queue-list SESSION [--format toon\|json]` | Read. Does not need `[bus] allow_act`. Prints every queued row, local and shared, in display order. When AppView is bound, this is the live queue. When AppView is not bound, it still prints a reply from the empty live view (`n: 0`). |
| `controls` | `grok-oss bus controls SESSION [--format toon\|json]` | Read. Does not need `[bus] allow_act`. Lists every control the TUI shows right now. When AppView is bound, this is the live visible-control list. When AppView is not bound, it still prints a reply from the empty live view (`n: 0`). |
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
state_secs: 12
pool_limits: pooled mode, 4 accounts, 41% used, 6 points behind, next reset 2026-12-18T19:25:00Z
paused: false
soft_stop: off
queue_count: 0
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
```

```json
{"v":1,"ok":"look","n":1,"goal":"land the TOON command reference","plan":"write 28-session-bus.md then enroll USER_GUIDE","pending_approval":"","state":"idle","state_secs":12,"pool_limits":"pooled mode, 4 accounts, 41% used, 6 points behind, next reset 2026-12-18T19:25:00Z","paused":false,"soft_stop":"off","queue_count":0,"turns":[{"id":"01JFTURN00000000000000000000","summary":"Operator asked for the bus reference"}]}
```

Look while a plan is shown still returns look. Isolated Preview or plan approval parked is `plan_ready`. It does not return `no_session`.

```
v: 1
ok: look
n: 1
goal: land the TOON command reference
plan: write 28-session-bus.md then enroll USER_GUIDE
pending_approval:
state: plan_ready
state_secs: 4
pool_limits: single-login mode
paused: false
soft_stop: off
queue_count: 0
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
```

```json
{"v":1,"ok":"look","n":1,"goal":"land the TOON command reference","plan":"write 28-session-bus.md then enroll USER_GUIDE","pending_approval":"","state":"plan_ready","state_secs":4,"pool_limits":"single-login mode","paused":false,"soft_stop":"off","queue_count":0,"turns":[{"id":"01JFTURN00000000000000000000","summary":"Operator asked for the bus reference"}]}
```

`grok-oss bus look --depth N` adds descendant rows and background command rows. `--depth` is a `u32` flag, default 0. CLI look with no `--depth` (depth 0) omits both tables.

`--depth 1` is L2 rows plus running background shell commands for the L1 and those L2s. `--depth 2` is L2 and L3 rows plus running background shell commands for the L1 and those descendants.

Look `state` tokens are `idle`, `thinking`, `tool_running`, `plan_ready`, and `children_running`. `children_running` is valid even without --depth. A second process that trusts `grok-oss bus look` `state: idle` must not treat an L1 as idle while a nested agent is still making model calls or a background shell command is still running. `children_running` is the token for that.

Look turns no longer show `<system-reminder>` text. Strip `<system-reminder>...</system-reminder>` from look summaries and from transcript text. A prompt that is only reminders is not a turn. Mixed prompts keep the remaining operator text. `<withheld:CLASS>` stays.

Quiet look still respects `--depth` for which descendant ids appear. Depth 0 omits descendant ids. Subagents `--depth` defaults to 2.

CLI `--depth 1` / `--depth 2` and `bus subagents` print these TOON tables. The elapsed column is whole seconds. Frozen TOON descendant keys stay `{id,layer,parent,state,tool,elapsed}`. Do not add Stream E fields to that TOON key list.

```
descendants[<n>]{id,layer,parent,state,tool,elapsed}:
  <id>,L2,<parent>,tool_running,<tool>,570
  <id>,L3,<parent>,thinking,<tool>,12
bg_commands[<n>]{owner,command,elapsed}:
  <owner>,<command>,570
```

Look prose and JSON carry extra Stream E fields that are not extra TOON table columns: `state_secs` (how long that agent has been in its current state), `secs_since_tool_call` (omitted when that agent never called a tool), `last_line` (at most 120 characters, descendants only), and look `pool_limits` (shared snapshot, no network). Example JSON descendant object:

```json
{"id":"01JFL20000000000000000000000","layer":"L2","parent":"01JFL10000000000000000000000","state":"tool_running","tool":"bash","elapsed":570,"state_secs":570,"secs_since_tool_call":8,"last_line":"running just check-remote"}
```

Example `look` with `--depth 1` while nested work is running. TOON descendant keys stay frozen. Extra Stream E fields are on the L1 look lines and in JSON descendant objects:

```text
grok-oss bus look SESSION --depth 1
v: 1
ok: look
n: 1
goal: land the TOON command reference
plan: write 28-session-bus.md then enroll USER_GUIDE
pending_approval:
state: children_running
state_secs: 570
secs_since_tool_call: 8
pool_limits: single-login mode
paused: false
soft_stop: off
queue_count: 0
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
descendants[1]{id,layer,parent,state,tool,elapsed}:
  01JFL20000000000000000000000,L2,01JFL10000000000000000000000,tool_running,bash,570
bg_commands[1]{owner,command,elapsed}:
  01JFL20000000000000000000000,just check-remote,570
```

```json
{"v":1,"ok":"look","n":1,"goal":"land the TOON command reference","plan":"write 28-session-bus.md then enroll USER_GUIDE","pending_approval":"","state":"children_running","state_secs":570,"secs_since_tool_call":8,"pool_limits":"single-login mode","paused":false,"soft_stop":"off","queue_count":0,"turns":[{"id":"01JFTURN00000000000000000000","summary":"Operator asked for the bus reference"}],"descendants":[{"id":"01JFL20000000000000000000000","layer":"L2","parent":"01JFL10000000000000000000000","state":"tool_running","tool":"bash","elapsed":570,"state_secs":570,"secs_since_tool_call":8,"last_line":"running just check-remote"}],"bg_commands":[{"owner":"01JFL20000000000000000000000","command":"just check-remote","elapsed":570}]}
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
state_secs: 570
secs_since_tool_call: 8
pool_limits: single-login mode
paused: false
soft_stop: off
queue_count: 0
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
descendants[2]{id,layer,parent,state,tool,elapsed}:
  01JFL20000000000000000000000,L2,01JFL10000000000000000000000,tool_running,bash,570
  01JFL30000000000000000000000,L3,01JFL20000000000000000000000,thinking,,12
bg_commands[1]{owner,command,elapsed}:
  01JFL20000000000000000000000,just check-remote,570
```

```json
{"v":1,"ok":"look","n":1,"goal":"land the TOON command reference","plan":"write 28-session-bus.md then enroll USER_GUIDE","pending_approval":"","state":"children_running","state_secs":570,"secs_since_tool_call":8,"pool_limits":"single-login mode","paused":false,"soft_stop":"off","queue_count":0,"turns":[{"id":"01JFTURN00000000000000000000","summary":"Operator asked for the bus reference"}],"descendants":[{"id":"01JFL20000000000000000000000","layer":"L2","parent":"01JFL10000000000000000000000","state":"tool_running","tool":"bash","elapsed":570,"state_secs":570,"secs_since_tool_call":8,"last_line":"running just check-remote"},{"id":"01JFL30000000000000000000000","layer":"L3","parent":"01JFL20000000000000000000000","state":"thinking","tool":"","elapsed":12,"state_secs":12,"last_line":"drafting the look JSON"}],"bg_commands":[{"owner":"01JFL20000000000000000000000","command":"just check-remote","elapsed":570}]}
```

Frozen look `--depth 1` TOON descendant keys stay `{id,layer,parent,state,tool,elapsed}`. Extra Stream E fields (`state_secs`, `secs_since_tool_call`, `last_line`, `pool_limits`) stay in JSON and look prose, not in that TOON key list.

`bus subagents` prints `n` equal to the descendant row count, then both tables, then `note: nested L2 and L3 agents have no socket of their own`.

`grok-oss bus wait --state` / `--timeout` wait for a look state or the next matching event. Default wait timeout stays 60 seconds.

```text
grok-oss bus wait SESSION --state idle --timeout 60
```

`grok-oss bus plan` reads existing `plan.md` if that file exists in the session directory, else the newest `plan-<ULID>.md` (26 Crockford ULID) by ULID string (time order). Do not mint. Empty body is allowed if no plan file exists.

MCP look depth is an optional JSON number, default 0. Depth 0 omits both tables. Depth 1 / 2 include the same descendant and background command objects the CLI prints. Every MCP bus tool takes optional JSON `format` and `verbosity`. MCP look and MCP subagents also take optional JSON `depth`. Every other MCP bus tool takes format and verbosity only. MCP default replies with no format, verbosity, or depth arguments stay today's map. When MCP look is given `format` or `verbosity` it adds the `state` field. MCP subagents returns an array of objects with `id`, `layer`, `parent`, `state`, `tool`, `elapsed`, `state_secs`, `secs_since_tool_call`, `last_line`, plus `bg_commands` as an array of objects with `owner`, `command`, `elapsed`. MCP wait (`bus_wait`) takes an optional string `state` and uses the same look-state wait as the CLI. MCP `transcript` takes optional JSON `since_turn_id`. Empty or omitted `since_turn_id` returns every turn. MCP `transcript` also takes optional JSON `child` for a nested agent. `grok-oss mcp-serve bus` lists `limits`, `queue-list` (also `queue_list`), and `controls` as read tools. `limits` has the same output as `grok-oss bus limits`. `limits` stays a snapshot read and does not need AppView. When AppView is bound, `queue-list`, `controls`, and `press` call the live F1 helpers. Empty live effects report `applied: false`. Live press `effect` is `control_applied` or `none`. When AppView is not bound, `queue-list` and `controls` still print a reply from the empty live view. Queue acts and `press` are act tools. They are not those read tools.

### Act

Act verbs need a connected session (`allow_act`, then `bus connect`). They send `--client` or `GROK_BUS_CLIENT`. Attribution in the TUI is `[bus: <client>]`. Origin id is bound to 1. `interject` and `queue` may address an L1 or a watched L2, never an L3.

| Verb | Command | Notes |
|------|---------|-------|
| `type` | `grok-oss bus type SESSION TEXT... --client NAME` | Insert text into the composer. Does not press Enter unless `--submit`. `--stdin` reads the typed text from stdin and keeps newlines byte-for-byte into the composer. Single-line type stays unchanged. Over the 64 KiB frame cap the CLI prints `text_too_large` and does not send. Composer `/new`, `/fork`, and `/resume` over type reply `error: slash_blocked_over_bus`. `--submit` refuses with `error: concurrent_workspace` when a sibling workspace already has a live turn, unless `--allow-concurrent-workspace`. |
| `key` | `grok-oss bus key SESSION KEY --client NAME` | Send one named key. Enter submits. Tab moves focus. Escape goes back. One Escape reports `cancel_needs_second_press`. It does not cancel the turn. Unknown key names are refused. `bus cancel` is the cancel path. Quit keys ctrl+c, ctrl+shift+c, and ctrl+q quit every tab like `bus quit --all-tabs` and reply `effect: session_exiting`. Composer `/new`, `/fork`, and `/resume` on key Enter reply `error: slash_blocked_over_bus`. |
| `touch` | `grok-oss bus touch SESSION LABEL --client NAME` | Activate a visible control. Plan labels are `revise`, `comment`, and `exit`. `approve` needs `[bus] allow_plan_approve = true`. Prefer `bus press` when a control id is listed. |
| `scroll` | `grok-oss bus scroll SESSION N --client NAME` | Move the plan body or the transcript by a signed line count. |
| `interject` | `grok-oss bus interject SESSION TEXT --client NAME` | Inject a follow-up into a live L1 or a watched L2. Keeps newlines the same way as `type --stdin`. Over the 64 KiB frame cap the CLI prints `text_too_large` and does not send. While nested agents run, a send that does not uniquely name a live L2 targets the L1 session. |
| `queue` | `grok-oss bus queue SESSION TEXT --client NAME` | Queue a prompt on that session. Keeps newlines the same way as `type --stdin`. Over the 64 KiB frame cap the CLI prints `text_too_large` and does not send. On an idle L1 this starts a turn. While a turn is running the prompt waits until that turn ends. Existing `bus queue SESSION TEXT` is unchanged. |
| `cancel` | `grok-oss bus cancel SESSION --client NAME [--child ID]` | Needs `[bus] allow_act`. Without `--child` it stops the L1 turn in one call, with no second press. `--child` kills that nested agent through the L1 socket. An older live binary that does not know `cancel` replies `unknown_method`; the CLI prints `error: unsupported_by_session_version`. |
| `quit` | `grok-oss bus quit SESSION --client NAME [--all-tabs]` | Needs `[bus] allow_act`. Closes the addressed tab and replies `effect: tab_closed`. `--all-tabs` sends TOON `text: all-tabs`, replies `effect: session_exiting`, then the process exits and its socket goes away. |
| `queue-cancel` | `grok-oss bus queue-cancel SESSION INDEX\|ID --client NAME [--expect-id ID]` | Remove the displayed row, like the cancel button. Needs `[bus] allow_act`. Stale index is `queue_changed`. TOON and JSON examples are under Queue, pause, controls, and press. |
| `queue-edit` | `grok-oss bus queue-edit SESSION INDEX\|ID TEXT --client NAME [--expect-id ID]` | Replace that row's text, like the edit button. Needs `[bus] allow_act`. `--stdin` keeps newlines. |
| `queue-send-now` | `grok-oss bus queue-send-now SESSION INDEX\|ID --client NAME [--expect-id ID]` | Interject that row now, like the send-now button. Needs `[bus] allow_act`. |
| `queue-move` | `grok-oss bus queue-move SESSION INDEX\|ID NEW_INDEX --client NAME [--expect-id ID]` | Reorder rows by displayed index. Needs `[bus] allow_act`. |
| `queue-clear` | `grok-oss bus queue-clear SESSION --client NAME` | Empty the queue. Needs `[bus] allow_act`. |
| `pause` | `grok-oss bus pause SESSION --client NAME on\|off` | Sets pause. Does not toggle. `on` twice leaves pause on. |
| `soft-stop` | `grok-oss bus soft-stop SESSION --client NAME on\|off` | Sets soft-stop. Does not toggle. Look shows `off`, `on`, or `holding`. |
| `press` | `grok-oss bus press SESSION ID --client NAME` | Dispatch the same Action as a click on that control. Plan Approve needs `[bus] allow_plan_approve`. A tool-permission control needs `[bus] allow_approve`. An operator keystroke still preempts `press`. When AppView is bound, the CLI calls the live F1 helper. `applied` and `effect` come from that live result, not a hardcoded `key_sent`. Live press `effect` is `control_applied` or `none`. Empty live effects report `applied: false`. |

Act replies wait for the TUI to apply the act (with a timeout) and report `applied: true` or `applied: false` and `effect`, one of: `typed`, `key_sent`, `cancel_needs_second_press`, `turn_cancelled`, `queued`, `turn_started`, `interjected`, `tab_closed`, `session_exiting`, `unknown_key`, `not_applied_timeout`. When AppView is bound, `press` and queue acts report `applied` from the live F1 result. Press `effect` is `control_applied` or `none`. Queue acts report `n_effects`. Press does not hardcode `applied: true` / `effect: key_sent`. Empty live effects report `applied: false`.

`type` without `--submit` reports `typed`. `key` reports `key_sent` when the TUI applied the key. Escape once reports `cancel_needs_second_press`. `bus cancel` reports `turn_cancelled`. `bus quit` with two tabs reports `tab_closed` and leaves the other tab. `bus quit --all-tabs` reports `session_exiting` and exits the process. `queue` while a turn is running reports `queued`. `queue` on an idle L1 reports `turn_started`. `interject` reports `interjected`. An unknown key name is refused with `unknown_key` and `applied: false`. A timeout is `not_applied_timeout` with `applied: false`.

```
v: 1
ok: type
applied: true
effect: typed
```

```json
{"v":1,"ok":"type","applied":true,"effect":"typed"}
```

```
v: 1
ok: queue
applied: true
effect: turn_started
```

```json
{"v":1,"ok":"queue","applied":true,"effect":"turn_started"}
```

```
v: 1
ok: key
applied: false
effect: unknown_key
```

```json
{"v":1,"ok":"key","applied":false,"effect":"unknown_key"}
```

```
v: 1
ok: type
applied: false
effect: not_applied_timeout
```

```json
{"v":1,"ok":"type","applied":false,"effect":"not_applied_timeout"}
```

`grok-oss bus type --stdin`, `interject`, and `queue` keep newlines.

Composer `/new`, `/fork`, and `/resume` are blocked over the bus. `bus type` of those tokens, or `bus key Enter` while the composer starts with them, replies `error: slash_blocked_over_bus` and does not spawn. Other composer slashes are unchanged.

`bus type --submit` refuses with `error: concurrent_workspace` when another live session in the same workspace already has a live turn. `--allow-concurrent-workspace` sends anyway.

```text
grok-oss bus type SESSION TEXT --client NAME --submit --allow-concurrent-workspace
```

### Permission prompts

| Verb | Command | Notes |
|------|---------|-------|
| `approve` | `grok-oss bus approve SESSION --client NAME` | Answer a tool-permission prompt on a connected session. Needs `[bus] allow_approve` as well as the act gate. |
| `deny` | `grok-oss bus deny SESSION --client NAME` | Same gates as `approve`. |

Plan-panel Approve needs `[bus] allow_plan_approve = true`. Then `grok-oss bus touch SESSION approve --client NAME` or `grok-oss bus press SESSION plan.approve --client NAME` clicks Approve, including Isolated Preview after `/view-plan` of a parked plan.md. Default is false, so those acts are rejected. The Operator can still click Approve in the plan panel.

`grok-oss bus` also has `resolve`, `subagents`, `transcript --since`, `transcript --child`, `owns`, `score`, `subscribe`, `events-since` (also `events_since`), `limits`, `cancel`, `quit`, `queue-list`, `queue-cancel`, `queue-edit`, `queue-send-now`, `queue-move`, `queue-clear`, `pause`, `soft-stop`, `controls`, `press`, `approve`, and `deny`. Connect arms that session for that client. Plan-panel Approve needs `[bus] allow_plan_approve = true`; otherwise `touch approve` and `press` on plan Approve are rejected. Tool-permission `approve` and `deny`, and `press` on a tool-permission control, need `[bus] allow_approve` as well as the act gate. `grok-oss mcp-serve bus` is stdio JSON-RPC only.

### Limits, cancel, and nested transcript

`grok-oss bus limits` is a read. It does not need `[bus] allow_act`. grok-oss limits output is a client printout, not xAI billing truth. SuperGrok is paid. This printout is **included SuperGrok period limits**. Never call SuperGrok free.

```text
grok-oss bus limits SESSION
```

```
v: 1
ok: limits
schema_version: 1
kind: supergrok_pool_usage
mode: pooled
printout_not_billing_truth: true
generated_at: 2026-12-15T12:00:00Z
n: 2
accounts[2]{email_masked,used_pct,remaining_pct,pace,next_reset,how,is_live_key}:
  us...@example.com,41,59,behind,2026-12-18T19:25:00Z,shared_snapshot,true
  us...@example.com,38,62,on_pace,2026-12-18T19:25:00Z,shared_snapshot,false
```

```json
{"v":1,"ok":"limits","schema_version":1,"kind":"supergrok_pool_usage","mode":"pooled","printout_not_billing_truth":true,"generated_at":"2026-12-15T12:00:00Z","n":2,"accounts":[{"email_masked":"us...@example.com","used_pct":41,"remaining_pct":59,"pace":"behind","next_reset":"2026-12-18T19:25:00Z","how":"shared_snapshot","is_live_key":true},{"email_masked":"us...@example.com","used_pct":38,"remaining_pct":62,"pace":"on_pace","next_reset":"2026-12-18T19:25:00Z","how":"shared_snapshot","is_live_key":false}]}
```

`--refresh` asks the limits leader to poll now. `--format json` prints the same fields as TOON.

`grok-oss bus cancel SESSION --client NAME` stops the L1 turn in one call. `--child ID` kills that nested agent through the L1 socket. Needs `[bus] allow_act`. `long_thinking` never auto-cancels a turn. It never sends a cancel act. `bus cancel` is the cancel path. An older live binary that does not know `cancel` replies `unknown_method`; the CLI prints `error: unsupported_by_session_version`.

```text
grok-oss bus cancel SESSION --client NAME
```

```
v: 1
ok: cancel
applied: true
effect: turn_cancelled
```

```json
{"v":1,"ok":"cancel","applied":true,"effect":"turn_cancelled"}
```

```text
grok-oss bus cancel SESSION --client NAME --child 01JFL20000000000000000000000
```

```
v: 1
ok: cancel
applied: true
effect: turn_cancelled
child: 01JFL20000000000000000000000
```

```json
{"v":1,"ok":"cancel","applied":true,"effect":"turn_cancelled","child":"01JFL20000000000000000000000"}
```

One Escape via `bus key` reports `cancel_needs_second_press`. It does not cancel the turn.

```
v: 1
ok: key
applied: true
effect: cancel_needs_second_press
```

```json
{"v":1,"ok":"key","applied":true,"effect":"cancel_needs_second_press"}
```

#### `quit`

`grok-oss bus quit SESSION --client NAME` closes the addressed tab. With two tabs open it replies `effect: tab_closed` and does not exit the process. `--all-tabs` sends TOON `text: all-tabs` on method `quit`, replies `effect: session_exiting`, then the process exits and its socket goes away. Quit keys ctrl+c, ctrl+shift+c, and ctrl+q over `bus key` take the `--all-tabs` path. Needs `[bus] allow_act`. The CLI prints the TUI `effect:` (`tab_closed` or `session_exiting`). It does not hardcode `session_exiting`.

```text
grok-oss bus quit SESSION --client NAME
```

```
v: 1
ok: quit
applied: true
effect: tab_closed
```

```json
{"v":1,"ok":"quit","applied":true,"effect":"tab_closed"}
```

```text
grok-oss bus quit SESSION --client NAME --all-tabs
```

```
v: 1
ok: quit
applied: true
effect: session_exiting
note: the session is exiting
```

```json
{"v":1,"ok":"quit","applied":true,"effect":"session_exiting","note":"the session is exiting"}
```

`grok-oss bus transcript SESSION --child ID` reads that nested agent's turns, not the L1 dump.

```text
grok-oss bus transcript SESSION --child 01JFL20000000000000000000000
```

```
v: 1
ok: transcript
n: 1
turns[1]{id,summary}:
  01JFTURNL2000000000000000000,nested agent started
```

```json
{"v":1,"ok":"transcript","n":1,"turns":[{"id":"01JFTURNL2000000000000000000","summary":"nested agent started"}]}
```

### Queue, pause, controls, and press

These verbs are the rest of the TUI. Queue acts take the displayed 1-based index or the row id. `--expect-id ID` refuses a stale index with `queue_changed` when the id at that index differs. Queue acts need `[bus] allow_act` and `--client`. `queue-list` and `controls` are reads.

When the live TUI AppView is bound, `grok-oss bus queue-list`, `controls`, and `press` call the live F1 helpers. `queue-list` prints the live queue. `controls` prints the live visible controls. `press` applies the live click and reports `applied` plus `effect` from that result. It does not hardcode `applied: true` / `effect: key_sent`. Live press `effect` is `control_applied` when the helper returns effects, and `none` when it returns none. Empty live effects report `applied: false`. Queue acts, `pause`, and `soft-stop` use the same live AppView path when it is bound. Live queue acts report `applied` plus `n_effects`. They do not hardcode `effect: queued`. When AppView is not bound, `queue-list` and `controls` still print a reply from the empty live view (`n: 0`, empty `queue` / `controls` arrays). The typed-act fallback still prints spec labels (`key_sent`, `queued`, `interjected`). `limits` stays a snapshot read and does not need AppView. This page does not claim those named tests green.

#### `queue-list`

```text
grok-oss bus queue-list SESSION
```

```
v: 1
ok: queue-list
n: 2
queue[2]{index,id,source,held_for_edit,preview}:
  1,q-shared-1,shared,false,shared queued prompt
  2,q-local-1,local,false,first queued prompt
```

```json
{"v":1,"ok":"queue-list","n":2,"queue":[{"index":1,"id":"q-shared-1","source":"shared","held_for_edit":false,"preview":"shared queued prompt"},{"index":2,"id":"q-local-1","source":"local","held_for_edit":false,"preview":"first queued prompt"}]}
```

When AppView is not bound, `queue-list` still prints a reply from the empty live view:

```
v: 1
ok: queue-list
n: 0
queue[0]{index,id,source,held_for_edit,preview}:
```

```json
{"v":1,"ok":"queue-list","n":0,"queue":[]}
```

Look also prints `queue_count` and at most 10 of those rows. Extra Stream E fields stay in JSON and look prose. Frozen look `--depth 1` TOON descendant keys stay `{id,layer,parent,state,tool,elapsed}`.

```
v: 1
ok: look
n: 1
goal: land the TOON command reference
plan: write 28-session-bus.md then enroll USER_GUIDE
pending_approval:
state: idle
state_secs: 12
pool_limits: pooled mode, 4 accounts, 41% used, 6 points behind, next reset 2026-12-18T19:25:00Z
paused: false
soft_stop: off
queue_count: 12
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
queue[2]{index,id,source,held_for_edit,preview}:
  1,q-shared-1,shared,false,shared queued prompt
  2,q-local-1,local,false,first queued prompt
```

```json
{"v":1,"ok":"look","n":1,"goal":"land the TOON command reference","plan":"write 28-session-bus.md then enroll USER_GUIDE","pending_approval":"","state":"idle","state_secs":12,"pool_limits":"pooled mode, 4 accounts, 41% used, 6 points behind, next reset 2026-12-18T19:25:00Z","paused":false,"soft_stop":"off","queue_count":12,"turns":[{"id":"01JFTURN00000000000000000000","summary":"Operator asked for the bus reference"}],"queue":[{"index":1,"id":"q-shared-1","source":"shared","held_for_edit":false,"preview":"shared queued prompt"},{"index":2,"id":"q-local-1","source":"local","held_for_edit":false,"preview":"first queued prompt"}]}
```

The TOON look table shows two of those rows. Look lists at most 10. `queue_count` stays the untruncated count (12 here).

#### `queue-cancel`

```text
grok-oss bus queue-cancel SESSION 1 --client NAME --expect-id q-shared-1
```

```
v: 1
ok: queue-cancel
applied: true
effect: queued
n: 1
queue[1]{index,id,source,held_for_edit,preview}:
  1,q-local-1,local,false,first queued prompt
```

```json
{"v":1,"ok":"queue-cancel","applied":true,"effect":"queued","n":1,"queue":[{"index":1,"id":"q-local-1","source":"local","held_for_edit":false,"preview":"first queued prompt"}]}
```

When AppView is bound, the live F1 helper reports `applied` plus `n_effects`. It does not hardcode `effect: queued`. Empty live effects report `applied: false`.

```
v: 1
ok: queue-cancel
applied: true
n_effects: 1
```

```json
{"v":1,"ok":"queue-cancel","applied":true,"n_effects":1}
```

```
v: 1
ok: queue-cancel
applied: false
n_effects: 0
```

```json
{"v":1,"ok":"queue-cancel","applied":false,"n_effects":0}
```

#### `queue-edit`

```text
grok-oss bus queue-edit SESSION 1 replacement text --client NAME --expect-id q-shared-1
grok-oss bus queue-edit SESSION 1 --client NAME --expect-id q-shared-1 --stdin
```

```
v: 1
ok: queue-edit
applied: true
effect: queued
n: 1
queue[1]{index,id,source,held_for_edit,preview}:
  1,q-shared-1,shared,false,replacement text
```

```json
{"v":1,"ok":"queue-edit","applied":true,"effect":"queued","n":1,"queue":[{"index":1,"id":"q-shared-1","source":"shared","held_for_edit":false,"preview":"replacement text"}]}
```

When AppView is bound, live F1 `queue-edit` uses the same `applied` plus `n_effects` reply as `queue-cancel`. It does not hardcode `effect: queued`. Empty live effects report `applied: false`.

#### `queue-send-now`

```text
grok-oss bus queue-send-now SESSION 1 --client NAME --expect-id q-shared-1
```

```
v: 1
ok: queue-send-now
applied: true
effect: interjected
n: 0
queue[0]{index,id,source,held_for_edit,preview}:
```

```json
{"v":1,"ok":"queue-send-now","applied":true,"effect":"interjected","n":0,"queue":[]}
```

When AppView is bound, live F1 `queue-send-now` uses the same `applied` plus `n_effects` reply as `queue-cancel`. It does not hardcode `effect: interjected`. Empty live effects report `applied: false`.

#### `queue-move`

```text
grok-oss bus queue-move SESSION 2 1 --client NAME --expect-id q-local-1
```

```
v: 1
ok: queue-move
applied: true
effect: queued
n: 2
queue[2]{index,id,source,held_for_edit,preview}:
  1,q-local-1,local,false,first queued prompt
  2,q-shared-1,shared,false,shared queued prompt
```

```json
{"v":1,"ok":"queue-move","applied":true,"effect":"queued","n":2,"queue":[{"index":1,"id":"q-local-1","source":"local","held_for_edit":false,"preview":"first queued prompt"},{"index":2,"id":"q-shared-1","source":"shared","held_for_edit":false,"preview":"shared queued prompt"}]}
```

When AppView is bound, live F1 `queue-move` uses the same `applied` plus `n_effects` reply as `queue-cancel`. It does not hardcode `effect: queued`. Empty live effects report `applied: false`.

#### `queue-clear`

```text
grok-oss bus queue-clear SESSION --client NAME
```

```
v: 1
ok: queue-clear
applied: true
effect: queued
n: 0
queue[0]{index,id,source,held_for_edit,preview}:
```

```json
{"v":1,"ok":"queue-clear","applied":true,"effect":"queued","n":0,"queue":[]}
```

When AppView is bound, live F1 `queue-clear` uses the same `applied` plus `n_effects` reply as `queue-cancel`. It does not hardcode `effect: queued`. Empty live effects report `applied: false`.

A stale displayed index:

```
v: 1
error: queue_changed
```

```json
{"v":1,"error":"queue_changed"}
```

#### `pause`

`pause` sets a value. It does not toggle. `pause on` twice leaves pause on. When AppView is bound, `pause` uses the same live F1 press path as `press`. Live `effect` is `control_applied` or `none`. The typed-act fallback still prints `key_sent`.

```text
grok-oss bus pause SESSION --client NAME on
```

When AppView is bound and the live F1 helper returns effects:

```
v: 1
ok: pause
applied: true
effect: control_applied
paused: true
```

```json
{"v":1,"ok":"pause","applied":true,"effect":"control_applied","paused":true,"n_effects":1}
```

Typed-act fallback when AppView is not bound:

```
v: 1
ok: pause
applied: true
effect: key_sent
paused: true
```

```json
{"v":1,"ok":"pause","applied":true,"effect":"key_sent","paused":true}
```

`pause on` twice leaves pause on. The second `on` does not toggle it off. When AppView is bound and the live F1 helper returns no effects, `applied` is false and `effect` is `none`.

```text
grok-oss bus pause SESSION --client NAME on
```

```
v: 1
ok: pause
applied: false
effect: none
paused: true
```

```json
{"v":1,"ok":"pause","applied":false,"effect":"none","paused":true,"n_effects":0}
```

```text
grok-oss bus pause SESSION --client NAME off
```

```
v: 1
ok: pause
applied: true
effect: key_sent
paused: false
```

```json
{"v":1,"ok":"pause","applied":true,"effect":"key_sent","paused":false}
```

#### `soft-stop`

`soft-stop` sets a value. It does not toggle. Look shows `off`, `on`, or `holding`. When AppView is bound, `soft-stop` uses the same live F1 press path as `press`. Live `effect` is `control_applied` or `none`. The typed-act fallback still prints `key_sent`.

```text
grok-oss bus soft-stop SESSION --client NAME on
```

When AppView is bound and the live F1 helper returns effects:

```
v: 1
ok: soft-stop
applied: true
effect: control_applied
soft_stop: on
```

```json
{"v":1,"ok":"soft-stop","applied":true,"effect":"control_applied","soft_stop":"on","n_effects":1}
```

Typed-act fallback when AppView is not bound:

```
v: 1
ok: soft-stop
applied: true
effect: key_sent
soft_stop: on
```

```json
{"v":1,"ok":"soft-stop","applied":true,"effect":"key_sent","soft_stop":"on"}
```

Look after `soft-stop on` while the turn is holding:

```
v: 1
ok: look
n: 1
goal: land the TOON command reference
plan: write 28-session-bus.md then enroll USER_GUIDE
pending_approval:
state: thinking
state_secs: 12
paused: false
soft_stop: holding
queue_count: 0
turns[1]{id,summary}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
```

```json
{"v":1,"ok":"look","n":1,"goal":"land the TOON command reference","plan":"write 28-session-bus.md then enroll USER_GUIDE","pending_approval":"","state":"thinking","state_secs":12,"paused":false,"soft_stop":"holding","queue_count":0,"turns":[{"id":"01JFTURN00000000000000000000","summary":"Operator asked for the bus reference"}]}
```

```text
grok-oss bus soft-stop SESSION --client NAME off
```

```
v: 1
ok: soft-stop
applied: true
effect: key_sent
soft_stop: off
```

```json
{"v":1,"ok":"soft-stop","applied":true,"effect":"key_sent","soft_stop":"off"}
```

#### `controls`

```text
grok-oss bus controls SESSION
```

```
v: 1
ok: controls
n: 4
controls[4]{id,label,area,enabled}:
  queue.1.cancel,[cancel],queue,true
  plan.revise,Revise,plan,true
  plan.approve,Approve,plan,true
  turn.stop,Stop,turn,true
```

```json
{"v":1,"ok":"controls","n":4,"controls":[{"id":"queue.1.cancel","label":"[cancel]","area":"queue","enabled":true},{"id":"plan.revise","label":"Revise","area":"plan","enabled":true},{"id":"plan.approve","label":"Approve","area":"plan","enabled":true},{"id":"turn.stop","label":"Stop","area":"turn","enabled":true}]}
```

When AppView is not bound, `controls` still prints a reply from the empty live view:

```
v: 1
ok: controls
n: 0
controls[0]{id,label,area,enabled}:
```

```json
{"v":1,"ok":"controls","n":0,"controls":[]}
```

Control ids include `queue.<n>.cancel`, `plan.revise`, `plan.approve`, `turn.stop`, and `modal.cancel_turn.keep`. Areas are `queue`, `plan`, `turn`, `modal`, `hint_bar`, `status_bar`, and `panel`. Every control the TUI shows has an id.

#### `press`

`press` dispatches the same Action as a click on that control. Needs `--client`. When AppView is bound, the CLI calls the live F1 helper. `applied` and `effect` come from that live result. Press does not hardcode `applied: true` / `effect: key_sent`. Live press `effect` is `control_applied` when effects exist, and `none` when they do not. Empty live effects report `applied: false`. Extra fields `id` and `n_effects` stay in JSON and look prose. Plan Approve needs `[bus] allow_plan_approve`. A tool-permission control needs `[bus] allow_approve`. Queue acts need `[bus] allow_act`. An operator keystroke still preempts `press`.

```text
grok-oss bus press SESSION plan.revise --client NAME
```

When AppView is bound and the live F1 helper returns effects:

```
v: 1
ok: press
applied: true
effect: control_applied
id: plan.revise
```

```json
{"v":1,"ok":"press","applied":true,"effect":"control_applied","id":"plan.revise","n_effects":1}
```

Empty live effects:

```
v: 1
ok: press
applied: false
effect: none
id: plan.revise
```

```json
{"v":1,"ok":"press","applied":false,"effect":"none","id":"plan.revise","n_effects":0}
```

When AppView is not bound, the typed-act fallback still prints spec labels:

```
v: 1
ok: press
applied: true
effect: key_sent
id: plan.revise
```

```json
{"v":1,"ok":"press","applied":true,"effect":"key_sent","id":"plan.revise"}
```

```text
grok-oss bus press SESSION plan.approve --client NAME
```

When `[bus] allow_plan_approve` is false:

```
v: 1
error: act_disabled
```

```json
{"v":1,"error":"act_disabled"}
```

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
state_secs: 12
pool_limits: pooled mode, 4 accounts, 41% used, 6 points behind, next reset 2026-12-18T19:25:00Z
paused: false
soft_stop: off
queue_count: 0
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
grok-oss bus transcript SESSION
v: 1
ok: transcript
n: 2
turns[2]{id,text}:
  01JFTURN00000000000000000000,Operator asked for the bus reference
  01JFTURN00000000000000000001,Agent replied with the TOON layout
```

Empty `--since` returns every live turn. A known `--since` id returns the turns strictly after it. An unknown id is `unknown_turn` instead of `n: 0`:

```text
grok-oss bus transcript SESSION --since UNKNOWN_TURN
v: 1
error: unknown_turn
```

`--verbosity full` keeps newlines in turn text and prints `started_at` when the source has a real time. Quiet transcript prints turn ids.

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

MCP look, MCP subagents, and MCP wait (`bus_wait`) are fields on those existing tools, not new MCP tool names. Every MCP bus tool takes optional JSON `format` and `verbosity`. MCP look `depth` is an optional JSON number (default 0). MCP look depth 0 omits both tables. MCP subagents also takes optional JSON `depth`. MCP subagents objects are an array of objects with `id`, `layer`, `parent`, `state`, `tool`, `elapsed`, `state_secs`, `secs_since_tool_call`, `last_line`, plus `bg_commands` as an array of objects with `owner`, `command`, `elapsed`. Elapsed is whole seconds. MCP wait `state` is an optional string on existing `tool_bus_wait` and uses the same look-state wait as the CLI. MCP `transcript` omitted or empty `since_turn_id` returns every turn. MCP `transcript` optional JSON `child` reads a nested agent. `grok-oss mcp-serve bus` also lists `limits`, `queue-list` (also `queue_list`), and `controls` as read tools. `limits` has the same output as `grok-oss bus limits`. `limits` stays a snapshot read and does not need AppView. When AppView is bound, `queue-list`, `controls`, and `press` call the live F1 helpers. Empty live effects report `applied: false`. Live press `effect` is `control_applied` or `none`. When AppView is not bound, `queue-list` and `controls` still print a reply from the empty live view. Queue acts and `press` are act tools. They are not those read tools.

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
| `preempted` | Ctrl+Shift+B takeback while connected. That chord deletes the restore file, clears the status bar chip, and disarms the session. Ordinary keys, arrows, j/k, Escape, Enter, Tab, scrolling, and `/limits` do not count. Keys from bus `type` / `key` / `scroll` / `touch` do not count. Acts then fail with `preempted` until the next `bus connect`. No auto re-arm. `/disconnect` and `grok-oss bus disconnect NAME` are `not_armed`, not this code. |
| `readonly` | The session is read-only for this client. Act tier is refused. `look` and `screen` still work. |
| `peer_rejected` | Peer credentials on the session socket did not match this user. |
| `bad_frame` | The socket frame was not TOON `v: 1`, was malformed, or exceeded 64 KiB. |
| `text_too_large` | `type`, `interject`, or `queue` text exceeded 64 KiB after encoding. The CLI prints this code and does not send. |
| `transcript_too_large` | The transcript reply would exceed 64 KiB. `bus transcript` prints this code instead of `n: 0`. |
| `look_too_large` | The look reply still could not fit under 64 KiB. `bus look` prints this code and does not fall back to a disk look. |
| `unknown_turn` | `bus transcript --since` named a turn id that is not in the live transcript. The CLI prints this code instead of `n: 0`. |
| `no_session` | No live session bus for that id. `bus transcript` prints this code instead of `n: 0`. |
| `no_transcript` | The live session has no transcript. `bus transcript` prints this code instead of `n: 0`. |
| `withheld` | A field is denied by the output-class default. The row is marked `<withheld:CLASS>` rather than leaked. |
| `queue_changed` | A queue act used a stale displayed index. The row at that index is no longer that prompt. |
| `slash_blocked_over_bus` | Composer `/new`, `/fork`, or `/resume` over `bus type` or `bus key Enter`. The slash does not spawn. |
| `unsupported_by_session_version` | The live binary does not know that act. `bus cancel` maps socket `unknown_method` to this code. |
| `concurrent_workspace` | `bus type --submit` while a sibling workspace session already has a live turn. `--allow-concurrent-workspace` sends anyway. |

JSON errors are one object with the same error code, for example `{"v":1,"error":"text_too_large"}`.

---

## Connect an elephant.

The operator adds these `[bus]` lines to `~/.grok/config.toml` themselves. Never edit `~/.grok/config.toml` from this tree or from a nested agent. The operator writes the ingest keys and the refused-email list.

```toml
[bus]
allow_act = true
allow_approve = true
allow_plan_approve = true
long_thinking_secs = 600
ingest_host = "example-host"
ingest_command = "example-ingest-command"
refused_sign_in_emails = ["user@example.com", "other@example.com"]
```

`ingest_host` and `ingest_command` are the only ingest settings. Unconfigured means no send. The elephant uses `ingest_host = "example-host"` and `ingest_command = "example-ingest-command"`. Sending is on only when both resolved values are set and neither is empty after trim. Missing either key, or either value empty after trim, turns sending off. `GROK_BUS_INGEST_HOST` and `GROK_BUS_INGEST_COMMAND` override the matching config field when the env value is non-empty after trim. Empty or whitespace env leaves the config field in place.

`refused_sign_in_emails` is a list of strings. Comparison is trimmed and ignores case. An empty or missing list refuses nothing.

Only the live L1 TUI sends ingest events. Nested occupancy whose path contains `/subagents/` sends nothing. In-process nested views send nothing. There is no ingest daemon, no HTTP, no TCP listener, no port forward, no bash wrapper, and no environment-variable secrets.

v1 ingest events are `plan_ready`, `idle`, `pending_approval`, and `session_end`. `plan_ready` fires when look state becomes `plan_ready`. `pending_approval` fires when that field goes from empty to set, or changes to a different item. `idle` fires when look state becomes `idle`. Idle does not fire while descendants or background commands run. `session_end` fires when the L1 unregisters and on a normal grok-oss exit.

Each event is one JSON object per line. v1 fields are `v`, `session_id`, `session_title`, `event`, `state`, `prev_state`, `turn_id`, `plan_path`, `pending_approval`, `ts`, and `dedupe_key`. `v` is 1. Required strings are never JSON null. Empty `plan_path` is omitted. `pending_approval` is omitted when unset. Missing `turn_id` is `-`. `dedupe_key` is `{session_id}:{turn_id}:{event}`. A later `plan_ready` in the same prompt turn uses `turn_id` `prompt_id-rN`.

```json
{"v":1,"session_id":"01JFNEWSESSION00000000000000","session_title":"Grok OSS","event":"plan_ready","state":"plan_ready","prev_state":"thinking","turn_id":"01JFTURN00000000000000000000","plan_path":"/tmp/example-plan.md","ts":"2026-12-20T18:00:00Z","dedupe_key":"01JFNEWSESSION00000000000000:01JFTURN00000000000000000000:plan_ready"}
```

Queued events live under `$GROK_HOME/bus-ingest/`. Drain uses a file lock. ssh uses BatchMode and ConnectTimeout 5 to `ingest_host`, and runs `ingest_command` with no shell. `maybe_flush_outbox` does not block the caller.

The remote answers one positional line per JSON line: `ok <dedupe_key>`, `dup <dedupe_key>`, or `err <reason>`. `ok` and `dup` drop the line. `err relay-unavailable` and `err queue-io` retry. Other `err` reasons drop the line. Historical bad lines (JSON nulls) drop on `err bad-schema` and do not block the rest of the outbox.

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

The elephant then runs `bus connect NAME --client NAME`. When `--client` is omitted, identity file then `GROK_BUS_CLIENT` fill the client.

The TUI status bar shows a compact magenta status indicator `◉ <client>` while that session is connected. The status indicator tracks a rename of the display name from the identity file or a bus frame `client_label`. Bus reads and acts pulse it for about 500 ms between `◉` and `◎`, then it settles to filled `◉ <client>`.

Ctrl+Shift+B takes control back, deletes the restore file, clears the status bar, and acts then fail with `preempted` until the next connect. Ordinary keys, arrows, j/k, Escape, Enter, Tab, scrolling, and `/limits` do not disarm. No auto re-arm. No immediate re-attach.

The elephant runs `bus disconnect NAME` to disarm without waiting for Ctrl+Shift+B. The Operator can type `/disconnect` in this session for the same drop. Both leave acts `not_armed`.

Grok Bot writes `/connect-session` from this section. The elephant runs connect only when the operator tells it to, via that skill. This tree does not write that skill.

These tests are the contract. Do not reshape asserts to match the code. SuperGrok is paid. grok-oss limits output is a client printout, not xAI billing truth. They are not claimed green. Named tests were not sampled this wave. Older names stay. The last heading stays `Connect an elephant.`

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
- `bus_quit_with_two_tabs_closes_only_the_addressed_tab`
- `bus_quit_all_tabs_exits_the_process`
- `bus_quit_reports_session_exiting_and_quits_the_tui`
- `handle_socket_act_refuses_new_fork_resume_over_bus_type`
- `handle_socket_act_refuses_composer_slash_on_key_enter`
- `bus_cancel_unknown_method_is_unsupported_by_session_version`
- `bus_type_submit_refuses_when_sibling_workspace_has_live_turn`
- `bus_type_submit_allow_concurrent_workspace_sends`

Stream F:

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
