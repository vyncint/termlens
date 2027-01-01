#!/usr/bin/env bash
# Proves that `tools/skill.sh --check` can fail, before it is trusted to pass
# (#1029). Each fault is made in a copy of the files that it reads.
#
# Usage: tools/skill-selftest/run.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch" || true' EXIT
skill="$scratch/skills/termlens"
status=0
count=0

fresh() {
  rm -rf "$scratch/tools" "$scratch/docs" "$scratch/skills" "$scratch/crates"
  mkdir -p "$scratch/tools" "$scratch/docs" "$scratch/crates/termlens"
  cp "$root/tools/skill.sh" "$scratch/tools/"
  cp "$root"/docs/*.md "$scratch/docs/"
  cp -R "$root/skills" "$scratch/skills"
  cp -R "$root/crates/termlens/src" "$scratch/crates/termlens/src"
}

# `expect <exit status> <text in the output> <label>`, after `fresh` and a fault.
expect() {
  local got=0
  count=$((count + 1))
  "$scratch/tools/skill.sh" --check > "$scratch/out.log" 2>&1 || got=$?
  if [ "$got" -eq "$1" ] && grep -F -e "$2" "$scratch/out.log" > /dev/null; then
    printf '  ok    %s\n' "$3"
  else
    printf '  FAIL  %s: exit %s, expected %s and "%s"\n' "$3" "$got" "$1" "$2" >&2
    sed 's/^/        /' "$scratch/out.log" >&2
    status=1
  fi
}

fresh
expect 0 "copies as they should be" "the repository's own skill passes"

echo "One more line." >> "$scratch/docs/COOKBOOK.md"
expect 1 "cookbook.md is not a copy of docs/COOKBOOK.md" "a page that has changed fails"
"$scratch/tools/skill.sh" > /dev/null
expect 0 "copies as they should be" "and passes once the copy is made again"
if ! cmp -s "$root/skills/termlens/references/cheatsheet.md" "$skill/references/cheatsheet.md"; then
  echo "  FAIL  making the copies again has changed another one" >&2
  status=1
fi

fresh
rm "$skill/references/cheatsheet.md"
expect 1 "cheatsheet.md is not a copy of" "a copy that is missing fails"

fresh
echo "# More" > "$skill/references/more.md"
expect 1 "does not link references/more.md" "a page that SKILL.md does not name fails"

fresh
for n in $(seq 400); do echo "Rule $n."; done >> "$skill/SKILL.md"
expect 1 "move what not every task needs" "a SKILL.md with too many lines fails"

fresh
printf '%16000s\n' x >> "$skill/SKILL.md"
expect 1 "move what not every task needs" "a SKILL.md with too many characters fails"

fresh
sed 's/`cursor_shape()`/the shape/' "$root/skills/termlens/references/api.md" > "$skill/references/api.md"
expect 1 "api.md does not name Screen::cursor_shape" "a method that api.md leaves out fails"

fresh
: > "$scratch/crates/termlens/src/screen.rs"
expect 1 "this check reads the source wrongly" "a source it cannot read fails"

if [ "$status" -eq 0 ]; then
  echo "skill selftest: $count expectation(s), the check fails when it should"
fi
exit "$status"
