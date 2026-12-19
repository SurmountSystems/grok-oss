# Authentication

Grok OSS supports several authentication methods, including interactive browser login, a console API key, enterprise single sign-on (SSO), and headless CI/CD runners. SuperGrok is a **paid** product. Never call SuperGrok free. This page says **included SuperGrok period limits** for the subscription-included quota in the current SuperGrok billing period. That is not SuperGrok dollar credits, and not console team prepaid. grok-oss limits output is a client printout, not xAI billing truth.

---

## Browser Login (Default)

On first launch, Grok opens your browser to authenticate with grok.com:

```bash
grok-oss
```

Grok stores credentials in `~/.grok/auth.json` and reuses them across sessions. Grok refreshes access tokens automatically in the background. When a token can't be refreshed, Grok prompts you to sign in again. Credentials without a server-provided expiry fall back to a 30-day lifetime.

### Credential storage

Tokens in `~/.grok/auth.json` (and MCP OAuth tokens in `~/.grok/mcp_credentials.json`) are written with owner-only permissions (`0600` on Unix). Anyone with filesystem access to those paths can use the credentials, so:

- Prefer full-disk encryption (FileVault, BitLocker, LUKS, or equivalent).
- Do not copy `auth.json` or `mcp_credentials.json` into shared directories, tickets, or chat.
- On multi-user hosts, keep `$HOME` / `$GROK_HOME` private to your account.

### Re-authenticate

To switch accounts or resolve an authentication problem, run:

```bash
grok-oss login
```

Running `grok-oss login` starts the sign-in flow again. A second `grok-oss login` keeps the first stored SuperGrok login. By default, it opens your browser and signs in through SpaceXAI OAuth at `auth.x.ai`. Pass a flag to select a different flow:

`Personal SuperGrok login expired. Run grok-oss login for the personal account. That login keeps the business login.`

| Flag | Description |
|------|-------------|
| `--oauth` | Sign in through SpaceXAI OAuth at `auth.x.ai`. This is the default, so the flag is optional. |
| `--device-auth` (alias `--device-code`) | Sign in with the device-code flow for headless or remote environments. |
| `--pool` | Sign in a SuperGrok pool peer. In pooled mode this writes only `$GROK_HOME/supergrok_pool.json` and Secret Service `supergrok-pool:{user_id}` items. It does not touch `auth.json`, even when the account is also the single login. |

To copy the current single login into the pool as a peer, without rewriting `auth.json`:

```bash
grok-oss pool add-current-login
```

To sign out, run `grok-oss logout`. It takes no flags and clears your cached credentials.

### SuperGrok pool

SuperGrok is a paid product. Pooled mode treats every pool account as an equal peer. There is no primary account. Pooled mode is on when `$GROK_HOME/supergrok_pool.json` lists at least one account whose email is not refused and whose secrets load. Single-login mode is on when the pool has no usable account. It works as today: `auth.json` plus Secret Service `supergrok-session:{account}` items, personal and business pins, then console failover.

Pool secrets stay in Secret Service at `supergrok-pool:{user_id}` and `supergrok-pool:{user_id}#refresh_token`. `auth.json` and its Secret Service items stay in place and are never deleted. Switching back to single-login mode loses nothing. In pooled mode the single login is not used for sampling or limits unless its `user_id` is also a pool account.

Sampling in pooled mode uses the first pool account that is not limited as the live key, the other pool accounts in stored order as failover, then the console key last. A pool JWT hops as SuperGrok. A 429 on one pool account skips that account until its reset, then uses it again. When every pool account is limited, grok-oss names the earliest reset and uses console. A real SuperGrok HTTP 402 on a pool account hops like the single login. A client printout of 100% does not skip a pool account. grok-oss limits output is a client printout, not xAI billing truth.

Each pool slot may include optional `plan_label` in `$GROK_HOME/supergrok_pool.json`. Empty, whitespace-only, and absent values are omitted. `/limits` uses that label for the pool heading and the account-tab plan row when that account's token has no plan-name claim. Example fixture:

