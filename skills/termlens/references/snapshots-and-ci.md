# Saved screens, the `termlens` command, and CI

## Saved screens

| Write | What is saved |
|---|---|
| `termlens::assert_screen_snapshot!(t, after = \|s\| …)` | waits for the condition, then for 100 ms without a change, then text **and colours**. The usual one |
| `… (t)` | the same without a condition |
| `… (&screen)` | a `Screen` you already have, without waiting |
| `… (t, after = \|s\| …, styles = false)` | text only |
| `… (t, after = \|s\| …, @"")` | the saved screen stands in the test itself |
| `insta::assert_snapshot!("name", screen)` | text only, under a name of its own |
| `insta::assert_json_snapshot!(screen)` | JSON, with termlens's feature `serde` and insta's `json`, and `redactions` to leave fields out |

- The macro needs no `insta` in your `Cargo.toml`. The two `insta::` lines do:
  `insta = "1"`, in `[dev-dependencies]`.
- Two in one test are saved as `name` and `name-2`.
- The files are in `tests/snapshots/`. Commit them with the test.
- A new or changed one fails first. Look at it, then accept it.
  `cargo insta review` asks for each one and needs a terminal.
  `cargo insta accept` takes all without asking.
- Something that differs in every run (a clock, a process id) has to be
  hidden: [the four masks](api.md#hide-a-part-of-a-screen). They keep every
  column where it is. insta's own text filters move them.

## The command `termlens`

`cargo install termlens-cli --locked` installs it. It starts a program, shows
what it draws, and ends it again:

| Command | What it does |
|---|---|
| `termlens inspect ./myapp` | prints the first screen. `--ansi` in colour, `--size 120x40`, `--cwd DIR` |
| `termlens inspect --wait Ready --press Down ./myapp` | reaches a screen behind a key. `--wait TEXT`, `--press KEY` and `--type TEXT` work in the order written |
| `termlens inspect ./myapp > before.txt` | saves the screen with its colours |
| `termlens diff before.txt after.txt` | shows what changed. Exit code 1 if something did |
| `termlens render --svg --out shot.svg before.txt` | draws a picture. Also `--html`, `--ansi`, `--text`, `--json` |

A saved screen is any text that termlens prints: the output of `inspect`, a
`.snap` file, the screen under a failed wait. `-` means standard input.

## In CI

```yaml
- run: cargo test
  env:
    TERMLENS_ARTIFACT_DIR: ${{ runner.temp }}/termlens
    INSTA_UPDATE: new
- uses: vyncint/termlens/.github/actions/report@v0.12.0
  if: failure()
  with:
    artifact-dir: ${{ runner.temp }}/termlens
    name: termlens-report-${{ matrix.os }}   # without a matrix: leave this line out
```

The action puts every screen that a failed wait printed, and every changed
snapshot with its comparison, on the summary page of the run. Each line has a
reason:

- `TERMLENS_ARTIFACT_DIR` is where a failed wait writes its screen. Keep the
  path absolute, because `cargo test` runs each test binary in the folder of
  its own package. A plain `assert!` writes nothing.
- `INSTA_UPDATE: new`, because insta writes no `.snap.new` when `CI` is set.
  Snapshots inside the test are not shown.
- `artifact-dir`, because one step does not see the `env:` of another.
- A `name` of its own for each leg of a matrix: two uploads of one name are
  refused.

## On Windows

There a console stands between the program and the test. The one that Windows
has passes on text, colours, the cursor, keys, the size and the mouse. It
loses frames, pictures, focus and what the program asks the terminal, and on
Windows Server 2022 the mouse. Microsoft's newer one passes everything on. This
line brings it. Put it before the step that runs the tests:

```yaml
- uses: vyncint/termlens/.github/actions/conpty@v0.12.0
```

- On Linux and macOS it does nothing.
- Without that console such a test waits until its time is up. Where the tests
  also run without it, mark the test `#[cfg_attr(windows, ignore = "…")]`.
- Signals work with neither console.
