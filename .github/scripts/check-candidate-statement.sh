#!/usr/bin/env bash
# The stability-candidate statement is made in three places — README.md,
# the CHANGELOG header and docs/STABILITY.md — and #328/#334 ask that they
# say the same thing in the same words. Three hand-maintained copies of one
# promise drift; this makes the promise checked rather than maintained.
# The canonical text is the paragraph in docs/STABILITY.md that opens with
# the bold "X.Y.Z is the stability candidate" and ends at the blank line.
#
# Its link may differ in one thing: the README is published, so it names the
# documents of its own release (tools/version.sh), and the two others do not.
#
# usage: .github/scripts/check-candidate-statement.sh [ROOT]
set -euo pipefail

cd "${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"

python3 - <<'PY'
import re
import sys


def read(path):
    with open(path, encoding="utf-8") as file:
        return re.sub(r"(/vyncint/termlens/blob)/(?:main|v[\d.]+)/", r"\1/", file.read())


found = re.search(r"^\*\*[\d.]+ is the stability candidate\*\*.*?(?=^$|\Z)", read("docs/STABILITY.md"), re.M | re.S)
if not found:
    sys.exit("::error::docs/STABILITY.md has no stability-candidate statement")
statement = found[0].rstrip("\n")

faults = 0
for path in ("README.md", "CHANGELOG.md"):
    if statement in read(path):
        print(f"candidate statement: {path} carries it ({statement.count(chr(10)) + 1} lines)")
    else:
        faults += 1
        print(f"::error::{path} does not carry the stability-candidate statement in the same words as docs/STABILITY.md:")
        print(re.sub("^", "  ", statement, flags=re.M))
sys.exit(1 if faults else 0)
PY
