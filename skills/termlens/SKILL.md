---
name: termlens
description: Write, fix or review headless terminal tests for a Rust CLI or TUI (ratatui, crossterm, cursive, plain println) with the termlens crate — spawn the real binary in a PTY, wait on the rendered screen without sleeping, snapshot it with insta, assert on cells and styles. Use whenever a test spawns a terminal program, whenever a terminal test is flaky, sleeps or times out, and whenever someone asks how to test a TUI end to end.
---

# Testing terminal programs with termlens

Written against **termlens 0.11.16**. 0.11.0 is the stability candidate:
from it no promised public item changes incompatibly before 1.0, so the API below
is one to build on, not one to expect to move. Every `rust` block below is
a complete integration test that is compiled against the crate in CI, so
the API it shows is the API that exists. The recipes spawn a binary called
`myapp` that draws a list with a `> ` highlight, a status line ending in
`Ready: j/k move, q quits`, and prints usage on `--help`; substitute your
application's own texts where the comments say so.

## 1. What termlens is, and when to reach for it

termlens spawns your **real binary** in a **real pseudo-terminal**, drains
its output on a reader thread through a VT emulator into an in-memory
**screen grid**, and lets a test wait on and assert against that grid —
Playwright for the terminal. Linux and macOS in full; on Windows (ConPTY)
screen assertions work and frame assertions do not — `wait_frame`,
`record`, graphics and mouse modes are Unix-only there, and a test that
needs one is `#[cfg_attr(windows, ignore = "…")]` with the reason.

**The API is stable.** 0.11.0 is the stability candidate: the documented
public API in every feature configuration, the snapshot text format, the
JSON shape and the CLI's contract do not change incompatibly before 1.0
(the crate's `docs/STABILITY.md` says exactly what is promised and what
checks it). Write against it as you would against a 1.x crate; do not
pin a patch version or hedge for the next minor.

Use it for the things an in-process mock cannot see:

- alternate-screen entry and exit, cursor visibility, and whether the
  application restored the VT modes it enabled after a panic or a `q`
  (termlens does not expose PTY raw mode; to check that raw mode was left
  off on Unix, run `sh -c 'myapp; stty -a'` and look for `icanon` without a
  leading `-`);
- what the user actually sees — box drawing, colours, wide characters,
  cursor position — after the bytes have been through a terminal;
- key, mouse, paste and resize handling as the terminal really encodes them
  under the modes the application enabled;
- a CLI's `--help`, its exit code, its behaviour when the terminal is 40
  columns wide;
- anything printed outside the framework: a stray `println!`, a logger, a
  panic message.

Keep using `ratatui::backend::TestBackend` (or plain unit tests) for widget
layout and rendering logic: it is faster and finer-grained. termlens is the
second layer — a small number of end-to-end flows through the real binary.

## 2. The model in sixty seconds

```text
your binary ──PTY──▶ reader thread ──▶ VT emulator ──▶ Screen (immutable snapshot)
                                                            ▲
your test ── send(Key) · click · paste · resize ──▶ PTY     └── wait_until / snapshot_after / wait_exit
```

- **A `Screen` is one consistent instant.** Every accessor on it reads the
  same snapshot; two `screen()` calls are two instants.
- **Every wait is deadline-bounded** (5 s by default) and **every failed
  wait carries the screen**, so a timeout in CI shows what the application
  was displaying. There is no unbounded wait, on purpose.
- **Nothing sleeps.** The reader thread drains continuously; waits wake on
  new output. This is what makes the tests fast when green and readable
  when red.
- **Nothing is claimed that the emulator cannot see.** Terminal queries the
  application sends (cursor position, device attributes, mode probes) are
  answered truthfully or left unanswered and named in the next timeout.

## 3. Golden rules — read these before writing a test

1. **Never `thread::sleep`.** A sleep is either too short (flaky under CI
   load) or too long (slow every run), and it hides *what* you were waiting
   for. Wait on the screen instead: `wait_until(|s| …)` for a fact,
   `snapshot_after(|s| …)` for a fact followed by a whole-screen snapshot,
   `wait_stable(quiet)` for "the picture stopped changing". The single
   sanctioned delay is `send_after(delay, key)`, which exists because `Esc`
   followed immediately by another key is byte-identical to an `Alt` chord.

2. **Snapshot only a settled screen.** `wait_until(pred)` guarantees the
   bytes that made `pred` true were processed — and nothing more. A repaint
   has no end marker, so the predicate can fire on a half-painted screen,
   including half a row. Either wait on the **last** thing the application
   paints, or use `snapshot_after`, which waits for the predicate and then
   for the picture to hold still for 100 ms before handing you the screen.
   The 100 ms count from the last change or the last input, whichever came
   later, and not before the app has drawn something. So a snapshot right
   after a key shows what the key did, if the app begins its answer within
   that time. For a slower one, name the change in the predicate.

3. **One predicate per instant.** Everything you wait for about one moment
   goes into one closure: `wait_until(|s| s.contains("NORMAL") &&
   s.contains("Tasks 1/10"))`. Assert on the screen that the wait returns:
   `t.wait_until(a)?` followed by `assert!(t.screen().b)` is a race between
   two instants.

4. **Spawn your own binary with `termlens::bin!("myapp")`.** It expands to
   the builder chain every test otherwise repeats — `size(80, 24)`,
   `env_clear()`, `timeout(5 s)`, `spawn(env!("CARGO_BIN_EXE_myapp"))` — and
   a misspelled name is a **compile error**, not a spawn failure at run
   time. Builder calls after the name override any default:
   `bin!("myapp", size(120, 40), env("NO_COLOR", "1"))`.

5. **Geometry is `(cols, rows)`, from 2 to 1000 per axis.** `size(0, 0)` and
   `size(1, 1)` are refused with `Error::Size`: one column panics the
   emulator on a double-width character and one row panics it on a line
   that wraps. Grids past 1000 per axis are refused because every snapshot
   costs one entry per cell. 80x24 is the default and is what you want.

