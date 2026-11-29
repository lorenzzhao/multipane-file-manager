#!/bin/bash
# Installs the AppImage for the current user (no root): the file goes to
# ~/.local/share/appimages/multipane-file-manager.AppImage (same name every time, so a new
# version replaces the old one), the launcher entry and the icon to the usual user folders, and
# the launcher is pinned to the GNOME dock (side bar) if it is not there yet.
#
#   packaging/install-appimage.sh [path/to/file.AppImage]   (default: dist/multipane-file-manager-<version>-x86_64.AppImage)
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
SRC=${1:-dist/multipane-file-manager-$VERSION-x86_64.AppImage}
[ -f "$SRC" ] || { echo "$SRC not found: run packaging/build-appimage.sh first" >&2; exit 1; }

ID=io.github.lorenzzhao.MultipaneFileManager
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
DEST="$DATA/appimages/multipane-file-manager.AppImage"
install -Dm755 "$SRC" "$DEST"
install -Dm644 "packaging/$ID.svg" "$DATA/icons/hicolor/scalable/apps/$ID.svg"
install -Dm644 "packaging/$ID.desktop" "$DATA/applications/$ID.desktop"
# APPIMAGE_EXTRACT_AND_RUN: Ubuntu has no FUSE 2 by default, which AppImages mount themselves with.
sed -i "s|^Exec=.*|Exec=env APPIMAGE_EXTRACT_AND_RUN=1 \"$DEST\" %U|" "$DATA/applications/$ID.desktop"
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t -f "$DATA/icons/hicolor" || true
command -v update-desktop-database >/dev/null && update-desktop-database -q "$DATA/applications" || true

if command -v gsettings >/dev/null && gsettings get org.gnome.shell favorite-apps >/dev/null 2>&1; then
    favorites=$(gsettings get org.gnome.shell favorite-apps)
    if [[ "$favorites" != *"$ID.desktop"* ]]; then
        gsettings set org.gnome.shell favorite-apps "$(echo "$favorites" | sed "s/]$/, '$ID.desktop']/")"
        echo "Pinned $ID.desktop to the dock."
    fi
fi
echo "Installed: $DEST"
