# Synonym

Synonym — another word for Synology Drive. Unofficial, homemade, macOS only.

Synonym：Synology Drive 的同義詞。非官方、自製、macOS 專用。

Synonym is a macOS client for Synology Drive. It shows your Drive files in Finder through Apple's File Provider framework. Files are placeholders until you open them, and local changes upload back to the NAS. You can connect with a QuickConnect ID or a direct address. A Rust core uses the Drive HTTP API on DSM, and a thin Swift File Provider extension connects it to Finder. Why: the official desktop app has on-demand sync, but in daily use opening files is slow, sync is not reliable, connections drop, and a large upload blocks all other operations. See [the design doc](docs/designs/2611.0001_macos_drive_client_architecture.md).

Repository / Homebrew cask slug: `synonym-drive`.

## Status

Early development. Done: the core Rust crates (`syno-connect`, `syno-drive`, `drive-model`, `sync-core`), the Rust interface `core/syn-ffi` (`SynCore`), the File Provider extension (`Extension/`) and the menu-bar app (`App/`: sign-in, domain registration, polling, relay consent, certificate trust, and the loopback relay that carries the extension's connections, because macOS denies the extension the local network; see [the relay design](docs/designs/2611.0008_extension_network_relay.md)).

## Build prerequisites

- macOS 26 and Xcode, with the command-line tools.
- [XcodeGen](https://github.com/yonaskolb/XcodeGen) (`brew install xcodegen`).
- Rust from rustup at `/opt/homebrew/opt/rustup/bin` (`brew install rustup`), not Homebrew's `rust`, whose standard library needs a newer macOS (`scripts/check-minos.sh` stops the build). `rust-toolchain.toml` pins the version, the components and the target; rustup installs them on first use.
- A paid Apple Developer team. File Provider extensions need provisioning profiles with an app group and a keychain access group. The build uses `-allowProvisioningUpdates`, and your Mac must be a registered device of the team.
- The app must be in `~/Applications` or `/Applications`. System Settings does not show the extension when the app is in a hidden folder.
- One-time manual step: after the first domain registration, turn on "Synonym" in System Settings → General → Login Items & Extensions → File Providers.
- The Debug build is a separate app, "Synonym Dev" (`tech.radiw.synonym.dev`, `SYNONYM_ID` in `project.yml`), with its own App Group, keychain group, account and icon. It can run next to the release app, and it needs its own sign-in and its own File Providers switch.

## Tests

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
(cd core && cargo test --workspace)
scripts/check-no-trust-all.sh

scripts/build-core.sh
xcodegen generate
xcodebuild test -project Synonym.xcodeproj -scheme Synonym -allowProvisioningUpdates -packageAuthorizationProvider netrc DEVELOPMENT_TEAM=5Q458ND242
shellcheck scripts/*.sh
scripts/check-release-no-dev-credentials.sh
scripts/test-release-lib.sh
```

## Installer

```sh
scripts/package.sh            # dist/Synonym-<version>.dmg, signed with Developer ID, not notarized
scripts/package.sh <profile>  # the same, notarized and stapled (notarytool keychain profile)
```

The version is `MARKETING_VERSION` in `project.yml`. Notarization needs a notarytool keychain profile for team 5Q458ND242, stored once with `xcrun notarytool store-credentials <profile>`; the `sublate` profile on the owner's Mac works. `scripts/build-core.sh` removes the home directory from the Rust library.

The script archives the Release build and exports it with the Developer ID method (`scripts/export-options.plist`); Xcode makes the Developer ID provisioning profiles that the app group and keychain group need. It fails if the app contains a Debug-only action (`scripts/check-no-debug-actions.sh`) or the home directory. [uv](https://docs.astral.sh/uv/) (`brew install uv`) runs the pinned [dmgbuild](https://dmgbuild.readthedocs.io); `scripts/dmg.settings.py` is the drag-to-Applications window layout, and `scripts/dmg-background.tiff` its background, drawn by `scripts/make-dmg-background.swift`. Gatekeeper rejects an image that is not notarized on other Macs.

## Release and updates

```sh
scripts/release.sh 1.2.3               # tests, bump, notarized DMG, appcast, tag v1.2.3, GitHub release
scripts/release.sh 1.2.3 --skip-tests
```

The version is `major.minor.revision`, and the tag is `v<version>`. Only `scripts/release.sh` changes `MARKETING_VERSION`: it commits `chore: Bump version to <version>` and tags that commit, so the tag and the app always agree. `CFBundleVersion` is the same string, because Sparkle compares it. The script stops before it pushes anything when a check fails: not on `main`, changes in the tree, `main` differs from `origin/main`, the tag exists, the version is not newer than the last tag, or the app's version keys differ from the tag. The notarytool profile is `$SYNONYM_NOTARY_PROFILE` (default `sublate`). Each run writes its output to `build/release/release.log` and its steps, one JSON object per line, to `build/release/progress.jsonl` (`RELEASE_PROGRESS` names another file; empty turns it off), for a tool that shows the progress.

The About tab checks for, downloads and installs updates with [Sparkle](https://sparkle-project.org) 2 (spec 2612.0001). The app is sandboxed, so it cannot replace its own bundle; Sparkle's installer service does. Each release uploads `appcast.xml` beside the DMG, and the app reads `https://github.com/pingeplin/synonym/releases/latest/download/appcast.xml`. The Debug build never checks for updates.

Sparkle checks the DMG against an EdDSA key. The private key is in the owner's login keychain (`generate_keys` of `scripts/sparkle-tools.sh`); the public key is `SPARKLE_PUBLIC_KEY` in `project.yml`. If the private key is lost, installed copies can no longer update, so keep a backup: `build/sparkle-tools/bin/generate_keys -x <file>`. `scripts/test-release-lib.sh` tests the version and appcast functions.

`scripts/e2e.sh` is the end-to-end test against a NAS and Finder (the live scenarios of spec 2611.0006 and of spec 2611.0008). It changes the real environment: it installs `~/Applications/Synonym.app`, registers the File Provider domain `synonym` with the test account from `HM_TEST_ENV_FILE` (default `.env`), runs a Debug-only `--serve` instance of the app for the extension's relay, and writes one `/mydrive/hm-test-<16 hex>/` folder, which it deletes before it signs out. The "Relay speed is at least 90 percent" scenario moves 200 MiB several times to compare the relay with a direct connection.

## License

License: TBD.

---

Not affiliated with Synology Inc. Synology and Synology Drive are trademarks of Synology Inc.