6. **Two coordinate orders exist; do not mix them.** Everything that
   addresses a cell is **row-first**: `find` → `(row, col)`, `cell(row,
   col)`, `row_text(row)`, `cursor()` → `(row, col, visible)` (and
   `cursor_visible()` for the flag alone). Everything
   that speaks of terminal geometry or a pointer is **column-first**:
   `size()` → `(cols, rows)`, `resize(cols, rows)`, `click(col, row)`,
   `mouse_move(col, row)`, `scroll(col, row, …)`, `drag(button, from_col,
   from_row, to_col, to_row)`. The four drag arguments make a transposed `find` result
   unwritable without explicitly choosing the coordinate order.

7. **Always finish the process.** Send the quit key, `wait_exit()?` and
   assert on the `ExitStatus` (`success()`, `code()`, `signal()`), then
   assert `!t.screen().alternate_screen()` so an application that leaves
   the user's terminal in the alternate screen fails the test. `Drop` kills
   and reaps whatever is left, so a failing test never leaks a process: on
   Unix the program's whole process group, unless `wait_exit` reaped the
   program first. A helper that must outlive the terminal uses `setsid`,
   and writes to a file: the PTY closes with the `Terminal`.

8. **`wait_frame` only works for applications that emit DEC 2026
   synchronized updates.** Stock ratatui 0.30 with crossterm does **not**
   (measured: `repaints()` stays 0), so `wait_frame` times out against it
   with a message saying exactly that, and `record().stop()` refuses for
   the same reason (`record()` itself cannot fail, so it takes no `?`).
   Default to `snapshot_after`. Use `wait_frame` only if the application
   brackets its repaints in `BeginSynchronizedUpdate` /
   `EndSynchronizedUpdate` — then a `wait_frame` timeout also shows the
   diff from the last frame it returned to the live screen.

9. **Return `termlens::Result<()>` from the test and use `?`.** Steps and
   helpers then chain without an `.unwrap()` each, and a failed wait still
   prints everything: `Error: ` and the message that §6 explains, with its
   notes and the screen under it. The first line ends with the file and line
   of the call that failed, a wait or an input, so `?` says which one it was
   (up to 0.11.16 only `unwrap()` named the line). `err.to_string()` is this
   text too, for a test that asserts on an error it expects.

10. **Snapshot the `Screen`, not its text.** `insta::assert_snapshot!(screen)`
    records the header (`size: 80x24  cursor: 3,5` or `cursor: hidden`) and
    the grid; `screen.with_styles()` adds a `styles:` block that catches a
    colour regression. The one-liner that gets all three decisions right —
    wait, settle, styles — is `termlens::assert_screen_snapshot!(t, after =
    |s| s.contains("Ready"))`. `.text()` drops the header, and
    `format!("{:?}")` wraps the same text in `Screen(…)`, which is not a
    saved screen. Review changes with `cargo insta review`; never
    blind-accept with `INSTA_UPDATE=always`.

11. **`bin!` runs in a hermetic environment — set what the app reads.**
    Under `env_clear()` (which `bin!` applies) the child sees only
    `TERM=xterm-256color`, `SHELL=/bin/sh` and what you set with `env(…)`.
    No `HOME`, no `LANG`, no `COLORTERM`, no `NO_COLOR`, no `PATH` — so a
    bare program name cannot resolve (use an absolute path or `bin!`), and
    an application that checks `NO_COLOR` or `COLORTERM` needs them set
    explicitly for the case under test. `Terminal::builder()` on its own
    inherits the test process's environment (`NO_COLOR`, `HOME`, and the
    rest) unless you call `.env_clear()`.

