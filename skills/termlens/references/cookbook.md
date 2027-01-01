# Cookbook

<!-- A copy of docs/COOKBOOK.md, made by tools/skill.sh: change it there. -->

Eleven everyday jobs, each with a complete test to copy. The first ten test
`myapp`, a small list of tasks:

```text
Tasks                                       3 open
┌────────────────────────────────────────────────┐
│> Buy milk                                      │
│  Call Ada                                      │
│  Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
Up/Down move   a add   d done   q quit
```

Put the name and the texts of your own program in their place. Each test is a
file of its own in the folder `tests/` of your package, such as
`tests/keys.rs`. This repository runs all of them on Linux, macOS and Windows,
against [this program](https://github.com/vyncint/termlens/blob/v0.12.0/fixtures/cookbook/src/main.rs), and checks that the
screens below are the ones it draws.

| | To test | The test notices |
| --- | --- | --- |
| 1 | [a command that prints something and ends](#1-a-command-that-prints-something-and-ends) | a wrong text, a wrong exit code |
| 2 | [what a key changes](#2-what-a-key-changes) | a key that does nothing, or the wrong thing |
| 3 | [a form: type, correct, send off](#3-a-form-type-correct-send-off) | lost letters, a broken Backspace |
| 4 | [a password](#4-a-password) | a password that can be read on the screen |
| 5 | [the selected row, by its colour](#5-the-selected-row-by-its-colour) | a highlight on the wrong row, or on two |
| 6 | [another size of the window](#6-another-size-of-the-window) | a layout that breaks |
| 7 | [a click on an entry](#7-a-click-on-an-entry) | a click that hits the row next to it |
| 8 | [a screen with a clock or a spinner](#8-a-screen-with-a-clock-or-a-spinner) | everything else on it, without a red test each second |
| 9 | [quitting, Ctrl+C and a crash](#9-quitting-ctrlc-and-a-crash) | a terminal that stays unusable afterwards |
| 10 | [a program that remembers something](#10-a-program-that-remembers-something) | what is lost after the end, and a test that used your own settings |
| 11 | [a program that is not written in Rust](#11-a-program-that-is-not-written-in-rust) | the same as above |

A larger example is [termlens-demo](https://github.com/vyncint/termlens-demo):
a program with tabs, lists, a dialog and the mouse, and its tests.

## 1. A command that prints something and ends

`myapp list` prints the tasks:

```text
[ ] Buy milk
[ ] Call Ada
[ ] Water the plants
3 tasks
```

```rust
#[test]
fn list_prints_the_tasks() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["list"]), size(40, 6))?;

    // Wait for the last line, then for the end of the program.
    t.wait_until(|s| s.contains("3 tasks"))?;
    let status = t.wait_exit()?;
    assert!(status.success(), "{status}");

    termlens::assert_screen_snapshot!(t);
    Ok(())
}

#[test]
fn an_unknown_command_is_refused() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["lsit"]))?;
    t.wait_until(|s| s.contains("unknown command: lsit"))?;
    assert_eq!(t.wait_exit()?.code(), Some(2));
    Ok(())
}
```

**What goes wrong most often:** the first run. It is red, because there is no
saved screen yet. Look at the new one with `cargo insta review`, and accept it
if it is right. From then on the test compares.

On macOS a program that ends at once can, rarely, lose what it printed.
[This is what helps then](when-a-test-fails.md#a-test-that-fails-now-and-then).

## 2. What a key changes

After the Down key and `d`, the second task is selected and done:

```text
Tasks                                       2 open
┌────────────────────────────────────────────────┐
│  Buy milk                                      │
│> Call Ada (done)                               │
│  Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
Up/Down move   a add   d done   q quit
```

```rust
use termlens::Key;

#[test]
fn down_selects_the_next_task_and_d_marks_it_done() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    t.wait_until(|s| s.contains("> Buy milk"))?;

    t.send(Key::Down)?;
    // The wait returns the screen it accepted: look at that one.
    let screen = t.wait_until(|s| s.contains("> Call Ada"))?;
    assert!(!screen.contains("> Buy milk"), "both selected:\n{screen}");

    t.send(Key::Char('d'))?;
    t.wait_until(|s| s.contains("Call Ada (done)") && s.contains("2 open"))?;
    Ok(())
}
```

**What goes wrong most often:** waiting for something that was there before the
key. `Call Ada` is on the first screen too, so a wait for it returns at once,
with the old screen. `> Call Ada` is there only after the key.

## 3. A form: type, correct, send off

`a` opens a line for a new task:

```text
Tasks                                       3 open
┌────────────────────────────────────────────────┐
│> Buy milk                                      │
│  Call Ada                                      │
│  Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
New task: Feed the cats
```

```rust
use termlens::Key;

#[test]
fn a_new_task_can_be_corrected_while_typing() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    t.wait_until(|s| s.contains("q quit"))?;

    t.send(Key::Char('a'))?;
    t.wait_until(|s| s.contains("New task:"))?;
    t.send_str("Feed the cats")?;
    t.send(Key::Backspace)?;
    t.send(Key::Enter)?;

    let screen = t.wait_until(|s| s.contains("> Feed the cat"))?;
    assert!(!screen.contains("cats"), "Backspace did nothing:\n{screen}");
    assert!(screen.contains("4 open"), "not counted:\n{screen}");
    Ok(())
}
```

**What goes wrong most often:** `send_str("Feed the cat\n")`. The `\n` is not
the Enter key, and the form stays open. Send `Key::Enter` by itself.

## 4. A password

`myapp login` asks for a password and does not show what you type:

```text
Password:
Welcome!
```

```rust
use termlens::Key;

#[test]
fn the_password_stays_hidden() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["login"]))?;
    t.wait_until(|s| s.contains("Password:"))?;
    t.send_str("opensesame")?;
    t.send(Key::Enter)?;

    // The answer shows that the password has arrived.
    let screen = t.wait_until(|s| s.contains("Welcome!"))?;
    let text = screen.full_text(); // also what has scrolled away
    assert!(!text.contains("opensesame"), "it can be read:\n{text}");
    Ok(())
}
```

**What goes wrong most often:** checking too early. Without the wait for the
answer, the test looks before the program has had the chance to show the
password. Then it passes, whatever the program does.

**When the test fails only now and then,** with the password on the screen, the
program asks before it hides. What is typed in between can be read, by people
too. Switch off the display of what is typed first, and ask then.

**When it fails every time,** though nobody sees a password in the terminal, the
program writes it in hidden cells. It is there then, and can be copied.

## 5. The selected row, by its colour

Many programs mark the selected row with a colour alone. This is the same
screen as above, as termlens saves it. The list under `styles:` has everything
that is not plain text. Row 3, columns 1 to 48, is drawn in swapped colours:

```text
size: 50x8  cursor: hidden
Tasks                                       3 open
┌────────────────────────────────────────────────┐
│  Buy milk                                      │
│> Call Ada                                      │
│  Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
Up/Down move   a add   d done   q quit

styles:
0: 0-49 fg=6 bold
3: 1-48 reverse
```

```rust
use termlens::{Cell, Key};

/// How `myapp` marks the selected row: in swapped colours.
fn marked(cell: &Cell) -> bool {
    cell.style().reverse
}

#[test]
fn the_highlight_is_on_the_selected_row() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    t.wait_until(|s| !s.find_all_styled("Buy milk", marked).is_empty())?;

    t.send(Key::Down)?;
    let screen = t.wait_until(|s| !s.find_all_styled("Call Ada", marked).is_empty())?;

    // Nothing else is marked: this finds every stretch in swapped colours.
    let all = screen.runs_where(marked);
    assert_eq!(all.len(), 1, "{all:?}");
    Ok(())
}
```

**What goes wrong most often:** the number of a colour. `Color::Red` is 1 in
ratatui and 9 in crossterm. The
[cheat sheet](cheatsheet.md#colours-in-a-saved-screen) has all of them, and
`println!("{}", screen.with_styles())` shows what your program has used.

## 6. Another size of the window

In a window of 30 columns, `myapp` leaves out the frame and some of the keys:

```text
Tasks                   3 open
  Buy milk
> Call Ada
  Water the plants



a add   d done   q quit
```

```rust
use termlens::Key;

#[test]
fn a_narrow_window_still_shows_everything() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", size(50, 8))?; // columns, then rows
    t.wait_until(|s| s.contains("> Buy milk"))?;
    // First a key and its effect: now the program listens for sure.
    t.send(Key::Down)?;
    t.wait_until(|s| s.contains("> Call Ada"))?;

    t.resize(30, 8)?;
    // Only the new layout has no frame.
    termlens::assert_screen_snapshot!(t, after = |s| !s.contains("┌") && s.contains("q quit"));
    Ok(())
}
```

**What goes wrong most often:** a resize right after the start. Many programs
hear of a new size only once they look for events, a moment after their first
screen. A resize before that is lost, so this test presses a key first.

**With a clock or a spinner on the screen,** wait with `t.resize_and_wait(…)`.
It returns the screen, and [recipe 8](#8-a-screen-with-a-clock-or-a-spinner)
shows how to cover the clock in it.

## 7. A click on an entry

After a click on the third task:

```text
Tasks                                       3 open
┌────────────────────────────────────────────────┐
│  Buy milk                                      │
│  Call Ada                                      │
│> Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
Up/Down move   a add   d done   q quit
```

```rust
use termlens::MouseMode;

#[test]
fn a_click_selects_a_task() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp")?;
    // The program has to ask for the mouse before it can hear a click.
    let screen = t.wait_until(|s| s.contains("> Buy milk") && s.mouse_mode() != MouseMode::None)?;

    let (row, col) = screen.find("Water the plants").expect("the third task");
    t.click(col, row)?; // column first
    t.wait_until(|s| s.contains("> Water the plants"))?;
    Ok(())
}
```

**What goes wrong most often:** row and column the wrong way round. `find`
gives the row first, and `click` takes the column first. Swapped, this test
would click on `Call Ada`.

**On Windows Server 2022** this test needs
[Microsoft's newer console](https://github.com/vyncint/termlens/blob/v0.12.0/.github/actions/conpty/README.md). The one that
Windows has there does not say that the program asks for the mouse, and the
first wait runs out. On Windows Server 2025 and a current Windows 11 the test
runs as it is.

## 8. A screen with a clock or a spinner

With `--clock`, the time of day is in the first row, and it is another one in
every run:

```text
Tasks                                     12:34:56
┌────────────────────────────────────────────────┐
│> Buy milk                                      │
│  Call Ada                                      │
│  Water the plants                              │
│                                                │
└────────────────────────────────────────────────┘
Up/Down move   a add   d done   q quit
```

```rust
#[test]
fn everything_but_the_clock_is_compared() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["--clock"]), size(50, 8))?;
    let screen = t.wait_until(|s| s.contains("q quit"))?;

    // The clock is in the first row, from column 42 on. Look at it, then hide it.
    let clock = screen.rect_text(42.., ..1);
    assert_eq!(clock.matches(':').count(), 2, "no time of day: {clock:?}");
    termlens::assert_screen_snapshot!(&screen.mask_rect(42.., ..1));
    Ok(())
}
```

**What goes wrong most often:** giving the macro the terminal itself,
`assert_screen_snapshot!(t, …)`, while a spinner turns. The macro then waits
until nothing has changed for 100 ms, and that never happens. Here the wait
returns a screen, and the macro gets that one.

## 9. Quitting, Ctrl+C and a crash

A full-screen program changes the terminal: it draws on a second page, hides
the cursor and asks for the mouse. When it ends, all of that has to be as
before, after a crash too:

```rust
use termlens::{Key, MouseMode, Screen};

/// What a program has switched on, it has to switch off again.
fn assert_given_back(s: &Screen) {
    assert!(!s.alternate_screen(), "still on the alternate screen:\n{s}");
    assert!(s.cursor_visible(), "the cursor is still hidden:\n{s}");
    assert_eq!(s.mouse_mode(), MouseMode::None, "the mouse is still on");
    assert!(!s.bracketed_paste(), "pastes still come in brackets");
    assert!(s.line_wrap(), "long lines are cut off");
}

#[test]
fn q_and_ctrl_c_give_the_terminal_back() -> termlens::Result<()> {
    for key in [Key::Char('q'), Key::Ctrl('c')] {
        let mut t = termlens::bin!("myapp")?;
        t.wait_until(|s| s.contains("q quit"))?;
        t.send(key)?;
        let status = t.wait_exit()?;
        assert!(status.success(), "{status}");
        assert_given_back(&t.screen());
    }
    Ok(())
}

#[test]
fn a_crash_gives_it_back_too_and_says_why() -> termlens::Result<()> {
    let mut t = termlens::bin!("myapp", args(["--crash"]))?;
    t.wait_until(|s| s.contains("the task file is damaged"))?;
    let status = t.wait_exit()?;
    assert!(!status.success(), "{status}");
    assert_given_back(&t.screen());
    Ok(())
}

#[test]
#[cfg(unix)] // Windows has no `stty`
fn a_line_can_be_typed_again_afterwards() -> termlens::Result<()> {
    // Raw mode is not on the screen. So a shell starts the program, and
    // prints the settings of the terminal once it has ended.
    let mut t = termlens::Terminal::builder()
        .size(100, 30)
        .args(["-c", "\"$0\"; stty -a", env!("CARGO_BIN_EXE_myapp")])
        .spawn("sh")?;
    t.wait_until(|s| s.contains("q quit"))?;
    t.send(Key::Char('q'))?;
    let settings = t.wait_until(|s| s.contains("icanon"))?;
    assert!(!settings.contains("-icanon"), "still raw:\n{settings}");
    Ok(())
}
```

**What goes wrong most often:** the crash. After a panic, ratatui ends raw
mode and the alternate screen, and not what your program has switched on
itself. If the mouse stays on, each of its movements types letters into the
user's shell.

## 10. A program that remembers something

`myapp hello` asks who you are, and keeps the name in your home folder:

```text
Who are you? Ada
Hello, Ada!
```

The next time it says "Welcome back, Ada!" and asks nothing. So the test starts
it twice, with the same empty folder as its home:

```rust
use std::path::Path;

use termlens::{Key, Terminal};

/// Starts `myapp hello` with `home` as its home folder.
fn hello(home: &Path) -> termlens::Result<Terminal> {
    termlens::bin!(
        "myapp",
        args(["hello"]),
        env("HOME", home),
        env("USERPROFILE", home) // what Windows calls it
    )
}

#[test]
fn it_asks_for_the_name_only_once() -> termlens::Result<()> {
    // Empty at first, and deleted at the end: `cargo add --dev tempfile`.
    let home = tempfile::tempdir()?;

    let mut t = hello(home.path())?;
    t.wait_until(|s| s.contains("Who are you?"))?;
    t.send_str("Ada")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("Hello, Ada!"))?;
    assert!(t.wait_exit()?.success());

    let mut t = hello(home.path())?;
    t.wait_until(|s| s.contains("Welcome back, Ada!"))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
```

**What goes wrong most often:** the test works in your own home folder. `bin!`
passes no `HOME` on, but the system knows the folder too, and most programs ask
it then. So the test finds what you have saved and passes on your machine alone,
or it writes into your settings. On Windows some programs ask only the system.
Give such a one an option for the place of its settings.

## 11. A program that is not written in Rust

termlens starts any program. This one is `ask.py`:

```text
What is your name? Ada
Hello, Ada!
```

```rust
use termlens::{Key, Terminal};

#[test]
fn greets_by_name() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .size(40, 4)
        .current_dir("..") // ask.py is one folder above this Rust project
        .args(["ask.py"]) // first the arguments,
        .spawn("python3")?; // then the program

    t.wait_until(|s| s.contains("What is your name?"))?;
    t.send_str("Ada")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("Hello, Ada!"))?;

    let status = t.wait_exit()?;
    assert!(status.success(), "{status}");
    Ok(())
}
```

**What goes wrong most often:** `env_clear()`. It takes `PATH` away too, and
then `python3` is not found. [Test a program in any language](any-language.md)
goes the whole way, from an empty folder to CI.
