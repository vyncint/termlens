# termlens report action

When a [termlens](https://crates.io/crates/termlens) test fails in CI, this
action puts the screen it failed on next to the run: as text on the run's
summary page, and as SVG and HTML in a download.

On this page:
[What you get](#what-you-get) ·
[The smallest workflow](#the-smallest-workflow) ·
[Questions people ask first](#questions-people-ask-first) · [Details](#details)

## What you get

A run with a failed wait and a changed snapshot. The first screen is open, the
others open with a click:

> <details open><summary><code>main_screen</code>: changed</summary>
>
> <p><code>./tests/snapshots/menu__main_screen.snap.new</code></p>
>
> ```
> size: 40x5  cursor: 4,7
> menu  Counter: 0
>
> > Alpha
>   Betta
> q quits
>
> styles:
> 2: 2-6 bold
> ```
>
> <p>Under <code>styles:</code>, each line is a row: columns, then colour and style.</p>
>
> <p>Against <code>./tests/snapshots/menu__main_screen.snap</code>:</p>
>
> ```
> size: 40x5   cursor: 4,7
>   3 │  Beta                                  │  Betta
>     │     ^^                                 │     ^^
> … 4 rows unchanged
> ```
> </details>
>
> <details><summary><code>saving_shows_a_message</code>: screen at a failure</summary>
>
> <p><code>/home/runner/work/_temp/termlens/saving_shows_a_message-1.screen.txt</code></p>
>
> ```
> size: 40x5  cursor: 2,9
> menu  Counter: 1
>
> Saving...
>
>
>
> styles:
> (none)
> ```
> </details>

**Where to click:** on the pull request, open the failed check, then choose
**Summary** at the top of the left column. The screens are on that page. The
pictures are in the `termlens-report` download under **Artifacts**, on the same
page: one `.svg` and one `.html` for each screen.

What the message of a failed test means, and what to do, is in
[When a test fails](https://github.com/vyncint/termlens/blob/main/docs/WHEN-A-TEST-FAILS.md).

**Check the text summary as well as the pictures.** SVG and HTML leave
SGR 8 text blank. The summary, test errors and ANSI renderings still
contain the hidden characters. GitHub may mask a secret in the job log
while leaving it intact in an uploaded artifact. Use dummy credentials.

If you share the original JSON screens, check clipboard writes (OSC 52),
titles, link destinations and unsupported sequences too. Input errors and
recording headers can reveal command-line arguments.

When a test prints untrusted screens to the job log, a row can start with
a runner command such as `::error::` or `::add-mask::`. Print
`::stop-commands::TOKEN` before the output and `::TOKEN::` afterwards,
each on its own line, with a new random token for each run.

## The smallest workflow

This is a whole file, for example `.github/workflows/test.yml`:

```yaml
name: test
on:
  pull_request:

permissions:
  contents: read

jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - run: cargo test
        env:
          TERMLENS_ARTIFACT_DIR: ${{ runner.temp }}/termlens   # where failed waits leave their screen
          INSTA_UPDATE: new                                    # makes insta write `.snap.new` on CI
      - uses: vyncint/termlens/.github/actions/report@v0.11.16
        if: failure()
        with:
          artifact-dir: ${{ runner.temp }}/termlens            # the same directory
```

On more than one system, add a matrix and give each leg's download a name of
its own:

```yaml
jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [ubuntu-latest, macos-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v7
      - run: cargo test
        env:
          TERMLENS_ARTIFACT_DIR: ${{ runner.temp }}/termlens
          INSTA_UPDATE: new
      - uses: vyncint/termlens/.github/actions/report@v0.11.16
        if: failure()
        with:
          artifact-dir: ${{ runner.temp }}/termlens
          name: termlens-report-${{ matrix.os }}
```

## Questions people ask first

| Question | Answer |
|---|---|
| How long does it take? | About half a minute on Linux and up to a minute on macOS, in termlens's own workflow. Most of it is the command, which it compiles. It runs only when a test has failed |
| Do I have to install Rust? | Not on GitHub's own runners, `cargo` is there. On your own runners and in containers: yes |
| Which permissions does it need? | Nothing beyond `contents: read`, which the checkout needs |
| What happens when no test left a screen? | It says so in the summary, and the step doesn't fail |
| Does it work without `cargo test`? | Yes. Every `*.snap.new` in the workspace, outside `target/`, is shown and compared with the `*.snap` beside it, also one that `termlens inspect` wrote |
| Which failures leave a screen? | Failed waits and changed snapshots. A plain `assert!` leaves nothing |
| How do I accept the new look? | On your machine: run the test, `cargo insta review`, commit |

## Details

Each screen is headed by the name of its test and what happened: `changed` or
`new snapshot` for a `.snap.new`, and `screen at a failure` for a screen the
library wrote. Below the heading stands the path of the file. A file in the
directory with any other name is headed by its path.

`INSTA_UPDATE: new` is what makes insta write a `.snap.new` on CI. Its
default, `auto`, writes none when the `CI` variable is set, and GitHub sets
it on every runner, so without the line a failing snapshot leaves nothing
here to show. Inline snapshots (`assert_snapshot!(value, @"…")`) are not
rendered: insta keeps their new values in `.pending-snap` files, JSON
records for `cargo insta review` rather than a screen, and the action does
not collect them.

GitHub drops a step's whole summary once more than 1 MiB is written to it,
so the action stops adding screens at about 900 KiB. Every screen is still
in the artifact, and the summary ends by saying how many it leaves out.

In the artifact, a screen's renderings are named after its file, behind a
number that keeps two files of one name apart: `3-app__main.snap.new.svg`.
A name too long for a file name with those added, as a long test name
gives a snapshot, is cut to its first 200 bytes and a hash of the whole,
as the library cuts the names it writes to `TERMLENS_ARTIFACT_DIR`.

The action can be used more than once in a job, say after the unit tests
and after the end-to-end tests, each time with an `artifact-dir` and a
`name` of its own. Each artifact then holds the screens of its own
`artifact-dir`. `.snap.new` files are not told apart: every use searches
the whole workspace for them, so a later one shows and uploads the earlier
ones' again. Where that is in the way, use the action once, after the last
of the test steps, with an `artifact-dir` that holds both directories.

Nothing to install: the action `cargo install`s `termlens-cli` on the
runner. Inputs:

- `artifact-dir`: where the tests wrote their screens. It defaults to
  `TERMLENS_ARTIFACT_DIR` when that is set for the job or the workflow,
  else `$RUNNER_TEMP/termlens`. A variable in the test step's own `env:`
  reaches that step only, so the action never sees it: pass the same value
  here, as above. Without it the action finds nothing, unless the value
  happens to be `$RUNNER_TEMP/termlens`. It must be an absolute path, in
  both places: `cargo test` runs each test binary in its own package's
  directory, so a relative `TERMLENS_ARTIFACT_DIR` puts each crate's
  screens in that crate's directory, where the action does not look. Given
  a relative one, the action warns and says so in the summary.
- `name`: the artifact's, default `termlens-report`. Give each matrix leg
  its own, as above. upload-artifact refuses a second artifact of one name
  in a run, so with the default only one failing leg's screens are kept.
- `cli-version`: the version of `termlens-cli` to install. It defaults to the
  one the action was released with, so an action that you pin runs the same
  program every day. `latest` installs the newest release.
- `cli: workspace`, for the termlens repository itself.
