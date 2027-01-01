#!/usr/bin/env bash
# check-candidate-statement.sh on small copies of its three files: the same
# words pass, with the link of a release in the README too, and a word, a
# number or a link that differs fails. So does a page without the statement.
set -euo pipefail

gate="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/.github/scripts/check-candidate-statement.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/docs"

# The statement with VERSION as the candidate, and REF and PLACE in its link.
statement() {
  printf '# Title\n\n**%s is the stability candidate**: nothing changes\nbefore 1.0, see the [criteria](https://github.com/vyncint/termlens/blob/%s/docs/STABILITY.md#%s).\n\nMore.\n' "$1" "$2" "$3"
}

fresh() {
  statement 0.11.0 main criteria >"$work/docs/STABILITY.md"
  statement 0.11.0 main criteria >"$work/CHANGELOG.md"
  statement 0.11.0 v0.11.16 criteria >"$work/README.md"
}

expect() {
  local want="$1" what="$2" got=pass
  "$gate" "$work" >"$work/out" 2>&1 || got=fail
  if [ "$got" != "$want" ]; then
    echo "::error::$what: expected $want, got $got"
    cat "$work/out"
    exit 1
  fi
}

fresh
expect pass "the same words, and the README with the link of its release"
statement 0.12.0 v0.11.16 criteria >"$work/README.md"
expect fail "another candidate in the README"
fresh
statement 0.11.0 main criteria | sed 's/nothing changes/little changes/' >"$work/CHANGELOG.md"
expect fail "another word in the CHANGELOG"
fresh
statement 0.11.0 v0.11.16 promises >"$work/README.md"
expect fail "a link to another part of the page"
fresh
printf '# Title\n\nNothing.\n' >"$work/docs/STABILITY.md"
expect fail "no statement in STABILITY.md"

echo "candidate gate selftest: 5 cases as expected"
