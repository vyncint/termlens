#!/usr/bin/env bash
# Proves that the gate for the two packages sees what is in the archives of
# this run, before a green run of it is trusted.
#
# Each case runs the gate on a workspace of two small crates. The version stays
# the same from one case to the next, as it does from one commit to the next:
# that is what `cargo package` itself does not look at twice.
#
# Usage: tools/packages-build-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-packages-build.sh"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="$scratch/target"
work="$scratch/work"
mkdir -p "$work/crates/termlens/src" "$work/crates/termlens-cli/src"

printf '%s\n' '[workspace]' 'resolver = "2"' \
  'members = ["crates/termlens", "crates/termlens-cli"]' > "$work/Cargo.toml"
# `manifest <name> [more lines ...]`: no version of termlens this high is ever
# published, so it can only be the one beside the command.
manifest() {
  name=$1
  shift
  {
    printf '%s\n' '[package]' "name = \"$name\"" 'version = "999.0.0"' 'edition = "2021"' \
      'description = "a case of a self-test"' 'license = "MIT"' \
      'repository = "https://example.invalid"'
    [ $# -eq 0 ] || printf '%s\n' "$@"
  } > "$work/crates/$name/Cargo.toml"
}
manifest termlens-cli '[dependencies]' 'termlens = { version = "999.0.0", path = "../termlens" }'

# `case_ <label> <want: pass|fail> <text the log must hold>`
case_() {
  label=$1
  want=$2
  text=$3
  (cd "$work" && cargo generate-lockfile --quiet)
  got=0
  "$gate" "$work" > "$scratch/out.log" 2>&1 || got=$?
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

library="$work/crates/termlens/src/lib.rs"
command="$work/crates/termlens-cli/src/main.rs"

manifest termlens
echo 'pub fn one() {}' > "$library"
echo 'fn main() { termlens::one() }' > "$command"
case_ "a library and a command that fit build" pass \
  "termlens-cli-999.0.0, against the library beside it, builds"

echo 'pub fn one() {} pub fn two() {}' > "$library"
echo 'fn main() { termlens::two() }' > "$command"
case_ "a command that needs what the library has now builds" pass \
  "termlens-cli-999.0.0, against the library beside it, builds"

echo 'pub fn one() {}' > "$library"
case_ "one that needs what the library no longer has fails" fail \
  "termlens-cli-999.0.0, against the library beside it, does not build"

manifest termlens 'exclude = ["src/part.rs"]'
echo 'mod part; pub use part::two;' > "$library"
echo 'pub fn two() {}' > "$work/crates/termlens/src/part.rs"
case_ "a library whose archive lacks a file fails" fail \
  "termlens-999.0.0 does not build"

manifest termlens '[features]' 'more = []'
echo 'pub fn two() {} #[cfg(feature = "more")] compile_error!("more");' > "$library"
case_ "a library that only one of its features breaks fails" fail \
  "termlens-999.0.0 with every feature does not build"

if [ "$status" -eq 0 ]; then
  echo "packages-build selftest: the gate builds the archives of each run"
fi
exit "$status"
