#!/usr/bin/env python3
"""Regenerate packaging/rust-std-notices.md: the notices of the Rust standard library.

The standard library is linked into every program, but it is not a crate that cargo lists.
Its notices come from the installed toolchain (share/doc/rust), so this needs the rust-docs
component; the result is committed, because the build machines may not have it.
Run it after a Rust update:  python3 packaging/rust_std_notices.py
"""
import glob
import html
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
# Crates inside the standard library that end up in programs (see `rlibs` in gen_notices.py).
FROM_TOOLCHAIN = ["cfg-if", "gimli", "hashbrown", "libc", "memchr", "rustc-demangle", "windows-link"]
# Not listed in the toolchain's file (they belong to the backtrace submodule).
FROM_REGISTRY = ["adler2", "miniz_oxide"]
FROM_HERE = ["addr2line", "object"]


def read(path):
    with open(path, encoding="utf-8") as fh:
        return fh.read().replace("\r\n", "\n").strip("\n")


def main():
    root = subprocess.run(["rustc", "--print", "sysroot"], check=True, capture_output=True, text=True).stdout.strip()
    version = subprocess.run(["rustc", "-V"], check=True, capture_output=True, text=True).stdout.split()[1]
    doc = os.path.join(root, "share/doc/rust")
    page = read(os.path.join(doc, "COPYRIGHT-library.html"))
    texts = {}  # text -> list of titles

    def add(text, title):
        texts.setdefault(text.strip("\n"), []).append(title)

    for name in FROM_TOOLCHAIN:
        found = False
        for m in re.finditer(r"<h3>\S+ (" + re.escape(name) + r"-\d[^<]*)</h3>(.*?)(?=<h3>|\Z)", page, re.S):
            for f, body in re.findall(r"<summary><code>(.*?)</code></summary>\s*<pre>(.*?)</pre>", m.group(2), re.S):
                body = "\n".join(line.rstrip() for line in html.unescape(body).strip().split("\n"))
                # one licence of an "MIT OR ..." choice is enough; the MIT text names the holders
                if "MIT" in f.upper():
                    add(body, m.group(1))
                    found = True
        if not found:
            sys.exit(f"no MIT text for {name} in COPYRIGHT-library.html")
    for name in FROM_REGISTRY:
        files = sorted(glob.glob(os.path.expanduser(f"~/.cargo/registry/src/*/{name}-*/LICENSE-MIT*")))
        if not files:
            sys.exit(f"no source of {name} in the cargo registry")
        add(read(files[-1]), name)
    for name in FROM_HERE:
        add(read(os.path.join(HERE, "licenses/rust-std", name + "-LICENSE-MIT")), name)

    out = [
        "## Rust standard library\n",
        f"The program contains parts of the Rust standard library (Rust {version}), used under the MIT licence:\n",
        "- Copyright (c) The Rust Project Developers (see https://thanks.rust-lang.org).",
        "- `backtrace`: Copyright (c) 2014 Alex Crichton. `std::sync::mpmc`: Copyright (c) 2019 The Crossbeam Project Developers.",
        "- `core::unicode`: Copyright (c) 1991-2024 Unicode, Inc., Unicode License v3 (text below).",
        "- `compiler_builtins`: Copyright (c) 2003-2019 University of Illinois at Urbana-Champaign, Apache-2.0 with LLVM exception"
        " (text below), and The Rust Project Developers. On Android the LLVM unwinder `libunwind` and `compiler-rt` have the same licence.",
        "",
    ]
    out += ["### MIT licence of the Rust standard library\n", "```text", read(os.path.join(doc, "licenses/MIT.txt")).replace("<year> <copyright holders>", "The Rust Project Developers"), "```\n"]
    for f, title in (("Unicode-3.0.txt", "Unicode License v3"), ("Apache-2.0.txt", "Apache License 2.0"),
                     ("LLVM-exception.txt", "LLVM exception to the Apache License 2.0")):
        out += [f"### {title}\n", "```text", read(os.path.join(doc, "licenses", f)), "```\n"]
    for text, users in texts.items():
        out += [f"### MIT licence of {', '.join(sorted(set(users)))}\n", "```text", text, "```\n"]
    with open(os.path.join(HERE, "rust-std-notices.md"), "w", encoding="utf-8") as fh:
        fh.write("\n".join(out))
    print(f"Rust {version}: {len(texts)} texts of bundled crates -> packaging/rust-std-notices.md")


if __name__ == "__main__":
    main()
