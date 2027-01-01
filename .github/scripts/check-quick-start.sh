#!/usr/bin/env bash
# check-quick-start.sh — do what the README's Quick start says, word for word.
#
# Its first version named no file for the test, said nothing about the red
# first run, and had no program to try it with, and nobody noticed, because
# nothing followed it from an empty folder (#1017). This does:
#
#   - it runs the commands of the section's shell block, and puts the block
#     under each file name into that file;
#   - the first `cargo test` has to be red and show the screen it found, the
#     one that the page prints, and the second one, with that snapshot
#     accepted, green;
#   - with another colour in the program it has to be red again, for the
#     style alone, and with another text it has to show the whole screen;
#   - the lines of the table under the section have to compile;
#   - the two mistakes that `termlens::bin!` explains, the test in `src/` and
#     a name no program has, have to give that explanation and not Cargo's
#     (#1016).
#
# Two steps differ from a reader's. `termlens` comes from this checkout and
# not from crates.io. And `cargo install` is left out: a snapshot is accepted
# by taking `.new` off its name.
#
# `QUICK_START_EXTRACT_ONLY=1` stops before the commands run and prints where
# the files are, and `QUICK_START_TARGET_DIR` keeps the build between runs:
# both for tools/quick-start-gate-selftest/ only. CI never sets them.
#
# Usage: check-quick-start.sh [README.md]
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
readme="${1:-$root/README.md}"
[ -f "$readme" ] || { echo "::error::$readme does not exist"; exit 1; }

tmp="$(mktemp -d)"
# On Windows a program that has only just ended can still hold a file.
trap 'rm -rf "$tmp" || true' EXIT

fail() {
  echo "::error::quick start: $1"
  if [ -n "${2:-}" ]; then sed 's/^/    /' "$2" | tail -n 60; fi
  exit 1
}

# `block <text> <language>`: the first fence of that language in the Quick
# start section, below the line that holds the text (any line if it is empty).
block() {
  awk -v text="$1" -v fence="\`\`\`$2" '
    { sub(/\r$/, "") }
    !infence && /^## / { section = ($0 == "## Quick start"); next }
    !section { next }
    infence && /^```/ { if (wanted) exit; infence = 0; next }
    infence { if (wanted) print; next }
    text == "" || index($0, text) { seen = 1 }
    /^```/ { infence = 1; wanted = (seen && $0 == fence) }
  ' "$readme"
}

block '' sh > "$tmp/commands"
block '`src/main.rs`' rust > "$tmp/main.rs"
block '`tests/screen.rs`' rust > "$tmp/screen.rs"
# The notes beside the screen are the page's.
block 'The first `cargo test` is red' text | sed -E 's/ +← .*$//' > "$tmp/screen.txt"
# `| <what for> | <code> |`: a function around the code of each row. A row is
# lines that end in `;`, or one expression.
awk '
  { sub(/\r$/, "") }
  /^## / { section = ($0 == "## Quick start"); next }
  !section || !/^\| .* \| `.*` \|$/ { next }
  {
    gsub(/\\\|/, "\001"); sub(/^\| [^|]* \| `/, ""); sub(/` \|$/, "")
    gsub(/\001/, "|"); gsub(/`<br>`/, "\n    ")
    if (!/;$/) $0 = "let _ = " $0 ";"
    printf "#[allow(dead_code)]\nfn row%d(t: &mut termlens::Terminal) -> termlens::Result<()> {\n    %s\n    let _ = t;\n    Ok(())\n}\n", ++rows, $0
  }
' "$readme" > "$tmp/rows.rs"
for part in commands main.rs screen.rs screen.txt rows.rs; do
  [ -s "$tmp/$part" ] || fail "the section has no block for $part"
done
if [ -n "${QUICK_START_EXTRACT_ONLY:-}" ]; then
  # The selftest reads the files, so they must outlive this script.
  trap - EXIT
  echo "quick start under $tmp"
  exit 0
fi

