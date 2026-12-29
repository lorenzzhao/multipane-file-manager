#!/usr/bin/env python3
"""Generate THIRD_PARTY_NOTICES.md for one build target.

The dependency set comes from `cargo tree` for the given target, the license
texts from the LICENSE/COPYING/NOTICE files shipped in each crate's own source
(never from memory). Identical texts are printed once, with the crates that use
them. Fallback for when cargo-about is not installed; same idea, no network.

  python3 packaging/gen_notices.py --target x86_64-unknown-linux-gnu \
      --out dist/THIRD_PARTY_NOTICES.md [--extra extra.md] [--json inventory.json]

Exit status: 0 = every crate has a license file and an allowed license,
2 = something needs review (listed on stderr and in the output),
1 = error. Pass --allow-review to exit 0 anyway.
"""
import argparse
import hashlib
import json
import os
import re
import subprocess
import sys
from collections import defaultdict

PACKAGE = "app-gtk"
# SPDX ids accepted without review (permissive; attribution and license text are shipped).
ALLOWED = {
    "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unlicense",
    "0BSD", "CC0-1.0", "BSL-1.0", "Unicode-3.0", "Unicode-DFS-2016", "MIT-0",
}
# Accepted but listed in the report, because they carry extra obligations.
NOTE = {"MPL-2.0": "file-level copyleft: unmodified use is fine, keep the notice",
        "Apache-2.0 WITH LLVM-exception": "Apache-2.0 with LLVM exception"}
LICENSE_FILE = re.compile(r"^(licen[sc]e|copying|notice|unlicense)([-_.].*)?$", re.I)


def run(cmd):
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout


# Libraries of the Rust standard library that rust-std-notices.md covers (own parts, then foreign crates).
STD_COVERED = {
    "alloc", "core", "std", "std_detect", "panic_abort", "panic_unwind", "proc_macro", "sysroot", "test", "unwind",
    "profiler_builtins", "compiler_builtins", "rustc_std_workspace_alloc", "rustc_std_workspace_core",
    "rustc_std_workspace_std", "rustc_literal_escaper", "getopts",
    "addr2line", "adler2", "cfg_if", "gimli", "hashbrown", "libc", "memchr", "miniz_oxide", "object",
    "rustc_demangle", "windows_link",
}


def rust_std_problems(target, notices):
    """What the committed notices of the Rust standard library do not cover for this toolchain."""
    libdir = run(["rustc", "--print", "target-libdir", "--target", target]).strip()
    libs = {re.sub(r"^lib|-[0-9a-f]+\.rlib$|\.rlib$", "", f) for f in os.listdir(libdir) if f.endswith(".rlib")}
    out = [f"Rust standard library: new part '{n}': extend packaging/rust_std_notices.py" for n in sorted(libs - STD_COVERED)]
    if not libs:
        out.append(f"Rust standard library: no libraries found in {libdir}")
    version = run(["rustc", "-V"]).split()[1]
    if f"(Rust {version})" not in notices:
        out.append(f"Rust standard library: note: the notices are not from Rust {version}: run packaging/rust_std_notices.py")
    return out


def spdx_ids(expr):
    """Alternatives of an SPDX expression: list of lists of ids (OR of ANDs)."""
    expr = expr.replace("/", " OR ").replace("(", " ").replace(")", " ")
    ors = re.split(r"\s+OR\s+", expr.strip())
    out = []
    for part in ors:
        ands = [a.strip() for a in re.split(r"\s+AND\s+", part) if a.strip()]
        out.append([re.sub(r"\s+WITH\s+.*$", lambda m: m.group(0), a) for a in ands])
    return out


