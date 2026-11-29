#!/usr/bin/env bash
# Build the Rust egui/JNI crate for each Android ABI and place the .so into
# app/src/main/jniLibs so AGP packages it. Invoked by the Gradle `cargoBuild`
# task. cargo-ndk 4.1.2 panics on NDK 29, so we drive cargo + the NDK clang
# linker directly.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
RUST_DIR="$HERE/rust"
JNILIBS="$HERE/app/src/main/jniLibs"
API=24

# Locate the NDK.
NDK="${ANDROID_NDK_HOME:-}"
if [ -z "$NDK" ]; then
  SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
  if [ -d "$SDK/ndk" ]; then
    NDK="$SDK/ndk/$(ls "$SDK/ndk" | sort -V | tail -1)"
  fi
fi
if [ -z "$NDK" ] || [ ! -d "$NDK" ]; then
  echo "build_rust.sh: NDK not found — set ANDROID_NDK_HOME or install one under \$ANDROID_HOME/ndk" >&2
  exit 1
fi

HOST="$(uname | tr '[:upper:]' '[:lower:]')-x86_64"
BIN="$NDK/toolchains/llvm/prebuilt/$HOST/bin"

build() { # <rust-target> <android-abi>
  local target="$1" abi="$2"
  local upper uscore linker
  upper="$(echo "$target" | tr 'a-z-' 'A-Z_')"
  uscore="${target//-/_}"
  linker="$BIN/${target}${API}-clang"
  if [ ! -x "$linker" ]; then
    echo "build_rust.sh: linker not found: $linker" >&2
    exit 1
  fi
  echo ">> cargo build $target -> jniLibs/$abi"
  export "CARGO_TARGET_${upper}_LINKER=$linker"
  export "CC_${uscore}=$linker"
  export "AR_${uscore}=$BIN/llvm-ar"
  ( cd "$RUST_DIR" && cargo build --release --target "$target" )
  mkdir -p "$JNILIBS/$abi"
  cp "$RUST_DIR/target/$target/release/libyoink_android.so" "$JNILIBS/$abi/"
}

build x86_64-linux-android  x86_64
build aarch64-linux-android arm64-v8a

echo "build_rust.sh: done"
find "$JNILIBS" -name '*.so' -exec ls -lh {} \;
