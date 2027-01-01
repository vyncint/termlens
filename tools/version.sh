#!/usr/bin/env bash
# tools/version.sh — the number of the version, and every place that repeats
# it (#1031).
#
# The number stands in Cargo.toml. It is repeated wherever somebody copies a
# line: the `report` action in a workflow, the command that installs the
# agent skill, the dependency in an example. Releases used to miss one of
# them, twice in a row (#386).
#
# It also stands in the addresses of texts that are published: the READMEs
# on crates.io, the pages on docs.rs, the agent skill. They name the documents
# of their own release, not the ones on `main`, which can describe something
# that is not released yet. Two kinds of files are linked on `main`: one that
# the last release did not have, until the next one, and one about the project
# as it is today, such as SECURITY.md. An action in a workflow is named the same
# way: `conpty@main` until a release has it, and the release after that (#978).
#
# Usage: tools/version.sh            put every copy right
#        tools/version.sh X.Y.Z      set a new version, everywhere
#        tools/version.sh --check    change nothing, and name what is wrong
# Exit status: 0 when every copy is right, 1 when --check finds one that is
# not, 2 on misuse.
#
# Whether a release had a file is asked of its tag. The commit that will get
# the tag has nothing under [Unreleased] in the changelog: there every address
# names the release. A clone that simply lacks the tag, as forks often do, has
# entries there, and then an address on `main` is left alone. CI fetches the
# tag, so it has the last word.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "$#:${1:-}" in
  0:) set -- write "" ;;
  1:--check) set -- check "" ;;
  1:[0-9]*.[0-9]*.[0-9]*) set -- write "$1" ;;
  *)
    echo "usage: tools/version.sh [--check | X.Y.Z]" >&2
    exit 2
    ;;
esac

python3 - "$root" "$@" <<'PY'
import glob, os, re, subprocess, sys

root, mode, new = sys.argv[1:]
os.chdir(root)
NUMBER = r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?"
OURS = "github.com/vyncint/termlens"

manifest = open("Cargo.toml", encoding="utf-8").read()
found = re.search(rf'^version = "({NUMBER})"$', manifest, re.M)
if not found:
    sys.exit("::error::Cargo.toml has no workspace version")
version = new or found[1]
series = ".".join(version.split(".")[:2])


def files(*patterns):
    return [path for pattern in patterns for path in sorted(glob.glob(pattern, recursive=True))]


PAGES = files("skills/termlens/SKILL.md", "skills/termlens/references/*.md")
# What is wrong if a file has none: it is there for somebody to copy.
COPIES = [
    (["Cargo.toml"], rf'^version = "({NUMBER})"$', version),
    (["crates/termlens-cli/Cargo.toml"], rf'^termlens = \{{ version = "({NUMBER})"', version),
    (["README.md", ".github/actions/report/README.md", "skills/termlens/references/snapshots-and-ci.md"],
     rf"vyncint/termlens/\.github/actions/report@v({NUMBER})", version),
    # The `default:` of this input, and not of a later one.
    ([".github/actions/report/action.yml"],
     rf'^  cli-version:\n(?:    .*\n)*?    default: "?([^"\n]*)"?$', version),
    (["README.md"], rf"{OURS}/archive/refs/tags/v({NUMBER})\.tar\.gz", version),
    (["README.md"], rf" termlens-({NUMBER})/skills/termlens$", version),
    (["skills/termlens/SKILL.md"], rf"^Written against \*\*termlens ({NUMBER})\*\*", version),
    ([".github/ISSUE_TEMPLATE/bug_report.yml"], rf'placeholder: "({NUMBER}) \(or git SHA\)"', version),
    (["skills/termlens/SKILL.md"], r'^termlens = "([\d.]+)"$', series),
]
# An address of a file here, in a text that is published.
PUBLISHED = files("README.md", "crates/*/README.md", "crates/*/src/**/*.md", "crates/*/src/**/*.rs") + PAGES
ADDRESS = (
    rf"https://(?:{OURS}/(?:blob|tree)|raw\.githubusercontent\.com/vyncint/termlens)"
    r"/([^/\s)\"]+)/([^\s)\"#?<>]*)"
)
# An action of this repository, as a workflow names it.
ACTION = r"vyncint/termlens/(\.github/actions/[\w-]+)@([\w.-]+)"


