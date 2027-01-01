# What 1.0 means

termlens is `0.x`. Until 0.11 every minor was allowed to break a consumer;
**from 0.11.0, the stability candidate, no promised item changes
incompatibly before 1.0** — the promise is the last section of this page.
1.0 is not a feature list — it is **three decisions written down with the
measurement that decided each**, plus that statement of which public items
the promise covers and what checks each part of it. A 1.0 tag requires all
three sections below to be filled in ([RELEASING.md](RELEASING.md) says
so), and each was allowed to come out *no*: an honest no is a 1.0 that
means something.

Decided in 0.10 (September 2026). The issue each was decided in links
back here.

On this page:
[1. Windows](#1-windows--screens-with-its-own-console-frames-with-the-newer-one-149-978) ·
[2. Backend](#2-backend--vt100-stays-its-source-inside-termlens-150-987) ·
[3. Styled history](#3-styled-history--a-knob-off-by-default-146) ·
[What the promise covers](#what-the-promise-covers) ·
[The 1.0 readiness criteria](#the-10-readiness-criteria)

## 1. Windows — screens with its own console, frames with the newer one (#149, #978)

**The question.** Does termlens run on Windows, and if so which of
`wait_until`, `wait_frame` and the query responder are supported there?

**The measurement.** On Windows a console stands between an application and
termlens, and there are two. `tests/conpty_probe.rs` sends twenty-one escape
sequences through each and counts those that arrive as they were written:

| Console | Windows Server 2022 | Windows Server 2025 | Windows 11 on ARM |
| --- | :-: | :-: | :-: |
| the one that ships with Windows | 7 | 5 | 5 |
| Microsoft's newer one, 1.25.261218001 | 21 | 21 | 21 |

Windows' own draws the output on a screen of its own and sends its drawing.
It eats some sequences (DA1, OSC 10/11, XTGETTCAP, DECRQM, mouse and focus
mode sets, kitty and sixel payloads, HTS/TBC), rewrites others to the same
effect (SGR reordered, OSC 2 as OSC 0, DEC graphics as UTF-8, a tab as `CUF`,
link ids of its own) and reorders one: a DEC 2026 bracket closes *before* the
content it wrapped. On Server 2022 it lets the OSC 11 query and the focus
mode sets pass, which makes the two more. The newer one sends the output as
it was written.

The program that sends the twenty-one reads no input. A program that does has
its mouse modes passed on, and was measured by itself (`what_becomes_of_the_mouse`):

| Does a test learn that the program has the mouse, and do clicks arrive? | own, Server 2022 | own, Server 2025 and Windows 11 | the newer one |
| --- | :-: | :-: | :-: |
| a program with crossterm, which asks with a console call | no | yes | yes |
| one that writes the modes and reads escape sequences | yes | yes | yes |

Both say something for themselves first and do not start the child until
their questions are answered. And on both a child's exit is not EOF on the
pipe. Until 0.11 this page counted six sequences with Windows' own console.
The sixth, `CSI 6 n`, was the console's own question (#978). The mechanics
are in [DESIGN.md](DESIGN.md) §1.

**The decision.** Windows is a supported platform with either console.

- **With Windows' own**, for what survives its drawing: the grid (text,
  cells, styles, cursor, wide characters, box drawing, title, links by URL,
  clipboard, bracketed paste, cursor shape, bell, the alternate screen),
  resize, typed input, the mouse, `wait_until`, `wait_stable`,
  `snapshot_after`, `wait_exit` and `bin!`. Not for `wait_frame`,
  `frame_timings`, `record`, graphics, the responder's outbound claims
  (`Graphics`, `background_rgb`, `foreground_rgb`, `cell_size`),
  `focus_events` and link ids. CI holds this on Server 2025. The console of
  Server 2022 tells neither the alternate screen nor the mouse of a program
  with crossterm.
- **With the newer one**, for all of that. termlens knows it by its first
  words and not by its files, so a later Windows that comes with it is
  supported in the same way (#978).
- **With neither** for what Windows itself does not have, such as
  `Terminal::signal`. [LIMITATIONS.md](LIMITATIONS.md#windows) has the whole
  list.

Without the newer console nothing is different from before. The crate does
not contain it and downloads nothing. Somebody who wants it puts it on PATH,
in CI with the [`conpty` action](../.github/actions/conpty/README.md).

Each test that one of them cannot honour is skipped there, with the reason in
its attribute (CONTRIBUTING §3). The jobs `windows` and
`windows-newer-console` run the whole suite on every pull request, and both
are required. The `windows` workflow runs the probe on demand. A change to
what a console does is a change to this section, not a bug in termlens.

## 2. Backend — `vt100` stays, its source inside termlens (#150, #987)

**The question.** Does the emulator behind the `Emulator` trait stay
`vt100`, or move to `wezterm-term` or `alacritty_terminal` — which would
retire the second parser that recovered blink, conceal and strikethrough
then, and give mouse modes and grapheme clusters a stronger footing?

**The measurement.** [BACKENDS.md](BACKENDS.md) holds the comparison:
attribute coverage, grapheme handling, mouse-mode fidelity, reflow,
dependency weight, MSRV, licence, publishability and maintenance cadence
of the three, against what the `Emulator` trait asks for. The numbers that
decided it: `wezterm-term` is not on crates.io (a git dependency cannot be
published, and `deny.toml` refuses it); `alacritty_terminal` tracks
conceal and strikethrough but **not blink**, so a swap leaves one attribute
to recover anyway, and brings 27 crates (an event loop, `polling`, `rustix`,
`signal-hook` — its tty half is not optional) against `vt100`'s 5, under a
single Apache-2.0 licence and an MSRV that moves with the Alacritty release
train.

**The decision.** `vt100` stays. What the backend does not do, termlens
does in front of it — character sets, tab stops, insert mode, the
unsupported-sequence record — on a staged stream. The trait remains the swap
point, and BACKENDS.md names what would reopen the question: a candidate that
is published, tracks all three attributes, and can be driven headless without
an event loop.

**What changed in 0.12 (January 2027).** termlens carries the source of
`vt100` 0.18.1 as a private module and no longer depends on the crate. The
comparison still says `vt100`; what it did not weigh is what a dependency
decides for the projects that use termlens. The crate asks for a
`unicode-width` that `ratatui` 0.29 does not allow, so termlens could not be
added beside it (#987). The copy also holds blink, conceal and strikethrough
itself, so the second parser is gone. [DESIGN.md](DESIGN.md) §4 has the
reasons and the cost, and [SECURITY.md](../SECURITY.md) says who watches the
crate's releases. Nothing public changes with it, since no type of `vt100` was
ever in the API.

## 3. Styled history — a knob, off by default (#146)

**The question.** What is a scrolled-off row: text, or cells with styles?
The assertion that a password is concealed silently degraded to text the
moment the screen filled.

**The measurement.** With history retained as cells, 20,000 lines
through an 80x24 screen cost about 90 ms against 40 ms text-only (release
build, `tests/styled_history.rs`'s ignored probe). The cost lands where a
suite feels it: every read that scrolls captures cells. A snapshot paid
one refcount per retained row too, until #856 shared the history between
snapshots in chunks of 256 rows.

**The decision.** History is text by default and cells on request:
`TerminalBuilder::scrollback_styles(true)` retains the styled rows, and
`Screen::scrollback_cell` and `styled_scrollback` read them back.
`Screen::locate` answers the
addressing half — grid or history, and honest that a history column is
the row's *as captured*, since history is not reflowed (the reason is
`Terminal::resize`'s: a record exists, and the cost is what decides it).
Off by default because a suite that never scrolls should not pay, and
because the one assertion that needs it can ask.

## What the promise covers

**0.11.0 is the stability candidate**: from that release no promised item
changes incompatibly before 1.0. A change that must break one ships as a
new candidate (0.12.0) with a migration table and restarts the observation
window of the [1.0 readiness criteria](https://github.com/vyncint/termlens/blob/main/docs/STABILITY.md#the-10-readiness-criteria);
a patch release does not. 1.0 follows those criteria, not a date.

The criteria are an external pilot, eight weeks of stable use counted from
its first green run, every maintained consumer on the candidate from
crates.io, and the daily fresh-install evidence. The README and the
CHANGELOG header carry the statement above in the same words, and
`.github/scripts/check-candidate-statement.sh` fails when one drifts.

Additive change is not a break: a new item, a new variant of a
`#[non_exhaustive]` enum such as `Error`, a new field of a
`#[non_exhaustive]` struct such as `Style` or of a variant of `Error`, a new
CLI flag, a new key in the JSON `state` object, and a new key in the JSON of
a style or a cell that is written only where it is set.

Every sentence below names the job or test that checks it, or says that
nothing does. The jobs are in `.github/workflows/ci.yml`; a sentence with
no check is a promise kept by review alone, and the list of those is meant
to be short.

### Promised

- **The documented public Rust API of every item termlens owns, in every
  supported feature configuration** — `default` (`insta`),
  `--no-default-features`, each single feature (`decode`, `regex`, `serde`)
  and all features together. Semver over all of it: an item is not removed,
  renamed, re-typed or moved behind a feature in any of those
  configurations without a new candidate. *Checked by* the `semver` and
  `features` jobs. The `semver` job (`.github/scripts/check-semver.sh`)
  runs cargo-semver-checks against the last published release, release
  type forced to `patch`, in each of those configurations: the default,
  explicit-only and all-features views, and `decode`, `regex` and `serde`
  each alone, read from the manifest so that a new feature joins them.
  While a declared break waits in the CHANGELOG for its release, every
  later pull request and push to `main` that declares nothing itself is
  checked again, with `patch`, against the commit it lands on, so the
  declared break carries no second one through.
  `tools/semver-gate-selftest/` proves the gate fails on a removed item, a
  gated item, an item moved from one feature to two, and a second break
  after a declared one. The `features` job builds and tests each reduced
  configuration for the library alone
  (`.github/scripts/check-feature-isolation.sh`). *Not checked, and said
  so:* a method whose signature changes under the same name — the 0.11
  change to `unsupported()` was exactly that, and cargo-semver-checks
  0.50.0 reported only the removed `unsupported_overflow()` beside it. That
  class is caught by the crate's own tests and every consumer's compile,
  and by review. Nor is the rest of a pull request that declares a break,
  by the `breaking` label or a `- **Breaking` bullet it adds: it runs with
  `--release-type major`, which accepts any break, so what else it breaks
  is for review, against the diagnostics its description pastes.
- **The [text format](SNAPSHOT-FORMAT.md#the-text-format) of a saved screen**,
  which `Screen::parse` reads back: the header, the grid, the `styles:` block
  and its tokens. A file written by any release from 0.10.1 on parses in every
  later release and renders back byte for byte, with one exception: a
  visible cursor in the pending-wrap column (`col == cols`), which releases
  up to 0.11.1 wrote, reads clamped onto the last cell, as the JSON reader
  has read it since 0.11.2, and renders back clamped (#643). *Checked by*
  `crates/termlens/tests/compat.rs` over the frozen corpus in
  `tests/compat/<version>/` — the definition of "the format stays valid" —
  and by `crates/termlens-cli/tests/cli.rs`, which renders every corpus
  file through the CLI.
- **The [JSON shape](SNAPSHOT-FORMAT.md#the-json-format)** (`serde` feature),
  format `1`.
  JSON written by 0.10 or later is readable by every later release; a new
  format number is a new candidate, never a silent change. The other way
  round, a release since 0.12.0 refuses by name a style or cell key that it
  does not know, rather than reading the picture without it. *Checked by* the
  same corpus test (every JSON twin reads as the same picture as its text
  and re-serialises to its own document, and the pending-wrap file the
  published 0.11.1 wrote still reads) and by `tests/export.rs`.
- **The CLI's contract**: the commands `inspect`, `diff` and `render`, their
  accepted flags, the exit-code meanings (0 done, 1 `diff` found a
  difference or `inspect` could not do a `--wait`, `--press` or `--type`, 2
  the tool could not run) and the saved-screen input formats
  — the text format with or without an insta header or a pre-0.11 `inspect`
  trailer, and the JSON. Flags may be added; `inspect`'s stdout is a saved
  screen. An input in the text format larger than 1 GiB is refused (#653),
  a size no release writes in it: the format holds the grid alone, and the
  largest screen termlens draws, 1000x1000 cells each styled differently,
  is about 110 MB. JSON has no size limit (#777): its history and images
  grow with `scrollback(n)` and `capture_graphics(n)`, so a release writes
  it at any length, and it is read as it arrives, holding memory in
  proportion to the screen and history it declares. *Checked by*
  `.github/scripts/check-cli-contract.sh` against the tree on every pull
  request (`test` job) and against the **published** binary on every
  release and every day (`install.yml`, `cli` job); the size rules by
  `crates/termlens-cli/tests/cli.rs` and the CLI's own unit tests.
- **The coordinate conventions**: `(row, col)` for cells, `(cols, rows)` for
  geometry, both zero-based. *Checked by* the crate's own suite; there is no
  separate gate, since every accessor test encodes them.
- **The platform list** of §1: Linux and macOS in full, and Windows for what
  the console there passes on, which is all of it with Microsoft's newer one.
  Each exclusion is named in [LIMITATIONS.md](LIMITATIONS.md). *Checked by*
  the `test` matrix and the required jobs `windows` and
  `windows-newer-console` on every pull request, and by `stress.yml` on all
  three systems, with each console, before a release.
- **The builder defaults and `TERMLENS_ARTIFACT_DIR`**: `TerminalBuilder`
  defaults to an `80x24` terminal, a `5 s` wait timeout, `1,000` rows of
  scrollback history and the test process's environment with
  `TERM=xterm-256color` and without `COLUMNS` and `LINES` (`bin!` applies
  `env_clear()`). When `TERMLENS_ARTIFACT_DIR` is set to a
  directory, failed waits and failed writes record their screens there.
  *Checked by* `the_builder_s_defaults_are_the_promised_ones` in
  `crates/termlens/src/terminal.rs`, and by `basic.rs` and `artifact.rs` in
  `crates/termlens/tests/`.
- **The MSRV policy**: `rust-version` in `Cargo.toml` is real for every
  supported feature configuration, and a bump is a minor release. *Checked
  by* the `msrv` job, which compiles the workspace, `-p termlens
  --all-features` and `-p termlens --no-default-features` at that toolchain
  against the committed lockfile.

### Third-party boundaries, named as such

Four things follow a dependency's versioning rather than termlens's, and
nothing else is delegated:

- the `termlens::insta` re-export and what `assert_screen_snapshot!`
  expands to follow **`insta`**'s versioning;
- the `regex::Regex` parameter type of `matches`, `find_match`,
  `find_all_matches`, `mask_matches`, `wait_until_matches` and
  `wait_until_matches_for` follows **`regex`**'s major version;
- the `Serialize`/`Deserialize` impls follow **`serde`** 1.x. The JSON
  *shape* does not: it is termlens's, format-numbered above;
- character display widths follow **`unicode-width`** in the version
  resolved by the consumer's lockfile, which may be any 0.2 (for example,
  1,029 characters changed width between `unicode-width` 0.2.2 and 0.2.3, so
  a `cargo update` can change a saved snapshot without a new termlens
  release).

### Not promised

- Human-readable prose: timeout and error messages (the prefixes in the
  skill's failure table, such as `timed out after` and
  `terminal closed (EOF)`, are kept; the rest is prose), `inspect`'s trailer,
  the painting of `termlens diff` on a terminal, `Debug` output.
- Internal representation: the `Emulator` trait and everything under
  `emu/`, the storage behind any accessor (which is why `unsupported()`
  returns a view), the fixtures.
- The *timing* of the heuristics, though not what their quiet time counts
  from (the last change or the last input, and not before the program has
  drawn something): `wait_idle`, `wait_stable` and
  `snapshot_after`'s settle are judgements about a quiet window; their
  shape is promised, their thresholds are not. The frame-history and
  record budgets keep their shape and their defaults may move.
- The SVG, HTML and ANSI renderings' exact bytes: what they show is what
  the screen shows, and the markup may change.

*Nothing checks these, by construction — they are the room the crate keeps
for itself.*

## The 1.0 readiness criteria

1.0 is tagged when **all** of the following hold, and not before. **No
calendar date is a criterion.**

1. **Contract published** — STABILITY.md states the promised API, feature
   configurations, formats, CLI contract, platform limits and MSRV policy,
   and every statement names the job or test that checks it.
2. **Enforcement proven** — the PR gate has been seen to fail on a
   deliberate break and on an item hidden behind a feature (the
   self-test), and has been green on every PR since the candidate.
3. **Consumers migrated** — every maintained downstream repository depends
   on the candidate from crates.io (no path or patch overrides) and has
   been green on it for the whole observation window.
4. **An external pilot** — at least one repository the maintainer does not
   own has tests on a published release candidate (`1.0.0-rc.N`) covering
   one real user flow, has caught at least one regression with them, and
   has run them in its own CI repeatedly. Internal green runs do not count.
5. **No known correctness blocker** in the promised scope.
6. **Eight weeks of stable pilot usage**, counted from the external
   pilot's first green run on the candidate — not from the candidate's
   publication date. Recorded here: pilot start, installed version,
   consumer SHA, runs, blockers, upgrades.
7. **Fresh-install evidence** — the daily `install.yml` (library and CLI)
   green throughout the window.

If a criterion cannot be met, this section records why, and 0.11 stays the
current release. A candidate that is never promoted is a smaller failure
than a 1.0 that is broken by 1.1.

The criteria were agreed in
[#335](https://github.com/vyncint/termlens/issues/335) and copied here as
they stood when it closed on 2026-09-16, because a closed issue is not
where anyone looks for a live requirement and cannot be amended as the
criteria move (#472). Two words changed with the move and none of the
meaning: criterion 6 and the paragraph above said *this issue*, and now
say *here* and *this section*. Change them here, in a pull request, so
the change is reviewed.
