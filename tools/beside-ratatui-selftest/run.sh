#!/usr/bin/env bash
# Proves the beside-ratatui gate fails a termlens that a project with ratatui
# 0.29 cannot have, before a green run of it is trusted (#987).
#
# Each case runs the gate on a workspace whose `termlens` is a few lines that
# the gate's test compiles against, with the dependency under test. ratatui
# 0.29 asks for unicode-width =0.2.0, and vt100 0.18.1 for 0.2.2.
#
# Usage: tools/beside-ratatui-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-beside-ratatui.sh"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
export BESIDE_RATATUI_TARGET_DIR="$scratch/target"

mkdir -p "$scratch/crates/termlens/src"
printf '%s\n' '[workspace]' 'resolver = "2"' 'members = ["crates/termlens"]' > "$scratch/Cargo.toml"

# `case_ <label> <want: pass|fail> <text the log must hold> <column the text is
# found in> <dependency>`
case_() {
  label=$1
  want=$2
  text=$3
  cat > "$scratch/crates/termlens/src/lib.rs" <<RUST
pub type Result<T> = std::io::Result<T>;
pub struct Terminal;
pub struct Screen;
pub struct Exit;
pub enum Key {
    Enter,
}
impl Screen {
    pub fn find(&self, _: &str) -> Option<(u16, u16)> {
        Some((0, $4))
    }
}
impl Exit {
    pub fn success(&self) -> bool {
        true
    }
}
impl Terminal {
    pub fn wait_until(&mut self, found: impl Fn(&Screen) -> bool) -> Result<()> {
        found(&Screen).then_some(()).ok_or(std::io::Error::other("no such text"))
    }
    pub fn send(&mut self, _: Key) -> Result<()> {
        Ok(())
    }
    pub fn wait_exit(&mut self) -> Result<Exit> {
        Ok(Exit)
    }
}
#[macro_export]
macro_rules! bin {
    (\$(\$_:tt)*) => {
        \$crate::Result::Ok(\$crate::Terminal)
    };
}
RUST
  printf '%s\n' '[package]' 'name = "termlens"' 'version = "0.0.0"' 'edition = "2021"' \
    '[dependencies]' "$5" > "$scratch/crates/termlens/Cargo.toml"
  got=0
  "$gate" "$scratch" 0.29 > "$scratch/out.log" 2>&1 || got=$?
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

case_ "one that takes any unicode-width 0.2 passes" pass \
  'ok    ratatui 0.29.0' 5 'unicode-width = "0.2"'
case_ "one that wants a newer unicode-width fails" fail \
  'failed to select a version for `unicode-width`' 5 'unicode-width = "0.2.2"'
case_ "one that depends on the crate vt100 fails, as it did" fail \
  'failed to select a version for `unicode-width`' 5 'vt100 = "0.18.1"'
case_ "one that is built and finds the text elsewhere fails" fail \
  'the_screen_is_drawn' 4 'unicode-width = "0.2"'

if [ "$status" -eq 0 ]; then
  echo "beside-ratatui selftest: the gate fails a termlens that does not fit"
fi
exit "$status"
