#!/usr/bin/env bash
# check-no-ai-attribution.sh — reject AI/bot attribution in commits.
#
# Policy (one line): AI assistance is welcome; AI attribution is not. Remove
# the trailer and recommit — you are the author of record.
#
# For every commit in the range this fails on any of:
#   * message (subject + body + trailers, case-insensitive):
#       - Co-authored-by trailers with the name or the address of a tool
#       - "Generated with/by" watermarks: at the start of a line, or naming a
#         tool
#       - the robot emoji watermark
#       - noreply@anthropic.com anywhere
#   * author/committer identity:
#       - the address of a tool, *[bot]@users.noreply.github.com and
#         actions@github.com
#       - a name that is, as a whole, a tool's
#
# A person can be called Claude Martin or Devin Smith, and can work where such
# a tool is made. So a name counts only if all of it is a tool's, and an address
# only if tools sign with it.
#
# One carve-out: a named dependency bot, from the identity rules and from a
# co-author trailer naming itself (which GitHub writes into a squash message).
# The policy exists so that a human is not displaced as the author of record,
# and a dependency bump has no human author to displace — Dependabot is not an
# assistant that helped somebody write something, it is the whole author. The
# message rules still apply to its commits in full, so a bot cannot carry an
# AI co-author trailer or a "Generated with" watermark in past this.
#
# It is a hygiene guard, not a security boundary: anyone can set an author
# email locally. What stops a forged one is that it still has to survive
# review and a merge, which is where attribution is actually judged.
#
# Usage:
#   .github/scripts/check-no-ai-attribution.sh <base>..<head>
#
# Self-test: tools/attribution-gate-selftest/run.sh exercises each failure
# mode and the Dependabot carve-out against a scratch repository (#470).
set -euo pipefail

range="${1:?usage: check-no-ai-attribution.sh <range>}"

POLICY="AI assistance is welcome; AI attribution is not. Remove the trailer and recommit — you are the author of record."

# The names that tools sign with, and their addresses (ERE).
tool_names='claude([ -](code|opus|sonnet|haiku|fable|instant|[0-9]).*)?|anthropic'
tool_names+='|(github )?copilot( .*)?|chatgpt( .*)?|gpt-?[0-9].*|openai|(openai )?codex( .*)?'
tool_names+='|devin( ai)?|cursor( agent)?|aider( \(.*\))?|gemini( (cli|code assist|pro|flash|[0-9]).*)?'
tool_names+='|windsurf|jetbrains ai( .*)?|amazon q( .*)?|sweep( ai)?'
tool_addresses='noreply[@.]anthropic\.com|(codex|noreply)@openai\.com|cursoragent@cursor\.com'
tool_addresses+='|(aider|noreply)@aider\.chat|copilot@users\.noreply\.github\.com'
tool_addresses+='|\[bot\]@users\.noreply\.github\.com'

# Message patterns, matched case-insensitively (ERE).
msg_patterns=(
  "^[[:space:]]*co-authored-by:[[:space:]]*(${tool_names})[[:space:]]*(<|\$)"
  "^[[:space:]]*co-authored-by:.*(${tool_addresses})"
  '^[^[:alnum:]]*generated (with|by)\b'
  'generated (with|by)\b.*\b(claude|anthropic|copilot|chatgpt|openai|devin|aider|codex|gemini|windsurf|an? (ai|llm))\b'
  'noreply[@.]anthropic\.com'
)

# Identity patterns (ERE). Emails are lowercased before matching.
email_pattern="(${tool_addresses})\$|^actions@github\.com\$"
name_pattern="^(${tool_names})\$"

# Automation identities exempt from the *identity* rules above (never from the
# message rules). Anchored at both ends and matched against the whole
# lowercased address: a substring rule here would be a hole a crafted local
# part could walk through. Matched by name rather than by GitHub's numeric user
# id, so the exemption survives an id change; add another bot by naming it.
trusted_bot_emails='^([0-9]+\+)?(dependabot|dependabot-preview)\[bot\]@users\.noreply\.github\.com$'

# The same addresses as they appear inside a trailer. GitHub composes a
# squash-merge message itself and appends a Co-authored-by naming the pull
# request's author — so a Dependabot pull request that passed this check
# lands on main carrying `Co-authored-by: dependabot[bot] <...>`, and such an
# address is in the list above. The very commit the carve-out exists to permit
# would fail, on main, after passing on the branch, and main cannot be
# repaired. Such a trailer is dropped before the message rules are matched;
# every other co-author trailer is matched exactly as before.
trusted_bot_coauthor='^co-authored-by:[[:space:]]*[^<]*<([0-9]+\+)?(dependabot|dependabot-preview)\[bot\]@users\.noreply\.github\.com>[[:space:]]*$'

# Read the range before walking it. A process substitution hides git's exit
# status, so a range git could not resolve — a shallow clone with no base, an
# event whose sha is gone, a typo — used to run the loop over nothing and
# report OK on commits that were never read (termlens#214). Both halves are
# errors: an unresolvable range, and a range with no commits in it.
if ! shas="$(git rev-list "$range")"; then
  echo "::error::check-no-ai-attribution: could not resolve the commit range '${range}' —" \
       "refusing to report a pass on commits that were never read"
  exit 1
fi
if [ -z "$shas" ]; then
  echo "::error::check-no-ai-attribution: the range '${range}' resolved to no commits"
  exit 1
fi

fail=0
count=0
while IFS= read -r sha; do
  count=$((count + 1))
  msg="$(git log -1 --format='%B' "$sha")"
  # Everything except a co-author trailer naming an allowlisted bot.
  msg_scan="$(printf '%s\n' "$msg" | grep -viE "$trusted_bot_coauthor" || true)"

  # A here-string, never a pipe: `grep -q` stops reading at its first match,
  # and the SIGPIPE that gives a pipe's writer is, under pipefail, no match.
  # A trailer at the top of a message over 64 KiB passed that way (#937).
  for pat in "${msg_patterns[@]}"; do
    if grep -Eiq "$pat" <<<"$msg_scan"; then
      echo "::error::Commit ${sha} message matches banned pattern: ${pat}"
      fail=1
    fi
  done
  if grep -Fq '🤖' <<<"$msg_scan"; then
    echo "::error::Commit ${sha} message contains a robot-emoji watermark."
    fail=1
  fi

  for role in author committer; do
    if [ "$role" = author ]; then
      name="$(git log -1 --format='%an' "$sha")"
      email="$(git log -1 --format='%ae' "$sha")"
    else
      name="$(git log -1 --format='%cn' "$sha")"
      email="$(git log -1 --format='%ce' "$sha")"
    fi
    # Skip the identity rules for a named dependency bot in this role. The
    # message rules ran above and applied to this commit like any other.
    lower_email="$(tr '[:upper:]' '[:lower:]' <<<"$email")"
    if grep -Eq "$trusted_bot_emails" <<<"$lower_email"; then
      continue
    fi
    if grep -Eq "$email_pattern" <<<"$lower_email"; then
      echo "::error::Commit ${sha} ${role} email '${email}' is a bot/vendor identity."
      fail=1
    fi
    if grep -Eiq "$name_pattern" <<<"$name"; then
      echo "::error::Commit ${sha} ${role} name '${name}' is the name of a tool. If it is yours, sign with your family name as well."
      fail=1
    fi
  done
done <<<"$shas"

echo "check-no-ai-attribution: inspected ${count} commit(s) in ${range}"
if [ "$fail" -ne 0 ]; then
  echo "::error::${POLICY}"
  exit 1
fi
echo "check-no-ai-attribution: OK"
