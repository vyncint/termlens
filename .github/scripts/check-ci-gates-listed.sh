#!/usr/bin/env bash
# Every gate CI runs must appear in CONTRIBUTING.md §1's "run these before
# pushing" block, with the toolchain and flags CI gives it, and every gate
# §1 lists must be one CI runs (#858). The paragraph under that block
# promises the workflow is the source of truth when the two disagree; this
# is what makes the promise hold. It also holds §7's "Required checks" list
# to the jobs `required-green` needs, which drifted twice with nothing
# comparing them (#509, #861), and those to the jobs ci.yml has (#946). And a
# gate has to be able to fail: none has `continue-on-error` or `if: false`.
# Usage: check-ci-gates-listed.sh [ci.yml] [CONTRIBUTING.md]
set -euo pipefail

ci="${1:-.github/workflows/ci.yml}"
doc="${2:-CONTRIBUTING.md}"

# A gate is a single-line command starting with `cargo`, `.github/scripts/`
# or `tools/`: the shape a contributor can type, and the one §1 lists. Every
# other `run:` is job plumbing (the msrv assertion, the zizmor retry,
# required-green's jq), and plumbing is named below, by step name, rather
# than recognised by shape. This used to read only lines spelled
# `- run: cargo …`, so a gate under a `- name:`, in quotes or in a folded
# `run: >-` block was invisible to it and passed unlisted (#657). Now every
# `run:` is read, and one that is neither a gate nor on this list fails.
plumbing=(
  "Read MSRV from Cargo.toml"
  "Assert the MSRV toolchain is the one in use"
  "Read the breaking label as it is now"
  "Note when the tests begin"
  "The tests have left the home folder alone"
  "Audit .github at pedantic level"
  "Install xterm"
  "Fetch the tag of this version"
  "Verify every needed job succeeded"
)

