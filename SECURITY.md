# Security Policy

## Upstream / product vulnerabilities

For issues that likely affect **upstream Grok Build** as published by xAI, report
via the HackerOne program listed by xAI when available:

https://hackerone.com/x

Do **not** open public GitHub issues for security reports.

## Grok OSS (this fork)

For **fork-only** concerns (packaging, branding scripts, Surmount-only features
such as OpenRouter wiring as maintained here), contact Surmount maintainers
privately:

- Email: **security@surmount.systems**

Please include steps to reproduce, affected version / commit, and impact.
Do not file public issues for unfixed vulnerabilities.

## Crate supply chain (2026-11-30 wave)

This section records supply-chain judgment for the comprehensive crates.io
update wave. crates.io is treated as potentially adversarial. Stars, owners,
yanked flags, and Trusted Publishing data below were taken from pages opened
on 2026-11-30. Staying on old and unmaintained crates is the larger risk this
wave accepts. This wave does not add `cargo-audit --ignore`. This wave does
not vendor a path copy of a crate. This wave uses the public crates.io
sparse index. The expired 0-day menhera block in `.cargo/config.toml` was
deleted. No 7-day `replace-with` was added.

crates.io HTML crate pages are a JavaScript shell. Numbers come from the
crates.io JSON API for the same crate (`/api/v1/crates/<name>` and
`/owners`), plus GitHub or Codeberg for star counts. A crates.io index
checksum is the SHA-256 of that version's crate tarball. That checksum is
not a publisher signature. Publisher provenance on crates.io is Trusted
Publishing (`trustpub_data` on the version) when it is present. No separate
minisign or sigstore crate-signature field appeared on the version JSON for
the crates below.

### tesseract-rs 0.6.0 (in-memory TUI OCR, 2026-12-02)

