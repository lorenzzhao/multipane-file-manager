#!/bin/bash
# Renders the program icon for Windows from the SVG: crates/app-gtk/windows/mpfm.ico (embedded in
# mpfm.exe) and PNGs for the icon theme (packaging/windows/icons, bundled so that GTK finds the icon
# without an SVG loader). Needs inkscape and ImageMagick. The results are committed.
set -euo pipefail
cd "$(dirname "$0")/../.."
SVG=packaging/io.github.lorenzzhao.MultipaneFileManager.svg
TMP=$(mktemp -d)
for n in 16 24 32 48 64 128 256; do inkscape "$SVG" --export-type=png --export-filename="$TMP/$n.png" -w $n -h $n >/dev/null; done
convert "$TMP"/16.png "$TMP"/24.png "$TMP"/32.png "$TMP"/48.png "$TMP"/64.png "$TMP"/128.png "$TMP"/256.png crates/app-gtk/windows/mpfm.ico
for n in 16 32 48 64 128 256; do
    mkdir -p "packaging/windows/icons/hicolor/${n}x${n}/apps"
    cp "$TMP/$n.png" "packaging/windows/icons/hicolor/${n}x${n}/apps/io.github.lorenzzhao.MultipaneFileManager.png"
done
rm -rf "$TMP"
