#!/usr/bin/env bash
# Proves the gates-listed gate can fail, before a green run of it is
# trusted (#657).
#
# Each case appends one step to a copy of this repository's ci.yml and runs
# the gate against it and the real CONTRIBUTING.md. The gate read only lines
# spelled `- run: cargo …`, and every shape below that must fail passed:
#
#   - a gate under a `- name:` key, and one in double or single quotes
#   - a gate in a folded `run: >-` block, and one in a plain scalar that
#     starts on the line after `run:`
#   - a single-line command that is neither a gate nor named plumbing
#
# and the shapes that must still pass: a listed gate that is named, quoted
# or carries a trailing comment, and the repository's own ci.yml, whose
# multi-line blocks are the named plumbing. Dropping a listed line from a
# copy of CONTRIBUTING.md must fail, as it always did.
#
# §1 must also say what CI gives a gate (#858). Each of these passed, and
# tools/preflight.sh then ran a weaker gate than CI's:
#
#   - `RUSTDOCFLAGS='-D warnings'` dropped from §1's `cargo doc` lines
#   - §1's MSRV checks on `+1.70`, or on no toolchain at all, where CI runs
#     them under RUSTUP_TOOLCHAIN set to Cargo.toml's rust-version
#   - a gate CI no longer runs, still listed in §1
#
# And required-green must need every job of ci.yml (#946). One it did not
# need could fail on a pull request that still merged. So could one whose step
# or job has `continue-on-error`, a step with `if: false`, and every job if
# required-green itself lost its `if: always()`.
#
# Usage: tools/gates-listed-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-ci-gates-listed.sh"
ci="$root/.github/workflows/ci.yml"
doc="$root/CONTRIBUTING.md"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

# `expect <label> <zero|nonzero> <ci> <doc> [text the log must hold]`
expect() {
  label=$1
  want=$2
  got=0
  "$gate" "$3" "$4" > "$scratch/out.log" 2>&1 || got=$?
  case "$want:$got" in
    zero:0 | nonzero:[1-9]*)
      if [ -n "${5:-}" ] && ! grep -Fq -- "$5" "$scratch/out.log"; then
        printf '  FAIL  %-58s exit %s, but the log lacks "%s"\n' "$label" "$got" "$5" >&2
        sed 's/^/        /' "$scratch/out.log" >&2
        status=1
        return
      fi
      printf '  ok    %-58s exit %s\n' "$label" "$got" ;;
    *)
      printf '  FAIL  %-58s exit %s, expected %s\n' "$label" "$got" "$want" >&2
      sed 's/^/        /' "$scratch/out.log" >&2
      status=1 ;;
  esac
}

# `with_step <label> <zero|nonzero> <step line ...>`: ci.yml with one more
# step at the end, at the steps' indentation, against the real doc.
with_step() {
  label=$1
  want=$2
  shift 2
  cp "$ci" "$scratch/ci.yml"
  printf '      %s\n' "$@" >> "$scratch/ci.yml"
  expect "$label" "$want" "$scratch/ci.yml" "$doc"
}

with_step "a named, unlisted gate fails" nonzero \
  '- name: A named gate' '  run: cargo nextest run --workspace'
with_step "a double-quoted, unlisted gate fails" nonzero \
  '- run: "cargo udeps"'
with_step "a single-quoted, unlisted gate fails" nonzero \
  "- run: 'cargo udeps'"
with_step "a gate in a folded run: >- block fails" nonzero \
  '- run: >-' '    cargo nextest run' '    --workspace'
with_step "a literal run: | block that is not named plumbing fails" nonzero \
  '- name: Not on the list' '  run: |' '    cargo fmt --all --check'
with_step "a gate on the line after run: fails" nonzero \
  '- run:' '    cargo udeps'
with_step "a command that is neither gate nor plumbing fails" nonzero \
  '- run: make check'
with_step "a listed gate that is named passes" zero \
  '- name: Format' '  run: cargo fmt --all --check'
with_step "a listed gate in quotes, with a comment, passes" zero \
  '- run: "cargo fmt --all --check"' "- run: cargo fmt   --all --check  # spaced"

