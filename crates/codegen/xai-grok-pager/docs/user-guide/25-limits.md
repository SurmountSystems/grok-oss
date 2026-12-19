# Limits

SuperGrok is a paid product. Never call SuperGrok free. This page is the weekly limits chip on the status row, and the Limits and Credits card that click opens. It is not external OpenTelemetry. It is not the Token Economy ledger (`/spend`). grok-oss limits output is a client printout, not xAI billing truth.

Included SuperGrok period limits are the subscription-included quota for the current SuperGrok billing period. They are not SuperGrok dollar credits. They are not console API credits.

## Status chip

When 28% of this week's included SuperGrok period limits are used, the status chip reads `limits 28%`. Hover reads `72% left`. The chip has a hit rectangle.

The header, the chip, and the hover do not say `SuperGrok period`, a workspace name, `behind linear burn`, `15m`, or `24h`.

Click the chip to open Limits and Credits. The chip says `limits N%` only when the next request draws included SuperGrok period limits. It does not say limits when the request draws SuperGrok dollar credits or console team prepaid / console API credits.

When included limits and console API credits are both out, the chip shows `2d 4h 12m` until that included period resets. If the period end is missing, the reset time says not available. grok-oss does not invent a clock.

## Limits and Credits

The card has two tabs: Limits, then Credits. Limits is the default tab. When the mode is limits, included SuperGrok period limits are enabled. Changing tabs does not change which meter the next request uses.

The Limits tab shows how far ahead of a linear week the included usage is, or how far behind. That pacing stays on the Limits tab. It is not on the header.

The open Limits tab lists four cells: Personal limits, Personal credits, Business limits, and Business credits. Personal limits are that personal session's included SuperGrok period limits. Business limits are that Team session's included SuperGrok period limits. Personal credits are that personal session's SuperGrok dollar credits. Business credits are that Team session's SuperGrok dollar credits. A missing poll leaves that cell without a figure. One session's percent is not copied onto the other cell.

The Credits tab has two fields: `Personal credits` and `Console API credits`. The amounts are separate. Console API credits are console team prepaid. They are not Business credits. The Credits tab does not add a Business credits field.

Personal credits are the personal account's SuperGrok dollar credits. The card shows them. The automatic path does not spend them.

A failed fetch says `not available`. It does not show a dollar amount, and it does not show a leftover number as if that number were current. A figure from chat is not a balance.

## Use credits

`Use credits` changes the next request. While included limits remain and console API credits are available, that next request uses console API credits. It does not spend personal credits.

`Use limits` sends the next request on included limits again.

A real SuperGrok HTTP 402 fails over. After that 402, when console API credits are available, the next request uses console API credits. A client printout of 100% does not change the next request, and it does not fail over.

## One session calls the billing APIs

One grok-oss session calls the billing APIs. It calls them at most once a minute. That cap covers a card open and `/limits` refresh. An ask inside that minute returns the last details and does not call again. Idle sessions do not poll every minute just because the cap allows a call.

Other sessions ask that session. They do not call the billing APIs themselves. The ask uses `$GROK_HOME/limits_billing_ask.sock`. That socket is not the ACP socket at `$GROK_HOME/leader.sock`. This is not a new daemon.

If that session exits, the lock appoints exactly one successor. The other sessions ask the successor. Two sessions do not both become the caller. A dead socket file is not a live leader.

Every grok-oss process that reads limits tries a non-blocking exclusive file lock on `$GROK_HOME/limits_leader.lock`. The holder is the limits leader for as long as it runs. Nobody starts or stops this by hand. No config is needed. It does not need `[cli] use_leader` or `leader.sock`. The leader alone calls xAI. Other sessions, `grok-oss limits`, `grok-oss limits pool`, `grok-oss bus limits`, the MCP `limits` tool, and the look `pool_limits` line all read through that leader. grok-oss limits output is a client printout, not xAI billing truth.

## SuperGrok pool

