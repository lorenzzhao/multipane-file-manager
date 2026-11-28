#!/usr/bin/env python3
"""Packs an AppDir into an AppImage without appimagetool.

An AppImage (type 2) is the AppImage runtime (a small ELF program) followed by a squashfs image
of the AppDir. appimagetool only glues these together, so when it is not available the runtime
can be taken from an AppImage that is already on the machine (for example one built earlier
with appimagetool) and the squashfs made with mksquashfs.

  appimage_pack.py <AppDir> <output.AppImage> <existing.AppImage>

The squashfs compression is the one the runtime of the source AppImage was built for.
"""
import os
import struct
import subprocess
import sys
import tempfile

COMPRESSORS = {1: "gzip", 2: "lzma", 3: "lzo", 4: "xz", 5: "lz4", 6: "zstd"}


def runtime_of(path):
    """Returns (runtime bytes, compressor name) of an existing type 2 AppImage."""
    with open(path, "rb") as fh:
        header = fh.read(64)
        if header[:4] != b"\x7fELF":
            raise SystemExit(f"{path} is not an AppImage (no ELF header)")
        shoff = struct.unpack_from("<Q", header, 0x28)[0]
        shentsize, shnum = struct.unpack_from("<HH", header, 0x3A)
        end = shoff + shentsize * shnum  # the squashfs starts right after the ELF file
        fh.seek(end)
        if fh.read(4) != b"hsqs":
            raise SystemExit(f"{path}: no squashfs image after the runtime (type 1 AppImage?)")
        fh.seek(end + 20)
        compression = struct.unpack("<H", fh.read(2))[0]
        fh.seek(0)
        return fh.read(end), COMPRESSORS.get(compression, "zstd")


def main():
    appdir, output, source = sys.argv[1:4]
    runtime, compressor = runtime_of(source)
    with tempfile.TemporaryDirectory() as tmp:
        image = os.path.join(tmp, "app.squashfs")
        subprocess.run(
            ["mksquashfs", appdir, image, "-root-owned", "-noappend", "-quiet", "-no-progress", "-comp", compressor],
            check=True,
        )
        with open(output, "wb") as out, open(image, "rb") as img:
            out.write(runtime)
            while chunk := img.read(1 << 20):
                out.write(chunk)
    os.chmod(output, 0o755)
    print(f"packed {output} (runtime from {source}, squashfs {compressor})")


if __name__ == "__main__":
    main()
