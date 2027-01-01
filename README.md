# termlens

**Integration testing for terminal programs, the way you would test a web
app.** Your test starts the real program in a real terminal, presses keys, and
checks what a user would see:

<img src="https://raw.githubusercontent.com/vyncint/termlens/main/docs/images/myapp.svg" width="478" alt="A terminal with a list of three tasks. The first one, Buy milk, is highlighted. The line below the list names the keys.">

```rust
let mut t = termlens::bin!("myapp")?;            // start the program
t.wait_until(|s| s.contains("> Buy milk"))?;     // wait for its first screen
t.send(termlens::Key::Down)?;                    // press a key
t.wait_until(|s| s.contains("> Call Ada"))?;     // the highlight has moved
termlens::assert_screen_snapshot!(t);            // the rest is as it was saved
```

termlens starts the program in a pseudo-terminal (PTY), the same interface that
a terminal window gives it. It draws the output on a screen in memory, as a
terminal would. A test waits for what should be on that screen, checks it, and
compares it with a saved one: what a user would *see*, not the bytes that
produced it.

The program can be
[written in any language](https://github.com/vyncint/termlens/blob/main/docs/ANY-LANGUAGE.md).
A test starts the finished program, so it does not matter which libraries the
program uses, or in which version.

[![CI](https://github.com/vyncint/termlens/actions/workflows/ci.yml/badge.svg)](https://github.com/vyncint/termlens/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/termlens.svg)](https://crates.io/crates/termlens)
[![docs.rs](https://img.shields.io/docsrs/termlens)](https://docs.rs/termlens)
[![MSRV](https://img.shields.io/badge/MSRV-1.85-blue)](#stability-and-versioning)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

| You want to | Read |
| --- | --- |
| write your first test | the [Quick start](#quick-start): from an empty folder to a green test |
| copy a test that is close to yours | the [cookbook](https://github.com/vyncint/termlens/blob/main/docs/COOKBOOK.md): eleven everyday jobs, each with a complete test |
| test a program that is not written in Rust | [Test a program in any language](https://github.com/vyncint/termlens/blob/main/docs/ANY-LANGUAGE.md) |
| understand why a test failed | [When a test fails](https://github.com/vyncint/termlens/blob/main/docs/WHEN-A-TEST-FAILS.md): every message, what it means and what to do |
| look up a key, a colour, a default | the [cheat sheet](https://github.com/vyncint/termlens/blob/main/docs/CHEATSHEET.md) |
| look up a method | [docs.rs](https://docs.rs/termlens) |
| know whether something can be tested, also on Windows | [Limitations](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md) |
| test frames or pictures on Windows | the [conpty action](https://github.com/vyncint/termlens/blob/main/.github/actions/conpty/README.md): one line in a workflow, and the same for your own PC |
| know what each line of a saved screen means | [The format of a saved screen](https://github.com/vyncint/termlens/blob/main/docs/SNAPSHOT-FORMAT.md) |
| look at a program from the command line | the [`termlens` command](https://github.com/vyncint/termlens/blob/v0.11.16/crates/termlens-cli/README.md) |
| see the screens of a failed run on GitHub | the [report action](https://github.com/vyncint/termlens/blob/v0.11.16/.github/actions/report/README.md) |
| let a coding agent write the tests | the [skill](#for-coding-agents) |
| move to a new version | [Upgrading](https://github.com/vyncint/termlens/blob/main/docs/UPGRADING.md): what to change, before and now. Everything that is new is in the [changelog](https://github.com/vyncint/termlens/blob/v0.11.16/CHANGELOG.md) |
| know what stays the same between versions | [Stability](https://github.com/vyncint/termlens/blob/v0.11.16/docs/STABILITY.md) |
| see a larger example | [termlens-demo](https://github.com/vyncint/termlens-demo): a program with tabs, lists, a dialog and the mouse, and its tests |
| work on termlens itself | [Contributing](#contributing) and [Design](https://github.com/vyncint/termlens/blob/v0.11.16/docs/DESIGN.md) |

**On this page:**
[Why](#why) · [Quick start](#quick-start) ·
[When a test fails](#when-a-test-fails) · [How it works](#how-it-works) ·
[Waiting without flakes](#waiting-without-flakes) ·
[Snapshots that survive volatile content](#snapshots-that-survive-volatile-content) ·
[What a test can see](#what-a-test-can-see) ·
[Command line and CI](#command-line-and-ci) · [Comparison](#comparison) ·
[Platform support](#platform-support) ·
[Stability and versioning](#stability-and-versioning) ·
[Limitations](#limitations) · [For coding agents](#for-coding-agents) ·
[Contributing](#contributing) · [License](#license)

Ratatui's [snapshot-testing recipe](https://ratatui.rs/recipes/testing/snapshots/)
includes a termlens example for testing a compiled application through a PTY.
Use it alongside `TestBackend` snapshots to cover interactions and process
behaviour.

## Why

An in-process widget test renders your `draw` function into a buffer. It is
fast and precise, and it cannot see anything between `draw` and the user's
eyes. termlens is the second layer, for a small number of end-to-end flows
through the real binary:

- **Terminal state** — whether the application left the alternate screen, the
  second page that full-screen programs draw on. Whether the cursor is back
  after `q` or a panic, and whether the modes it turned on are off again.
  (termlens does not look at raw mode, in which a program reads each key by
  itself. To check that line editing and echo are back, run
  `sh -c 'myapp; stty -a'` and look for `icanon` without a leading `-`.)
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

> **Using `ratatui = "0.29"`?** You need termlens 0.12 or newer. With an older
> one, Cargo fails to select a version for `unicode-width`
> ([#987](https://github.com/vyncint/termlens/issues/987)).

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
screen it found, here with a note on each part:

```text
size: 40x4  cursor: 2,0        ← 40 columns, 4 rows; the cursor is in row 2, column 0
What is your name? Ada         ← row 0: rows and columns count from 0
Hello, Ada!                    ← row 1



styles:                        ← what is not plain text
1: 0-10 fg=2 bold              ← row 1, columns 0 to 10: colour 2, which is green, and bold
```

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

**[The cookbook](https://github.com/vyncint/termlens/blob/main/docs/COOKBOOK.md)
has eleven more tests to copy:** keys, a form, a password, colours, another size,
the mouse, a clock, a crash, kept settings, a program in another language.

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
- **A program finds your home folder without `HOME` too,** because the system
  knows it. If yours keeps settings or a history, give it a folder of its own:
  `env("HOME", dir)`. Recipe 10 of the cookbook shows how.
- **Tests can run at the same time,** as `cargo test` runs them. Each
  `Terminal` is a terminal of its own, with its own program. Only what the
  program itself shares is shared, such as a file that it writes.
- **A test may end while the program is still running.** The program is stopped
  with it.

Optional features: `decode` (inline images as pixels), `regex` (patterns over
screen rows), `serde` (a `Screen` as JSON). `insta` is on by default and
provides `assert_screen_snapshot!`.

## When a test fails

**The screen is not the saved one.** In this test, a key marked a task as done,
and the test waited for `(done)`. That came. But the program no longer counted
the open tasks, which nobody had thought of testing:

| Saved | Now |
| --- | --- |
| <img src="https://raw.githubusercontent.com/vyncint/termlens/main/docs/images/saved.svg" width="478" alt="The list of tasks. Call Ada is done, and the line at the top says 2 open."> | <img src="https://raw.githubusercontent.com/vyncint/termlens/main/docs/images/now.svg" width="478" alt="The same list, but the line at the top says 3 open. A red frame is around the 3."> |

`cargo test` prints the difference as text, and `cargo insta review` asks what
is right: the new screen, or the saved one.

**The text that a wait looks for does not come.** Then the wait fails at its
deadline, and the error says what it waited for and shows the screen that was
there instead. There is no snapshot to review. Correct the program, or the text
in the test.

**["When a test fails"](https://github.com/vyncint/termlens/blob/main/docs/WHEN-A-TEST-FAILS.md)
has all messages,** each with its reason and what to do. It also explains a
saved screen, and helps with a test that fails only now and then.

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

There are four layers:

- **`Terminal`** is what a test holds. Its keys, clicks, pastes and resizes go
  to the program through the PTY.
- **A reader thread** takes in all output as it comes, so the program never
  stands still because nobody reads, and nothing is lost between two checks. It
  also answers the questions that a real terminal answers, such as the cursor's
  position, the window's size and the background colour. So a program that asks
  first does not hang. What stays unanswered is named in the next timeout.
- **The emulator** turns the output into a picture, as a terminal does. It is the
  source of the crate [`vt100`](https://crates.io/crates/vt100) by Jesse Luehrs,
  which termlens carries inside. Blink, conceal and strikethrough were added.
- **A `Screen`** is one picture, and it never changes. It is taken while the
  reader waits, so everything in it belongs to one moment.

How each of them works, and why, is in
[docs/DESIGN.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/DESIGN.md).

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
| `wait_until(pred)` | `pred(&screen)` is true — re-checked on every chunk of output; returns that screen | content appears; the default |
| `wait_frame(pred)` | a **complete** frame satisfies `pred`; returns that frame, and each call sees a frame no earlier call did | the application marks where each picture begins and ends, with synchronized updates (DEC 2026, crossterm's `BeginSynchronizedUpdate`) |
| `snapshot_after(pred)` | `pred` holds and the picture has then held still; returns that screen | a whole-screen snapshot — what `assert_screen_snapshot!` uses |
| `wait_stable(quiet)` | no cell, cursor or size change for `quiet`; returns the screen | settling after a resize, or without a predicate |
| `resize_and_wait(cols, rows, pred)` | after the resize, the application has drawn (a printable character, an image, or a changed cell) and `pred` holds; returns that screen | a resize: the old screen, still on the grid at the new size, cannot satisfy it, and output that draws nothing (a cursor hide, a query) does not count. Windows' own console repaints the old screen after the resize, so name there what only the new layout has |
| `wait_idle(quiet)` | no **bytes** for `quiet`, not mid-sequence, no update open; returns the screen | output silence is itself the fact; a heuristic, and documented as one |
| `wait_exit()` | the process ended; returns its `ExitStatus` | the end of a test in which the program quits |

The quiet time of `snapshot_after`, `wait_stable`, `wait_idle` and
`assert_screen_snapshot!` counts from the last change or the last input,
whichever came later, and it does not begin before the program has drawn
something. So a snapshot right after a key shows what the key did, if the
program answers within that time, and a program that is slow to start is not
recorded as a blank screen.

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
   `wait_until(|s| s.contains("NORMAL") && s.contains("1/10"))`, and not one
   wait for each. Then `assert!` on the screen that the wait returns:
   `t.screen()` can be a later one already.
2. **Wait for what is drawn last,** usually the status line at the bottom.
3. **Let the screen come to rest before you compare all of it.**
   `snapshot_after(pred)` and `assert_screen_snapshot!` do that for you: they
   wait until nothing has changed for 100 ms, and use that screen.
   `snapshot_after` is all three rules in one call.

On a large screen, `wait_stable` and its siblings have limits in a debug build
that a release build does not have. A screen that is repainted all the time may
never come to rest, and a picture shown briefly between two others may be
missed. [docs/LIMITATIONS.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md)
has the figures. You need not run your tests with `--release` for that: Cargo can
optimize a single dependency, in the `Cargo.toml` of the workspace root:

```toml
[profile.dev.package.termlens]
opt-level = 3
```

This holds for `cargo test` too, whose profile inherits from `dev`, and
the project's own code stays unoptimized.

### When the screen does not stand still

**A spinner or a fast clock,** one that moves more often than every 100 ms,
never comes to rest, so `snapshot_after` ends in a timeout. Wait for what you
need, take the screen that the wait returns, and mask what moves:

```rust
let screen = t.wait_until(|s| s.contains("tick ") && s.contains("q quits"))?;
let (row, col) = screen.find("tick ").expect("the clock");
// Columns first, then rows. Masked cells become blanks.
let screen = screen.mask_rect(col + 5..col + 11, row..row + 1);
termlens::assert_screen_snapshot!(&screen);
```

**Something that is visible only for a short time,** like "Saving…":
`wait_until` sees it as long as the program pauses after drawing it, and
returns the picture of that moment. A text that is overwritten at once can be
missed.

```rust
let saving = t.wait_until(|s| s.contains("Saving"))?;
termlens::assert_screen_snapshot!(&saving);
```

Here `snapshot_after`, and the macro when you give it the terminal, would be
the wrong tools: they ask for 100 ms of rest. Where the moment has a spinner,
or is shorter than that, they return a later screen, without a hint.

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

`Screen::diff(&other)` compares two screens cell by cell. It has
`changed_rows()` and `style_changes()`, and prints the rows that changed.

`Screen::parse` reads a screen that was saved as text: the block that a failed
wait leaves in a log, what `termlens inspect` prints, or a `.snap` file of insta
without its `---` header. The `termlens` command reads a whole `.snap`, header
included.

## What a test can see

| Question | Accessors |
| --- | --- |
| What does the user see? | `text()`, `row_text(row)`, `cell(row, col)`, `contains`, `find`, `find_all`; with `regex`: `matches`, `find_match`, `wait_until_matches` |
| Is it styled as claimed? | `cell(row, col).unwrap().style()` — colours, bold/dim, italic, underline, reverse, **blink**, **conceal**, **strikethrough**; `find_all_styled("beta", \|c\| c.style().reverse)` finds a text in one style (which `beta` is the selected one), `runs_where(\|c\| c.style().bold)` the stretches a style covers, with their text |
| Where is the cursor, and what shape? | `cursor()`, `cursor_visible()`, `cursor_shape()`, `cursor_blink()` |
| Which modes did the application turn on? | `alternate_screen()`, `bracketed_paste()`, `mouse_mode()`, `focus_events()`, `application_cursor()`, `insert_mode()`, `line_wrap()` |
| What did it tell the terminal besides the text? | `title()`, `clipboard()` (what it copied, with `OSC 52`), `links()` (`OSC 8`) |
| Did something happen that changed no cell? | `repaints()`, `bells()`, `visual_bells()`, `graphics()`, `frame_timings()` |
| What scrolled off? | `scrollback_text()`, `full_text()`, `locate(needle)`, `logical_text()`, `row_wrapped(row)` |
| Did the emulator understand everything it was sent? | `unsupported()` — every sequence that asked for something termlens does not have, so a plausible grid can be told from a right one. It is empty for most programs |

**Input is sent as the application asked for it.** A terminal sends the same key
or click in different ways, depending on the modes that the application has
turned on. termlens knows these modes, and encodes each input for them:

| To | Call |
| --- | --- |
| press a key, also with Ctrl, Alt or Shift | `send(Key)`, `send_str` |
| paste | `paste` |
| use the mouse | `click`, `drag`, `scroll`; `mouse_down`, `mouse_move` and `mouse_up` for one step at a time |
| give the window the focus, or take it away | `focus_in`, `focus_out` |
| resize the window, or send a signal | `resize`, `signal` |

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

[The command's page](https://github.com/vyncint/termlens/blob/v0.11.16/crates/termlens-cli/README.md)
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
    name: termlens-report-${{ matrix.os }}      # a name of its own for each job of a matrix
```

The screens are text on the run's summary page, and coloured pictures (SVG,
HTML) in a download on the same page.
[The action's page](https://github.com/vyncint/termlens/blob/v0.11.16/.github/actions/report/README.md)
shows what you get, a whole workflow and where to click.

The report step cannot see the test step's `env:`, so it is told the
directory with `artifact-dir:`. Leave that out only when
`TERMLENS_ARTIFACT_DIR` is set for the whole job. Where a matrix runs the job
several times, each run needs an artifact `name:` of its own. GitHub refuses a
second artifact of the same name, and the screens of only one job would be kept.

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

`fixtures/ratatui-app` shows the two side by side: one `draw` rendered through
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
| The mouse: `mouse_mode`, `click`, `drag`, `scroll` | ✔ | ✔ | ✔, but not on Windows Server 2022 | ✔ |
| Graphics, focus events, and answers to what the application asks the terminal | ✔ | ✔ | — | ✔ |
| `Terminal::signal` | ✔ | ✔ | — | — |

In a GitHub workflow one line brings the newer console. Put it before the step
that runs the tests:

```yaml
- uses: vyncint/termlens/.github/actions/conpty@main
```

On Linux and macOS it does nothing.
[Its page](https://github.com/vyncint/termlens/blob/main/.github/actions/conpty/README.md)
has a whole workflow, and the same thing for your own machine. Without the
newer console termlens works with the one Windows has, as before.

termlens runs its own suite on Windows with each of the two, and a pull
request needs both to pass. What was measured is in
[docs/STABILITY.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/STABILITY.md) §1,
and what each of them cannot do in
[docs/LIMITATIONS.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md#windows).

## Stability and versioning

**0.11.0 is the stability candidate**: from that release no promised item
changes incompatibly before 1.0. A change that must break one ships as a
new candidate (0.12.0) with a migration table and restarts the observation
window of the [1.0 readiness criteria](https://github.com/vyncint/termlens/blob/v0.11.16/docs/STABILITY.md#the-10-readiness-criteria);
a patch release does not. 1.0 follows those criteria, not a date.

[docs/STABILITY.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/STABILITY.md)
says what is promised, and which test checks each part:

- the documented public API, with every supported set of features
- the text format of a saved screen, and the JSON
- the command's subcommands, options, exit codes and input formats

It also says what is not promised, and it has the three decisions that 1.0 rests
on, with their measurements. [docs/UPGRADING.md](https://github.com/vyncint/termlens/blob/main/docs/UPGRADING.md)
shows what to change in your tests when you move to a new version.

**The oldest supported Rust (MSRV) is 1.85**. The dependencies of the default
`insta` feature need it. CI checks it against the committed lockfile, and a bump
is a minor release. Two test programs of this repository need 1.88, because
ratatui does. They are not part of the published crate.

## Limitations

The short list; the full one, with the reason behind each entry, is
[docs/LIMITATIONS.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md).

- Terminal dimensions are 2–1000 cells per axis.
- `wait_frame` needs the application to bracket repaints in DEC 2026
  synchronized updates; the last 8 completed frames are retained.
- Scrollback is bounded (1,000 rows by default, or as many as
  `scrollback(rows)` says), text-only unless asked, and **not reflowed** on
  resize.
- Graphics are captured and decodable, never composited onto the grid;
  PNG payloads are reported as unsupported rather than decoded.
- Hyperlinks are recorded as spans, not attributed to cells.
- Overline is not modelled, and the kind of an underline is not kept.
- A child that writes and exits within its first milliseconds can lose
  output to PTY teardown (macOS especially); end such scripts with a `read`.

## For coding agents

An agent without help writes terminal tests with the same mistakes each time:
it sleeps instead of waiting, it saves a screen that is half drawn, and it
gives the row where the column belongs. The folder
[`skills/termlens`](https://github.com/vyncint/termlens/tree/v0.11.16/skills/termlens)
teaches it better. It has the rules with their reasons, eleven complete tests,
every message with its remedy, and all methods. CI compiles each example.

This installs it for Claude Code, in the version of this release:

```sh
mkdir -p ~/.claude && curl -sSL https://github.com/vyncint/termlens/archive/refs/tags/v0.11.16.tar.gz \
  | tar -xz -C ~/.claude --strip-components=1 termlens-0.11.16/skills/termlens
```

Other agents take the same folder. Put it where yours looks for skills, or name
its `SKILL.md` in the file with your instructions, such as `AGENTS.md` or
`.github/copilot-instructions.md`.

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

Licensed under either of [Apache License, Version 2.0](https://github.com/vyncint/termlens/blob/v0.11.16/LICENSE-APACHE) or
[MIT license](https://github.com/vyncint/termlens/blob/v0.11.16/LICENSE-MIT) at your option. Unless you explicitly state
otherwise, any contribution intentionally submitted for inclusion in the
work by you, as defined in the Apache-2.0 license, shall be dual licensed as
above, without any additional terms or conditions.

The library also contains the source of the crate `vt100`, copyright Jesse
Luehrs, under the
[MIT license](https://github.com/vyncint/termlens/blob/main/crates/termlens/src/vt/LICENSE)
alone.

[rexpect]: https://crates.io/crates/rexpect
[expectrl]: https://crates.io/crates/expectrl
[term-transcript]: https://crates.io/crates/term-transcript
[teatest]: https://github.com/charmbracelet/x/tree/main/exp/teatest
