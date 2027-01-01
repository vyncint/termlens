#!/usr/bin/env bash
# Proves the release-notes extraction carries the links a section uses,
# before a release is cut from it (#658).
#
# release.yml builds a GitHub Release's notes from one CHANGELOG.md section,
# and Keep a Changelog defines reference links once, at the foot of the
# file. The section was copied without them, so the v0.11.0 notes showed
# `[Unsupported]` in brackets, linked to nothing, and v0.11.1's showed
# `[Keep a Changelog]`. A fixture changelog checks the rules one by one:
#
#   - a section gets the foot definitions it names, matched as CommonMark
#     matches a label (case-insensitively), and no others
#   - a definition inside a section is not printed in the middle of it, nor
#     does it end the section, as the first definition of the foot once did
#   - a `## [` line in a code fence is not a section heading
#   - the oldest section stops above the foot; an empty [Unreleased] prints
#     nothing and passes; a missing or empty numbered section fails
#   - a `[label]` only inside a code span, of one backtick or more and
#     across a line break, or escaped, or only inside a fenced block, names
#     nothing and appends nothing (#674): the #658 entry quoted
#     `[Keep a Changelog]` and `` [`Unsupported`] `` as code, and the 0.11.8
#     notes ended with both definitions
#   - a fence closes only on a run of its character at least as long: a
#     shorter one inside, and a `## [` line after that, are still text
#   - a real reference whose text holds code, [`Thing`] or
#     [`the guide`][guide], still appends its definition. The script before
#     #674 passes this case, since it appended every mention; it is here
#     against the opposite mistake, deleting code spans whole, which loses
#     these labels and fails it
#   - a line that starts with `[label]:` under a line of text continues
#     that text, as in CommonMark, where a definition cannot interrupt a
#     paragraph. It stays in its notes and defines nothing, whether the
#     text is a list item or a paragraph, and whether or not the line above
#     it is shaped the same way; right under a heading or a closed fence it
#     is a definition (#717). Such a line vanished from its notes and stood
#     in for the real definition in every other section's
#
# From 0.12.0 on a release's section begins with `### In short`, which has 1 to
# 150 words (#1030). Older sections and [Unreleased] pass without it.
#
# The workspace version's section must exist and not be empty (#857):
# release.yml extracts it for the GitHub Release only after publishing both
# crates, so a release PR that bumped the version without moving
# [Unreleased] published and then failed. Checking it here turns that PR
# red; a fixture Cargo.toml at a version without a section, or with an
# empty one, must fail. A section with a `- **Breaking:**` bullet also needs
# its table in docs/UPGRADING.md, under a heading that ends in the new version
# ("## From 0.11 to 0.12"), or the release goes out without it (#1030).
#
# and then every section of the real CHANGELOG.md, both ways: the
# definitions in its notes are exactly the ones its text names outside code,
# out of those the file defines. That is computed here in Python, by
# regex, rather than by the script's awk, so the two do not share a mistake.
# v0.11.0's `Unsupported` is asserted by name.
#
# Last, the step of release.yml that creates the GitHub Release from these
# notes, run with a `gh` that prints what it is given: a candidate's tag
# makes a pre-release and no other tag does (#967). Without the flag GitHub
# could show the candidate as the latest release.
#
# And the step before it, which publishes the two crates, with a `cargo` that
# prints what it is given and a `curl` that shows an index: a crate that
# crates.io has at this version is left out, so a run that stopped between the
# two can be run again.
#
# And the first one of all, in a scratch repository: a tag on a commit that is
# not on main stops the release.
#
# Usage: tools/release-notes-selftest/run.sh
set -euo pipefail

# Git gives a hook the folder of its repository, and the commits below would
# land there.
unset $(git rev-parse --local-env-vars)

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
extract="$root/.github/scripts/extract-changelog.sh"
status=0
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

cat > "$scratch/CHANGELOG.md" <<'EOF'
# Changelog

Follows [Keep a Changelog].

## [Unreleased]