12. **The grid is Unicode-aware; think in cells.** A double-width character
    (CJK, most emoji) occupies two cells: the leading one `is_wide()`, the
    next `is_wide_continuation()`. `find` reports real terminal columns.
    `contains` and `find` compare whole characters, both sides folded to
    NFC: no `e` is found in `é`, and `⚠` finds `⚠️`. The `regex` methods
    fold too (give a pattern's flags inline, `(?i)`). All of them search the
    **visible screen only** — text that scrolled off is in `full_text()` (and
    `locate` says which region holds a needle), and a line that wrapped is
    two rows, so a needle spanning the wrap is found by `logical_text()`,
    not by `contains`. `find_all` lists every match; a volatile cell is
    masked in the grid with `mask_rect` / `mask_matching`, never edited in
    the text.

## 4. Setup

```toml
[dev-dependencies]
termlens = "0.11"
insta = "1"          # for the snapshot recipes; termlens also re-exports it as `termlens::insta`
```

Features, all off by default except `insta`: `regex` (a pattern over a row
of the screen: `wait_until_matches`, `find_match`, `mask_matches`),
`serde` (a `Screen` as JSON and back, for `assert_json_snapshot!` or a CI
step), `decode` (the pixels of inline images).

On a large screen, `wait_stable`, `snapshot_after` and
`assert_screen_snapshot!` have limits in a debug build that a release
build does not. Do not reach for `--release` to lift them: optimize
termlens alone instead, in the `Cargo.toml` of the workspace root —

```toml
[profile.dev.package.termlens]
opt-level = 3
```

This holds for `cargo test` too, whose profile inherits from `dev`, and
the project's own code stays unoptimized.

- Put the tests in `tests/` **of the package that owns the `[[bin]]`**:
  Cargo sets `CARGO_BIN_EXE_<name>` only there, and `bin!` needs it at
  compile time. For a binary in a sibling crate, build it and pass the path
  to `Terminal::builder().spawn(path)` instead.
- The binary is built by `cargo test` before the tests run. Tests run in
  parallel by default; each spawns its own PTY, which is fine.
- The crate builds and runs on Windows over ConPTY. Do not gate whole files
  with `#![cfg(unix)]`; mark the individual tests the platform cannot
  honour — frames, graphics, mouse modes, signals — with
  `#[cfg_attr(windows, ignore = "…")]` naming the reason.

## 5. Recipes

### Recipe A — hermetic CLI snapshot (`myapp --help`)

```rust
use termlens::Terminal;

#[test]
fn help_renders_and_exits_zero() -> termlens::Result<()> {
    // 80x24, cleared environment, 5 s deadline, compile-time-checked path.
    let mut t = termlens::bin!("myapp", args(["--help"]))?;

    // Wait for the LAST line of the help text before waiting for exit. A
    // program that prints and exits within a millisecond can, rarely and
    // under load on macOS, lose its tail to PTY teardown; waiting on the
    // tail first turns that into a loud timeout instead of a truncated
    // snapshot that passes.
    t.wait_until(|s| s.contains("q    quit"))?;   // your help's last line
    let status = t.wait_exit()?;
    assert!(status.success(), "exit status: {status}");

    // The header records the size and cursor; the body is the grid.
    insta::assert_snapshot!(t.screen());
    Ok(())
}

#[test]
fn a_bad_flag_is_reported_with_an_exit_code() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .size(80, 24)
        .env_clear()
        .timeout(std::time::Duration::from_secs(5))
        .args(["--definitely-not-a-flag"])
        .spawn(env!("CARGO_BIN_EXE_myapp"))?;
    // stderr lands on the same screen as stdout: it is one terminal.
    t.wait_until(|s| s.contains("unexpected argument"))?;
    let status = t.wait_exit()?;
    // Assert what your CLI promises; clap exits 2 on a usage error.
    assert_eq!(status.code(), Some(2), "status: {status}");
    assert_eq!(status.signal(), None, "exited, not killed: {status}");
    Ok(())
}
```

### Recipe B — interactive ratatui navigation and keystrokes

```rust
use termlens::Key;

#[test]
fn moving_the_highlight_and_quitting_cleanly() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;

    // Predicate, then a 100 ms settle, then the screen: the safe sequence
    // for a whole-screen snapshot. Name the last thing the app paints.
    let first = t.snapshot_after(|s| s.contains("Ready"))?;
    assert!(first.alternate_screen(), "a TUI should be on the alternate screen:\n{first}");
    assert!(first.contains("> Alpha"), "{first}");
    insta::assert_snapshot!("initial_frame", first);

    // Send a key, then wait on what the key CHANGES — not on text that was
    // already true before the key, or the wait returns the old screen.
    t.send(Key::Char('j'))?;
    let moved = t.snapshot_after(|s| s.contains("> Beta"))?;
    assert!(!moved.contains("> Alpha"), "{moved}");

    // Arrow keys and chords encode as the terminal would (DECCKM-aware).
    t.send(Key::Down)?;
    t.wait_until(|s| s.contains("> Gamma"))?;
    t.send(Key::Up)?;
    t.wait_until(|s| s.contains("> Beta"))?;

    // Finish: quit, assert the exit, and assert the terminal was restored.
    t.send(Key::Char('q'))?;
    let status = t.wait_exit()?;
    assert!(status.success(), "status: {status}");
    assert!(!t.screen().alternate_screen(), "the app left the terminal in the alternate screen");
    Ok(())
}
```

If the flow needs `Esc` followed by another key, use the one sanctioned
delay — `t.send_after(Duration::from_millis(20), Key::Char('j'))?` — so the
application's read boundary falls between the two writes and it sees two
presses rather than one `Alt-j` chord.

### Recipe C — overriding the defaults (size, environment, deadline)

```rust
use std::time::Duration;
use termlens::{Color, Key};

#[test]
fn honours_no_color_at_a_custom_size() -> termlens::Result<()> {
    // Builder calls after the name override bin!'s defaults; the rest stay.
    let mut t = termlens::bin!(
        "myapp",
        size(100, 30),                       // (cols, rows)
        env("NO_COLOR", "1"),                // the app reads this at startup
        timeout(Duration::from_secs(10)),    // every wait's default deadline
    )?;
    let s = t.snapshot_after(|s| s.contains("Ready"))?;

    assert_eq!(s.size(), (100, 30), "{s}");

    // Before the first resize, show that the app is listening: a key, and
    // its effect. With crossterm it hears of a new size only once it looks
    // for events, a moment after its first screen, and a resize before that
    // is lost.
    t.send(Key::Char('j'))?;
    t.wait_until(|s| s.contains("> Beta"))?;

    // One fact about the new layout. The predicate is asked only once the
    // app has drawn after the resize, so the old screen cannot pass it, and
    // the first screen it holds on comes back: name the text drawn last, or
    // the rest may still be missing. On Windows ConPTY repaints the old
    // screen after a resize, so there name something only the new layout has.
    let narrow = t.resize_and_wait(60, 30, |s| s.contains("Ready"))?;
    assert_eq!(narrow.size(), (60, 30), "{narrow}");

    // A snapshot of the new layout: here the app shows its size, and the
    // macro waits until the picture holds still.
    t.resize(70, 20)?;
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("70x20"));

    // With NO_COLOR the title is drawn in the default colour, not cyan.
    let (row, col) = s.find("myapp").expect("title is on screen");
    let title = s.cell(row, col).expect("in range");
    assert_eq!(title.style().fg, Color::Default, "{}", s.with_styles());
    assert!(!title.style().bold);

    // One slow step gets its own deadline instead of a slower suite.
    t.wait_until_for(|s| s.contains("Ready"), Duration::from_secs(30))?;
    Ok(())
}
```

### Recipe D — targeted screen and style assertions

```rust
use termlens::Color;

#[test]
fn cells_styles_and_wide_characters() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    let s = t.snapshot_after(|s| s.contains("Ready"))?;

    // Text: visible screen, whole characters, trailing padding never matched.
    assert!(s.contains("Alpha") && s.contains("Beta"), "{s}");
    assert_eq!(s.find("Ready"), Some((23, 0)), "status line sits on the last row: {s}");

    // Cells and styles: the highlighted row is drawn in reverse video.
    let (row, col) = s.find("> Alpha").expect("highlight");
    let cell = s.cell(row, col).expect("in range");
    assert!(cell.style().reverse, "{}", s.with_styles());
    // A coloured, bold title: ratatui's Cyan is ANSI colour 6.
    let (trow, tcol) = s.find("myapp").expect("title");
    let title = s.cell(trow, tcol).unwrap().style();
    assert_eq!((title.fg, title.bold), (Color::Indexed(6), true));

    // Find a cell by a property of the cell rather than by its text.
    assert_eq!(s.find_by(|c| c.style().reverse), Some((row, col)));
    // Find text by its style rather than its spelling: of every "Alpha" on
    // screen, the one the highlight covers. And the stretch the highlight
    // covers, with its text: `runs_where` gives one `Run` per stretch.
    assert_eq!(s.find_all_styled("Alpha", |c| c.style().reverse), [(row, col + 2)]);
    let highlight = &s.runs_where(|c| c.style().reverse)[0];
    assert_eq!((highlight.row, highlight.text.as_str()), (row, "> Alpha"), "{}", s.with_styles());

    // Wide characters: one glyph, two cells, real columns reported.
    let (crow, ccol) = s.find("東京").expect("CJK item");
    assert!(s.cell(crow, ccol).unwrap().is_wide());
    assert!(s.cell(crow, ccol + 1).unwrap().is_wide_continuation());
    assert_eq!(s.row_text(crow).trim_matches(['│', ' ']), "東京");

    // Regions and the cursor. rect_text is (cols, rows), like size().
    let list_pane = s.rect_text(0..20, 0..6);
    assert!(list_pane.contains("Gamma"), "{list_pane}");
    assert!(!s.cursor_visible(), "a list view hides the cursor: {s}");

    t.send(termlens::Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
```

### Recipe E — the snapshot macro, a cell diff, and a masked clock

```rust
use termlens::{Key, Screen};

#[test]
fn snapshot_diff_and_mask() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;

    // Wait for the marker, let the picture settle, snapshot WITH styles:
    // the three decisions every TUI snapshot needs, in one line. `styles =
    // false` for text only; `(&screen)` snapshots a Screen you already hold.
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("Ready"));

    // Two screens, and what changed between them — rows, columns, style
    // runs — rendered in the assertion message rather than two whole grids.
    let before = t.screen();
    t.send(Key::Char('j'))?;
    let after = t.snapshot_after(|s| s.contains("> Beta"))?;
    let diff = before.diff(&after);
    assert!(!diff.is_empty(), "j should have moved the highlight:\n{diff}");
    assert!(diff.cells().any(|(row, _, _, _)| row == 1), "{diff}");

    // A clock in the top-right corner breaks whole-screen snapshots. Mask
    // it in the GRID — the mask keeps every column and style where it was,
    // which a text filter over the rendering cannot. (cols, rows), like size().
    let masked: Screen = after.mask_rect(70..80, 0..1);
    // `mask_matching` takes a LITERAL, not a set of characters: this hides
    // the exact text "Counter: 1". To mask by shape, use `mask_cells` (or
    // `mask_matches` with the `regex` feature) — a predicate per cell.
    let _by_text = after.mask_matching("Counter: 1", '#');
    let _digits_hidden = after.mask_cells(|c| {
        !c.contents().is_empty() && c.contents().chars().all(|ch| ch.is_ascii_digit())
    });
    termlens::assert_screen_snapshot!(&masked);

    // Every occurrence, not just the first; and a needle that spans a soft
    // wrap, which contains() cannot see across rows.
    let separators = after.find_all("│");
    assert!(separators.len() >= 2, "{after}");
    assert!(after.logical_text().contains("Ready: j/k move, q quits"));

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
```

## 6. Reading a failure

A failed wait prints its message and, under a header that says which screen
it is (`--- screen at timeout ---`, `--- final screen ---`), the whole
screen. A failed write does the same. A spawn, size or input error has no
screen.

```text
Error: timed out after 5s: the condition of `wait_until` never became true (tests/name.rs:12)
--- screen at timeout ---
size: 40x2  cursor: 0,22
What is your name? Ada

