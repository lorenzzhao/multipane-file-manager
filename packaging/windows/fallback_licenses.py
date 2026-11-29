#!/usr/bin/env python3
"""Standard license texts for a bundled package that installs no license file of its own.

  fallback_licenses.py "<license string from pacman -Qi>" <target folder>

Copies the standard texts (packaging/licenses/, the unmodified FSF/Apache texts) that the license
string names, plus a note saying that the package ships none. Exit status 1 if the license string
names nothing this script has a text for (the build then stops).
"""
import os
import re
import shutil
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
TEXTS = os.path.join(HERE, "..", "licenses")
# (pattern in the license string, files to copy); LGPL-3 is written on top of the GPL-3.
RULES = [
    (r"LGPL-?2\.1", ["LGPL-2.1"]),
    (r"(?<![A-Za-z])LGPL-?2(\.0)?(?![.\d])", ["LGPL-2"]),
    (r"LGPL-?3", ["LGPL-3", "GPL-3"]),
    (r"(?<![L\w])GPL-?2", ["GPL-2"]),
    (r"(?<![L\w])GPL-?3", ["GPL-3"]),
    (r"Apache-?2", ["Apache-2.0"]),
]


def main():
    license_string, target = sys.argv[1], sys.argv[2]
    wanted = []
    for pattern, files in RULES:
        if re.search(pattern, license_string):
            wanted += [f for f in files if f not in wanted]
    if not wanted:
        return 1
    os.makedirs(target, exist_ok=True)
    for name in wanted:
        shutil.copyfile(os.path.join(TEXTS, name), os.path.join(target, name))
    with open(os.path.join(target, "NOTE.txt"), "w", encoding="utf-8") as fh:
        fh.write(
            f"This package declares the license: {license_string}\n"
            "It installs no license file of its own. The standard text(s) of the license(s) it names are\n"
            "included here: " + ", ".join(wanted) + " (unmodified, as published by their authors).\n"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
