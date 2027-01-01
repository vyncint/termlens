#!/usr/bin/env bash
# check-contents.sh — a reader finds the right document, and the right place
# in it (#1031).
#
#   - Every page in docs/ is linked from the index there, docs/README.md.
#   - A document of more than 150 lines begins with its contents: before the
#     first `##` heading there is a link to each of them. Two are left out:
#     the changelog, whose headings are the releases, and the skill's
#     SKILL.md, which an agent reads as a whole.
#   - A link to a heading, on the same page or on another one in this
#     repository, names a heading that is there. GitHub shows the top of the
#     page for one that is not, and says nothing.
#
# Whether the linked files exist is for check-readme-links.sh to say.
#
# Usage: check-contents.sh [folder]   (default: this repository)
set -euo pipefail

python3 - "${1:-$(dirname "${BASH_SOURCE[0]}")/../..}" <<'PY'
import glob, os, re, sys

os.chdir(sys.argv[1])
LONG = 150
NO_CONTENTS = {"CHANGELOG.md", "skills/termlens/SKILL.md"}


def files(*patterns):
    return [path for pattern in patterns for path in sorted(glob.glob(pattern, recursive=True))]


DOCUMENTS = files(
    "*.md", "docs/*.md", "crates/*/README.md", "crates/*/src/**/*.md", "skills/*/SKILL.md",
    "skills/*/references/*.md", ".github/*.md", ".github/actions/*/README.md",
)
# The pages on docs.rs link the documents by their full address.
SOURCES = files("crates/*/src/**/*.rs")
ADDRESS = re.compile(r"https://github\.com/vyncint/termlens/blob/[^/\s]+/([^\s#)>\"]+)(#[^\s)>\"]+)?$")
LINK = re.compile(r"\]\(\s*<?([^)\s>]+)|^ {0,3}\[[^\]^][^\]]*\]:\s*<?([^\s>]+)|(?:href|src)=[\"']([^\"']+)", re.M)


def read(path):
    with open(path, encoding="utf-8") as file:
        return file.read()


def without_code(text):
    """The text with every line of a code block emptied, so lines keep their number."""
    lines, fence = [], None
    for line in text.split("\n"):
        mark = re.match(r"[ \t>]*(`{3,}|~{3,})(.*)", line)
        if fence:
            if mark and mark[1].startswith(fence) and not mark[2].strip():
                fence = None
            lines.append("")
        elif mark and not (mark[1][0] == "`" and "`" in mark[2]):
            fence = mark[1]
            lines.append("")
        else:
            lines.append(line)
    return "\n".join(lines)


def heading_id(heading):
    """The name GitHub gives to a heading."""
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", heading.rstrip("# "))
    text = re.sub(r"(?<!\w)(\*\*|\*|__|_)(?=\S)(.+?)(?<=\S)\1(?!\w)", r"\2", text)
    return re.sub(r"[^\w\- ]", "", text.strip().lower()).replace(" ", "-")


def headings(text, level=None):
    marks = "#" * level if level else "#{1,6}"
    return re.findall(rf"^ {{0,3}}{marks} +(.+?) *$", text, re.M)


names = {}


def names_in(path):
    """Every name that a link can give to a place in this document."""
    if path not in names:
        text, seen, found = without_code(read(path)), {}, set()
        for heading in headings(text):
            name = heading_id(heading)
            found.add(f"{name}-{seen[name]}" if name in seen else name)
            seen[name] = seen.get(name, 0) + 1
        names[path] = found | set(re.findall(r"<a (?:id|name)=\"([^\"]+)\"", text))
    return names[path]


faults, links, long = [], 0, 0


def fault(path, line, message):
    faults.append(f"::error file={path},line={line}::{path}:{line}: {message}")


for path in DOCUMENTS + SOURCES:
    text = read(path)
    if path in DOCUMENTS:
        text = without_code(text)
    for match in LINK.finditer(text):
        target = next(filter(None, match.groups()))
        whole = ADDRESS.match(target)
        if whole:
            page, place = whole[1], whole[2]
        elif "://" in target or path in SOURCES:
            continue
        else:
            page, _, place = target.partition("#")
            page = os.path.normpath(os.path.join(os.path.dirname(path), page)) if page else path
        place = (place or "").lstrip("#")
        if not place or not page.endswith(".md") or not os.path.exists(page):
            continue
        links += 1
        if place not in names_in(page):
            line = text.count("\n", 0, match.start()) + 1
            fault(path, line, f"{page} has no heading that GitHub names #{place}")

for path in DOCUMENTS:
    text = read(path)
    if text.count("\n") <= LONG or path in NO_CONTENTS:
        continue
    long += 1
    text = without_code(text)
    first = re.search(r"^## ", text, re.M)
    start = text[: first.start()] if first else text
    contents = [(f"(#{heading_id(heading)})", heading) for heading in headings(text, 2)]
    if any(f"]{place}" not in start for place, _ in contents):
        line = " · ".join(f"[{heading}]{place}" for place, heading in contents)
        fault(path, 1, f"more than {LONG} lines, and it does not begin with all its contents: {line}")

index = read("docs/README.md")
pages = [os.path.basename(path) for path in files("docs/*.md") if path != "docs/README.md"]
for page in pages:
    if f"]({page})" not in index and f"]({page}#" not in index:
        fault("docs/README.md", 1, f"does not link {page}")

if faults:
    print("\n".join(faults))
    sys.exit(1)
print(
    f"contents: {len(pages)} pages in the index, {long} long documents begin with their contents, "
    f"{links} links to a heading lead to one"
)
PY
