#!/usr/bin/env bash
# Builds the app (.apk) with the Android SDK's own tools, without Gradle:
#   android/build.sh <aarch64|x86_64> [debug|unsigned|release]
#
# Needs ANDROID_HOME, JAVA_HOME and Rust's target for Android. The result is in <target>/android:
#   (nothing)  hearth-<arch>.apk, signed with a debug key made here the first time: for trying it, not for a store.
#   debug      the same, but a computer on the cable can read what the app keeps, its key to the PC included: never give that
#              one away.
#   unsigned   hearth-<arch>-unsigned.apk, for android/sign.sh. Nothing secret is needed.
#   release    hearth-<arch>-release.apk, signed with your own key: android/sign.sh says what it needs.
set -euo pipefail
usage() { echo "usage: build.sh <aarch64|x86_64> [debug|unsigned|release]" >&2; exit 2; }
[ $# -ge 1 ] && [ $# -le 2 ] || usage
arch=$1 kind=${2:-trial}
case $arch in aarch64) abi=arm64-v8a ;; x86_64) abi=x86_64 ;; *) usage ;; esac
debug=''
case $kind in trial | unsigned | release) ;; debug) debug=--debug-mode ;; *) usage ;; esac
# A path from the caller's folder means nothing after the next line.
if [ -n "${HEARTH_ANDROID_KEYSTORE:-}" ] && [ -f "$HEARTH_ANDROID_KEYSTORE" ]; then
    export HEARTH_ANDROID_KEYSTORE="$(cd "$(dirname "$HEARTH_ANDROID_KEYSTORE")" && pwd)/$(basename "$HEARTH_ANDROID_KEYSTORE")"
fi
cd "$(dirname "$0")/.."

# Known before the long build, not after it.
if [ "$kind" = release ]; then
    for name in HEARTH_ANDROID_KEYSTORE HEARTH_ANDROID_KEY_ALIAS HEARTH_ANDROID_STORE_PASS; do
        [ -n "${!name:-}" ] || { echo "$name is not set: android/sign.sh says what it is" >&2; exit 1; }
    done
    [ -f "$HEARTH_ANDROID_KEYSTORE" ] || { echo "HEARTH_ANDROID_KEYSTORE names no file" >&2; exit 1; }
fi

# With a Hyperpane of your own Cargo.lock cannot stay as it is, and the app is for trying only.
locked=--locked
if [ -f .cargo/hyperpane-local.toml ] || [ -f ../.cargo/hyperpane-local.toml ]; then
    case $kind in unsigned | release) echo "remove .cargo/hyperpane-local.toml to build an app for people" >&2; exit 1 ;; esac
    locked=''
fi
# What is built runs programs of its own: they are not given the passwords.
crate() { env -u HEARTH_ANDROID_STORE_PASS -u HEARTH_ANDROID_KEY_PASS "${CARGO:-cargo}" "$@"; }

