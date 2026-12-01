#!/bin/bash
# Builds the Windows package (zip) of multipane-file-manager.
#
# UNVERIFIED: written without access to a Windows build environment. Run it inside an
# MSYS2 "UCRT64" shell (see packaging/README.md), or let the GitHub workflow do it.
#
# Needs (pacman -S --needed):
#   mingw-w64-ucrt-x86_64-gtk4 mingw-w64-ucrt-x86_64-rust mingw-w64-ucrt-x86_64-toolchain
#   mingw-w64-ucrt-x86_64-pkgconf python zip
set -euo pipefail
cd "$(dirname "$0")/../.."
# The bundled LGPL libraries come with a written offer for their source code (LGPL-2.1 section 6,
# LGPL-3.0 section 4). The offer is a commitment of whoever distributes the package, so it is
# never invented: set SOURCE_OFFER_CONTACT (e-mail or URL where the source can be requested).
: "${SOURCE_OFFER_CONTACT:?set SOURCE_OFFER_CONTACT to the address or URL where source code of the bundled libraries can be requested}"
PREFIX=${MINGW_PREFIX:-/ucrt64}
NAME=multipane-file-manager
VERSION=$(grep -m1 '^version' Cargo.toml | sed 's/.*"\(.*\)".*/\1/')
TARGET=x86_64-pc-windows-gnu
OUT=dist/windows
PKG="$OUT/$NAME-$VERSION-windows-x86_64"

cargo build --release --locked -p app-gtk
EXE=target/release/mpfm.exe
[ -f "$EXE" ] || { echo "missing $EXE" >&2; exit 1; }

rm -rf "$OUT" && mkdir -p "$PKG/bin" "$PKG/share" "$PKG/licenses"
cp "$EXE" "$PKG/bin/mpfm.exe"

# Bundled runtime: every DLL the program needs from the MSYS2 prefix (GLib finds `share` next to `bin`).
ldd "$PKG/bin/mpfm.exe" | awk -v p="$PREFIX/bin" 'index($3, p) == 1 { print $3 }' | sort -u | while read -r dll; do
    cp "$dll" "$PKG/bin/"
done
mkdir -p "$PKG/share/glib-2.0/schemas" "$PKG/share/icons"
cp "$PREFIX/share/glib-2.0/schemas/gschemas.compiled" "$PKG/share/glib-2.0/schemas/"
for theme in Adwaita hicolor; do
    [ -d "$PREFIX/share/icons/$theme" ] && cp -r "$PREFIX/share/icons/$theme" "$PKG/share/icons/"
done
# The program's own icon in the icon theme (window icon, task switcher); PNGs, no SVG loader needed.
cp -r packaging/windows/icons/hicolor/. "$PKG/share/icons/hicolor/"
cp packaging/io.github.lorenzzhao.MultipaneFileManager.svg "$PKG/share/icons/hicolor/scalable/apps/" 2>/dev/null || {
    mkdir -p "$PKG/share/icons/hicolor/scalable/apps"
    cp packaging/io.github.lorenzzhao.MultipaneFileManager.svg "$PKG/share/icons/hicolor/scalable/apps/"
}
[ -d "$PREFIX/lib/gdk-pixbuf-2.0" ] && { mkdir -p "$PKG/lib"; cp -r "$PREFIX/lib/gdk-pixbuf-2.0" "$PKG/lib/"; }
# The image loaders are DLLs with dependencies of their own: bundle (and later document) those too.
find "$PKG/lib" -name '*.dll' 2>/dev/null | while read -r loader; do
    ldd "$loader" | awk -v p="$PREFIX/bin" 'index($3, p) == 1 { print $3 }'
done | sort -u | while read -r dll; do
    [ -f "$PKG/bin/$(basename "$dll")" ] || cp "$dll" "$PKG/bin/"
done

