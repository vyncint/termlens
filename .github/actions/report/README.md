# termlens report action

Puts the screens a failing [termlens](https://crates.io/crates/termlens)
suite left behind into the pull request: insta's `.snap.new` files (with the
cell diff against the `.snap` beside each) and every screen the library
wrote to `TERMLENS_ARTIFACT_DIR`, rendered as text in the step summary and
as SVG/HTML in an uploaded artifact.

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

```yaml
- run: cargo test
  env:
    TERMLENS_ARTIFACT_DIR: ${{ runner.temp }}/termlens
    INSTA_UPDATE: new
- uses: vyncint/termlens/.github/actions/report@v0.11.15
  if: failure()
  with:
    artifact-dir: ${{ runner.temp }}/termlens   # a step's env: reaches that step only
    name: termlens-report-${{ matrix.os }}      # one artifact per matrix leg
```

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
- `cli-version`: a `termlens-cli` version; empty means the latest.
- `cli: workspace`, for the termlens repository itself.