def git(*command):
    return subprocess.run(["git", *command], capture_output=True).returncode == 0


# About the project as it is today, and not about one release. Who reads the
# page of an old release needs the newest of these.
TODAY = re.compile(
    r"(CONTRIBUTING|SECURITY|MAINTAINERS|CODE_OF_CONDUCT|AGENTS|docs/UPGRADING)\.md|\.github/workflows/.*"
)

tag = f"refs/tags/v{version}"
tagged = git("rev-parse", "--verify", "--quiet", f"{tag}^{{commit}}")
unreleased = re.search(r"^## \[Unreleased\]\s*?\n(.*?)(?=^## \[|\Z)", open("CHANGELOG.md", encoding="utf-8").read(), re.M | re.S)
preparing = bool(new) or not (unreleased and unreleased[1].strip())
# Nobody here can say which files the release had.
unknown = not tagged and not preparing


def reference(path, now):
    """What an address of `path` names: the release, if it has the file."""
    path = path.rstrip("/.,")
    if TODAY.fullmatch(path) or (unknown and now == "main"):
        return "main"
    had = not tagged or git("cat-file", "-e", f"{tag}:{path}")
    return f"v{version}" if had else "main"


texts, faults, places, addresses = {}, [], 0, 0


def text(path):
    if path not in texts:
        texts[path] = open(path, encoding="utf-8").read()
    return texts[path]


def put(path, pattern, group, right, wrong):
    """Every match in `path`: its `group` becomes `right(match)`."""
    def one(match):
        value = right(match)
        if match[group] != value:
            line = match.string.count("\n", 0, match.start(group)) + 1
            faults.append(f"::error file={path},line={line}::{path}:{line}: {wrong(match, value)}")
        start, end = match.start(group) - match.start(), match.end(group) - match.start()
        return match[0][:start] + value + match[0][end:]
    texts[path], count = re.subn(pattern, one, text(path), flags=re.M)
    return count


for paths, pattern, value in COPIES:
    for path in paths:
        if path == "Cargo.toml":
            # Only the first: a dependency's table can have a `version` too.
            head, number, rest = text(path).partition(found[0])
            texts[path] = head + f'version = "{value}"' + rest
            count = 1
        else:
            count = put(path, pattern, 1, lambda _: value,
                        lambda match, value: f"says {match[1] or 'no version'}, and the version is {value}")
        places += count
        if count == 0:
            faults.append(f"::error file={path}::{path} does not say the version any more where it did")
            if mode == "write":
                print(faults[-1], file=sys.stderr)
                sys.exit(1)


def wrong(path, now, value):
    if TODAY.fullmatch(path):
        return f"{path} is about the project as it is today: link it on `main`"
    if value == "main":
        return f"{path} is not in v{version}, so link it on `main` until the next release"
    return f"`{now}` in the address of {path}: name the release, `{value}`"


for path in PUBLISHED:
    addresses += put(path, ADDRESS, 1, lambda match: reference(match[2], match[1]),
                     lambda match, value: wrong(match[2], match[1], value))
for path in PUBLISHED + files(".github/actions/*/README.md"):
    addresses += put(path, ACTION, 2, lambda match: reference(match[1], match[2]),
                     lambda match, value: wrong(match[1], match[2], value))

if mode == "check":
    if faults:
        print("\n".join(faults))
        print("`tools/version.sh` puts them right.")
        sys.exit(1)
    print(f"version: {places} copies of {version}, and {addresses} addresses that name it or are newer")
    if unknown:
        print(f"v{version} is not in this clone, so nobody looked whether the addresses on `main` belong there")
else:
    for path, content in texts.items():
        if open(path, encoding="utf-8").read() != content:
            with open(path, "w", encoding="utf-8") as file:
                file.write(content)
            print(path)
    if new and new != found[1]:
        # Not copies, and perhaps as right as before: for a person to look at.
        others = files("*.md", "docs/*.md", "skills/**/*.md", ".github/**/*.yml", ".github/**/*.md", "crates/*/*.toml")
        for path in others:
            for number, line in enumerate(text(path).splitlines(), 1):
                if path != "CHANGELOG.md" and re.search(rf"(?<![\d.]){re.escape(found[1])}(?![\d.]*\d)", line):
                    print(f"still says {found[1]}: {path}:{number}: {line.strip()[:90]}")
PY
