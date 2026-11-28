#!/usr/bin/env python3
"""License gate for the bundled runtime packages of the Windows build.

Reads lines `<package>|<license string from pacman -Qi>` on stdin and decides, per package,
whether it may be bundled without a human decision:

  accepted   permissive licenses, LGPL (the DLLs are separate and replaceable), MPL, and strong
             copyleft only together with a linking exception (GCC runtime library exception)
  review     strong GPL/AGPL without exception, `custom:` licenses, and anything unknown
             -> the build fails unless the package is listed in packaging/windows/reviewed-packages.txt
             (a maintainer has read the license and decided)

Exit status 0 = nothing to review, 1 = something needs review. `--selftest` checks the rules.
"""
import re
import sys

# Permissive and library-level licenses that need no decision. Deliberately narrow:
# BSD only with 1-3 clauses (4-clause has the advertising clause), CC-BY and CC-BY-SA only
# (NonCommercial and NoDerivatives variants would block distribution of the package).
ACCEPT = re.compile(
    r"^(spdx:)?(MIT(-0)?|BSD|BSD-[123]-Clause|ISC|Zlib|ZLIB|Apache[-\w.]*|LGPL[-\w.]*|MPL[-\w.]*|Unlicense|"
    r"CC0[-\w.]*|BSL[-\w.]*|HPND[-\w.]*|libpng[-\w.]*|Libpng[-\w.]*|Unicode[-\w.]*|OFL[-\w.]*|"
    r"CC-BY(-SA)?-[0-9.]+|PSF[-\w.]*|Python[-\w.]*|X11|Expat|public-domain|PublicDomain)$", re.I)
# Exceptions that really permit linking a program under any license to the GPL'd library.
LINKING_EXCEPTION = re.compile(r"^(GCC-exception-[0-9.]+|Classpath-exception-[0-9.]+|LGPL-3\.0-linking-exception)$", re.I)
# Strong copyleft token: GPL/AGPL not preceded by an "L" (so LGPL is not matched).
STRONG = re.compile(r"(?<![Ll])\bA?GPL", re.I)


def decide(license_string, reviewed=False):
    """Returns ('accepted'|'review', reason)."""
    if reviewed:
        return "accepted", "reviewed by a maintainer"
    text = license_string.strip()
    if not text:
        return "review", "no license information in the package metadata"
    # An explicit SPDX "A OR B": the distributor may use either, so one acceptable side is enough.
    if re.search(r"\sOR\s", text):
        sides = [decide(side, False) for side in re.split(r"\s+OR\s+", text)]
        if any(v == "accepted" for v, _ in sides):
            return "accepted", ""
        return "review", "; ".join(w for _, w in sides if w)
    tokens = [t for t in re.split(r"[\s,]+", text) if t and t.upper() not in {"AND", "OR"}]
    problems = []
    i = 0
    while i < len(tokens):
        tok = tokens[i]
        if tok.lower().startswith("custom:"):
            problems.append(f"{tok}: custom license, needs a human review")
        elif STRONG.search(tok):
            # Strong copyleft is fine only with a linking exception attached to THIS token: "X WITH <exception>".
            if i + 2 < len(tokens) + 0 and tokens[i + 1].upper() == "WITH" and LINKING_EXCEPTION.match(tokens[i + 2]):
                i += 2
            else:
                problems.append(f"{tok}: strong copyleft without a recognised linking exception")
        elif tok.upper() == "WITH":
            problems.append("a WITH clause that does not follow a strong copyleft license")
        elif ACCEPT.match(tok):
            pass
        else:
            problems.append(f"{tok}: not on the list of known licenses")
        i += 1
    return ("review", "; ".join(problems)) if problems else ("accepted", "")


def selftest():
    cases = [
        ("MIT", False, "accepted"), ("LGPL-2.1-or-later", False, "accepted"),
        ("spdx:LGPL-2.1-or-later", False, "accepted"), ("LGPL-3.0-or-later  CC-BY-SA-3.0", False, "accepted"),
        ("Apache-2.0 MIT", False, "accepted"), ("Zlib", False, "accepted"),
        ("GPL-3.0-or-later WITH GCC-exception-3.1", False, "accepted"),
        ("GPL-3.0-or-later", False, "review"), ("AGPL-3.0-only", False, "review"),
        ("GPL-2.0-only MIT", False, "review"), ("custom:FTL", False, "review"),
        ("custom:FTL", True, "accepted"), ("", False, "review"),
        ("LGPL-3.0-or-later OR GPL-2.0-or-later", False, "accepted"), ("GPL-2.0-only OR GPL-3.0-only", False, "review"),
        ("CC-BY-4.0", False, "accepted"), ("CC-BY-SA-3.0", False, "accepted"),
        ("CC-BY-NC-4.0", False, "review"), ("CC-BY-ND-4.0", False, "review"), ("CC-BY-NC-SA-3.0", False, "review"),
        ("BSD-3-Clause", False, "accepted"), ("BSD-4-Clause", False, "review"),
        ("GPL-3.0-or-later WITH GCC-exception-3.1 AND GPL-2.0-only", False, "review"),
        ("GPL-3.0-or-later WITH GCC-exception-3.1 AND MIT", False, "accepted"),
        ("GPL-2.0-or-later exception", False, "review"), ("GPL-3.0-or-later WITH Bison-exception-2.2", False, "review"),
        ("GPL-2.0-only WITH Classpath-exception-2.0", False, "accepted"),
        ("SomethingWeird-1.0", False, "review"), ("GPL3", False, "review"), ("LGPL3", False, "accepted"),
    ]
    bad = [(s, r, decide(s, r)[0], want) for s, r, want in cases if decide(s, r)[0] != want]
    for s, r, got, want in bad:
        print(f"SELFTEST FAIL: {s!r} reviewed={r}: got {got}, wanted {want}", file=sys.stderr)
    print(f"selftest: {len(cases) - len(bad)}/{len(cases)} ok")
    return 1 if bad else 0


def main():
    if "--selftest" in sys.argv:
        return selftest()
    reviewed = set()
    for arg in sys.argv[1:]:
        if arg.startswith("--reviewed="):
            with open(arg.split("=", 1)[1], encoding="utf-8") as fh:
                reviewed = {l.split("#")[0].strip() for l in fh if l.split("#")[0].strip()}
    failures = 0
    for line in sys.stdin:
        if "|" not in line:
            continue
        pkg, lic = line.rstrip("\n").split("|", 1)
        verdict, why = decide(lic, pkg in reviewed)
        print(f"{verdict.upper():8} {pkg}: {lic or '(none)'}" + (f"  -> {why}" if why else ""))
        failures += verdict == "review"
    if failures:
        print(f"\n{failures} package(s) need a license review. Read their license, then add the package name "
              f"to packaging/windows/reviewed-packages.txt.", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
