#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Android/Sdk}
bash native/build.sh
gradle assembleDebug assembleRelease --max-workers=3 "$@"
key=$HOME/.local/share/rune-vault
mkdir -p "$key"
umask 077
if [[ ! -f $key/sign.jks ]]; then
  openssl rand -hex 32 > "$key/pw"
  keytool -genkeypair -keystore "$key/sign.jks" -alias vault -keyalg RSA -keysize 3072 -validity 10000 -dname "CN=Rune Vault" -storepass:file "$key/pw" -keypass:file "$key/pw"
fi
tool=$ANDROID_HOME/build-tools/35.0.0/apksigner
"$tool" sign --ks "$key/sign.jks" --ks-pass "file:$key/pw" --v4-signing-enabled false --out RuneVault.apk build/outputs/apk/release/*unsigned.apk
"$tool" verify RuneVault.apk
