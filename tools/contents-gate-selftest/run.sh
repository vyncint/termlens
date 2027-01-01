#!/usr/bin/env bash
# Proves that check-contents.sh can fail, before it is trusted to pass
# (#1031). Each fault is made in a small folder with one index, one long
# document and one short one.
#
# Usage: tools/contents-gate-selftest/run.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
gate="$root/.github/scripts/check-contents.sh"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch" || true' EXIT
here="$scratch/documents"
status=0
count=0

fresh() {
  rm -rf "$here"
  mkdir -p "$here/docs" "$here/crates/one/src"
  cat > "$here/docs/README.md" <<'PAGE'
# The documents

| You want to | Read |
| --- | --- |
| read much | [Long](LONG.md) |
| read little | [Short](SHORT.md#two-words-and-code) |
PAGE
  {
    cat <<'PAGE'
# Long

[First](#first) · [Second — `code`, and a *star*](#second--code-and-a-star)

## First

```sh
## not a heading, but a comment in a block
```

See [below](#again-1), or [the other page](SHORT.md#two-words-and-code).

## Second — `code`, and a *star*

### Again

### Again
PAGE
    for line in $(seq 160); do echo "Line $line."; done
  } > "$here/docs/LONG.md"
  cat > "$here/docs/SHORT.md" <<'PAGE'
# Short

## Two words and `code`

An address of this page:
[long](https://github.com/vyncint/termlens/blob/main/docs/LONG.md#first).
PAGE
  echo '//! See [long](https://github.com/vyncint/termlens/blob/v1.0.0/docs/LONG.md#first).' \
    > "$here/crates/one/src/lib.rs"
}

# `expect <exit status> <text in the output> <label>`, after a change.
expect() {
  local got=0
  count=$((count + 1))
  "$gate" "$here" > "$scratch/out.log" 2>&1 || got=$?
  if [ "$got" -eq "$1" ] && grep -F -e "$2" "$scratch/out.log" > /dev/null; then
    printf '  ok    %s\n' "$3"
  else
    printf '  FAIL  %s: exit %s, expected %s and "%s"\n' "$3" "$got" "$1" "$2" >&2
    sed 's/^/        /' "$scratch/out.log" >&2
    status=1
  fi
}

# `change <file> <sed script>`, and the script has to change something.
change() {
  sed "$2" "$here/$1" > "$scratch/changed"
  if cmp -s "$scratch/changed" "$here/$1"; then
    echo "  FAIL  the selftest itself: \"$2\" changes nothing in $1" >&2
    status=1
  fi
  cp "$scratch/changed" "$here/$1"
}

fresh
expect 0 "2 pages in the index, 1 long documents" "a good set of documents passes"

change docs/LONG.md 's/^\[First\](#first) · //'
expect 1 "does not begin with all its contents: [First](#first)" "a long document without one of its headings fails"

fresh
change docs/LONG.md 's/^Line 1..*$//; /^Line [2-9]/d'
change docs/LONG.md 's/^\[First\](#first) · //'
expect 0 "0 long documents" "and a short one needs no contents"

fresh
change docs/README.md '/Short/d'
expect 1 "does not link SHORT.md" "a page that the index leaves out fails"

fresh
change docs/SHORT.md 's/^## Two words/## Three words/'
expect 1 "docs/SHORT.md has no heading that GitHub names #two-words-and-code" "a heading that changed its name fails, on other pages"

fresh
change docs/LONG.md 's/(#again-1)/(#again-2)/'
expect 1 "docs/LONG.md has no heading that GitHub names #again-2" "a third heading of a name that is there twice fails"

fresh
change docs/LONG.md 's/^See/See [nothing](#not-a-heading-but-a-comment-in-a-block), or/'
expect 1 "#not-a-heading-but-a-comment-in-a-block" "a comment in a block of code is no heading"

fresh
change docs/SHORT.md 's/LONG.md#first/LONG.md#third/'
expect 1 "docs/LONG.md has no heading that GitHub names #third" "the full address of a page is followed too"

fresh
change crates/one/src/lib.rs 's/LONG.md#first/LONG.md#third/'
expect 1 "crates/one/src/lib.rs:1:" "and so is one in the source code"

if [ "$status" -eq 0 ]; then
  echo "contents gate selftest: $count expectation(s), the gate fails when it should"
fi
exit "$status"
