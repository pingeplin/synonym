#!/usr/bin/env bash
# Builds the Release configuration and fails when Synonym.app contains a string of a Debug-only
# action (scripts/check-no-debug-actions.sh).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
derived="$repo/build/ReleaseCheck"
log="$repo/build/release-check.log"

mkdir -p "$repo/build"
"$repo/scripts/build-core.sh" > "$log" 2>&1
(cd "$repo" && xcodegen generate --quiet)
xcodebuild -project "$repo/Synonym.xcodeproj" -scheme Synonym -configuration Release -derivedDataPath "$derived" -packageAuthorizationProvider netrc \
  -allowProvisioningUpdates -allowProvisioningDeviceRegistration DEVELOPMENT_TEAM=5Q458ND242 build >> "$log" 2>&1

"$repo/scripts/check-no-debug-actions.sh" "$derived/Build/Products/Release/Synonym.app"