# Third-party license information for everything bundled, taken from the package metadata:
# owning package, version, declared license, and the license files the package installs.
BUNDLED="$OUT/BUNDLED_COMPONENTS.md"
{
    echo "## Bundled runtime components (Windows package)"
    echo
    echo "The files below are bundled unchanged from the MSYS2 UCRT64 repository. Each is licensed by its"
    echo "own project; license texts are in the \`licenses/<package>/\` folders next to this file. The"
    echo "libraries are separate DLLs, not part of mpfm.exe, and can be replaced by other builds of the"
    echo "same libraries. Their source code is available from the MSYS2 package sources"
    echo "(https://github.com/msys2/MINGW-packages) and the upstream projects, for the versions below."
    echo
    echo "| Package | Version | License (per package metadata) | Bundled files |"
    echo "|---|---|---|---|"
} > "$BUNDLED"
LICENSE_LINES="$OUT/package-licenses.txt"; : > "$LICENSE_LINES"
: > "$OUT/missing-licenses.txt"
OWNERS="$OUT/owners.txt"; UNOWNED="$OUT/unowned-files.txt"; : > "$OWNERS"; : > "$UNOWNED"
# Every bundled file must belong to an installed package, except files that are generated at
# packaging time (their sources are the packages listed in the table).
find "$PKG/bin" "$PKG/share" "$PKG/lib" -type f ! -name mpfm.exe 2>/dev/null | sed "s|^$PKG/||" | while read -r rel; do
    case "$rel" in
        share/glib-2.0/schemas/gschemas.compiled|lib/gdk-pixbuf-2.0/*/loaders.cache|share/icons/*/icon-theme.cache) continue ;;
        # This program's own icon (MIT, part of this repository), not a bundled component.
        share/icons/hicolor/*/apps/io.github.lorenzzhao.MultipaneFileManager.*) continue ;;
    esac
    if owner=$(pacman -Qoq "$PREFIX/$rel" 2>/dev/null) && [ -n "$owner" ]; then
        echo "$owner" >> "$OWNERS"
    else
        echo "$rel" >> "$UNOWNED"
    fi
done
if [ -s "$UNOWNED" ]; then
    echo "ERROR: bundled files that belong to no installed package (license unknown):" >&2
    cat "$UNOWNED" >&2
    exit 1
fi
sort "$OWNERS" | uniq -c | sort -rn | while read -r count pkg; do
    ver=$(pacman -Q "$pkg" | awk '{print $2}')
    lic=$(pacman -Qi "$pkg" | sed -n 's/^Licenses *: *//p')
    echo "| $pkg | $ver | $lic | $count |" >> "$BUNDLED"
    echo "$pkg|$lic" >> "$LICENSE_LINES"
    # MSYS2 stores license files under share/licenses/<base name>/ (not the full package name):
    # ask pacman which license files this package installed instead of guessing the folder.
    found=0
    while read -r f; do
        [ -f "$f" ] || continue
        rel=${f#*share/licenses/}
        mkdir -p "$PKG/licenses/$(dirname "$rel")" && cp "$f" "$PKG/licenses/$rel" && found=1
    done < <(pacman -Ql "$pkg" | awk '{print $2}' | grep '/share/licenses/' || true)
    # No license file installed: fall back to the standard text of the declared license.
    [ "$found" = 1 ] || python3 packaging/windows/fallback_licenses.py "$lic" "$PKG/licenses/$pkg" || echo "$pkg" >> "$OUT/missing-licenses.txt"
done
cat >> "$BUNDLED" <<'NOTE'

Generated files (not owned by a single package): `share/glib-2.0/schemas/gschemas.compiled` is compiled from the
schemas of the packages above (GLib, GTK), and `lib/gdk-pixbuf-2.0/*/loaders.cache` lists the bundled image loaders.
Portions of this software are copyright The FreeType Project (www.freetype.org). All rights reserved.
(FreeType is bundled when it appears in the table above.)

### GPL-licensed libraries in this package

`libjbig` (jbigkit, GPL-2.0) and `liblzo2` (GPL-2.0-or-later) have no linking exception. GTK needs them
indirectly (TIFF image support through libtiff, and cairo's script interpreter); multipane-file-manager does not
use their functions. Whoever distributes this package therefore has to satisfy the GPL for them: their full license
texts are in `licenses/`, their source is offered in `SOURCE_OFFER.txt`, and the DLLs are separate files that can be
replaced. multipane-file-manager's own MIT license is compatible with the GPL; the program's source is public.
FreeType is used under the FreeType License (FTL), not under its GPL alternative.

Where a package offers alternative licenses (for example the icon themes), the texts of all alternatives are in its
`licenses/<package>/` folder and the recipient may use any of them.
NOTE

# Gates: a package without license files, or with a license that needs a human decision, stops the build.
if [ ! -s "$LICENSE_LINES" ]; then
    echo "ERROR: no bundled package found; is this an MSYS2 UCRT64 shell?" >&2; exit 1
fi
# LGPL-3.0 is written as additional permissions on top of the GPL-3.0: its recipients need that text too.
while IFS='|' read -r pkg lic; do
    case "$lic" in *LGPL-3*|*GPL-3*)
        ls "$PKG/licenses/"*/ 2>/dev/null | grep -qi 'GPL-3\|gpl-3\|GPL3\|COPYING3' || \
            echo "$pkg (LGPL-3/GPL-3 without a GPL-3 text in licenses/)" >> "$OUT/missing-licenses.txt" ;;
    esac
done < "$LICENSE_LINES"
if [ -s "$OUT/missing-licenses.txt" ]; then
    echo "ERROR: no license files installed for:" >&2; cat "$OUT/missing-licenses.txt" >&2; exit 1
fi
python3 packaging/windows/license_gate.py --reviewed=packaging/windows/reviewed-packages.txt < "$LICENSE_LINES" \
    || { echo "ERROR: license review needed before this package may be built (see above)." >&2; exit 1; }

# Written offer for the source code of the bundled LGPL libraries (a commitment of the distributor).
cat > "$PKG/SOURCE_OFFER.txt" <<OFFER
Written offer for source code

This package bundles separate DLL builds of free software libraries, as built and distributed by the MSYS2
project (which may apply its own patches; see
THIRD_PARTY_NOTICES.md, section "Bundled runtime components", for the list, versions and licenses).
For the libraries licensed under the GNU LGPL or GPL (see the GPL note in THIRD_PARTY_NOTICES.md), the
distributor of this package offers, for at least three
years from the date of distribution, to provide the corresponding source code of the exact versions bundled
here on request, for no more than the cost of performing the distribution. Contact: $SOURCE_OFFER_CONTACT
The sources and build recipes (PKGBUILD) of the MSYS2 packages are published by the MSYS2 project at
https://packages.msys2.org/ and https://repo.msys2.org/mingw/sources/ ; each package's upstream project is named
in THIRD_PARTY_NOTICES.md.

The libraries are separate DLLs (not part of mpfm.exe): you may replace them with your own builds.
OFFER

python3 packaging/gen_notices.py --target "$TARGET" --extra "$BUNDLED" \
        --out "$PKG/THIRD_PARTY_NOTICES.md" --json "$OUT/inventory.json"
cp LICENSE "$PKG/LICENSE"
cp README.md "$PKG/README.md"
cat > "$PKG/Multipane File Manager.cmd" <<'EOF'
@echo off
start "" "%~dp0bin\mpfm.exe"
EOF
cat > "$PKG/INSTALL.txt" <<EOF
multipane-file-manager $VERSION (Windows, x86_64)

Unzip anywhere and start bin\\mpfm.exe (it opens no command window). "Multipane File Manager.cmd" starts it too.
For a shortcut: right-click bin\\mpfm.exe, then "Show more options", "Send to", "Desktop (create shortcut)", or
pin it to the taskbar or Start menu. Nothing is installed.
SOURCE_OFFER.txt: how to obtain the source code of the bundled libraries.
Settings are stored in %APPDATA%\\multipane-file-manager.
Long paths: file names beyond 260 characters need the Windows setting "Enable Win32 long paths"
(Windows 10 version 1607 or newer; run once as administrator in PowerShell:
 New-ItemProperty -Path HKLM:\\SYSTEM\\CurrentControlSet\\Control\\FileSystem -Name LongPathsEnabled -Value 1 -PropertyType DWORD -Force ).
mpfm.exe is marked long-path aware and shows deep folders with the \\\\?\\ prefix, but Windows itself decides
what other programs may open.
SFTP/SMB/FTP browsing (Ctrl+K) relies on GVfs and is not available on Windows; open network shares as
UNC paths (\\\\server\\share) in the address bar. Symbolic links are skipped when copying.

License: MIT (LICENSE). Third-party components: THIRD_PARTY_NOTICES.md and the licenses folder.
EOF
( cd "$OUT" && zip -qr "$NAME-$VERSION-windows-x86_64.zip" "$(basename "$PKG")" && sha256sum "$NAME-$VERSION-windows-x86_64.zip" > SHA256SUMS-windows )
echo "built: $OUT/$NAME-$VERSION-windows-x86_64.zip"
