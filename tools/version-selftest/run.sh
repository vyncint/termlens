#!/usr/bin/env bash
# Proves that `tools/version.sh --check` can fail, before it is trusted to
# pass (#386, #1010, #1031), and that `tools/version.sh X.Y.Z` leaves nothing
# behind. Each fault is made in a small repository with a release of its own.
#
# Usage: tools/version-selftest/run.sh
set -euo pipefail

# Git gives a hook the folder of its repository, and the commits below would
# land there.
unset $(git rev-parse --local-env-vars)

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch" || true' EXIT
here="$scratch/repository"
status=0
count=0

# A copy of this repository as it is, and then a release of it, whose tag has
# every file but one page and one action, which are newer.
mkdir "$scratch/released"
(cd "$root" && git ls-files -z --cached --others --exclude-standard | tar --null -T - -cf -) |
  tar -xf - -C "$scratch/released"
(
  cd "$scratch/released"
  printf '# Changelog\n\n## [Unreleased]\n\n## [9.8.7]\n\n- A release.\n' > CHANGELOG.md
  tools/version.sh 9.8.7 > /dev/null
  git init -q .
  git add -A
  git -c user.name=selftest -c user.email=selftest@example.invalid -c commit.gpgsign=false \
    commit -q -m "release"
  git tag v9.8.7
  : > docs/NEWER.md
  mkdir .github/actions/newer
  : > .github/actions/newer/action.yml
)

fresh() {
  rm -rf "$here"
  cp -R "$scratch/released" "$here"
}

# `expect <exit status> <text in the output> <label>`, after a fault.
expect() {
  local got=0
  count=$((count + 1))
  "$here/tools/version.sh" --check > "$scratch/out.log" 2>&1 || got=$?
  if [ "$got" -eq "$1" ] && grep -F -e "$2" "$scratch/out.log" > /dev/null; then
    printf '  ok    %s\n' "$3"
  else
    printf '  FAIL  %s: exit %s, expected %s and "%s"\n' "$3" "$got" "$1" "$2" >&2
    sed 's/^/        /' "$scratch/out.log" >&2
    status=1
  fi
}

# `change <file> <sed script>`, and the script has to change something.
change() {
  sed "$2" "$here/$1" > "$scratch/changed"
  if cmp -s "$scratch/changed" "$here/$1"; then
    echo "  FAIL  the selftest itself: \"$2\" changes nothing in $1" >&2
    status=1
  fi
  cp "$scratch/changed" "$here/$1"
}

fresh
expect 0 "copies of 9.8.7" "a new version, set by the tool, passes"

change .github/actions/report/README.md '1,/report@v9.8.7/s/report@v9.8.7/report@v9.8.6/'
expect 1 "says 9.8.6, and the version is 9.8.7" "one old copy among two in a file fails"
"$here/tools/version.sh" > /dev/null
expect 0 "copies of 9.8.7" "and passes once the tool has put it right"

change skills/termlens/references/snapshots-and-ci.md 's/report@v9.8.7/report@main/'
expect 1 "does not say the version any more" "a copy that is gone fails"

fresh
change .github/actions/report/action.yml 's/default: "9.8.7"/default: "9.8.6"/'
expect 1 "says 9.8.6" "an action that installs an older command fails"

fresh
change .github/actions/report/action.yml 's/default: "9.8.7"/default: ""/'
expect 1 "says no version" "an action that installs the newest command fails"

fresh
change crates/termlens-cli/Cargo.toml 's/version = "9.8.7"/version = "9.8.6"/'
expect 1 "crates/termlens-cli/Cargo.toml" "a command that wants an older library fails"

fresh
change README.md 's#blob/v9.8.7/docs/STABILITY.md#blob/main/docs/STABILITY.md#'
expect 1 "name the release" "the address of a released page on main fails"

fresh
echo "[New](https://github.com/vyncint/termlens/blob/main/docs/NEWER.md)" >> "$here/README.md"
expect 0 "copies of 9.8.7" "the address of a page that is newer, on main, passes"
change README.md 's#blob/main/docs/NEWER.md#blob/v9.8.7/docs/NEWER.md#'
expect 1 "is not in v9.8.7, so link it on" "and in a release that does not have it, fails"
"$here/tools/version.sh" > /dev/null
echo "- uses: vyncint/termlens/.github/actions/newer@main" >> "$here/README.md"
expect 0 "copies of 9.8.7" "an action that is newer, on main, passes"
change README.md 's#actions/newer@main#actions/newer@v9.8.7#'
expect 1 "actions/newer is not in v9.8.7" "and in a release that does not have it, fails"
echo "As of 9.8.7, this line is for a person to look at." >> "$here/docs/DESIGN.md"
"$here/tools/version.sh" 9.9.0 > "$scratch/set.log"
expect 0 "copies of 9.9.0" "until the next version names it"
if ! grep -F "As of 9.8.7, this line" "$scratch/set.log" > /dev/null; then
  echo "  FAIL  the tool does not show what else says the old version" >&2
  status=1
fi
for newer in blob/v9.9.0/docs/NEWER.md actions/newer@v9.9.0; do
  if ! grep -F "$newer" "$here/README.md" > /dev/null; then
    echo "  FAIL  a new version does not say $newer" >&2
    status=1
  fi
done

fresh
change .github/actions/conpty/README.md '1,/conpty@v9.8.7/s/conpty@v9.8.7/conpty@main/'
expect 1 "name the release, \`v9.8.7\`" "a released action on main fails"

# A clone without the tag, as forks often are, with work since the release.
fresh
echo "[New](https://github.com/vyncint/termlens/blob/main/docs/NEWER.md)" >> "$here/README.md"
git -C "$here" tag -d v9.8.7 > /dev/null
printf '# Changelog\n\n## [Unreleased]\n\n- A new page.\n\n## [9.8.7]\n\n- A release.\n' > "$here/CHANGELOG.md"
expect 0 "v9.8.7 is not in this clone" "a clone without the tag says what it cannot know"
"$here/tools/version.sh" > "$scratch/set.log"
expect 0 "v9.8.7 is not in this clone" "and the tool changes no address there"
if [ -s "$scratch/set.log" ]; then
  echo "  FAIL  the tool changed something in a clone without the tag:" >&2
  sed 's/^/        /' "$scratch/set.log" >&2
  status=1
fi

# The commit that gets the tag: everything in it belongs to the release.
fresh
echo "[New](https://github.com/vyncint/termlens/blob/main/docs/NEWER.md)" >> "$here/README.md"
git -C "$here" tag -d v9.8.7 > /dev/null
expect 1 "name the release, \`v9.8.7\`" "a release that is being prepared links no page on main"

fresh
change README.md 's#blob/main/SECURITY.md#blob/v9.8.7/SECURITY.md#'
expect 1 "about the project as it is today" "the security policy of an old release fails"

if [ "$status" -eq 0 ]; then
  echo "version selftest: $count expectation(s), the check fails when it should"
fi
exit "$status"
