# What is promised, and what 1.0 means

**In short:** What this page promises does not change incompatibly before 1.0. That
holds since the stability candidate. The page also says what checks each promise, what is not
promised, and when 1.0 comes.

On this page:
[What the promise covers](#what-the-promise-covers) ·
[Promised](#promised) ·
[What follows another crate](#what-follows-another-crate) ·
[Not promised](#not-promised) ·
[The 1.0 readiness criteria](#the-10-readiness-criteria) ·
[Three decisions](#three-decisions)

## What the promise covers

**0.12.0 is the stability candidate**: from that release no promised item
changes incompatibly before 1.0. A change that must break one ships as a
new candidate (0.13.0) with a migration table and restarts the observation
window of the [1.0 readiness criteria](https://github.com/vyncint/termlens/blob/main/docs/STABILITY.md#the-10-readiness-criteria);
a patch release does not. 1.0 follows those criteria, not a date.

Until 0.11 every minor version could break a project that used it. The first
candidate was 0.11.0. 0.12.0 is the second, because it breaks a few things:
[UPGRADING.md](UPGRADING.md) has them all, with what to write instead.

**To add something is no break:**

- a new item
- a new variant of an enum that is marked `#[non_exhaustive]`, such as `Error`
- a new field of a struct marked like that, such as `Style`, or of a variant of `Error`
- a new flag of the command
- a new key in the `state` object of the JSON, and a new key of a style or a cell that is
  written only where it is set

## Promised

Each promise names the job or the test that checks it. The jobs are in
`.github/workflows/ci.yml`.

### The Rust API

**No documented public item that termlens owns is removed, renamed, given another type
or moved behind a feature.** That holds in every supported configuration: the default
(`insta`), `--no-default-features`, each of `decode`, `regex` and `serde` alone, and all
of them together.

- *Checked by* the job `semver` (`.github/scripts/check-semver.sh`). It compares every
  pull request with the last release in each of those configurations. It reads the
  features from the manifest, so a new one is compared too.
- While a declared break waits for its release, later pull requests are compared with
  the commit they land on as well. So the declared break carries no second one through.
- `tools/semver-gate-selftest/` proves that the job fails: for an item that is removed,
  for one that is put behind a feature, and for a second break after a declared one.
- *And by* the job `features`, which builds and tests each configuration alone.

*Two things it cannot see.* One is another type under the same name. There
`crates/termlens/tests/signatures.rs` helps: it names the types of every public function,
field and variant, and does not compile when one has changed. And a pull request that declares a break may contain
another. Its description has the output of the comparison, for the reviewer.

### A saved screen, as text

**A file written by any release from 0.10.1 on can be read by every later one, and is
written again byte for byte.** [SNAPSHOT-FORMAT.md](SNAPSHOT-FORMAT.md#the-text-format)
has the rules.

There is one exception. Releases up to 0.11.1 could write a visible cursor one column
past the last. It is read as the last column, and written like that (#643).

*Checked by* `crates/termlens/tests/compat.rs`, over files of every version in
`tests/compat/`. `crates/termlens-cli/tests/cli.rs` does the same through the command.

### A saved screen, as JSON

**JSON written by 0.10 or later can be read by every later release.** It is
[format 1](SNAPSHOT-FORMAT.md#the-json-format), with the feature `serde`. Another number
would be a new candidate, and never a silent change.

The other way round, a release since 0.12.0 refuses a key of a style or a cell that it
does not know, and names it. Before, it read the picture without it.

*Checked by* the same test, and by `tests/export.rs`.

### The command `termlens`

**Its three commands `inspect`, `diff` and `render` keep their flags, their exit codes
and what they read.** A flag may be added. What `inspect` prints is a saved screen.

| Exit code | Meaning |
|---|---|
| 0 | done |
| 1 | `diff` found a difference, or `inspect` could not carry out a `--wait`, `--press` or `--type` |
| 2 | the command itself could not do its work |

It reads the text format, also with the header that insta writes and with the line that
`inspect` added before 0.11, and it reads the JSON. Text of more than 1 GiB is refused
(#653): the largest screen that termlens draws takes about 110 MB. JSON has no limit,
because its history and its pictures can be of any size (#777).

*Checked by* `.github/scripts/check-cli-contract.sh` on every pull request, and with the
published command on every release and every day (`install.yml`).

### Everything else

- **Places** are `(row, col)` and sizes `(cols, rows)`, both counted from zero.
  *Checked by* every test that asks for one.
- **The platforms.** Linux and macOS in full. Windows for what its console passes on,
  which is all of it with Microsoft's newer one. [LIMITATIONS.md](LIMITATIONS.md#windows)
  names each exception. *Checked by* the jobs `test`, `windows` and
  `windows-newer-console` on every pull request, and by `stress.yml` before a release.
- **The defaults of the builder:** a window of 80x24, 5 s for a wait, 1,000 rows of
  history. The program gets the environment of the test, with `TERM=xterm-256color` and
  without `COLUMNS` and `LINES`. `bin!` starts it with an empty one.
  *Checked by* `the_builder_s_defaults_are_the_promised_ones` in
  `crates/termlens/src/terminal.rs`.
- **`TERMLENS_ARTIFACT_DIR`:** when it names a folder, a failed wait and a failed send
  put their screens there. *Checked by* `basic.rs` and `artifact.rs` in
  `crates/termlens/tests/`.
- **The oldest Rust that works** is the `rust-version` in `Cargo.toml`, in every
  configuration. A newer one comes only with a minor release. *Checked by* the job
  `msrv`.

## What follows another crate

Four things follow the versions of a crate that termlens uses, and nothing else does:

- the `termlens::insta` re-export and what `assert_screen_snapshot!` expands to
  follow **`insta`**;
- the `regex::Regex` parameter type of `matches`, `find_match`, `find_all_matches`,
  `mask_matches`, `wait_until_matches` and `wait_until_matches_for` follows the major
  version of **`regex`**;
- the `Serialize` and `Deserialize` impls follow **`serde`** 1.x. The *shape* of the JSON
  does not: it is termlens's own, and has a number, as said above;
- how many columns a character takes follows **`unicode-width`**, in the version that
  your lock file has. Any 0.2 will do. 1,029 characters changed their width between 0.2.2
  and 0.2.3, so a `cargo update` can change a saved screen without a new termlens.

## Not promised

Nothing checks these. They are the room that termlens keeps for itself.

- **The words of a message.** The beginnings that "When a test fails" lists, such as
  `timed out after` and `terminal closed (EOF)`, are kept. The rest may change, and so may
  the colours of `termlens diff` and the output of `Debug`.
- **What is inside:** the trait `Emulator`, everything under `emu/` and `vt/`, how a
  value is stored, and the programs in `fixtures/`.
- **How long the waits for quiet wait.** `wait_idle`, `wait_stable` and `snapshot_after`
  judge by a time without a change. What that time counts from is promised: the last
  change or the last input, and not before the program has drawn something. Their
  thresholds are not. Nor is how many frames are kept, and how large a recording may get.
- **The bytes of an SVG, an HTML or an ANSI picture.** They show what the screen shows,
  and the markup may change.

## The 1.0 readiness criteria

1.0 is tagged when **all** of these hold, and not before. **No date is a criterion.**

1. **The contract is published.** This page names the promised API, the
   configurations, the formats, the command, the limits of the platforms and the oldest
   Rust, and for each of them what checks it.
2. **The checks are proven.** They were seen to fail for a break made on purpose, and for
   an item hidden behind a feature. They have been green on every pull request since the
   candidate.
3. **The projects that use it have moved.** Each one that the maintainer looks after uses
   the candidate from crates.io, without a path or a patch, and was green with it for the
   whole time of observation.
4. **A pilot outside.** At least one repository that the maintainer does not own has tests
   on a release candidate (`1.0.0-rc.N`) that cover something its users do. They have
   caught at least one fault, and run in its own CI again and again. Green runs of our
   own do not count.
5. **No known fault** that makes a promised part give a wrong answer.
6. **Eight weeks of stable use in that pilot.** They count from its first green run on the
   candidate, and not from the day of the release. Recorded here: when it began, which
   version, which commit, the runs, what blocked it, and the updates.
7. **It can be installed every day.** `install.yml`, which installs the library and the
   command from crates.io each day, was green all that time.

If one cannot be met, this section says why, and 0.12 stays the current release. A
candidate that never becomes 1.0 is a smaller failure than a 1.0 that 1.1 breaks.

To change one of them, change it here, in a pull request. They were agreed in #335.

## Three decisions

1.0 also needs three decisions, each with the measurement behind it. They were made for
0.10 in September 2026, and the first two were looked at again for 0.12.

### 1. Windows

**The question.** Does termlens run on Windows, and which waits work there? (#149, #978)

**What was measured.** A console stands between the program and termlens there, and there
are two. `tests/conpty_probe.rs` sends 21 sequences through each and counts those that
arrive as they were written:

| Console | Windows Server 2022 | Windows Server 2025 | Windows 11 on ARM |
|---|---|---|---|
| the one that ships with Windows | 7 | 5 | 5 |
| Microsoft's newer one, 1.25.261218001 | 21 | 21 | 21 |

Windows' own draws the output on a screen of its own and sends its drawing. So it loses
some sequences, writes others in another way, and closes a marked frame before its
content. [DESIGN.md](DESIGN.md) has the details.

The mouse was measured by itself, because a program that reads no input has none:

| Does a test learn that the program wants the mouse, and do clicks arrive? | Windows' own, Server 2022 | Windows' own, Server 2025 and Windows 11 | the newer one |
|---|---|---|---|
| a program with crossterm, which asks Windows for it | no | yes | yes |
| one that writes the modes and reads escape sequences | yes | yes | yes |

**The decision.** Windows is supported with either console. With Windows' own, for
everything that survives its drawing: text, colours, the cursor, the title, links, the
clipboard, a resize, typed input, the mouse, and the waits except `wait_frame`. CI holds
that on Server 2025, and Server 2022 has less. With the newer one, for the rest too.
[LIMITATIONS.md](LIMITATIONS.md#windows) has a table with each method.

termlens knows the newer one by what it says first, and not by its files. So a later
Windows that ships with it is supported in the same way. The crate does not contain it and
downloads nothing. A change in what a console does is a change to this section, and no
fault of termlens.

### 2. The emulator

**The question.** Does `vt100` stay, or does `wezterm-term` or `alacritty_terminal` take
its place? (#150)

**What was measured.** [BACKENDS.md](BACKENDS.md) compares the three. What decided it:

- `wezterm-term` is not on crates.io, and a published crate cannot depend on it.
- `alacritty_terminal` does not know blinking text. It brings 27 other crates, where
  `vt100` brings 5, and its `rust-version` moves with the Alacritty program.

**The decision.** `vt100` stays. What it does not do, termlens does in front of it or, since
0.12, in its own copy. The trait `Emulator` is the place where another one could come in.
BACKENDS.md says what would reopen the question.

**Since 0.12 its source is a part of termlens** (#987). The crate `vt100` asks for a
version of `unicode-width` that `ratatui` 0.29 does not allow, and so termlens could not be
added beside it. [DESIGN.md](DESIGN.md#4-the-emulator) has the reasons and the price.
Nothing public changed with it, because no type of `vt100` was ever in the API.

### 3. Colours in the history

**The question.** What is a row that has scrolled away: text, or cells with their
colours? (#146) With text alone, a test that looks whether a password is hidden passes
once the row has scrolled away.

**What was measured.** 20,000 lines through a screen of 80x24 took 40 ms with text and
about 90 ms with cells (release build, the ignored test in `tests/styled_history.rs`).

**The decision.** Text by default, and cells with `scrollback_styles(true)`. Who never
scrolls should not pay, and the one test that needs it can ask. `scrollback_cell` and
`styled_scrollback` read them, and `locate` says whether a text is in the window or in the
history.
