#!/usr/bin/env bash
# The `report` action is pinned by tag in three hand-maintained files, and
# the workspace version is a fourth copy of the same number. Three releases
# bumped two of the three and missed the action's own README (#386); this
# makes the pin checked rather than maintained, in the shape
# `check-candidate-statement.sh` already uses for the other promise made in
# more than one place.
#
# The three files are checked as a set rather than one by one: a listed file
# with no pin at all fails the same way a stale one does, so a copy that
# quietly disappeared is caught, and the file list is a single place to add
# the next one to.
#
# The action installs the version of the command that it was released with,
# and that default in action.yml is one more copy of the number. So a file
# named `*.yml` is held to `default: "X.Y.Z"` under `cli-version:` (#1010).
#
# The `conpty` action is pinned the same way, and a file that pins it is
# given as `conpty:FILE` (#978). It comes with 0.12.0, and until that release
# is made its pin is ahead of the workspace version.
#
# `REPORT_PIN_VERSION` overrides the workspace version, for the selftest
# only (`tools/report-pin-gate-selftest/`); CI never sets it.
#
# Usage: check-report-pin.sh [[conpty:]file ...]
#        (default: the files that carry the pins, and action.yml)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

version="${REPORT_PIN_VERSION:-$(sed -n 's/^version *= *"\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)}"
if [ -z "$version" ]; then
  echo "::error::Cargo.toml has no workspace version"
  exit 1
fi

files=("$@")
if [ "${#files[@]}" -eq 0 ]; then
  files=(README.md .github/actions/report/README.md skills/termlens/SKILL.md
    .github/actions/report/action.yml
    conpty:README.md conpty:.github/actions/conpty/README.md
    conpty:skills/termlens/SKILL.md)
fi

# Whether release $1 comes before release $2.
before() {
  local first
  read -r first <<<"$(printf '%s\n%s\n' "$1" "$2" | sort -t. -k1,1n -k2,2n -k3,3n)"
  [ "$1" != "$2" ] && [ "$first" = "$1" ]
}

status=0
refs=0
for file in "${files[@]}"; do
  action=report
  want=$version
  case "$file" in
    conpty:*)
      action=conpty
      file=${file#conpty:}
      if before "$version" 0.12.0; then want=0.12.0; fi ;;
  esac
  if [ ! -f "$file" ]; then
    echo "::error::\"$file\" is not a file"
    status=1
    continue
  fi
  case "$file" in
    *.yml)
      # The input's own `default:`: the first after it, before the next input.
      default="$(awk '
        /^  cli-version:/ { on = 1; next }
        on && /^  [^ ]/ { exit }
        on && /^    default:/ { gsub(/^    default: *"?|"? *$/, ""); print; exit }
      ' "$file")"
      refs=$((refs + 1))
      if [ "$default" != "$version" ]; then
        echo "::error::$file installs termlens-cli \`${default:-no version}\` by default but the workspace version is $version"
        status=1
      fi
      continue ;;
  esac
  found=0
  while IFS= read -r ref; do
    [ -z "$ref" ] && continue
    found=$((found + 1))
    refs=$((refs + 1))
    if [ "$ref" != "$action@v$want" ]; then
      echo "::error::$file pins \`$ref\` and not \`$action@v$want\`, and the workspace version is $version"
      status=1
    fi
  done <<<"$(grep -oE "actions/$action@v[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?" "$file" \
    | sed 's|^actions/||' | sort -u || true)"
  if [ "$found" -eq 0 ]; then
    echo "::error::$file carries no \`actions/$action@vX.Y.Z\` pin"
    status=1
  fi
done

if [ "$status" -eq 0 ]; then
  echo "action pins: $refs ref(s) across ${#files[@]} file(s), every one as the workspace version $version has it"
fi
exit "$status"
