#!/usr/bin/env bash
# The documents that users read stay readable (#1032): no sentence of more than
# 45 words, no paragraph or list item of more than 120.
#
# The documents grew with every fix, each one adding an exact clause, until
# LIMITATIONS.md had a sentence of 243 words that nobody had written on
# purpose. The rules for writing are in CONTRIBUTING.md §9, and its first one
# is "25 words or fewer, as a rule". The limits here are far above it. They
# catch what nobody can read and leave style to the writer.
#
# What counts is running text. Code blocks, tables, headings, HTML, comments
# and the front matter of a skill are left out. A code span is one word,
# however much is in it, and so is a path. A link is the words it shows. A
# sentence ends at a full stop, a question mark or an exclamation mark; a
# colon or a semicolon does not end one.
#
# A new document for users joins the list below. The ones that are missing
# wait for the change that rewrites them.
#
# Usage: check-prose.sh [file ...]   (default: the list below)
set -euo pipefail

sentence=45
paragraph=120

if [ $# -eq 0 ]; then
  cd "$(dirname "${BASH_SOURCE[0]}")/../.."
  set -- README.md SECURITY.md crates/termlens-cli/README.md .github/actions/report/README.md \
    .github/actions/conpty/README.md docs/README.md docs/ANY-LANGUAGE.md \
    docs/CHEATSHEET.md docs/COOKBOOK.md docs/SNAPSHOT-FORMAT.md docs/UPGRADING.md \
    docs/WHEN-A-TEST-FAILS.md skills/termlens/SKILL.md \
    skills/termlens/references/{api,review,snapshots-and-ci}.md
fi

SENTENCE=$sentence PARAGRAPH=$paragraph python3 - "$@" <<'PY'
import os, re, sys

SENTENCE, PARAGRAPH = int(os.environ["SENTENCE"]), int(os.environ["PARAGRAPH"])


def blocks(text):
    """Yields (line, text) of each paragraph and list item, line breaks kept."""
    lines = text.split("\n")
    at = 0
    if lines and lines[0].strip() == "---":
        ends = [i for i, l in enumerate(lines[1:], 1) if l.strip() == "---"]
        at = ends[0] + 1 if ends else 0
    fence = None
    comment = False
    block, start = [], 0
    for number in range(at, len(lines) + 1):
        line = re.sub(r"^(?: {0,3}> ?)+", "", lines[number]).strip() if number < len(lines) else ""
        opens = re.match(r"(`{3,}|~{3,})", line)
        if fence:
            if opens and opens.group(1)[0] == fence[0] and len(opens.group(1)) >= len(fence) \
                    and line == opens.group(1):
                fence = None
            line = ""
        elif opens:
            fence, line = opens.group(1), ""
        elif comment or line.startswith("<!--"):
            comment, line = "-->" not in line, ""
        elif re.match(r"#{1,6}(\s|$)|\||</?[A-Za-z]|\[!\[|\[[^\]]+\]:\s", line):
            line = ""
        item = re.match(r"(?:[-*+]|\d+[.)])\s+(.*)", line)
        if block and (item or not line):
            yield start + 1, "\n".join(block)
            block = []
        if line:
            if not block:
                start = number
            block.append(item.group(1) if item else line)


def spoken(text):
    """The words a reader reads: what a link shows, one word for a code span."""
    def keep_breaks(word):
        return lambda m: word + "\n" * m.group(0).count("\n")
    text = re.sub(r"(`+)(?!`).+?(?<!`)\1(?!`)", keep_breaks("Code"), text, flags=re.S)
    text = re.sub(r"!\[[^\]]*\]\([^)]*\)", keep_breaks(""), text)
    text = re.sub(r"\[([^\]]*)\](?:\([^)]*\)|\[[^\]]*\])", r"\1", text)
    text = re.sub(r"</?[A-Za-z][^>]*>", "", text)
    return text.replace("*", "")


def words(text):
    return [w for w in text.split() if re.search(r"\w", w)]


def sentences(text):
    """Yields (offset, sentence)."""
    begin = 0
    for end in re.finditer(r"[.!?][\"”’')]*(?=\s)", text):
        before = text[begin:end.end()]
        if re.search(r"(?:\be\.g|\bi\.e|\bvs|\bcf|\betc)\.$", before) \
                and not re.match(r"\s+[A-Z]", text[end.end():]):
            continue
        yield begin, before
        begin = end.end()
    yield begin, text[begin:]


found = 0
for path in sys.argv[1:]:
    for line, raw in blocks(open(path, encoding="utf-8").read()):
        text = spoken(raw)
        cases = [(len(words(text)), PARAGRAPH, "paragraph", 0, text)]
        cases += [(len(words(s)), SENTENCE, "sentence", at, s) for at, s in sentences(text)]
        for count, limit, what, at, said in cases:
            if count <= limit:
                continue
            found += 1
            at += len(said) - len(said.lstrip())
            print("::error file=%s,line=%d::a %s of %d words, and %d is the limit (CONTRIBUTING.md §9): %s …"
                  % (path, line + text.count("\n", 0, at), what, count, limit, " ".join(words(said)[:8])))
if found:
    sys.exit(1)
print("prose: no sentence above %d words and no paragraph above %d in %d documents"
      % (SENTENCE, PARAGRAPH, len(sys.argv) - 1))
PY
