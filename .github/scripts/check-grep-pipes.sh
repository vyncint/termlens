#!/usr/bin/env bash
# No script here may pipe into `grep -q` under `set -o pipefail` (#937).
#
# `grep -q` stops reading at its first match. A writer that still has
# something for it then gets SIGPIPE, the pipeline's status is 141, and the
# `if` around it takes the match for no match. Where a match is the thing to
# refuse, the gate passes: the attribution gate let through a banned trailer
# at the top of a message of more than 64 KiB, which is what a pipe holds. A
# shorter text is a race. A here-string has no writer to kill:
#
#   grep -q PATTERN <<<"$text"
#
# Read are the scripts of this repository, the composite actions and the
# workflows, each if it sets pipefail: by name, or with `shell: bash`, which
# GitHub runs with it. A step that names no shell runs without.
#
# Usage: check-grep-pipes.sh [file ...]
set -euo pipefail

if [ $# -eq 0 ]; then
  cd "$(dirname "${BASH_SOURCE[0]}")/../.."
  set -- .github/scripts/*.sh tools/*.sh tools/*/run.sh .github/actions/*/action.yml .github/workflows/*.yml
fi

python3 - "$@" <<'PY'
import re, sys

# A pipe, not `||`; then `grep`, perhaps on the next line, with `-q` among the
# options that come before its pattern.
gap = r"(?:\s|\\\n)*"
piped = re.compile(r"(?<!\|)\|(?!\|)&?" + gap + r"(?:(?:\w+=\S*|command)\s+)*[ef]?grep\s+"
                   r"(?:-\S+\s+)*?(?:-[A-Za-z]*q[A-Za-z]*|--quiet|--silent)(?=\s|$)")
found = read = 0
for path in sys.argv[1:]:
    text = open(path, encoding="utf-8").read()
    # Blanked rather than dropped, so that the lines keep their numbers.
    text = re.sub(r"(?m)^[ \t]*#.*$", "", text)
    if not re.search(r"\bpipefail\b|(?m:^[ \t]*(?:- )?shell:[ \t]*bash\b)", text):
        continue
    read += 1
    for match in piped.finditer(text):
        found += 1
        print("::error file=%s,line=%d::pipes into `grep -q` under pipefail, which can read a match as no match: use `grep -q PATTERN <<<\"$text\"`"
              % (path, text.count("\n", 0, match.start()) + 1))
if found:
    sys.exit(1)
print("grep pipes: none into `grep -q` in the %d files that set pipefail" % read)
PY
