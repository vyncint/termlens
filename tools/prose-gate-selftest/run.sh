#!/usr/bin/env bash
# Proves the prose gate counts what a reader reads, and goes red one word past
# its limits, before a green run of it is trusted (#1032).
#
# Each case runs the gate on one crafted file.
#
# Usage: tools/prose-gate-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-prose.sh"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

# `words <count>`: that many words, without a full stop.
words() {
  printf 'word%.0s ' $(seq "$1")
}

# `case_ <label> <line the gate must name, or "none"> <line of the file ...>`
case_() {
  label=$1
  line=$2
  shift 2
  printf '%s\n' "$@" > "$scratch/file.md"
  got=0
  "$gate" "$scratch/file.md" > "$scratch/out.log" 2>&1 || got=$?
  if [ "$line" = none ] && [ "$got" -eq 0 ]; then
    printf '  ok    %-62s exit %s\n' "$label" "$got"
  elif [ "$line" != none ] && [ "$got" -ne 0 ] && grep -Fq ",line=$line::" "$scratch/out.log"; then
    printf '  ok    %-62s exit %s, line %s\n' "$label" "$got" "$line"
  else
    printf '  FAIL  %-62s exit %s, expected line: %s\n' "$label" "$got" "$line" >&2
    sed 's/^/        /' "$scratch/out.log" >&2
    status=1
  fi
}

case_ "a sentence of 45 words passes" none "$(words 45)."
case_ "one of 46 fails" 1 "$(words 46)."
case_ "a sentence over two lines is one sentence" 3 "# Title" "" "$(words 30)" "$(words 16)."
case_ "a colon and a semicolon do not end a sentence" 1 "$(words 23): $(words 23)."
case_ "a full stop does, before a small letter too" none "$(words 40). termlens $(words 40)."
case_ "...and so do a question mark and a closing bracket" none "$(words 40)? ($(words 40).) $(words 40)."
case_ "\"e.g.\" does not" 1 "$(words 23), e.g. $(words 23)."
case_ "the line is the one on which the sentence begins" 2 "A short one. Another." "$(words 46)."
case_ "a paragraph of 120 words in short sentences passes" none "$(words 40). $(words 40). $(words 40)."
case_ "one of 121 fails" 1 "$(words 41). $(words 40). $(words 40)."
case_ "a list item is a paragraph of its own" none \
  "- $(words 40). $(words 40)." "- $(words 40). $(words 40)." "1. $(words 40)."
case_ "...and is counted" 3 "- short" "" "- $(words 46)."
case_ "a quotation is counted" 1 "> $(words 46)."
case_ "a code span is one word, however long" none \
  "$(words 40) \`$(words 30)\` and \`\`$(words 9)\` $(words 9)\`\`."
case_ "...also over two lines, which keeps the line numbers" 3 \
  "Here \`a code span" "over two lines\` ends." "$(words 46)."
case_ "a link is the words it shows" 1 "$(words 44) [two words](https://example.com/a/b)."
case_ "...and not its address" none "$(words 43) [two words](https://example.com/a/b \"$(words 9)\")."
case_ "code blocks, tables and headings are left out" none \
  '```text' "$(words 60)" '```' "~~~" "$(words 60)" '```' "$(words 60)" "~~~" \
  "| $(words 60) |" "# $(words 60)"
case_ "...and what follows a code block is read" 4 '```text' "a" '```' "$(words 46)."
case_ "a comment and the front matter are left out" none \
  "---" "description: $(words 60)" "---" "<!-- $(words 60)" "$(words 60) -->" "Text."
case_ "...and what follows them is read" 5 "---" "a: b" "---" "<!-- a -->" "$(words 46)."

# The default list: every document in it is there, and the gate passes on it.
got=0
"$gate" > "$scratch/out.log" 2>&1 || got=$?
if [ "$got" -eq 0 ]; then
  printf '  ok    %-62s exit %s\n' "the documents of this repository pass" "$got"
else
  printf '  FAIL  %-62s exit %s\n' "the documents of this repository pass" "$got" >&2
  sed 's/^/        /' "$scratch/out.log" >&2
  status=1
fi

if [ "$status" -eq 0 ]; then
  echo "prose gate selftest: the gate counts words as a reader does, and fails one past each limit"
fi
exit "$status"
