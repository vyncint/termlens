#!/usr/bin/env bash
# check-reference.sh on small pages as rustdoc writes them: methods with an
# example or a link to one pass, and it fails a method without, a link to a
# method that has none, a group without a heading, another first method, an
# issue's number, a document without a link, a method that says something else
# of Windows than the table in LIMITATIONS, and pages that it cannot read.
set -euo pipefail

gate="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/.github/scripts/check-reference.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

method() { printf '<section id="method.%s" class="method"></section><div class="docblock">%s</div>\n' "$1" "$2"; }
group() { printf '<section id="impl-%s" class="impl"></section><div class="docblock">%s</div>\n' "$1" "$2"; }
example='<p>Text.</p><div class="example-wrap"><pre class="rust">code</pre></div>'
newer='<p><strong>Windows:</strong> needs <a href="x">Microsoft’s
newer console</a>.</p>'
older='<p><strong>Windows:</strong> needs <a href="x">Microsoft’s
newer console</a> on Windows Server 2022.</p>'
limits="$work/LIMITATIONS.md"

fresh() {
  {
    group Terminal '<h3 id="start">Start</h3>'
    method builder "$example"
    group Terminal-1 '<h3 id="wait">Wait</h3><p>An introduction.</p>'
    method wait_until "$example"
    method wait_until_for 'See <a href="#method.wait_until">an example</a>.'
    printf '<h2 id="trait-implementations">Traits</h2><section id="method.drop"></section><div class="docblock">Ends it.</div>\n'
  } >"$work/struct.Terminal.html"
  {
    group TerminalBuilder '<h3 id="start">Start</h3>'
    method spawn "$example"
  } >"$work/struct.TerminalBuilder.html"
  {
    group Screen '<h3 id="find">Find</h3>'
    method contains "$example"
    method find "$example"
    method clicked 'As <a href="struct.Terminal.html#method.wait_until">an example</a> shows.'
    method graphics "$example$newer"
    method mouse_mode "$example$older"
  } >"$work/struct.Screen.html"
  printf '%s\n' '## Windows' '' '| Function | Own | Newer |' '|---|---|---|' \
    '| all others | yes | yes |' '| `graphics` | no | yes |' \
    '| `mouse_mode` | yes, but [not on Windows Server 2022](#x) | yes |' '| `signal` | no | no |' '' '## Next' >"$limits"
  printf '<div class="docblock">What a test returns. This is no issue: <pre>#1234</pre></div>\n' >"$work/type.Result.html"
}

expect() {
  local want="$1" says="$2" got=pass
  "$gate" "$work" "$limits" >"$work/out" 2>&1 || got=fail
  if [ "$got" != "$want" ] || ! grep -qF -- "$says" "$work/out"; then
    echo "::error::expected $want with: $says"
    echo "got $got:"
    cat "$work/out"
    exit 1
  fi
}

fresh
expect pass "9 methods in groups, 7 with an example of their own"
expect pass "2 need the newer console on Windows, 1 of them on Windows Server 2022 alone"
method resize 'Another size.' >>"$work/struct.Screen.html"
expect fail '`resize` has no example, and no link named "an example"'
fresh
method resize 'See <a href="#method.clicked">an example</a>.' >>"$work/struct.Screen.html"
expect fail '`resize` has a link to an example at #method.clicked, and there is none'
fresh
group Screen-1 '<p>Without a heading.</p>' >>"$work/struct.Screen.html"
expect fail "a group of methods has no heading"
fresh
method find "$example" >"$work/struct.Screen.html"
expect fail "the first methods are ['find'], and a newcomer needs ['contains', 'find']"
fresh
printf '<div class="docblock">It once failed (#854).</div>' >"$work/enum.Error.html"
expect fail "enum.Error.html, the page: names an issue by its number: #854"
fresh
printf '<div class="docblock">See docs/DESIGN.md, and §2 of it.</div>' >"$work/enum.Error.html"
expect fail "names a document without a link: docs/DESIGN.md"
fresh
printf '<div class="docblock">See <a href="https://example.com/DESIGN.md">docs/DESIGN.md</a>.</div>' >"$work/enum.Error.html"
expect pass "with a link to one"
fresh
method pictures "$example$newer" >>"$work/struct.Screen.html"
expect fail '`pictures` says that it needs Microsoft'"'"'s newer console, and the table in LIMITATIONS says nothing of the newer console'
fresh
method title "$example" >>"$work/struct.Screen.html"
sed 's/`graphics`/`graphics`, `title`/' "$limits" >"$work/more.md" && mv "$work/more.md" "$limits"
expect fail '`title` says nothing of the newer console, and the table in LIMITATIONS says that it needs Microsoft'"'"'s newer console'
fresh
method click "$example$newer" >>"$work/struct.Screen.html"
sed 's/`mouse_mode`/`mouse_mode`, `click`/' "$limits" >"$work/more.md" && mv "$work/more.md" "$limits"
expect fail 'console, and the table in LIMITATIONS says that it needs Microsoft'"'"'s newer console on Windows Server 2022'
fresh
sed 's/`graphics`/`graphics`, `gone`/' "$limits" >"$work/more.md" && mv "$work/more.md" "$limits"
expect fail '`gone` is in the table of LIMITATIONS and on none of these pages'
printf '## Windows\n\n## Next\n' >"$limits"
expect fail 'has no table under "## Windows"'
fresh
printf '<html></html>' >"$work/struct.Screen.html"
expect fail "has no methods"
rm "$work/struct.Screen.html"
expect fail "has no methods"

echo "reference gate selftest: 16 cases as expected"