```

Read the first line for the cause; the table says what to do. To look at the
screen, copy the lines from `size:` to the last row into a file and give it
to `termlens render`. (Before 0.11.16, a test that failed through `?` or
`unwrap()` printed the same content as `Timeout { waiting_for: "X", timeout:
5s, screen: Screen(…) }` or `Eof { waiting_for: "X", … }`.)

| First line says | Meaning | Do |
|---|---|---|
| ``timed out after 5s: the condition of `wait_until` never became true`` (up to 0.11.16: `timed out after 5s while waiting for the screen predicate to hold`) | the predicate never became true | look at the embedded grid; the text is usually spelled differently, on another row, scrolled off (the note says how many rows scrolled), or ends in trailing spaces (e.g. `contains("> ")` at an empty prompt never matches, because `contains` does not search the blanks at the end of a row — match `">"` instead) |
| `… note: N rows have scrolled off the top` | the text went into history | assert with `full_text()` / `scrollback_text()`; where the note says the history keeps only the newest of them, or none, raise `.scrollback(rows)` |
| `… note: the application queried the terminal (^[[?u …) and received no answer` | the app is blocked on a probe termlens deliberately does not answer | the app needs a fallback; see [the questions termlens leaves unanswered](https://github.com/vyncint/termlens/blob/main/docs/LIMITATIONS.md#waits-frames-and-queries) |
| ``… note: the last thing the application wrote was `^[[?4m`, which termlens does not carry out …`` | the app may wait for the answer to a question that termlens does not know. A setting that comes last is named too | if it waits there: give the app a fallback for a terminal that does not answer. If not, read the rest of the line: the condition is the reason |
| `… — the program has drawn nothing since it was started` | `wait_idle`, `wait_stable` or `snapshot_after`, which do not take the blank screen of a program that has yet to begin for its first picture | find out what it waits for. To a program that draws nothing before its first input, such as `cat`, send at once: the terminal keeps the input |
| `… no output has been read since the resize …` | the app does not repaint when resized, or the resize came before it looked for events for the first time and is lost | press a key and wait for its effect, then resize; for an app that never repaints, `wait_until` on the screen as it is |
| ``terminal closed (EOF) before the condition of `wait_until` became true — the program has ended: exit code 3``, `terminal closed (EOF) while waiting for … — …` | the app was over before the predicate held. The end of the line says how: `exit code 0` is an app that finished too early, `killed by signal: Segmentation fault` a crash (on Windows an exit code such as `0xc0000005`), and `the program closed its terminal and is still running` neither | the final screen shows what it last drew; `wait_exit()` still returns the status |
| `timed out after … — the program has ended: exit code 3, and something it started still has the terminal open` (Linux, macOS) | the app is over, but a helper it started holds the terminal, so the wait could not know that nothing more comes | find out why the app ended; have it stop its helpers |
| ``failed to send Char('x') to `…`: the program has ended: exit code 7`` | input was sent after the app had ended | look at the screen under `--- screen at the failed write ---`; if the app is meant to end here, `wait_exit()` before you go on |
| ``failed to send … to `…`: the application is not reading its input, and the PTY buffer is full — a write into it was still blocked after 5s; …`` | the child is alive but has stopped draining terminal input; the unwritten bytes stay queued, so do not retry the send | wait for the application to draw the state that is ready for input before typing |
| ``failed to send … to `…`: the application is reading its input more slowly than the deadline allows — 98304 of 200000 bytes were written in 2s, …`` | the child is reading, but takes the send in more slowly than the deadline allows; the rest stays queued and is delivered as it reads, so do not retry the send | build the terminal with a longer `timeout`, or send less at once and wait for the application between |
| ``failed to send … to `…`: the input was still going in when the deadline came — 803840 of 67108864 bytes were written in 1s; ConPTY takes input in whether or not the application reads it, …`` (Windows) | the send ran out of time while ConPTY was still taking its bytes in, which ConPTY does whether or not the child reads, so this does not say whether the child is reading; the rest stays queued, so do not retry the send | wait for the application to draw the state that is ready for input before typing, and build the terminal with a longer `timeout` for a large send |
| ``failed to send … to `…`: the program has ended: exit code 0; this write of 4096 bytes had not finished, …`` | the app ended while the send was blocked on input it had stopped reading | the embedded screen is its last; if the exit is expected, `wait_exit()` instead of typing into it |
| `… note: the application left 100 bytes of input unread` (Linux, macOS) | the app has stopped reading: what you sent sits in the terminal's input queue — in canonical mode, complete lines only; `at least 4095 bytes` on Linux means the 4 KiB read buffer is full and more may wait behind it | find why it stopped reading (a blocking call, a stalled read loop: crossterm 0.29 can stall after 1,024 bytes arrive at once, crossterm#1142) rather than lengthening the wait |
| `the application never emitted a DEC 2026 synchronized update` | `wait_frame` or `record().stop()` against an app without synchronized output | use `snapshot_after` / `wait_until` (rule 8) |
| `the application began a DEC 2026 synchronized update and has not ended it (Begin with no End)` | `wait_frame` or `record().stop()` while the app is stalled inside a repaint, on a read or on a query's reply (a query note names it) | find what it is blocked on; `wait_frame` returns once the update ends |
| `--- last returned frame → live screen ---` under a `wait_frame` timeout | the app repainted, but never into the predicate | the diff shows what did change; the predicate is looking at the wrong thing |
| `input not receivable: the application has not enabled mouse tracking` | `click`/`drag`/`scroll` before the app enabled the mouse, or after it reset a tracking mode: `CSI ? 1000 l` ends reporting whichever of `?9`, `?1000`, `?1002`, `?1003` was set, as in xterm | `wait_until(|s| s.mouse_mode() != MouseMode::None)` first; an app that resets one mode to keep another must set that one again |
| `input not receivable: mouse at (50, 2) is outside the 20x5 grid` | coordinates swapped or out of range | rule 6 |
| `input not receivable: the application enabled button-event mouse tracking (CSI ?1002 h), which reports motion only while a button is held` | `mouse_move` with no button held, which only `?1003` reports; `?1000` and X10 report no motion at all | `mouse_down` first for a drag; a hover needs an app that enables `?1003` (crossterm's `EnableMouseCapture` does) |
| ``input not receivable: cannot deliver Term to `…`: the program has ended: exit code 0`` | `signal` came after the app had ended by itself, so nothing was left to shut down | wait for what the app draws while it runs, then signal |
| `failed to spawn \`sh\`: \`sh\` is a bare program name and env_clear() removed PATH` | bare program name under `env_clear` | absolute path, `bin!`, or `.env("PATH", …)` |
| ``failed to spawn `./x`: cannot execute …: its #! interpreter "…" does not exist`` | the script's `#!` line names a file that is not there, or with `is not an executable file` one that cannot be run; a `\r` at the end of the quoted name means CRLF line endings | install the interpreter, point the `#!` line at one that exists, or save the script with LF endings |
| ``failed to spawn `./x`: cannot execute …: Exec format error (os error 8); the file is empty``, or `… it was built for another processor or system, or it is damaged` | the file is no program for this machine; up to 0.11.16 the shell was given it, and an empty one exited with 0 | build it again, for this machine |
| `invalid terminal size: a terminal needs at least 2 columns and 2 rows` | geometry below 2x2 (past 1000 has its own message) | rule 5 |
| `the terminal emulator failed and the screen stopped advancing` (`Error::Emulator`) | a bug in the emulation, not in your app | report it to termlens with the detail it names |

## 7. API cheat sheet

For the user-facing tables of keys, coordinate orders, colour numbers,
environment variables and defaults, see
[`docs/CHEATSHEET.md`](https://github.com/vyncint/termlens/blob/main/docs/CHEATSHEET.md).

**Spawn** — `termlens::bin!("name" $(, method(args))*)` or
`Terminal::builder()`:

| Builder method | Meaning |
|---|---|
| `.size(cols, rows)` | 2..=1000 each; default 80x24 |
| `.timeout(Duration)` | default deadline for every wait (5 s) |
| `.arg(a)` / `.args([..])` | program arguments |
| `.env(k, v)` / `.envs([..])` / `.env_clear()` | environment; `env_clear` keeps `TERM` and `SHELL` pinned and drops the rest |
| `.current_dir(path)` | default: the test process's directory |
| `.scrollback(rows)` | history retained (default 1000, text only) |
| `.scrollback_styles(true)` | retain scrolled rows as cells too, so `scrollback_cell` keeps a masked-field assertion alive after it scrolls (measured cost in the rustdoc) |
| `.record_budget(cells)` | how much `record()` retains, in cells (frames × grid size), before dropping the oldest frames; default 2,000,000, about a thousand 80x24 frames — `Recording::dropped()` counts what went. Rows the app scrolls out of the history between frames count too, two or three cells for 80 columns, and their width besides with `scrollback_styles`. The images the frames keep are bounded by `capture_graphics` too |
| `.spawn(program) -> Result<Terminal>` | program is a path or a name on `PATH` |

**Wait** (the waits all return `termlens::Result`, all embed the screen on failure, all have a `_for(…, timeout)` twin; the last two rows are about frames over time rather than waits):

| Method | Returns | Use for |
|---|---|---|
| `wait_until(\|s\| bool)` | `Screen` | a fact about the screen; the one it holds on comes back |
| `snapshot_after(\|s\| bool)` | `Screen` | a fact, then a settled whole-screen snapshot |
| `wait_stable(quiet)` | `Screen` | the picture unchanged for `quiet`, counted from the last change or the last input; bells and no-op repaints do not reset it |
| `wait_idle(quiet)` | `Screen` | no *bytes* for `quiet`, counted from the last output or the last input — a weaker, older sibling of `wait_stable` |
| `wait_frame(\|s\| bool)` | `Screen` | complete DEC 2026 frames only (rule 8) |
| `resize_and_wait(cols, rows, \|s\| bool)` | `Screen` | a resize: the predicate is asked only once the app has drawn after it (a printable character, an image, or a changed cell; a cursor hide, a mode or a query alone does not count), so on Linux and macOS the old screen at the new size cannot pass it. The first screen it holds on comes back, and the rest may still be on its way: name the text drawn last. On Windows ConPTY repaints the old screen after a resize, so there, and where the app paints on its own, name what only the new layout has |
| `wait_exit()` | `ExitStatus` | the child's exit; `success()`, `code() -> Option<u32>`, `signal() -> Option<&str>` |
| `wait_until_matches(&Regex)` | `Screen` | feature `regex`: a pattern over a row of the screen — the expect-style wait, on the grid |
| `record()` … `.stop()` | `Recording` | every complete DEC 2026 frame with its time; `frames()`, `duration()` (to the last frame), `write_asciicast(path)` for a file `asciinema` plays — its header carries when recording began, what was recorded and the child's `TERM` |
| `frame_timings()` | `Vec<FrameTiming>` | not a wait: what each of the last 512 repaints cost, span and size between its DEC 2026 markers, kept apart from the eight frames `wait_frame` retains — measured through a PTY, so a trend to hold a line on, not a render benchmark |

**Drive**: `send(Key)`, `send_str("text")` (no Enter — send `Key::Enter`
yourself; `"\n"` would send LF, not CR), `paste("text")` (bracketed if the
app enabled it), `send_after(delay, Key)`, `click(col, row)`,
`click_with(MouseButton::Right, col, row)`, `drag(MouseButton::Left, from_c,
from_r, to_c, to_r)`, `mouse_move(col, row)` (a hover; the app must have
enabled `?1003`, or `?1002` with a button held), `mouse_down(MouseButton::Left,
col, row)` / `mouse_up(…)` (a press held across moves, so a test can assert
mid-drag), `scroll(col, row, Scroll::Down)`, `resize(cols, rows)`,
`focus_in()` / `focus_out()`, `signal(Signal::Term)` (Unix), `pid()`.

**Keys**: `Key::Char('j')`, `Enter`, `Esc`, `Tab`, `BackTab`, `Backspace`,
`Delete`, `Insert`, `Up`/`Down`/`Left`/`Right`, `Home`/`End`,
`PageUp`/`PageDown`, `F(1..=12)`, `Ctrl('c')`, `Alt('x')`; chords on the arrow,
navigation and function keys: `Key::Right.ctrl()`, `Key::F(5).ctrl().shift()`
(`.ctrl()`, `.alt()` and `.shift()` panic on any other key).

**Screen** (immutable; every accessor reads one instant):

| Accessor | Returns |
|---|---|
| `contains(&str)` / `find(&str)` / `find_all(&str)` | `bool` / `Option<(row, col)>` / `Vec<(row, col)>` — visible grid, whole characters, NFC-folded |
| `locate(&str)` | `Option<Location>`: `Screen { row, col }` or `History { row, col }`, with `is_on_screen()`, `is_in_history()` and `col()` — and deliberately **no** `row()`: a grid row and a history row are different things, so match on the variant when the row matters |
| `logical_text()` / `row_wrapped(row)` | wrapped rows joined back into lines / where the backend wrapped |
| `find_by(\|&Cell\| bool)` | `Option<(row, col)>` |
| `find_all_styled(&str, \|&Cell\| bool)` / `runs_where(\|&Cell\| bool)` | `Vec<(row, col)>`: the matches every cell of which passes, as `find_all` matches / `Vec<Run>`: each stretch of a row whose cells pass — `row`, `cols` (a range), `text` |
| `cell(row, col)` | `Option<&Cell>`: `contents()`, `style()`, `is_wide()`, `is_wide_continuation()` |
| `row_text(row)` / `text()` / `rect_text(cols, rows)` | `String` |
| `full_text()` / `scrollback_text()` / `scrollback_rows()` | history + screen / history / count |
| `scrollback_cell(row, col)` / `styled_scrollback()` | history as cells, with `scrollback_styles(true)` |
| `size()` / `cols()` / `rows()` | `(cols, rows)` |
| `cursor()` / `cursor_visible()` | `(row, col, visible)` / the flag alone; `cursor_shape()`, `cursor_blink()` |
| `alternate_screen()`, `bracketed_paste()`, `application_cursor()`, `focus_events()` | mode flags |
| `mouse_mode()` / `mouse_modes()` | reporting protocol / the set the app enabled |
| `title()`, `clipboard()`, `links()`, `bells()`, `visual_bells()`, `repaints()`, `graphics()` | out-of-band state. `bells()` counts BEL; `visual_bells()` counts `ESC g`, a flash — a different event, so a test asserting on `bells()` alone passes against an app that complained the other way |
| `unsupported()` / `insert_mode()` | an `Unsupported` view of the sequences the emulator did not implement (`^[[20h`…) — `is_empty()`, `contains("^[[5m")`, `iter()`, `overflow()`, and `assert_eq!(s.unsupported(), ["^[[59m"])` pins it (a `ratatui` 0.30 app resets underline colour on every frame, so `unsupported()` is `["^[[59m"]` rather than empty) — so a plausible grid can be told from a right one / IRM left on |
| `with_styles()` | `ScreenWithStyles`, a `Display` with a `styles:` block; snapshot this to catch colour regressions |
| `diff(&other)` | `ScreenDiff`: `is_empty()`, `cells()`, `changed_rows()`, `style_changes()`, and a `Display` of only the rows that changed |
| `mask_rect(cols, rows)` / `mask_matching(literal, fill)` / `mask_cells(pred)` | a new `Screen` with those cells replaced, styles and columns intact. `mask_matching` is a literal (a needle with `\n` spans rows, as `find_all`'s does; a value split by a soft wrap is two rows and is not matched); `mask_cells` blanks by predicate |
| `to_ansi()` / `to_svg()` / `to_html()` | renderings a person can see — the SVG carries `role="img"` and a `<title>` naming its size and the app's title; `Screen::parse(text)` reads the text format back |

**Style** (`Copy`, public fields): `fg`, `bg` (`Color::Default` /
`Color::Indexed(u8)` / `Color::Rgb(u8, u8, u8)`), `bold`, `dim`, `italic`,
`underline`, `reverse`, `blink`, `conceal`, `strikethrough`. Overline and
double underline are not modelled.

**Errors** (`termlens::Error`, `#[non_exhaustive]`): `Timeout { waiting_for,
timeout, screen }`, `Eof { waiting_for, screen }`, `Spawn { command, reason }`,
`Size(String)`, `Input(String)`, `Write { what, screen }`, `Emulator {
detail, screen }`, `Parse(String)`, `Pty(String)`, `Io(std::io::Error)`.
`err.screen()` returns the embedded screen when there is one. With
`TERMLENS_ARTIFACT_DIR` set, every such screen is also written to that
directory (see §9b).

## 8. Pitfalls an agent falls into, and the fix

| You are about to write | Write instead |
|---|---|
| `std::thread::sleep(Duration::from_millis(500)); let s = t.screen();` | `let s = t.snapshot_after(\|s\| s.contains("…"))?;` |
| `t.wait_until(\|s\| s.contains("title"))?; insta::assert_snapshot!(t.screen());` | `let s = t.snapshot_after(\|s\| s.contains("…last painted…"))?; insta::assert_snapshot!(s);` |
| `t.wait_until(a)?; assert!(t.screen().b);` | `let s = t.wait_until(a)?; assert!(s.b);`, and where the app draws `b` after `a`: `t.wait_until(\|s\| a(s) && b(s))?;` |
| `.size(0, 0)` / `.size(1, 1)` | leave the 80x24 default, or `.size(cols, rows)` with both in 2..=1000 |
| `Terminal::builder().spawn("myapp")` | `termlens::bin!("myapp")?` — a name on `PATH` is not your binary, and under `env_clear` there is no `PATH` |
| `t.click(row, col)` / passing `s.find("x")` coordinates to `t.drag(b, …)` unchanged | `t.click(col, row)`; destructure the `find` result and pass each coordinate in column-first order |
| `t.send_str("quit\n")` | `t.send_str("quit")?; t.send(Key::Enter)?;` |
| `t.wait_frame(…)` against a ratatui app | `t.snapshot_after(…)` unless the app emits synchronized updates |
| `t.click(3, 4)?` as the first thing after spawn | `t.wait_until(\|s\| s.mouse_mode() != MouseMode::None)?;` first |
| `t.send(Key::Enter)?` as the first thing after spawn | `t.wait_until(\|s\| s.contains("> Alpha"))?;` first — until the app has set raw mode, Enter arrives as Ctrl+J, Backspace is lost and Ctrl+C kills it (Linux, macOS) |
| `t.resize(100, 30)?; t.wait_until(\|s\| s.contains("Ready"))?;` | `t.resize_and_wait(100, 30, \|s\| s.contains("Ready"))?;` — the plain wait passes on the old screen, which has the new size at once, and this one waits for the app to draw again; on Windows name what only the new layout has, since ConPTY repaints the old screen after a resize |
| `t.resize(100, 30)?` right after the first screen | a key with a visible effect first: `t.send(Key::Char('j'))?; t.wait_until(\|s\| s.contains("> Beta"))?;` — an app that does not look for events yet never hears of the resize |
| `let s = t.resize_and_wait(100, 30, \|s\| s.contains("100x30"))?; insta::assert_snapshot!(s);` | `t.resize(100, 30)?; termlens::assert_screen_snapshot!(t, after = \|s\| s.contains("100x30"));` — the first screen with the new size can be half drawn |
| `.timeout(Duration::from_secs(60))` to stop a flake | find the race (rules 2 and 3); use `_for` on the one slow step |
| `insta::assert_snapshot!(t.screen().text())` | `insta::assert_snapshot!(t.screen())` or `.with_styles()` |
| `t.wait_until(\|s\| s.contains("> "))?;` at an empty prompt | `t.wait_until(\|s\| s.contains(">"))?;` — trailing spaces at the end of a row are not part of the text `contains` searches |
| `assert!(t.screen().contains("done"))` after the app printed a lot | `t.screen().full_text().contains("done")` — it scrolled |
| `.unwrap()` everywhere in a `fn test()` | `-> termlens::Result<()>` and `?` — the same message and screen, and helpers chain (rule 9) |
| a test that never quits the app | send the quit key, `wait_exit()?`, assert `!alternate_screen()` |
| `INSTA_UPDATE=always cargo test` | `cargo insta review`, and read every diff |

## 9. Pairing with insta

- `insta::assert_snapshot!(screen)` — text grid with header. Stable across
  runs as long as the application draws nothing volatile.
- `insta::assert_snapshot!(screen.with_styles())` — adds `styles:` runs like
  `0: 1-5 fg=6 bold`; use it where a colour or a highlight is the point.
- `insta::assert_snapshot!("name", screen)` — several snapshots in one test.
- Inline snapshots work: `insta::assert_snapshot!(screen, @"")`, then
  `cargo insta review` fills the literal.
- `termlens::assert_screen_snapshot!(t)` settles the terminal (100 ms of
  stillness) and snapshots **with styles**; `(t, after = |s| …)` waits for
  the predicate first; `(t, styles = false)` for text only; `(&screen)`
  for a `Screen` already in hand. Append `@""` to any of these forms for
  an inline snapshot, e.g. `(t, after = |s| s.contains("Ready"), styles = false, @"")`.
  The macro uses the `insta` termlens re-exports, so no separate `insta`
  dev-dependency is needed.
- With the `serde` feature, `insta::assert_json_snapshot!(screen)` records
  the structured form and takes insta's redactions per field (using
  redactions requires enabling `insta`'s `redactions` feature in
  `Cargo.toml`: `insta = { version = "1", features = ["redactions"] }`).
- Volatile content (a clock, a PID, a spinner) breaks whole-screen
  snapshots. insta's text filters are not grid-aware — a shorter replacement
  shifts every column after it — so prefer asserting the stable region with
  `rect_text(cols, rows)` and the volatile field with `contains`/`find`,
  and snapshot the whole screen only when nothing on it moves.
- Snapshot files live in `tests/snapshots/`; commit them. Review every
  change with `cargo insta review`; a diff you cannot explain is a bug.

## 9b. At a shell prompt, and in CI

- `cargo install termlens-cli --locked` gives the harness as a command: `termlens
  inspect --size 120x40 myapp` prints what a program shows (`--ansi` for
  colour; `--wait TEXT`, `--press KEY` and `--type TEXT`, in the order
  written, reach a screen behind a key: `termlens inspect --wait Ready
  --press Down myapp`), `termlens diff old.snap new.snap.new` prints the cell diff of two
  saved screens and exits 1 if anything changed, `termlens render --svg
  failing.snap` makes an image (`--html`, `--ansi`, `--text` and `--json`
  are the other formats — the last two are the ones another program can
  parse; `--out shot.svg` writes to a file and leaves none behind if the
  render fails). A saved screen is any text termlens prints — what
  `inspect` writes to stdout (`termlens inspect myapp > before.txt`; its
  trailer goes to stderr), an insta `.snap`, the grid a wait error leaves
  in a log — or the JSON the `serde` feature writes.
  `diff` and `render` read `-` as stdin (one operand of `diff` at most), and
  `inspect --cwd DIR` runs the program somewhere other than here; a
  relative program path such as `./demo` is then found inside `DIR`.
- In CI, set `TERMLENS_ARTIFACT_DIR: ${{ runner.temp }}/termlens` and
  `INSTA_UPDATE: new` on the test step, and add
  `uses: vyncint/termlens/.github/actions/report@v0.11.16` with
  `if: failure()` after it: every screen a failing wait embedded, and every
  `.snap.new` with its diff, lands in the pull request's step summary.
  `INSTA_UPDATE: new` is not optional: insta's default writes no `.snap.new`
  when `CI` is set, and GitHub sets it on every runner. Inline snapshots are
  not rendered; insta keeps their new values in `.pending-snap` files.
  Give the action `with: artifact-dir:` set to the same directory, because
  a step's `env:` does not reach the next step. Keep the directory
  absolute: `cargo test` runs each test binary in its own package's
  directory, so a relative one scatters the screens across the crates and
  the action finds none (it warns). In a matrix, give it a
  `name: termlens-report-${{ matrix.os }}` of its own per leg, because
  upload-artifact refuses a second artifact of one name in a run:

  ```yaml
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

## 10. A checklist before you finish

- [ ] No `sleep` anywhere; every wait names what it waits for.
- [ ] Every whole-screen snapshot comes from `snapshot_after` or a wait on the last-painted text.
- [ ] Each test quits the app, asserts the exit status, and asserts `!alternate_screen()`.
- [ ] Coordinates: `(row, col)` from `find`/`cell`, `(col, row)` into `click`/`size`.
- [ ] Environment set explicitly for anything the app reads; `bin!` used for own binaries.
- [ ] Tests return `termlens::Result<()>`; snapshots reviewed with `cargo insta review`.