## [0.6.0] - 2026-06-01

- Quotes `[plain]`, ``[`Thing`]`` and `` [`Thing`] `` as code, and
  `[Keep a
  Changelog]` across a line, and \[guide] escaped: none of it is a link.

## [0.5.0] - 2026-05-01

- A fenced example, indented under its item:

  ```markdown
  See [plain] and [`Thing`].
  ```

## [0.4.0] - 2026-04-01

- Real links whose text holds code: [`Thing`], [`the guide`][guide],
  and [Keep a
  Changelog] across a line.

## [0.3.0] - 2026-03-01

- Example with a fence:

  ```text
  ## [0.0.9] - not a heading
  [fake]: https://example.com/not-a-definition
  ```

- Uses [`Thing`] and [the guide][GUIDE], and a [local] one.

[local]: https://example.com/local

- After the local definition, still 0.3.0.

## [0.2.0] - 2026-02-01

- Uses nothing.

## [0.1.0] - 2026-01-01

- First, linking [Keep a Changelog].

## [0.0.1] - 2025-12-01

[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
[`Thing`]: https://docs.rs/thing
[guide]: https://example.com/guide
[plain]: https://example.com/plain
[unused]: https://example.com/unused

[Unreleased]: https://example.com/compare/v0.3.0...HEAD
[0.3.0]: https://example.com/compare/v0.2.0...v0.3.0
EOF

# `expect <label> <version> <zero|nonzero> [expected output file]`, against
# the changelog named by $fixture.
fixture="$scratch/CHANGELOG.md"
expect() {
  label=$1
  version=$2
  want=$3
  got=0
  "$extract" "$version" "$fixture" > "$scratch/out.md" 2> "$scratch/err.log" || got=$?
  case "$want:$got" in
    zero:0 | nonzero:[1-9]*) ;;
    *)
      printf '  FAIL  %-58s exit %s, expected %s\n' "$label" "$got" "$want" >&2
      sed 's/^/        /' "$scratch/err.log" "$scratch/out.md" >&2
      status=1
      return ;;
  esac
  if [ $# -ge 4 ] && ! diff "$4" "$scratch/out.md" > "$scratch/diff.log"; then
    printf '  FAIL  %-58s output differs (< expected, > got)\n' "$label" >&2
    sed 's/^/        /' "$scratch/diff.log" >&2
    status=1
    return
  fi
  printf '  ok    %-58s exit %s\n' "$label" "$got"
}

cat > "$scratch/0.3.0.md" <<'EOF'
- Example with a fence:

  ```text
  ## [0.0.9] - not a heading
  [fake]: https://example.com/not-a-definition
  ```

- Uses [`Thing`] and [the guide][GUIDE], and a [local] one.


- After the local definition, still 0.3.0.

[local]: https://example.com/local
[`Thing`]: https://docs.rs/thing
[guide]: https://example.com/guide
EOF
expect "a section carries the definitions it names, and only those" 0.3.0 zero "$scratch/0.3.0.md"
cat > "$scratch/0.6.0.md" <<'EOF'
- Quotes `[plain]`, ``[`Thing`]`` and `` [`Thing`] `` as code, and
  `[Keep a
  Changelog]` across a line, and \[guide] escaped: none of it is a link.
EOF
expect "a label only in code spans or escaped appends nothing (#674)" 0.6.0 zero "$scratch/0.6.0.md"
cat > "$scratch/0.5.0.md" <<'EOF'
- A fenced example, indented under its item:

  ```markdown
  See [plain] and [`Thing`].
  ```
EOF
expect "a label only in a fenced block appends nothing (#674)" 0.5.0 zero "$scratch/0.5.0.md"

# A fence closes only on a run at least as long as the one that opened it:
# a shorter one inside is text, and so is a heading after it. Its own file,
# since a reader that closed the fence early misreads everything below.
mkdir -p "$scratch/nested"
cat > "$scratch/nested/CHANGELOG.md" <<'EOF'
# Changelog

