#!/usr/bin/env bash
# tools/pictures.sh — draw the pictures in docs/images (#1019).
#
# Each one is a screen of a program in fixtures/, taken with `termlens
# inspect` and drawn with `termlens render --svg`. This script only adds a
# margin, and a red frame around what differs from another screen.
#
# Usage: tools/pictures.sh [--check]
#   --check   change nothing, and fail if a file is not what would be drawn
# Exit status: 0 when the pictures are as they should be, 1 when --check finds
# one that is not, 2 on misuse.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
check=0
case "$#:${1:-}" in
  0:) ;;
  1:--check) check=1 ;;
  *)
    echo "usage: tools/pictures.sh [--check]" >&2
    exit 2
    ;;
esac

cargo build --quiet --locked --manifest-path "$root/Cargo.toml" -p termlens-cli -p cookbook
# Where that is: a variable or a configuration of Cargo can name another folder.
target="$(cargo metadata --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
bin="$target/debug"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp" || true' EXIT
mkdir "$tmp/images"

# `screen <name> <inspect's arguments>`: the screen as text and as a picture.
screen() {
  local name="$1"
  shift
  "$bin/termlens" inspect "$@" > "$tmp/$name.txt" 2> "$tmp/log" ||
    { cat "$tmp/log" >&2; exit 1; }
  "$bin/termlens" render --svg --out "$tmp/$name.svg" "$tmp/$name.txt"
}

# `picture <name> [<other>]`: the picture with a margin, and with a frame
# around each stretch of cells that is another one on the screen <other>.
picture() {
  python3 - "$tmp" "$@" <<'PY'
import html, re, sys

folder, name, *other = sys.argv[1:]
MARGIN, CELL, LINE = 14, 9, 16


def rows(name):
    text = open(f"{folder}/{name}.txt", encoding="utf-8").read()
    return text.split("\n\nstyles:")[0].split("\n")[1:]


svg = open(f"{folder}/{name}.svg", encoding="utf-8").read()
width, height = map(int, re.search(r'viewBox="0 0 (\d+) (\d+)"', svg).groups())
wide, high = width + 2 * MARGIN, height + 2 * MARGIN
svg = svg.replace(
    f'width="{width}" height="{height}" viewBox="0 0 {width} {height}"',
    f'width="{wide}" height="{high}" viewBox="-{MARGIN} -{MARGIN} {wide} {high}"',
    1,
)
ground = f'<rect width="{width}" height="{height}" fill="#1e1e1e"/>'
assert ground in svg, "the picture has another background now"
svg = svg.replace(
    ground,
    f'<rect x="-{MARGIN}" y="-{MARGIN}" width="{wide}" height="{high}" rx="8" fill="#1e1e1e"/>',
    1,
)

frames = []
for row, (now, then) in enumerate(zip(rows(name), rows(other[0]))) if other else []:
    size = max(len(now), len(then))
    now, then = now.ljust(size), then.ljust(size)
    changed = [col for col in range(size) if now[col] != then[col]]
    while changed:
        # A gap of one cell does not begin another frame.
        last = next(
            (i for i, col in enumerate(changed[1:]) if col - changed[i] > 2), len(changed) - 1
        )
        first, end = changed[0], changed[last] + 1
        frames.append(
            f'<rect x="{first * CELL - 5}" y="{row * LINE - 2}" width="{(end - first) * CELL + 10}"'
            f' height="{LINE + 3}" rx="4" fill="none" stroke="#ff7b72" stroke-width="2"/>\n'
        )
        changed = changed[last + 1 :]
if other and not frames:
    sys.exit(f"{name} and {other[0]} look the same: there is nothing to mark")
svg = svg.replace("</svg>", "".join(frames) + "</svg>")
open(f"{folder}/images/{name}.svg", "w", encoding="utf-8").write(svg)
PY
}

done_keys=(--size 50x8 --wait "q quit" --press Down --press d)
screen myapp --size 50x8 "$bin/myapp"
screen saved "${done_keys[@]}" "$bin/myapp"
screen now "${done_keys[@]}" "$bin/myapp" --miscount
picture myapp
picture saved
picture now saved

if [ "$check" = 0 ]; then
  mkdir -p "$root/docs/images"
  cp "$tmp"/images/*.svg "$root/docs/images/"
  echo "pictures: $(ls "$tmp/images" | wc -l | tr -d ' ') drawn in docs/images"
elif diff -r "$tmp/images" "$root/docs/images" > "$tmp/log"; then
  echo "pictures: docs/images shows what the programs draw"
else
  echo "::error::docs/images is not what the programs draw any more: run tools/pictures.sh"
  cut -c1-200 "$tmp/log"
  exit 1
fi
