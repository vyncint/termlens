#!/usr/bin/env bash
# .github/scripts/check-unsafe-blocks.sh — assert that the `unsafe` code in
# the crates is exactly the count of blocks SECURITY.md documents (#706).
#
# SECURITY.md promises that unsafe is confined to a specific, audited count
# of blocks. This check ensures the documentation and implementation cannot
# drift when unsafe code is added or removed.
#
# What is counted is every `unsafe` keyword in the Rust sources, outside
# comments and string and character literals: one followed by `{` is a
# block, and any other (`unsafe impl`, `unsafe fn`, `unsafe trait`,
# `unsafe extern`, `#[unsafe(…)]`) is unsafe code that is not a block.
# SECURITY.md speaks of blocks alone, so the blocks must match its count and
# there must be no other. This counted lines holding `unsafe {`, so an
# `unsafe impl Send` passed at the old count, and two blocks on one line
# counted as one, so only a wrong count passed (#864).
#
# One use is neither: the type of a function that is unsafe to call,
# `unsafe extern "C" fn(…)`, which a C function looked up at run time has
# (#1003). A type runs nothing, and a call through it takes a block, which is
# counted. What tells it from an `unsafe fn` is that it has no name.
#
# Usage: .github/scripts/check-unsafe-blocks.sh [SECURITY.md [SRC_DIR ...]]
#   SRC_DIR defaults to crates/*/src; tools/unsafe-gate-selftest/ passes its
#   own.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

doc="${1:-SECURITY.md}"
[ "$#" -gt 0 ] && shift
if [ "$#" -eq 0 ]; then
  set -- crates/*/src
fi

if [ ! -f "$doc" ]; then
  echo "::error::document not found: $doc" >&2
  exit 1
fi

documented="$(python3 - "$doc" <<'PY'
import sys, re

doc = sys.argv[1]
text = open(doc, encoding="utf-8").read()

m = re.search(r"\*\*`unsafe` is confined to ([a-zA-Z0-9]+) audited blocks", text)
if not m:
    sys.exit(1)

val = m.group(1).lower()
words = {
    "zero": 0, "one": 1, "two": 2, "three": 3, "four": 4,
    "five": 5, "six": 6, "seven": 7, "eight": 8, "nine": 9, "ten": 10,
    "eleven": 11, "twelve": 12, "thirteen": 13, "fourteen": 14,
    "fifteen": 15, "sixteen": 16, "seventeen": 17, "eighteen": 18,
    "nineteen": 19, "twenty": 20
}
count = words.get(val, int(val) if val.isdigit() else -1)
if count < 0:
    sys.exit(1)
print(count)
PY
)" || {
  echo "::error::$doc does not carry the audited unsafe block count statement (expected pattern: '**\`unsafe\` is confined to <N> audited blocks')" >&2
  exit 1
}

# One line per `unsafe` keyword: `block <file>:<line>`, `type <file>:<line>` or
# `other <file>:<line>`.
sites="$(python3 - "$@" <<'PY'
import os, re, sys

# A Rust lexer just deep enough to tell code from comments and literals:
# `// unsafe {` and "unsafe {" are not unsafe code, and a count that read
# them would let a real block hide behind such a mention.
CHAR = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'")
RAW = re.compile(r'(?:br|cr|r)(#*)"')
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# `unsafe`, and what follows it: the brace of a block, or `fn(` with no name
# before the parenthesis, a type. (Of `extern "C"` only `extern` is left, as
# the "C" is a literal.)
SITE = re.compile(r"\bunsafe\b(?:(?P<block>\s*\{)|(?P<type>\s+(?:extern\s+)?fn\s*\())?")

def blank(s):
    return "".join(c if c == "\n" else " " for c in s)

def code_only(src):
    """`src` with every comment and literal blanked, its newlines kept."""
    out = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
        elif src.startswith("/*", i):
            # Block comments nest in Rust.
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth += 1; j += 2
                elif src.startswith("*/", j):
                    depth -= 1; j += 2
                else:
                    j += 1
        elif m := RAW.match(src, i):
            close = '"' + m.group(1)
            j = src.find(close, m.end())
            j = n if j < 0 else j + len(close)
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            j += 1
        elif c == "'" and (m := CHAR.match(src, i)):
            j = m.end()
        elif m := WORD.match(src, i):
            # A whole identifier at once, so the `r` ending `bar"` cannot
            # start a raw string; `b"…"` leaves `b` here and the string next.
            out.append(m.group(0)); i = m.end()
            continue
        else:
            out.append(c); i += 1
            continue
        out.append(blank(src[i:j])); i = j
    return "".join(out)

files = []
for top in sys.argv[1:]:
    for d, _, names in os.walk(top):
        files += [os.path.join(d, f) for f in names if f.endswith(".rs")]
for path in sorted(files):
    code = code_only(open(path, encoding="utf-8").read())
    for m in SITE.finditer(code):
        line = code.count("\n", 0, m.start()) + 1
        print(m.lastgroup or "other", f"{path}:{line}")
PY
)"

blocks="$(printf '%s\n' "$sites" | command grep -c '^block ' || true)"
others="$(printf '%s\n' "$sites" | command grep -c '^other ' || true)"
types="$(printf '%s\n' "$sites" | command grep -c '^type ' || true)"

status=0
if [ "$others" -ne 0 ]; then
  echo "::error::$doc counts unsafe blocks alone, but $* holds $others other unsafe item(s); remove them, or document them in $doc and count them in this gate:" >&2
  printf '%s\n' "$sites" | sed -n 's/^other /  /p' >&2
  status=1
fi
if [ "$blocks" -ne "$documented" ]; then
  echo "::error::unsafe block count mismatch: $doc documents $documented, but $* contains $blocks:" >&2
  printf '%s\n' "$sites" | sed -n 's/^block /  /p' >&2
  status=1
fi
[ "$status" -eq 0 ] || exit 1

echo "unsafe blocks: $doc documents $documented, matching $blocks in $*, with no other unsafe code ($types function type(s), which run nothing)"