# One record per `run:` key, separated by \037 (a tab is IFS whitespace, so
# an empty name between two would vanish): kind (line or block), the step's
# name (empty when it has none), the line number, for a single-line value
# the command with YAML's quoting and folding undone, and then the step's
# RUSTUP_TOOLCHAIN, RUSTFLAGS and RUSTDOCFLAGS, from its own `env:` or the
# nearest enclosing one (the job's, the workflow's). A step's keys can come
# in any order, so a step is printed once it ends, when its name and env are
# known. This is a reader for the YAML this repository writes, not a YAML
# parser: flow mappings and anchors are not steps here.
records="$(awk '
  function indent(s) { match(s, /^ */); return RLENGTH }
  # The value of env var `v` the step keyed at `k` sees: its own, or the
  # nearest enclosing mapping'"'"'s.
  function envof(k, v,   j) {
    for (j = k; j >= 0; j--) if ((j, v) in env) return env[j, v]
    return ""
  }
  function flush(k) {
    if (has_run[k]) printf "%s\037%s\037%d\037%s\037%s\037%s\037%s\n", kind[k], name[k], line[k], value[k],
      envof(k, "RUSTUP_TOOLCHAIN"), envof(k, "RUSTFLAGS"), envof(k, "RUSTDOCFLAGS")
    has_run[k] = 0; name[k] = ""
  }
  # A mapping that ended takes its env with it.
  function drop_env(deeper_than,   key, parts) {
    for (key in env) {
      split(key, parts, SUBSEP)
      if (parts[1] + 0 > deeper_than) delete env[key]
    }
  }
  function unquote(v,   q) {
    q = substr(v, 1, 1)
    if ((q == "\"" || q == "\047") && substr(v, length(v), 1) == q) {
      v = substr(v, 2, length(v) - 2)
      if (q == "\"") gsub(/\\"/, "\"", v); else gsub(/\047\047/, "\047", v)
    }
    return v
  }
  # A plain scalar ends at " #"; a quoted one does not.
  function decomment(v) {
    if (v !~ /^["\047]/) sub(/[ \t]+#.*$/, "", v)
    return v
  }
  {
    raw = $0
    ind = indent(raw)
    blank = (raw ~ /^[ \t]*$/ || raw ~ /^[ \t]*#/)
  }
  # The continuation of a block scalar, or of a plain or quoted scalar that
  # spans lines: anything indented past the key it belongs to.
  cont_k >= 0 && (blank || ind > cont_k) {
    if (!blank && kind[cont_k] == "line") {
      v = raw; sub(/^ +/, "", v)
      value[cont_k] = value[cont_k] (value[cont_k] == "" ? "" : " ") v
    }
    next
  }
  cont_k >= 0 {
    if (kind[cont_k] == "line") value[cont_k] = unquote(decomment(value[cont_k]))
    cont_k = -1
  }
  blank { next }
  {
    # A line less indented than a pending step ends it.
    for (j in has_run) if (has_run[j] && ind < j + 0) flush(j)
    drop_env(ind)
  }
  # An entry of an `env:` mapping: NAME: value.
  env_k >= 0 && ind > env_k {
    v = substr(raw, ind + 1)
    if (match(v, /^[A-Za-z_][A-Za-z0-9_]*:/)) {
      key = substr(v, 1, RLENGTH - 1)
      v = substr(v, RLENGTH + 1); sub(/^[ \t]+/, "", v)
      env[env_k, key] = unquote(decomment(v))
    }
    next
  }
  { env_k = -1 }
  match(raw, /^ *- /) {
    k = RLENGTH
    flush(k)
    drop_env(k - 1)
    rest = substr(raw, k + 1)
  }
  !match(raw, /^ *- /) { k = ind; rest = substr(raw, ind + 1) }
  rest ~ /^env:[ \t]*(#.*)?$/ {
    env_k = k
    next
  }
  rest ~ /^name:/ {
    v = rest; sub(/^name:[ \t]*/, "", v)
    name[k] = unquote(decomment(v))
    next
  }
  rest ~ /^run:([ \t]|$)/ {
    v = rest; sub(/^run:[ \t]*/, "", v)
    has_run[k] = 1; line[k] = NR
    if (v ~ /^[|>][-+0-9]*[ \t]*(#.*)?$/) {
      kind[k] = "block"; value[k] = ""
    } else {
      kind[k] = "line"; value[k] = v
    }
    cont_k = k
    next
  }
  END {
    if (cont_k >= 0 && kind[cont_k] == "line") value[cont_k] = unquote(decomment(value[cont_k]))
    for (j in has_run) flush(j)
  }
' cont_k=-1 env_k=-1 "$ci")"

is_plumbing() {
  local p
  for p in "${plumbing[@]}"; do
    [ "$1" = "$p" ] && return 0
  done
  return 1
}

# CI's msrv job sets RUSTUP_TOOLCHAIN from Cargo.toml's rust-version; §1
# writes that toolchain out, as `cargo +1.85 …`.
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
msrv="$(sed -n 's/^rust-version *= *"\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"

status=0
ci_cmds=""
while IFS=$'\037' read -r kind name lineno cmd toolchain rustflags rustdocflags; do
  [ -z "$kind" ] && continue
  if [ -n "$name" ] && is_plumbing "$name"; then
    continue
  fi
  where="$ci:$lineno${name:+ (step \"$name\")}"
  if [ "$kind" = block ]; then
    echo "::error::$where runs a multi-line block. A gate is one line that CONTRIBUTING.md §1 can list; plumbing is named in the plumbing list in $(basename "$0")"
    status=1
    continue
  fi
  cmd="$(sed -E 's/[[:space:]]+/ /g; s/^ //; s/ $//' <<<"$cmd")"
  # What CI gives a cargo step is part of its gate, so §1 must say it too
  # (#858): `RUSTDOCFLAGS='-D warnings'` is what makes the docs job fail on
  # a broken intra-doc link, and the toolchain is what makes the msrv job a
  # check of the MSRV. Both used to be stripped from §1 before comparing,
  # so §1 could drop either and tools/preflight.sh then ran a weaker gate.
  # RUSTDOCFLAGS is written only where rustdoc runs (`cargo doc`,
  # `cargo rustdoc`, `cargo test`'s doctests), since the docs job's env
  # reaches its script steps too, where it changes nothing.
  case "$cmd" in
    "cargo "*)
      case "$toolchain" in
        "") ;;
        '${{ steps.msrv.outputs.msrv }}')
          cmd="cargo +$msrv ${cmd#cargo }" ;;
        *'${{'*)
          echo "::error::$where runs under RUSTUP_TOOLCHAIN=$toolchain, which $(basename "$0") cannot resolve to the toolchain CONTRIBUTING.md §1 must name"
          status=1 ;;
        *)
          cmd="cargo +$toolchain ${cmd#cargo }" ;;
      esac
      sub="${cmd#cargo }"
      case "$sub" in +*) sub="${sub#* }" ;; esac
      case "$sub" in
        doc | "doc "* | rustdoc | "rustdoc "* | test | "test "*)
          [ -n "$rustdocflags" ] && cmd="RUSTDOCFLAGS='$rustdocflags' $cmd" ;;
      esac
      [ -n "$rustflags" ] && cmd="RUSTFLAGS='$rustflags' $cmd"
      ;;
  esac
  case "$cmd" in
    "cargo "* | "RUSTFLAGS="* | "RUSTDOCFLAGS="* | .github/scripts/* | tools/*)
      ci_cmds="$ci_cmds$cmd"$'\n' ;;
    *)
      echo "::error::$where runs \`$cmd\`, which is neither a gate (cargo …, .github/scripts/…, tools/…) nor a step in the plumbing list in $(basename "$0")"
      status=1 ;;
  esac
done <<<"$records"

cargo_count="$(grep -Ec "^(RUST[A-Z]*FLAGS='[^']*' )*cargo " <<<"$ci_cmds" || true)"
script_count="$(grep -Ec '^(\.github/scripts/|tools/)' <<<"$ci_cmds" || true)"

# CONTRIBUTING §1: the shared extraction in extract-gates.sh (#368), as
# written. The CI side above carries the step's toolchain and flags, so the
# two compare whole (#858).
doc_cmds="$("$(dirname "${BASH_SOURCE[0]}")/extract-gates.sh" "$doc")"

while IFS= read -r cmd; do
  [ -z "$cmd" ] && continue
  if ! grep -Fxq -- "$cmd" <<<"$doc_cmds"; then
    echo "::error::CI runs \`$cmd\` but CONTRIBUTING.md §1 does not list it"
    status=1
  fi
done <<<"$ci_cmds"

# …and the other way: a gate §1 lists must be one CI runs, or §1 and
# tools/preflight.sh keep a gate CI dropped (#858). §1's setup lines are
# not gates; tools/preflight.sh skips the same ones. Two gates run in CI
# other than as a step of their own, and each is held to what runs it: the
# deny job uses cargo-deny's action, and the zizmor job runs zizmor inside
# its retry function, so that line must appear in ci.yml as written.
ci_code="$(grep -v '^[[:space:]]*#' "$ci")"
while IFS= read -r cmd; do
  [ -z "$cmd" ] && continue
  case "$cmd" in
    "git clone "* | "cd "* | "cargo install "* | "cargo insta "*) continue ;;
  esac
  grep -Fxq -- "$cmd" <<<"$ci_cmds" && continue
  case "$cmd" in
    "cargo deny check")
      grep -Fq 'uses: EmbarkStudios/cargo-deny-action@' <<<"$ci_code" && continue ;;
    "pipx run zizmor"*)
      grep -Fq -- "$cmd" <<<"$ci_code" && continue ;;
  esac
  echo "::error::CONTRIBUTING.md §1 lists \`$cmd\` but CI does not run it, or runs it with another toolchain or flags"
  status=1
done <<<"$doc_cmds"

# A step or a job with one of these is green whatever its gate says.
while IFS= read -r line; do
  [ -z "$line" ] && continue
  echo "::error::$ci has \`$(sed -E 's/^[[:space:]-]+//' <<<"$line")\`, so a gate there can fail and the pull request still merges"
  status=1
done <<<"$(grep -E '^[[:space:]-]*(continue-on-error:|if:[[:space:]]*["'\'']?(false|\$\{\{[[:space:]]*false[[:space:]]*\}\})["'\'']?[[:space:]]*(#.*)?$)' <<<"$ci_code" || true)"
# And the one check that the ruleset asks for runs in every case. Without this
# it is skipped when a job has failed, and GitHub takes a skipped check for a
# passed one.
always="$(awk '
  /^  required-green:/ { inside = 1; next }
  inside && /^  [^ ]/ { exit }
  inside && /^    if:[ \t]*always\(\)[ \t]*$/ { print; exit }
' <<<"$ci_code")"
if [ -z "$always" ]; then
  echo "::error::$ci has no \`if: always()\` under the required-green job, so it is skipped when a job has failed, and a skipped check lets the pull request merge"
  status=1
fi

# zizmor is pinned in the workflow; the doc must name the same pin.
pin="$(grep -o 'zizmor==[0-9.]*' "$ci" | head -1 || true)"
if [ -n "$pin" ] && ! grep -Fq -- "$pin" "$doc"; then
  echo "::error::CI pins \`$pin\` but CONTRIBUTING.md names a different zizmor, or none"
  status=1
fi

# CONTRIBUTING §7: the jobs named in the "Required checks" item, from its
# first line up to `commit-policy`, must be exactly the jobs
# `required-green` needs. `required-green` itself and `commit-policy`, which
# lives in its own workflow, are named there but are not in `needs:`.
needs="$(awk '
  /^  required-green:/ { inside = 1; next }
  inside && /^  [^ ]/ { exit }
  inside && /^    needs:/ {
    v = $0; sub(/^    needs:[ \t]*\[/, "", v); sub(/\].*$/, "", v)
    n = split(v, a, /[ \t]*,[ \t]*/)
    for (i = 1; i <= n; i++) if (a[i] != "") print a[i]
    exit
  }
