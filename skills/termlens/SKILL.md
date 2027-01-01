---
name: termlens
description: Write, repair or review end-to-end tests of a terminal program with the Rust crate termlens - a TUI or CLI in any language, built with ratatui, crossterm, cursive or curses, or one that only prints. The test starts the real program in a pseudo-terminal, waits for the screen without sleeping, compares it with a saved one, and checks text, colours, cursor, keys, mouse, resize and exit. Use it whenever a test starts a terminal program, when such a test is flaky, sleeps or times out, when a saved screen changed, and when someone asks how to test a TUI end to end or wants to see what a terminal program draws.
---

# Testing terminal programs with termlens

Written against **termlens 0.11.16**. What differs in an older version is in
[UPGRADING.md](https://github.com/vyncint/termlens/blob/main/docs/UPGRADING.md).

```text
your program ◀──── pseudo-terminal ────▶ termlens reads all output, all the time
                                                  │ draws it, as a terminal would
your test ── keys, mouse, paste, resize ──▶       ▼
your test ◀── wait_until, snapshot_after ──── Screen: one picture, at one moment
```

Use it for a few flows through the real program: start, the main keys, a
resize, quit, what a crash leaves behind. Keep layout and widget logic in fast
in-process tests (`ratatui::backend::TestBackend`, plain unit tests).

## Read more when you need it

| You are about to | Read |
|---|---|
| write a test: eleven everyday jobs with a complete test for each (a command that prints, keys, a form, a password, colours, another size, the mouse, a clock, a crash, a program in another language) | [references/cookbook.md](references/cookbook.md) |
| find out why a test fails, times out, or fails only now and then | [references/when-a-test-fails.md](references/when-a-test-fails.md) |
| repair or review tests that exist | [references/review.md](references/review.md) |
| look up a method: arguments, results, special cases | [references/api.md](references/api.md) |
| look up a key, the number of a colour, a default, or what the program sees of the environment | [references/cheatsheet.md](references/cheatsheet.md) |
| work with snapshots, the `termlens` command or GitHub Actions | [references/snapshots-and-ci.md](references/snapshots-and-ci.md) |
| test a program that is not written in Rust | [references/any-language.md](references/any-language.md) |

## Set up

```toml
[dev-dependencies]
termlens = "0.11"
```

Put the test in `tests/` of the package that owns the program. Cargo sets
`CARGO_BIN_EXE_<name>` only there, and `bin!` needs it: in `src/` it does not
compile. For any other program use `Terminal::builder().spawn(path)`.

## The usual shape of a test

```rust
use termlens::Key;

#[test]
fn down_selects_the_next_task_and_q_quits() -> termlens::Result<()> {
    // Starts `myapp` of this package at 80x24, with an empty environment and
    // 5 seconds for every wait.
    let mut t = termlens::bin!("myapp")?;

    // Wait for the text the program draws last, then until the picture stands
    // still, and compare it with the saved one, colours included.
    termlens::assert_screen_snapshot!(t, after = |s| s.contains("q quit"));

    // After a key, wait for what the key CHANGES, and look at the screen that
    // the wait returns.
    t.send(Key::Down)?;
    let screen = t.wait_until(|s| s.contains("> Call Ada"))?;
    assert!(!screen.contains("> Buy milk"), "both selected:\n{screen}");

    // Quit, and check that the terminal was given back.
    t.send(Key::Char('q'))?;
    let status = t.wait_exit()?;
    assert!(status.success(), "{status}");
    let screen = t.screen();
    assert!(!screen.alternate_screen() && screen.cursor_visible());
    Ok(())
}
```

The first run fails and writes `tests/snapshots/….snap.new`. Read it, then
accept it. `cargo insta review` asks for each one and needs a terminal.
`cargo insta accept` takes all and does not.

## Which wait?

| You want | Use | It returns |
|---|---|---|
| a text or a state to appear | `wait_until(\|s\| …)` | the `Screen` it accepted |
| a whole picture for a snapshot | `assert_screen_snapshot!(t, after = \|s\| …)`, or `snapshot_after(\|s\| …)` | the macro nothing, the method the `Screen` at rest |
| one fact after a resize | `resize_and_wait(cols, rows, \|s\| …)`, naming what is drawn last | the `Screen`, perhaps half drawn |
| a snapshot after a resize | `resize(cols, rows)`, then the macro with something only the new layout has | |
| the picture to stop changing, whatever it shows | `wait_stable(quiet)` | the `Screen` |
| the program to end | `wait_exit()` | its `ExitStatus` |
| each complete frame of a program that marks its frames (DEC 2026, which stock ratatui does not) | `wait_frame(\|s\| …)` | the `Screen` |

On a screen that never stands still (a spinner, a fast clock), `snapshot_after`
and the macro given the terminal only time out. Take the screen that
`wait_until` returns, hide what moves, and compare that:
`assert_screen_snapshot!(&screen.mask_rect(cols, rows))`.

`wait_until` also sees what is there only briefly, such as a spinner: it is
enough that the program pauses after drawing it, even for a millisecond.

## Rules, and why

1. **Never sleep.** A sleep is too short on a busy machine and too long
   everywhere else. Every wait above returns as soon as it can. The one
   exception is `send_after(delay, key)` for a key after `Esc`: without the
   gap, both together are one `Alt` chord.
2. **Look at the screen that the wait returns.** `t.screen()` after a wait is
   another moment. Does the program draw the second thing later than the
   first? Then ask for both in one wait:
   `wait_until(|s| s.contains("NORMAL") && s.contains("1/10"))`.
3. **After an input, wait for something that was not true before it.** Else
   the old picture answers. When something closes, ask for two things at once:
   it is gone, and what the key changed elsewhere is there.
4. **Wait for what is drawn last** before you look at the whole screen. It can
   be half drawn, and nothing on it says so.
5. **Text and cells are `(row, col)`; sizes and the mouse are `(col, row)`.**
   `find`, `cell`, `cursor` give and take the row first. `size`, `resize`,
   `click`, `scroll`, `drag`, `rect_text`, `mask_rect` take the column first.
6. **`bin!` hands down no environment.** The program sees `TERM`, `SHELL` and
   what you add with `env(…)`: no `HOME`, `PATH`, `LANG`, `NO_COLOR`. A plain
   `Terminal::builder()` hands down everything unless you call `env_clear()`.
   Either way a program finds your home folder, and reads and writes there:
   give it another one with `env("HOME", dir)`.
   [Recipe 10](references/cookbook.md#10-a-program-that-remembers-something)
   has it ready.
7. **Think in cells.** 漢 or an emoji fills two. A line that wraps is two
   rows: `contains` does not join them, `logical_text()` does. What has
   scrolled away is in `full_text()`.
8. **Return `termlens::Result<()>` and use `?`.** A wait that fails prints its
   own line in the test, the reason and the screen.
9. **End the program in every test.** Check its exit status, and that it has
   switched off what it switched on: no `alternate_screen()`,
   `cursor_visible()`, no `mouse_mode()`, no `bracketed_paste()`, no
   `focus_events()`. After a crash too: a panic hook often forgets the mouse.
   [Recipe 9](references/cookbook.md#9-quitting-ctrlc-and-a-crash) has it
   ready, raw mode included.
10. **Never accept a saved screen unseen.** No `INSTA_UPDATE=always`. A change
    you cannot explain is a fault of the program.
11. **Show that the program listens before you rely on it.** Before the first
    key, wait for its first screen: a key that comes earlier can be lost or
    mean something else. Before the first resize, press a key and wait for
    its effect: a resize that comes earlier is lost, about one time in a
    hundred on a busy machine.
12. **Enter is a key:** `send_str("Ada")`, then `send(Key::Enter)`. A `\n` in
    the text is not Enter.
13. **See each test fail once.** Change the program, or the text you wait for,
    and run it. A test that stays green checks nothing.

On Windows, text, colours, cursor, keys, resize and the mouse work. Frames,
pictures, `line_wrap()` and `focus_events()` need Microsoft's newer console, and
on Windows Server 2022 the mouse does too:
[one line in the workflow](references/snapshots-and-ci.md#on-windows) brings it.
Signals do not exist there. Mark a test that cannot run
`#[cfg_attr(windows, ignore = "…")]` with the reason, not the whole file. What
termlens cannot do at all is in
[LIMITATIONS.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/LIMITATIONS.md).

## When a test fails

Read the first line of the message, then the screen and its styles below it. All messages,
with reason and remedy, are in
[references/when-a-test-fails.md](references/when-a-test-fails.md). The usual ones:

| The message says | Usual reason |
|---|---|
| `timed out after …: the condition of … never became true` | the text is there, but spelled differently, cut off by the edge, wrapped over two rows, or scrolled away |
| `terminal closed (EOF) … the program has ended: …` | the program ended first, often by a crash. The last screen shows it |
| `… note: … queried the terminal … and received no answer …` | the program waits for an answer that termlens does not give |
| `input not receivable: …` | the program has not asked for the mouse yet, or the two numbers are swapped |

A test that fails now and then breaks rule 2, 3, 4 or 11. Do not raise the
timeout: find the race.

## Before you finish

- [ ] No `sleep`. Every wait after an input names what the input changes.
- [ ] Each snapshot of a whole screen comes from the macro or `snapshot_after`.
- [ ] Each test ends the program, and checks the status and the terminal (rule 9).
- [ ] What the program reads from its environment is set in the test.
- [ ] Every new or changed snapshot was looked at.
- [ ] Each new test was seen failing once (rule 13).
- [ ] The tests pass several times in a row, also with `--test-threads=16`.
