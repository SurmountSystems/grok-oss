#!/usr/bin/env bash
# Local PARSE_ONLY tests for pr-auto-close-issues.sh.
# Never closes GitHub issues. Never calls gh issue close.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT/.github/scripts/pr-auto-close-issues.sh"
FIXTURE="$ROOT/.github/scripts/pr-auto-close-issues-fixture.md"

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

[[ -f "$SCRIPT" ]] || fail "missing $SCRIPT"
[[ -f "$FIXTURE" ]] || fail "missing $FIXTURE"

if PARSE_ONLY=0 "$SCRIPT" "$FIXTURE" >/dev/null 2>&1; then
  fail "PARSE_ONLY=0 must refuse to run"
fi

got_fixture="$(PARSE_ONLY=1 "$SCRIPT" "$FIXTURE")"
want_fixture="$(printf '%s\n' 101 102 103 104 105 106 107 108 109 110 111 112 113 114 115 116 201 202)"

if [[ "$got_fixture" != "$want_fixture" ]]; then
  echo "fixture parser output mismatch" >&2
  diff -u <(printf '%s\n' "$want_fixture") <(printf '%s\n' "$got_fixture") >&2 || true
  fail "fixture numbers differ"
fi

for n in 99999 88888 66666 1 77777 55555 44444; do
  if printf '%s\n' "$got_fixture" | grep -qx "$n"; then
    fail "fixture must ignore issue $n"
  fi
done

stdin_got="$(PARSE_ONLY=1 "$SCRIPT" < "$FIXTURE")"
if [[ "$stdin_got" != "$want_fixture" ]]; then
  fail "stdin PARSE_ONLY must match file PARSE_ONLY"
fi

tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
gh pr view 359 --json body --jq .body >"$tmp"

got_pr="$(PARSE_ONLY=1 "$SCRIPT" "$tmp")"
want_pr="$(tr -d '\r' <"$tmp" | awk '/^Closes #[0-9]+$/ { sub(/^Closes #/, ""); print }' | sort -n -u)"

if [[ -z "$got_pr" ]]; then
  fail "PR 359 parser produced no numbers"
fi
if [[ "$got_pr" != "$want_pr" ]]; then
  echo "PR 359 parser output mismatch versus ^Closes #N lines" >&2
  diff -u <(printf '%s\n' "$want_pr") <(printf '%s\n' "$got_pr") >&2 || true
  fail "PR 359 numbers differ"
fi

count="$(printf '%s\n' "$got_pr" | grep -c .)"
if [[ "$count" -lt 11 ]]; then
  fail "PR 359 must name more than 10 issues, got $count"
fi

echo "fixture numbers:"
printf '%s\n' "$got_fixture"
echo "fixture ignored: 99999 88888 66666 (fenced), 1 77777 (cross-repo), 55555 44444 (no keyword)"
echo "PR 359 count: $count"
echo "PR 359 numbers:"
printf '%s\n' "$got_pr"
echo "PASS"
