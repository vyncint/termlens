#!/usr/bin/env bash
# Proves the grep-pipes gate finds a pipe into `grep -q` under pipefail,
# before a green run of it is trusted (#937).
#
# Each case runs the gate on one crafted file. The pipes are written as
# $pipe, because the gate reads this script too.
#
# Usage: tools/grep-pipes-gate-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-grep-pipes.sh"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
pipe='|'

# `case_ <label> <line the gate must name, or "none"> <line of the file ...>`
case_() {
  label=$1
  line=$2
  shift 2
  printf '%s\n' "$@" > "$scratch/file"
  got=0
  "$gate" "$scratch/file" > "$scratch/out.log" 2>&1 || got=$?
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

on='set -euo pipefail'
case_ "a pipe into grep -q fails" 2 \
  "$on" "if printf '%s\\n' \"\$text\" $pipe grep -q banned; then exit 1; fi"
case_ "so does one with -q among other options" 2 \
  "$on" "git log -1 $pipe grep -E -iq 'a b' && exit 1"
case_ "...with --quiet, and with grep's environment set" 2 \
  "$on" "git log -1 $pipe LC_ALL=C grep --quiet a && exit 1"
case_ "...on a line of its own" 3 \
  "$on" 'git log -1 \' "  $pipe grep -Fxq a"
case_ "...and after a line that ends in the pipe" 3 \
  "$on" '' "git log -1 $pipe" '  grep -q a'
case_ "a here-string, a file and an || pass" none \
  "$on" 'grep -q a <<<"$text"' 'grep -q a file' "[ -e file ] $pipe$pipe grep -q a other"
case_ "a grep that reads to the end passes" none \
  "$on" "git log -1 $pipe grep -c q" "git log -1 $pipe grep -v -- quiet"
case_ "a comment passes" none \
  "$on" "  # never: printf x $pipe grep -q x"
case_ "without pipefail, the status is grep's: passes" none \
  "# not under pipefail" "git log -1 $pipe grep -q a"
case_ "a workflow step passes, since GitHub runs it without" none \
  '      - name: a step' '        run: |' "          git log -1 $pipe grep -q a"
case_ "...and fails with shell: bash, which GitHub runs with it" 4 \
  '      - name: a step' '        shell: bash' '        run: |' "          git log -1 $pipe grep -q a"

if [ "$status" -eq 0 ]; then
  echo "grep-pipes gate selftest: the gate finds every pipe into grep -q under pipefail"
fi
exit "$status"
