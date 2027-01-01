#!/usr/bin/env bash
# Proves that the comparison with xterm can fail, before a green run of it is
# trusted (#980):
#
#   a difference that the list does not have        exit 1, with its stream
#   an entry of the list that is no longer true     exit 1, with its name
#   no xterm, or one that ends at once              exit 2: nothing was compared
#   an X server that does not start                 the same
#   a package mirror that is down                   three tries, and a message
#                                                   that says so
#
# The first two start a real xterm. Instead of a broken emulator they have
# another list: an empty one, where the first difference that is known is a
# new one, and one with an entry that was never true.
# Usage: tools/xterm-compare-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
run=tools/xterm-compare/run.sh
install=tools/xterm-compare/install-xterm.sh
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

# `expect <label> <exit status> <text the output must hold> <command>...`
expect() {
  label=$1
  want=$2
  text=$3
  shift 3
  got=0
  "$@" > "$scratch/out.log" 2>&1 || got=$?
  if [ "$got" -ne "$want" ]; then
    printf '  FAIL  %-58s exit %s, expected %s\n' "$label" "$got" "$want" >&2
  elif ! grep -Fq -- "$text" "$scratch/out.log"; then
    printf '  FAIL  %-58s exit %s, but the output lacks "%s"\n' "$label" "$got" "$text" >&2
  else
    printf '  ok    %-58s exit %s\n' "$label" "$got"
    return
  fi
  sed 's/^/        /' "$scratch/out.log" >&2
  status=1
}

# A program of this name that does what follows, in front of the real one.
stub() {
  printf '#!/bin/sh\n%s\n' "$2" > "$scratch/stubs/$1"
  chmod +x "$scratch/stubs/$1"
}
with_stubs() { env PATH="$scratch/stubs:$PATH" "$@"; }

: > "$scratch/empty.txt"
expect "a difference that is not in the list" 1 "A NEW DIFFERENCE" \
  "$run" --known "$scratch/empty.txt" --seeds 1 --streams 1000 --at-most 1

cat > "$scratch/known-differences.txt" <<'LIST'
[never-true]
size: 20x6
stream: ab
parts: text
needs: a b
why: Both terminals draw two letters.
LIST
expect "an entry of the list that is not true" 1 \
  "[never-true] in known-differences.txt is no longer true" \
  "$run" --known "$scratch/known-differences.txt" --known-only

mkdir "$scratch/stubs" "$scratch/few"
ln -s "$(command -v dirname)" "$scratch/few/dirname"
expect "no xterm" 2 "not installed: xterm Xvfb xauth" \
  env PATH="$scratch/few" "$BASH" "$run"

stub xterm 'echo "no display" >&2; [ "$1" = -version ]'
expect "an xterm that ends at once" 2 "This says nothing about termlens" \
  with_stubs "$run" --known-only
rm "$scratch/stubs/xterm"

stub Xvfb 'echo "no room for a screen" >&2; exit 1'
expect "an X server that does not start" 2 "no room for a screen" \
  with_stubs "$run" --known-only
rm "$scratch/stubs/Xvfb"

# What the installer calls, without a system that changes.
stub sudo 'exec "$@"'
stub timeout 'shift; exec "$@"'
stub apt-get '
echo "$@" >> "$0.calls"
case "$*" in
  *--download-only*)
    fails="$(cat "$0.fails")"
    [ "$fails" -gt 0 ] || exit 0
    echo $((fails - 1)) > "$0.fails"
    exit 100 ;;
esac'
installed() {
  echo "$1" > "$scratch/stubs/apt-get.fails"
  : > "$scratch/stubs/apt-get.calls"
  got=0
  with_stubs env INSTALL_PAUSE=0 "$install" || got=$?
  echo "$(grep -c -- --download-only "$scratch/stubs/apt-get.calls") downloads," \
    "$(grep -c -- --no-download "$scratch/stubs/apt-get.calls") installations"
  return "$got"
}
expect "a mirror that answers" 0 "1 downloads, 1 installations" installed 0
expect "a mirror that answers the third time" 0 "3 downloads, 1 installations" installed 2
expect "a mirror that is down" 1 "3 downloads, 0 installations" installed 3
expect "…is not taken for a difference" 1 "this says nothing about termlens" installed 3

if [ "$status" -eq 0 ]; then
  echo "xterm-compare selftest: a difference, a stale entry, and a missing xterm or X server are all seen"
fi
exit "$status"
