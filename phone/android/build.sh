#!/usr/bin/env bash
# Builds the app (.apk) with the Android SDK's own tools, without Gradle: android/build.sh <aarch64|x86_64> [debug]
#
# Needs ANDROID_HOME, JAVA_HOME and Hyperpane beside this repository, as for the window on the PC. The result is
# <target>/android/hearth-<arch>.apk, signed with a debug key made here the first time: for trying it, not for a store.
# With "debug" a computer on the cable can read what the app keeps, its key to the PC included: never give that one away.
set -euo pipefail
arch=$1
case ${2:-} in debug) debug=--debug-mode ;; '') debug='' ;; *) echo "unknown: $2" >&2; exit 2 ;; esac
cd "$(dirname "$0")/.."
hyperpane=../../hyperpane/android/java
newest() { ls -d "$1"/* | sort -V | tail -1; }
tools=$(newest "$ANDROID_HOME/build-tools")
platform=$(newest "$ANDROID_HOME/platforms")/android.jar
ndk=$(newest "$ANDROID_HOME/ndk")
clang=$(ls -d "$ndk"/toolchains/llvm/prebuilt/*)/bin
case $arch in aarch64) abi=arm64-v8a ;; x86_64) abi=x86_64 ;; *) echo "unknown: $arch" >&2; exit 2 ;; esac
case $(uname -s) in MINGW* | MSYS*) cmd=.cmd bat=.bat exe=.exe ;; *) cmd='' bat='' exe='' ;; esac
target=$arch-linux-android
out=${CARGO_TARGET_DIR:-target}/android
work=$out/work-$arch
rm -rf "$work" && mkdir -p "$work/classes" "$work/apk/lib/$abi"

# The library. Its pages are aligned for phones with 16 KB ones. aws-lc is C: it needs the compiler too.
low=$(echo "$target" | tr - _) up=$(echo "$target" | tr 'a-z-' 'A-Z_')
export "CARGO_TARGET_${up}_LINKER=$clang/${target}30-clang$cmd"
export "CARGO_TARGET_${up}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384"
export "CC_$low=$clang/${target}30-clang$cmd" "CXX_$low=$clang/${target}30-clang++$cmd" "AR_$low=$clang/llvm-ar$exe"
export AWS_LC_SYS_CMAKE_BUILDER=0 ANDROID_NDK_HOME=$ndk
"${CARGO:-cargo}" rustc --release --offline --locked --lib --crate-type cdylib --target "$target"
cp "${CARGO_TARGET_DIR:-target}/$target/release/libhearth_phone.so" "$work/apk/lib/$abi/"

# The Java layer: Hyperpane's and the app's own.
"$JAVA_HOME/bin/javac$exe" -Xlint:all -Werror --release 17 -cp "$platform" -d "$work/classes" $hyperpane/dev/hyperpane/*.java android/java/dev/hearth/phone/*.java
"$tools/d8$bat" --release --min-api 30 --lib "$platform" --output "$work/apk" $(find "$work/classes" -name '*.class')

key=$out/debug.keystore
[ -f "$key" ] || "$JAVA_HOME/bin/keytool$exe" -genkeypair -keystore "$key" -storepass android -keypass android -alias debug -keyalg EC -validity 10000 -dname "CN=Hearth debug" 2> /dev/null

"$tools/aapt2$exe" compile --dir android/res -o "$work/res.zip"
"$tools/aapt2$exe" link $debug -o "$work/bare.apk" -I "$platform" --manifest android/AndroidManifest.xml "$work/res.zip"
(cd "$work/apk" && "$JAVA_HOME/bin/jar$exe" --update --no-compress --no-manifest --file ../bare.apk classes.dex lib)
"$tools/zipalign$exe" -P 16 -f 4 "$work/bare.apk" "$work/aligned.apk"
"$tools/apksigner$bat" sign --ks "$key" --ks-pass pass:android --out "$out/hearth-$arch.apk" "$work/aligned.apk"
"$tools/apksigner$bat" verify "$out/hearth-$arch.apk"
[ -n "$debug" ] || ! "$tools/aapt2$exe" dump badging "$out/hearth-$arch.apk" | grep -q application-debuggable || { echo "a computer could read what it keeps" >&2; exit 1; }
echo "$out/hearth-$arch.apk"
