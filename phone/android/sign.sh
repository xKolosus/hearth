#!/usr/bin/env bash
# Signs the app for people, with the key of the releases: android/sign.sh <in.apk> <out.apk>
#
# Needs ANDROID_HOME, JAVA_HOME and, in the environment only:
#   HEARTH_ANDROID_KEYSTORE     the file that holds the key
#   HEARTH_ANDROID_KEY_ALIAS    the key's name in it
#   HEARTH_ANDROID_STORE_PASS   the file's password
#   HEARTH_ANDROID_KEY_PASS     the key's own, if it is another
# No password is ever an argument: every program on the computer can read those. A key made for trying the app and an app that a
# computer on the cable can read are refused, and then there is no <out.apk>.
{ set +x; } 2> /dev/null
set -euo pipefail
stop() { echo "sign.sh: $1" >&2; exit 1; }
[ $# -eq 2 ] || stop "usage: sign.sh <in.apk> <out.apk>"
in=$1 out=$2
for name in HEARTH_ANDROID_KEYSTORE HEARTH_ANDROID_KEY_ALIAS HEARTH_ANDROID_STORE_PASS; do
    [ -n "${!name:-}" ] || stop "$name is not set"
done
HEARTH_ANDROID_KEY_PASS=${HEARTH_ANDROID_KEY_PASS:-$HEARTH_ANDROID_STORE_PASS}
export HEARTH_ANDROID_STORE_PASS HEARTH_ANDROID_KEY_PASS
file=${HEARTH_ANDROID_KEYSTORE##*[/\\]}
[ "${file,,}" != debug.keystore ] || stop "debug.keystore is for trying the app, not for people"
[ -f "$HEARTH_ANDROID_KEYSTORE" ] || stop "HEARTH_ANDROID_KEYSTORE names no file"
[ -f "$in" ] || stop "$in is not there"

# The newest one in a folder that is finished: no beta, no release candidate, no extension of a platform. Also in build.sh.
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
case $(uname -s) in MINGW* | MSYS*) bat=.bat exe=.exe ;; *) bat='' exe='' ;; esac

# Each answer is read whole before it is looked through: a search that ends early would hide what it found.
about=$("$tools/aapt2$exe" dump badging "$in")
case $about in *application-debuggable*) stop "a computer on the cable could read what this app keeps (application-debuggable)" ;; esac

# It gets its name only once it is known to be right.
rm -f "$out"
new=$out.new
trap 'rm -f "$new"' EXIT
"$tools/apksigner$bat" sign --ks "$HEARTH_ANDROID_KEYSTORE" --ks-key-alias "$HEARTH_ANDROID_KEY_ALIAS" \
    --ks-pass env:HEARTH_ANDROID_STORE_PASS --key-pass env:HEARTH_ANDROID_KEY_PASS \
    --v4-signing-enabled false --out "$new" "$in"
certs=$("$tools/apksigner$bat" verify --print-certs "$new")
certs=${certs//$'\r'/}
case $certs in *"certificate DN: "*) ;; *) stop "no certificate found in the signed app" ;; esac
case ${certs,,} in *"cn=hearth debug"* | *"cn=android debug"*) stop "this key is for trying the app, not for people" ;; esac
mv "$new" "$out"
grep -E 'certificate (DN|SHA-256 digest): ' <<< "$certs"
echo "$out"