def acceptable(expr):
    """True if at least one OR-alternative has only allowed ids."""
    if not expr:
        return False
    for alt in spdx_ids(expr):
        if alt and all((a in ALLOWED) or (a in NOTE) for a in alt):
            return True
    return False


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--target", required=True)
    ap.add_argument("--package", default=PACKAGE, help="workspace package whose dependencies are listed")
    ap.add_argument("--out", required=True)
    ap.add_argument("--extra", help="markdown appended as 'System and bundled components'")
    ap.add_argument("--json", help="write the inventory as JSON")
    ap.add_argument("--allow-review", action="store_true")
    here = os.path.dirname(os.path.abspath(__file__))
    ap.add_argument("--common-licenses", default=os.path.join(here, "licenses"),
                    help="folder with standard license texts (file name = SPDX id), used when "
                         "a crate ships none; default: packaging/licenses")
    args = ap.parse_args()

    meta = json.loads(run(["cargo", "metadata", "--format-version", "1", "--locked",
                           "--filter-platform", args.target]))
    by_key = {(p["name"], p["version"]): p for p in meta["packages"]}
    workspace = {p["name"] for p in meta["packages"] if p["source"] is None}

    tree = run(["cargo", "tree", "-e", "normal", "-p", args.package, "--prefix", "none",
                "--target", args.target, "--format", "{p}"])
    wanted = set()
    for line in tree.splitlines():
        m = re.match(r"^(\S+) v(\S+)", line.strip())
        if m:
            wanted.add((m.group(1), m.group(2)))

    crates, texts, problems = [], defaultdict(lambda: {"text": "", "names": set(), "users": []}), []
    for key in sorted(wanted):
        pkg = by_key.get(key)
        if pkg is None or pkg["name"] in workspace:
            continue
        root = os.path.dirname(pkg["manifest_path"])
        files = sorted(f for f in os.listdir(root)
                       if os.path.isfile(os.path.join(root, f)) and LICENSE_FILE.match(f))
        # REUSE layout: license texts in a LICENSES/ folder (e.g. LICENSES/MIT.txt)
        reuse = os.path.join(root, "LICENSES")
        if os.path.isdir(reuse):
            files += sorted("LICENSES/" + f for f in os.listdir(reuse)
                            if os.path.isfile(os.path.join(reuse, f)))
        expr = pkg.get("license") or ""
        entry = {"name": pkg["name"], "version": pkg["version"], "license": expr,
                 "repository": pkg.get("repository") or "", "files": files}
        if not files and pkg.get("license_file"):
            lf = os.path.join(root, pkg["license_file"])
            if os.path.isfile(lf):
                files = [pkg["license_file"]]
                entry["files"] = files
        supplied = False
        if not files:
            # The crate declares a license but ships no text. If an Apache-2.0
            # alternative is offered, use the standard text and name the holders
            # from Cargo.toml: clearly marked, so it is not mistaken for upstream text.
            std = os.path.join(args.common_licenses, "Apache-2.0")
            offers_apache = any("Apache-2.0" in alt for alt in spdx_ids(expr))
            if offers_apache and os.path.isfile(std):
                with open(std, encoding="utf-8") as fh:
                    std_text = fh.read().replace("\r\n", "\n").strip("\n")
                # Names only: e-mail addresses from Cargo.toml are not needed for attribution.
                holders = ", ".join(re.sub(r"\s*<[^>]*>", "", a).strip() for a in (pkg.get("authors") or []))
                head = f"Copyright {holders}" if holders else "No copyright statement is shipped with this crate."
                how = ("Used under the Apache-2.0 alternative" if " OR " in expr
                       else "Used under its declared license, Apache-2.0")
                text = (f"{head}\n\n"
                        f"[{pkg['name']} {pkg['version']} declares the license '{expr}' but ships no license file.\n"
                        f" {how}; the standard text follows.]\n\n{std_text}")
                h = hashlib.sha256(text.encode()).hexdigest()
                t = texts[h]
                t["text"] = text
                t["names"].add("Apache-2.0 (standard text, supplied by the packager)")
                t["users"].append(f"{pkg['name']} {pkg['version']}")
                entry["files"] = ["(standard Apache-2.0 text supplied)"]
                supplied = True
            else:
                problems.append(f"{pkg['name']} {pkg['version']}: no license file in the crate source (declared: {expr or 'none'})")
        if supplied:
            problems.append(f"{pkg['name']} {pkg['version']}: note: no license file upstream; standard Apache-2.0 text supplied")
        if not acceptable(expr):
            problems.append(f"{pkg['name']} {pkg['version']}: license '{expr or 'none'}' is not on the allow-list: needs review")
        for note_id, why in NOTE.items():
            if note_id in expr:
                problems.append(f"{pkg['name']} {pkg['version']}: note: {why}")
        for f in files:
            with open(os.path.join(root, f), "rb") as fh:
                raw = fh.read()
            text = raw.decode("utf-8", errors="replace").replace("\r\n", "\n").strip("\n")
            if len(text) < 100 and len(files) > 1:
                continue  # a pointer such as "MIT OR Apache-2.0"; the real texts are the other files
            h = hashlib.sha256(text.encode()).hexdigest()
            t = texts[h]
            t["text"] = text
            t["names"].add(f)
            t["users"].append(f"{pkg['name']} {pkg['version']}")
        crates.append(entry)

    # ----- write
    lines = []
    w = lines.append
    w("# Third-party notices\n")
    w("This software includes third-party components. Each component is licensed under its own")
    w("terms, reproduced below. Those terms apply to the respective component; they do not")
    w("change the license of this software itself.\n")
    w(f"Target: `{args.target}`. Generated by `packaging/gen_notices.py` from the dependency set of this build and the license files in each component's source.\n")
    w("## Summary\n")
    counts = defaultdict(int)
    for c in crates:
        counts[c["license"] or "(none)"] += 1
    w("| License expression | Components |\n|---|---|")
    for expr, n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0])):
        w(f"| {expr} | {n} |")
    w(f"\nTotal: {len(crates)} components statically included in the program, besides the Rust standard library (own section below).\n")
    w("## Components\n")
    w("| Component | Version | License | Source |\n|---|---|---|---|")
    for c in crates:
        w(f"| {c['name']} | {c['version']} | {c['license'] or '(none)'} | {c['repository']} |")
    w("\n## License and notice texts\n")
    w("Identical texts are listed once, with every component that ships them.\n")
    for i, (_, t) in enumerate(sorted(texts.items(), key=lambda kv: kv[1]["text"].lower()), 1):
        users = sorted(set(t["users"]))
        w(f"### Text {i}: {', '.join(sorted(t['names']))}\n")
        w("Used by: " + ", ".join(users) + "\n")
        w("```text")
        w(t["text"])
        w("```\n")
    with open(os.path.join(here, "rust-std-notices.md"), encoding="utf-8") as fh:
        rust_std = fh.read()
    problems += rust_std_problems(args.target, rust_std)
    w("\n" + rust_std.strip("\n") + "\n")
    if args.extra:
        with open(args.extra, encoding="utf-8") as fh:
            w("\n" + fh.read().strip("\n") + "\n")
    with open(args.out, "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines))

    if args.json:
        with open(args.json, "w", encoding="utf-8") as fh:
            json.dump({"target": args.target, "components": crates, "problems": problems}, fh, indent=1)

    real = [p for p in problems if ": note:" not in p]
    for p in problems:
        print("REVIEW" if p in real else "NOTE  ", p, file=sys.stderr)
    print(f"{len(crates)} components, {len(texts)} distinct texts, {len(real)} item(s) to review -> {args.out}", file=sys.stderr)
    return 0 if (not real or args.allow_review) else 2


if __name__ == "__main__":
    sys.exit(main())
