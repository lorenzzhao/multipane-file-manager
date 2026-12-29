#!/usr/bin/env python3
"""Notices of the Java/Kotlin libraries inside the Android app (a section for gen_notices.py --extra).

Reads the output of `gradlew :app:dependencies --configuration playReleaseRuntimeClasspath` and takes the
LICENSE and NOTICE files out of the libraries in the Gradle cache. Texts that a library does not ship
come from packaging/licenses/java/ (copied from its repository). Use packaging/android-notices.sh.

Exit status 2: a library is not in LIBRARIES or its text is missing.
"""
import io
import os
import re
import sys
import zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
# group (or group:artifact) -> (title, licence, copyright line or None, own text in licenses/java or None).
# Only add a library here after reading its licence.
LIBRARIES = {
    "androidx": ("AndroidX and Jetpack Compose", "Apache-2.0", "Copyright The Android Open Source Project", None),
    "org.jetbrains.kotlin": ("Kotlin standard library", "Apache-2.0", "Copyright JetBrains s.r.o. and Kotlin Programming Language contributors", None),
    "org.jetbrains.kotlinx": ("kotlinx.coroutines", "Apache-2.0", "Copyright JetBrains s.r.o. and contributors", None),
    "org.jetbrains:annotations": ("JetBrains annotations", "Apache-2.0", "Copyright JetBrains s.r.o.", None),
    "org.jspecify": ("JSpecify", "Apache-2.0", "Copyright The JSpecify Authors", None),
    "com.google.guava": ("Guava", "Apache-2.0", "Copyright The Guava Authors", None),
    "com.google.errorprone": ("Error Prone annotations", "Apache-2.0", "Copyright The Error Prone Authors", None),
    "com.google.j2objc": ("J2ObjC annotations", "Apache-2.0", "Copyright Google Inc.", None),
    "com.hierynomus:smbj": ("SMBJ (SMB client)", "Apache-2.0", "Copyright (C) 2016 - SMBJ Contributors", None),
    "com.hierynomus:asn-one": ("asn-one", "Apache-2.0", "Copyright 2016 Jeroen van Erp", None),
    "commons-io": ("Apache Commons IO", "Apache-2.0", None, None),
    "org.apache.commons": ("Apache Commons Lang", "Apache-2.0", None, None),
    "com.rapid7.client": ("dcerpc (smbj-rpc)", "BSD-3-Clause", None, "dcerpc.txt"),
    "net.engio": ("MBassador", "MIT", None, "mbassador.txt"),
    "org.bouncycastle": ("Bouncy Castle", "MIT", None, None),
    "org.slf4j": ("SLF4J API", "MIT", None, None),
}
FILE = re.compile(r"^(META-INF/)?(LICEN[SC]E|NOTICE)([-_.](txt|md))?$", re.I)


def library(group, artifact):
    for key in (f"{group}:{artifact}", group, group.split(".")[0]):
        if key in LIBRARIES:
            return key
    return None


def shipped_files(path):
    """(name, text) of the licence and notice files of a jar or aar."""
    out = []
    with zipfile.ZipFile(path) as z:
        inner = [z] + [zipfile.ZipFile(io.BytesIO(z.read(n))) for n in z.namelist() if n == "classes.jar"]
        for part in inner:
            for n in part.namelist():
                if FILE.match(n):
                    out.append((os.path.basename(n), part.read(n).decode("utf-8", "replace").replace("\r\n", "\n").strip("\n")))
    return out


def main():
    if len(sys.argv) != 3:
        sys.exit("usage: java_notices.py <gradle dependency list> <output.md>")
    cache = os.path.join(os.environ.get("GRADLE_USER_HOME", os.path.expanduser("~/.gradle")), "caches/modules-2/files-2.1")
    wanted = set()
    with open(sys.argv[1], encoding="utf-8") as fh:
        for line in fh:
            m = re.match(r"^[| +\\-]+(\S+?):(\S+?)(?::(\S+))?(?: -> (\S+))?(?: \([*c]\))?$", line.rstrip())
            if m and (m.group(4) or m.group(3)):
                wanted.add((m.group(1), m.group(2), m.group(4) or m.group(3)))
    if not wanted:
        sys.exit("no libraries in the dependency list")

    problems, groups = [], {}
    for g, a, v in sorted(wanted):
        folder = os.path.join(cache, g, a, v)
        files = [os.path.join(d, f) for d, _, fs in os.walk(folder) for f in fs
                 if f.endswith((".jar", ".aar")) and not f.endswith(("-sources.jar", "-javadoc.jar"))]
        if not os.path.isdir(folder):
            problems.append(f"{g}:{a}:{v}: not in the Gradle cache: build the app first")
            continue
        if not files:
            continue  # a platform (BOM) or a pointer to the -android/-jvm artifact: nothing is bundled
        key = library(g, a)
        if key is None:
            problems.append(f"{g}:{a}:{v}: unknown library: read its licence, then add it to LIBRARIES")
            continue
        entry = groups.setdefault(key, {"names": [], "files": {}})
        entry["names"].append(f"{a} {v}")
        for f in files:
            for name, text in shipped_files(f):
                entry["files"].setdefault(text, name)

    with open(os.path.join(HERE, "licenses", "Apache-2.0"), encoding="utf-8") as fh:
        apache = fh.read().strip("\n")
    out = ["## Java and Kotlin libraries of the Android app\n",
           "The Android package also contains these libraries, each under the licence named here.\n",
           "| Library | Licence | Parts and versions |\n|---|---|---|"]
    order = sorted(groups, key=lambda k: LIBRARIES[k][0].lower())
    for key in order:
        title, licence, _, _ = LIBRARIES[key]
        out.append(f"| {title} | {licence} | {', '.join(groups[key]['names'])} |")
    out.append("")
    for key in order:
        title, licence, holder, own = LIBRARIES[key]
        out.append(f"### {title} ({licence})\n")
        if holder:
            out.append(holder + "\n")
        texts = [(n, t) for t, n in groups[key]["files"].items()]
        if own:
            with open(os.path.join(HERE, "licenses/java", own), encoding="utf-8") as fh:
                texts.append(("LICENSE", fh.read().strip("\n")))
        if licence == "Apache-2.0":
            out.append("Licensed under the Apache License 2.0; the full text is at the end of this section.\n")
            # the licence itself is printed once, below; everything else (NOTICE) here
            texts = [(n, t) for n, t in texts if not n.upper().startswith("LICEN")]
        elif not any(n.upper().startswith("LICEN") for n, _ in texts):
            problems.append(f"{title}: no licence text: add it to packaging/licenses/java/")
        for name, text in texts:
            out += [f"{name}:\n", "```text", text, "```\n"]
    out += ["### Apache License 2.0\n", "```text", apache, "```\n",
            "The app runs on the Android operating system of the device, which is not part of this package."]
    with open(sys.argv[2], "w", encoding="utf-8") as fh:
        fh.write("\n".join(out) + "\n")
    for p in problems:
        print("REVIEW", p, file=sys.stderr)
    print(f"{sum(len(g['names']) for g in groups.values())} Java/Kotlin libraries, {len(problems)} item(s) to review", file=sys.stderr)
    return 2 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
