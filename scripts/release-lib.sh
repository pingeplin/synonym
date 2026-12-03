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
