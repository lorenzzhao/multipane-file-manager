#!/usr/bin/env bash
# Build the signed App Bundle for Google Play: dist/mpfm-android_<version>_play.aab
#
# First time only: create the upload key. keytool asks for a new password; keep it in your password manager.
#   packaging/build-play.sh --new-key
# Then:
#   packaging/build-play.sh            asks for the password, stores it nowhere
#   packaging/build-play.sh --unsigned for a trial build without the key
# MPFM_KEYSTORE = the key file, default ~/.android-keys/mpfm-upload.p12. Make a backup of it.
set -euo pipefail
cd "$(dirname "$0")/.."
KEY=${MPFM_KEYSTORE:-$HOME/.android-keys/mpfm-upload.p12}
case "${1:-}" in
--new-key)
    [ ! -e "$KEY" ] || { echo "$KEY exists already; it is not replaced." >&2; exit 1; }
    mkdir -p "$(dirname "$KEY")"; chmod 700 "$(dirname "$KEY")"
    keytool -genkeypair -storetype PKCS12 -keystore "$KEY" -alias upload -keyalg RSA -keysize 4096 \
            -validity 10950 -dname "CN=Multipane File Manager"
    chmod 600 "$KEY"
    echo "Created $KEY. Back it up together with its password."
    exit 0 ;;
--unsigned) unset MPFM_KEYSTORE MPFM_KEYSTORE_PASSWORD ;;
"")
    [ -f "$KEY" ] || { echo "No key at $KEY: run $0 --new-key first." >&2; exit 1; }
    if [ -z "${MPFM_KEYSTORE_PASSWORD:-}" ]; then read -rsp "Password of $KEY: " MPFM_KEYSTORE_PASSWORD; echo; fi
    export MPFM_KEYSTORE="$KEY" MPFM_KEYSTORE_PASSWORD
    keytool -list -keystore "$KEY" -alias upload -storepass:env MPFM_KEYSTORE_PASSWORD >/dev/null || {
        echo "Wrong password, or no key named 'upload' in $KEY." >&2; exit 1; } ;;
*) sed -n '2,10p' "$0"; exit 1 ;;
esac

for abi in arm64-v8a x86_64; do
    lib=android/app/src/main/jniLibs/$abi/libandroid_bridge.so
    [ -f "$lib" ] || { echo "missing $lib: build the Rust part first (packaging/README.md)" >&2; exit 1; }
    ! grep -aqF "$HOME" "$lib" || { echo "$lib contains the path $HOME" >&2; exit 1; }
done
# no daemon: it would keep the password in its environment
(cd android && ./gradlew --no-daemon -q :app:bundlePlayRelease)
VERSION=$(sed -n 's/.*versionName = "\(.*\)".*/\1/p' android/app/build.gradle.kts)
OUT=dist/mpfm-android_${VERSION}_play$([ "${1:-}" = --unsigned ] && echo _unsigned || true).aab
mkdir -p dist
cp android/app/build/outputs/bundle/playRelease/app-play-release.aab "$OUT"
[ "${1:-}" = --unsigned ] || jarsigner -verify "$OUT" >/dev/null
for f in LICENSE THIRD_PARTY_NOTICES.md PRIVACY.md; do
    unzip -l "$OUT" "base/assets/$f" >/dev/null || { echo "$f is missing in the bundle" >&2; exit 1; }
done
echo "$OUT"
