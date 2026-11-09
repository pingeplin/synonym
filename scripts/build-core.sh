#!/usr/bin/env bash
# Builds core/hm-ffi for arm64 macOS and packages it as Frameworks/HMCore.xcframework
# plus the generated Swift binding in Generated/HMCore/.
set -euo pipefail

export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:$PATH"
export MACOSX_DEPLOYMENT_TARGET=26.0

repo="$(cd "$(dirname "$0")/.." && pwd)"
core="$repo/core"
target="aarch64-apple-darwin"
library="$core/target/$target/release/libhm_ffi.a"
staging="$repo/build/hm-core"
headers="$staging/include"
swift_out="$repo/Generated/HMCore"
xcframework="$repo/Frameworks/HMCore.xcframework"

cd "$core"
cargo build -p hm-ffi --release --target "$target"

bindgen() {
  cargo run --quiet -p hm-ffi --features bindgen --bin uniffi-bindgen-swift -- "$@"
}

rm -rf "$staging"
mkdir -p "$headers" "$swift_out"
bindgen --swift-sources "$library" "$swift_out"
bindgen --headers --modulemap --module-name hm_ffiFFI \
  --modulemap-filename module.modulemap "$library" "$headers"

rm -rf "$xcframework"
mkdir -p "$(dirname "$xcframework")"
xcodebuild -create-xcframework -library "$library" -headers "$headers" -output "$xcframework"
