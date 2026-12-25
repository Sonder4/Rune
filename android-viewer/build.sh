#!/usr/bin/env bash
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
SDK=${ANDROID_HOME:-$HOME/Android/Sdk}; BT=$SDK/build-tools/35.0.0; JAR=$SDK/platforms/android-36/android.jar
export JAVA_HOME=${JAVA_HOME:-$(dirname "$(dirname "$(readlink -f "$(command -v javac)")")")}; export PATH=$JAVA_HOME/bin:$PATH
cd "$HERE"
B=$(mktemp -d)
trap 'rm -rf "$B"' EXIT
mkdir "$B/classes" "$B/dex"
bash native/build-native.sh "$B"
cp -R ../android-common/res "$B/res"
cp -R res/. "$B/res/"
mkdir -p "$B/res/drawable-nodpi"
cp ../assets/rune-source.png "$B/res/drawable-nodpi/rune_dog.png"
"$BT/aapt2" compile --dir "$B/res" -o "$B/res.zip"
"$BT/aapt2" link -o "$B/base.apk" -I "$JAR" --java "$B" -A assets --manifest "$HERE/AndroidManifest.xml" \
  --min-sdk-version 26 --target-sdk-version 35 \
  --version-code $(( $(date +%s) / 60 )) --version-name 1.4.0 "$B/res.zip"
javac -encoding UTF-8 -source 8 -target 8 -classpath "$JAR" -Xlint:-options -d "$B/classes" FrameBudget.java Gpu.java Viewer.java Foil.java Floating.java "$B/art/rune/cards/R.java"
"$BT/d8" --release --min-api 26 --lib "$JAR" --output "$B/dex" $(find "$B/classes" -name '*.class')
cp "$B/base.apk" "$B/unsigned.apk"
python3 -c "import sys,zipfile; z=zipfile.ZipFile(sys.argv[1],'a',zipfile.ZIP_DEFLATED); z.write(sys.argv[2],'classes.dex'); z.close()" "$B/unsigned.apk" "$B/dex/classes.dex"
(cd "$B" && zip -q -r unsigned.apk lib)
"$BT/zipalign" -p -f 4 "$B/unsigned.apk" "$B/aligned.apk"

# Signing key: made once and kept. An update only installs over the old app if it is signed with the same key.
K=$HOME/.local/share/rune-viewer; mkdir -p "$K"; KS=$K/release.jks; PW=$K/password
if [ ! -f "$KS" ]; then
  (umask 077; printf '%s' "$(head -c 18 /dev/urandom | base64 | tr -d '/+=\n')" > "$PW")
  keytool -genkeypair -keystore "$KS" -alias gift -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=Rune Viewer" -storepass:file "$PW" -keypass:file "$PW" > /dev/null
fi
OUT=$HERE/RuneCard.apk
"$BT/apksigner" sign --v4-signing-enabled false --ks "$KS" --ks-key-alias gift --ks-pass "file:$PW" --out "$OUT" "$B/aligned.apk"
"$BT/apksigner" verify "$OUT"
echo "已生成 $OUT（$(du -h "$OUT" | cut -f1)）"