## [0.9.1] - 2026-09-06

- An example of markdown, which shows a shorter fence:

  ````markdown
  ```
  ## [0.0.8] - not a heading
  [guide] is not a link here
  ````

- After the example, a real [plain] link.

## [0.9.0] - 2026-09-05

- Older.

[guide]: https://example.com/guide
[plain]: https://example.com/plain
EOF
cat > "$scratch/0.9.1.md" <<'EOF'
- An example of markdown, which shows a shorter fence:

  ````markdown
  ```
  ## [0.0.8] - not a heading
  [guide] is not a link here
  ````

- After the example, a real [plain] link.

[plain]: https://example.com/plain
EOF
fixture="$scratch/nested/CHANGELOG.md"
expect "a shorter fence inside a fence closes nothing" 0.9.1 zero "$scratch/0.9.1.md"

# A line that starts with `[label]:` is a definition only where a paragraph
# could start. Its own file: a reader that takes a wrapped line for one
# gives every section naming the label that line in place of the real one.
mkdir -p "$scratch/wrapped"
cat > "$scratch/wrapped/CHANGELOG.md" <<'EOF'
# Changelog

## [0.8.2] - 2026-08-31

A paragraph can wrap the same way, for instance onto
[guide]: read it first. The line is still text.

### Added
[local]: https://example.com/local

- Uses the [local] one, defined right under the heading.

  ```text
  a fence
  ```
[fenced]: https://example.com/fenced

- And the [fenced] one, defined right under the fence.

## [0.8.1] - 2026-08-30

- The type every test reads is now
  [`Thing`]: a view of what the emulator dropped, and it
  replaces the old list.
- Two such lines, the second under a line shaped like a definition:
  [guide]: the first, and
  [plain]: the second.

## [0.8.0] - 2026-08-29

- First, adds [`Thing`] and the [guide].

[`Thing`]: https://docs.rs/thing
[guide]: https://example.com/guide
[plain]: https://example.com/plain
EOF
cat > "$scratch/0.8.1.md" <<'EOF'
- The type every test reads is now
  [`Thing`]: a view of what the emulator dropped, and it
  replaces the old list.
- Two such lines, the second under a line shaped like a definition:
  [guide]: the first, and
  [plain]: the second.

[`Thing`]: https://docs.rs/thing
[guide]: https://example.com/guide
[plain]: https://example.com/plain
EOF
cat > "$scratch/0.8.0.md" <<'EOF'
- First, adds [`Thing`] and the [guide].

[`Thing`]: https://docs.rs/thing
[guide]: https://example.com/guide
EOF
cat > "$scratch/0.8.2.md" <<'EOF'
A paragraph can wrap the same way, for instance onto
[guide]: read it first. The line is still text.

### Added

- Uses the [local] one, defined right under the heading.

  ```text
  a fence
  ```

- And the [fenced] one, defined right under the fence.

[local]: https://example.com/local
[fenced]: https://example.com/fenced
[guide]: https://example.com/guide
EOF
fixture="$scratch/wrapped/CHANGELOG.md"
expect "a wrapped line that starts [label]: stays in its notes" 0.8.1 zero "$scratch/0.8.1.md"
expect "and does not stand in for the real definition (#717)" 0.8.0 zero "$scratch/0.8.0.md"
expect "under a heading or a fence, the same line is a definition" 0.8.2 zero "$scratch/0.8.2.md"
fixture="$scratch/CHANGELOG.md"
cat > "$scratch/0.4.0.md" <<'EOF'
- Real links whose text holds code: [`Thing`], [`the guide`][guide],
  and [Keep a
  Changelog] across a line.

