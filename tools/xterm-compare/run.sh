#!/usr/bin/env bash
# Writes the same output to a real xterm and to termlens, and compares the two
# screens. Without an option this is the `xterm` job of CI; README.md beside
# this file says how to read what it prints, and `--help` lists the options.
#
# xterm gets an X server of its own that draws to no screen (Xvfb), so no
# window opens. Exit status: 0 when nothing differs but what
# known-differences.txt lists, 1 when something does, 2 when it could not
# compare.
# Usage: tools/xterm-compare/run.sh [OPTION]...
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

missing=()
for tool in xterm Xvfb xauth; do
  command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
done
if [ "${#missing[@]}" -gt 0 ]; then
  echo "not installed: ${missing[*]} (on Debian and Ubuntu: apt-get install xterm xvfb xauth)" >&2
  exit 2
fi

# The list of known differences is about one version of xterm.
xterm -version

# Optimised, which takes longer to build and saves more than that.
cargo build --locked --quiet --release -p xterm-compare || exit 2

# `xvfb-run` starts such a server too. But in four of thirty runs it could not
# remove its folder. Then it ended with 5, whatever the comparison had said,
# and left the server running.
scratch="$(mktemp -d)"
server=
clean_up() {
  if [ -n "$server" ]; then
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
  fi
  rm -rf "$scratch"
}
trap clean_up EXIT

# It lets in whoever knows the cookie, and so nobody else on this machine: the
# cookie is never an argument, which others could see. The server looks for a
# free display by itself, and names it once it is ready.
cookie="$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')"
touch "$scratch/server" "$scratch/client"
echo "add :0 . $cookie" | xauth -q -f "$scratch/server" source -
mkfifo "$scratch/display"
Xvfb -displayfd 3 -auth "$scratch/server" -screen 0 1280x1024x24 -nolisten tcp \
  3> "$scratch/display" 2> "$scratch/log" &
server=$!
if ! read -r -t 60 display < "$scratch/display"; then
  echo "the X server for xterm did not start, so nothing was compared. This says nothing about termlens." >&2
  sed 's/^/  /' "$scratch/log" >&2
  exit 2
fi
echo "add :$display . $cookie" | xauth -q -f "$scratch/client" source -

status=0
DISPLAY=":$display" XAUTHORITY="$scratch/client" \
  cargo run --locked --quiet --release -p xterm-compare -- "$@" || status=$?
exit "$status"
