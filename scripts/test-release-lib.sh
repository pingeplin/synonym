#!/usr/bin/env bash
# Tests of scripts/release-lib.sh. Exits non-zero when one fails.
set -uo pipefail

# shellcheck source=scripts/release-lib.sh
source "$(dirname "$0")/release-lib.sh"

failures=0
fail() { echo "FAIL: $*" >&2; failures=$((failures + 1)); }
expect_true() { "$@" || fail "expected true: $*"; }
expect_false() { "$@" && fail "expected false: $*"; }
expect_equal() { [[ "$1" == "$2" ]] || fail "expected '$2', got '$1'"; }

for version in 0.1.0 1.2.10 10.0.0; do
  expect_true valid_version "$version"
done
for version in v1.2.3 1.2 01.2.3 1.02.3 1.2.3-beta 1.2.3.4 "" "1.2.3 "; do
  expect_false valid_version "$version"
done

expect_true version_gt 1.2.10 1.2.9
expect_true version_gt 2.0.0 1.99.99
expect_true version_gt 0.2.0 0.1.5
expect_false version_gt 1.2.3 1.2.3
expect_false version_gt 0.9.0 1.0.0

expect_equal "$(printf 'v0.2.0\nv0.10.0\nv0.9.1\nnot-a-tag\nv1.0\n' | latest_version)" "0.10.0"
expect_equal "$(printf '' | latest_version)" ""

appcast="$(write_appcast 1.2.3 1234 SIG== 'Thu, 03 Dec 2026 00:00:00 +0000')"
if echo "$appcast" | xmllint --noout - 2>/dev/null; then
  xpath() { echo "$appcast" | xmllint --xpath "$1" - 2>/dev/null; }
  item='/rss/channel/item'
  ns='*[local-name()'
  expect_equal "$(xpath "string($item/$ns='version'])")" "1.2.3"
  expect_equal "$(xpath "string($item/$ns='shortVersionString'])")" "1.2.3"
  expect_equal "$(xpath "string($item/$ns='minimumSystemVersion'])")" "26.0"
  expect_equal "$(xpath "string($item/link)")" "https://github.com/pingeplin/synonym/releases/tag/v1.2.3"
  expect_equal "$(xpath "string($item/enclosure/@url)")" \
    "https://github.com/pingeplin/synonym/releases/download/v1.2.3/Synonym-1.2.3.dmg"
  expect_equal "$(xpath "string($item/enclosure/@length)")" "1234"
  expect_equal "$(xpath "string($item/enclosure/@*[local-name()='edSignature'])")" "SIG=="
  expect_equal "$(xpath "string($item/pubDate)")" "Thu, 03 Dec 2026 00:00:00 +0000"
else
  fail "the appcast is not well-formed XML"
fi

progress_dir="$(mktemp -d)"
RELEASE_PROGRESS="$progress_dir/progress.jsonl"
progress_step preflight
[[ -e "$RELEASE_PROGRESS" ]] && fail "a step before progress_start wrote a record"
progress_start 1.2.3 /tmp/release.log
progress_step tests
progress_skip tests
progress_fail $'tag "v1.2.3" exists\\here\nnext'
progress_done https://example.com/v1.2.3
expect_equal "$(wc -l < "$RELEASE_PROGRESS" | tr -d ' ')" "5"
if python3 -I -c 'import json, sys; [json.loads(line) for line in open(sys.argv[1])]' "$RELEASE_PROGRESS" 2>/dev/null; then
  field() { python3 -I -c 'import json, sys; print(json.loads(open(sys.argv[1]).readlines()[int(sys.argv[2])])[sys.argv[3]])' "$RELEASE_PROGRESS" "$1" "$2"; }
  expect_equal "$(field 0 event)" "start"
  expect_equal "$(field 0 version)" "1.2.3"
  expect_equal "$(field 0 pid)" "$$"
  expect_equal "$(field 1 step)" "tests"
  expect_equal "$(field 2 event)" "skip"
  expect_equal "$(field 3 message)" 'tag "v1.2.3" exists\here next'
  expect_equal "$(field 4 url)" "https://example.com/v1.2.3"
else
  fail "the progress record is not one JSON object per line"
fi
rm -rf "$progress_dir"

if (( failures > 0 )); then
  echo "$failures release-lib test(s) failed" >&2
  exit 1
fi
echo "release-lib: all tests passed"