# The newest one in a folder that is finished: no beta, no release candidate, no extension of a platform. Also in sign.sh.
newest() {
    local path name found
    found=$(for path in "$1"/*; do
        name=${path##*/}
        case $name in *beta* | *rc* | *ext*) ;; *[0-9]*) echo "$name" ;; esac
    done | sort -V | tail -n 1)
    [ -n "$found" ] || { echo "nothing to use in $1" >&2; return 1; }
    echo "$1/$found"
}
tools=$(newest "$ANDROID_HOME/build-tools")
platform=$(newest "$ANDROID_HOME/platforms")/android.jar
ndk=$(newest "$ANDROID_HOME/ndk")
clang=$(ls -d "$ndk"/toolchains/llvm/prebuilt/*)/bin
case $(uname -s) in MINGW* | MSYS*) cmd=.cmd bat=.bat exe=.exe ;; *) cmd='' bat='' exe='' ;; esac
target=$arch-linux-android
out=${CARGO_TARGET_DIR:-target}/android
work=$out/work-$arch
rm -rf "$work" && mkdir -p "$work/classes" "$work/apk/lib/$abi"

# Everything is fetched here, so that the build itself needs no network.
crate fetch $locked
# Hyperpane's own folder, wherever cargo keeps it: the first manifest named after the package's own name.
hyperpane=$(crate metadata --format-version 1 --offline $locked | tr '{' '\n' | awk '
    index($0, "\"name\":\"hyperpane\",\"version\":") == 1 { mine = 1 }
    mine && match($0, /"manifest_path":"[^"]*"/) { print substr($0, RSTART + 17, RLENGTH - 18); mine = 0 }')
hyperpane=${hyperpane//\\\\//}
hyperpane=${hyperpane%/Cargo.toml}/android/java
[ -d "$hyperpane/dev/hyperpane" ] || { echo "Hyperpane's Java files are not in $hyperpane" >&2; exit 1; }

# The library. Its pages are aligned for phones with 16 KB ones. aws-lc is C: it needs the compiler too.
low=$(echo "$target" | tr - _) up=$(echo "$target" | tr 'a-z-' 'A-Z_')
export "CARGO_TARGET_${up}_LINKER=$clang/${target}30-clang$cmd"
export "CARGO_TARGET_${up}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384"
export "CC_$low=$clang/${target}30-clang$cmd" "CXX_$low=$clang/${target}30-clang++$cmd" "AR_$low=$clang/llvm-ar$exe"
export AWS_LC_SYS_CMAKE_BUILDER=0 ANDROID_NDK_HOME=$ndk
crate rustc --release --offline $locked --lib --crate-type cdylib --target "$target"
cp "${CARGO_TARGET_DIR:-target}/$target/release/libhearth_phone.so" "$work/apk/lib/$abi/"

# The Java layer: Hyperpane's and the app's own.
"$JAVA_HOME/bin/javac$exe" -Xlint:all -Werror --release 17 -cp "$platform" -d "$work/classes" "$hyperpane"/dev/hyperpane/*.java android/java/dev/hearth/phone/*.java
"$tools/d8$bat" --release --min-api 30 --lib "$platform" --output "$work/apk" $(find "$work/classes" -name '*.class')

"$tools/aapt2$exe" compile --dir android/res -o "$work/res.zip"
"$tools/aapt2$exe" link $debug -o "$work/bare.apk" -I "$platform" --manifest android/AndroidManifest.xml "$work/res.zip"
(cd "$work/apk" && "$JAVA_HOME/bin/jar$exe" --update --no-compress --no-manifest --file ../bare.apk classes.dex lib)
"$tools/zipalign$exe" -P 16 -f 4 "$work/bare.apk" "$work/aligned.apk"
# Read whole before it is looked through: a search that ends early would hide what it found.
about=$("$tools/aapt2$exe" dump badging "$work/aligned.apk")
case $kind:$about in
debug:*) ;;
*application-debuggable*) echo "a computer could read what it keeps" >&2; exit 1 ;;
esac

case $kind in
unsigned)
    apk=$out/hearth-$arch-unsigned.apk
    cp "$work/aligned.apk" "$apk"
    ;;
release)
    apk=$out/hearth-$arch-release.apk
    bash android/sign.sh "$work/aligned.apk" "$apk"
    exit
    ;;
*)
    apk=$out/hearth-$arch.apk
    key=$out/debug.keystore
    [ -f "$key" ] || "$JAVA_HOME/bin/keytool$exe" -genkeypair -keystore "$key" -storepass android -keypass android -alias debug -keyalg EC -validity 10000 -dname "CN=Hearth debug" 2> /dev/null
    "$tools/apksigner$bat" sign --ks "$key" --ks-pass pass:android --out "$apk" "$work/aligned.apk"
    "$tools/apksigner$bat" verify "$apk"
    ;;
esac
echo "$apk"
