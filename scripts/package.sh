#!/usr/bin/env bash
# Archives the Release build, exports it signed with Developer ID (Xcode makes the Developer ID
# provisioning profiles that the app group and keychain group need), and packs it into
# dist/Synonym-<version>.dmg: a signed disk image that opens on the app beside an Applications
# shortcut. dmgbuild writes the window layout itself, so no Finder scripting is involved.
# With a notarytool keychain profile, the app and the image are notarized and stapled.
# Without one, Gatekeeper rejects the image on other Macs.
#
# usage: package.sh [notary profile]
set -euo pipefail

DMGBUILD_VERSION=1.6.7
IDENTITY="Developer ID Application: YingPing Lin (5Q458ND242)"

profile="${1:-}"
repo="$(cd "$(dirname "$0")/.." && pwd)"
here="$repo/scripts"
work="$repo/build/package"
log="$work/build.log"
archive="$work/Synonym.xcarchive"
exported="$work/export"
app="$exported/Synonym.app"
trap 'echo "package: failed, see $log" >&2' ERR

notarize() {
  xcrun notarytool submit "$1" --keychain-profile "$profile" --wait
}

rm -rf "$work"
mkdir -p "$work" "$repo/dist"

# The core comes first: the target's pre-build script refreshes the headers only after Xcode has
# copied the old ones.
"$here/build-core.sh" > "$log" 2>&1
(cd "$repo" && xcodegen generate --quiet)
xcodebuild archive -project "$repo/Synonym.xcodeproj" -scheme Synonym -configuration Release \
  -archivePath "$archive" -allowProvisioningUpdates DEVELOPMENT_TEAM=5Q458ND242 >> "$log" 2>&1
xcodebuild -exportArchive -archivePath "$archive" -exportOptionsPlist "$here/export-options.plist" \
  -exportPath "$exported" -allowProvisioningUpdates >> "$log" 2>&1

codesign --verify --deep --strict "$app"
"$here/check-no-debug-actions.sh" "$app"
if grep -rlF "$HOME" "$app"; then
  echo "package: the app contains the home directory $HOME" >&2
  exit 1
fi

version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")"
dmg="$repo/dist/Synonym-$version.dmg"

if [[ -n "$profile" ]]; then
  ditto -c -k --keepParent "$app" "$work/app.zip"
  notarize "$work/app.zip"
  xcrun stapler staple "$app"
fi

rm -f "$dmg"
uvx --from "dmgbuild==$DMGBUILD_VERSION" dmgbuild \
  -s "$here/dmg.settings.py" -D app="$app" -D background="$here/dmg-background.tiff" Synonym "$dmg" >> "$log" 2>&1
codesign --timestamp --sign "$IDENTITY" "$dmg"

if [[ -n "$profile" ]]; then
  notarize "$dmg"
  xcrun stapler staple "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
fi
echo "Packaged $dmg"