[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
[`Thing`]: https://docs.rs/thing
[guide]: https://example.com/guide
EOF
expect "a real reference whose text holds code still counts" 0.4.0 zero "$scratch/0.4.0.md"
printf -- '- Uses nothing.\n' > "$scratch/0.2.0.md"
expect "a section that names none gets none" v0.2.0 zero "$scratch/0.2.0.md"
printf -- '- First, linking [Keep a Changelog].\n\n[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/\n' > "$scratch/0.1.0.md"
expect "a section above the foot gets a foot definition" 0.1.0 zero "$scratch/0.1.0.md"
: > "$scratch/empty.md"
expect "an empty [Unreleased] prints nothing" Unreleased zero "$scratch/empty.md"
expect "an empty numbered section fails" 0.0.1 nonzero
expect "a missing section fails" 9.9.9 nonzero

# `short <version> <words>`: a section whose short part has that many words.
short() {
  printf '## [%s] - 2027-01-01\n\n### In short\n\n' "$1"
  printf 'word%.0s ' $(seq "$2")
  printf '\n\n### Changed\n\n- %s\n\n' "$(printf 'more%.0s ' $(seq 200))"
}
mkdir -p "$scratch/short"
{
  printf '# Changelog\n\n## [Unreleased]\n\n### Fixed\n\n- Not released yet.\n\n'
  short 1.0.0 150
  short 0.14.0 151
  printf '## [0.13.1] - 2027-01-01\n\n### In short\n\n### Fixed\n\n- A bullet.\n\n'
  printf '## [0.13.0] - 2027-01-01\n\n### Fixed\n\n- A bullet.\n\n### In short\n\nToo late.\n\n'
  printf '## [0.12.0] - 2027-01-01\n\n- A bullet.\n\n'
  printf '## [0.11.16] - 2026-12-23\n\n- A bullet.\n'
} > "$scratch/short/CHANGELOG.md"
fixture="$scratch/short/CHANGELOG.md"
expect "a release that begins with a short part passes (#1030)" 1.0.0 zero
expect "...of 151 words fails" 0.14.0 nonzero
expect "...of no words fails" 0.13.1 nonzero
expect "...that comes second fails" 0.13.0 nonzero
expect "a release without one fails" 0.12.0 nonzero
expect "one from before 0.12.0 passes" 0.11.16 zero
expect "[Unreleased] passes" Unreleased zero
fixture="$scratch/CHANGELOG.md"

# `workspace_section <Cargo.toml> <CHANGELOG.md> [UPGRADING.md]`: extract the
# section for the version in [workspace.package], as release.yml will for its
# tag, and find the table for its breaking changes.
workspace_section() {
  ver="$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$1" | head -1)"
  [ -n "$ver" ] || { echo "no version in $1"; return 1; }
  "$extract" "$ver" "$2" > "$scratch/section.md" || return 1
  # `1.0.0-rc.1` is a candidate of 1.0.
  minor="${ver%%-*}"
  minor="${minor%.*}"
  if grep -q '^- \*\*Breaking:\*\*' "$scratch/section.md" \
    && ! grep -q "^## From [0-9.]* to ${minor}\$" "${3:-$root/docs/UPGRADING.md}"; then
    echo "$ver has a breaking change, and docs/UPGRADING.md has no table for it"
    return 1
  fi
}
# `section_case <label> <zero|nonzero> <version> <CHANGELOG.md>`
section_case() {
  printf '[workspace.package]\nversion = "%s"\n' "$3" > "$scratch/Cargo.toml"
  got=0
  workspace_section "$scratch/Cargo.toml" "$4" > "$scratch/out.log" 2>&1 || got=$?
  case "$2:$got" in
    zero:0 | nonzero:[1-9]*) printf '  ok    %-58s exit %s\n' "$1" "$got" ;;
    *)
      printf '  FAIL  %-58s exit %s, expected %s\n' "$1" "$got" "$2" >&2
      sed 's/^/        /' "$scratch/out.log" >&2
      status=1 ;;
  esac
}
# A version the real file will never hold: one it does hold today (the next
# release's, before its release PR moves the section) would turn this case
# red the moment the section exists.
section_case "a workspace version with no section fails (#857)" nonzero 9.9.9 "$root/CHANGELOG.md"
section_case "a workspace version with an empty section fails" nonzero 0.0.1 "$fixture"
section_case "a workspace version with a section passes" zero 0.6.0 "$fixture"
printf '# Changelog\n\n' > "$scratch/breaking.md"
for version in 7.0.0 0.11.0 0.11.0-rc.1; do
  printf '## [%s] - 2027-01-01\n\n### In short\n\nWords.\n\n### Changed\n\n- **Breaking:** a thing.\n\n' "$version"
