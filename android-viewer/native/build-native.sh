set -eu
cd "$(dirname "$0")"
SDK=${ANDROID_HOME:-$HOME/Android/Sdk}
NDK=${ANDROID_NDK_HOME:-$SDK/ndk/28.2.13676358}
export PATH=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin:$PATH
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=aarch64-linux-android26-clang
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER=x86_64-linux-android26-clang
export CARGO_TARGET_DIR=${XDG_CACHE_HOME:-$HOME/.cache}/runefoil
cargo build --locked --release --target aarch64-linux-android --target x86_64-linux-android
for arch in arm64-v8a x86_64; do
 target=${arch/arm64-v8a/aarch64}-linux-android
 mkdir -p "$1/lib/$arch"
 cp "$CARGO_TARGET_DIR/$target/release/librunefoil.so" "$1/lib/$arch/"
done
