#!/usr/bin/env bash
# Proves the AI-attribution gate can fail, before it is trusted to pass (#470).
#
# Builds a scratch history in a temporary directory and exercises each pattern
# and failure mode against .github/scripts/check-no-ai-attribution.sh:
#
#   - a clean signed commit passes
#   - an AI co-author trailer fails
#   - a "Generated with" watermark fails
#   - a robot emoji watermark fails
#   - a bot author identity fails
#   - the Dependabot identity carve-out passes
#   - the Dependabot squash-merge Co-authored-by trailer passes
#   - Dependabot carrying a watermark in its message still fails
#   - a person who has a name in common with a tool passes, and so does a
#     message that says what a script generated
#   - a tool that is known by its name alone, or by its address alone, fails
#   - a trailer and an emoji at the top of a message of 136 KB fail (#937)
#   - an unresolvable commit range fails (#214)
#   - an empty commit range fails (#214)
#
# Usage: tools/attribution-gate-selftest/run.sh
set -euo pipefail

# Git gives a hook the folder of its repository, and the commits below would
# land there. And who the caller is must not count.
unset $(git rev-parse --local-env-vars) \
  GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL

cd "$(dirname "${BASH_SOURCE[0]}")"
root="$(cd ../.. && pwd)"
gate="$root/.github/scripts/check-no-ai-attribution.sh"
status=0

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

git init -q -b main "$scratch"
git -C "$scratch" config user.name "Author"
git -C "$scratch" config user.email "author@example.com"
# A signing key in the caller's global config is not what is under test.
git -C "$scratch" config commit.gpgsign false
git -C "$scratch" commit -q --allow-empty -m "initial"

# 1. Clean signed commit
git -C "$scratch" checkout -q -b case-clean main
git -C "$scratch" commit -q --allow-empty -s -m "feat: clean commit"

# 2. AI co-author trailer
git -C "$scratch" checkout -q -b case-ai-coauthor main
git -C "$scratch" commit -q --allow-empty -m "feat: commit with bot trailer" \
  -m "Co-Authored-By: Example Bot <example[bot]@users.noreply.github.com>"

# 3. Generated with watermark
git -C "$scratch" checkout -q -b case-generated-with main
git -C "$scratch" commit -q --allow-empty -m "feat: commit with watermark" \
  -m "Generated with Claude Code"

# 4. Robot emoji watermark
git -C "$scratch" checkout -q -b case-robot-emoji main
git -C "$scratch" commit -q --allow-empty -m "feat: commit with robot 🤖 emoji"

# 5. Bot author identity
git -C "$scratch" checkout -q -b case-bot-identity main
git -C "$scratch" -c user.name="Example Bot" \
  -c user.email="example[bot]@users.noreply.github.com" \
  commit -q --allow-empty -m "feat: bot author identity"

# 6. Dependabot identity carve-out
git -C "$scratch" checkout -q -b case-dependabot-clean main
git -C "$scratch" -c user.name="dependabot[bot]" \
  -c user.email="49699333+dependabot[bot]@users.noreply.github.com" \
  commit -q --allow-empty -m "build(deps): bump x" \
  -m "Signed-off-by: dependabot[bot] <support@github.com>"

# 7. Dependabot squash-merge co-author trailer
git -C "$scratch" checkout -q -b case-dependabot-squash-coauthor main
git -C "$scratch" commit -q --allow-empty -m "build(deps): bump x" \
  -m "Co-authored-by: dependabot[bot] <49699333+dependabot[bot]@users.noreply.github.com>"

# 8. Dependabot with watermark in message
git -C "$scratch" checkout -q -b case-dependabot-watermark main
git -C "$scratch" -c user.name="dependabot[bot]" \
  -c user.email="49699333+dependabot[bot]@users.noreply.github.com" \
  commit -q --allow-empty -m "build(deps): bump x" \
  -m "Generated with SomeBot" \
  -m "Signed-off-by: dependabot[bot] <support@github.com>"

# 9. A banned trailer, and an emoji, at the top of a message longer than a
#    pipe holds. The gate piped the message into a grep that stops at its
#    first match, and under pipefail the SIGPIPE its writer got made that
#    match read as none (#937).
long_message() {
  printf '%s\n' "$@"
  awk 'BEGIN { for (i = 0; i < 1500; i++) printf "%090d\n", i }'
}
git -C "$scratch" checkout -q -b case-long-trailer main
long_message "feat: a squash with a whole changelog in it" "" \
  "Co-Authored-By: Example Bot <example[bot]@users.noreply.github.com>" "" > "$scratch/message"
