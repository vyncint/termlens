#!/usr/bin/env bash
# tools/skill.sh — write the pages of the agent skill that are also pages for
# people, and check the skill as a whole (#1029).
#
# An agent reads the skill from the user's home folder, far from docs/. So
# four pages from there are copied into skills/termlens/references, word for
# word. Only the addresses of their links change.
#
# What it checks:
#   - SKILL.md is short. All of it is read for every task, and published
#     advice is below 500 lines and 5,000 tokens. Counted here are
#     characters: four of them are about one token.
#   - SKILL.md names every page in references/.
#   - references/api.md names every public method that a test can call on a
#     Terminal, its builder or a Screen.
#
# Usage: tools/skill.sh [--check]
#   --check   write nothing, and fail if a copy is not what would be written
# Exit status: 0 when all is as it should be, 1 when not, 2 on misuse.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "$#:${1:-}" in
  0:) mode=write ;;
  1:--check) mode=check ;;
  *)
    echo "usage: tools/skill.sh [--check]" >&2
    exit 2
    ;;
esac

MODE=$mode python3 - "$root" <<'PY'
import os, re, sys

root = sys.argv[1]
check = os.environ["MODE"] == "check"
SKILL = "skills/termlens"
COPIES = {
    "docs/ANY-LANGUAGE.md": "any-language.md",
    "docs/CHEATSHEET.md": "cheatsheet.md",
    "docs/COOKBOOK.md": "cookbook.md",
    "docs/WHEN-A-TEST-FAILS.md": "when-a-test-fails.md",
}
PUBLISHED = "https://github.com/vyncint/termlens/blob/main/"
# Which release an address names is for tools/version.sh to say.
REFERENCE = re.compile(r"(github\.com/vyncint/termlens/blob/)([^/\s]+)/([^)\s]+)")
LINES, CHARACTERS = 300, 16_000

faults = []


def read(path):
    with open(os.path.join(root, path), encoding="utf-8") as file:
        return file.read()


def address(page, link):
    """Where a link of `page` leads from the copy of it."""
    if "://" in link or link.startswith("#"):
        return link
    path, _, place = link.partition("#")
    path = os.path.normpath(os.path.join(os.path.dirname(page), path))
    path = COPIES.get(path, PUBLISHED + path)
    return f"{path}#{place}" if place else path


for page, name in COPIES.items():
    path = f"{SKILL}/references/{name}"
    title, _, rest = read(page).partition("\n")
    rest = re.sub(r"\]\(([^)\s]+)\)", lambda m: f"]({address(page, m[1])})", rest)
    note = f"<!-- A copy of {page}, made by tools/skill.sh: change it there. -->"
    copy = f"{title}\n\n{note}\n{rest}"
    old = read(path) if os.path.exists(os.path.join(root, path)) else ""
    named = {place: release for _, release, place in REFERENCE.findall(old)}
    copy = REFERENCE.sub(lambda m: f"{m[1]}{named.get(m[3], m[2])}/{m[3]}", copy)
    if not check:
        with open(os.path.join(root, path), "w", encoding="utf-8") as file:
            file.write(copy)
    elif old != copy:
        faults.append(f"{path} is not a copy of {page}: run tools/skill.sh")

core = read(f"{SKILL}/SKILL.md")
lines, characters = core.count("\n"), len(core)
if lines > LINES or characters > CHARACTERS:
    faults.append(
        f"{SKILL}/SKILL.md has {lines} lines and {characters} characters, more than "
        f"{LINES} and {CHARACTERS}: move what not every task needs to references/"
    )
for name in sorted(os.listdir(os.path.join(root, SKILL, "references"))):
    if f"(references/{name})" not in core:
        faults.append(f"{SKILL}/SKILL.md does not link references/{name}")

api = read(f"{SKILL}/references/api.md")
named = set(re.findall(r"\w+", " ".join(re.findall(r"`[^`\n]+`", api))))
methods = 0
for source in ("terminal.rs", "screen.rs", "screen/diff.rs", "screen/parse.rs", "screen/render.rs"):
    owner = None
    code = read(f"crates/termlens/src/{source}").split("\n#[cfg(test)]\nmod ")[0]
    for impl, method in re.findall(r"^impl(?:<[^>]*>)? (\w+).*\{$|^    pub (?:const )?fn (\w+)", code, re.M):
        owner = impl or owner
        if not method or owner not in ("Terminal", "TerminalBuilder", "Screen"):
            continue
        methods += 1
        # A twin with a time of its own is named once, for all of them.
        if re.sub(r"_for$", "", method) not in named | {"builder"}:
            faults.append(f"{SKILL}/references/api.md does not name {owner}::{method}")
if methods < 80:
    faults.append(f"only {methods} public methods found: this check reads the source wrongly")

for fault in faults:
    print(f"::error::{fault}")
if faults:
    sys.exit(1)
print(
    f"skill: {len(COPIES)} copies as they should be, SKILL.md has {lines} lines and "
    f"{characters} characters, api.md names all {methods} methods"
)
PY
