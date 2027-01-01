#!/usr/bin/env bash
# What a test waits for in termlens, for one version or several side by side:
# one step of a test, one look at the screen, one large paint, and output
# taken in (#1006, #1007).
#
#   tools/speed/run.sh                       this checkout, as `cargo test` builds it
#   tools/speed/run.sh 0.11.16 .             a release and this checkout
#   tools/speed/run.sh --release 0.11.16 .   the same, optimized
#   tools/speed/run.sh --only step ../other  some lines only, of another checkout
#   tools/speed/run.sh --cpu 0.11.16 .       on a busy machine: the time that the
#                                            test had a processor (Linux)
#
# The versions take turns, so that other work on the machine disturbs them
# alike. Compare the columns of one table and not two tables: another machine,
# or the same one an hour later, gives other figures. Needs a Unix.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
runs=5
only=""
profile=debug
build=(cargo build --quiet)
while [ $# -gt 0 ]; do
  case "$1" in
    --release) profile=release; build+=(--release) ;;
    --runs) runs="$2"; shift ;;
    --only) only="$2"; shift ;;
    --cpu) export SPEED_CPU=1 ;;
    -*) sed -n '2,/^set /p' "${BASH_SOURCE[0]}" | sed -n 's/^# \{0,1\}//p'; exit 2 ;;
    *) break ;;
  esac
  shift
done
[ $# -gt 0 ] || set -- "$root"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}/speed"

programs=()
for version in "$@"; do
  # A checkout by its path, and anything else is a release.
  if [ -d "$version" ]; then
    termlens="$(cd "$version" && pwd)/crates/termlens"
    from="path = \"$termlens\""
    name="$(basename "$(dirname "$(dirname "$termlens")")")"
    [ "$termlens" != "$root/crates/termlens" ] || name="this checkout"
  else
    from="version = \"=$version\""
    name="$version"
  fi
  app="$tmp/${#programs[@]}"
  mkdir -p "$app/src"
  {
    printf '[package]\nname = "speed"\nversion = "0.0.0"\nedition = "2021"\npublish = false\n\n'
    printf '[dependencies]\ntermlens = { %s }\n\n[workspace]\n' "$from"
  } > "$app/Cargo.toml"
  cp "$root/tools/speed/src/main.rs" "$app/src/main.rs"
  cp "$root/Cargo.lock" "$app/Cargo.lock"
  (cd "$app" && "${build[@]}")
  cp "$CARGO_TARGET_DIR/$profile/speed" "$app/speed"
  programs+=("$name" "$app/speed")
done
"$tmp/0/speed" table "$runs" "$only" "${programs[@]}"
