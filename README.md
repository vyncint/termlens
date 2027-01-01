# termlens

**Integration testing for terminal programs, the way you would test a web
app.** termlens spawns your real binary in a real pseudo-terminal, renders
its output through a VT emulator into an in-memory screen grid, and lets a
test wait on, assert against and snapshot that grid — what a user would
*see*, not the bytes that produced it. It can
[test a program written in any language](https://github.com/vyncint/termlens/blob/main/docs/ANY-LANGUAGE.md).

[![CI](https://github.com/vyncint/termlens/actions/workflows/ci.yml/badge.svg)](https://github.com/vyncint/termlens/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/termlens.svg)](https://crates.io/crates/termlens)
[![docs.rs](https://img.shields.io/docsrs/termlens)](https://docs.rs/termlens)
[![MSRV](https://img.shields.io/badge/MSRV-1.85-blue)](#stability-and-versioning)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Ratatui's [snapshot-testing recipe](https://ratatui.rs/recipes/testing/snapshots/)
includes a termlens example for testing a compiled application through a PTY.
Use it alongside `TestBackend` snapshots to cover interactions and process
behaviour.

## Why

An in-process widget test renders your `draw` function into a buffer. It is
fast and precise, and it cannot see anything between `draw` and the user's
eyes. termlens is the second layer, for a small number of end-to-end flows
through the real binary:

- **Terminal state** — the alternate screen entered and left, the cursor
  restored after `q` or a panic, the VT modes the application turned on and
  whether it turned them off. (termlens does not inspect PTY raw mode
  directly; to check that a program restored line editing and echo, run it
  under `sh -c 'myapp; stty -a'` and look for `icanon` without a leading `-`.)
- **What is actually drawn** — box drawing, colours, wide characters, a
  password field that is *concealed* rather than printed in clear, a stray
  `println!` or panic message that never went through the framework.
- **Real input and real signals** — keys, mouse and paste encoded exactly as
  the terminal encodes them under the modes the application enabled; a
  `SIGWINCH` that the application must survive.
- **Behaviour that changes no cell** — a repaint that drew nothing, a bell on
  a rejected key, an image that went out as pixels when it should have been
  text.

Every wait is deadline-bounded, and every failed wait carries the screen: a
CI log shows what the application was displaying, not `assertion failed:
false`.

## Quick start

One small program and its test, from an empty folder:

```sh
cargo new hello
cd hello
cargo add --dev termlens
cargo install cargo-insta
```

The last line is needed once: `cargo insta` shows snapshots and accepts them.

> **Using `ratatui = "0.29"`?** `ratatui 0.29.0` pins `unicode-width = "=0.2.0"`,
> while `termlens` (via `vt100`) needs `^0.2.2`, so `cargo add --dev termlens`
> fails with:
>
> ```text
> error: failed to select a version for `unicode-width`.
>     ... required by package `termlens`
> versions that meet the requirements `^0.2.2` are: 0.2.3, 0.2.2
> all possible versions conflict with previously selected packages
>   previously selected package `unicode-width v0.2.0`
>     ... which satisfies dependency `unicode-width = "=0.2.0"` of package `ratatui v0.29.0`
> ```
>
> The line stays in `Cargo.toml`, so take it out again. `ratatui` 0.28 and 0.30
> are unaffected. On 0.29, keep the tests in a separate package beside the
> application with an empty `[workspace]` so it gets its own lockfile
> ([#987](https://github.com/vyncint/termlens/issues/987)):
>
> ```toml
> # e2e/Cargo.toml
> [package]
> name = "e2e"
> version = "0.0.0"
> edition = "2021"
>
> [dev-dependencies]
> termlens = "0.11"
>
> [workspace]
> ```
>
> Build the app first and run `cargo test --manifest-path e2e/Cargo.toml`,
> spawning the built binary with `Terminal::builder().size(80, 24).env_clear().spawn(concat!(env!("CARGO_MANIFEST_DIR"), "/../target/debug/myapp"))?`
> (`bin!` only works in the package that owns the binary).

`src/main.rs`, the program:

```rust
use std::io::{self, Write};

fn main() -> io::Result<()> {
    print!("What is your name? ");
    io::stdout().flush()?;
    let mut name = String::new();
    io::stdin().read_line(&mut name)?;
    println!("\x1b[1;32mHello, {}!\x1b[0m", name.trim());
    Ok(())
}
```

`tests/screen.rs`, the test. It has to be in `tests/`, not in `src/`:

```rust
use termlens::Key;

#[test]
fn greets_by_name() -> termlens::Result<()> {
    // Starts the program `hello` of this package in a terminal of 40 columns and 4 rows.
    let mut t = termlens::bin!("hello", size(40, 4))?;

    t.wait_until(|s| s.contains("What is your name?"))?;
    t.send_str("Ada")?;
    t.send(Key::Enter)?;

    // Wait for the answer, then compare the whole screen with the saved one.
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("Hello, Ada!"));

    let status = t.wait_exit()?;
    assert!(status.success(), "{status}");
    Ok(())
}
```

**The first `cargo test` is red: there is no saved screen yet.** It shows the
screen it found, with its colours below the text:

```text
size: 40x4  cursor: 2,0
What is your name? Ada
Hello, Ada!



styles:
1: 0-10 fg=2 bold
```

Rows and columns count from 0: the cursor is in row 2, column 0, and in row 1
the columns 0 to 10 have colour 2, which is green, and are bold.

If that is what you want to see, accept it with `cargo insta review`. From
then on `cargo test` is green, and it turns red when the screen changes.
Commit the new file under `tests/snapshots/` together with the test.

```mermaid
flowchart LR
  a["cargo test<br/>red: the screen is new"] --> b["cargo insta review<br/>look, then accept"]
  b --> c["cargo test<br/>green"]
  c --> d["you change<br/>the program"]
  d --> e["cargo test<br/>red: shows the difference"]
  e -->|"the new look is right"| b
  e -->|"it is a mistake"| f["repair<br/>the program"]
  f --> c
```

If the text that the test waits for is gone, the wait itself fails and shows
the screen, and there is no snapshot to review. Correct the text in the test,
or the program.

What you will need next:

| To | Write |
| --- | --- |
| press a key and wait for its effect | `t.wait_until(\|s\| s.contains("> First"))?;`<br>`t.send(Key::Down)?;`<br>`t.wait_until(\|s\| s.contains("> Second"))?;` |
| give the program arguments | `termlens::bin!("hello", args(["--demo"]))?` |
| use another size, and set a variable | `termlens::bin!("hello", size(120, 40), env("NO_COLOR", "1"))?` |
| test a program that is not in your package | `termlens::Terminal::builder().arg("--version").spawn("git")?` |

- **Wait for the program's first screen before you send the first key.** Until
  the program has set up its terminal, keys go wrong on Linux and macOS: Enter
  arrives as Ctrl+J, Backspace is lost, and Ctrl+C ends the program.
- **`bin!` starts the program in a terminal of 80 columns and 24 rows and gives
  every wait five seconds.** Any method of the builder can follow the name, such
  as `timeout(Duration::from_secs(20))` or `current_dir("demo")`.
- **`bin!` keeps your own variables away from the program.** It sees `TERM`,
  `SHELL` and what you set with `env`, so no `PATH` and no `HOME`.
  `Terminal::builder()` passes your variables on unless you call `env_clear()`.
- **A test may end while the program is still running.** The program is stopped
  with it.

Optional features: `decode` (inline images as pixels), `regex` (patterns over
screen rows), `serde` (a `Screen` as JSON). `insta` is on by default and
provides `assert_screen_snapshot!`.

## How it works

```mermaid
flowchart LR
  subgraph yours["your test · cargo test"]
    test["test function<br/>drive · wait · assert"]
  end
  subgraph lens["termlens"]
    direction TB
    api["Terminal<br/>send · click · paste · resize<br/>wait_until · wait_frame · snapshot_after"]
    reader["reader thread<br/>drains the PTY continuously<br/>answers the queries a terminal answers"]
    emu["VT emulator<br/>vt100 behind a small internal trait"]
    screen["Screen<br/>immutable snapshot — cells · styles · cursor<br/>modes · counters · images"]
    api --- reader
    reader -->|"under one lock"| emu
    emu -->|"snapshot"| screen
  end
  subgraph os["kernel"]
    pty["PTY<br/>line discipline · SIGWINCH on resize"]
  end
  app["your application, unmodified<br/>it believes it owns a terminal"]

  test -->|"keys · mouse · paste · resize"| api
  api -->|"xterm byte sequences"| pty
  pty <-->|"stdin · stdout"| app
  pty -->|"bytes"| reader
  screen -->|"predicates · insta snapshots<br/>the screen inside every timeout"| test

  classDef lens fill:#1f6feb,stroke:#0d419d,color:#ffffff,stroke-width:1px
  classDef yours fill:#57606a,stroke:#32383f,color:#ffffff,stroke-width:1px
  classDef os fill:#9a6700,stroke:#7d4e00,color:#ffffff,stroke-width:1px
  class api,reader,emu,screen lens
  class test,app yours
  class pty os
  style yours fill:none,stroke:#8b949e,stroke-dasharray:4 3
  style lens fill:none,stroke:#1f6feb
  style os fill:none,stroke:#9a6700,stroke-dasharray:4 3
```

Four layers. A **reader thread** drains the PTY into the emulator
continuously, so the kernel buffer never fills and stalls the application,
and no output is lost between assertions. It also **answers the queries a
real terminal answers** — cursor position, device attributes, window size,
background colour, `DECRQM` mode probes, `XTGETTCAP` — so
capability-probing applications run instead of hanging; anything left
unanswered is named inside the next timeout. Every **`Screen`** is an
immutable snapshot taken under the same lock the reader writes through, so
an assertion sees one consistent instant. The emulator sits behind a small
internal trait; `vt100` is the backend, with a second parser recovering the
three style attributes it drops (blink, conceal, strikethrough). The
mechanics, and the reasoning behind each decision, are in
[docs/DESIGN.md](https://github.com/vyncint/termlens/blob/main/docs/DESIGN.md).

## Waiting without flakes

PTYs are asynchronous. No wait in termlens is a sleep: each one returns what
you asked for as soon as it is there. Otherwise it fails with an error that
carries the screen, at the deadline or as soon as the program has ended.

**Which wait?** Start from what you want to check:

```mermaid
flowchart TD
  q{"What do you want<br/>to check?"}
  q -->|"one fact: a text,<br/>a colour, the cursor"| until["wait_until(…)"]
  q -->|"the whole picture"| still{"Does the screen<br/>stand still?"}
  still -->|"yes"| after["snapshot_after(…)<br/>or assert_screen_snapshot!"]
  still -->|"no: a spinner,<br/>a fast clock"| mask["wait_until(…),<br/>then mask what moves"]
  q -->|"that it redraws<br/>after a resize"| resize["resize_and_wait(…)"]
  q -->|"that it ended"| exit["wait_exit()"]
```

The choice matters because a program draws a screen piece by piece. Here one
draws three lines, 40 ms apart:

```text
time      0 ms          40 ms         80 ms                    180 ms
program   draws title   draws list    draws status             (nothing more)
          |                           |                        |
          |                           |                        +- snapshot_after(title): all three lines,
          |                           |                           because nothing changed for 100 ms
          |                           +- wait_until(status): all three lines
          +- wait_until(title): only the title. A snapshot now is half a picture.
```

| Call | Resolves when | Reach for it when |
| --- | --- | --- |
| `wait_until(pred)` | `pred(&screen)` is true — re-checked on every chunk of output | content appears; the default |
| `wait_frame(pred)` | a **complete** DEC 2026 frame satisfies `pred`; returns that frame, and each call sees a frame no earlier call did | the application brackets repaints in synchronized updates (crossterm's `BeginSynchronizedUpdate`) |
| `snapshot_after(pred)` | `pred` holds and the picture has then held still; returns that screen | a whole-screen snapshot — what `assert_screen_snapshot!` uses |
| `wait_stable(quiet)` | no cell, cursor or size change for `quiet`; returns the screen | settling after a resize, or without a predicate |
| `resize_and_wait(cols, rows, pred)` | after the resize, the application has drawn (a printable character, or a changed cell) and `pred` holds; returns that screen | a resize: on Linux and macOS the old screen, still on the grid at the new size, cannot satisfy it, and output that draws nothing (a cursor hide, a query) does not count; on Windows ConPTY repaints the old screen after the resize, so name what only the new layout has |
| `wait_idle(quiet)` | no **bytes** for `quiet`, not mid-sequence, no update open | output silence is itself the fact; a heuristic, and documented as one |
| `wait_exit()` | the process ended; returns its `ExitStatus` | the end of a test in which the program quits |

**To test a resize**, first show that the application is listening: press a
key and wait for its effect. With crossterm, an application hears of a new
size only once it looks for events, a moment after its first screen, and a
resize before that is lost. Then:

| You want | Write |
| --- | --- |
| a snapshot of the new layout | `t.resize(60, 14)?;`<br>`termlens::assert_screen_snapshot!(t, after = \|s\| s.contains("60x14"));` |
| one fact about the new layout | `t.resize_and_wait(60, 14, \|s\| s.contains("60x14") && s.contains("q quits"))?;`<br>with the text that is drawn last. The wait returns the first screen on which the condition is true, and the rest of the picture may still be on its way. |

Every wait has a `_for(…, timeout)` twin for one slow step. Input calls are
bounded too: typing into an application that has stopped reading, or into a
child that has exited, is an error carrying the screen rather than a hang.
On Linux and macOS a wait that times out also says how many bytes of input
the application left unread, when it left any; past the 4 KiB the Linux
line discipline's read buffer holds, it says "at least" that many.

**Three rules keep a test from being flaky:**

1. **Ask for everything about one moment in one wait.**
   `wait_until(|s| s.contains("NORMAL") && s.contains("1/10"))`, and not a
   wait followed by an `assert!`.
2. **Wait for what is drawn last,** usually the status line at the bottom.
3. **Let the screen come to rest before you compare all of it.**
   `snapshot_after(pred)` and `assert_screen_snapshot!` do that for you: they
   wait until nothing has changed for 100 ms, and use that screen.
   `snapshot_after` is all three rules in one call.

On a large screen, `wait_stable` and its siblings have limits in a debug
build that a release build does not — a repaint that keeps the reader
busy may not settle, and a picture shown briefly between longer showings
of another may be missed ([docs/LIMITATIONS.md](https://github.com/vyncint/termlens/blob/main/docs/LIMITATIONS.md)
has the figures). A project need not run its tests with `--release` to
lift them: Cargo can optimize single dependencies, in the `Cargo.toml`
of the workspace root —

```toml
[profile.dev.package.termlens]
opt-level = 3
[profile.dev.package.vt100]
opt-level = 3
```

This holds for `cargo test` too, whose profile inherits from `dev`, and
the project's own code stays unoptimized.

### When the screen does not stand still

**A spinner or a fast clock,** one that moves more often than every 100 ms,
never comes to rest, so `snapshot_after` ends in a timeout. Wait for what you
need, keep the screen on which the condition was true, and mask what moves:

```rust
let mut seen = None;
t.wait_until(|s| {
    let ready = s.contains("tick ") && s.contains("q quits");
    if ready {
        seen = Some(s.clone());
    }
    ready
})?;
let screen = seen.expect("the wait returned");
let (row, col) = screen.find("tick ").expect("the clock");
// Columns first, then rows. Masked cells become blanks.
let screen = screen.mask_rect(col + 5..col + 11, row..row + 1);
termlens::assert_screen_snapshot!(&screen);
```

**Something that is visible only for a short time,** like "Saving…":
`wait_until` sees it as long as the program pauses after drawing it. A text
that is overwritten at once can be missed.

```rust
t.wait_until(|s| s.contains("Saving"))?;
```

**A picture of such a moment:** `snapshot_after`, and the macro built on it,
ask for 100 ms of rest. Where the moment has a spinner, or is shorter than
that, they return a later screen, without a hint. Keep the screen that the
condition saw:

```rust
let mut saving = None;
t.wait_until(|s| {
    let shown = s.contains("Saving");
    if shown {
        saving = Some(s.clone());
    }
    shown
})?;
termlens::assert_screen_snapshot!(&saving.expect("the wait returned"));
```

## Snapshots that survive volatile content

A clock in the title bar or a PID in the status line would break a snapshot
on every run, and a text filter over the rendering shifts every column after
it. Mask the **grid** instead — width, styles and cursor stay put. The recipe
below needs a screen that stands still for 100 ms; for one that does not, see
[When the screen does not stand still](#when-the-screen-does-not-stand-still).

```rust
let s = t.snapshot_after(|s| s.contains("Ready"))?;
// A place: from column 70 to the edge, in the first row.
termlens::assert_screen_snapshot!(&s.mask_rect(70.., ..1));
// A pattern, such as any time of day:
let clock = regex::Regex::new(r"\d\d:\d\d:\d\d").expect("a valid pattern");
termlens::assert_screen_snapshot!(&s.mask_matches(&clock, '▒'));
// A text the test knows, such as the folder it made for this run:
termlens::assert_screen_snapshot!(&s.mask_matching("/tmp/demo-4711", '▒'));
```

The pattern needs the feature and the crate of that name:
`cargo add --dev termlens --features regex` and `cargo add --dev regex`. A
mask that finds nothing changes nothing, so look at the first snapshot.

`Screen::diff(&other)` reports what changed between two screens cell by
cell — `changed_rows()`, `style_changes()`, and a rendering of only the rows
that changed; `Screen::parse` reads a saved snapshot back, so the text
termlens prints — the block a wait error leaves in a log, what `termlens
inspect` writes to stdout, the body of an insta `.snap` below its `---`
header — is also its input format. The `termlens` command reads a whole
`.snap`, header included.

## What a test can see

| Question | Accessors |
| --- | --- |
| What does the user see? | `text()`, `row_text(row)`, `cell(row, col)`, `contains`, `find`, `find_all`; with `regex`: `matches`, `find_match`, `wait_until_matches` |
| Is it styled as claimed? | `cell(row, col).unwrap().style()` — colours, bold/dim, italic, underline, reverse, **blink**, **conceal**, **strikethrough**; `find_all_styled("beta", \|c\| c.style().reverse)` finds a text in one style (which `beta` is the selected one), `runs_where(\|c\| c.style().bold)` the stretches a style covers, with their text |
| Where is the cursor, and what shape? | `cursor()`, `cursor_visible()`, `cursor_shape()`, `cursor_blink()` |
| Which modes did the application turn on? | `alternate_screen()`, `bracketed_paste()`, `mouse_mode()`, `focus_events()`, `application_cursor()`, `insert_mode()` |
| What did it tell the terminal out of band? | `title()`, `clipboard()` (`OSC 52`), `links()` (`OSC 8`) |
| Did something happen that changed no cell? | `repaints()`, `bells()`, `visual_bells()`, `graphics()`, `frame_timings()` |
| What scrolled off? | `scrollback_text()`, `full_text()`, `locate(needle)`, `logical_text()`, `row_wrapped(row)` |
| Did the emulator understand everything it was sent? | `unsupported()` — every sequence it did not implement, so a plausible grid can be told from a right one (a `ratatui` 0.30 app resets underline colour on every frame, so `s.unsupported()` is `["^[[59m"]`, not empty — pin it with `assert_eq!(s.unsupported(), ["^[[59m"])`) |

**Input is mode-aware.** `send(Key)`, modifier chords, `paste`, `click`,
`drag` (one motion per cell crossed), `mouse_move` (a hover) with
`mouse_down`/`mouse_up` (a gesture a step at a time), `scroll` with
modifiers, `focus_in`/`focus_out`, `resize` and `signal` are encoded
exactly as the application configured its terminal — SGR mouse, bracketed
paste, DECCKM — because the emulator knows which modes it enabled.

**Images are captured, not composited.** `graphics()` reports every kitty
and sixel transmission — placement, declared size and cell extent, format,
id — and with the `decode` feature a payload decodes into a `Bitmap`:

```rust
let seen = screen.graphics();
let image = seen.last().expect("the chart went out as an image");
assert_eq!(image.cells(), Some((106, 7)));       // on the cells reserved
assert_eq!(image.at(), (4, 5));                  // at the grid's origin
let bitmap = image.decode().expect("the payload decodes"); // DecodeError: no `?`
assert_eq!(bitmap.pixel(9, 9), Some([0x39, 0xd3, 0x53, 0xff]));
```

**Scrollback is retained** (1,000 rows by default, or as many as
`scrollback(rows)` says; text only unless `scrollback_styles(true)`), so
pagers and log views that hand finished output back to the terminal stay
testable.

## Command line and CI

`cargo install termlens-cli --locked` gives the same harness as a command:

```sh
termlens inspect --size 120x40 myapp     # run a program, print its screen
termlens inspect --press "?" myapp       # …the one behind a key
termlens diff old.snap new.snap.new      # the cell diff; exit 1 if anything changed
termlens render --svg failing.snap       # a saved screen as SVG, HTML, ANSI, JSON or text
termlens render --svg --out shot.svg -   # …to a file, from a screen on stdin
```

[The command's page](https://github.com/vyncint/termlens/blob/main/crates/termlens-cli/README.md)
has examples with their output, every option and how to read a saved screen.

In CI, set `TERMLENS_ARTIFACT_DIR` on the test step and every screen a
failing wait embeds is also written there. Make it an absolute path:
`cargo test` runs each test binary in its own package's directory, so a
relative one lands in each crate's directory, and the report finds none
of them (it warns when given one). Set `INSTA_UPDATE: new` beside
it: insta's default writes no `.snap.new` when `CI` is set, and GitHub sets
`CI` on every runner. The report action then puts those screens, and every
`.snap.new` with its diff, into the pull request's step summary (inline
snapshots are not rendered):

```yaml
- run: cargo test
  env:
    TERMLENS_ARTIFACT_DIR: ${{ runner.temp }}/termlens
    INSTA_UPDATE: new
- uses: vyncint/termlens/.github/actions/report@v0.11.16
  if: failure()
  with:
    artifact-dir: ${{ runner.temp }}/termlens   # a step's env: reaches that step only
    name: termlens-report-${{ matrix.os }}      # one artifact per matrix leg
```

The screens are text on the run's summary page, and coloured pictures (SVG,
HTML) in a download on the same page.
[The action's page](https://github.com/vyncint/termlens/blob/main/.github/actions/report/README.md)
shows what you get, a whole workflow and where to click.

The report step cannot see the test step's `env:`, so it is told the
directory with `artifact-dir:`; leave that out only when
`TERMLENS_ARTIFACT_DIR` is set for the whole job. Each matrix leg needs an
artifact `name:` of its own: upload-artifact refuses a second artifact of
the same name in one run, so with one name only one failing leg's screens
are kept.

**Use test data you can publish.** A password drawn with SGR 8 looks
blank in SVG and HTML, but its characters survive in plain text, failure
messages and ANSI output. Screen JSON can also contain clipboard writes
(OSC 52), the window title, link destinations and unsupported sequences.
Input diagnostics and recording headers can include the command line.
GitHub's secret masking in logs does not extend to uploaded artifacts.

The GitHub Actions runner can interpret a row starting with `::error::`
or `::add-mask::` as a workflow command. Before printing untrusted rows,
emit `::stop-commands::TOKEN` on its own line, then `::TOKEN::` on a new
line afterwards. Use a fresh, unpredictable token for each run.

## Comparison

| Tool | Real PTY | Screen grid | Snapshots | Notes |
| --- | :-: | :-: | :-: | --- |
| **termlens** | ✔ | ✔ | ✔ | this crate |
| [rexpect] / [expectrl] | ✔ | ✗ | ✗ | stream matching; termlens's `regex` feature offers `wait_until_matches` over a *row of the screen* |
| [term-transcript] | ✗ | ~ | SVG | transcripts for documentation, not assertions |
| ratatui `TestBackend` | ✗ | ✔ | ~ | in-process: the real binary, the PTY layer and non-ratatui output stay untested |
| [teatest] (Go) | ✔ | ✔ | ✔ | the same idea for Bubble Tea |

`TestBackend` is the right tool for layout and rendering logic, and
termlens does not replace it. What it structurally cannot observe, and the
termlens assertion that does:

| Invisible to `TestBackend` | The assertion that sees it |
| --- | --- |
| alternate-screen entry and exit | `t.wait_until(\|s\| s.alternate_screen())`, and `!alternate_screen()` after `q` (this checks the alternate screen, not PTY raw mode; to verify raw mode was cleared on Unix, run `sh -c 'myapp; stty -a'` and check for `icanon` without a leading `-`) |
| a resize reaching the application | `t.resize_and_wait(60, 14, \|s\| s.contains("60x14") && s.contains("q quits"))?` |
| output outside ratatui — a `println!`, a logger, a panic | `s.contains("panicked")`, or a snapshot of the whole grid |
| a torn frame, in an application that emits DEC 2026 synchronized updates (stock ratatui does not) | `wait_frame` returns complete DEC 2026 frames only |
| capability probes and the modes they turn on | `answer_queries` replies as a terminal would; `s.mouse_mode()`, `s.bracketed_paste()` say what was asked for |
| mouse and paste bytes under the enabled modes | `t.click(col, row)`, `t.scroll(…)`, `t.paste(…)` encode for the mode the app turned on |
| a masked field that is really printed in clear | `cell.style().conceal` — identical text, different picture |
| the terminal state after exit | `t.wait_exit()?` then `t.screen()`: `!alternate_screen()`, cursor visible again |

`fixtures/ratatui-app` is the worked example: one `draw` rendered through
the PTY by termlens and in-process by `TestBackend`, diffed cell by cell
with `Screen::diff` at two sizes with a resize between. Where they disagree,
the bug is in the terminal layer — the layer nothing else tests.

## Platform support

On Windows a console stands between your application and termlens, and there
are two. The one that ships with Windows draws the application's output itself
and passes only its drawing on. Microsoft's newer one, a separate download,
passes the output on as the application wrote it.

| | Linux | macOS | Windows, its own console | Windows, the newer console |
| --- | :-: | :-: | :-: | :-: |
| Screens: text, styles, cursor, title, links, resize, typed input, `wait_until` / `wait_stable` / `snapshot_after`, `bin!` | ✔ | ✔ | ✔ | ✔ |
| Frames: `wait_frame`, `frame_timings`, `record` | ✔ | ✔ | — | ✔ |
| Graphics, mouse modes, focus events, and answers to what the application asks the terminal | ✔ | ✔ | — | ✔ |
| `Terminal::signal` | ✔ | ✔ | — | — |

In a GitHub workflow one line brings the newer console. Put it before the step
that runs the tests:

```yaml
- uses: vyncint/termlens/.github/actions/conpty@v0.12.0
```

On Linux and macOS it does nothing.
[Its page](https://github.com/vyncint/termlens/blob/main/.github/actions/conpty/README.md)
has a whole workflow, and the same thing for your own machine. Without the
newer console termlens works with the one Windows has, as before.

termlens runs its own suite on Windows with each of the two, and a pull
request needs both to pass. What was measured is in
[docs/STABILITY.md](https://github.com/vyncint/termlens/blob/main/docs/STABILITY.md) §1,
and what each of them cannot do in
[docs/LIMITATIONS.md](https://github.com/vyncint/termlens/blob/main/docs/LIMITATIONS.md#windows).

## Stability and versioning

**0.11.0 is the stability candidate**: from that release no promised item
changes incompatibly before 1.0. A change that must break one ships as a
new candidate (0.12.0) with a migration table and restarts the observation
window of the [1.0 readiness criteria](https://github.com/vyncint/termlens/blob/main/docs/STABILITY.md#the-10-readiness-criteria);
a patch release does not. 1.0 follows those criteria, not a date.

[docs/STABILITY.md](https://github.com/vyncint/termlens/blob/main/docs/STABILITY.md)
states what is promised — the documented public API in every supported
feature configuration, the snapshot text format, the versioned JSON, the
CLI's commands, flags, exit codes and input formats — which job or test
checks each part, what follows a dependency's versioning instead, and what
is deliberately not promised; and the three decisions, with their
measurements, that 1.0 rests on.

**MSRV is Rust 1.85**. The `vt100` backend needs it, and so do the
dependencies of the default `insta` feature. CI checks it against the
committed lockfile, and a bump is a minor release. The `ratatui-app`
fixture alone needs 1.88 and is not part of the published crate.

## Limitations

The short list; the full one, with the reason behind each entry, is
[docs/LIMITATIONS.md](https://github.com/vyncint/termlens/blob/main/docs/LIMITATIONS.md).

- Terminal dimensions are 2–1000 cells per axis.
- `wait_frame` needs the application to bracket repaints in DEC 2026
  synchronized updates; the last 8 completed frames are retained.
- Scrollback is bounded (1,000 rows by default, or as many as
  `scrollback(rows)` says), text-only unless asked, and **not reflowed** on
  resize.
- Graphics are captured and decodable, never composited onto the grid;
  PNG payloads are reported as unsupported rather than decoded.
- Hyperlinks are recorded as spans, not attributed to cells.
- Overline and double underline are not modelled; bold and dim are one
  intensity state.
- A child that writes and exits within its first milliseconds can lose
  output to PTY teardown (macOS especially); end such scripts with a `read`.

## For coding agents

Agents write terminal tests badly in predictable ways — a `sleep` where a
wait belongs, a snapshot taken mid-repaint, `(row, col)` handed to a method
that wants `(col, row)`. [`skills/termlens/SKILL.md`](https://github.com/vyncint/termlens/blob/main/skills/termlens/SKILL.md)
is the counter to each: the model, the rules, the API on one page and five
recipes. Every Rust block in it is compiled against the crate in CI.

```sh
mkdir -p ~/.claude/skills/termlens && curl -sSL https://raw.githubusercontent.com/vyncint/termlens/main/skills/termlens/SKILL.md -o ~/.claude/skills/termlens/SKILL.md
```

Other agents take the same file — a Cursor rule, or a reference from
`.github/copilot-instructions.md`.

## Documentation

| | |
| --- | --- |
| [docs/ANY-LANGUAGE.md](https://github.com/vyncint/termlens/blob/main/docs/ANY-LANGUAGE.md) | test a program in any language: Python, Go, C or anything else |
| [docs/CHEATSHEET.md](https://github.com/vyncint/termlens/blob/main/docs/CHEATSHEET.md) | keys, coordinates, colours, environment variables and defaults on one page |
| [docs/DESIGN.md](https://github.com/vyncint/termlens/blob/main/docs/DESIGN.md) | the four layers, wait semantics and the three rules, the snapshot text format, why the emulator is where it is |
| [docs/STABILITY.md](https://github.com/vyncint/termlens/blob/main/docs/STABILITY.md) | what 1.0 means, and what the promise covers |
| [docs/LIMITATIONS.md](https://github.com/vyncint/termlens/blob/main/docs/LIMITATIONS.md) | everything termlens does not model or claim, with reasons |
| [docs/BACKENDS.md](https://github.com/vyncint/termlens/blob/main/docs/BACKENDS.md) | the emulator comparison behind keeping `vt100` |
| [skills/termlens/SKILL.md](https://github.com/vyncint/termlens/blob/main/skills/termlens/SKILL.md) | the agent skill: rules, API cheat sheet, recipes |
| [CHANGELOG.md](https://github.com/vyncint/termlens/blob/main/CHANGELOG.md) | every release, breaking changes under **Changed** / **Removed** |
| [docs.rs](https://docs.rs/termlens) | the API reference |

## Contributing

Pull requests are welcome — [CONTRIBUTING.md](https://github.com/vyncint/termlens/blob/main/CONTRIBUTING.md) has the dev
setup, the testing policy and the DCO sign-off, and
[Where to start](https://github.com/vyncint/termlens/blob/main/CONTRIBUTING.md#where-to-start)
points at the `good first issue` label. Three things to know before
starting: every change lands with tests; anything touching wait semantics
must pass the 100-iteration [stress workflow](https://github.com/vyncint/termlens/blob/main/.github/workflows/stress.yml)
on Linux, macOS and Windows; snapshot updates are reviewed diffs
(`cargo insta review`), never blind accepts. Security reports go to
[SECURITY.md](https://github.com/vyncint/termlens/blob/main/SECURITY.md);
usage questions go to [Discussions Q&A](https://github.com/vyncint/termlens/discussions/new?category=q-a).

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/vyncint/termlens/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/vyncint/termlens/blob/main/LICENSE-MIT) at your option. Unless you explicitly state
otherwise, any contribution intentionally submitted for inclusion in the
work by you, as defined in the Apache-2.0 license, shall be dual licensed as
above, without any additional terms or conditions.

[rexpect]: https://crates.io/crates/rexpect
[expectrl]: https://crates.io/crates/expectrl
[term-transcript]: https://crates.io/crates/term-transcript
[teatest]: https://github.com/charmbracelet/x/tree/main/exp/teatest
