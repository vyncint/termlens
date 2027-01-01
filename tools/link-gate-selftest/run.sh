#!/usr/bin/env bash
# Proves the markdown link gate can fail, before it is trusted to pass (#352).
#
# Each fixture models one way a link rots, and the gate is asserted to notice:
#
#   contributing-good/       what CONTRIBUTING.md legitimately does — relative
#                            links resolved from the file's own directory, an
#                            org link, a fragment, an external site
#   contributing-root-relative/  the #384 shape — a link that resolves from the
#                            repository root but not from the file, which the
#                            gate accepted while it joined relative links to
#                            the root
#   contributing-missing/    a relative link to a target that was renamed away
#   contributing-typo-org/   #351's `…/vyncint/temlens/…`, one letter short
#   readme-relative/         the packaged README with a relative target, which
#                            crates.io resolves against the crate directory
#   readme-missing/          the packaged README with a dead absolute target
#   pr-template-relative/    the pull-request template with a relative target,
#                            which GitHub resolves against the pull request
#   readme-reference-relative/  the packaged README with a relative target in
#                            a reference definition, which the gate did not
#                            read (#657)
#   contributing-reference-missing/  a reference definition to a missing file
#   contributing-tree-missing/  a `…/tree/main/<path>` URL to a missing
#                            directory, whose path the gate did not check
#   contributing-tag-missing/, contributing-picture-missing/  the address of a
#                            missing page in a release, and of a missing picture
#                            as the raw file (#1031)
#   contributing-html-missing/  an HTML `src` to a missing file
#   contributing-html-single-href/, contributing-html-single-src/  the same in
#                            single quotes, which the gate never read (#859)
#   cli-readme-relative/     the README of the second packaged crate with a
#                            relative target; the message names that crate
#   action-readme-good/, action-readme-missing/  the report action's README,
#                            which is read on GitHub alone: a relative link
#                            from its own directory, and a missing one
#   docs-index-good/, tool-readme-good/  the index of docs/ and the README of a
#                            tool, which are read there too
#
# The first and the last assertions are the ones that keep the gate honest: a
# fixture that must pass, and the repository's own files, which must still
# pass. The gate can only refuse what it is given, and CI did not give it the
# command's README (#947): every markdown file of this repository must be
# among the arguments in ci.yml, the fixtures of the selftests and the frozen
# snapshots of old releases aside. Usage: tools/link-gate-selftest/run.sh
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-readme-links.sh"
status=0
# Not in this folder, where an interrupted run would leave it.
log="$(mktemp)"
trap 'rm -f "$log"' EXIT

# `<label> <expected: zero, nonzero or a text the log must hold> <file ...>`
expect() {
  label=$1
  want=$2
  shift 2
  got=0
  "$gate" "$@" > "$log" 2>&1 || got=$?
  case "$want:$got" in
    zero:0 | nonzero:[1-9]*)
      printf '  ok    %-58s exit %s\n' "$label" "$got"
      return ;;
    zero:* | nonzero:* | *:0) ;;
    *)
      if grep -Fq -- "$want" "$log"; then
        printf '  ok    %-58s exit %s\n' "$label" "$got"
        return
      fi ;;
  esac
  printf '  FAIL  %-58s exit %s, expected %s\n' "$label" "$got" "$want" >&2
  sed 's/^/        /' "$log" >&2
  status=1
}

expect "CONTRIBUTING.md: relative links resolve from the file (#384)" zero contributing-good/CONTRIBUTING.md
expect "CONTRIBUTING.md: a link good from the root only fails (#384)" nonzero contributing-root-relative/CONTRIBUTING.md
expect "CONTRIBUTING.md: a deleted in-repo target fails" nonzero contributing-missing/CONTRIBUTING.md
expect "CONTRIBUTING.md: a misspelled org repository fails (#351)" nonzero contributing-typo-org/CONTRIBUTING.md
expect "README.md: a relative target fails (crates.io rewrites it)" nonzero readme-relative/README.md
expect "README.md: a missing absolute target fails" nonzero readme-missing/README.md
expect "PULL_REQUEST_TEMPLATE.md: a relative target fails (#369)" nonzero pr-template-relative/PULL_REQUEST_TEMPLATE.md
expect "README.md: a relative reference definition fails (#657)" nonzero readme-reference-relative/README.md
expect "CONTRIBUTING.md: a reference to a missing target fails" nonzero contributing-reference-missing/CONTRIBUTING.md
expect "CONTRIBUTING.md: a tree/main/ URL to a missing path fails" nonzero contributing-tree-missing/CONTRIBUTING.md
expect "CONTRIBUTING.md: a missing page in a release fails (#1031)" nonzero contributing-tag-missing/CONTRIBUTING.md
expect "CONTRIBUTING.md: a missing picture, as the raw file, fails" nonzero contributing-picture-missing/CONTRIBUTING.md
expect "CONTRIBUTING.md: an HTML src to a missing target fails" nonzero contributing-html-missing/CONTRIBUTING.md
expect "CONTRIBUTING.md: a single-quoted href to a missing target fails" nonzero contributing-html-single-href/CONTRIBUTING.md
expect "CONTRIBUTING.md: a single-quoted src to a missing target fails" nonzero contributing-html-single-src/CONTRIBUTING.md
expect "README.md: the message names the library's directory" "crates/termlens/," readme-relative/README.md
expect "crates/termlens-cli/README.md: a relative target fails (#947)" "crates/termlens-cli/," cli-readme-relative/crates/termlens-cli/README.md
expect "the action's README: relative links resolve from the file" zero action-readme-good/.github/actions/report/README.md
expect "the action's README: a missing target fails" "../gone.md" action-readme-missing/.github/actions/report/README.md
expect "docs/README.md: relative links resolve from the file" zero docs-index-good/docs/README.md
expect "a tool's README: relative links resolve from the file" zero tool-readme-good/tools/xterm-compare/README.md

# The files CI gives the gate, as its shell expands them at the root.
args="$(sed -n 's/^ *- run: \.github\/scripts\/check-readme-links\.sh //p' "$root/.github/workflows/ci.yml")"
given="$(cd "$root" && eval "printf '%s\n' $args" | LC_ALL=C sort)"
tracked="$(cd "$root" && git ls-files '*.md' | grep -Ev '^(tools/[^/]*-selftest|crates/termlens/tests)/' | LC_ALL=C sort)"
unread="$(LC_ALL=C comm -13 <(printf '%s\n' "$given") <(printf '%s\n' "$tracked"))"
label="ci.yml gives the gate every markdown file (#947)"
if [ -n "$args" ] && [ -z "$unread" ]; then
  printf '  ok    %-58s %s files\n' "$label" "$(printf '%s\n' "$tracked" | wc -l | tr -d ' ')"
else
  printf '  FAIL  %-58s it leaves out: %s\n' "$label" "$(printf '%s' "${unread:-everything}" | tr '\n' ' ')" >&2
  status=1
fi
own=()
while IFS= read -r file; do own+=("$root/$file"); done <<<"$given"
expect "this repository's own files pass" zero "${own[@]}"

if [ "$status" -eq 0 ]; then
  echo "link gate selftest: 23 expectation(s), the gate fails when it should"
fi
exit "$status"
