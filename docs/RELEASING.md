# Releasing termlens

One page, copy-pasteable. Maintainers only.

On this page:
[Prerequisites (already satisfied)](#prerequisites-already-satisfied) ·
[The stability candidate, and what may break](#the-stability-candidate-and-what-may-break) ·
[Before a 1.0 tag](#before-a-10-tag) · [Cutting vX.Y.Z](#cutting-vxyz) ·
[Bootstrapping a brand-new crate](#bootstrapping-a-brand-new-crate) ·
[If something fails mid-release](#if-something-fails-mid-release)

## Prerequisites (already satisfied)

- Publishing auth is **crates.io Trusted Publishing**, configured **per
  crate**: crates.io → *crate* → Settings → Trusted Publishing → GitHub,
  repository `vyncint/termlens`, workflow `release.yml`.
  - `termlens` — linked 2026-08-09.
  - `termlens-cli` — linked 2026-09-08, and first exercised by v0.10.1.
    The crate's own first publish could not use it (a new name has no
    crate to configure Trusted Publishing against) and went out through a
    one-shot token workflow, since deleted.

  No token or secret is stored for publishing.
- The publish job runs in the **`release` GitHub environment**, which
  only deploys from `v*` tags.
- **Enter the same environment on crates.io**, for each crate: the row under
  Settings → Trusted Publishing then says `Environment: release`. Without
  it, crates.io gives a publish token to any job of `release.yml`, on any
  branch, and the rule about `v*` tags is never asked. A row cannot be
  edited: add a second one with the environment, then remove the old one. Do
  it for both crates, or the library goes out and the command does not.

## The stability candidate, and what may break

0.12.0 is the **stability candidate**
([STABILITY.md](STABILITY.md#what-the-promise-covers)). Nothing that page promises
changes incompatibly before 1.0. For a release that means:

**A patch or a minor release breaks nothing.** The `semver` job compares every pull
request with the last release, as if it were a patch, in every configuration. When it is
red, that is the answer, and no obstacle.

**A break that is needed is a new candidate:** `0.13.0`, and never a patch. It restarts
the time of observation of the
[1.0 readiness criteria](STABILITY.md#the-10-readiness-criteria). Its pull request has:

1. **the label `breaking`**, which a maintainer sets. The gate then runs with
   `--release-type major`. To set or remove the label starts a new CI run, and the gate
   reads it when its job runs, not when the run was started;
2. **in its description what the gate says without the label.** Run
   `.github/scripts/check-semver.sh <baseline>` for that, before you write the bullet;
3. **in the CHANGELOG a bullet that begins with `- **Breaking:**`**, under **Changed** or
   **Removed**, with a table of what to write instead. The same table goes into
   [UPGRADING.md](UPGRADING.md).

The bullet keeps `main` green after the merge, where there is no label, and it lets the
tag of the release pass. It stands for this break and no other. Until the release every
later pull request is compared a second time, as a patch, with the commit it lands on
(`BASE_REV` in ci.yml). So a second break is refused, and one that is meant needs its own
label and its own bullet.

**Release candidates for 1.0** are tagged `v1.0.0-rc.N` and go to crates.io as
pre-releases. Only who asks for one by its exact number gets it
(`termlens = "=1.0.0-rc.1"`), and GitHub never shows it as the latest release. `v1.0.0`
follows the [readiness criteria](STABILITY.md#the-10-readiness-criteria), and **a date is
none of them**.

## Before a 1.0 tag

`v1.0.0` needs, in [STABILITY.md](STABILITY.md):

- each of the three decisions, with the measurement behind it;
- a list of promises that says the same as `lib.rs`;
- every one of the
  [1.0 readiness criteria](STABILITY.md#the-10-readiness-criteria) recorded as met, with
  what shows it.

A 1.0 with an open point is a 0.x with a bigger number.

## Cutting vX.Y.Z

```sh
# 0. Green main + no flakes: run the stress workflow on the exact commit
#    that will be tagged — not an older main — and wait for it. All three
#    OSes, Windows with both of its consoles, and all five shards must
#    pass. A release PR that lands after the stress run is a different
#    tree; run it again on the merged commit before tagging.
gh workflow run stress.yml --ref main
gh run watch                                  # ubuntu, macos, windows with each console × 5 shards

# 0b. Compare the speed with that of the last release, PREV, on a quiet
#     machine. A figure that got worse is fixed, or has its reason in the
#     CHANGELOG (#1006).
tools/speed/run.sh PREV . && tools/speed/run.sh --release PREV .

# 1. Set the version. The tool puts the number everywhere a reader copies it:
#    the manifests, the `report` action and the command it installs, the
#    agent skill, the README, the form for a bug report. It also turns the
#    addresses in the published texts to this release, the ones of new pages
#    on `main` included. CI runs its check, `tools/version.sh --check`, on
#    every pull request. At the end it lists the lines that still say the old
#    number: read them. The argument of check-semver.sh has to stay, because
#    it names the last release, and that is still the old one.
tools/version.sh X.Y.Z
cargo check --workspace                       # refreshes Cargo.lock

# 2. Move the CHANGELOG section. A `- **Breaking:**` bullet moves with it,
#    which is what lets the tag's semver run pass (see above). Read its part
#    "In short" as somebody who only uses termlens: is every change that can
#    turn a test or a snapshot red in it, in plain words (CONTRIBUTING.md §9)?
#    A breaking change also needs its table in docs/UPGRADING.md. Then add the
#    new version's link definition at the foot of the file and repoint
#    [Unreleased] at the tag about to be cut — a Keep a Changelog convention
#    that is not in this checklist decays on its first release (#319):
#
#      [Unreleased]: …/compare/vX.Y.Z...HEAD     <- was vPREV...HEAD
#      [X.Y.Z]:      …/compare/vPREV...vX.Y.Z    <- new line, under it
#
$EDITOR CHANGELOG.md                          # [Unreleased] -> [X.Y.Z] - YYYY-MM-DD
                                              # add a fresh empty [Unreleased] above
                                              # and two lines at the foot
# Release notes are the section plus the definitions it links (#658), so
# they are unchanged by adding the compare links at the foot (neither is
# named in the section's body); `extract-changelog.sh X.Y.Z` prints the
# section with the definitions it links.
.github/scripts/extract-changelog.sh X.Y.Z    # what the GitHub Release will say

# 2b. Freeze this release's saved-screen shapes into the compatibility
#     corpus (crates/termlens/tests/compat/README.md), from this tree. The
#     test below fails for a version in the CHANGELOG without its directory:
TERMLENS_WRITE_CORPUS=X.Y.Z cargo test -p termlens --features serde \
    --test compat write_corpus -- --ignored
cargo test -p termlens --all-features --test compat   # the new directory passes

# 3. Land it. `commit -a` takes files git already tracks and no others, so
#    the directory step 2b wrote is added by name (#936).
git checkout -b chore/release-vX.Y.Z
git add crates/termlens/tests/compat/X.Y.Z
git commit -s -am "chore: release vX.Y.Z"
gh pr create --fill && gh pr merge --squash --auto

# 4. Tag the squash-merged commit on main.
git checkout main && git pull
git tag vX.Y.Z
git push origin vX.Y.Z

# 5. Once release.yml has published: move the semver gate's baseline to the
#    version that is now on crates.io. One literal, in one place — the
#    `.github/scripts/check-semver.sh X.Y.Z` step of ci.yml's `semver` job
#    (and the same line in CONTRIBUTING.md §1, or `gates-listed` fails).
#    After the release PR and not in it: a version that is not on crates.io
#    yet cannot be a baseline, and left at the old release the gate would
#    compare every later PR against a version nobody installs any more.
git checkout -b ci/semver-baseline-vX.Y.Z
$EDITOR .github/workflows/ci.yml CONTRIBUTING.md
git commit -s -am "ci: move the semver baseline to vX.Y.Z"
gh pr create --fill && gh pr merge --squash --auto
```

**Between the merge of the release and step 5** `main` still compares with the release
before. That is green if the release broke nothing, and also if its section of the
CHANGELOG has the `- **Breaking` bullet, which the gate reads. Another break in this time
is still found, by the second comparison with the commit it lands on.

Pushing the tag runs `release.yml`. It does this, in this order:

1. It stops unless the tagged commit is on `main`, the tag is the version in
   `crates/termlens`, and `CHANGELOG.md` has a section for it
   (`.github/scripts/extract-changelog.sh`). So release notes that cannot be made stop
   everything before anything is published (#857).
2. It runs all of CI again, the semver gate with the last release included. The second
   comparison is left out: a tag lands on no commit, and the tagged one passed it on its
   way to `main`.
3. It publishes `termlens` and then `termlens-cli`, both through Trusted Publishing. If
   the link of a crate is missing, the step says so. This job compiles nothing, because
   the `package` job has built both crates from their packages before, without a token. So
   no build script of a dependency ever runs beside one.
4. It creates the GitHub Release. The notes are the section of the CHANGELOG. A version
   such as `v1.0.0-rc.1` becomes a pre-release.
5. It installs both crates from crates.io on Linux and macOS, as a user would:
   `cargo add termlens`, and `cargo install termlens-cli`, whose exit codes are checked.

## Bootstrapping a brand-new crate

Trusted Publishing is configured per crate, on a crate that already
exists, so the *first* publish of a new name cannot use it. The recipe,
used once for `termlens-cli` on 2026-09-08 (see `publish-cli.yml` in that
commit range for the exact shape):

1. A dispatch-only workflow with a typed confirmation, checking out the
   **tag** rather than a branch, carrying `release.yml`'s
   tag-matches-version guard, publishing with `--locked` against a
   `CARGO_REGISTRY_TOKEN` repository secret.
2. Link Trusted Publishing for the new crate on crates.io.
3. Revoke the token, delete the secret, delete the workflow.

Step 3 is not optional and comes *after* a release has proved step 2: a
stored publish token is a standing risk this repository otherwise does not
carry, and deleting the only fallback before the mechanism is exercised is
the wrong order.

## If something fails mid-release

- **Before publish**: fix, delete the tag (`git push --delete origin
  vX.Y.Z`), re-tag. Nothing was published; the world never saw it.
- **Between the two crates** (crates.io has `termlens`, and not
  `termlens-cli`): remove the cause, then run the failed jobs again with
  `gh run rerun RUN --failed`. What crates.io has already is left out, and the
  GitHub release and the install check follow. Do it soon: until then the
  `report` action of the new version finds no command to install.
- **After publish**: crates.io is immutable — ship `X.Y.Z+1`. Never yank
  unless the release is actively harmful (yanked crates still break
  downstream lockfiles).