```json
{
  "email": "user1@example.com",
  "user_id": "fixture-user-1",
  "order": 0,
  "plan_label": "Cursor Ultra"
}
```

`$GROK_HOME/provider_credentials.json` is leftover. Live store is Secret Service. Startup migration runs once in a new binary after install. It never deletes a Secret Service item. It keeps the single login usable. It writes a dated copy of each metadata file it changes (metadata only, never secrets). If Secret Service is down, it leaves the leftover file, warns once, and does not read it as a live store. Production writes do not create `provider_credentials.json`. No grok-home file holds a credential value.

Named tests for pooled login, leftover sweep, and Gate 0 live in [`FORK.md`](../../../../../FORK.md) under Named tests are contracts. Pool usage printout is on [Limits](25-limits.md).

These tests are the contract:

- `pooled_mode_is_on_when_pool_has_a_usable_account`
- `pooled_mode_has_no_primary_account`
- `single_login_mode_unchanged_without_pool`
- `single_login_kept_on_disk_in_pooled_mode`
- `switching_back_to_single_login_loses_nothing`
- `login_pool_writes_only_pool_file_and_pool_secrets`
- `login_pool_of_current_login_account_leaves_auth_json_unchanged`
- `pool_add_current_login_copies_without_touching_auth_json`
- `use_personal_in_pooled_mode_changes_nothing`
- `new_build_reads_current_auth_json_pool_file_and_snapshot`
- `old_reader_still_parses_files_written_by_new_build`
- `migration_runs_once_and_keeps_single_login_usable`
- `migration_never_deletes_a_secret_service_item`
- `leftover_file_entry_already_in_secret_service_is_dropped_at_startup`
- `leftover_file_is_deleted_when_last_entry_is_swept`
- `secret_service_down_keeps_leftover_file_and_does_not_read_it`
- `no_production_write_creates_provider_credentials_json`
- `no_grok_home_file_holds_a_credential_value`

---

## API Key

