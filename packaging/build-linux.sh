#!/bin/bash
# Builds the Linux packages (tar.gz) into dist/.
#   packaging/build-linux.sh            (uses target/release/mpfm; build it first with
#                                        `cargo build --release -p app-gtk`)
# No network access and no root rights needed. The AppImage is built by packaging/build-appimage.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

TARGET=x86_64-unknown-linux-gnu
NAME=multipane-file-manager
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
BIN=target/release/mpfm
OUT=dist
[ -x "$BIN" ] || { echo "missing $BIN: run cargo build --release -p app-gtk" >&2; exit 1; }

rm -rf "$OUT/linux" && mkdir -p "$OUT/linux"
ST="$OUT/linux/stage" && mkdir -p "$ST"

# 1. notices: dependency set of this build + system components section
python3 packaging/gen_notices.py --target "$TARGET" --extra packaging/linux-extra.md \
        --out "$ST/THIRD_PARTY_NOTICES.md" --json "$OUT/linux/inventory.json"
cp LICENSE "$ST/LICENSE"

# 2. oldest glibc the binary needs (for the Depends line)
GLIBC=$(objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -1)

# ---------------------------------------------------------------- tar.gz
T="$OUT/linux/$NAME-$VERSION-linux-x86_64"
mkdir -p "$T"
install -m 0755 "$BIN" "$T/mpfm"
install -m 0644 LICENSE "$T/LICENSE"
install -m 0644 "$ST/THIRD_PARTY_NOTICES.md" "$T/THIRD_PARTY_NOTICES.md"
install -m 0644 README.md "$T/README.md"
install -m 0644 packaging/org.multipane.FileManager.desktop "$T/org.multipane.FileManager.desktop"
install -m 0644 packaging/org.multipane.FileManager.svg "$T/org.multipane.FileManager.svg"
cat > "$T/INSTALL.txt" <<EOF
multipane-file-manager $VERSION (Linux, x86_64)

Needs GTK 4.12 or newer and glibc $GLIBC or newer (Ubuntu 24.04, Debian 13, Fedora 40 or newer).
  Debian/Ubuntu: sudo apt install libgtk-4-1        Fedora: sudo dnf install gtk4
  Optional (SFTP/SMB/FTP): gvfs-backends gvfs-fuse

Run in place:   ./mpfm
Install for you (no root):
  install -Dm755 mpfm ~/.local/bin/mpfm
  install -Dm644 org.multipane.FileManager.desktop ~/.local/share/applications/org.multipane.FileManager.desktop
  install -Dm644 org.multipane.FileManager.svg ~/.local/share/icons/hicolor/scalable/apps/org.multipane.FileManager.svg

License: MIT (LICENSE). Third-party components: THIRD_PARTY_NOTICES.md.
EOF
# Normal permissions whatever the build user's umask is.
find "$T" -type d -exec chmod 755 {} +
find "$T" -type f -exec chmod 644 {} +
chmod 755 "$T/mpfm"
tar -C "$OUT/linux" --owner=0 --group=0 --sort=name -czf "$OUT/$NAME-$VERSION-linux-x86_64.tar.gz" "$(basename "$T")"

( cd "$OUT" && sha256sum "$NAME-$VERSION-linux-x86_64.tar.gz" > SHA256SUMS-linux )
echo "built:"; ls -la "$OUT"/*.tar.gz "$OUT/SHA256SUMS-linux"