[tesseract-rs](https://crates.io/crates/tesseract-rs) (accessed: 2026-12-02)
newest 0.6.0, published 2026-12-01T19:45:20Z, rustc 1.88. Owner
`cafercangundogdu` (Cafer Can Gündoğdu). GitHub
[cafercangundogdu/tesseract-rs](https://github.com/cafercangundogdu/tesseract-rs)
(accessed: 2026-12-02). Feature `build-tesseract` aliases
`["bundled","download"]`. `embed-tessdata` still exists. Feature
`use-system-tesseract` is not enabled. Workspace pin is
`tesseract-rs = { version = "0.6.0", features = ["build-tesseract",
"embed-tessdata"] }`. English tessdata only
(`TESSERACT_EMBED_LANGUAGES=eng`). The `download` feature pulls
reqwest and sha2 to verify source and traineddata fetches. Nix compiles
bundled Leptonica 1.87.0 and Tesseract 5.5.5 from fixed-output
`fetchFromGitHub` (`sha256-d67gxWmWN3WfSPuHrjpC+emLyQswJbKV7gzm7D4bpI0=`
and `sha256-eK+BDUcwEay7Irev35Byl3YdDuGoYbyRHTe3hulT0H8=`) plus
`eng.traineddata` from tessdata 4.1.0
(`sha256-2qDJfWUcGfujsl6BMXzWl+mQjIIICQyUw5BTgcI/wEc=`). The Nix
sandbox does not fetch those at compile time. This wave does not vendor
a path copy under `third_party/`. This wave does not add
`cargo-audit --ignore`. menhera-cooldown still applies; Operator TTY
owns `cargo update -p tesseract-rs`. The lock still names 0.5.2
(checksum `cfc8c270d7317f9687dc3891a4136d34b82bd4c2d26264960bde703c3d1193e8`)
until that update. Semver `^0.5.1` is why aggressive stayed on 0.5.2.
This repo `.cargo/config.toml` has no menhera `replace-with`; the
expired 0-day block was deleted. 0.6.0 is about one day old on a 0-day
index, so this wave pins 0.6.0 rather than leaving 0.6.0 leftover.

### Parent patches for Unchanged lock rows (2026-12-03)

Waiting is not a product choice. There is no public git rev of advertised
axum 0.8.9 whose matchit req includes 0.8.6, and no public git rev of
advertised crypto-common 0.1.7 whose generic-array req includes 0.14.9.
Do not copy those crate trees into this working tree. One-line
`patches/*.toml.patch` files of Cargo.toml only wait for an Operator-owned
git fork. Until that remote exists, cargo resolves crates.io matchit 0.8.4
and generic-array 0.14.7. sse-stream 0.3.0 stays leftover as a git patch of
rmcp, not a path copy of `patches/rmcp-3.12.1/`. Do not add unused workspace
pins for matchit, generic-array, or sse-stream. Do not spoof child versions.

| Child lock today | Available | Public parent rev (accessed: 2026-12-03) |
|------------------|-----------|------------------------------------------|
| generic-array 0.14.7 | 0.14.9 on the 0.14 line (1.4.5 overall) | None. Tag [crypto-common-v0.1.7](https://github.com/RustCrypto/traits/blob/crypto-common-v0.1.7/crypto-common/Cargo.toml) keeps `generic-array = { version = "=0.14.7", features = ["more_lengths"] }`. [crypto-common 0.2.2](https://crates.io/crates/crypto-common/0.2.2) uses hybrid-array. See [crypto-common 0.1.7](https://crates.io/crates/crypto-common/0.1.7/dependencies). |
| matchit 0.8.4 | 0.8.6 on the 0.8 line; max 0.9.2 | None on advertised 0.8.9. Tag [axum-v0.8.9](https://github.com/tokio-rs/axum/blob/axum-v0.8.9/axum/Cargo.toml) keeps `matchit = "=0.8.4"`. Closed [PR 3568](https://github.com/tokio-rs/axum/pull/3568) commit `353f7466d1e6f95869ad6e65733c93f8a2b5a246` sets `matchit = "0.8.6"` but advertises axum 0.8.7. GitHub axum main still advertises 0.8.9 and pins `matchit = "=0.9.2"`, which does not include 0.8.6. See [axum 0.8.9](https://crates.io/crates/axum/0.8.9/dependencies). |
| sse-stream 0.2.6 | 0.3.0 | Leftover. crates.io [rmcp 3.12.1](https://crates.io/crates/rmcp/3.12.1/dependencies) optional-pins `sse-stream = "0.2.4"` (`^0.2.4`). [rust-sdk main](https://github.com/modelcontextprotocol/rust-sdk/blob/main/crates/rmcp/Cargo.toml) still has `sse-stream = { version = "0.2.4", optional = true }`. Do not copy `patches/rmcp-3.12.1/`. Git `[patch.crates-io]` rmcp after an Operator-owned one-line fork. `xai-grok-mcp` already pins `sse-stream = "0.3.0"`. |

Workspace hmac/sha1/sha2 stay `"0.13.0"` / `"0.11.0"` / `"0.11.3"`.
Transitive hmac 0.12, sha1 0.10, and sha2 0.10 stay from parents that
are already at crates.io max.

### Audit rows

#### bincode via syntect ([RUSTSEC-2025-0141](https://rustsec.org/advisories/RUSTSEC-2025-0141), accessed: 2026-11-30)

[bincode](https://crates.io/crates/bincode) (accessed: 2026-11-30) newest
3.0.0, 395,493,614 downloads, 88,037,039 recent, last crates.io update
2025-12-16. Owner `ghost_3672` (Zoey Riordan). GitHub
[bincode-org/bincode](https://github.com/bincode-org/bincode) 3,060 stars,
archived, last push 2025-08-15. Latest version has an index checksum and no
Trusted Publishing. Yanked sample includes 1.3.0 and several 1.0.0-alpha
builds. The advisory is INFO Unmaintained: the team ceased development after
a doxxing and harassment incident, and considers 1.3.3 a complete 1.x.
Discrepancy: crates.io newest is 3.0.0, published the same day the advisory
was reported, while the advisory still points at 1.3.3 as complete.

[syntect](https://crates.io/crates/syntect) (accessed: 2026-11-30) newest
5.3.0, 45,279,234 downloads, last crates.io update 2025-09-27. Owners
include Tristan Hume, Robin Stocker, Martin Nordholts, and Keith Hall.
GitHub [trishume/syntect](https://github.com/trishume/syntect) 2,470 stars,
not archived, last push 2026-10-31. crates.io syntect 5.3.0 still depends
on optional `bincode ^1.0` (feature `dump-create`) and optional
`yaml-rust ^0.4.5` (feature `yaml-load`). This tree now pins syntect to
official git rev `1932e0ebb201b78a4e0f3afb31ca453246a3ce37` (syntect
[PR #602](https://github.com/trishume/syntect/pull/602), accessed:
2026-11-30). That rev is still crate version 5.3.0. yaml-load there is
crate yaml-rust2 0.10.4 via a package rename, not yaml-rust 0.4.5. Git
syntect still uses optional `bincode` 1.3 for dump-load and dump-create.
A syntect git pin therefore does not drop the bincode parent. Operator
TTY still owns `cargo update -p syntect` before claiming the yaml-rust
lock row is gone. Owned product `.rs` does not import or call `bincode`.
Comments that name a legacy on-disk format historically associated with
bincode document detection of an old file. The live codebase-graph cache
is custom magic `SGIX`. Do not silently change an on-disk dump format.
Advisory replacements for code we own are
[postcard](https://crates.io/crates/postcard) (accessed: 2026-11-30; newest
2.0.0-rc.2, max stable 1.2.0, 105,954,357 downloads, owner James Munns,
1,568 GitHub stars, no Trusted Publishing on latest) and
[wincode](https://crates.io/crates/wincode) (accessed: 2026-11-30; newest
0.6.3, 9,098,895 downloads, owner `anza-team`, Trusted Publishing from
GitHub `anza-xyz/wincode`, 240 GitHub stars). Remaining parent until
syntect stops depending on bincode: bincode 1.x through syntect dumps.
No ignore. No vendor.

#### chrono to jiff ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543), accessed: 2026-11-30)

The advisory is INFO Unmaintained for every chrono version. Recommended
alternatives are jiff and time. This wave takes jiff.

[chrono](https://crates.io/crates/chrono) (accessed: 2026-11-30) newest
0.4.45, 1,038,339,991 downloads, last crates.io update 2026-06-04. Owners
Kang Seonghoon and Chronotope Release Manager. GitHub
[chronotope/chrono](https://github.com/chronotope/chrono) 4,017 stars, not
archived, last push 2026-09-07. Issue
[chronotope/chrono#1768](https://github.com/chronotope/chrono/issues/1768)
("Soft-deprecating chrono and chrono-tz") is closed as of 2026-11-17.
Discrepancy: the GitHub repository is not archived and still received a
2026-09-07 push, while RustSec marks every version unmaintained. Latest
version has an index checksum and no Trusted Publishing. Yanked sample
includes 0.4.36 and 0.4.14.

[jiff](https://crates.io/crates/jiff) (accessed: 2026-12-02) newest 1.1.0,
published 2026-12-02T00:48:06Z. Owner Andrew Gallant (`BurntSushi`). GitHub
[BurntSushi/jiff](https://github.com/BurntSushi/jiff). crates.io marks the crate
`trustpub_only`. Workspace pin is `jiff = { version = "1.1.0", features =
["serde"] }`. The lock already named 1.1.0 because `^1.0.3` includes it.
Yanked: 0.2.36. The 2026-11-30 1.0.3 Trusted Publishing row (GitHub
`BurntSushi/jiff`, run 45388463655, sha
`6251312ca1ccb078f53896e11847cd9a5decae93`) is the prior pin, not a
reason to stay on 1.0.3.

[time](https://crates.io/crates/time) (accessed: 2026-11-30) newest 0.3.55,
1,136,907,452 downloads, last crates.io update 2026-08-01. Owner Jacob
Pratt. GitHub [time-rs/time](https://github.com/time-rs/time) 1,422 stars,
not archived. `trustpub_only` with Trusted Publishing from GitHub
`time-rs/time`. The advisory lists time. This wave does not switch to time.
Workspace `time = "0.3"` stays for `xai-grok-update`. That pin is not the
chrono rewrite destination.

There is no patched chrono version. A `cargo update` of chrono does not
clear [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543)
(accessed: 2026-11-30). The living reason to move is 0543, not the older
[RUSTSEC-2020-0159](https://rustsec.org/advisories/RUSTSEC-2020-0159)
(accessed: 2026-11-30) `localtime_r` segfault. That older row is patched
`>=0.4.20`. Lock chrono 0.4.45 is already in that patched range.

jiff 1.1.0 is the workspace pin this wave. The lock can keep jiff 0.2.46
and 1.1.0 until parents drop 0.2. Older jiff 0.2.38 and 0.2.37 still show
`published_by` BurntSushi. That is a publish-path change, not a different
crate owner. [rustsec.org/packages/jiff.html](https://rustsec.org/packages/jiff.html)
(accessed: 2026-11-30) returned 404. That is no advisory page that turn,
not a proof that none will exist later.

#### humantime ([RUSTSEC-2026-0542](https://rustsec.org/advisories/RUSTSEC-2026-0542), accessed: 2026-11-30)

The advisory is INFO Unmaintained because humantime wraps chrono. All
versions are affected. There is no patched line. The advisory body says
humantime is unmaintained because chrono is unmaintained and humantime
wraps chrono. Same report URL as chrono:
[chronotope/chrono#1768](https://github.com/chronotope/chrono/issues/1768)
(accessed: 2026-11-30). Withdrawn
[RUSTSEC-2025-0014](https://rustsec.org/advisories/RUSTSEC-2025-0014)
(accessed: 2026-11-30) is not this 2026 notice. That older row was
withdrawn after maintenance moved to chronotope and 2.2.0 shipped.

[humantime](https://crates.io/crates/humantime) (accessed: 2026-11-30)
newest 2.4.0, 510,028,247 downloads, last crates.io update 2026-07-02.
Owners Paul Colomiets and Dirkjan Ochtman. GitHub
[chronotope/humantime](https://github.com/chronotope/humantime) 402 stars,
archived, last push 2026-10-07. Latest version has an index checksum and no
Trusted Publishing. No yanked versions on the crate record. This wave
replaces humantime-serde with jiff in code we own. Transitive humantime
through other parents is leftover, not an ignore.

#### paste via tikv-jemalloc-ctl ([RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436), accessed: 2026-11-30)

The advisory is INFO Unmaintained. dtolnay archived paste. No patched
versions. Advisory alternative: pastey. This wave does not `[patch]` paste
onto pastey.

[paste](https://crates.io/crates/paste) (accessed: 2026-11-30) newest
1.0.15, 641,974,163 downloads, last crates.io update 2024-05-07. Owner
David Tolnay. GitHub [dtolnay/paste](https://github.com/dtolnay/paste)
1,089 stars, archived, last push 2024-10-06. No Trusted Publishing. No
yanked versions.

[tikv-jemalloc-ctl](https://crates.io/crates/tikv-jemalloc-ctl) (accessed:
2026-11-30) newest 0.7.0, 73,917,221 downloads, last crates.io update
2026-05-25. Owner Jay (`BusyJay`). GitHub
[tikv/jemallocator](https://github.com/tikv/jemallocator) 564 stars, not
archived, last push 2026-11-29. 0.7.0 still depends on `paste ^1` as a
required normal dependency. Git `main` of tikv/jemallocator sampled
2026-11-30 has no `paste` dependency in `jemalloc-ctl/Cargo.toml`. No
newer crates.io version than 0.7.0 was listed. A git rev for a
jemallocator pin was not sampled. Owned product `.rs` does not import
crate `paste`. Pager paste modules and crossterm `bracketed-paste` are
terminal paste, not this crate. Lock `parquet` 60.2.0 does not list
`paste`. The remaining paste parent in this lock is tikv-jemalloc-ctl
0.7.0 only. Remaining parent after bumping to latest tikv-jemalloc-ctl:
paste through that crate. No ignore. No vendor. Do not `[patch]` crate
`paste` onto pastey.

[pastey](https://crates.io/crates/pastey) (accessed: 2026-11-30) newest
0.2.3, 153,208,835 downloads, last crates.io update 2026-05-20. Owner
Aditya Kumar (`AS1100K`). GitHub
[as1100k/pastey](https://github.com/as1100k/pastey) 96 stars, not archived,
last push 2026-09-29. No Trusted Publishing. Reputation is a small fork of
a formerly high-use dtolnay crate. Use pastey only in code we own.

#### smartstring via rhai ([RUSTSEC-2026-0249](https://rustsec.org/advisories/RUSTSEC-2026-0249), accessed: 2026-11-30)

The advisory is INFO Unmaintained. It says the GitHub repository was
archived on 2026-05-03. Alternatives: compact_str and smol_str.

[smartstring](https://crates.io/crates/smartstring) (accessed: 2026-11-30)
newest 2.0.0, 77,438,918 downloads, last crates.io update 2026-11-01. Owner
Bodil Stokke. GitHub [bodil/smartstring](https://github.com/bodil/smartstring)
544 stars, archived, description "This project has moved to Codeberg", last
push 2026-11-01. [Codeberg bodil/smartstring](https://codeberg.org/bodil/smartstring)
(accessed: 2026-11-30) is not archived, 1 star, last update 2026-11-01, and
the changelog there names release 2.0.0. Discrepancy: RustSec still says
unmaintained from the May GitHub archive, while crates.io 2.0.0 and the
Codeberg repo exist after that date. GitHub stars (544) and Codeberg stars
(1) do not match. No Trusted Publishing on 2.0.0.

[rhai](https://crates.io/crates/rhai) (accessed: 2026-11-30) newest 1.27.0,
16,009,188 downloads, last crates.io update 2026-10-21. Owners include
Stephen Chung, Sophia J. Turner, and Lukáš Hozda. GitHub
[rhaiscript/rhai](https://github.com/rhaiscript/rhai) 5,848 stars, not
archived, last push 2026-11-30. rhai 1.27.0 still depends on required
`smartstring ^1.0.0`, which cannot take 2.0.0. Enabling rhai feature
`compact_str` does not remove lock row `smartstring` 1.0.1, because rhai
1.27.0 still requires `smartstring`. rhai says compact_str becomes the
default in 2.0. Owned product `.rs` does not import `smartstring`. Named
test `workspace_lockfile_has_no_unmaintained_smartstring` asserts the
workspace manifest does not contain `third_party/rhai`. It does not
assert `Cargo.lock` lacks `smartstring`. Do not path-vendor rhai.
Remaining parent: smartstring 1.x through rhai. Advisory replacements
for code we own:
[compact_str](https://crates.io/crates/compact_str) (accessed: 2026-11-30;
newest 0.10.0, 235,291,031 downloads, owner Parker Timmerman, 882 GitHub
stars) and [smol_str](https://crates.io/crates/smol_str) (accessed:
2026-11-30; newest 0.3.7, 166,934,253 downloads, owner `rust-lang-owner`,
Trusted Publishing from GitHub `rust-lang/rust-analyzer`, that repository
has 17,032 stars). No ignore. No vendor.

#### yaml-rust via syntect ([RUSTSEC-2024-0320](https://rustsec.org/advisories/RUSTSEC-2024-0320), accessed: 2026-11-30)

The advisory is INFO Unmaintained. The maintainer looks unreachable.
Alternative: yaml-rust2.

[yaml-rust](https://crates.io/crates/yaml-rust) (accessed: 2026-11-30)
newest 0.4.5, 210,688,324 downloads, last crates.io update 2021-01-03.
Owners Chen Yuheng and team `dtolnay-contrib:yaml-rust`. Latest 0.4.5 was
published by David Tolnay. GitHub
[chyh1990/yaml-rust](https://github.com/chyh1990/yaml-rust) 644 stars, not
archived, last push 2024-03-25, 69 open issues. Discrepancy: the GitHub
repository is not archived, while the advisory treats the crate as
unmaintained. crates.io syntect 5.3.0 still depends on optional
`yaml-rust ^0.4.5`. Git syntect rev
`1932e0ebb201b78a4e0f3afb31ca453246a3ce37` uses yaml-load crate yaml-rust2
0.10.4. crates.io yaml-rust2 newest 0.13.2 is not what that git rev
requests. That version gap is a discrepancy, not a bump of syntect HEAD.
[two-face](https://crates.io/crates/two-face) 0.5.3 depends on syntect
5.3.0, so this parent remains through two-face as well until Operator
TTY `cargo update -p syntect`. Owned product `.rs` does not import
`yaml-rust`. Do not claim the yaml-rust lock row is dropped while the
lock still has `name = "yaml-rust"`.

[yaml-rust2](https://crates.io/crates/yaml-rust2) (accessed: 2026-11-30)
newest 0.13.2, 80,342,289 downloads, last crates.io update 2026-11-21.
Owners David Aguilar and Ethiraric. GitHub
[Ethiraric/yaml-rust2](https://github.com/Ethiraric/yaml-rust2) 266 stars,
not archived, last push 2026-11-21. No Trusted Publishing. Fewer stars than
yaml-rust, much more recent maintenance. Remaining parent until syntect
takes yaml-rust2: yaml-rust through syntect 5.3.0. No ignore. No vendor.

#### zbus_names, zvariant, zvariant_derive unmaintained, cleared by zbus 6

- [RUSTSEC-2026-0371](https://rustsec.org/advisories/RUSTSEC-2026-0371)
  (accessed: 2026-11-30): `zbus_names` merged into zbus 6 as `names`.
- [RUSTSEC-2026-0370](https://rustsec.org/advisories/RUSTSEC-2026-0370)
  (accessed: 2026-11-30): `zvariant` merged into zbus 6 as `wire`.
- [RUSTSEC-2026-0372](https://rustsec.org/advisories/RUSTSEC-2026-0372)
  (accessed: 2026-11-30): `zvariant_derive` macros live in zbus 6.

[zbus](https://crates.io/crates/zbus) (accessed: 2026-11-30) newest 6.6.0,
125,029,925 downloads, last crates.io update 2026-11-30. Owner Zeeshan Ali
Khan. GitHub [z-galaxy/zbus](https://github.com/z-galaxy/zbus) 781 stars,
not archived, last push 2026-11-30. Latest 6.6.0 has Trusted Publishing
from GitHub `z-galaxy/zbus` (run 46475832979). Yanked: 0.1.2. Workspace pin
already names zbus 6.6.0. zbus 6.0 merged standalone crates into zbus:
`zbus_names` is now `zbus::names`, and `zvariant` / `zvariant_derive` live
at the zbus crate root and `zbus::wire`. A `default-features = false`
zbus 6 build is wire format plus name types only, with no connection.
`zbus::zvariant` remains a deprecated alias until zbus 7.0. Breaking API
this tree hit: the blocking API is gone; drive `Connection` / `Proxy`
with [`zbus::block_on`](https://z-galaxy.github.io/zbus/upgrading-to-6.html)
(accessed: 2026-11-30). `Value` is now `Variant`. GVariant moved to
`zgvariant`. Release: [zbus-6.0.0](https://github.com/z-galaxy/zbus/releases/tag/zbus-6.0.0)
(accessed: 2026-11-30). This tree's only zbus `.rs` is logind
`PrepareForSleep` plus `Inhibit` on Linux. That is a system bus client,
not a name-type-only build. A stale `zvariant` 5 `Type`/`Value` next to
zbus 6 `Variant` is a type mismatch, not a silent alias. zbus 6.6.0 still
has optional normal `chrono ^0.4.38` and optional normal `heapless
^0.9.0`. Those optional edges are leftover parents, not a reason to keep
standalone zbus_names 4 / zvariant 5.

[zbus_names](https://crates.io/crates/zbus_names) (accessed: 2026-11-30)
newest 4.3.5, last update 2026-10-16, owner Zeeshan Ali Khan, no Trusted
Publishing.
[zvariant](https://crates.io/crates/zvariant) (accessed: 2026-11-30) newest
5.15.1, last update 2026-10-16, yanked 5.5.0.
[zvariant_derive](https://crates.io/crates/zvariant_derive) (accessed:
2026-11-30) newest 5.15.1, last update 2026-10-16, yanked 5.5.0.
Standalone 4.x / 5.x lines are the unmaintained crates. zbus 6 is the
clear.

#### heapless unsound, patched `>=0.9.4`

All nine advisories are INFO Unsound, issued 2026-11-19, patched `>=0.9.4`:

- [RUSTSEC-2026-0574](https://rustsec.org/advisories/RUSTSEC-2026-0574)
  (accessed: 2026-11-30): `FindMutView::pop` use after free.
- [RUSTSEC-2026-0575](https://rustsec.org/advisories/RUSTSEC-2026-0575)
  (accessed: 2026-11-30): `Spsc::peek` used Relaxed instead of Acquire.
- [RUSTSEC-2026-0576](https://rustsec.org/advisories/RUSTSEC-2026-0576)
  (accessed: 2026-11-30): `IndexMap::truncate` inconsistent state.
- [RUSTSEC-2026-0577](https://rustsec.org/advisories/RUSTSEC-2026-0577)
  (accessed: 2026-11-30): panicking `Drop` could lead to UB.
- [RUSTSEC-2026-0578](https://rustsec.org/advisories/RUSTSEC-2026-0578)
  (accessed: 2026-11-30): `SortedLinkedList::zeroize` inconsistent state.
- [RUSTSEC-2026-0579](https://rustsec.org/advisories/RUSTSEC-2026-0579)
  (accessed: 2026-11-30): `Deque::try_from` wrong when the deque is full.
- [RUSTSEC-2026-0580](https://rustsec.org/advisories/RUSTSEC-2026-0580)
  (accessed: 2026-11-30): Treiber stack race in pool types.
- [RUSTSEC-2026-0581](https://rustsec.org/advisories/RUSTSEC-2026-0581)
  (accessed: 2026-11-30): `Deque::make_contiguous` broken invariants.
- [RUSTSEC-2026-0582](https://rustsec.org/advisories/RUSTSEC-2026-0582)
  (accessed: 2026-11-30): `IndexMap::insert` at `u16::MAX` occupancy.

[heapless](https://crates.io/crates/heapless) (accessed: 2026-11-30) newest
0.9.4, 195,623,000 downloads, last crates.io update 2026-11-18. Owners
include Jorge Aparicio, Adam Greig, Emil Fresk, and team
`rust-embedded:libs`. Latest published by Soso (`sgued`). GitHub
[rust-embedded/heapless](https://github.com/rust-embedded/heapless) 2,048
stars, not archived, last push 2026-11-24. No Trusted Publishing. Yanked:
0.9.0, plus two 0.5.0-alpha builds. gix 0.91.0 and gix-status 0.38.0 do not
list heapless as a direct dependency. zbus 6.6.0 lists optional `heapless
^0.9.0`. Any such parent must resolve to 0.9.4 or newer. 0.9.0 stays out
because it is yanked.

### Major bumps in this wave

Pins below are the crates.io newest stable the plan named, unless a note
says this wave holds a different line. Workspace pins that already match
are called out. The lock regen is Operator TTY work after writers land.

#### agent-client-protocol 5.6.1

[agent-client-protocol](https://crates.io/crates/agent-client-protocol)
(accessed: 2026-11-30) newest 5.6.1, 6,904,336 downloads, last update
2026-11-25. Owners Ben Brandt, Agus Zubiaga, and team
`agentclientprotocol:rust-maintainers`. `trustpub_only`. Trusted Publishing
from GitHub `agentclientprotocol/rust-sdk` (251 stars, not archived). No
yanked versions. Workspace pin already names 5.6.1. This is a protocol
major. Named ACP tests stay contracts.

#### two-face 0.5.3

[two-face](https://crates.io/crates/two-face) (accessed: 2026-11-30) newest
`0.5.3+bat-0.27.0`, 19,859,638 downloads, last update 2026-11-28. Owner
Cosmic (`CosmicHorrorDev`). Repository is Codeberg
[CosmicHarper/two-face](https://codeberg.org/CosmicHarper/two-face)
(accessed: 2026-11-30): 0 stars, not archived. Discrepancy: crates.io owner
login is CosmicHorrorDev, Codeberg owner is CosmicHarper, and Codeberg
star count is 0 against tens of millions of downloads. No Trusted
Publishing. Depends on syntect 5.3.0.

#### gix 0.91.0 and gix-status 0.38.0

[gix](https://crates.io/crates/gix) (accessed: 2026-11-30) newest 0.91.0,
59,579,765 downloads, last update 2026-11-22. Owner Sebastian Thiel
(`Byron`). GitHub [GitoxideLabs/gitoxide](https://github.com/GitoxideLabs/gitoxide)
12,182 stars, not archived, last push 2026-11-30. No Trusted Publishing.
Yanked sample includes 0.82.0. [gix-status](https://crates.io/crates/gix-status)
(accessed: 2026-11-30) newest 0.38.0, 25,456,790 downloads, last update
2026-11-22, same owner and repository, yanked 0.19.0.

#### HTTP: reqwest 0.13.5, reqwest-middleware 0.5.2, tower-http 0.7.1, axum-server 0.9.2, sse-stream 0.3.0

[reqwest](https://crates.io/crates/reqwest) (accessed: 2026-11-30) newest
0.13.5, 974,605,471 downloads, last update 2026-09-08. Owner Sean McArthur.
GitHub [seanmonstar/reqwest](https://github.com/seanmonstar/reqwest) 12,002
stars, not archived. No yanked versions. No Trusted Publishing.

[reqwest-middleware](https://crates.io/crates/reqwest-middleware)
(accessed: 2026-11-30) newest 0.5.2, 103,789,194 downloads, last update
2026-05-19. Owners include Ethan Brierley, Jake Oliver, and team
`truelayer:rust-oss`. `trustpub_only`. Trusted Publishing from GitHub
`TrueLayer/reqwest-middleware` (385 stars).

[tower-http](https://crates.io/crates/tower-http) (accessed: 2026-11-30)
newest 0.7.1, 674,686,799 downloads, last update 2026-08-31. Owners Carl
Lerche and team `tower-rs:publish`. GitHub
[tower-rs/tower-http](https://github.com/tower-rs/tower-http) 1,001 stars.
Yanked: 0.6.5, 0.6.3, and several 0.1 / 0.2 builds. Latest published by
Sean McArthur.

[axum-server](https://crates.io/crates/axum-server) (accessed: 2026-11-30)
newest 0.9.2, 49,111,460 downloads, last update 2026-11-11. Owners include
Eray Karatay, Adi Salimgereyev, and `daxpedda`. GitHub
[programatik29/axum-server](https://github.com/programatik29/axum-server)
264 stars. Yanked: 0.9.1 (crates.io `yank_message` empty), plus 0.3.0 and
early 0.1.x. Workspace pin already names 0.9.2. Keep 0.9.1 out.

[sse-stream](https://crates.io/crates/sse-stream) (accessed: 2026-11-30)
newest 0.3.0, 41,737,582 downloads, last update 2026-09-18. Owner `4t145`
with an empty display name. GitHub
[4t145/sse-stream](https://github.com/4t145/sse-stream) 11 stars, not
archived. Discrepancy: very high download count against 11 stars and a
single-user owner with no display name. No Trusted Publishing. Taking
0.3.0 needs a git `[patch.crates-io]` of rmcp after an Operator-owned
one-line fork, not a copied `patches/rmcp-3.12.1/` tree. `xai-grok-mcp`
already pins `sse-stream = "0.3.0"`. The lock still names 0.2.6 until
that git patch exists and Operator TTY runs `cargo update -p sse-stream`.

#### Telemetry: OpenTelemetry 0.33.1, fastrace family, sentry 0.49.6, tracing-opentelemetry 0.34.0

[opentelemetry](https://crates.io/crates/opentelemetry) (accessed:
2026-11-30) newest 0.33.1, 350,737,903 downloads, last update 2026-10-09.
Owners include Cijo Thomas, Zhongyang Wu, and team
`open-telemetry:rust-publishers`. GitHub
[open-telemetry/opentelemetry-rust](https://github.com/open-telemetry/opentelemetry-rust)
2,782 stars. No yanked versions. No Trusted Publishing on latest.

[tracing-opentelemetry](https://crates.io/crates/tracing-opentelemetry)
(accessed: 2026-11-30) newest 0.34.0, 265,296,684 downloads, last update
2026-09-23. Owners include Eliza Weisman, Dirkjan Ochtman, Julian Tescher,
and David Mládek. GitHub
[tokio-rs/tracing-opentelemetry](https://github.com/tokio-rs/tracing-opentelemetry)
419 stars. Yanked: 0.17.1.

[sentry](https://crates.io/crates/sentry) (accessed: 2026-11-30) newest
0.49.6, 70,866,832 downloads, last update 2026-11-16. Owner Sentry Bot
(`getsentry-bot`). GitHub
[getsentry/sentry-rust](https://github.com/getsentry/sentry-rust) 755
stars. Yanked: 0.11.0. Latest published by the Sentry bot account.

[fastrace](https://crates.io/crates/fastrace) (accessed: 2026-11-30) newest
0.7.19, 8,143,328 downloads, last update 2026-07-31. Owners Andy Lok and
tison. GitHub [fast/fastrace](https://github.com/fast/fastrace) 1,152
stars. Yanked: 0.7.12, 0.7.7.
[fastrace-opentelemetry](https://crates.io/crates/fastrace-opentelemetry)
(accessed: 2026-11-30) newest 0.19.0, 5,773,813 downloads, last update
2026-10-17, same owners and repository. Workspace still names 0.18 at the
time of this note. Latest crates.io is 0.19.0.

[fastrace-reqwest](https://crates.io/crates/fastrace-reqwest) (accessed:
2026-11-30) newest 0.3.0, 4,067,794 downloads, 827,152 recent, last
crates.io update 2026-01-10. Latest 0.3.0 published by tison (`tisonkun`,
GitHub username matches). No Trusted Publishing. No yanked versions.
GitHub [fast/fastrace-reqwest](https://github.com/fast/fastrace-reqwest)
(accessed: 2026-11-30) 2 stars, not archived, last push 2026-01-12.
Apache-2.0. 0.3.0 is the reqwest 0.13 line; 0.2.0 is the reqwest 0.12
line.

[fastrace-tonic](https://crates.io/crates/fastrace-tonic) (accessed:
2026-11-30) newest 0.2.0, 5,581,988 downloads, 910,614 recent, last
crates.io update 2026-02-23. Latest 0.2.0 published by Andy Lok
(`andylokandy`, GitHub username matches). No Trusted Publishing. No
yanked versions. GitHub
[fast/fastrace-tonic](https://github.com/fast/fastrace-tonic) (accessed:
2026-11-30) 3 stars, not archived, last push 2026-02-23. Apache-2.0.
Those two satellites have very low star counts relative to fastrace
itself. Last crates.io updates are quieter than fastrace core.

#### jsonschema 0.63.2 and minijinja 3.1.0

[jsonschema](https://crates.io/crates/jsonschema) (accessed: 2026-11-30)
newest 0.63.2, 134,467,626 downloads, last update 2026-11-26. Owner Dmitry
Dygalo. GitHub [Stranger6667/jsonschema](https://github.com/Stranger6667/jsonschema)
839 stars, not archived. Yanked: 0.13.0. This is a large minor jump from
0.30.

[minijinja](https://crates.io/crates/minijinja) (accessed: 2026-11-30)
newest 3.1.0, 49,519,886 downloads, last update 2026-11-07. Owner Armin
Ronacher. GitHub [mitsuhiko/minijinja](https://github.com/mitsuhiko/minijinja)
2,838 stars. Yanked: 0.11.0. No Trusted Publishing on latest. 3.1.0 has
no `custom_syntax` feature. Latest 2.x 2.24.0 still has it. Member pins
dropped that feature so 3.1.0 resolves. This wave does not stay on 2.24.0
because the plan names 3.1.0.

#### notify 9, debouncers 0.8.0, process-wrap 11, nix 0.32.0, signal-hook 0.4.6

[notify](https://crates.io/crates/notify) (accessed: 2026-11-30) newest
9.0.0, 212,125,751 downloads, last update 2026-11-21. Owners include Félix
Saparelli, Proc, Yuki Okushi, and team `notify-rs:watchmakers`. GitHub
[notify-rs/notify](https://github.com/notify-rs/notify) 3,504 stars.
Yanked: 5.0.0-pre.0, 4.0.5.
[notify-debouncer-mini](https://crates.io/crates/notify-debouncer-mini)
(accessed: 2026-11-30) newest 0.8.0, 20,120,106 downloads, last update
2026-11-21. Workspace already names 0.8.0.
[notify-debouncer-full](https://crates.io/crates/notify-debouncer-full)
(accessed: 2026-11-30) newest 0.8.0, 22,599,886 downloads, last update
2026-11-21. Yanked: 0.3.1, 0.3.0.

[process-wrap](https://crates.io/crates/process-wrap) (accessed: 2026-11-30)
newest 11.0.0, 30,675,032 downloads, last update 2026-11-24. Owner Félix
Saparelli. GitHub
[watchexec/process-wrap](https://github.com/watchexec/process-wrap) 53
stars. Yanked: 9.0.2, 7.0.0, 5.3.0, 5.2.0, 5.1.0 (yank messages empty).
Discrepancy: 30 million downloads against 53 stars.

[nix](https://crates.io/crates/nix) (accessed: 2026-11-30) `newest_version`
0.31.4 (published 2026-11-17) and `max_stable_version` 0.32.0 (published
2026-11-14). 1,039,456,246 downloads. Owners Carl Lerche and team
`nix-rust:nix-maintainers`. GitHub [nix-rust/nix](https://github.com/nix-rust/nix)
3,098 stars. Yanked: 0.26.3, 0.5.1-pre. Discrepancy: crates.io newest is
the later 0.31.4 patch, published 2026-11-17 by `asomers` after 0.32.0,
while this wave pins the 0.32.0 stable line named in the plan. Feature
`fs` still present. Do not take yanked 0.26.3.

[signal-hook](https://crates.io/crates/signal-hook) (accessed: 2026-11-30)
newest 0.4.6, 313,849,500 downloads, last update 2026-10-31. Owners Michal
Vaner and team `rust-bus:maintainers`. GitHub
[vorner/signal-hook](https://github.com/vorner/signal-hook) 886 stars. No
yanked versions.

#### Platform and TUI: windows 0.101.0, ansi-to-tui 9, terminput 0.5.16, whoami 2, dirs 7

[windows](https://crates.io/crates/windows) (accessed: 2026-11-30) newest
0.101.0, 435,635,644 downloads, last update 2026-11-30. Owner Kenny Kerr.
GitHub [microsoft/windows-rs](https://github.com/microsoft/windows-rs)
12,967 stars. Yanked: 0.61.2, 0.61.0, and several older 0.15 / 0.47 builds.
This is a large API major from 0.61. Microsoft aligned the umbrella crates
at 0.101.0. `windows` and `windows-sys` keep the previous Win32 metadata
baseline; newer header-generated metadata is `windows-default`. MSRV is
Rust 1.85. VARIANT/PROPVARIANT no longer clear on drop; `Weak` is no
longer `Send`/`Sync`. This tree does not use those types. HANDLE in 0.61.3
is already `HANDLE(*mut c_void)`, so the Win32 call sites here did not
need a pointer-vs-isize rewrite. [windows-sys](https://crates.io/crates/windows-sys)
(accessed: 2026-11-30) newest 0.101.0, not yanked, MIT OR Apache-2.0,
about 2.0e9 downloads, same Microsoft windows-rs repository. 0.101.0
landed the same calendar day as this wave.

[ansi-to-tui](https://crates.io/crates/ansi-to-tui) (accessed: 2026-11-30)
newest 9.0.0, 9,011,522 downloads, last update 2026-11-26. Owners include
Orhun Parmaksız, Josh McKinney, and team `ratatui:core`. `trustpub_only`.
Trusted Publishing from GitHub `ratatui/ansi-to-tui` (102 stars). Workspace
already names 9.0.0. Yanked: 0.2.2, 0.1.7. `IntoText` on `&[u8]` / `&str`
is the surface tracing and status-line sanitize use.

[terminput](https://crates.io/crates/terminput) (accessed: 2026-11-30)
newest 0.5.16, 1,184,143 downloads, last update 2026-10-28. Owner Austin
Schey. GitHub [aschey/terminput](https://github.com/aschey/terminput) 20
stars. No yanked versions. Discrepancy: low star count on a young crate
(created 2025-01-22). `Event::encode`, `Encoding::Xterm`, `KeyEvent::new`,
and public `modifiers` still match the ptyctl vim-notation encoder.

[whoami](https://crates.io/crates/whoami) (accessed: 2026-11-30) newest
2.1.3, 299,201,072 downloads, last update 2026-08-11. Owners Jeryn Aldaron
Lau and team `ardaku:cala`. `trustpub_only`. Trusted Publishing from GitHub
`ardaku/whoami` (267 stars). Yanked: 2.0.0. This wave takes the 2.x line
and keeps yanked 2.0.0 out. whoami 2 replaced `langs()` and the
`Language::En(Country::Any)` enum with `lang_prefs()` and a `Language`
struct (`en/US` Display, `Default` is `en/US`). Country is a private
field. 1.x had [RUSTSEC-2024-0020](https://rustsec.org/advisories/RUSTSEC-2024-0020)
(accessed: 2026-11-30) on Unix `passwd` layout, patched `>=1.5.0`. 2.x is
past that row.

[dirs](https://crates.io/crates/dirs) (accessed: 2026-11-30) newest 7.0.0,
434,755,720 downloads, last update 2026-09-05. Owner `soc`. Codeberg
[dirs/dirs-rs](https://codeberg.org/dirs/dirs-rs) (accessed: 2026-11-30)
51 stars, not archived. No yanked versions. Workspace already names 7.0.0.
GitHub `rust-lang/dirs-rs` returned 404 on 2026-11-30. Hosting moved off
GitHub to Codeberg. That is a real discrepancy versus older GitHub
bookmarks. `state_dir`, `data_local_dir`, `desktop_dir`, `download_dir`,
`document_dir`, and the other Known-Folder helpers used here still exist.

#### Crypto: jsonwebtoken 12, ulid 3, hmac 0.13, chacha20 0.10.2

[jsonwebtoken](https://crates.io/crates/jsonwebtoken) (accessed: 2026-11-30)
newest 12.0.0, 261,723,341 downloads, last update 2026-11-13. Owner Vincent
Prouillet. Publisher login `Keats` matches GitHub. MIT. crate created
2015-11-02. GitHub [Keats/jsonwebtoken](https://github.com/Keats/jsonwebtoken)
2,110 stars. No yanked versions. Features `aws_lc_rs` and `use_pem` still
exist on 12.0.0. Default remains `use_pem`.

[ulid](https://crates.io/crates/ulid) (accessed: 2026-11-30) newest 3.0.0,
54,201,589 downloads, last update 2026-07-16. Owner Dylan Hart. GitHub
[dylanhart/ulid-rs](https://github.com/dylanhart/ulid-rs) 478 stars. No
yanked versions. Last GitHub push 2026-07-16, same day as 3.0.0.

[hmac](https://crates.io/crates/hmac) (accessed: 2026-11-30) newest 0.13.0,
815,413,304 downloads, last update 2026-03-29. Owners Artyom Pavlov and
team `rustcrypto:macs`. `trustpub_only`. Trusted Publishing from GitHub
`RustCrypto/MACs` (381 stars). Many yanked 0.0 through 0.6 builds. Latest
0.13.0 is not yanked.

[chacha20](https://crates.io/crates/chacha20) (accessed: 2026-11-30) newest
0.10.2, 435,509,015 downloads, last update 2026-08-27. Owners Artyom Pavlov
and team `rustcrypto:stream-ciphers`. `trustpub_only`. Trusted Publishing
from GitHub `RustCrypto/stream-ciphers` (331 stars). Yanked: 0.10.1 and
0.10.0 (yank messages empty), plus several older 0.1 through 0.7 builds.
This wave keeps registry 0.10.2. Yanked 0.10.0 and 0.10.1 stay out. Do not
vendor a path copy.

#### nucleo stays on the helix git rev

[nucleo](https://crates.io/crates/nucleo) (accessed: 2026-11-30) newest
0.5.0, 2,023,719 downloads, last crates.io update 2024-04-02. Owners Blaž
Hrastnik, Pascal Kuthe, and Michael Davis. GitHub
[helix-editor/nucleo](https://github.com/helix-editor/nucleo) 1,525 stars,
not archived, last push 2026-06-24. Discrepancy: crates.io 0.5.0 is stale
relative to GitHub. This wave does not bump the helix git rev. crates.io
0.5.0 is not the pin.

#### The rest of the workspace paste (true majors that lacked their own heading)

These are workspace-pin majors the plan called "the rest of the paste".
Figures below are from crates.io crate metadata and GitHub or Codeberg
repo pages named in the workspace-pin notes (accessed: 2026-11-30).

##### anstyle-parse 0.2 -> 1.0.0

[anstyle-parse](https://crates.io/crates/anstyle-parse) (accessed:
2026-11-30) newest 1.0.0, 877 million downloads. GitHub
[rust-cli/anstyle](https://github.com/rust-cli/anstyle) 176 stars, last
push 2026-11-28. Reputation: rust-cli org (clap/anstyle). Huge download
count versus modest stars is expected for a leaf parser. First 1.x.

##### ctor 0.4 -> 1.0.14

[ctor](https://crates.io/crates/ctor) (accessed: 2026-11-30) newest
1.0.14, 263 million downloads. GitHub
[mmastrac/linktime](https://github.com/mmastrac/linktime) 1,105 stars,
last push 2026-11-14. Long-lived ctor/linktime crate. 0.x to 1.x.

##### serde-saphyr 1.1.0 -> 2.2.0 (not 3.0.0-rc.1)

[serde-saphyr](https://crates.io/crates/serde-saphyr) (accessed:
2026-11-30) max 3.0.0-rc.1, stable 2.2.0, 24.7 million downloads,
created 2025-09-27. GitHub
[bourumir-wyngs/serde-saphyr](https://github.com/bourumir-wyngs/serde-saphyr)
257 stars, last push 2026-11-30. YAML 1.2 serde crate, young, modest
stars. 2.1.0 is yanked. Newest is 3.0.0-rc.1 (pre-release, same day as
2.2.0). This pin follows stable 2.2.0, not the rc. Yank of 2.1.0 is a
reason to stay on 2.2.0, not to skip the 2.x major.

##### shlex 1 -> 2.0.1

[shlex](https://crates.io/crates/shlex) (accessed: 2026-11-30) newest
2.0.1, 1.19 billion downloads. GitHub
[comex/rust-shlex](https://github.com/comex/rust-shlex) 161 stars, last
push 2026-06-12. Tiny shell-lex crate, huge transitive downloads, quiet
repo. Last GitHub push 2026-06-12 versus crate update 2026-05-17. No
rustsec row sampled.

##### similar 2.7 -> 3.2.1

[similar](https://crates.io/crates/similar) (accessed: 2026-11-30) newest
3.2.1, 268 million downloads. GitHub
[mitsuhiko/similar](https://github.com/mitsuhiko/similar) 1,347 stars,
last push 2026-10-24. Armin Ronacher diff crate, insta sibling.

##### toml 0.9 -> 1.2.3 and toml_edit 0.22 -> 0.25.21

[toml](https://crates.io/crates/toml) (accessed: 2026-11-30) newest
1.2.3+spec-1.1.0, 1.22 billion downloads. GitHub
[toml-rs/toml](https://github.com/toml-rs/toml) 1,092 stars, last push
2026-11-29. First 1.x of the crate formerly 0.x. Workspace pin is
`1.2.3` (Cargo req does not need the `+spec` build metadata).
`toml_edit` 0.22 -> 0.25.21 is a 0.x bump in the same workspace.

##### webpki-roots 0.26 -> 1.0.12; rustls stays 0.23.47

[webpki-roots](https://crates.io/crates/webpki-roots) (accessed:
2026-11-30) newest 1.0.12, 990 million downloads. GitHub
[rustls/webpki-roots](https://github.com/rustls/webpki-roots) 159 stars,
last push 2026-11-25. rustls org Mozilla root store. Stars are low
relative to downloads because it is a data crate. Root-store freshness
is the real supply-chain question. rustls itself stays 0.23.47 for
[RUSTSEC-2026-0346](https://rustsec.org/advisories/RUSTSEC-2026-0346)
(accessed: 2026-11-30) Debug-impl secret leak, patched `>=0.23.46`.
0.23.47 still meets `>=0.23.46`. `newest` rustls 0.24.0-dev.3 is a
pre-release. This wave does not take it.

#### Remaining 0.x workspace pins from the rest of the paste

Each of these is a Cargo major for 0.x. crates.io max matched the
Operator `cargo update --aggressive` paste unless a discrepancy is
named. Signatures for this table were not independently verified.
crates.io remains potentially adversarial. Stars are GitHub
`stargazers_count` sampled 2026-11-30 in the workspace-pin notes.

| Crate | Old pin | New pin | crates.io downloads | GitHub stars | Notes |
| --- | --- | --- | ---: | ---: | --- |
| async-openai | 0.42.1 | 0.43.0 | 11.6M | 2040 | 64bit/async-openai, pushed 2026-11-17 |
| base64 | 0.22 | 0.23.1 | 2.11B | 743 | marshallpierce/rust-base64 |
| criterion | 0.6 | 0.8.2 | 358M | 507 | skipped 0.7 |
| documented | 0.9 | 0.10.0 | 3.37M | 69 | low stars; cyqsimon/documented last push 2026-09-02 |
| educe | 0.6.0 | 0.8.2 | 141M | 166 | skipped 0.7; magiclen |
| hayro | 0.7.1 | 0.9.0 | 6.73M | 894 | LaurenzV/hayro, PDF; skipped 0.8 |
| htmd | 0.5.4 | 0.7.0 | 13.4M | 464 | skipped 0.6; updated 2026-11-29 |
| html-escape | 0.2 | 0.3.1 | 55.0M | 58 | low stars; magiclen |
| infer | 0.19.0 | 0.22.0 | 156M | 418 | skipped 0.20/0.21; last push 2026-07-15 |
| itertools | 0.14 | 0.15.0 | 1.95B | 3184 | rust-itertools |
| kamadak-exif | 0.5 | 0.6.2 | 18.7M | 262 | kamadak/exif-rs |
| linkify | 0.10 | 0.12.0 | 8.65M | 242 | skipped 0.11 |
| parking_lot | 0.12.4 | 0.13.0 | 1.35B | 3503 | Amanieu |
| petgraph | 0.6.5 | 0.8.3 | 649M | 4068 | skipped 0.7 |
| quick-xml | 0.41 | 0.42.0 | 591M | 1584 | |
| rand | 0.9 | 0.10.4 | 2.33B | 2155 | rust-random |
| rcgen | 0.13 | 0.14.10 | 163M | 515 | rustls/rcgen |
| resvg | 0.48 | 0.50.0 | 44.0M | 4237 | skipped 0.49; linebender |
| rstest | 0.25 | 0.29.1 | 159M | 1607 | skipped 0.26-0.28 |
| runfiles | 0.1 | 0.3.0 | 14.2M | 857 | skipped 0.2; Bazel rules_rust |
| scraper | 0.27 | 0.29.0 | 38.9M | 2436 | skipped 0.28 |
| sha1 | 0.10 | 0.11.0 | 741M | 2364 | crates.io `newest_version` is 0.10.7; pin follows paste 0.11.0, not yanked |
| sha2 | 0.10 | 0.11.3 | 1.33B | 2364 | 0.11.3 has no `force-soft` (available: alloc, default, oid, zeroize); crate updated 2026-11-30 |
| strum | 0.27 | 0.28.0 | 818M | 2484 | feature `derive` still exists |
| tokio-tungstenite | 0.28 | 0.30.0 | 388M | 2528 | skipped 0.29 |
| tree-sitter | 0.26 | 0.27.2 | 62.0M | 27636 | |
| zstd | 0.13 | 0.14.5 | 512M | 671 | crates.io newest 0.13.6 is a 0.13 backport after 0.14.5; pin 0.14.5 |

Discrepancies already named in the launch-group headings stay there
(nix 0.31.4 newest versus 0.32.0 stable, reqwest-middleware last update
2026-05-19 versus reqwest 0.13.5 on 2026-09-08, jsonschema 0.30 to
0.63.2, windows 0.61 to 0.101.0, terminput 20 stars).

Highest-caution majors on the workspace-pin evidence: ACP 0.10.4 to
5.6.1 (protocol renumber), jsonschema 0.30 to 0.63.2 (large 0.x jump),
serde-saphyr (young crate, 3.0 rc sitting on crates.io while we pin
2.2.0), terminput (20 stars), dirs (GitHub 404, Codeberg 51 stars).
Highest-confidence majors on that evidence: jiff (BurntSushi, rustsec
recommended), zbus 6 (documented zvariant merge), reqwest, gix/gitoxide,
windows-rs, minijinja, itertools, rustls/webpki-roots 1.x, OpenTelemetry
0.33.1.

Non-major workspace bumps that moved in the same wave: rhai 1.25 to
1.27.0, async-compression 0.4.17 to 0.4.54, crc32fast 1.4 to 1.5.6,
env_logger 0.11 to 0.11.12, gcloud-storage 1.3.0 to 1.3.1, webbrowser
1.2.2 to 1.2.8. `anyhow = "1"`, `clap = "4"`, `zip = "9"`, and `url =
"2"` already allowed the paste Updating lines.

#### Member-pin majors not in `[workspace.dependencies]`

These are member-file pins from the member-pin notes (accessed:
2026-11-30). They are not workspace table rows.

- [hashbrown](https://crates.io/crates/hashbrown) (accessed: 2026-11-30)
  0.15 / 0.16.1 to 0.17.2. rust-lang crate. GitHub
  [rust-lang/hashbrown](https://github.com/rust-lang/hashbrown) 3,024
  stars. About 3.3e9 downloads. 0.17.2 not yanked (2026-11-22). std
  HashMap backend.
- [mid](https://crates.io/crates/mid) (accessed: 2026-11-30) 4.0.0 to
  5.1.0. GitHub [doroved/mid](https://github.com/doroved/mid) 49 stars.
  Machine-ID hash. About 2.1e6 downloads. Created 2023-11-28. crate_size
  11,715 bytes. Single-author, low stars, identity-adjacent. Highest
  judgment major in that member slice. No crates.io signature sampled.
- [toon-format](https://crates.io/crates/toon-format) (accessed:
  2026-11-30) 0.5.0 to 0.7.0. GitHub
  [toon-format/toon-rust](https://github.com/toon-format/toon-rust) 193
  stars. Created 2025-11-01. About 1.0e6 downloads. Kept
  `default-features = false` so the `cli` default stays off. Young
  crate, modest stars, LLM-prompt encoding niche.
- [nono](https://crates.io/crates/nono) (accessed: 2026-11-30) exact pin
  0.53.0 to 0.82.0. GitHub [nolabs-ai/nono](https://github.com/nolabs-ai/nono)
  5,168 stars. Landlock/Seatbelt sandbox. About 8.7e5 downloads. 0.82.0
  not yanked (2026-11-14). Exact `=` pin kept. Large 0.x jump on the
  sandbox path.
- [cpal](https://crates.io/crates/cpal) (accessed: 2026-11-30) 0.15 to
  0.18. GitHub [RustAudio/cpal](https://github.com/RustAudio/cpal)
  4,038 stars. Created 2014. About 3.2e7 downloads. 0.18.2 not yanked.
  0.17.2 is yanked. Voice crate keeps cpal off Linux (alsa-sys / musl).
- [rmcp](https://crates.io/crates/rmcp) (accessed: 2026-11-30) 3.4 to
  3.12. GitHub
  [modelcontextprotocol/rust-sdk](https://github.com/modelcontextprotocol/rust-sdk)
  4,169 stars. Official MCP Rust SDK. About 5.7e7 downloads. 3.12.0 not
  yanked (2026-11-26). `sse-stream` is the weaker parent in that family.
- [process-wrap](https://crates.io/crates/process-wrap) star count 53 is
  already in the notify heading. Publisher is the watchexec org.
- `aws-sdk-s3` / `aws-config` / `aws-smithy-http-client` remain `"1"` in
  `xai-file-utils`. AGENTS.md defers an Amazon S3 bump to fargo.
- `chacha20` is not pinned in any member file. Keep 0.10.2 is
  workspace/lock. Yanked 0.10.0/0.10.1 stay out.
- `nucleo` stays `{ workspace = true }` on the three members that name
  it.

### Leftover transitive parents after this wave

These remain after taking patched versions, parent bumps, or advisory
replacements in code we own. They get this note. They do not get
`cargo-audit --ignore`. They do not get a vendor tree.

1. crates.io syntect 5.3.0 still depends on optional bincode 1.x and
   optional yaml-rust 0.4.5. two-face 0.5.3 depends on that syntect. Git
   syntect rev `1932e0e` switches yaml-load to yaml-rust2 0.10.4 and still
   uses bincode 1.3 for dumps. Operator TTY `cargo update -p syntect` is
   still required before claiming the yaml-rust lock row is gone. A syntect
   git pin does not drop bincode.
2. tikv-jemalloc-ctl 0.7.0 still depends on paste 1.x as a required
   dependency. Git `main` of tikv/jemallocator has dropped paste and has
   not published a newer crates.io version. Lock parquet 60.2.0 does not
   list paste. Do not `[patch]` paste onto pastey.
3. rhai 1.27.0 still depends on smartstring ^1.0.0 (not 2.0.0). Feature
   `compact_str` does not drop that required dep. compact_str is intended
   to become the default in rhai 2.0. Do not path-vendor rhai.
4. zbus 6.6.0 still has optional chrono 0.4 and optional heapless ^0.9.0.
   heapless must resolve to 0.9.4 or newer. 0.9.0 stays out because it
   is yanked.
5. Workspace tesseract-rs is `"0.6.0"`. The lock still names 0.5.2 until
   Operator TTY runs `cargo update -p tesseract-rs`. Do not fetch crates.io
   to skip menhera-cooldown. generic-array 0.14.7 and matchit 0.8.4 stay
   in the lock until an Operator-owned git fork of those parents exists
   and Operator TTY runs `cargo update -p matchit -p generic-array` (or
   `cargo update --aggressive`). sse-stream 0.2.6 stays leftover as a git
   patch of rmcp, not a path-vendor of `patches/rmcp-3.12.1/`.

### What this file is not

This file is not a `cargo audit` result. The Operator runs `cargo audit`
after the lock regen. A missing audit row in this section, a deleted
HackerOne / `security@surmount.systems` policy above, an invented crates.io
number, a `cargo-audit --ignore`, or a vendor tree would falsify this
wave's supply-chain notes.
