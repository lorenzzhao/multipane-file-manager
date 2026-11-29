#!/bin/bash
# Builds the Linux AppImage (dist/multipane-file-manager-<version>-x86_64.AppImage).
#
#   SOURCE_OFFER_CONTACT="where recipients can request source code" packaging/build-appimage.sh
#
# Needs: target/release/mpfm (cargo build --release -p app-gtk), a Debian/Ubuntu build system
# (dpkg is used to find the package that owns each bundled file and its copyright file),
# glib-compile-schemas, and appimagetool (a working one: ~/.local/bin/appimagetool,
# or $APPIMAGETOOL). Without appimagetool the script still builds and tests the AppDir.
#
# Compatibility: the bundle contains the GTK stack of the BUILD system, but not glibc or the
# graphics driver stack. It therefore runs on systems with a glibc at least as new as the
# build system's. Build on the oldest system you want to support.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

NAME=multipane-file-manager
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
BIN=target/release/mpfm
OUT=dist/appimage
APPDIR="$OUT/AppDir"
LIBDIR=/usr/lib/x86_64-linux-gnu
[ -x "$BIN" ] || { echo "missing $BIN: run cargo build --release -p app-gtk" >&2; exit 1; }
: "${SOURCE_OFFER_CONTACT:?set SOURCE_OFFER_CONTACT: the bundled LGPL libraries need a written offer for their source code, and that is a commitment of whoever distributes the AppImage}"

rm -rf "$OUT" && mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" "$APPDIR/usr/share/licenses" \
        "$APPDIR/usr/lib/gio/modules" "$APPDIR/usr/share/glib-2.0/schemas" "$OUT/work"
install -m 0755 "$BIN" "$APPDIR/usr/bin/mpfm"

# ---- 1. libraries: everything the binary needs except glibc and the graphics driver stack
EXCLUDE='^(ld-linux.*|libc|libm|libdl|libpthread|librt|libresolv|libutil|libnsl|libanl|libGL|libGLX|libGLdispatch|libEGL|libOpenGL|libgbm|libdrm|libvulkan|libwayland-egl|libudev|libsystemd|libselinux)\.so'
bundle_lib() {  # $1 = path of a library file
    local src name
    src=$(readlink -f "$1"); name=$(basename "$1")
    [[ "$name" =~ $EXCLUDE ]] && return 0
    [ -e "$APPDIR/usr/lib/$name" ] || cp -L "$src" "$APPDIR/usr/lib/$name"
}
# Transitive closure of the shared libraries of the binary plus the GIO modules we ship.
GIO_MODULES="libdconfsettings.so libgiognutls.so libgvfsdbus.so libgiolibproxy.so"
for m in $GIO_MODULES; do
    [ -f "$LIBDIR/gio/modules/$m" ] && cp -L "$LIBDIR/gio/modules/$m" "$APPDIR/usr/lib/gio/modules/$m"