# As on a reader's machine: insta writes no `.snap.new` where CI is set.
unset CI TF_BUILD INSTA_UPDATE INSTA_FORCE_PASS TERMLENS_ARTIFACT_DIR
export CARGO_TERM_COLOR=never NO_COLOR=1
export CARGO_TARGET_DIR="${QUICK_START_TARGET_DIR:-$tmp/target}"

sed '/^cargo install /d' "$tmp/commands" > "$tmp/commands.sh"
(cd "$tmp" && bash -euo pipefail commands.sh) > "$tmp/log" 2>&1 ||
  fail "the commands fail" "$tmp/log"
project="$tmp/hello"
[ -f "$project/Cargo.toml" ] || fail "the commands made no package in hello/" "$tmp/log"
(cd "$project" && cargo remove --dev termlens && cargo add --dev --path "$root/crates/termlens") > "$tmp/log" 2>&1 ||
  fail "termlens could not be taken from this checkout" "$tmp/log"
cp "$tmp/main.rs" "$project/src/main.rs"
mkdir -p "$project/tests"
cp "$tmp/screen.rs" "$project/tests/screen.rs"

# `tests <green|red> <when> [text the output has to hold]…`
tests() {
  want=$1 when=$2 got=green
  shift 2
  (cd "$project" && cargo test) > "$tmp/log" 2>&1 || got=red
  [ "$got" = "$want" ] || fail "cargo test is $got $when, and not $want" "$tmp/log"
  for text in "$@"; do
    grep -qF -- "$text" "$tmp/log" || fail "cargo test $when does not show: $text" "$tmp/log"
  done
  echo "  ok    $want $when"
}

# `program <from> <to>`: the README's program with one text replaced.
program() {
  sed "s/$1/$2/" "$tmp/main.rs" > "$project/src/main.rs"
  if cmp -s "$tmp/main.rs" "$project/src/main.rs"; then fail "the program does not hold: $1"; fi
}

tests red 'the first time' 'What is your name? Ada' 'Hello, Ada!' 'cargo insta review'
found=0
for new in "$project"/tests/snapshots/*.snap.new; do
  [ -e "$new" ] || continue
  mv "$new" "${new%.new}"
  found=$((found + 1))
done
[ "$found" = 1 ] || fail "the first run left $found new snapshots, and not one" "$tmp/log"
# The screen is what follows the header, which ends at the second `---`.
awk '{ sub(/\r$/, "") } header == 2 { print } /^---$/ { header++ }' \
  "$project"/tests/snapshots/*.snap > "$tmp/found.txt"
diff "$tmp/screen.txt" "$tmp/found.txt" > "$tmp/log" ||
  fail "the page prints another screen (<) than the first run finds (>)" "$tmp/log"
echo '  ok    the screen is the one that the page prints'
tests green 'with the snapshot accepted'

(echo 'use termlens::Key;' && cat "$tmp/rows.rs") > "$project/tests/rows.rs"
tests green 'with the rows of the table'
rm "$project/tests/rows.rs"

program '1;32m' '1;31m'
tests red 'with another colour' '0-10 fg=2 bold' '0-10 fg=1 bold'
rm -f "$project"/tests/snapshots/*.snap.new
program 'Hello, ' 'Good day, '
tests red 'with another text' 'Error: ' 'size: 40x4' 'Good day, Ada!'
cp "$tmp/main.rs" "$project/src/main.rs"
tests green 'with the program as it was'

explained='finds no program of that name. Two usual reasons: the test is not in a file under tests/'
sed 's/bin!("hello"/bin!("helo"/' "$tmp/screen.rs" > "$project/tests/screen.rs"
tests red 'with a name no program has' "termlens::bin!(\"helo\") $explained"
rm "$project/tests/screen.rs"
cat "$tmp/main.rs" "$tmp/screen.rs" > "$project/src/main.rs"
tests red 'with the test in src/main.rs' "termlens::bin!(\"hello\") $explained"

echo "check-quick-start: the README's Quick start works as written"
