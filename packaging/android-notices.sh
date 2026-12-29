#!/usr/bin/env bash
# Regenerate the licence files inside the Android app (android/app/src/main/assets/).
# Run it after every change of a Rust or Gradle dependency, with the app built at least once before.
set -euo pipefail
cd "$(dirname "$0")/.."
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
ASSETS=android/app/src/main/assets
(cd android && ./gradlew --offline -q :app:dependencies --configuration playReleaseRuntimeClasspath) > "$TMP/deps.txt"
python3 packaging/java_notices.py "$TMP/deps.txt" "$TMP/extra.md"
python3 packaging/gen_notices.py --target aarch64-linux-android --package android-bridge \
        --extra "$TMP/extra.md" --out "$TMP/THIRD_PARTY_NOTICES.md"
install -m 0644 "$TMP/THIRD_PARTY_NOTICES.md" "$ASSETS/THIRD_PARTY_NOTICES.md"
install -m 0644 LICENSE "$ASSETS/LICENSE"