For CI/CD, automation, or environments without browser access, use an API key from [console.x.ai](https://console.x.ai):

```bash
export XAI_API_KEY="xai-..."
grok-oss
```

Grok OSS uses the API key as a fallback when no session token is active. If you have already signed in interactively, the stored session token takes precedence. To fall back to the API key, run `grok-oss logout` or delete `~/.grok/auth.json`.

You can also store console API keys in the OS secret store. Interactive `grok-oss login --api-key` prompts on a TTY (never pass the secret on the command line). `grok-oss login --list-api-keys` and `/doctor` show fingerprints only, never raw keys.

```toml
# ~/.grok/config.toml
[auth]
# Pin sampling: "oidc" (SuperGrok session first) or "api_key" (console first).
# preferred_method = "api_key"

# Prefer included SuperGrok period limits while that quota still has room.
# Default true on a new or empty Grok home. Explicit false is kept.
auto_use_included_limits = true
```

Session-bus gates live in the same file, under `[bus]`. The operator adds those lines themselves. Never edit `~/.grok/config.toml` from this tree or from a nested agent. Defaults are false.

```toml
[bus]
allow_act = false
allow_approve = false
allow_plan_approve = false
```

`allow_act` gates `grok-oss bus connect` and other act verbs. `allow_approve` gates tool-permission `approve` / `deny` and `press` on a tool-permission control. `allow_plan_approve` gates plan-panel Approve (`touch approve` and `press` on `plan.approve`). `grok-oss bus limits`, `queue-list`, and `controls` are reads. They do not need `allow_act`. `limits` stays a snapshot read and does not need AppView. `grok-oss mcp-serve bus` lists those three as read tools. When the live TUI AppView is bound, `queue-list`, `controls`, and `press` call the live F1 helpers. Live press `effect` is `control_applied` or `none`. Empty live effects report `applied: false`. When AppView is not bound, `queue-list` and `controls` still print a reply from the empty live view. The three `[bus]` gates stay as written. grok-oss limits output is a client printout of **included SuperGrok period limits**, not xAI billing truth. SuperGrok is paid. Never call SuperGrok free. This page does not claim those named tests green. See [Session Bus](28-session-bus.md) and [Limits](25-limits.md).

`[auth] auto_use_included_limits` is a **rank preference**. Grok OSS spends included SuperGrok period limits on a stored personal SuperGrok login first. A Team / Business SuperGrok JWT is not the paying source while that personal login exists (that JWT settles as team postpaid OAuth / Grok Build and can debit the Billing Credits card). Then SuperGrok dollar credits that never expire, then console team prepaid / console API credits. Stay on the SuperGrok session while included SuperGrok period limits still have room. After those included SuperGrok period limits are full (every distinct stored included pool), sampling hops to SuperGrok dollar credits, then to the console API as failover. When SuperGrok dollar credits are known positive, SuperGrok stays primary and the console key is failover. When they are zero or unknown, fail-open keeps SuperGrok primary; the console API key is failover for a real SuperGrok HTTP 402.

Team prepaid / usage series need a Management key plus a team id:

```toml
[endpoints]
management_team_id = "your-team-id"
```

Or set `XAI_MANAGEMENT_TEAM_ID`. Store the Management key with `grok-oss login --management-key` (that key is not the console inference key).

### Included SuperGrok period limits and `/limits`

Type **`/limits`** in the TUI, or click the compact meter on the top status row. Both open the same dismissible popup (Esc closes it). Outside the TUI: `grok-oss limits` or `grok-oss limits --json`.

Meters stay distinct:

| Meter | What it is | What it is not |
|-------|------------|----------------|
| Included SuperGrok period limits | Subscription-included quota for the current SuperGrok billing period (used %) | SuperGrok dollar credits; console team prepaid |
| SuperGrok dollar credits | Prepaid SuperGrok top-up dollars | Included SuperGrok period limits; console team prepaid |
| Console team prepaid | Console API team prepaid wallet remaining | SuperGrok dollar credits; included SuperGrok period limits |
| Team Grok Build / OAuth class | Team invoice settlement for OAuth / Grok Build | Proof that included SuperGrok period limits burned |

grok-oss fetches the console.x.ai Billing Credits card remaining from Management GET `/v1/billing/teams/{team_id}/postpaid/invoice/preview` (GetAmountToPay): `coreInvoice.prepaidCredits.val` minus `coreInvoice.prepaidCreditsUsed.val`. See [Billing Management REST](https://docs.x.ai/developers/rest-api-reference/management/billing) (accessed: 2026-08-22). That remaining is not Management prepaid/balance `total.val` (console team prepaid remaining) and not SuperGrok session `prepaidBalance.val` (SuperGrok dollar credits). JSON `console.billingCreditsCard` is `fetched` with `billingCreditsUsd` when those fields parse, `error` when the Management call failed, and `not_fetched` when grok-oss did not call or the body lacked the pair. grok-oss does not hop sampling from this card. Fail-open printout still must not hop. Real SuperGrok HTTP 402 still hops. A past paste of the Billing Credits dollar is not current remaining. SuperGrok is a paid product.

JSON `console.teamDefaultCreditsUsd` is postpaid preview `defaultCredits`. That amount is not Credits remaining and not the prepaid wallet. JSON `console.teamDefaultCreditsIssuedUsd` is default credits issued on this invoice preview (`coreInvoice.defaultCreditsIssued`) when those cents are in the preview. When they are absent, grok-oss says the issued amount was not in the preview. That line is not the granted share of dashboard Credits remaining. The 30-day dashboard Credits remaining and Credits usage were not in the management bodies this printout parsed. grok-oss does not print a guessed sum of the Billing Credits card, postpaid preview defaultCredits, and the postpaid period total as either dashboard figure. When an inference-key prepaid read returns no cents and a management key plus team id exist, grok-oss also calls Management GET `/v1/billing/teams/{team_id}/prepaid/balance` and prints team prepaid remaining from `total.val`. That prepaid line is not Credits remaining. A successful inference balance is not replaced. If both reads are empty, team prepaid stays unavailable. The prepaid balance is not copied onto the Billing Credits card.

Desired spend order (chrome and rank): spend included SuperGrok period limits on a stored personal SuperGrok login first. A Team / Business SuperGrok JWT is not the paying source while that personal login exists (that JWT settles as team postpaid OAuth / Grok Build and can debit the Billing Credits card). Then SuperGrok dollar credits that never expire, then console team prepaid / console API credits. Remaining included SuperGrok period limits across distinct stored plans are added together. That sum is the real remaining included quota. A unified pool (the same wire pool) counts once. While included SuperGrok period limits still have room, stay on the SuperGrok session. When personal included SuperGrok period limits have room again, grok-oss uses personal SuperGrok, not leftover business credits, unless the Operator pinned console or pinned business. Compact status may paint `SuperGrok period · N%`. A named workspace may paint `SuperGrok period · business · 9%`. Cold chrome is `...%` until a real reading exists. Click that chip to open `/limits`.

Personal SuperGrok and business SuperGrok are distinct identities. Matching `nextReset` is not a shared pool. grok-oss limits JSON is a client printout, not xAI billing truth.

A second SuperGrok plan is visible only after a second `grok-oss login` that stores the Team principal. grok.com's account switcher is a different product. The second login does not wipe the first stored SuperGrok login. `/limits` and `/doctor` list both with role labels and fingerprints only.

Only one `grok-oss` process fetches billing and limits. Other live TUIs read a snapshot under `$GROK_HOME` (`limits_snapshot.json` plus the snapshot lock). Automatic HonorTtl is at most once an hour. `/limits refresh` (ForceRefresh) still fetches even when that snapshot is younger than one hour. There is no extra daemon. Rebuild SIGUSR1 is not this. That signal means fleet relaunch after `grok-oss rebuild`.

A grok-oss limits JSON or compact printout of included 100%, remaining 0, or SuperGrok dollar credits $0 must not mark SuperGrok used up or hop to console so this session cannot self-fix. grok-oss limits is a client printout, not xAI billing truth. Matching `nextReset` is not proof of a shared pool. Operator Usage (grok.com for that workspace) and the console.x.ai Billing page they can see win. Real SuperGrok HTTP 402 after that request failed can still leave SuperGrok. Never invent remaining. Never call any pool used up.

Named commands, same words on TUI `/limits` and CLI `grok-oss limits`: `stay-supergrok`, `use-console`, `use-personal`, `use-business`, `meter included|dollar-credits|console|combined`, `refresh` (ForceRefresh). `use-personal` and `use-business` persist the sidecar `$GROK_HOME/limits_pins.json` field `supergrok_identity`. Personal SuperGrok and business SuperGrok are distinct weekly pools; they do not combine. SuperGrok is a paid product. `use-business` is valid even when business has no included period-limits payload. grok-oss fails loud if no stored Team login exists. A second `grok-oss login` stores the Team principal. Pins live in `$GROK_HOME/limits_pins.json`, a sibling of `exhausted_credits/`. No new `[auth]` keys. Stock `preferred_method = "api_key"` still pins console. `stay-supergrok` hop-back does not require console credits. Fail-open: a client 100% / remaining 0 / SuperGrok dollar credits $0 printout must not mark SuperGrok used up or hop to console. Automatic HonorTtl is at most once an hour. `/limits refresh` (ForceRefresh) still fetches even when that snapshot is younger than one hour.

In pooled mode, `use-console` and `stay-supergrok` keep their meaning. `use-personal` and `use-business` print that pooled mode has no main account and change nothing. `meter` and `refresh` keep their meaning. In single-login mode every pin works as today.

See [Slash Commands → `/limits`](04-slash-commands.md#limits), [Limits](25-limits.md), and [Configuration → Token Economy](05-configuration.md#token-economy).

The small uptime window sits beside the status line. It is not this compact meter, and it does not replace the token chrome. See [Uptime window](04-slash-commands.md#uptime-window).

---

## Machine console API key for host surmount-1

Use a **machine** xAI console API key when grok-oss runs on a remote host such as **surmount-1**. That key spends **console API credits / console team prepaid**. It is not included SuperGrok period limits. It is not SuperGrok dollar credits.

Create the key yourself at [console.x.ai](https://console.x.ai). Label it for host surmount-1 only. This product does not create the key. Never commit the key. Do not put the key in Nix or git. Do not copy a laptop SuperGrok OAuth login (`auth.json` session tokens) onto the guest as the machine identity.

Install the key under that host's grok home. Grok home is `$GROK_HOME` when that variable is set on the host. Otherwise it is `~/.grok` for user grok, typically `/home/grok/.grok`. Typical files on that host:

| Path | What it is |
|------|------------|
| `$GROK_HOME/console.env` | Owner-only (`0600`) file with `XAI_API_KEY=...`. Source it before starting grok-oss. Never commit this file. |
| `$GROK_HOME/config.toml` | Merge `[auth] preferred_method = "api_key"` so sampling uses the console key. This snippet does not contain the key. |

Git and GitHub SSH stay **unconfigured** on surmount-1. Code is edited on the laptop. Commits are GPG-signed on the laptop. The guest must not git push. Do not `git init`, `git remote`, or `ssh-keygen` on the guest for this workflow.

Attach remains **SSH + tmux as user grok**. There is no boot TUI.

The laptop coordinator (L0, **`grok-oss gui`**, crate `surmount-coordinator-gui`) has the action **set remote host console API key**. Paste the key on that laptop (stdin, never argv). It writes staging files under the laptop grok home (`$GROK_HOME/l0-remote-console-key/surmount-1/` when `GROK_HOME` is set, otherwise `~/.grok/l0-remote-console-key/surmount-1/`). You copy those files, or you let L0 print or run `scp` as the existing deploy user. L0 never prints the key. L0 is a laptop coordinator. It is not a website on the mail host :443. It is not pager `/dashboard`. It is not `/running`. Those three must not merge.

```bash
# On the laptop. Paste the key on stdin. Do not put the key on the command line.
surmount-coordinator-gui set-remote-host-console-api-key --host surmount-1
# Optional: print scp as the existing deploy user (still does not print the key)
surmount-coordinator-gui set-remote-host-console-api-key --host surmount-1 --ssh deploy@surmount-1
```

On surmount-1, start grok-oss in tmux as user grok after sourcing `$GROK_HOME/console.env`.

---

## OIDC (Customer SSO)

Authenticate developers through your own Identity Provider (IdP) -- such as Okta, Azure AD, or Auth0 -- instead of grok.com.

### 1. Register a public client in your IdP

- Grant type: Authorization Code with PKCE (Proof Key for Code Exchange)
- Redirect URI: `http://127.0.0.1/callback` -- a loopback address. Grok binds a random port at sign-in time, and most IdPs treat the loopback redirect as port-agnostic per [RFC 8252](https://tools.ietf.org/html/rfc8252).
- No client secret. PKCE replaces it.

### 2. Configure the CLI

Via config file:

```toml
# ~/.grok/config.toml
[grok_com_config.oidc]
issuer = "https://acme.okta.com"
client_id = "0oa1b2c3d4e5f6g7h8i9"
```

Or via environment variables:

```bash
export GROK_OIDC_ISSUER="https://acme.okta.com"
export GROK_OIDC_CLIENT_ID="0oa1b2c3d4e5f6g7h8i9"
```

You can also override the API endpoint to point at your own proxy:

```bash
export GROK_CLI_CHAT_PROXY_BASE_URL="https://grok-proxy.acme.com/v1"
```

### 3. Run `grok-oss`

The CLI discovers endpoints via `{issuer}/.well-known/openid-configuration`, opens the IdP login page, and stores tokens in `~/.grok/auth.json`. Tokens auto-refresh silently via the stored `refresh_token`.

### Optional fields

| Field | Default | Notes |
|-------|---------|-------|
| `scopes` | `["openid", "profile", "email", "offline_access", "api:access"]` | `offline_access` enables silent token refresh |
| `audience` | None | Required by some IdPs (e.g., Auth0) |

---

## External Auth Provider

When browser-based login isn't possible -- for example, on sandboxed VMs, CI runners, or air-gapped networks -- delegate authentication to an external binary or script.

### How It Works

```
+--------------+     sh -c     +------------------------+
|     Grok     |-------------->|  your auth binary      |
|              |               |                        |
|  reads       |<-- stdout ----|  prints token          |
|  auth.json   |               |                        |
|              |   (stderr)    |  prints status/URLs    |--> surfaced to user
+--------------+               +------------------------+
```

1. Grok runs your command via `sh -c "<command>"`
2. Your binary runs whatever auth flow it needs (SSO, device code, certificate exchange)
3. **stderr** carries human-readable output, such as login URLs and status messages. Grok reads stderr and surfaces it to the user; in the TUI, it turns the first `https://` URL into a clickable sign-in link.
4. **stdout** is captured by Grok and saved as the access token
5. Exit 0 = success; exit non-zero = Grok falls back to interactive login

### The stdout / stderr Contract

| Stream | What to print | Who sees it |
|--------|---------------|-------------|
| **stdout** | The token -- nothing else | Grok (parsed and stored in auth.json) |
| **stderr** | Login URLs, status messages, errors | The user (Grok reads stderr and shows the sign-in URL as a clickable link in the TUI) |

**Do not print anything to stdout except the token.** No progress messages, no debug output. Grok reads stdout, trims surrounding whitespace, and parses the result as a token.

### stdout Token Format

**Bare string** -- just the raw token:

```
eyJhbGciOiJSUzI1NiIs...
```

**JSON** -- with optional refresh token, expiry, and issuer:

```json
{"access_token": "eyJhbGciOi...", "refresh_token": "ref-tok", "expires_in": 3600, "issuer": "https://idp.example.com"}
```

Use JSON if your tokens expire and you want Grok to automatically re-run the binary before expiry.

JSON fields:

| Field | Required | Meaning |
|-------|----------|---------|
| `access_token` | yes | Bearer token Grok sends to the xAI API |
| `refresh_token` | no | Stored for reference. Grok refreshes by re-running your binary, not with an OAuth refresh grant |
| `expires_in` | no | Token lifetime in seconds; enables proactive refresh before expiry |
| `issuer` | no | Identifies the token's issuer |

### Configuration

Via config file:

```toml
# ~/.grok/config.toml
[auth]
auth_provider_command = "/usr/local/bin/my-auth-provider"
auth_provider_label = "Acme Corp"   # optional -- customizes the TUI login button
auth_token_ttl = 3600               # optional -- token lifetime in seconds
```

Or via environment variables:

```bash
export GROK_AUTH_PROVIDER_COMMAND="/usr/local/bin/my-auth-provider"
export GROK_AUTH_PROVIDER_LABEL="Acme Corp"
export GROK_AUTH_TOKEN_TTL=3600
```

### Token Refresh

Grok runs your binary on two different contracts, and `GROK_AUTH_EXPIRED` is how
it tells them apart. Each run fully replaces the stored credential, so emit the
same JSON fields (such as `issuer`) on every invocation, including refreshes.

- **`GROK_AUTH_EXPIRED=1` — a headless refresh.** Grok is re-minting over a
  credential it already holds: a near-expiry rotation, or a token the server
  rejected. Nobody is watching. stdin is closed, your stderr is swallowed, and
  the binary is given a few seconds before it is killed. Mint silently or exit
  non-zero — never block.
- **Unset — a sign-in.** `grok-oss login`, the sign-in screen, or the escalation
  Grok performs when a headless run couldn't mint. A user is waiting, your
  stderr reaches them, and you have 300 seconds — enough for a browser round
  trip or a device code.

```bash
#!/bin/sh
if [ "$GROK_AUTH_EXPIRED" = "1" ]; then
    # Headless: silent refresh only. Declining is the fast, correct answer
    # when your SSO session has lapsed and only the user can renew it.
    echo "Refreshing token..." >&2
    TOKEN=$(my-company-auth --refresh --silent) || exit 1
else
    echo "Authenticating via Acme Corp SSO..." >&2
    TOKEN=$(my-company-auth --login --interactive)
fi

if [ -z "$TOKEN" ]; then
    echo "Authentication failed" >&2
    exit 1
fi

echo "{\"access_token\": \"$TOKEN\", \"expires_in\": 3600}"
```

When the headless run can't produce a token, Grok stops treating the stored
credential as usable and starts the sign-in flow instead — the same one you get
on a machine that has never signed in, with your binary's stderr shown, so a
device-code URL or a browser prompt reaches you. Exiting promptly on
`GROK_AUTH_EXPIRED=1` is what makes that handover fast; a binary that blocks
instead makes you wait out the refresh timeout on every start. Mid-session, the
turn fails with a re-auth prompt and `/login` re-runs the binary interactively.

One case stays ambiguous, and only in **leader mode** (`--leader`, or
`[cli] use_leader = true`; off by default): with no credential at all, the
leader makes one extra attempt in the background just after startup, and that
run has the variable unset, like a sign-in. A binary that mints without help
(service account, keytab, mounted token) succeeds there and the session heals
itself. One that must prompt just sits, up to the 300s sign-in ceiling —
nothing waits on it, the sign-in screen is already up, and that run's stderr
goes to `~/.grok/leader.log` rather than to you.

### Environment Variables

| Variable | Description |
|----------|-------------|
| `GROK_AUTH_PROVIDER_COMMAND` | Path to your auth binary |
| `GROK_AUTH_PROVIDER_LABEL` | Display name on the TUI login screen (e.g., "Acme Corp") |
| `GROK_AUTH_TOKEN_TTL` | Token lifetime in seconds (for bare-string tokens without `expires_in`) |
| `GROK_AUTH_EXPIRED` | Set to `1` on a headless refresh: don't prompt, and don't hand back a cached token. Unset on a sign-in, where a user is attached |
| `GROK_AUTH_EARLY_INVALIDATION_SECS` | Seconds before expiry to proactively refresh (default: 300) |

---

## Device Code Flow

For headless environments (SSH sessions, Docker containers, remote VMs) where no browser is available locally:

```bash
grok-oss login --device-auth    # or: grok-oss login --device-code
```

This prints a URL and code to the terminal. Open the URL on any device, enter the code, and complete authentication. Grok polls until the login is confirmed.

You can also implement the device-code flow through an [External Auth Provider](#external-auth-provider) for full control.

---

## Automatic Credential Refresh

Grok automatically refreshes expired credentials:

- **Before expiry:** If your auth provider returned `expires_in` (JSON output) or you set `auth_token_ttl`, Grok re-runs the auth binary ~5 minutes before expiry.
- **On auth error:** If the server returns 401 Unauthorized, Grok refreshes the credentials and retries the request.
- **OIDC:** If a `refresh_token` is available, Grok silently refreshes via your IdP without re-opening the browser.

Tune the refresh buffer:

```bash
# Refresh 5 minutes before expiry (default)
export GROK_AUTH_EARLY_INVALIDATION_SECS=300

# Disable the proactive buffer: refresh at expiry or on a 401 (set to 0)
export GROK_AUTH_EARLY_INVALIDATION_SECS=0
```

---

## Hot Reload

Grok picks up changes to `~/.grok/auth.json` automatically. If you update credentials externally (for example, with a script that writes new tokens), Grok uses the new credentials on the next API call without a restart.

---

## Auth Precedence

Grok resolves credentials for each request in this order, highest to lowest:

1. **Per-model `api_key` or `env_key`** -- set under `[model.<name>]` in `config.toml`. Wins whenever present.
2. **Active session token** -- obtained through browser, OIDC/OAuth2, or external-provider login and stored in `~/.grok/auth.json`.
3. **`XAI_API_KEY`** -- fallback when no session token is active.

When more than one login flow is configured, Grok populates the session token from the first available source, highest to lowest:

1. **External auth provider** (`auth_provider_command`)
2. **Enterprise OIDC** -- when OIDC is configured, through `[grok_com_config.oidc]` in `config.toml` or the `GROK_OIDC_ISSUER` and `GROK_OIDC_CLIENT_ID` environment variables
3. **SpaceXAI OAuth2 browser login** -- the default

During a session, the active method handles all mid-session refreshes.

---

## Grove Git credentials (not this page's `grok-oss login`)


**`~/.grok/auth.json` is never read for Git.** `grok-oss login` does not create a Git credential and `grok-oss logout` does not revoke one; the daemon builds its own credential cell from `auth_mode` in Grove config. Those credentials are managed with `grove status` and `grove reload-credentials` -- see [grok clone](27-grok-clone.md#authentication) for the failure classes and their next steps.

---

## Related settings

Coding-data sharing — **Coding data, retention, and training** in Settings,
which `/privacy` opens — does not change these config knobs:

| Setting | How to set it |
|---------|---------------|
| `[features] telemetry` | `config.toml` or `GROK_TELEMETRY_ENABLED` |
| `[telemetry] trace_upload` | `config.toml` or `GROK_TELEMETRY_TRACE_UPLOAD` |
| External OpenTelemetry | `GROK_EXTERNAL_OTEL` / `[telemetry] otel_*`. See [Monitoring Usage](24-monitoring-usage.md). |

On team accounts, only a team admin can change coding-data sharing.
Team admins can also enable or disable Zero Data Retention (ZDR) for their team.
See [How to enable ZDR](https://docs.x.ai/developers/faq/security#how-to-enable-zdr).
When ZDR is on, coding-data sharing cannot be changed at all — the settings
row shows `ZDR` in place of the value. ZDR does not turn off external OTEL
or `user.email` — see [ZDR and this stream](24-monitoring-usage.md#zdr-and-this-stream).

See [Monitoring Usage](24-monitoring-usage.md#related-settings) and [Configuration](05-configuration.md#telemetry).

---

## Troubleshooting

### Debug logging

Set `RUST_LOG` to control the verbosity of the file log and headless stderr output. (The TUI's on-screen tracing pane uses a fixed filter and ignores `RUST_LOG`.) In the TUI, file logging defaults to `DEBUG`; in headless mode (`-p`), `RUST_LOG` defaults to `off` so only the answer is printed — set `RUST_LOG=error` (or broader) to see logs on stderr.

In the TUI, set `GROK_LOG_FILE` to an absolute path to write logs to that file:

```bash
GROK_LOG_FILE=/tmp/grok.log RUST_LOG=debug grok-oss
tail -f /tmp/grok.log
```

`GROK_LOG_FILE` is treated as a literal file path. A relative value such as `1` writes a file named `1` in the current directory.

In headless mode, logs go to stderr. Redirect them to a file:

```bash
RUST_LOG=debug grok-oss -p "hello" 2> /tmp/grok.log
```

### Common log messages

| Log message | What it means |
|-------------|---------------|
| `auth: running external auth provider (headless refresh)` / `(interactive login)` | Grok is running your binary, and on which contract |
| `auth: external auth provider returned fresh token` | Grok parsed and stored the token |
| `auth: external auth provider failed` | Binary exited non-zero or stdout was empty |
| `auth: external auth provider timed out (likely needs interactive auth), killing` | Binary did not exit before the timeout and was killed |
| `auth: failed to start external auth provider` | Command could not be spawned (binary not found) |

### Common fixes

- **"Authentication failed"** -- Run `grok-oss logout` to clear cached credentials, then `grok-oss login` to sign in again.
- **Token expires too quickly** -- Set `auth_token_ttl` or return `expires_in` in your auth provider's JSON output.
- **OIDC redirect fails** -- Ensure your IdP allows loopback redirect URIs (`http://127.0.0.1/callback`).
- **External auth provider not found** -- Check that the `auth_provider_command` path is correct and the binary is executable.