' "$ci" | sort -u)"
# Every job but `required-green` itself: a key at the first level under
# `jobs:`. The ruleset on main asks for `required-green` alone, so a job it
# does not need can fail on a pull request that still merges (#946).
jobs="$(awk '
  /^[^ #]/ { inside = /^jobs:/; next }
  inside && /^  [^ #]/ {
    v = $0; sub(/^  /, "", v); sub(/:.*$/, "", v); gsub(/["\047]/, "", v)
    if (v != "required-green") print v
  }
' "$ci" | sort -u)"
listed="$(awk '
  /^- Required checks:/ { inside = 1 }
  inside && /commit-policy/ { sub(/commit-policy.*/, "commit-policy`"); print; exit }
  inside { print }
' "$doc" | grep -o '`[^`]*`' | tr -d '`' | grep -Ev '^(required-green|commit-policy)$' | sort -u || true)"
if [ -z "$needs" ]; then
  echo "::error::$ci has no \`needs:\` list under the required-green job"
  status=1
elif [ -z "$listed" ]; then
  echo "::error::CONTRIBUTING.md §7 has no \"- Required checks:\" item naming the jobs required-green needs"
  status=1
else
  while IFS= read -r job; do
    echo "::error::$ci has the job \`$job\`, which required-green does not need, so it can fail on a pull request that still merges"
    status=1
  done < <(comm -23 <(printf '%s\n' "$jobs") <(printf '%s\n' "$needs"))
  while IFS= read -r job; do
    echo "::error::required-green needs \`$job\` but CONTRIBUTING.md §7's Required checks does not name it"
    status=1
  done < <(comm -23 <(printf '%s\n' "$needs") <(printf '%s\n' "$listed"))
  while IFS= read -r job; do
    echo "::error::CONTRIBUTING.md §7's Required checks names \`$job\`, which required-green does not need"
    status=1
  done < <(comm -13 <(printf '%s\n' "$needs") <(printf '%s\n' "$listed"))
fi

if [ "$status" -eq 0 ]; then
  echo "every CI gate is listed in CONTRIBUTING.md §1 ($cargo_count cargo commands, $script_count script gates, $pin)" \
    "and §7 names the $(grep -c . <<<"$needs") jobs required-green needs, which are all there are"
fi
exit "$status"
