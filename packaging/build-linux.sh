#!/bin/bash
# Builds the Linux packages (tar.gz and .deb) into dist/.
#   packaging/build-linux.sh            (uses target/release/mpfm; build it first with
#                                        `cargo build --release -p app-gtk`)
# No network access and no root rights needed (fakeroot is used for the .deb). The AppImage is built by packaging/build-appimage.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

TARGET=x86_64-unknown-linux-gnu
NAME=multipane-file-manager
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
BIN=target/release/mpfm
OUT=dist
[ -x "$BIN" ] || { echo "missing $BIN: run cargo build --release -p app-gtk" >&2; exit 1; }
# A release binary must not carry the build machine's home folder (panic messages hold source paths).
if [ -n "${HOME:-}" ] && grep -aqF "$HOME" "$BIN"; then
    echo "ERROR: $BIN contains the path $HOME. Rebuild with:" >&2
    echo "  RUSTFLAGS=\"--remap-path-prefix=\$HOME=/build\" cargo build --release -p app-gtk" >&2
    exit 1
fi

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
install -m 0644 packaging/io.github.lorenzzhao.MultipaneFileManager.desktop "$T/io.github.lorenzzhao.MultipaneFileManager.desktop"
install -m 0644 packaging/io.github.lorenzzhao.MultipaneFileManager.svg "$T/io.github.lorenzzhao.MultipaneFileManager.svg"
cat > "$T/INSTALL.txt" <<EOF
multipane-file-manager $VERSION (Linux, x86_64)

Needs GTK 4.12 or newer and glibc $GLIBC or newer (Ubuntu 24.04, Debian 13, Fedora 40 or newer).
  Debian/Ubuntu: sudo apt install libgtk-4-1        Fedora: sudo dnf install gtk4
  Optional (SFTP/SMB/FTP): gvfs-backends gvfs-fuse

Run in place:   ./mpfm
Install for you (no root):
  install -Dm755 mpfm ~/.local/bin/mpfm
  install -Dm644 io.github.lorenzzhao.MultipaneFileManager.desktop ~/.local/share/applications/io.github.lorenzzhao.MultipaneFileManager.desktop
  install -Dm644 io.github.lorenzzhao.MultipaneFileManager.svg ~/.local/share/icons/hicolor/scalable/apps/io.github.lorenzzhao.MultipaneFileManager.svg

License: MIT (LICENSE). Third-party components: THIRD_PARTY_NOTICES.md.
EOF
# Normal permissions whatever the build user's umask is.
find "$T" -type d -exec chmod 755 {} +
find "$T" -type f -exec chmod 644 {} +
chmod 755 "$T/mpfm"
tar -C "$OUT/linux" --owner=0 --group=0 --sort=name -czf "$OUT/$NAME-$VERSION-linux-x86_64.tar.gz" "$(basename "$T")"

# ------------------------------------------------------------------ .deb
D="$OUT/linux/deb"
rm -rf "$D" && mkdir -p "$D/DEBIAN" "$D/usr/bin" "$D/usr/share/applications" \
      "$D/usr/share/icons/hicolor/scalable/apps" "$D/usr/share/doc/$NAME"
install -m 0755 "$BIN" "$D/usr/bin/mpfm"
install -m 0644 packaging/io.github.lorenzzhao.MultipaneFileManager.desktop "$D/usr/share/applications/"
install -m 0644 packaging/io.github.lorenzzhao.MultipaneFileManager.svg "$D/usr/share/icons/hicolor/scalable/apps/"
install -m 0644 LICENSE "$D/usr/share/doc/$NAME/LICENSE"
install -m 0644 "$ST/THIRD_PARTY_NOTICES.md" "$D/usr/share/doc/$NAME/THIRD_PARTY_NOTICES.md"
install -m 0644 README.md "$D/usr/share/doc/$NAME/README.md"
# Debian copyright file (machine-readable format 1.0)
{
  echo "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/"
  echo "Upstream-Name: $NAME"
  echo "Source: https://github.com/lorenzzhao/multipane-file-manager"
  echo "Comment: The mpfm binary statically contains a number of Rust crates under their own"
  echo " licenses (MIT, Apache-2.0 and similar). They are listed with their full license"
  echo " texts in /usr/share/doc/$NAME/THIRD_PARTY_NOTICES.md."
  echo
  echo "Files: *"
  echo "Copyright: 2026 Lorenz Zhao"
  echo "License: Expat"
  echo
  echo "License: Expat"
  # the MIT license text is called "Expat" in the Debian copyright format
  sed -e '1,2d' -e 's/^$/./' -e 's/^/ /' LICENSE
} > "$D/usr/share/doc/$NAME/copyright"
find "$D" -type d -exec chmod 755 {} +
find "$D" -type f -exec chmod 644 {} +
chmod 755 "$D/usr/bin/mpfm"
SIZE=$(du -sk "$D/usr" | cut -f1)
cat > "$D/DEBIAN/control" <<EOF
Package: $NAME
Version: $VERSION
Section: utils
Priority: optional
Architecture: amd64
Depends: libgtk-4-1 (>= 4.12.0), libc6 (>= $GLIBC)
Recommends: gvfs-backends, gvfs-fuse
Installed-Size: $SIZE
Maintainer: Lorenz Zhao <22219009+lorenzzhao@users.noreply.github.com>
Homepage: https://github.com/lorenzzhao/multipane-file-manager
Description: lightweight keyboard-driven multi-pane file manager
 Pairs of panes (left/right) stacked vertically, tabs per pane, background
 copy/move/delete with progress, folder compare and sync, archive browsing,
 multi-rename, find, checksums and an editable address bar.
 .
 Browsing SFTP, SMB and FTP locations needs gvfs-backends and gvfs-fuse.
EOF
fakeroot dpkg-deb --build --root-owner-group "$D" "$OUT/${NAME}_${VERSION}_amd64.deb" >/dev/null

( cd "$OUT" && sha256sum "$NAME-$VERSION-linux-x86_64.tar.gz" "${NAME}_${VERSION}_amd64.deb" > SHA256SUMS-linux )
echo "built:"; ls -la "$OUT"/*.tar.gz "$OUT"/*.deb "$OUT/SHA256SUMS-linux"
