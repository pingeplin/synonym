#!/usr/bin/env bash
# Functions shared by scripts/release.sh and scripts/test-release-lib.sh. Source this file.

RELEASE_REPO="pingeplin/synonym"
RELEASE_MINIMUM_SYSTEM="26.0"

# True for major.minor.revision with no leading zeros, such as 0.1.0 or 1.2.10.
valid_version() {
  [[ "$1" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]
}

# True when version $1 is greater than version $2. Both must be valid versions.
version_gt() {
  local a b i
  IFS=. read -r -a a <<< "$1"
  IFS=. read -r -a b <<< "$2"
  for i in 0 1 2; do
    (( a[i] > b[i] )) && return 0
    (( a[i] < b[i] )) && return 1
  done
  return 1
}

# Prints the newest version among the v<version> tags it reads on stdin, or nothing.
latest_version() {
  local tag version latest=""
  while read -r tag; do
    version="${tag#v}"
    if [[ "$tag" != v* ]] || ! valid_version "$version"; then
      continue
    fi
    if [[ -z "$latest" ]] || version_gt "$version" "$latest"; then
      latest="$version"
    fi
  done
  echo "$latest"
}

# Prints a Sparkle appcast with one item: the disk image of <version>.
# usage: write_appcast <version> <length in bytes> <EdDSA signature> [RFC 822 date]
write_appcast() {
  local version="$1" length="$2" signature="$3"
  local date="${4:-$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S +0000')}"
  local base="https://github.com/$RELEASE_REPO/releases"
  cat <<XML
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>Synonym</title>
    <item>
      <title>$version</title>
      <pubDate>$date</pubDate>
      <link>$base/tag/v$version</link>
      <sparkle:version>$version</sparkle:version>
      <sparkle:shortVersionString>$version</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>$RELEASE_MINIMUM_SYSTEM</sparkle:minimumSystemVersion>
      <enclosure url="$base/download/v$version/Synonym-$version.dmg" length="$length" type="application/octet-stream" sparkle:edSignature="$signature"/>
    </item>
  </channel>
</rss>
XML
}

# Progress of a release, one JSON object per line, for tools that show it (the Claude Code
# release mod reads it). RELEASE_PROGRESS names the file; unset or empty turns the record off.
progress_started=false

json_string() {
  local text="${1//\\/\\\\}"
  text="${text//\"/\\\"}"
  text="${text//$'\n'/ }"
  printf '"%s"' "${text//$'\t'/ }"
}

progress_event() {
  $progress_started || return 0
  printf '{"at":%s,%s}\n' "$(date +%s)" "$1" >> "$RELEASE_PROGRESS"
}

# usage: progress_start <version> <log file>; starts a new record.
progress_start() {
  [[ -n "${RELEASE_PROGRESS:-}" ]] || return 0
  mkdir -p "$(dirname "$RELEASE_PROGRESS")"
  : > "$RELEASE_PROGRESS"
  progress_started=true
  progress_event "\"event\":\"start\",\"version\":$(json_string "$1"),\"pid\":$$,\"log\":$(json_string "$2")"
}

# usage: progress_step <id>; the step that runs from now on. Ids: preflight tests bump package
# verify sign push publish.
progress_step() { progress_event "\"event\":\"step\",\"step\":$(json_string "$1")"; }
progress_skip() { progress_event "\"event\":\"skip\",\"step\":$(json_string "$1")"; }
progress_fail() { progress_event "\"event\":\"fail\",\"message\":$(json_string "$1")"; }
progress_done() { progress_event "\"event\":\"done\",\"url\":$(json_string "$1")"; }
