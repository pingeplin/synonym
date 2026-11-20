#!/usr/bin/env bash
# Builds core/syn-ffi for arm64 macOS and packages it as Frameworks/SynCore.xcframework
# plus the generated Swift binding in Generated/SynCore/.
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=26.0

repo="$(cd "$(dirname "$0")/.." && pwd)"
core="$repo/core"
target="aarch64-apple-darwin"
library="$core/target/$target/release/libsyn_ffi.a"
staging="$repo/build/syn-core"
headers="$staging/include"
swift_out="$repo/Generated/SynCore"
xcframework="$repo/Frameworks/SynCore.xcframework"

cd "$core"
# Panic messages name the source file of each dependency, which sits in the home directory.
# The remap keeps that directory, and so the account name, out of the app.
RUSTFLAGS="--remap-path-prefix=$HOME=~" cargo build -p syn-ffi --release --target "$target"
"$repo/scripts/check-minos.sh" "$library"

bindgen() {
  cargo run --quiet -p syn-ffi --features bindgen --bin uniffi-bindgen-swift -- "$@"
}

rm -rf "$staging"
mkdir -p "$headers" "$swift_out"
bindgen --swift-sources "$library" "$swift_out"
bindgen --headers --modulemap --module-name syn_ffiFFI \
  --modulemap-filename module.modulemap "$library" "$headers"

rm -rf "$xcframework"
mkdir -p "$(dirname "$xcframework")"
xcodebuild -create-xcframework -library "$library" -headers "$headers" -output "$xcframework"