done >> "$scratch/breaking.md"
section_case "a breaking change without its table fails (#1030)" nonzero 7.0.0 "$scratch/breaking.md"
section_case "...and with its table in docs/UPGRADING.md passes" zero 0.11.0 "$scratch/breaking.md"
section_case "...and so does a candidate of that version" zero 0.11.0-rc.1 "$scratch/breaking.md"
got=0
workspace_section "$root/Cargo.toml" "$root/CHANGELOG.md" > "$scratch/out.log" 2>&1 || got=$?
if [ "$got" -eq 0 ]; then
  printf '  ok    %-58s exit %s\n' "this workspace's version has its CHANGELOG section" "$got"
else
  printf '  FAIL  %-58s exit %s\n' "this workspace's version has its CHANGELOG section" "$got" >&2
  sed 's/^/        /' "$scratch/out.log" >&2
  status=1
fi

# The real file, both ways: the definitions a section's notes end with are
# exactly the labels its text names outside code that the file defines.
cd "$root"
checked=0
real_ok=1
for version in $(sed -n 's/^## \[\([^]]*\)\].*/\1/p' CHANGELOG.md); do
  if ! "$extract" "$version" > "$scratch/notes.md" 2> "$scratch/err.log"; then
    printf '  FAIL  %-58s %s\n' "CHANGELOG.md $version extracts" "$(cat "$scratch/err.log")" >&2
    status=1
    real_ok=0
    continue
  fi
  checked=$((checked + 1))
  if ! python3 - "$scratch/notes.md" CHANGELOG.md > "$scratch/check.log" 2>&1 <<'PY'
import re, sys

DEF = re.compile(r" {0,3}\[([^\]]+)\]:")
HEADING = re.compile(r" {0,3}#{1,6}(\s|$)")
norm = lambda s: " ".join(s.lower().split())

def read(path):
    """Each line of a file with what it is: "code" for a fence and the
    lines inside it, "def" for a link reference definition, else "text".
    A definition cannot interrupt a paragraph, so a line shaped like one
    is text when the line above it is: text, not blank and not a heading."""
    out, fence, para = [], None, False
    for line in open(path).read().split("\n"):
        t = line.strip()
        f = re.match(r"(`{3,}|~{3,})", t)
        if fence:
            if f and f.group(1)[0] == fence[0] and len(f.group(1)) >= len(fence) and t == f.group(1):
                fence = None
            kind = "code"
        # A backtick fence's info string holds no backtick: `` `x` `` is a span.
        elif f and not (f.group(1)[0] == "`" and "`" in t[len(f.group(1)):]):
            fence, kind = f.group(1), "code"
        elif DEF.match(line) and not para:
            kind = "def"
        else:
            kind = "text"
        para = kind == "text" and bool(t) and not HEADING.match(line)
        out.append((line, kind))
    return out

notes = read(sys.argv[1])
defined = {norm(DEF.match(l).group(1)) for l, kind in read(sys.argv[2]) if kind == "def"}
appended = {norm(DEF.match(l).group(1)) for l, kind in notes if kind == "def"}

# Blocks of text outside fences: a blank line, a fence or a list item
# starts a new one, so a code span cannot pair backticks across them.
blocks, block = [], []
for line, kind in notes:
    if kind == "def":
        continue
    t = line.strip()
    if kind == "code" or not t or re.match(r"([-*+]|\d+[.)])(\s|$)", t):
        blocks.append(" ".join(block)); block = []
    if t and kind != "code":
        block.append(t)
blocks.append(" ".join(block))

