
### GPL-licensed libraries inside the AppImage

The Ubuntu build of GTK 4 (`libgtk-4.so.1`) links `libcairo-script-interpreter`, which in turn needs `liblzo2`
(GPL-2.0-or-later, without a linking exception). `libtiff` needs `libjbig` (GPL-2.0-or-later). Both are therefore
part of the AppImage although multipane-file-manager does not use their functions. Consequences for whoever
distributes the AppImage: the AppImage as a whole must be offered under terms that satisfy the GPL for these two
libraries (full license text: `usr/share/licenses/liblzo2-2/copyright`, `usr/share/licenses/libjbig0/copyright`;
source: SOURCE_OFFER.txt). multipane-file-manager's MIT license is compatible with that. The `tar.gz` does not
contain these libraries (it uses the GTK of the target system).