grep -Fv 'cargo test -p termlens --no-default-features --features regex' "$doc" > "$scratch/CONTRIBUTING.md"
expect "a gate CONTRIBUTING.md stops listing fails" nonzero "$ci" "$scratch/CONTRIBUTING.md"
# §7's Required checks must name exactly the jobs required-green needs
# (#861): it went without illumos-check while this gate passed.
sed 's/`illumos-check`,//' "$doc" > "$scratch/CONTRIBUTING.md"
expect "§7 without a job required-green needs fails" nonzero "$ci" "$scratch/CONTRIBUTING.md"
sed 's/^\(    needs: \[fmt, \)clippy, /\1/' "$ci" > "$scratch/ci.yml"
expect "§7 naming a job required-green does not need fails" nonzero "$scratch/ci.yml" "$doc"
sed 's/`commit-policy` (DCO/`commit-policy` and `nightly` (DCO/' "$doc" > "$scratch/CONTRIBUTING.md"
expect "a name after commit-policy in §7 is not a job" zero "$ci" "$scratch/CONTRIBUTING.md"

# A copy of the fmt job under another name, which nothing needs (#946); and
# the same with its key in quotes. Needed and named, it passes.
fmt_job="$(awk '/^  [^ #]/ { inside = /^  fmt:/ } inside && NF' "$ci")"
with_job() {
  { sed '/^  required-green:/,$d' "$ci"
    printf '%s\n\n' "${fmt_job/  fmt:/  $1:}"
    sed -n '/^  required-green:/,$p' "$ci"; } > "$scratch/ci.yml"
}
with_job orphan
expect "a job required-green does not need fails" nonzero "$scratch/ci.yml" "$doc" \
  '`orphan`'
with_job '"orphan"'
expect "...and with its key in quotes" nonzero "$scratch/ci.yml" "$doc" '`orphan`'
with_job another
sed 's/^\(    needs: \[fmt, \)/\1another, /' "$scratch/ci.yml" > "$scratch/needed.yml"
sed 's/^- Required checks: /&`another`, /' "$doc" > "$scratch/CONTRIBUTING.md"
expect "one it needs and §7 names passes" zero "$scratch/needed.yml" "$scratch/CONTRIBUTING.md"

# A gate that cannot fail is none.
with_step "a step that may fail fails" nonzero \
  '- run: cargo fmt --all --check' '  continue-on-error: true'
for never in 'if: false' 'if: ${{ false }}' "if: 'false'  # for now"; do
  with_step "a step with $never fails" nonzero '- run: cargo fmt --all --check' "  $never"
done
with_step "a step for one system passes" zero \
  '- run: cargo fmt --all --check' "  if: matrix.os == 'macos-latest'"
sed '/^  required-green:/,$ { /^    if: always()$/d; }' "$ci" > "$scratch/ci.yml"
expect "required-green without if: always() fails" nonzero "$scratch/ci.yml" "$doc" \
  'no `if: always()` under the required-green job'

# What CI gives a step is part of the gate (#858).
sed "s/^RUSTDOCFLAGS='-D warnings' cargo doc/cargo doc/" "$doc" > "$scratch/CONTRIBUTING.md"
expect "§1's cargo doc without RUSTDOCFLAGS fails" nonzero "$ci" "$scratch/CONTRIBUTING.md"
sed 's/^cargo +1\.85 check/cargo +1.70 check/' "$doc" > "$scratch/CONTRIBUTING.md"
expect "§1's MSRV checks on another toolchain fail" nonzero "$ci" "$scratch/CONTRIBUTING.md"
sed 's/^cargo +1\.85 check/cargo check/' "$doc" > "$scratch/CONTRIBUTING.md"
expect "§1's MSRV checks on no toolchain fail" nonzero "$ci" "$scratch/CONTRIBUTING.md"
with_step "a listed gate under a toolchain §1 does not name fails" nonzero \
  '- run: cargo fmt --all --check' '  env:' '    RUSTUP_TOOLCHAIN: nightly'
with_step "a listed gate with RUSTDOCFLAGS on the step passes" zero \
  '- run: cargo doc --no-deps' '  env:' "    RUSTDOCFLAGS: '-D warnings'"
grep -Fv 'run: .github/scripts/check-unsafe-blocks.sh' "$ci" > "$scratch/ci.yml"
expect "a gate §1 lists and CI no longer runs fails" nonzero "$scratch/ci.yml" "$doc"

expect "this repository's ci.yml and CONTRIBUTING.md pass" zero "$ci" "$doc"

if [ "$status" -eq 0 ]; then
  echo "gates-listed selftest: the gate fails on every shape it exists to catch"
fi
exit "$status"
