# The methods of termlens

[Start](#start-a-program) · [Wait](#wait) · [Keys, mouse, size](#keys-mouse-size) ·
[Read a screen](#read-a-screen) · [Hide a part](#hide-a-part-of-a-screen) ·
[Compare and draw](#compare-and-draw) · [Cells and colours](#cells-and-colours) ·
[Errors](#errors) · [Features](#features) · [A complete test](#a-complete-test-with-many-of-them)

Everything returns a `termlens::Result`, except where the table says otherwise.
The full reference is on [docs.rs](https://docs.rs/termlens).

## Start a program

`termlens::bin!("myapp")` starts a program of this package at 80x24, with an
empty environment and 5 seconds for every wait. A misspelled name does not
compile. Methods of the builder go behind the name, and replace a default:
`bin!("myapp", args(["--help"]), size(120, 40), env("NO_COLOR", "1"))`.

`Terminal::builder()…spawn("program")` starts any program, by its path or by a
name on `PATH`. Unlike `bin!`, it hands the environment of the test down. A
program of another package in the workspace has to be built first: `cargo test`
builds only those of the package it tests.

When the `Terminal` goes out of scope, it ends the program and everything the
program has started. A helper that has to live on needs `setsid`, and a file to
write to.

| Method of the builder | What it does |
|---|---|
| `size(cols, rows)` | 2 to 1,000 each |
| `timeout(time)` | the time of every wait and every input |
| `arg(a)`, `args([…])` | arguments for the program |
| `env(name, value)`, `envs([…])`, `env_clear()` | its environment. `env_clear` leaves `TERM` and `SHELL` |
| `current_dir(path)` | its working directory. Default: the folder of the package |
| `scrollback(rows)` | rows kept after they have left the window: 1,000 |
| `scrollback_styles(true)` | keep their colours too |
| `answer_queries(false)` | answer no question of the program about the terminal |
| `background_rgb(r, g, b)`, `foreground_rgb(r, g, b)` | the answers to "which colours do you have?" |
| `cell_size(width, height)`, `graphics(Graphics::Kitty)`, `capture_graphics(bytes)` | for a program that draws pictures |
| `record_budget(cells)` | how much `record` keeps |

## Wait

Each has a twin with a time of its own as the last argument:
`wait_until_for(|s| …, Duration::from_secs(30))`. A wait that fails carries
the screen.

| Method | Returns | It is over when |
|---|---|---|
| `wait_until(\|s\| …)` | `Screen` | the condition holds |
| `snapshot_after(\|s\| …)` | `Screen` | the condition has held, and nothing has changed for 100 ms. They count from the last change or the last input, and not before the program has drawn something |
| `wait_stable(quiet)` | `Screen` | nothing visible has changed for so long |
| `wait_idle(quiet)` | `Screen` | the program has written nothing at all for so long, which is stricter than needed |
| `resize_and_wait(cols, rows, \|s\| …)` | `Screen` | the condition holds on a screen drawn after the resize. Windows' own console repaints the old one itself, so there name something only the new layout has |
| `wait_until_matches(&regex)` | `Screen` | the pattern matches a row (feature `regex`) |
| `wait_frame(\|s\| …)` | `Screen` | a complete frame satisfies it. Only for a program that marks its frames (DEC 2026); stock ratatui does not |
| `wait_exit()` | `ExitStatus` | the program has ended: `success()`, `code()`, `signal()` |

`screen()` returns the screen of this moment without waiting, and no `Result`.

For a program that marks its frames: `record()` begins a recording and
`stop()` ends it, with `frames()` and `write_asciicast(path)`, and
`frame_timings()` says what each repaint took.

## Keys, mouse, size

| Method | What it does |
|---|---|
| `send(Key::Enter)` | presses a key. All keys are in the [cheat sheet](cheatsheet.md#keys) |
| `send_str("text")` | types a text, without Enter |
| `paste("text")` | pastes, marked as a paste if the program asked for that |
| `send_after(delay, key)` | a pause, then the key: for a key right after `Esc` |
| `click(col, row)` | the left button |
| `click_with(MouseButton::Right, col, row)` | another button, or `MouseButton::Left.ctrl()` |
| `drag(MouseButton::Left, from_col, from_row, to_col, to_row)` | press, move, release |
| `mouse_down(button, col, row)`, `mouse_up(button, col, row)` | the two halves, to look at the screen in between |
| `mouse_move(col, row)` | moves without a button. Few programs ask for that |
| `scroll(col, row, Scroll::Down)`, `scroll_with(Scroll::Down.ctrl(), col, row)` | one step of the wheel |
| `focus_in()`, `focus_out()` | the window is selected, or no longer |
| `resize(cols, rows)` | another size, without waiting for the answer |
| `signal(Signal::Term)` | a signal (not on Windows) |
| `pid()` | the number of the process, as an `Option` |

The mouse works once the program has asked for it. Wait for that:
`wait_until(|s| s.mouse_mode() != MouseMode::None)`.

## Read a screen

A `Screen` is one moment and never changes. Nothing here returns a `Result`.

| Method | Returns |
|---|---|
| `contains("text")` | `bool`. Only what is visible, whole characters, `é` in either spelling |
| `find("text")`, `find_all("text")` | the first `(row, col)` as an `Option`, all as a `Vec` |
| `find_by(\|cell\| …)` | the first cell that satisfies it, as `Option<(row, col)>` |
| `find_all_styled("text", \|cell\| …)` | every place of the text at which all cells satisfy it |
| `runs_where(\|cell\| …)` | every stretch of such cells: `row`, `cols`, `text` |
| `text()`, `row_text(row)`, `rect_text(cols, rows)` | the text, of all or of a part. `rect_text(0..20, ..3)` takes the columns first |
| `logical_text()`, `row_wrapped(row)` | the text with wrapped lines joined, and where a line goes on |
| `full_text()`, `scrollback_text()`, `scrollback_rows()` | with the rows that have scrolled away, only these, how many |
| `locate("text")` | on the screen or in the history: `Location::Screen { row, col }` or `Location::History { row, col }` |
| `cell(row, col)`, `scrollback_cell(row, col)` | `Option<&Cell>`. The second needs `scrollback_styles(true)`, which `styled_scrollback()` tells |
| `size()`, `cols()`, `rows()` | `(cols, rows)`, or one of them |
| `cursor()`, `cursor_visible()`, `cursor_shape()`, `cursor_blink()` | `(row, col, visible)`, and the rest |
| `alternate_screen()`, `bracketed_paste()`, `focus_events()`, `application_cursor()`, `insert_mode()` | what the program has switched on |
| `line_wrap()` | whether a long line goes on in the next row. It is so at first; `false` after the program's end means that the shell now cuts long lines |
| `mouse_mode()`, `mouse_modes()` | which mouse it asked for |
| `title()`, `clipboard()`, `links()` | window title, what it copied, hyperlinks |
| `bells()`, `visual_bells()` | how often it rang, how often it flashed |
| `graphics()` | the pictures it sent: `payloads()`, `total()`, `is_empty()` |
| `repaints()` | how many frames it has marked as complete |
| `unsupported()` | the sequences that asked for something termlens does not have, so a wrong picture can be told from a right one. Empty for most programs |

`contains` does not search the blanks at the end of a row: `contains("> ")`
never matches an empty prompt. Ask for `">"`.

## Hide a part of a screen

Each returns a new `Screen` in which every other cell stays where it was.

| Method | Leaves behind |
|---|---|
| `mask_rect(cols, rows)` | blanks: `mask_rect(42.., ..1)` |
| `mask_cells(\|cell\| …)` | blanks, in every cell that satisfies it |
| `mask_matching("text", '#')` | the character you give, for exactly this text |
| `mask_matches(&regex, '#')` | the same for a pattern (feature `regex`) |

## Compare and draw

| Method | What you get |
|---|---|
| `with_styles()` | the screen with a list of its colours, to print or to save |
| `old.diff(&new)` | a `ScreenDiff`: `is_empty()`, `cells()`, `changed_rows()`, `style_changes()`. Printed, it shows only the rows that differ |
| `to_ansi()`, `to_svg()`, `to_html()` | a picture, as a `String` |
| `Screen::parse(text)` | a saved screen read back, as a `Result` |

## Cells and colours

A `Cell` has `contents()`, `style()`, `is_wide()` and `is_wide_continuation()`:
a wide character fills two cells, and the second is empty. A `Style` has the
fields `fg`, `bg`, `bold`, `dim`, `italic`, `underline`, `reverse`, `blink`,
`conceal` and `strikethrough`. A colour is `Color::Default`,
`Color::Indexed(6)` or `Color::Rgb(0x1e, 0x1e, 0x2e)`. The
[cheat sheet](cheatsheet.md#colours-in-a-saved-screen) has the numbers.

## Errors

`termlens::Error` prints a readable text, also through `?` and `unwrap()`.
To match a kind, write `..` in the pattern: `Err(Error::Timeout { .. })`.

| Kind | When |
|---|---|
| `Timeout` | the time of a wait ran out |
| `Eof` | the program ended first, or closed its terminal |
| `Write` | an input could not be handed over |
| `Input` | the program has not asked for such an input, or the mouse is outside |
| `Spawn`, `Size` | the program did not start, the size is not possible |
| `Parse` | not a saved screen, with the number of the `line` |
| `Pty`, `Io`, `Emulator` | the system, or termlens itself |

`error.screen()` is the screen of the first three and of `Emulator`. With
`TERMLENS_ARTIFACT_DIR` set, each of these screens is also written to that
folder, for [CI](snapshots-and-ci.md#in-ci).

## Features

Only `insta` is on by default, for `assert_screen_snapshot!`.

| Feature | What it adds |
|---|---|
| `regex` | `wait_until_matches`, `matches`, `find_match`, `find_all_matches`, `mask_matches`. Flags go into the pattern: `(?i)` |
| `serde` | a `Screen` as JSON and back |
| `decode` | the pixels of the pictures a program draws |

In a debug build, `wait_stable`, `snapshot_after` and the macro are slow on a
large window. Do not use `--release` for that. Compile only termlens with
optimization, in the `Cargo.toml` of the workspace:

```toml
[profile.dev.package.termlens]
opt-level = 3
```

## A complete test with many of them

`myapp` is the list of tasks from the [cookbook](cookbook.md):

```rust
use termlens::{Color, Key, MouseMode};

#[test]
fn what_a_screen_can_tell() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", size(50, 8))?;
    let first = t.snapshot_after(|s| s.contains("q quit"))?;

    // Places: row first.
    assert_eq!(first.find("Tasks"), Some((0, 0)));
    assert_eq!(first.find("> Buy milk"), Some((2, 1)));
    assert_eq!(first.row_text(3).trim_matches(['│', ' ']), "Call Ada");
    // A part of the screen: columns first.
    assert!(!first.rect_text(.., 1..7).contains("quit"));

    // Colours: the title is bold, in colour 6, and one row is in swapped colours.
    let title = first.cell(0, 0).expect("on the screen").style();
    assert_eq!((title.fg, title.bold), (Color::Indexed(6), true));
    assert_eq!(first.find_by(|cell| cell.style().reverse), Some((2, 1)));
    let marked = first.runs_where(|cell| cell.style().reverse);
    assert_eq!((marked.len(), marked[0].row), (1, 2), "{marked:?}");

    // What the program has switched on.
    assert!(first.alternate_screen() && !first.cursor_visible());
    if cfg!(not(windows)) {
        assert_ne!(first.mouse_mode(), MouseMode::None);
    }

    // What a key has changed: two rows, and nothing else.
    t.send(Key::Down)?;
    let second = t.snapshot_after(|s| s.contains("> Call Ada"))?;
    let changes = first.diff(&second);
    let rows: Vec<u16> = changes.changed_rows().collect();
    assert_eq!(rows, [2, 3], "{changes}");
    Ok(())
}
```
