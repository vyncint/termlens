#!/usr/bin/env bash
# termlens can be added to a project with ratatui 0.28, 0.29 and 0.30, and a
# test there can look at what ratatui draws (#987).
#
# A lock file holds one version of a crate for each series, and ratatui 0.29
# takes only unicode-width 0.2.0. While termlens depended on the crate vt100,
# which wants 0.2.2, `cargo add --dev termlens` ended with an error in every
# project on that ratatui. Nothing here could see it: this workspace has one
# ratatui, and another one.
#
# So this makes such a project for each of them: a program that draws two wide
# characters and some text, and a test that waits for them. The other versions
# are those of Cargo.lock where they fit, so that few releases on crates.io can
# turn this red.
#
# `BESIDE_RATATUI_TARGET_DIR` keeps the build between runs, for
# tools/beside-ratatui-selftest/ only.
#
# Usage: check-beside-ratatui.sh [workspace root [version of ratatui...]]
set -euo pipefail

root="${1:-$(dirname "${BASH_SOURCE[0]}")/../..}"
root="$(cd "$root" && pwd)"
[ $# -eq 0 ] || shift
[ $# -gt 0 ] || set -- 0.28 0.29 0.30
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export CARGO_TARGET_DIR="${BESIDE_RATATUI_TARGET_DIR:-$tmp/target}"

app="$tmp/app"
mkdir -p "$app/src" "$app/tests"
cat > "$app/src/main.rs" <<'RUST'
use ratatui::crossterm::event::{self, Event};
use ratatui::widgets::Paragraph;

fn main() -> std::io::Result<()> {
    let mut terminal = ratatui::init();
    terminal.draw(|frame| frame.render_widget(Paragraph::new("日本 ok"), frame.area()))?;
    while !matches!(event::read()?, Event::Key(_)) {}
    ratatui::restore();
    Ok(())
}
RUST
cat > "$app/tests/screen.rs" <<'RUST'
#[test]
fn the_screen_is_drawn() -> termlens::Result<()> {
    let mut t = termlens::bin!("app", size(20, 3))?;
    t.wait_until(|s| s.find("ok") == Some((0, 5)))?;
    t.send(termlens::Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
RUST

for version in "$@"; do
  {
    printf '[package]\nname = "app"\nversion = "0.0.0"\nedition = "2021"\npublish = false\n\n'
    printf '[dependencies]\nratatui = "%s"\n\n' "$version"
    printf '[dev-dependencies]\ntermlens = { path = "%s/crates/termlens" }\n\n[workspace]\n' "$root"
  } > "$app/Cargo.toml"
  rm -f "$app/Cargo.lock"
  [ ! -f "$root/Cargo.lock" ] || cp "$root/Cargo.lock" "$app/Cargo.lock"
  if ! (cd "$app" && cargo test --quiet) > "$tmp/log" 2>&1; then
    sed 's/^/    /' "$tmp/log" | tail -n 60
    echo "::error::termlens does not fit beside ratatui $version: see above"
    exit 1
  fi
  # What the project ended up with, so that a green line says what it tested.
  used="$(awk -F'"' '/^name = /{name = $2} /^version = / && (name == "ratatui" || name == "unicode-width"){printf "%s%s %s", sep, name, $2; sep = ", "}' "$app/Cargo.lock")"
  case "$used" in
    "ratatui $version."*) echo "  ok    $used" ;;
    *) echo "::error::asked for ratatui $version, and the project has $used"; exit 1 ;;
  esac
done
echo "beside ratatui: termlens builds and its test passes with each"
