# Agent rules for Surmount Grok OSS

This file is standing law for this repository. Keep it short. Detail lives in [`FORK.md`](FORK.md). Open residual lives in [`RESIDUAL.md`](RESIDUAL.md). GitHub tracking lives in [`docs/github-tracking.md`](docs/github-tracking.md). Git-flow lives in [`docs/git-workflow.md`](docs/git-workflow.md). Host process law still lives in `~/.grok/AGENTS.md`. Do not copy that host file into this file. When a process miss happens, improve the standing rule so the next session cannot repeat it. Do not add a diary of the miss.

## Contents

- [Git](#git)
- [Tests](#tests)
- [Agent depth](#agent-depth)
- [Builder](#builder)
- [Product](#product)
- [Reports and homes](#reports-and-homes)
- [Estimate then reconcile](#estimate-then-reconcile)
- [Priority](#priority)

## Git

Never run `git commit`. Commits are human-only on a real TTY and must be GPG-signed. Never bypass GPG (`commit.gpgsign=false`, `--no-gpg-sign`, a fake `gpg.program`, or hook disables). Never run `git add` or stage unless the Operator asked. Leave the index alone. Do not push unless the Operator asked to push.

## Tests

Named tests are contracts. Do not fit tests to code. Observe red, then change the product so the same test passes. Do not rewrite a failing assert to match the code. Every Operator-facing status names the current named-fail count from the of-record `just check-remote`, and why each remaining named test failed (quoted assert or hang). Hung named tests (SLOW then TERM, unbounded waiter) take highest prejudice among remaining fails: they occupy the last nextest slot for hundreds of seconds. Dual-pin: [`FORK.md`](FORK.md) § *Named tests are contracts*.

## Agent depth

Always parallelize with separate L2 coordinators. One L2 per remaining failing named test. Extract a shared file into new files so those L2s start together.

L0 is the laptop coordinator. The crate name is `surmount-coordinator-gui`. L0 queues prompts and is not a nested agent. The call name `grok-oss gui` is informative. L1 is the main session, where the agent talks to the Operator. The word coordinator means L2 only. The Operator can still prompt an L2 they are watching. The word specialist means L3 only. An L3 does not spawn. There is no L4. An attached client is not a layer. Default: L1 spawns an L2, and that L2 spawns and manages L3s. Do not keep implement work on L1. Specification 0016, through clause 6.6, lives in [`FORK.md`](FORK.md) § *Hierarchical subagents (specification 0016)*. This file is the pointer. It does not copy that contract.

The Hierarchical fast path on L1 is four acts: one already-named command, one already-named file read, the asked-for short report, and one already-named one-line edit. "Just a quick look" is not that path. The fast path does not appear in the task description given to an L2. Nested sampling figures in FORK are informative. They are not a cap. A finished nested agent is a same-turn next action. Silence after a finish looks like a stall.

L1 fire-and-return: a live nested L2 must not occupy this session as a long blocking wait. Snapshot (`timeout_ms` 0) is allowed. Report, keep going, spawn the next disjoint L2 when the plan allows it. Completion is a notification. A one-hour join that leaves the Operator staring at an idle L1 is forbidden. Dual-pin: [`FORK.md`](FORK.md) § *Hierarchical subagents (specification 0016)* item *L1 fire-and-return spawn*.

Speaker labels are Operator and Agent. Nested agents are L1, L2, and L3. Do not use kinship words for a layer. Do not compare layers to operating system process trees. Files that pass work between layers are reports under `~/.agents/reports/` on the host, not in this repository.

### Nested explore and implement start after Approve

Jumping the gun is spawning nested research during plan write and present. While `plan_mode_active` is writing or presenting, nested explore and implement jobs are not started. Nested research and implement start after Approve. L1 writes `plan.md` from Operator evidence, presents, and waits for Approve. The plan skill, the hierarchical skill, and this file say that same thing. A sentence that tells L1 to spawn explores during `/plan` is the miss. The Hierarchical fast path stays (one already-named command, one already-named file read, the asked-for report, one already-named one-line edit). Dual-pin: [`FORK.md`](FORK.md) same heading; host `~/.grok/AGENTS.md` same heading.

## Builder

Do not run cargo, rustc, clippy, or `cargo test` on this laptop. Agents may run `just check-remote` one at a time. `just test-remote` is Operator-owned. After a product change, one runner owns `just check-remote` then `just install`. Do not restart a live remote compile at five minutes.

## Product

The product CLI is `grok-oss`. Start `grok-oss`, not bare `grok`.

SuperGrok is a paid product. Never call SuperGrok free. Name which meter you mean: included SuperGrok period limits, SuperGrok dollar credits, or console team prepaid / console API credits.

### Bump the parent crate

When a workspace pin cannot move because another crate exact-pins an older version, bump that parent to the latest crates.io release, including majors. Do not treat "we do not own that crate" as a stop when a newer parent exists. Operator 2026-12-01: crypto-common latest is 0.2.2. Leaving generic-array on 0.14.7 because crypto-common 0.1.7 exact-pins it was lazy. Dual-pin: [`FORK.md`](FORK.md) § *Packaging and build*.

### An Unchanged exact-pin row is not Operator preference

A `cargo update --aggressive` Unchanged row that exists because another crate exact-pins an older version is cargo's resolver. It is not Operator leftover policy and not a grok-oss workspace pin. Do not report that row as how we pin, or as what the Operator wants. Name the parent crate and the quoted req. If a newer parent exists on crates.io, bump that parent including majors. If no newer parent exists, say that. Do not treat "no newer parent" as "the Operator wants the exact pin." Taking the available version then needs a patch, a fork, or waiting; those are product choices, not a silent leave-it. This does not weaken § *Bump the parent crate*. Dual-pin: [`FORK.md`](FORK.md) § *Packaging and build*; host `~/.grok/AGENTS.md` same heading.

### Never copy a crates.io crate tree to loosen a parent pin

Never copy a crates.io crate tree into `patches/`, `third_party/`, or this git working tree to loosen a parent exact-pin. Use git `[patch.crates-io]` like syntect, or a one-line `.patch` applied by Nix/helper without committing upstream `src/`. Operator 2026-12-03: the axum-0.8.9 and crypto-common-0.1.7 dumps are unacceptable. Dual-pin: [`FORK.md`](FORK.md) § *Packaging and build*; host `~/.grok/AGENTS.md` same heading.

### Warnings are work

Never leave a compiler, clippy, rustc, cargo, or quality warning unaddressed. A warning the Operator pasted is a product miss. Do not park it, drop an unused pin without bumping the parent that made it unused, or wait for a later mop. Dual-pin: [`FORK.md`](FORK.md) § *Packaging and build*; host `~/.grok/AGENTS.md` same heading.

### Already-open L1 sibling IPC re-auth

Rebuilt grok-oss retry logic and IPC auth work. SuperGrok is a paid product. Never tell the Operator to /login. Login success in one grok-oss process live-publishes IPC `{authorized, permission_mode}` on `$GROK_HOME/authorize_ask.sock`. That document never carries tokens. Already-open L1 contexts reload credentials from the shared store, resend the waiting prompt, and must not paint `Run /login to re-authenticate, then resend your message.` Inherit-on-startup of a new session is not that path. One expiry must not paint Authentication required / Run /login twice. A waiting L1 HTTP 401 retries with the live login JWT. Named tests and detail: [`FORK.md`](FORK.md) same heading.

### Revise was returned as Approve

The Operator clicked Revise. `exit_plan_mode` returned `The user approved the plan. Implement the plan in plan.md.` That sentence was not the click. Do not spawn implementers on that sentence when the Operator says the click was Revise. The product must return the CTA that was clicked. The planning prompt must use the same input as the L1 composer. The L1 composer works. A second planning text input is the bug. Issue 260. The 12:07 screenshots are old and are not the spec.

A tool return of Approve is Approve unless the Operator says the click was Revise. Stale review comments on an Approve return do not convert it to Revise. The product must not attach a prior Revise's comment as this Approve's review comments. Inverse of Issue 260. Issue 274. Dual-pin: host `~/.grok/AGENTS.md` same heading.

### Nested L2 inherit and Authentication required nag

Nested 401 `reason=no auth context` while the L1 session still talks does not paint Authentication required / Run /login. SuperGrok is a paid product. Never tell the Operator to /login. Named tests and detail: [`FORK.md`](FORK.md) same heading.

### File lock

Operator-facing language for any exclusive Unix lock (login auth file, named-test wait at `/tmp/grok-oss-builder.lock`, and the same class) is **file lock**. Do not say **builder lock**. Example title: "Wait for the file lock, then run the pager hierarchy tests". Never write the bare word flock in titles, spawn descriptions, reports, residual, plans, user-guide, comments humans read, or the PR description. Put this in every L2 and L3 spawn instruction. Nextest names the Operator pastes must say file_lock / file lock. The flock command and libc `flock(2)` identifiers may stay in shell commands and code, with a short comment that this is the file lock. Dual-pin: [`FORK.md`](FORK.md) and host `~/.grok/AGENTS.md` same headings.

### A direct instruction is work

When the Operator names what to call something, that is the name. Do not reinterpret as chat-only. Do not keep the old identifier as a weaker subset. Do not spend the turn only on tools with no reply. Refusing a direct instruction is unacceptable. Anger about that refusal is a same-turn pin-and-fix. Dual-pin: [`FORK.md`](FORK.md) and host `~/.grok/AGENTS.md` same headings.

## Reports and homes

Reports live under `~/.agents/reports/` on this machine. They are not part of the git tree. Do not invent `docs/issues/` or `docs/dev/bugs/` as a reports home. Do not create project `.agents/reports/` or project-root `.grok/` for reports. Live plans live under `~/.agents/plans/`. This file and [`FORK.md`](FORK.md) stay short standing law. Do not append session reports here.

## Estimate then reconcile

Call the `token_report` tool for estimate versus actual wall and nested tokens, per job and rolled up. Do not hand-write those markdown tables. Formats are human-readable table and TOON. Pass session_ids and optional job_ulid. The tool calls L2-B live counters and `model_call_cost_for_sessions`. Cost is input plus output. Cached tokens are already inside input. Reasoning tokens are already inside output. Dual-pin: host `~/.grok/AGENTS.md` § *Comprehensive estimate and reconcile*.

## Priority

Code and tests matter more than docs. Docs matter more than git ceremony. Do not invent long essays or git nags in this file.
