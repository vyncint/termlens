#!/usr/bin/env bash
# The pages for docs.rs have what somebody needs who writes a test (#1026).
# Reads what `cargo doc --no-deps --all-features` has written:
#
# - Every method of Terminal, TerminalBuilder and Screen has an example, or a
#   link named "an example" to a method that has one.
# - These three pages show their methods in groups with a heading, and the
#   first ones are those that a newcomer needs.
# - No text names an issue by its number, or a document without a link to it:
#   nobody who reads a page on docs.rs can look at either.
# - A method says that it needs Microsoft's newer console on Windows, or on
#   Windows Server 2022 alone, if the table in docs/LIMITATIONS.md says so, and
#   no other method does.
#
# usage: .github/scripts/check-reference.sh [DIRECTORY OF THE PAGES [LIMITATIONS.md]]
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
if [ $# -gt 0 ]; then
  pages="$1"
else
  # Where `cargo doc` writes: a variable or a configuration of Cargo can name
  # another folder than `target`.
  target="$(cargo metadata --no-deps --format-version 1 --manifest-path "$root/Cargo.toml" |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
  pages="$target/doc/termlens"
fi

python3 - "$pages" "${2:-$root/docs/LIMITATIONS.md}" <<'PY'
import os
import re
import sys
from html.parser import HTMLParser

pages, limitations = sys.argv[1:]
# The page of a type, and the methods that come first on it.
GROUPED = {
    "struct.Terminal.html": ["builder", "wait_until"],
    "struct.TerminalBuilder.html": ["spawn"],
    "struct.Screen.html": ["contains", "find"],
}
NUMBER = re.compile(r"(?<![\w&/])#\d{2,}\b")
NEWER = "needs Microsoft's newer console"
OLDER = " on Windows Server 2022"
DOCUMENT = re.compile(r"\b(?:docs/[\w-]+\.md|[A-Z][A-Z-]{3,}\.md)|§ ?\d")


class Page(HTMLParser):
    """The texts of one page, each with what it is about."""

    def __init__(self, path):
        super().__init__()
        self.about, self.own, self.texts, self.methods = "the page", True, [], []
        self.open = self.link = self.code = 0
        with open(path, encoding="utf-8") as file:
            self.feed(file.read())

    def handle_starttag(self, tag, attributes):
        attributes = dict(attributes)
        name = attributes.get("id") or ""
        classes = (attributes.get("class") or "").split()
        if name in ("trait-implementations", "synthetic-implementations", "blanket-implementations"):
            self.own = False
        elif not self.open and re.match(r"(?:ty)?method\.|impl-|variant\.|structfield\.", name):
            self.about = name
            if self.own and name.startswith("method."):
                self.methods.append(name[7:])
        if self.open:
            self.open += tag == "div"
            text = self.texts[-1]
            text["headings"] += tag in ("h2", "h3", "h4", "h5", "h6")
            if tag == "a":
                self.link += 1
                text["links"].append([attributes.get("href") or "", ""])
            if tag == "pre":
                self.code += 1
                text["examples"] += "rust" in classes
        elif tag == "div" and "docblock" in classes:
            self.open = 1
            self.texts.append({"about": self.about, "own": self.own, "plain": "", "words": "", "links": [], "examples": 0, "headings": 0})

    def handle_endtag(self, tag):
        if self.open:
            self.open -= tag == "div"
            self.link -= tag == "a" and self.link > 0
            self.code -= tag == "pre" and self.code > 0

    def handle_data(self, data):
        if self.open and not self.code:
            self.texts[-1]["words"] += data
        if self.open and self.link:
            self.texts[-1]["links"][-1][1] += data
        elif self.open and not self.code:
            self.texts[-1]["plain"] += data


faults, read = [], {}


def page(name):
    if name not in read:
        path = os.path.join(pages, name)
        read[name] = Page(path) if os.path.isfile(path) else None
    return read[name]


def own(name, about):
    found = page(name)
    return next((t for t in found.texts if t["own"] and t["about"] == about), None) if found else None


# The rows of the table: some methods, whether they work with the console that
# Windows has, and with the newer one. Here each that needs the newer one has
# where it does: everywhere, or with the console of Windows Server 2022.
needs = {}
with open(limitations, encoding="utf-8") as file:
    part = re.search(r"^## Windows$.*?^#", file.read(), re.M | re.S)
for methods, windows, newer in re.findall(r"^\| (`[^|]+) \| ([^|]*) \| ([^|]*) \|$", part[0] if part else "", re.M):
    where = "" if windows == "no" else OLDER if "not" + OLDER in windows else None
    if where is not None and newer == "yes":
        needs.update((name, where) for name in re.findall(r"`(\w+)`", methods))
if not needs:
    sys.exit(f"::error::{limitations} has no table under \"## Windows\" of what needs the newer console")



def told(where):
    return "nothing of the newer console" if where is None else f"that it {NEWER}{where}"


count = examples = 0
said = {}
for name, first in GROUPED.items():
    found = page(name)
    if not found or not found.methods:
        sys.exit(f"::error::{pages}/{name} has no methods: build it with `cargo doc --no-deps --all-features`. "
                 "If it is there, rustdoc writes its pages differently now, and this check has to follow")
    if found.methods[: len(first)] != first:
        faults.append(f"{name}: the first methods are {found.methods[:len(first)]}, and a newcomer needs {first}")
    for text in found.texts:
        if text["own"] and text["about"].startswith("impl-") and not text["headings"]:
            faults.append(f"{name}: a group of methods has no heading")
    for method in found.methods:
        count += 1
        text = own(name, f"method.{method}")
        words = " ".join(text["words"].replace("\u2019", "'").split()) if text else ""
        says = next((where for where in (OLDER, "") if f"{NEWER}{where}." in words), None)
        if says is not None:
            said[method] = says
        if says != needs.get(method):
            faults.append(f"{name}: `{method}` says {told(says)}, and the table in LIMITATIONS says {told(needs.get(method))}")
        if text and text["examples"]:
            examples += 1
            continue
        targets = [href for href, words in text["links"] if words == "an example"] if text else []
        if not targets:
            faults.append(f"{name}: `{method}` has no example, and no link named \"an example\"")
        for href in targets:
            file, _, about = href.partition("#")
            there = own(file or name, about)
            if not there or not there["examples"]:
                faults.append(f"{name}: `{method}` has a link to an example at {href}, and there is none")

faults += [f"`{method}` is in the table of LIMITATIONS and on none of these pages" for method in sorted(needs.keys() - said.keys())
           if not any(method in page(name).methods for name in GROUPED)]
texts = 0
for folder, _, files in os.walk(pages):
    for file in sorted(files):
        name = os.path.relpath(os.path.join(folder, file), pages)
        if not file.endswith(".html") or not (found := page(name)):
            continue
        for text in found.texts:
            texts += 1
            for what, pattern in (("an issue by its number", NUMBER), ("a document without a link", DOCUMENT)):
                for match in pattern.finditer(text["plain"]):
                    faults.append(f"{name}, {text['about']}: names {what}: {match[0]}")

for fault in faults:
    print(f"::error::{fault}")
if faults:
    sys.exit(1)
print(f"reference: {count} methods in groups, {examples} with an example of their own and the others with a link to one; "
      f"{len(said)} need the newer console on Windows, {list(said.values()).count(OLDER)} of them on Windows Server 2022 alone; "
      f"{texts} texts")
PY
