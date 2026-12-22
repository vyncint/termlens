#!/usr/bin/env bash
# Proves the minimal-versions gate fails a requirement that is too low,
# before a green run of it is trusted (#923).
#
# Each case runs the gate on a workspace whose `termlens` is a one-line
# library with the dependencies under test. `is_nfc`, which it calls behind
# a feature that is off by default, came with unicode-normalization 0.1.6.
# vt100 0.18.1 asks for unicode-width 0.2.2.
#
# Usage: tools/minimal-versions-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-minimal-versions.sh"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

mkdir -p "$scratch/crates/termlens/src"
printf '%s\n' '[workspace]' 'resolver = "2"' 'members = ["crates/termlens"]' > "$scratch/Cargo.toml"
cat > "$scratch/crates/termlens/src/lib.rs" <<'RUST'
#[cfg(feature = "regex")]
pub use unicode_normalization::is_nfc;
RUST

# `case_ <label> <want: pass|fail> <text the log must hold> <requirement for
# unicode-normalization> [more lines of the manifest ...]`
case_() {
  label=$1
  want=$2
  text=$3
  {
    printf '%s\n' '[package]' 'name = "termlens"' 'version = "0.0.0"' 'edition = "2021"'
    printf '%s\n' '[features]' 'regex = ["dep:unicode-normalization"]'
    printf '%s\n' '[dependencies]' "unicode-normalization = { version = \"$4\", optional = true }"
    shift 4
    [ $# -eq 0 ] || printf '%s\n' "$@"
  } > "$scratch/crates/termlens/Cargo.toml"
  got=0
  "$gate" "$scratch" > "$scratch/out.log" 2>&1 || got=$?
  if { [ "$want" = pass ] && [ "$got" -ne 0 ]; } || { [ "$want" = fail ] && [ "$got" -eq 0 ]; }; then
    printf '  FAIL  %-62s exit %s, expected %s\n' "$label" "$got" "$want" >&2
  elif ! grep -Fq -- "$text" "$scratch/out.log"; then
    printf '  FAIL  %-62s exit %s, but the log lacks "%s"\n' "$label" "$got" "$text" >&2
  else
    printf '  ok    %-62s exit %s\n' "$label" "$got"
    return
  fi
  sed 's/^/        /' "$scratch/out.log" >&2
  status=1
}

case_ "a requirement naming the first version that works passes" pass \
  "lowest: unicode-normalization 0.1.6" 0.1.6
case_ "one naming only its series fails, behind a feature too" fail \
  'unicode_normalization::is_nfc' 0.1
case_ "one below what another dependency asks for fails" fail \
  'failed to select a version for `unicode-width`' 0.1.6 \
  'vt100 = "0.18.1"' 'unicode-width = "0.2"'
case_ "a dev-dependency is not held to it" pass \
  "lowest: unicode-normalization 0.1.6, vt100 0.18.1" 0.1.6 \
  'vt100 = "0.18.1"' '[dev-dependencies]' 'unicode-width = "0.2"'
case_ "one declared for two targets is pinned once, to the higher" pass \
  "lowest: unicode-normalization 0.1.6, unicode-width 0.2.2" 0.1.6 \
  "[target.'cfg(unix)'.dependencies]" 'unicode-width = "0.2.2"' \
  "[target.'cfg(windows)'.dependencies]" 'unicode-width = "0.2.0"'
case_ "one the gate cannot read fails" fail \
  'whose lowest version this script cannot tell' '>=0.1.6, <0.2'

if [ "$status" -eq 0 ]; then
  echo "minimal-versions selftest: the gate fails a requirement that is too low"
fi
exit "$status"
