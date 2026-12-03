#!/usr/bin/env bash
# Publishes Synonym <version> on GitHub: bumps the version in project.yml and commits it, builds
# the notarized disk image (scripts/package.sh), signs it for Sparkle, writes dist/appcast.xml,
# tags the bump commit v<version>, pushes main and the tag, and creates the GitHub release with
# the disk image and the appcast. Nothing is pushed until every earlier step has passed.
#
# usage: release.sh <major.minor.revision> [--skip-tests]
# The notarytool keychain profile is $SYNONYM_NOTARY_PROFILE (default: sublate).
set -Eeuo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/release-lib.sh
source "$repo/scripts/release-lib.sh"

version="${1:-}"
skip_tests=false
[[ "${2:-}" == "--skip-tests" ]] && skip_tests=true
profile="${SYNONYM_NOTARY_PROFILE:-sublate}"
tag="v$version"
dmg="$repo/dist/Synonym-$version.dmg"
appcast="$repo/dist/appcast.xml"
exported="$repo/build/package/export/Synonym.app"
bumped=false

on_error() {
  echo "release: failed; nothing was pushed." >&2
  if $bumped; then
    echo "release: to drop the version commit: git -C \"$repo\" reset --hard HEAD~1" >&2
  fi
}
trap on_error ERR

die() {
  echo "release: $*" >&2
  on_error
  exit 1
}

cd "$repo"
valid_version "$version" || die "usage: release.sh <major.minor.revision> [--skip-tests]"

[[ "$(git branch --show-current)" == main ]] || die "not on main"
[[ -z "$(git status --porcelain)" ]] || die "the working tree has changes"
git fetch --quiet --tags origin
[[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] || die "main differs from origin/main"
git rev-parse -q --verify "refs/tags/$tag" > /dev/null && die "tag $tag exists"
[[ -z "$(git ls-remote --tags origin "refs/tags/$tag")" ]] || die "tag $tag exists on origin"
latest="$(git tag --list 'v*' | latest_version)"
if [[ -n "$latest" ]] && ! version_gt "$version" "$latest"; then
  die "$version is not newer than $latest"
fi
gh auth status > /dev/null 2>&1 || die "gh is not signed in"

tools="$("$repo/scripts/sparkle-tools.sh")"
public_key="$(awk '$1 == "SPARKLE_PUBLIC_KEY:" { print $2 }' project.yml)"
[[ "$("$tools/generate_keys" -p 2>/dev/null)" == "$public_key" ]] \
  || die "the keychain has no Sparkle key that matches SPARKLE_PUBLIC_KEY in project.yml"
# Signing asks the keychain for the private key; a refused dialog stops the release here.
probe="$(mktemp)"
if ! probe_signature="$("$tools/sign_update" -p "$probe")" \
  || ! "$tools/sign_update" --verify "$probe" "$probe_signature"; then
  rm -f "$probe"
  die "sign_update cannot sign with the keychain's Sparkle key"
fi
rm -f "$probe"

if ! $skip_tests; then
  export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
  echo "release: testing"
  (cd core && cargo test --workspace --quiet)
  scripts/check-no-trust-all.sh
  scripts/test-release-lib.sh
  scripts/build-core.sh > /dev/null
  xcodegen generate --quiet
  xcodebuild test -project Synonym.xcodeproj -scheme Synonym -allowProvisioningUpdates -packageAuthorizationProvider netrc \
    DEVELOPMENT_TEAM=5Q458ND242 -quiet
fi

echo "release: version $version"
# The first release can tag the version project.yml already has; then there is nothing to commit.
if [[ "$(awk '$1 == "MARKETING_VERSION:" { print $2 }' project.yml)" != "$version" ]]; then
  sed -i '' -E "s/^(    MARKETING_VERSION: ).*/\1$version/" project.yml
  [[ "$(awk '$1 == "MARKETING_VERSION:" { print $2 }' project.yml)" == "$version" ]] \
    || die "could not set MARKETING_VERSION in project.yml"
  git commit --quiet -m "chore: Bump version to $version" project.yml
  bumped=true
fi

scripts/package.sh "$profile"

for plist in "$exported/Contents/Info.plist" \
  "$exported/Contents/PlugIns/FileProviderExtension.appex/Contents/Info.plist"; do
  for key in CFBundleShortVersionString CFBundleVersion; do
    actual="$(/usr/libexec/PlistBuddy -c "Print :$key" "$plist")"
    [[ "$actual" == "$version" ]] || die "$key in $plist is $actual, not $version"
  done
done

signature="$("$tools/sign_update" -p "$dmg")"
write_appcast "$version" "$(stat -f %z "$dmg")" "$signature" > "$appcast"
xmllint --noout "$appcast"

git tag -a "$tag" -m "Synonym $version"
git push --quiet --atomic origin main "$tag"
trap - ERR
if ! gh release create "$tag" "$dmg" "$appcast" --repo "$RELEASE_REPO" --title "Synonym $version" --generate-notes; then
  echo "release: pushed $tag, but the GitHub release was not created. Rerun:" >&2
  echo "  gh release create $tag \"$dmg\" \"$appcast\" --repo $RELEASE_REPO --title \"Synonym $version\" --generate-notes" >&2
  exit 1
fi
echo "release: published https://github.com/$RELEASE_REPO/releases/tag/$tag"
