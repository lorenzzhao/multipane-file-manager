#!/bin/bash
# Installs the launcher entry and the icon for the current user (no root needed), so that the
# program shows its icon in the dash/dock and the application menu, also when it is started with
# `cargo run -p app-gtk`. The window is matched to this entry by its application id.
#
#   packaging/install-desktop-entry.sh [path/to/mpfm]     (default: target/release/mpfm of this checkout)
#   packaging/install-desktop-entry.sh --remove
set -euo pipefail
cd "$(dirname "$0")/.."
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
ID=io.github.lorenzzhao.MultipaneFileManager
ICON="$DATA/icons/hicolor/scalable/apps/$ID.svg"
ENTRY="$DATA/applications/$ID.desktop"

if [ "${1:-}" = "--remove" ]; then
    rm -f "$ICON" "$ENTRY"
else
    BIN=$(realpath -m "${1:-target/release/mpfm}")
    install -Dm644 "packaging/$ID.svg" "$ICON"
    install -Dm644 "packaging/$ID.desktop" "$ENTRY"
    # Start the binary of this checkout (the packaged entry says `Exec=mpfm`).
    sed -i "s|^Exec=.*|Exec=\"$BIN\"|" "$ENTRY"
fi
gtk-update-icon-cache -q -t -f "$DATA/icons/hicolor" 2>/dev/null || true
update-desktop-database -q "$DATA/applications" 2>/dev/null || true
echo "done: $ENTRY"
