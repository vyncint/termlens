#!/usr/bin/env bash
# .github/scripts/check-packages-build.sh — both crates build from what
# crates.io gets, and the command builds against the library beside it, which
# may have something that no published version has yet.
#
# `cargo package -p termlens -p termlens-cli` checks the same, but only once on
# a machine. It unpacks the library into `~/.cargo/registry/src`, into a folder
# named after the version and the target folder, and takes what is there the
# next time. So a second run built the command against the library of the first
# one. It could fail for no reason, and it could pass where the release fails.
# Here both archives are unpacked anew for every run.
#
# Usage: .github/scripts/check-packages-build.sh [workspace root]
set -euo pipefail

cd "${1:-$(dirname "${BASH_SOURCE[0]}")/../..}"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

cargo package --quiet -p termlens -p termlens-cli --locked --allow-dirty --no-verify
# `<name> <version>` of each, and the target folder on a line of its own.
cargo metadata --no-deps --format-version 1 | python3 -c '
import json, sys
data = json.load(sys.stdin)
print(data["target_directory"])
for name in ("termlens", "termlens-cli"):
    print(next(p["name"] + "-" + p["version"] for p in data["packages"] if p["name"] == name))
' > "$tmp/names"
{ read -r target; read -r library; read -r command; } < "$tmp/names"
# With the time of now (`-m`): every file in an archive has the same date of long
# ago, and Cargo goes by the date when it decides whether to build again.
for archive in "$library" "$command"; do
  tar -xzmf "$target/package/$archive.crate" -C "$tmp"
done

# Another target folder than the workspace has, whose `termlens` other checks run.
export CARGO_TARGET_DIR="$target/packages"
# `build_ <what> <folder> [arguments of cargo build ...]`
build_() {
  what=$1
  manifest="$tmp/$2/Cargo.toml"
  shift 2
  if ! cargo build --quiet --manifest-path "$manifest" "$@"; then
    echo "::error::$what does not build from the archive that crates.io gets. The errors are above. A file that the archive lacks is left out by \`exclude\` in its Cargo.toml, or lies outside the crate's folder"
    exit 1
  fi
  echo "packages: $what builds from its archive"
}
build_ "$library" "$library"
build_ "$library with every feature" "$library" --all-features
build_ "$command, against the library beside it," "$command" \
  --config "patch.crates-io.termlens.path='$tmp/$library'"
