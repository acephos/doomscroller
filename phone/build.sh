#!/bin/bash
# Builds the phone app and puts it where `doom-remote` serves it: http://THE-MAC:7666/doom.apk
# Follows Rune's scripts/android-run.sh, which only builds Rune's own examples.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")"
sdk=${ANDROID_HOME:-$HOME/Storage/agent/android-sdk} rune=${RUNE:-$HOME/Projects/rune-doom}
export JAVA_HOME=${JAVA_HOME:-/usr/lib/jvm/java-17-openjdk}
newest() { ls -d "$1"/*/ | sort -V | tail -1; }
tools=$(newest "$sdk/build-tools") jar=$(newest "$sdk/platforms")android.jar
ndk=$(newest "$sdk/ndk")toolchains/llvm/prebuilt/linux-x86_64/bin
export CC_aarch64_linux_android=$ndk/aarch64-linux-android26-clang AR_aarch64_linux_android=$ndk/llvm-ar
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$CC_aarch64_linux_android
# The APK is public: its panic messages name files without this computer's folders.
remap="--remap-path-prefix=$HOME=/build --remap-path-prefix=$(cd ../.. && pwd)=/src --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C force-unwind-tables=no -C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,--gc-sections $remap"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$HOME/Projects/.doom-target/phone}

if [[ -z ${PREBUILT_SO:-} ]]; then
  nice cargo build --release --lib --target aarch64-linux-android
  PREBUILT_SO=$CARGO_TARGET_DIR/aarch64-linux-android/release/libdoom_phone.so
fi
out=$CARGO_TARGET_DIR/apk; rm -rf "$out"; mkdir -p "$out/apk/lib/arm64-v8a" "$out/dex"
cp "$PREBUILT_SO" "$out/apk/lib/arm64-v8a/libdoom_phone.so"
"$tools/aapt2" compile --dir res -o "$out/res.zip"
"$tools/aapt2" link -I "$jar" --manifest AndroidManifest.xml --proguard "$out/aapt.pro" -o "$out/raw.apk" "$out/res.zip"
kotlinc -cp "$jar" -jvm-target 11 -d "$out/classes.jar" "$rune"/crates/rune/android/src/main/java/dev/rune/*.kt 2>&1 | grep -v '^warning' || true
stdlib=/usr/share/kotlin/lib/kotlin-stdlib.jar
"$JAVA_HOME/bin/java" -cp "$tools/lib/d8.jar" com.android.tools.r8.R8 --release --lib "$jar" --min-api 26 \
  --output "$out/dex" --pg-conf "$out/aapt.pro" --pg-conf "$rune/crates/rune/android/proguard-rules.pro" "$out/classes.jar" "$stdlib"
cp "$out"/dex/*.dex "$out/apk/"
# The library is stored as it is, so Android maps it straight from the file instead of unpacking it.
(cd "$out/apk" && zip -q ../raw.apk ./*.dex && zip -q -0 ../raw.apk lib/arm64-v8a/*.so)
"$tools/zipalign" -f -P 16 4 "$out/raw.apk" "$out/aligned.apk"
# The same key every time, or the phone refuses the update.
key=$HOME/.local/share/doomscroller/phone.keystore
[[ -f $key ]] || "$JAVA_HOME/bin/keytool" -genkeypair -noprompt -keystore "$key" -storepass android -keypass android \
  -alias doom -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Doom remote" 2>/dev/null
"$tools/apksigner" sign --ks "$key" --ks-pass pass:android --out "$HOME/.local/share/doomscroller/doom.apk" "$out/aligned.apk"
ls -lh "$HOME/.local/share/doomscroller/doom.apk"
