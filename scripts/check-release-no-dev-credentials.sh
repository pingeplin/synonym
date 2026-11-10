#!/usr/bin/env bash
# Builds the Release configuration and fails when any file in Synonym.app contains the string
# "dev-credentials": `--dev-sign-in` and its credentials file exist only in Debug builds
# (spec 2611.0007, Security Considerations).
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
if grep -rla "dev-credentials" "$app"; then
  echo "check-release: the Release build contains dev-credentials" >&2
  exit 1
fi
echo "check-release: Release build has no dev-credentials"