git -C "$scratch" commit -q --allow-empty -F "$scratch/message"
git -C "$scratch" checkout -q -b case-long-emoji main
long_message "feat: a long message 🤖" "" > "$scratch/message"
git -C "$scratch" commit -q --allow-empty -F "$scratch/message"

# 10. People and tools. `<branch> <name> <address>` makes a commit by them, and
#     `<branch> <text>` one with this at the end of its message.
by() {
  git -C "$scratch" checkout -q -b "$1" main
  git -C "$scratch" -c user.name="$2" -c user.email="$3" commit -q --allow-empty -m "feat: a thing"
}
says() {
  git -C "$scratch" checkout -q -b "$1" main
  git -C "$scratch" commit -q --allow-empty -m "feat: a thing" -m "$2"
}
by person-claude "Claude Martin" claude.martin@example.fr
by person-devin "Devin Smith" devin@example.com
by person-vendor "Jane Doe" jane@openai.com
by tool-name "Claude" someone@example.com
by tool-model "claude-opus-5" someone@example.com
by tool-address "Assistant" noreply@anthropic.com
by tool-agent "Agent" cursoragent@cursor.com
says person-trailer "Co-authored-by: Claude Martin <claude.martin@example.fr>"
says tool-trailer "Co-authored-by: GitHub Copilot <someone@example.com>"
says tool-model-trailer "Co-Authored-By: Claude Sonnet 5 <someone@example.com>"
says tool-trailer-address "Co-authored-by: Assistant <codex@openai.com>"
says script-generated "Four of the pages were generated with tools/skill.sh."
says tool-generated "The tests were generated with Copilot."

# `<label> <expected: zero|nonzero> <range>`
expect() {
  label=$1
  want=$2
  range=$3
  got=0
  (cd "$scratch" && "$gate" "$range") > "$scratch/out.log" 2>&1 || got=$?
  case "$want:$got" in
    zero:0 | nonzero:[1-9]*)
      printf '  ok    %-58s exit %s\n' "$label" "$got" ;;
    *)
      printf '  FAIL  %-58s exit %s, expected %s\n' "$label" "$got" "$want" >&2
      sed 's/^/        /' "$scratch/out.log" >&2
      status=1 ;;
  esac
}

expect "a clean signed commit passes" zero main..case-clean
expect "an AI co-author trailer fails" nonzero main..case-ai-coauthor
expect "a 'Generated with' watermark fails" nonzero main..case-generated-with
expect "a robot emoji watermark fails" nonzero main..case-robot-emoji
expect "a bot author identity fails" nonzero main..case-bot-identity
expect "the Dependabot identity carve-out passes" zero main..case-dependabot-clean
expect "the Dependabot squash co-author trailer passes" zero main..case-dependabot-squash-coauthor
expect "Dependabot with a watermark in message fails" nonzero main..case-dependabot-watermark
expect "a trailer at the top of a 136 KB message fails (#937)" nonzero main..case-long-trailer
expect "an emoji at the top of a 136 KB message fails (#937)" nonzero main..case-long-emoji
expect "a person whose first name is a tool's passes" zero main..person-claude
expect "...and so does another" zero main..person-devin
expect "a person who works where a tool is made passes" zero main..person-vendor
expect "a co-author whose first name is a tool's passes" zero main..person-trailer
expect "a page that a script generated passes" zero main..script-generated
expect "a tool's name alone fails" nonzero main..tool-name
expect "a model's name alone fails" nonzero main..tool-model
expect "a tool's address under another name fails" nonzero main..tool-address
expect "...and so does another" nonzero main..tool-agent
expect "a co-author with a tool's name alone fails" nonzero main..tool-trailer
expect "a co-author with a model's name alone fails" nonzero main..tool-model-trailer
expect "a co-author with a tool's address alone fails" nonzero main..tool-trailer-address
expect "a text that a tool generated fails" nonzero main..tool-generated
expect "an unresolvable range fails (#214)" nonzero main..deadbeefdeadbeefdeadbeefdeadbeefdeadbeef
expect "an empty range fails (#214)" nonzero main..main

if [ "$status" -eq 0 ]; then
  echo "attribution gate selftest: 25 expectation(s), the gate fails when it should"
fi
exit "$status"
