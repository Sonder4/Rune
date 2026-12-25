#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export PATH="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}/toolchains/llvm/prebuilt/linux-x86_64/bin:$PATH"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=aarch64-linux-android29-clang
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER=x86_64-linux-android29-clang
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/rune-vault}"
cargo test --locked
cargo build --locked --release --target aarch64-linux-android --target x86_64-linux-android
for arch in arm64-v8a x86_64; do
 target=${arch/arm64-v8a/aarch64}-linux-android
 mkdir -p "../src/main/jniLibs/$arch"
 cp "$CARGO_TARGET_DIR/$target/release/libruneotp.so" "../src/main/jniLibs/$arch/"
done
