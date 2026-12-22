#!/usr/bin/env bash
# The library must build with every one of its direct dependencies at the
# lowest version its manifest allows (#923).
#
# Cargo keeps what a project's lock file has, so a requirement promises that
# the version it names works. `vt100 = "0.18"` promised that of 0.18.0, which
# lacks what termlens uses: a project that had it locked and added termlens
# for its tests got errors from inside a dependency. CI builds with the
# versions in Cargo.lock and install.yml with the newest ones, so neither
# could see it.
#
# This is that project: a crate that pins each direct dependency to its
# lowest version, turns every feature of the library on and takes the other
# versions from Cargo.lock, so that a release on crates.io cannot turn this
# red. Dev-dependencies are left out, since no consumer builds them.
#
# All of them are pinned at once, so a requirement below what another
# dependency asks for (vt100 wants unicode-width 0.2.2) does not resolve.
# Raise it to that: no consumer can have a lower one, and until it is raised
# nothing here is tested.
#
# Usage: check-minimal-versions.sh [workspace root]
set -euo pipefail

root="${1:-$(dirname "${BASH_SOURCE[0]}")/../..}"
root="$(cd "$root" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

cargo metadata --manifest-path "$root/Cargo.toml" --no-deps --format-version 1 > "$tmp/metadata.json"
mkdir -p "$tmp/consumer/src"
if [ -f "$root/Cargo.lock" ]; then
  cp "$root/Cargo.lock" "$tmp/consumer/Cargo.lock"
fi

pins="$(python3 - "$tmp/metadata.json" "$tmp/consumer" <<'PY'
import json, os, re, sys

metadata, consumer = sys.argv[1:]
packages = json.load(open(metadata, encoding="utf-8"))["packages"]
package = next(p for p in packages if p["name"] == "termlens")
pins = {}
for dep in package["dependencies"]:
    if dep["kind"] == "dev":
        continue
    # "1.2" is the caret requirement ^1.2, and its lowest version 1.2.0.
    req = re.fullmatch(r"[\^~=]?(\d+)(?:\.(\d+))?(?:\.(\d+))?", dep["req"])
    if req is None:
        sys.exit('::error::%s asks for %s "%s", whose lowest version this script cannot tell'
                 % (package["name"], dep["name"], dep["req"]))
    # One may be declared for more than one target. Cargo resolves for all of
    # them at once, so the highest of those versions is the lowest there is.
    version = tuple(int(part or 0) for part in req.groups())
    pins[dep["name"]] = max(version, pins.get(dep["name"], version))
pins = [(name, "%d.%d.%d" % version) for name, version in pins.items()]
with open(consumer + "/Cargo.toml", "w", encoding="utf-8") as out:
    out.write('[package]\nname = "consumer"\nversion = "0.0.0"\nedition = "2021"\npublish = false\n')
    out.write("\n[dependencies]\ntermlens = { path = %s, features = %s }\n" % (
        json.dumps(os.path.dirname(package["manifest_path"])), json.dumps(sorted(package["features"]))))
    # No default features, so that a pin turns nothing on that termlens
    # does not ask for itself.
    for name, version in pins:
        out.write('%s = { version = "=%s", default-features = false }\n' % (name, version))
    out.write("\n[workspace]\n")
# Used, or cargo warns about each.
with open(consumer + "/src/lib.rs", "w", encoding="utf-8") as out:
    for name in ["termlens"] + [name for name, _ in pins]:
        out.write("use %s as _;\n" % name.replace("-", "_"))
print(", ".join("%s %s" % pin for pin in pins))
PY
)"

echo "termlens with every feature on, and each direct dependency at its lowest: $pins"
if ! CARGO_TARGET_DIR="$tmp/target" cargo check --quiet --manifest-path "$tmp/consumer/Cargo.toml"; then
  echo "::error::termlens does not build with these versions, which its manifest allows: raise the requirement in Cargo.toml to the first version that works, or to the one another dependency asks for"
  exit 1
fi
echo "minimal versions: it builds"
