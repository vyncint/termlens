#!/usr/bin/env bash
# Proves that the gate on the README's Quick start goes red when it should,
# before a green run of it is trusted (#1017).
#
# The gate reads a page of prose, so it can be wrong in two ways: it can take
# the wrong blocks, or none, and it can run them and call the outcome good.
# Each case below gives it a README of its own.
#
#   - it takes the first shell block, the block under each file name and the
#     code of the table, and no other: not one above the name, one in another
#     language, or one in another section
#   - a section that names no file for the test fails, and so does a README
#     without the section
#   - a first run that is green fails: the page says that it is red
#   - a page that prints another screen than the first run finds fails
#   - a test that stays red with its snapshot accepted fails, and so does a
#     row of the table that does not compile
#
# The last four follow the page for real, so they need a toolchain and the
# network, as the gate does.
#
# Usage: tools/quick-start-gate-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-quick-start.sh"
status=0
scratch="$(mktemp -d)"
gate_tmp=""
trap 'rm -rf "$scratch" $gate_tmp' EXIT

fail() {
  printf '  FAIL  %-52s %s\n' "$1" "$2" >&2
  sed 's/^/        /' "$scratch/out.log" >&2
  status=1
}

ok() { printf '  ok    %-52s exit %s\n' "$1" "$got"; }

# `refuses <label> <needle>`: the gate exits non-zero on $scratch/README.md
# and says <needle>.
refuses() {
  got=0
  "$gate" "$scratch/README.md" > "$scratch/out.log" 2>&1 || got=$?
  if [ "$got" -eq 0 ]; then
    fail "$1" "exit 0, expected non-zero"
  elif ! grep -Fq -- "$2" "$scratch/out.log"; then
    fail "$1" "output lacks: $2"
  else
    ok "$1"
  fi
}

# Which blocks it takes.
printf '%s\n' \
  '# tool' '' '```sh' 'cargo install tool' '```' '' '`tests/screen.rs`' '' '```rust' 'wrong section' '```' '' \
  '## Quick start' '' '```rust' 'above the names' '```' '' \
  '```sh' 'cargo new hello' '```' '' \
  '`src/main.rs`, the program:' '' '```text' 'another language' '```' '' '```rust' 'the program' '```' '' \
  '`tests/screen.rs`, the test:' '' '```rust' 'the test' '```' '' '```rust' 'one more' '```' '' \
  '**The first `cargo test` is red.**' '' '```text' 'the screen   ← what it is' '```' '' \
  '| To | Write |' '| --- | --- |' '| a row | `one(\|s\| s)?;`<br>`two()?;` |' '| no code | a word |' '| the next | `three()?` |' '' \
  '## Next' '' '| a row | `elsewhere()?;` |' '' '```sh' 'cargo test' '```' > "$scratch/README.md"
got=0
QUICK_START_EXTRACT_ONLY=1 "$gate" "$scratch/README.md" > "$scratch/out.log" 2>&1 || got=$?
taken="$(sed -n 's/^quick start under //p' "$scratch/out.log")"
gate_tmp="$taken"
label='it takes the blocks under the names, and no other'
if [ "$got" -ne 0 ] || [ -z "$taken" ]; then
  fail "$label" "exit $got, expected 0"
elif [ "$(cd "$taken" && cat commands main.rs screen.rs screen.txt && grep '?;$' rows.rs)" != \
  "$(printf '%s\n' 'cargo new hello' 'the program' 'the test' 'the screen' '    one(|s| s)?;' '    two()?;' '    let _ = three()?;')" ]; then
  (cd "$taken" && cat commands main.rs screen.rs screen.txt rows.rs) >> "$scratch/out.log"
  fail "$label" 'it took something else'
else
  ok "$label"
fi

# What the page has to have. `sed` on the repository's own README, so that
# each case is that page with one thing wrong.
edit() {
  sed "$1" "$root/README.md" > "$scratch/README.md"
  if cmp -s "$root/README.md" "$scratch/README.md"; then
    echo "  FAIL  the README no longer has what this case changes: $1" >&2
    status=1
  fi
}

edit 's/^`tests\/screen.rs`, the test/The test/'
refuses 'a test without a file name fails' 'the section has no block for screen.rs'
edit 's/^## Quick start$/## Start/'
refuses 'a README without the section fails' 'the section has no block for commands'

# What it makes of the outcome.
export QUICK_START_TARGET_DIR="$scratch/target"
edit '/assert_screen_snapshot!(t, after = |s| s.contains("Hello, Ada!"))/d'
refuses 'a first run that is green fails' 'cargo test is green the first time, and not red'
edit 's/^1: 0-10 fg=2 bold /1: 0-10 fg=2 /'
refuses 'a page that prints another screen fails' 'the page prints another screen'
edit 's/assert!(status.success(), "{status}")/assert!(!status.success(), "{status}")/'
refuses 'a test that stays red fails' 'cargo test is red with the snapshot accepted, and not green'
edit 's/args(\["--demo"\])/arguments(["--demo"])/'
refuses 'a row of the table that does not compile fails' 'cargo test is red with the rows of the table, and not green'

[ "$status" -eq 0 ] && echo 'quick-start gate selftest: PASS'
exit "$status"
