# Synonym

Synonym — another word for Synology Drive. Unofficial, homemade, macOS only.

Synonym：Synology Drive 的同義詞。非官方、自製、macOS 專用。

Synonym is a macOS client for Synology Drive. It shows your Drive files in Finder through Apple's File Provider framework. Files are placeholders until you open them, and local changes upload back to the NAS. You can connect with a QuickConnect ID or a direct address. A Rust core uses the Drive HTTP API on DSM, and a thin Swift File Provider extension connects it to Finder. Why: the official desktop app has on-demand sync, but in daily use opening files is slow, sync is not reliable, connections drop, and a large upload blocks all other operations. See [the design doc](docs/designs/2611.0001_macos_drive_client_architecture.md).

Repository / Homebrew cask slug: `synonym-drive`.

## Status

Early development. Done: the core Rust crates (`syno-connect`, `syno-drive`, `drive-model`, `sync-core`) and a File Provider spike (`App/`, `Extension/`, `core/syn-ffi`) that proves the extension, the shared keychain and the Rust bridge. There is no usable app yet.

## Build prerequisites

- macOS 26 and Xcode, with the command-line tools.
- [XcodeGen](https://github.com/yonaskolb/XcodeGen) (`brew install xcodegen`).
- A Rust toolchain from rustup at `/opt/homebrew/opt/rustup/bin` (`brew install rustup`), with the target `aarch64-apple-darwin`.
- A paid Apple Developer team. File Provider extensions need provisioning profiles with an app group and a keychain access group. The build uses `-allowProvisioningUpdates`, and your Mac must be a registered device of the team.
- The app must be in `~/Applications` or `/Applications`. System Settings does not show the extension when the app is in a hidden folder.
- One-time manual step: after the first domain registration, turn on "Synonym" in System Settings → General → Login Items & Extensions → File Providers.

## Tests

```sh
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
(cd core && cargo test --workspace)
scripts/check-no-trust-all.sh

scripts/build-core.sh
xcodegen generate
xcodebuild test -project Synonym.xcodeproj -scheme SharedTests
```

`scripts/spike/e2e.sh` is the end-to-end test of the File Provider spike. It changes the real environment: it installs `~/Applications/Synonym.app` and registers a File Provider domain.

## License

License: TBD.

---

Not affiliated with Synology Inc. Synology and Synology Drive are trademarks of Synology Inc.
