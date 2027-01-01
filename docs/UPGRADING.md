# Upgrading termlens

What to change in your tests when you move to a new version. Each table has
what you have now on the left, and what to write instead on the right. A version
after 0.9 that is not here needs no change in a test. But in any version a saved
screen can come out different, because it has come closer to that of a real
terminal. Look at the difference, then accept the new one.

What else is new is in the [changelog](../CHANGELOG.md), and each section there
begins with a short part.

- [From 0.11 to 0.12](#from-011-to-012)
- [From 0.10 to 0.11](#from-010-to-011)
- [From 0.9 to 0.10](#from-09-to-010)

To upgrade, ask for the new version and run your tests:

```sh
cargo add --dev termlens@0.12
cargo test
cargo insta review     # if snapshots have changed: look, then accept
```

## From 0.11 to 0.12

Most tests compile and pass as they are. First the changes that the compiler
shows, then those that only a run shows.

### The compiler shows these

| Before | Now |
| --- | --- |
| `t.wait_until(a)` or `t.wait_idle(q)` is the last expression of a function that returns `Result<()>` | `t.wait_until(a).map(drop)`, or let the function return the `Screen` |
| `match t.wait_until(a) { Ok(()) => …` | `Ok(_) => …` |
| `t.wait_until(a).map(\|()\| t.screen())` | `t.wait_until(a)`: it returns that screen |
| `Error::Timeout { waiting_for, timeout, screen }` in a pattern | `Error::Timeout { waiting_for, timeout, screen, .. }` |
| the same for `Eof`, `Spawn`, `Emulator` and `Write` | add `..` |
| `Error::Size(_)`, `Error::Pty(_)`, `Error::Input(_)`, `Error::Parse(_)` | `Error::Size { .. }`, and so on |
| `Error::Input(message)` | `Error::Input { message, .. }` |
| a test that builds an `Error` itself, other than `Error::Io` | call something that fails that way |
| a `match` on `GraphicsTransmission` with all five variants | add an arm `_ => …` |
| Cargo warns that `[profile.dev.package.vt100]` in your `Cargo.toml` matches nothing | Take its two lines out. Those for `termlens` are enough. |

### A run shows these

| Before | Now |
| --- | --- |
| `t.send(key)?; t.wait_stable(q)?;` could return the screen from before the key | It returns the answer to the key if that begins within `q`. A snapshot that was recorded too early fails: look at the difference, then accept the new one. |
| the same, with a program that can need longer than `q` for its answer | Name what the answer shows: `t.snapshot_after(\|s\| s.contains("page 2"))?` |
| `t.wait_idle(q)?;` as a pause before the first input to a program that draws nothing, such as `cat` | It times out. Send at once: the terminal keeps the input until the program reads it. |
| `s.contains("q")` is true where the screen shows a `q` with a mark under it | Write the whole character: `s.contains("q\u{353}")`. |
| `s.contains("\u{353}")` looks for the mark alone | `s.text().contains('\u{353}')` |
| `s.contains("⚠ Low")` is false where the screen shows `⚠️ Low` | It is true. |
| on Windows, `s.title()` is the path of the program until that sets a title | It is empty until then. A screen saved as SVG or JSON held the path: look at the difference, then accept the new one. |
| on Windows, a program has the variables that stand in the registry, such as `PATH`, whatever the test process has | It has those of the test process, as on the other systems. |
| on Windows, `.spawn("myapp.exe")` starts a file in the folder of the package | `.spawn("./myapp.exe")`: a name alone is looked for on `PATH`. |
| on Windows, a program that was started by a relative path shows that as its own name, such as `usage: target/debug/myapp.exe` | It shows the whole path. Look for the end of it, `myapp.exe`. |
| on Windows, a program shows `\\?\C:\…` as its folder, because `current_dir` got a path from `std::fs::canonicalize` | It shows `C:\…`, as with `std::process::Command`. Take the `\\?\` off the path that the test looks for. |
| the line number is cut out of the text of `Error::Parse` | `Error::Parse { line, .. }` has it, as an `Option<usize>`. |
| `s.unsupported()` lists `^[[22;0;0t` and `^[[23;0;0t` after a curses program, such as `less` | They are not on the list, and `s.title()` is the title from before the program. |
| `s.unsupported()` lists `^[[?7l` after a program such as `fzf` | It is not on the list. What such a program writes past the edge is cut off there, and does not go on in the next row. |
| `s.unsupported()` lists `^[[s` and `^[[u`, `^[[?1048h` and `^[[?1048l`, or `^[[?1047h` and `^[[?1047l` | They are not on the list. The cursor goes back to where the program saved it, and the last two go to the alternate screen and back. |
| `assert_eq!(s.unsupported(), ["^[[59m"]);` after a program made with `ratatui` | `assert!(s.unsupported().is_empty());` |
| `s.unsupported()` lists `^[[?3;4l`, `^[[>4;0m`, `^[[<1u`, `^[]104` or another sequence that only switches off what was never on, or a control character that does nothing, such as `^@` | They are not on the list. |
| a test looks for `waiting for the screen predicate to hold` in the text of an error | Look for the beginning, `timed out after` or `terminal closed (EOF)`, which stays. |
| a test looks for `already exited` or `the child is gone` there | Look for `has ended`: `the program has ended: exit code 0`. |
| a test sends another key right behind an `Esc` that ends the program | That key can be an error, `the program has ended`. Take it out, and wait for the end: `t.wait_exit()?`. |
| a screen saved as SVG or HTML | Its rows are lower, 16 px in an SVG where they were 18, so that the sides of a box have no gaps. Accept the new one. |
| a snapshot of the `{:?}` of a `Screen`, as `insta::assert_debug_snapshot!` takes it | The colours and styles of the screen are listed below its text. Look at the difference, then accept the new one. |
| a snapshot with styles, of a program that writes bold and dim at once, or a double or curly underline | The text is both bold and dim, and it is underlined. Look at the difference, then accept the new one. |
| the same, of a program that draws in colour, such as over half of a wide character, or past the end of the last row | Blank cells have the colours of xterm in more places. Look at the difference, then accept the new one. |
| `s.logical_text()` cuts a wrapped line in two after a resize, or before a wide character | It stays one line. What a narrower window has cut off is missing in it. |
| `s.unsupported()` lists `^[[4:3m`, `^[[21m`, `^[[20h`, `^[[a`, `^[[e` or `^[#8` | They are not on the list: termlens carries them out. |
| `s.unsupported()` is empty, though the program writes a sequence with a mistake in it, such as `^[[2:3H` or `^[[48m` | The sequence is on the list. Repair the program, or pin the entry. |
| a screen saved as JSON | Most come out the same. `wrapped`, `unsupported`, `visual_bells` and the looks of the cells can differ, for the reasons above. Look at the difference, then accept the new one. |

Rarer ones are in the [changelog](../CHANGELOG.md) under "Fixed", for example
where the next character goes after a full row, which side of an image `cells()`
has, or which files `spawn` refuses. And a screen saved in a format without
names, such as `postcard`, has to be saved anew.

### Better, and not needed

`wait_until` and `wait_idle` return the screen that they accepted, as the other
waits do. So a test can look at that one, and not at a later one:

```rust
let screen = t.wait_until(|s| s.contains("Saved"))?;
assert!(!screen.contains("modified"));
```

A key right after `Esc` needs no pause any more in a program made with crossterm, such
as one with `ratatui`, because termlens lets the program read the `Esc` first. Keep the
pause for a program that itself waits for more after one: vim, Neovim, and those made
with Textual, Bubble Tea or Node.js. `send_after` says for how long.

## From 0.10 to 0.11

`Screen::unsupported()` returns a view, `Unsupported`, in place of a slice, and
`Screen::unsupported_overflow()` is gone.

| Before | Now |
| --- | --- |
| `assert!(s.unsupported().is_empty()); assert_eq!(s.unsupported_overflow(), 0);` | `assert_eq!(s.unsupported(), []);` |
| `s.unsupported().iter().map(\|q\| &**q)` | `s.unsupported().iter()` |
| `s.unsupported().iter().any(\|q\| &**q == "^[[5m")` | `s.unsupported().contains("^[[5m")` |
| `&*s.unsupported()[0]` | `s.unsupported().iter().next()` |
| `s.unsupported_overflow()` | `s.unsupported().overflow()` |

## From 0.9 to 0.10

| Before | Now |
| --- | --- |
| `assert_screen_snapshot!(t)` records text only, at once | It waits until the picture is at rest, and records the styles too. `styles = false` leaves them out. The test has to return a `Result`, since the macro uses `?`. |
| `t.drag(MouseButton::Left, (2, 1), (8, 4))` | `t.drag(MouseButton::Left, 2, 1, 8, 4)`: column and row, then column and row |
| `s.row_text(99)` is an empty text when the screen has no such row | It panics. Ask `s.rows()` first. |
| `Style { bold: true, ..Style::default() }` | `let mut style = Style::default(); style.bold = true;` |

Breaking changes before 0.10 are in the [changelog](../CHANGELOG.md), under
"Changed" and "Removed".
