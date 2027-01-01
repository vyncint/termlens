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
for tool in xterm Xvfb xvfb-run xauth; do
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
exec xvfb-run -a -s '-screen 0 1280x1024x24 -nolisten tcp' \
  cargo run --locked --quiet --release -p xterm-compare -- "$@"
