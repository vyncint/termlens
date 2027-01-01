#!/usr/bin/env bash
# check-any-language.sh — follow docs/ANY-LANGUAGE.md, steps 1 to 3 (#1024).
#
# The program, the commands and the test are taken out of the page. Each step
# has to be green with the page's program and red once its text has changed.
# `termlens` and `termlens-cli` come from this checkout and not from crates.io.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
page="$root/docs/ANY-LANGUAGE.md"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp" || true' EXIT

fail() {
  echo "::error::any language: $1"
  if [ -n "${2:-}" ]; then sed 's/^/    /' "$2" | tail -n 60; fi
  exit 1
}

# `block <heading> <language> <n>`: the n-th fence of that language under the
# heading that starts with the text (the top of the page if it is empty).
block() {
  awk -v heading="$1" -v fence="\`\`\`$2" -v n="$3" '
    BEGIN { section = (heading == "") }
    { sub(/\r$/, "") }
    !infence && /^## / { section = (heading != "" && index($0, "## " heading) == 1); next }
    !section { next }
    infence && /^```/ { if (wanted) exit; infence = 0; next }
    infence { if (wanted) print; next }
    /^```/ { infence = 1; if ($0 == fence) seen++; wanted = ($0 == fence && seen == n) }
  ' "$page"
}

block '' python 1 > "$tmp/ask.py"
block '1.' sh 2 > "$tmp/keys.sh"
block '2.' sh 1 > "$tmp/save.sh"
block '2.' sh 2 > "$tmp/compare.sh"
block '3.' sh 1 > "$tmp/project.sh"
block '3.' rust 1 > "$tmp/ask.rs"
for part in ask.py keys.sh save.sh compare.sh project.sh ask.rs; do
  [ -s "$tmp/$part" ] || fail "the page has no block for $part"
done

cargo build --quiet --manifest-path "$root/Cargo.toml" -p termlens-cli
# Where that is: a variable or a configuration of Cargo can name another folder,
# and an installed `termlens` would be taken instead.
target="$(cargo metadata --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
export PATH="$target/debug:$PATH"
export CARGO_TERM_COLOR=never

cd "$tmp"
bash -euo pipefail keys.sh > log 2>&1 || fail "step 1 cannot press the keys" log
grep -q '^Hello, Ada!$' log || fail "step 1 does not show the answer" log
bash -euo pipefail save.sh > log 2>&1 || fail "step 2 cannot save the screen" log
bash -euo pipefail compare.sh > log 2>&1 || fail "step 2 finds a change at once" log

bash -euo pipefail project.sh > log 2>&1 || fail "step 3 makes no project" log
cd screen-tests
(cargo remove --dev termlens && cargo add --dev --path "$root/crates/termlens") > ../log 2>&1 ||
  fail "termlens could not be taken from this checkout" ../log
mkdir -p tests
cp ../ask.rs tests/ask.rs
cargo test > ../log 2>&1 || fail "step 3 is red" ../log
echo '  ok    steps 1 to 3 work as written'

sed 's/your name/your nickname/' ../ask.py > changed.py
mv changed.py ../ask.py
if (cd .. && bash -euo pipefail compare.sh) > ../log 2>&1; then
  fail "step 2 does not see another first screen" ../log
fi
if cargo test > ../log 2>&1; then
  fail "step 3 does not see another text" ../log
fi
echo "check-any-language: the page works as written"
