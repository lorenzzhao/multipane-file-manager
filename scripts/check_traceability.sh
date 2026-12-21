#!/usr/bin/env bash
# Checks docs/REQUIREMENTS.md: every requirement ID has a row in Part 5, and every test named there
# (t:<rust test>, s:"<self-test check>") exists in the sources. Exit 1 on any problem.
set -u
cd "$(dirname "$0")/.."
python3 - <<'PY'
import re, subprocess, sys
doc = open("docs/REQUIREMENTS.md", encoding="utf-8").read()
head, _, trace = doc.partition("## Part 5")
ids = re.findall(r"^\| ((?:CR|LX|AN|WN)-\d+) \|", head, re.M)
rows = dict(re.findall(r"^\| ((?:CR|LX|AN|WN)-\d+) \| (.*) \|$", trace, re.M))
bad = []
for i in ids:
    if i not in rows:
        bad.append(f"{i}: no row in Part 5")
for i in rows:
    if i not in ids:
        bad.append(f"{i}: row in Part 5 but no requirement")
rust = subprocess.run(["git", "grep", "-h", "-A2", "#\\[test\\]", "--", "crates"], capture_output=True, text=True).stdout
tests = set(re.findall(r"fn ([a-z0-9_]+)", rust))
selftest = open("crates/app-gtk/src/selftest.rs", encoding="utf-8").read()
for i, cell in rows.items():
    for name in re.findall(r"\bt:([a-z0-9_]+)", cell):
        if name not in tests:
            bad.append(f"{i}: test {name} not found")
    for text in re.findall(r's:"([^"]+)"', cell):
        if text not in selftest:
            bad.append(f"{i}: self-test check \"{text}\" not found")
    if not re.search(r"\b[tsm]:", cell):
        bad.append(f"{i}: row names no test and no manual check")
print(f"{len(ids)} requirements, {len(rows)} traceability rows")
for b in bad:
    print("PROBLEM:", b)
sys.exit(1 if bad else 0)
PY