Pooled mode is on when `$GROK_HOME/supergrok_pool.json` lists at least one account whose email is not refused and whose secrets load from Secret Service. There is no main or primary account. Pool accounts are equal peers in stored order. Single-login mode is on when the pool has no usable account. It works as today (`auth.json` plus `supergrok-session` items, personal and business pins, console failover). Switching back to single-login mode loses nothing. How to add pool accounts is on [Authentication](02-authentication.md#supergrok-pool).

`/limits`, `grok-oss limits`, `grok-oss limits pool`, and `grok-oss bus look` say `pooled mode, N accounts` or `single-login mode`. `/limits` shows a SuperGrok pool section in pooled mode. `/limits pool` opens straight to it. Status bar text stays as it is. `/limits` uses each slot's optional `plan_label` for the pool heading and the account-tab plan row. How to set it is on [Authentication](02-authentication.md#supergrok-pool).

Outside the TUI:

```bash
grok-oss limits pool
grok-oss limits pool --format toon
grok-oss limits pool --format json
grok-oss limits pool --refresh
```

Default is TOON. `--json` is `--format json`. Without `--refresh`, there is no network call. The printout uses the same snake_case field names in JSON and TOON (`schema_version`, `kind`, `mode`, `printout_not_billing_truth`, `generated_at`, `accounts`, `total`, `leader`). `printout_not_billing_truth` is always true. Existing `grok-oss limits --json` stays schemaVersion `"1"` camelCase. New fields and commands are additions only.

Each account row is a masked email (first two characters, ASCII `...@`, then the domain), used percent of **included SuperGrok period limits**, remaining percent, pace (`ahead`, `behind`, `on_pace`, or `unknown`), next reset, how it was read (`live_poll`, `shared_snapshot`, `not_polled`, `poll_failed`), and whether that account is the live key for this session. A 100% reading shows pace `ahead` and changes nothing else. It does not mark SuperGrok used up. It does not hop to console. An account without a reading is unknown and is left out of the total.

A connected client can read the same report from a live session:

```bash
grok-oss bus limits SESSION
grok-oss bus limits SESSION --refresh --format json
```

`grok-oss bus limits` is a read. It does not need `[bus] allow_act`. `--refresh` asks the limits leader to poll now. `limits` stays a snapshot read and does not need AppView. `grok-oss mcp-serve bus` lists `limits`, `queue-list` (also `queue_list`), and `controls` as read tools. `limits` has the same output as `grok-oss bus limits`. When the live TUI AppView is bound, `queue-list` and `controls` call the live F1 helpers. `press` does too. Live press `effect` is `control_applied` or `none`. Empty live effects report `applied: false`. When AppView is not bound, `queue-list` and `controls` still print a reply from the empty live view. Queue acts and `press` are act tools. They are not those read tools. `grok-oss bus look` prints a `pool_limits` line from the shared snapshot, with no network, for example `pool_limits: pooled mode, 4 accounts, 41% used, 6 points behind, next reset 2026-12-18T19:25:00Z`. That printout is **included SuperGrok period limits**. grok-oss limits output is a client printout, not xAI billing truth. SuperGrok is paid. Never call SuperGrok free. This page does not claim those named tests green.

```
v: 1
ok: limits
schema_version: 1
kind: supergrok_pool_usage
mode: pooled
printout_not_billing_truth: true
```

```json
{"v":1,"ok":"limits","schema_version":1,"kind":"supergrok_pool_usage","mode":"pooled","printout_not_billing_truth":true}
```

Fail-open stays: a client printout of included 100%, remaining 0, or SuperGrok dollar credits $0 must not mark SuperGrok used up or hop to console. Never invent remaining. Matching `nextReset` is not proof of a shared pool.

## Tests

These tests are the contract:

- `status_row_paints_weekly_limits_used_and_hover_shows_percent_remaining`
- `clicking_the_chip_opens_the_card_and_the_limits_tab_shows_ahead_or_behind_a_linear_week`
- `credits_tab_shows_personal_credits_separate_from_console_api_credits_and_a_failed_fetch_is_not_a_balance`
- `use_credits_spends_console_api_credits_while_limits_remain_and_does_not_spend_personal`
- `real_402_uses_console_api_credits_when_available_and_a_100_percent_printout_does_not`
- `both_limits_and_console_api_credits_exhausted_shows_days_hours_minutes_until_reset`
- `second_session_asks_the_first_over_ipc_and_does_not_call_the_api`
- `forced_refresh_inside_one_minute_does_not_call_the_api_again`
- `when_the_first_session_exits_exactly_one_successor_calls_the_api`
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

Named `/limits` words stay on [Authentication](02-authentication.md) and [Slash Commands](04-slash-commands.md#limits). grok-oss limits JSON is a client printout, not xAI billing truth. Session bus verbs for the same report are on [Session Bus](28-session-bus.md).