done
queue=("$BIN" "$APPDIR"/usr/lib/gio/modules/*.so)
seen=" "
while [ ${#queue[@]} -gt 0 ]; do
    f=${queue[0]}; queue=("${queue[@]:1}")
    while read -r lib; do
        [ -n "$lib" ] || continue
        case "$seen" in *" $lib "*) continue ;; esac
        seen="$seen$lib "
        bundle_lib "$lib"
        n=$(basename "$lib"); [ -e "$APPDIR/usr/lib/$n" ] && queue+=("$APPDIR/usr/lib/$n")
    done < <(ldd "$f" 2>/dev/null | awk '/=> \//{print $3}')
done

# ---- 2. GTK/GLib data the library needs at run time (settings schemas)
cp /usr/share/glib-2.0/schemas/org.gtk.* /usr/share/glib-2.0/schemas/org.gnome.desktop.interface.gschema.xml \
   /usr/share/glib-2.0/schemas/org.gnome.desktop.enums.xml \
   "$APPDIR/usr/share/glib-2.0/schemas/" 2>/dev/null || true
glib-compile-schemas "$APPDIR/usr/share/glib-2.0/schemas"

# ---- 3. desktop integration
install -Dm644 packaging/io.github.lorenzzhao.MultipaneFileManager.desktop "$APPDIR/usr/share/applications/io.github.lorenzzhao.MultipaneFileManager.desktop"
install -Dm644 packaging/io.github.lorenzzhao.MultipaneFileManager.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/io.github.lorenzzhao.MultipaneFileManager.svg"
cp packaging/io.github.lorenzzhao.MultipaneFileManager.desktop "$APPDIR/io.github.lorenzzhao.MultipaneFileManager.desktop"
cp packaging/io.github.lorenzzhao.MultipaneFileManager.svg "$APPDIR/io.github.lorenzzhao.MultipaneFileManager.svg"
ln -sf io.github.lorenzzhao.MultipaneFileManager.svg "$APPDIR/.DirIcon"
cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE=$(dirname "$(readlink -f "$0")")
export APPDIR="$HERE"
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export GIO_MODULE_DIR="$HERE/usr/lib/gio/modules"
export GSETTINGS_SCHEMA_DIR="$HERE/usr/share/glib-2.0/schemas"
export XDG_DATA_DIRS="$HERE/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "$HERE/usr/bin/mpfm" "$@"
EOF
chmod 755 "$APPDIR/AppRun"

# ---- 4. licenses: owning package, copyright file and source package of every bundled file
: > "$OUT/work/owners.txt"; : > "$OUT/work/unowned.txt"
owner_of() { dpkg -S "$(readlink -f "$1")" 2>/dev/null | head -1 | cut -d: -f1 || true; }
while IFS= read -r f; do
    n=$(basename "$f")
    case "$f" in
        */gio/modules/*) sys="$LIBDIR/gio/modules/$n" ;;
        */schemas/*)     sys="/usr/share/glib-2.0/schemas/$n" ;;
        *)               sys="$LIBDIR/$n"; [ -e "$sys" ] || sys=$(find "$LIBDIR" -name "$n" -print -quit) ;;
    esac
    owner=$(owner_of "$sys")
    if [ -n "$owner" ]; then echo "$owner" >> "$OUT/work/owners.txt"; else echo "$f" >> "$OUT/work/unowned.txt"; fi
done < <(find "$APPDIR/usr/lib" -type f -name '*.so*'; find "$APPDIR/usr/share/glib-2.0/schemas" -name '*.xml')
# Compiled schemas are generated; their sources are the *.xml files checked above.
if [ -s "$OUT/work/unowned.txt" ]; then
    echo "ERROR: bundled files that belong to no installed package (license unknown):" >&2
    cat "$OUT/work/unowned.txt" >&2; exit 1
fi
sort -u "$OUT/work/owners.txt" > "$OUT/work/packages.txt"

TABLE="$OUT/work/bundled.md"
{
  echo "## Bundled system libraries (AppImage)"
  echo
  echo "The AppImage contains these Debian/Ubuntu packages as shared libraries (dynamically linked, replaceable"
  echo "by extracting the AppImage with \`--appimage-extract\` and substituting the file). Full license texts are"
  echo "in \`usr/share/licenses/<package>/copyright\` inside the AppImage. Source: see SOURCE_OFFER.txt."
  echo
  echo "| Package | Version | Source package | Source version |"
  echo "|---|---|---|---|"
} > "$TABLE"
: > "$OUT/work/package-licenses.txt"; : > "$OUT/work/missing.txt"
while read -r pkg; do
    ver=$(dpkg-query -W -f '${Version}' "$pkg:amd64" 2>/dev/null || dpkg-query -W -f '${Version}' "$pkg")
    src=$(dpkg-query -W -f '${source:Package}' "$pkg:amd64" 2>/dev/null || dpkg-query -W -f '${source:Package}' "$pkg"); srcver=$(dpkg-query -W -f '${source:Version}' "$pkg:amd64" 2>/dev/null || dpkg-query -W -f '${source:Version}' "$pkg")
    echo "| $pkg | $ver | $src | $srcver |" >> "$TABLE"
    cf="/usr/share/doc/$pkg/copyright"
    # Some packages share the doc folder of another package (symlink): follow it.
    if [ -r "$cf" ]; then
        mkdir -p "$APPDIR/usr/share/licenses/$pkg" && cp -L "$cf" "$APPDIR/usr/share/licenses/$pkg/copyright"
        lic=$(sed -n 's/^License: *//p' "$cf" | { grep -v '^$' || true; } | sort -u | tr '\n' ' ' || true)
        echo "$pkg|$lic" >> "$OUT/work/package-licenses.txt"
    else
        echo "$pkg" >> "$OUT/work/missing.txt"
    fi
done < "$OUT/work/packages.txt"
if [ -s "$OUT/work/missing.txt" ]; then
    echo "ERROR: no copyright file for:" >&2; cat "$OUT/work/missing.txt" >&2; exit 1
fi
# Gate: licenses that need a human decision stop the build (same rules as the Windows build).
python3 -I packaging/windows/license_gate.py --reviewed=packaging/linux-reviewed-packages.txt < "$OUT/work/package-licenses.txt" > "$OUT/work/gate.txt" || {
    grep -E '^REVIEW' "$OUT/work/gate.txt" >&2
    echo "ERROR: license review needed (see above). Read the copyright files, then list the package in packaging/linux-reviewed-packages.txt." >&2
    exit 1; }

cat packaging/linux-extra.md "$TABLE" packaging/linux-appimage-extra.md > "$OUT/work/extra.md"
python3 packaging/gen_notices.py --target x86_64-unknown-linux-gnu --extra "$OUT/work/extra.md" \
        --out "$APPDIR/THIRD_PARTY_NOTICES.md" --json "$OUT/work/inventory.json"
install -m 0644 LICENSE "$APPDIR/LICENSE"
install -m 0644 README.md "$APPDIR/README.md"
cat > "$APPDIR/SOURCE_OFFER.txt" <<EOF
Source code for multipane-file-manager $VERSION
================================================
multipane-file-manager is MIT-licensed; its source is the repository this AppImage was built from.

This AppImage also contains shared libraries from Ubuntu/Debian packages, some under the GNU LGPL.
For each of them, THIRD_PARTY_NOTICES.md lists the binary package, the source package and its version.
Source code (including Debian patches) of those exact versions is available from the Debian/Ubuntu
archives (for example with \`apt source <source package>=<version>\` or from
https://sources.debian.org/ and https://launchpad.net/ubuntu), and on written request to:

    $SOURCE_OFFER_CONTACT

The request must name the AppImage file and the library. This offer is valid for three years from the
date of distribution of this AppImage, and for as long as you distribute it, for anyone who received it.
To replace a library, run the AppImage with --appimage-extract, substitute the file in squashfs-root/usr/lib,
and start squashfs-root/AppRun.
EOF
find "$APPDIR" -type d -exec chmod 755 {} +; find "$APPDIR" -type f ! -name AppRun ! -path '*/usr/bin/*' -exec chmod 644 {} +
chmod 755 "$APPDIR/usr/bin/mpfm" "$APPDIR/AppRun"

# ---- 5. test the AppDir the way the AppImage will start it, then pack
echo "== self-test from the AppDir"
env -i HOME="$HOME" PATH=/usr/bin:/bin DISPLAY="${DISPLAY:-}" WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-}" XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-}" \
    MPFM_SELFTEST=1 "$APPDIR/AppRun" 2>&1 | tail -3 || true

TOOL=${APPIMAGETOOL:-$HOME/.local/bin/appimagetool}
FILE="dist/$NAME-$VERSION-x86_64.AppImage"
if [ -x "$TOOL" ] && [ "$(head -c 4 "$TOOL")" = $'\x7fELF' ]; then
    ARCH=x86_64 "$TOOL" --no-appstream "$APPDIR" "$FILE"
else
    # No working appimagetool: reuse the runtime of an AppImage that is already on this machine.
    RUNTIME_SRC=${APPIMAGE_RUNTIME_FROM:-}
    if [ -z "$RUNTIME_SRC" ]; then
        for c in "$HOME"/.local/share/appimages/*.AppImage; do
            [ -f "$c" ] && [ "$(head -c 4 "$c")" = $'\x7fELF' ] && RUNTIME_SRC=$c && break
        done
    fi
    if [ -z "$RUNTIME_SRC" ]; then
        echo "appimagetool is missing or not a program ($TOOL), and no AppImage was found to take the runtime from." >&2
        echo "The AppDir is ready in $APPDIR. Download appimagetool-x86_64.AppImage yourself from" >&2
        echo "https://github.com/AppImage/appimagetool/releases, make it executable, and run this script again" >&2
        echo "(or set APPIMAGETOOL, or APPIMAGE_RUNTIME_FROM=<an existing .AppImage>)." >&2
        exit 3
    fi
    mkdir -p dist
    python3 -I packaging/appimage_pack.py "$APPDIR" "$FILE" "$RUNTIME_SRC"
fi
( cd dist && sha256sum "$(basename "$FILE")" >> SHA256SUMS-linux )
ls -la "$FILE"