named = set()
for b in blocks:
    b = re.sub(r"\\[][`]", "", b)  # escaped: literal text
    # A code span: a run of backticks to the next run exactly as long.
    b = re.sub(r"(?<!`)(`+)(?!`)(.*?)(?<!`)\1(?!`)",
               lambda m: m.group(0).replace("[", "").replace("]", ""), b)
    named |= {norm(x) for x in re.findall(r"\[([^\]]+)\]", b)}

want = named & defined
if want != appended:
    print("missing: %s; not named: %s" % (sorted(want - appended), sorted(appended - want)))
    sys.exit(1)
PY
  then
    printf '  FAIL  %-58s %s\n' "CHANGELOG.md $version" "$(cat "$scratch/check.log")" >&2
    status=1
    real_ok=0
  fi
done
if [ "$real_ok" -eq 1 ]; then
  printf '  ok    %-58s %s sections\n' "every section's notes define exactly what it names" "$checked"
fi
if notes="$("$extract" 0.11.0)" \
  && grep -Fxq '[`Unsupported`]: https://docs.rs/termlens/0.11.0/termlens/struct.Unsupported.html' <<<"$notes"; then
  printf '  ok    %-58s\n' "v0.11.0's notes define [\`Unsupported\`]"
else
  printf '  FAIL  %-58s\n' "v0.11.0's notes define [\`Unsupported\`]" >&2
  status=1
fi

# `step_of <name>`: the `run:` block of that step of release.yml.
step_of() {
  awk -v name="$1" '
    $0 == "      - name: " name { step = 1; next }
    step && /^        run: [|]$/ { run = 1; next }
    run && /^          / { print substr($0, 11); next }
    run { exit }
  ' "$root/.github/workflows/release.yml"
}
step="$(step_of "Create the release")"
mkdir -p "$scratch/bin"
printf '%s\n' '#!/bin/sh' 'echo "$*"' > "$scratch/bin/gh"
chmod +x "$scratch/bin/gh"
# `releases <tag> <the arguments gh must get, past the tag>`: the step as
# GitHub runs one that names no shell, under `bash -e`.
releases() {
  want="release create $1${2:+ $2} --title $1 --notes-file $scratch/notes.md --verify-tag"
  got="$(PATH="$scratch/bin:$PATH" GITHUB_REF_NAME="$1" RUNNER_TEMP="$scratch" \
    bash -e -c "$step" 2>&1)" || got="$got (exit $?)"
  if [ -n "$step" ] && [ "$got" = "$want" ]; then
    printf '  ok    %-58s %s\n' "the GitHub release for $1" "${2:-an ordinary one}"
  else
    printf '  FAIL  %-58s gh %s\n' "the GitHub release for $1" "$got" >&2
    printf '        expected gh %s\n' "$want" >&2
    status=1
  fi
}
releases v1.0.0-rc.1 --prerelease
releases v1.0.0 ""
releases v0.11.15 ""
# What follows a `+` is build metadata, a `-` in it included.
releases v1.0.0+build-5 ""

