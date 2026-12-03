#!/usr/bin/env bash
# Puts Sparkle's command-line tools (sign_update, generate_keys) in build/sparkle-tools/bin and
# prints that folder. The release archive is checked against a pinned sha256 before it is opened.
# Keep SPARKLE_VERSION equal to the exact version of the Sparkle package in project.yml.
set -euo pipefail

SPARKLE_VERSION=2.10.1
SPARKLE_SHA256=1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27

repo="$(cd "$(dirname "$0")/.." && pwd)"
tools="$repo/build/sparkle-tools"
bin="$tools/bin"
marker="$tools/.version"

if [[ -x "$bin/sign_update" && "$(cat "$marker" 2>/dev/null)" == "$SPARKLE_VERSION" ]]; then
  echo "$bin"
  exit 0
fi

rm -rf "$tools"
mkdir -p "$tools"
archive="$tools/Sparkle-$SPARKLE_VERSION.tar.xz"
curl -sSLf -o "$archive" \
  "https://github.com/sparkle-project/Sparkle/releases/download/$SPARKLE_VERSION/Sparkle-$SPARKLE_VERSION.tar.xz"
if [[ "$(shasum -a 256 "$archive" | cut -d ' ' -f 1)" != "$SPARKLE_SHA256" ]]; then
  echo "sparkle-tools: Sparkle-$SPARKLE_VERSION.tar.xz does not match its pinned sha256" >&2
  rm -rf "$tools"
  exit 1
fi
tar -xf "$archive" -C "$tools" ./bin/sign_update ./bin/generate_keys
rm "$archive"
echo "$SPARKLE_VERSION" > "$marker"
echo "$bin"
