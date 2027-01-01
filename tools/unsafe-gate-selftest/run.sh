#!/usr/bin/env bash
# Proves the unsafe-count gate counts unsafe code, not lines, before a green
# run of it is trusted (#864).
#
# The gate counted lines holding `unsafe {`. An `unsafe impl Send` added to
# the crate passed at the documented count, and two blocks on one line
# counted once, so the gate passed only when SECURITY.md was wrong. Each
# case below runs the gate on a crafted SECURITY.md and source tree:
#
#   - an added `unsafe impl`, with the documented count unchanged, fails;
#     so do `unsafe fn`, `unsafe extern "C" fn`, `unsafe trait`, an
#     `unsafe extern` block and an `unsafe` attribute
#   - the type of an unsafe function passes, and a call through it is a
#     block like any other (#1003)
#   - a line holding two blocks passes when the document counts both, and
#     fails when it counts the line
#   - `unsafe {` in a comment, a string, a raw string or after a character
#     literal is not counted, and a block after them is
#   - the repository's own SECURITY.md and crates pass
#
# Usage: tools/unsafe-gate-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-unsafe-blocks.sh"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

# `case <label> <want: pass|fail> <documented count> <source line ...>`: the
# gate on a SECURITY.md documenting that many blocks and one source file
# made of these lines.
case_() {
  label=$1
  want=$2
  printf '%s\n' "**\`unsafe\` is confined to $3 audited blocks, all Unix-only.**" > "$scratch/SECURITY.md"
  shift 3
  rm -rf "$scratch/src"
  mkdir -p "$scratch/src"
  printf '%s\n' "$@" > "$scratch/src/lib.rs"
  got=0
  "$gate" "$scratch/SECURITY.md" "$scratch/src" > "$scratch/out.log" 2>&1 || got=$?
  if { [ "$want" = pass ] && [ "$got" -eq 0 ]; } || { [ "$want" = fail ] && [ "$got" -ne 0 ]; }; then
    printf '  ok    %-62s exit %s\n' "$label" "$got"
  else
    printf '  FAIL  %-62s exit %s, expected %s\n' "$label" "$got" "$want" >&2
    sed 's/^/        /' "$scratch/out.log" >&2
    status=1
  fi
}

one_block='fn f() -> u32 { unsafe { libc::getuid() } }'

case_ "one block, documented as one, passes" pass one \
  "$one_block"
case_ "an added unsafe impl, count unchanged, fails" fail one \
  "$one_block" 'struct Handle(*mut u8);' 'unsafe impl Send for Handle {}'
case_ "an added unsafe fn, count unchanged, fails" fail one \
  "$one_block" 'unsafe fn raw() {}'
case_ "an added unsafe trait, count unchanged, fails" fail one \
  "$one_block" 'unsafe trait Raw {}'
case_ "an added unsafe extern \"C\" fn, count unchanged, fails" fail one \
  "$one_block" 'unsafe extern "C" fn raw(x: u8) -> u8 { x }'
case_ "an added unsafe extern block, count unchanged, fails" fail one \
  "$one_block" 'unsafe extern "C" { fn raw(x: u8) -> u8; }'
case_ "an added unsafe attribute, count unchanged, fails" fail one \
  "$one_block" '#[unsafe(no_mangle)] pub fn raw() {}'
case_ "the type of an unsafe function passes" pass one \
  "$one_block" \
  'type FromC = unsafe extern "C" fn(*const u8) -> i32;' \
  'struct Found { close: unsafe extern "C" fn(i32), raw: unsafe fn (u8) }'
case_ "a call through such a type is a block that counts" fail one \
  "$one_block" 'fn g(close: unsafe extern "C" fn(i32)) { unsafe { close(0) } }'
case_ "two blocks on one line pass when both are documented" pass two \
  'fn ids() -> (u32, u32) { (unsafe { libc::getuid() }, unsafe { libc::getgid() }) }'
case_ "two blocks on one line fail when the line is documented" fail one \
  'fn ids() -> (u32, u32) { (unsafe { libc::getuid() }, unsafe { libc::getgid() }) }'
case_ "unsafe in comments and literals is not counted" pass one \
  '// unsafe { a line comment }' \
  '/* unsafe { a block comment /* nested unsafe { */ still unsafe { } */' \
  '/// unsafe impl Send in a doc comment' \
  'const S: &str = "unsafe { \" unsafe impl";' \
  'const R: &str = r#"unsafe { "# ;' \
  "const C: char = '\"';" \
  "fn g<'a>(x: &'a u8) -> &'a u8 { x }" \
  "$one_block"
case_ "a block after a quote character literal is counted" fail zero \
  "const C: char = '\"'; fn f() { unsafe { libc::getuid() }; }"

got=0
"$gate" > "$scratch/out.log" 2>&1 || got=$?
if [ "$got" -eq 0 ]; then
  printf '  ok    %-62s exit %s\n' "this repository's SECURITY.md and crates pass" "$got"
else
  printf '  FAIL  %-62s exit %s, expected 0\n' "this repository's SECURITY.md and crates pass" "$got" >&2
  sed 's/^/        /' "$scratch/out.log" >&2
  status=1
fi

if [ "$status" -eq 0 ]; then
  echo "unsafe gate selftest: the gate counts every unsafe block and refuses other unsafe code"
fi
exit "$status"