publish="$(step_of "Publish both crates")"
# The index has a line of JSON for each version, as `index/<crate>` here. What
# cargo is given is in `published`, and it fails for the crate in `refused`.
cat > "$scratch/bin/curl" <<'STUB'
#!/bin/sh
for url; do :; done
cat "$INDEX/${url##*/}"
STUB
cat > "$scratch/bin/cargo" <<'STUB'
#!/bin/sh
echo "cargo $*"
[ "$3" != "$(cat "$INDEX/refused" 2> /dev/null)" ]
STUB
chmod +x "$scratch/bin/curl" "$scratch/bin/cargo"
# `publishes <label> <exit> <crates it must give to cargo> [<crate> <versions on
# crates.io>]... [refused <crate>]`, for the tag v1.2.3. A crate without
# versions here has an index that does not answer.
publishes() {
  label=$1
  want=$2
  crates=$3
  shift 3
  rm -rf "$scratch/index"
  mkdir "$scratch/index"
  while [ $# -gt 0 ]; do
    if [ "$1" = refused ]; then
      echo "$2" > "$scratch/index/refused"
    else
      for version in $2; do
        printf '{"name":"%s","vers":"%s","deps":[]}\n' "$1" "$version"
      done > "$scratch/index/$1"
    fi
    shift 2
  done
  code=0
  PATH="$scratch/bin:$PATH" INDEX="$scratch/index" GITHUB_REF_NAME=v1.2.3 \
    bash -e -c "$publish" > "$scratch/out.log" 2>&1 || code=$?
  got="$(sed -n 's/^cargo publish -p \([a-z-]*\) --locked --no-verify$/\1/p' "$scratch/out.log" | tr '\n' ' ')"
  if [ -n "$publish" ] && [ "$code" -eq "$want" ] && [ "${got% }" = "$crates" ]; then
    printf '  ok    %-58s %s\n' "$label" "${crates:-nothing}"
  else
    printf '  FAIL  %-58s exit %s, and %s\n' "$label" "$code" "${got:-nothing}" >&2
    printf '        expected exit %s, and %s\n' "$want" "${crates:-nothing}" >&2
    sed 's/^/        /' "$scratch/out.log" >&2
    status=1
  fi
}
publishes "a new version: both crates, the library first" 0 "termlens termlens-cli" \
  termlens "1.2.1 1.2.2" termlens-cli "1.2.1 1.2.2"
publishes "run again after the library went out" 0 "termlens-cli" \
  termlens "1.2.2 1.2.3" termlens-cli "1.2.2"
publishes "run again after both went out" 0 "" \
  termlens "1.2.2 1.2.3" termlens-cli "1.2.2 1.2.3"
publishes "a version that only begins the same is another one" 0 "termlens termlens-cli" \
  termlens "1.2.3-rc.1 1.2.30" termlens-cli "1.2.3-rc.1"
publishes "an index that does not answer" 0 "termlens termlens-cli"
publishes "a library that is refused, and no command without it" 1 "termlens" \
  termlens "1.2.2" termlens-cli "1.2.2" refused termlens
publishes "a command that is refused" 1 "termlens termlens-cli" \
  termlens "1.2.2" termlens-cli "1.2.2" refused termlens-cli

on_main="$(step_of "Check that the tagged commit is on main")"
git init -q -b main "$scratch/origin"
git -C "$scratch/origin" config user.name "Author"
git -C "$scratch/origin" config user.email "author@example.com"
git -C "$scratch/origin" config commit.gpgsign false
git -C "$scratch/origin" commit -q --allow-empty -m "release"
git -C "$scratch/origin" tag merged
git -C "$scratch/origin" commit -q --allow-empty -m "what came after it"
git -C "$scratch/origin" checkout -q -b branch merged
git -C "$scratch/origin" commit -q --allow-empty -m "not merged"
git -C "$scratch/origin" tag unmerged
git clone -q "$scratch/origin" "$scratch/clone"
# `tagged <label> <exit> <tag>`, in a clone as the checkout action makes it.
tagged() {
  code=0
  (cd "$scratch/clone" \
    && GITHUB_REF_NAME="$3" GITHUB_SHA="$(git rev-parse "$3")" bash -e -c "$on_main") \
    > "$scratch/out.log" 2>&1 || code=$?
  if [ -n "$on_main" ] && [ "$code" -eq "$2" ]; then
    printf '  ok    %-58s exit %s\n' "$1" "$code"
  else
    printf '  FAIL  %-58s exit %s, expected %s\n' "$1" "$code" "$2" >&2
    sed 's/^/        /' "$scratch/out.log" >&2
    status=1
  fi
}
tagged "a tag on a commit of main, which has gone on" 0 merged
tagged "a tag on a commit that was not merged" 1 unmerged

if [ "$status" -eq 0 ]; then
  echo "release notes selftest: every section carries the links it uses, a candidate is a pre-release, a publish that stopped goes on, and only main is published"
fi
exit "$status"
