## System components (not included in this package)

This package contains only the `mpfm` program. At run time it loads the following libraries from the
operating system. They are not part of this package, are licensed by their own projects, and are
installed through the system's package manager:

- GTK 4 (4.12 or newer), GLib/GIO, Pango, Cairo, GdkPixbuf and their dependencies: GNU LGPL-2.1-or-later and other licenses of their respective projects.
- GNU C Library (glibc): GNU LGPL-2.1-or-later.
- GCC runtime library (`libgcc_s`): GNU GPL-3.0-or-later with the GCC Runtime Library Exception.
- Graphene (`libgraphene`): MIT.
- Optional, for browsing SFTP/SMB/FTP locations: GVfs (`gvfs-backends`, `gvfs-fuse`): GNU LGPL-2.0-or-later and others.

Because these libraries are linked dynamically and come from the system, they can be replaced by the
user with other versions. Their source code and license texts are available from the distribution
that provides them (for Debian and Ubuntu: `/usr/share/doc/<package>/copyright` and `apt source <package>`).
