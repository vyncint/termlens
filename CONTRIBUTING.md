# Contributing to termlens

Thanks for your interest! This document covers everything you need to get a
change from your editor into `main`.

> **These four projects share one contributor pattern** — the same commit
> rules, the same DCO, the same AI policy, the same CI and release shape:
> [termlens](https://github.com/vyncint/termlens),
> [mossaic](https://github.com/vyncint/mossaic),
> [launchbound](https://github.com/vyncint/launchbound),
> [reconverge](https://github.com/vyncint/reconverge). Learn it once.

On this page:
[Where to start](#where-to-start) · [1. Dev setup](#1-dev-setup) ·
[2. Project layout](#2-project-layout) ·
[3. Testing policy](#3-testing-policy) ·
[4. Commit conventions](#4-commit-conventions) ·
[5. Sign-off (DCO)](#5-developer-certificate-of-origin-dco) ·
[6. AI tooling policy](#6-ai-tooling-policy) · [7. PR flow](#7-pr-flow) ·
[8. Release process](#8-release-process) ·
[9. Documents that everybody can read](#9-documents-that-everybody-can-read)

## Where to start

- New here? The [`good first issue`](https://github.com/vyncint/termlens/labels/good%20first%20issue)
  label collects work sized for a first patch: one file, no architecture
  decisions.
- Open a draft PR early — it is the cheapest way to confirm direction before
  you write much.
- Two things trip people up here: commits need `git commit -s` for the
  [DCO](#5-developer-certificate-of-origin-dco), and snapshot updates are
  reviewed with `cargo insta review`, never blind-accepted.

## 1. Dev setup

```sh
git clone https://github.com/vyncint/termlens
cd termlens
cargo test --workspace --all-features   # the whole suite: unit + integration + doctests, `decode` included
```

`--all-features` matters: `decode` is off by default, and without it the
`decode` tests never build. That is the `test` job. CI gates on more than
the test job, and every gate is reproducible locally — run these before
pushing and nothing in CI should surprise you.
[`tools/preflight.sh`](tools/preflight.sh) runs the whole list below in order
and prints one line per gate; `--fast` narrows it to fmt, clippy and the test
suite. A gate whose optional tooling is not installed — `cargo-deny`,
`cargo-semver-checks`, `pipx`, `xterm` with `Xvfb`, the 1.85 toolchain, the
Windows or illumos target, Microsoft's newer console — is skipped by name rather
than failed.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p termlens --all-targets --no-default-features -- -D warnings                    # the library alone: --workspace would unify the CLI's `serde` in
cargo clippy -p termlens --all-targets --no-default-features --features decode -- -D warnings
cargo clippy --workspace --all-targets -- -D warnings    # default features: what `cargo add termlens --dev` gives you
.github/scripts/check-feature-isolation.sh              # the minimal library tree really is minimal
.github/scripts/check-minimal-versions.sh               # the library builds with each direct dependency at the lowest version its manifest allows
.github/scripts/check-beside-ratatui.sh                 # the library can be added to a project with ratatui 0.28, 0.29 or 0.30, and a test there passes
.github/scripts/check-ci-gates-listed.sh                  # every single-line CI gate is documented here
cargo test -p termlens --no-default-features
cargo test -p termlens --no-default-features --features decode
cargo test -p termlens --no-default-features --features regex
cargo test -p termlens --no-default-features --features serde
cargo test --workspace                                   # default features
RUSTFLAGS='--cfg newer_conpty' cargo test --workspace --all-features   # on Windows, with Microsoft's newer console on PATH (§3)
cargo build -p termlens-cli                              # then the CLI's documented exit codes:
.github/scripts/check-cli-contract.sh target/debug/termlens
.github/scripts/check-readme-links.sh *.md docs/*.md crates/*/README.md crates/*/src/*/README.md skills/*/SKILL.md skills/*/references/*.md .github/PULL_REQUEST_TEMPLATE.md .github/actions/*/README.md tools/*/README.md   # every in-repo link target exists, resolved against the linking file's directory; the packaged READMEs and the pull-request template may not use relative ones
.github/scripts/check-emit-steps.sh                      # the emit fixture documents exactly the steps it implements
.github/scripts/check-grep-pipes.sh                      # no script pipes into `grep -q` under pipefail, which can read a match as no match
.github/scripts/check-prose.sh                           # the documents for users have no sentence above 45 words and no paragraph above 120 (§9)
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps
RUSTDOCFLAGS='-D warnings' cargo doc --no-deps --all-features
.github/scripts/check-reference.sh                       # the pages that this wrote have an example for every method, and no issue number that nobody can look up there (§9)
.github/scripts/check-candidate-statement.sh              # README, CHANGELOG and STABILITY state the candidate in the same words
tools/version.sh --check                                  # the version is the same wherever a reader copies it, and the published texts link the documents of their own release; without --check it puts them right
.github/scripts/check-contents.sh                         # every page is in docs/README.md, a long one begins with its contents, and a link to a heading leads to one
.github/scripts/check-package-contents.sh                 # neither published crate ships its tests/, which cannot pass outside the workspace, and both ship LICENSE-MIT and LICENSE-APACHE, the library the licence of `vt100` too
.github/scripts/check-packages-build.sh                   # both crates build from what crates.io gets, the command against the library beside it
.github/scripts/check-unsafe-blocks.sh                    # SECURITY.md's audited unsafe block count matches the codebase, and there is no other unsafe code
.github/scripts/check-skill-snippets.sh                   # every Rust block in the agent skill, README.md and the pages for users still compiles
.github/scripts/check-quick-start.sh                      # the README's Quick start, followed from an empty folder: red, accepted, green, red again
.github/scripts/check-any-language.sh                     # docs/ANY-LANGUAGE.md, followed: its steps pass, then see a change
tools/pictures.sh --check                                 # the pictures in docs/images are what the programs draw; without --check it draws them again
tools/skill.sh --check                                    # the agent skill: its copies of docs/ are up to date, SKILL.md is short, api.md names every method; without --check it makes the copies again
cargo deny check                          # cargo install cargo-deny
pipx run zizmor==1.29.0 --persona=pedantic .github/   # workflow and action audit; needs GH_TOKEN for the online checks
cargo +1.85 check --workspace --exclude ratatui-app --exclude cookbook --locked --all-targets    # the MSRV: `rust-version` in Cargo.toml (the two ratatui fixtures need 1.88)
cargo +1.85 check -p termlens --all-features --all-targets --locked           # …and every optional feature at the same floor
cargo +1.85 check -p termlens --no-default-features --all-targets --locked
cargo clippy --workspace --all-targets --all-features --target x86_64-pc-windows-msvc -- -D warnings   # the Windows build, from any host: `rustup target add x86_64-pc-windows-msvc` once
cargo clippy --workspace --all-targets --all-features --target x86_64-unknown-illumos -- -D warnings   # …and illumos (#748), likewise: `rustup target add x86_64-unknown-illumos` once
tools/semver-gate-selftest/run.sh                       # the semver gate can fail (cargo install cargo-semver-checks)…
tools/link-gate-selftest/run.sh                         # …and so can the link gate, with no extra tooling
tools/version-selftest/run.sh                           # …and the check of the version fails an old copy, one that is gone, and the address of a released page on `main`
tools/contents-gate-selftest/run.sh                     # …and the contents gate fails a page that the index leaves out, and a link to a heading that is gone
tools/candidate-gate-selftest/run.sh                    # …and the candidate gate fails another word, number or link, and lets the README name its own release
tools/attribution-gate-selftest/run.sh                  # …and the AI-attribution gate, likewise
tools/dco-gate-selftest/run.sh                          # …and the DCO gate, its one-commit squash exemption included
tools/preflight-selftest/run.sh                         # …and the runner accounts for each gate it runs, failures included
tools/report-action-selftest/run.sh                     # …and the report action writes its summary past a directory it cannot read, a fence, a newline or CR in a name, a relative artifact directory, screens past 1 MiB, or a pair it cannot read
tools/gates-listed-selftest/run.sh                      # …and the gates-listed gate, named, quoted and folded gates included
tools/snippet-gate-selftest/run.sh                      # …and the snippet gate reads indented, tilde-fenced and variant-tagged Rust blocks
tools/quick-start-gate-selftest/run.sh                  # …and the quick-start gate takes the blocks a reader takes, and fails a page that is wrong
tools/release-notes-selftest/run.sh                     # …and the release notes begin with a short part and carry the link definitions their section uses, a breaking change has its table in docs/UPGRADING.md, and a candidate becomes a pre-release
tools/unsafe-gate-selftest/run.sh                       # …and the unsafe gate counts two blocks on one line, and fails an `unsafe impl`
tools/minimal-versions-selftest/run.sh                  # …and the minimal-versions gate fails a requirement that is too low
tools/beside-ratatui-selftest/run.sh                    # …and the beside-ratatui gate fails a library that ratatui 0.29 does not fit beside
tools/packages-build-selftest/run.sh                    # …and the check that both packages build takes the archives of this run, and fails one that lacks a file
tools/grep-pipes-gate-selftest/run.sh                   # …and the grep-pipes gate finds such a pipe, broken over two lines too
tools/xterm-compare-selftest/run.sh                     # …and the comparison with xterm fails a difference, an entry that is not true, and a missing xterm
tools/xterm-compare/run.sh                              # a real xterm shows what termlens shows, but for the differences that are known (apt-get install xterm xvfb xauth)
tools/reference-gate-selftest/run.sh                    # …and the reference gate fails a method without an example, and an issue number
tools/prose-gate-selftest/run.sh                        # …and the prose gate counts as a reader does, and fails one word past each limit
tools/skill-selftest/run.sh                             # …and the check of the agent skill fails an old copy, a long SKILL.md and a method left out
.github/scripts/check-semver.sh 0.11.16                 # …and the public API is compatible with the last published release
```

The list is written out here rather than left as a pointer because a first
PR that fails on `cargo fmt` after following the setup to the letter is an
avoidable bad first experience. If it ever disagrees with
[`.github/workflows/ci.yml`](.github/workflows/ci.yml), the workflow is the
source of truth and this list is the bug.

The `gates-listed` CI job (`.github/scripts/check-ci-gates-listed.sh`) fails
when the two disagree. It compares each line whole, with the toolchain and
the flags CI gives the step, and both ways: a
gate CI runs that is missing here fails it, and so does a gate listed here
that CI no longer runs. The same job holds §7's list
of required checks to the jobs `required-green` needs, and those to every
job there is.

The integration tests spawn real PTYs and small fixture apps from
`fixtures/`; there is nothing to install beyond a Rust toolchain
(`rust-toolchain.toml` pins stable). Snapshot tests use
[insta](https://insta.rs) — when a snapshot changes:

```sh
cargo install cargo-insta     # once
cargo insta review            # inspect and accept/reject each diff
```

## 2. Project layout

- `crates/termlens/` — the published library (PTY spawn → VT emulation →
  `Screen` snapshots → wait engine).
- `crates/termlens-cli/` — the `termlens` command (`inspect`, `diff`,
  `render`), published as `termlens-cli`; its tests drive it through a PTY
  with the library.
- `.github/actions/report/` — the composite action that renders failing
  screens into a pull request's step summary; this repository's `test` job
  runs it with `if: failure()`.
- `.github/actions/conpty/` — the composite action that puts Microsoft's
  newer Windows console on PATH, checked against its hash (#978).
- `fixtures/` — deterministic terminal apps the integration suite drives;
  workspace members, never published. Two of them are ratatui applications
  and carry their own tests. `fixtures/ratatui-app` compares the same `draw`
  through the PTY and through `TestBackend`, cell by cell.
  `fixtures/cookbook` is the `myapp` of [docs/COOKBOOK.md](docs/COOKBOOK.md):
  each recipe on that page is a file in its `tests/recipes/`, word for word.
  Change the file first, then copy it into the page. The pictures in
  `docs/images` show the same program, and `tools/pictures.sh` draws them.
- `docs/README.md` — the index of all documents, for users and for
  contributors. A new page joins it.
- `docs/DESIGN.md` — the architecture in four layers and the semantics of the
  waits. **Read this before touching `wait.rs`, `stillness.rs`, `intake.rs`,
  `output.rs`, `console.rs`, `terminal.rs`, or the emulator.**
- `docs/SNAPSHOT-FORMAT.md` — what is in a saved screen. Users' files depend on
  it, so `tests/snapshot_format.rs` holds each of its rows to the code.
- `docs/STABILITY.md` — what is promised, what checks each promise, and when 1.0
  comes. `docs/BACKENDS.md` compares the emulators.
- `skills/termlens/` — the skill for AI coding agents that write tests
  *with* termlens (`AGENTS.md` briefs agents working *on* it).
  - An agent reads `SKILL.md` for every task, so it stays short. What only
    some tasks need is in `references/`.
  - Four pages there are copies from `docs/`. Change the page in `docs/`, then
    run `tools/skill.sh`.
  - `.claude/skills/termlens` links to the folder, so Claude Code finds it
    here.
- Every Rust block in the skill, in `README.md` and in `docs/UPGRADING.md` is
  compiled by `.github/scripts/check-skill-snippets.sh`. Run it after you have
  changed one. The README's Quick start is followed for real, by
  `.github/scripts/check-quick-start.sh`.
- The READMEs of the two crates, the comments in their source and the skill
  are published, so their links name the documents of their own release and not
  `main`. A page that the last release did not have is linked on `main` until
  the next one. `tools/version.sh` puts each address right.
- `tools/` — contributor tooling. `preflight.sh` runs §1's gate list in
  order, one line per gate (`--fast` for fmt, clippy and the tests), and
  each `*-selftest/run.sh` proves that a gate — or the runner itself — goes
  red when it should, before a green run of it is trusted. `speed/run.sh`
  measures what a test waits for in termlens, for several versions side by
  side. `xterm-compare/` holds termlens's screen against a real xterm's.
- `.github/` — CI, commit policy enforcement, release automation.

## 3. Testing policy

- Every feature or bug fix lands with tests. No exceptions; a test harness
  that is itself untested is a liability.
- Anything touching wait semantics or timing (`wait.rs`, `stillness.rs`, the
  reader thread, which takes its output from `intake.rs` and `output.rs`)
  must pass the **stress workflow** (`stress.yml` — the suite in
  a 100-iteration loop on Ubuntu, macOS and Windows, sharded across five
  `--test-threads` values). Trigger it from the Actions tab on your branch,
  or ask a maintainer to. So must a change to how the child is started
  (`spawn.rs`), which every test goes through, and a test that *adds* PTY
  spawns. Three of the tests added on one day in September 2026 passed
  locally and went red only under stress. A stress run on `main` then told
  one author's flake apart from an inherited one.
- **A change to the emulator, the reader or a snapshot is measured.**
  `tools/speed/run.sh 0.11.16 .` takes the time of one step of a test, one
  look at the screen, one large paint and output taken in, for that release
  and for your checkout, and prints them side by side. No gate does that: a
  shared runner's clock says too little. Put the table into the pull request
  if a figure moved.
- **The screen is held against a real xterm's.** The job `xterm` writes the
  same output to xterm and to termlens and compares the two screens.
  `tools/xterm-compare/run.sh` does it here, on Linux, and opens no window.
  For a new difference it prints the shortest output that shows it, both
  screens, and the command that shows them again. One of the two is wrong
  then, and xterm's source and the DEC manuals say which. If it is termlens,
  repair it with a test. If it is xterm, or the difference is meant, add an
  entry with its reason to `known-differences.txt`. When your change repairs a
  known difference, the job fails too, until its entry is taken out. "No
  comparison" is about the runner and not about termlens.
  [`tools/xterm-compare/README.md`](tools/xterm-compare/README.md) has the
  rest. `xterm-search.yml` looks for half an hour with new seeds, every
  Wednesday and on demand from the Actions tab. It is not required; look at
  its latest run before a release.
- **No `sleep` as a wait.** A sleep is either too short and flaky under
  load, or too long and slow on every run, and it names nothing: when it
  fails, the log says only that time passed. Wait on what you mean —
  `wait_until`, `wait_frame`, `wait_stable`, `wait_exit` — so a failure says
  what never happened. `skills/termlens/SKILL.md` has the same rule for its
  readers: "Never sleep."

  Two sleeps are allowed here, and each says so where it sits. One is a sleep
  that is the *subject* of the assertion: in `stable.rs` stillness has to
  elapse before `wait_stable` can show what it does with it. The others are
  those in `conpty_probe.rs`, a diagnostic on a raw PTY with no wait of the
  crate to use.
  A sleep inside the *program under inspection* — a child that must outlive
  a wait — is the program's behaviour, not the test's, and is fine.
- **A short deadline belongs on the wait that must expire, and nowhere
  else.** A test about a 500 ms timeout gives the builder 500 ms and then
  waits — and that first wait also covers the spawn, which on a loaded
  Windows runner ConPTY stretches past 500 ms (#360; the same class hit
  `wait_idle_for_overrides_the_builder_default` before it). Have the child
  print a marker first, wait for it with a generous `wait_until_for`, and
  only then make the wait that is under test. Put the marker *before* any
  query the test expects to be blamed: output after an unanswered probe
  turns the diagnosis from cause into context. `queries.rs`'s
  `alive_then_blocked` is the shape.
- **Windows has two consoles, and the suite runs on either** (#978). A plain
  `cargo test` there uses the one that ships with Windows. For Microsoft's
  newer one, put its folder on PATH, as
  [the `conpty` action's page](.github/actions/conpty/README.md) shows, and
  say so to the build:

  ```powershell
  $env:RUSTFLAGS = '--cfg newer_conpty'
  cargo test --workspace --all-features
  ```

  A test that only Windows' own console cannot honour is skipped with
  `#[cfg_attr(all(windows, not(newer_conpty)), ignore = "…")]`, and one that
  Windows itself cannot with `#[cfg_attr(windows, ignore = "…")]`. Either way
  the reason says what is missing. A test fails when the setting and the
  console do not match. Without a Windows machine, start `windows.yml` on
  your branch: it runs both, tries the skipped tests too, and prints what
  each console does with the output and with what is typed. To run one part
  of that probe alone, name it: `gh workflow run windows.yml --ref BRANCH -f
  probe=what_becomes`.
- Snapshot updates must be **reviewed diffs**: run `cargo insta review` and
  look at every change. Never blind-accept with `cargo insta accept` or
  `INSTA_UPDATE=always`. A snapshot diff you can't explain is a bug report.
- **The next compilers run once a week.** `canary.yml` runs clippy with
  `-D warnings`, the suite and rustdoc with `-D warnings` on beta and
  nightly every Monday, and on demand from the Actions tab. It is not
  required, so it never blocks a pull request; a red canary means the next
  toolchain breaks something here. Look at its latest run before a release,
  and open an issue for a failure on beta, which becomes stable within six
  weeks (Rust 1.100 broke every pull request on the day it shipped, #749).

## 4. Commit conventions

We use [Conventional Commits](https://www.conventionalcommits.org/):
`feat:`, `fix:`, `docs:`, `test:`, `ci:`, `chore:`, `refactor:`, `perf:` —
scope optional (`feat(screen): …`). Subject line: imperative mood,
≤ 72 characters.

This is a convention, and review holds it: no CI job checks the type or
the length of a commit subject. The two commit rules CI does enforce, on
every commit of a pull request, are the sign-off
([§5](#5-developer-certificate-of-origin-dco)) and no AI attribution
([§6](#6-ai-tooling-policy)).

## 5. Developer Certificate of Origin (DCO)

Every commit must be signed off:

```sh
git commit -s
```

This appends `Signed-off-by: Your Name <you@example.com>` and certifies you
wrote the change or otherwise have the right to submit it under the project
license — the [Developer Certificate of Origin](https://developercertificate.org),
the same lightweight model the Linux kernel uses. The sign-off email must
match the commit author email; CI enforces this on every commit in a PR.

**There is no CLA. DCO only.** You keep your copyright.

Forgot to sign off? `git commit --amend -s` for the last commit, or
`git rebase --signoff main` for a whole branch, then force-push.

One exception, and it is GitHub's rather than ours: a pull request
**squash-merged through the web UI** has its author email rewritten by GitHub
*after* the sign-off was written, so an exact match is impossible by
construction. Such a commit must carry a sign-off, but is not matched against
an author it did not choose. The commits that went into the PR were already
checked, address and all, on the branch.

GitHub also *writes* that message, and it drops the trailers of the commits it
squashed whenever the branch contained a merge commit — pressing **Update
branch** is enough to cause it. The merge then lands on main carrying no
sign-off, and main is linear and non-fast-forward, so it cannot be repaired.
The check therefore exempts exactly one commit — the tip of a push to main,
which can only get there through a pull request that was already checked
strictly. **Keep your branch up to date by rebasing, not merging:**

```sh
git fetch origin && git rebase origin/main
git push --force-with-lease
```

That also matches what main requires: linear history, so a merge commit on
your branch is only ever going to be squashed away.

## 6. AI tooling policy

**AI assistance is welcome here — use whatever helps.** Every one of these
projects was built with it. There is an [AGENTS.md](AGENTS.md) briefing coding
agents on the layout, the commands, and the house style.

**AI attribution is not welcome.** No `Co-Authored-By` trailer with the name or
the address of an assistant or a model; no "Generated with …" footer; no robot
emoji; no bot identity as author or committer, save the one carve-out below. If
your own name is one of theirs, sign with your family name as well. Whoever
opens the pull request is the author of record, takes responsibility under the
DCO, and the history should say so — a tool cannot certify the DCO, which is
the whole point of it.

This is enforced, not requested: `commit-policy.yml` runs
[`check-no-ai-attribution.sh`](.github/scripts/check-no-ai-attribution.sh) and
[`check-dco.sh`](.github/scripts/check-dco.sh) over every commit in a pull
request. Run them yourself first — both take a range:

```sh
.github/scripts/check-dco.sh main..HEAD
.github/scripts/check-no-ai-attribution.sh main..HEAD
```

If a check fails, rewrite the message rather than arguing with it:

```sh
git commit --amend            # the last commit
git rebase -i main            # several, marking each `reword`
git push --force-with-lease
```

`.claude/settings.json` turns co-author trailers off for agents that read
repository settings. That is a courtesy; the check in CI is the boundary.
Contributions authored *by* an autonomous account are not accepted.

**One carve-out: a named dependency bot.** Dependabot is exempt from the
*identity* half of the check and from nothing else. The rule exists so that a
human is not displaced as the author of record, and a version bump has no
human to displace — it is not somebody's work with the credit misassigned. The
message rules still apply in full, so a bot cannot carry an AI co-author
trailer, a "Generated with" footer or a robot emoji past the check either.
Adding another bot means naming it in `check-no-ai-attribution.sh`: the
allowlist is a list on purpose, so that widening it is a visible decision.

## 7. PR flow

- Branch from `main`; name branches `feat/…`, `fix/…`, `docs/…`, `ci/…`.
- PRs are **squash-merged**. A pull request of one commit lands on `main`
  under that commit's subject, and one of several under the PR title,
  unless the maintainer sets another subject at merge — so keep both in
  Conventional Commit form. Branches are deleted on merge.
- Required checks: `required-green`, which needs every CI job — `fmt`,
  `clippy`, `test` (Ubuntu + macOS), `features`, `features-regex-serde`,
  `features-default`, `package`, `windows-check`, `illumos-check`,
  `windows`, `windows-newer-console`, `msrv`, `semver`, `docs`, `deny`,
  `zizmor`, `gates-listed`, `skill` and `xterm` — plus `commit-policy` (DCO +
  attribution). All must pass before merge; direct pushes to `main` are blocked by a ruleset.
- **Every change lands with a test, and the test must be able to fail.** If
  you add a guard, break it once and watch it go red before you commit.
- **Say what you did not do.** A PR that lists what it left out and why is
  worth more than one implying completeness. An honest gap is cheap; a false
  claim is expensive.
- **Contributing from a fork?** Two things are normal. On your first PR the
  workflows wait for a maintainer to approve them — GitHub's standard
  first-time-contributor safeguard, nothing you did wrong. And when
  `commit-policy` fails on a fork PR it cannot post its explanatory comment
  (fork PRs get a read-only token); the job log carries the full explanation,
  including the offending commit and the command that fixes it.
- Review: expect actionable review within a few days. Small, focused PRs get
  reviewed faster. Update `CHANGELOG.md` under `[Unreleased]` for any
  user-facing change. A change that can turn a user's test or snapshot red also
  gets a line under "In short" there ([§9](#9-documents-that-everybody-can-read)).
- **The public API is frozen.** 0.12.0 is the stability candidate
  ([docs/STABILITY.md](docs/STABILITY.md)): the `semver` job checks every
  PR against the last published release with the release type forced to
  `patch`, so removing, renaming or feature-gating a promised item fails
  CI. It does not see another type under the same name, which
  `crates/termlens/tests/signatures.rs` does: a changed one does not compile
  there, and a new function needs a line. If a change genuinely must break one, say so in the PR and
  a maintainer decides whether it becomes a new candidate — the `breaking`
  label, the pasted diagnostics and the `- **Breaking:**` CHANGELOG bullet
  are described in [docs/RELEASING.md](docs/RELEASING.md). Additive
  changes need none of that.

## 8. Release process

Releases are cut by maintainers only; the checklist lives in
[docs/RELEASING.md](docs/RELEASING.md).

## 9. Documents that everybody can read

Most readers want to test a program of their own, and many have never heard of a
pseudo-terminal. Seven rules for everything that users read:

1. **One thought per sentence,** 25 words or fewer as a rule. An exception goes
   into a sentence of its own.
2. **Say first what the reader notices or does.** The reason follows, then the
   name of the control sequence.
3. **Explain a special word where it appears first,** in half a sentence: "the
   alternate screen, the second page that full-screen programs draw on".
4. **One name for one thing.** Write "pseudo-terminal (PTY)" once and then PTY.
   Write "condition", and "predicate" only where the API says so.
5. **Three or more cases are a table.** An order or a choice is a picture. A
   shape on the screen is the screen itself.
6. **No numbers of issues and no history.** Both belong in the commit, and in
   the changelog.
7. **An example that can be copied for each thing one can do,** and CI runs it.

`.github/scripts/check-prose.sh` counts the words of every page in `docs/`, of the
READMEs and of the skill. It fails above 45 in a sentence or 120 in a paragraph. It
is there for the monsters, not for style. A new page joins the table in
[docs/README.md](docs/README.md).

The pages on docs.rs are documents too, and somebody reads them while writing a
test. So each method has an example there, or a link to one, and
`.github/scripts/check-reference.sh` fails without it.

A document of more than 150 lines begins with links to its sections. A link to
a heading breaks without a word when somebody rewrites the heading.
`.github/scripts/check-contents.sh` finds both mistakes.

### The changelog

Who gets a new version wants to know three things: do I have to do something,
will my snapshots change, and what is new for me? So the section of a release
begins with a part `### In short`, and the release notes do too. The full
entries follow below it. `.github/scripts/extract-changelog.sh` refuses a release
without it, or with one of more than 150 words.

It has up to four parts, in plain words, each only when there is something to
say:

- **New:** what one can do now.
- **Look at your snapshots if your program …**
- **Look at your tests if they …**
- **Better without a change of yours:** what was wrong and is not any more.

A pull request that can change a snapshot or break a test adds its line there. A
change that needs an edit in a test is a row in
[docs/UPGRADING.md](docs/UPGRADING.md) as well, before and now, with its check in
`crates/termlens/tests/upgrading.rs`. What concerns only this project's own
scripts and workflows goes into the commit, or under `### For contributors` at
the end of the section.
