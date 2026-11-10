#!/usr/bin/env bash
# Builds the Release configuration and fails when any file in Synonym.app contains a string of a
# Debug-only action: "dev-credentials" (`--dev-sign-in`, spec 2611.0007), "--serve" and
# "serve-log" (the relay-only action of spec 2611.0008).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
derived="$repo/build/ReleaseCheck"
log="$repo/build/release-check.log"

mkdir -p "$repo/build"
"$repo/scripts/build-core.sh" > "$log" 2>&1
(cd "$repo" && xcodegen generate --quiet)
xcodebuild -project "$repo/Synonym.xcodeproj" -scheme Synonym -configuration Release -derivedDataPath "$derived" \
  -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM=5Q458ND242 build >> "$log" 2>&1

app="$derived/Build/Products/Release/Synonym.app"
[[ -d $app ]] || { echo "check-release: no Release build at $app" >&2; exit 1; }
status=0
for debug_only in "dev-credentials" "--serve" "serve-log"; do
  if grep -rla -e "$debug_only" "$app"; then
    echo "check-release: the Release build contains $debug_only" >&2
    status=1
  fi
done
if ((status == 0)); then
  echo "check-release: Release build has no dev-credentials, --serve or serve-log"
fi
exit "$status"
