# Repair or review tests of a terminal program

1. **Run them as they are**, several times, and beside others:
   `cargo test --test NAME -- --test-threads=16`. Note which fail, and with
   which first line: [what it means](when-a-test-fails.md).
2. **Go through the table below.** Each left side is a fault, also in a test
   that is green today.
3. **See each test fail.** Change the program in the way the test should
   notice: leave out the line that draws the answer, give two keys each
   other's work, forget to switch the mouse off. A test that stays green
   checks nothing. Undo the change.
4. **Look at every saved screen** that is new or has changed, and say why it
   is right.

## Write this, not that

| You see, or are about to write | Write instead |
|---|---|
| `std::thread::sleep(…); let s = t.screen();` | `let s = t.snapshot_after(\|s\| s.contains("…"))?;` |
| `t.wait_until(a)?; assert!(t.screen().b);` | `let s = t.wait_until(a)?; assert!(s.b);`. Where the program draws `b` after `a`: `t.wait_until(\|s\| a(s) && b(s))?` |
| `t.wait_until(\|s\| s.contains("title"))?; insta::assert_snapshot!(t.screen());` | `termlens::assert_screen_snapshot!(t, after = \|s\| s.contains("…drawn last…"));` |
| a wait for a text that was there before the key | the text that only the key brings: `"> Call Ada"`, not `"Call Ada"` |
| `t.send(Key::Enter)?` or `t.click(3, 4)?` right after the start | first `t.wait_until(\|s\| s.contains("> Buy milk"))?`, and for the mouse `s.mouse_mode() != MouseMode::None` as well |
| `t.resize(100, 30)?` right after the first screen | first a key and its effect: `t.send(Key::Down)?; t.wait_until(\|s\| s.contains("> Call Ada"))?;` |
| `t.resize(100, 30)?; t.wait_until(\|s\| s.contains("Ready"))?;` | `t.resize_and_wait(100, 30, \|s\| s.contains("Ready"))?;`. The plain wait accepts the old picture, which has the new size at once |
| `let s = t.resize_and_wait(…)?; insta::assert_snapshot!(s);` | `t.resize(…)?;` and the macro: the screen from `resize_and_wait` can be half drawn |
| `t.click(row, col)` with what `find` returned | `t.click(col, row)` |
| `t.send_str("quit\n")` | `t.send_str("quit")?; t.send(Key::Enter)?;` |
| `t.wait_until(\|s\| s.contains("> "))` at an empty prompt | `s.contains(">")`: blanks at the end of a row are not searched |
| `t.screen().contains("done")` after much output | `t.screen().full_text().contains("done")`: it has scrolled away |
| `.timeout(Duration::from_secs(60))` against a test that fails now and then | find the race (rules 2, 3, 4 and 11). One slow step gets `wait_until_for` |
| `t.wait_frame(…)` against a ratatui program | `t.snapshot_after(…)`: ratatui does not mark its frames |
| `assert_screen_snapshot!(t, …)` while a spinner turns | take the screen that `wait_until` returns, hide the spinner with `mask_rect`, compare that |
| `insta::assert_snapshot!(t.screen().text())` | the macro. The text alone has neither size nor cursor nor colours |
| `Terminal::builder().spawn("myapp")` for a program of this package | `termlens::bin!("myapp")`: a name on `PATH` is another program |
| `#![cfg(unix)]` over a whole file | `#[cfg_attr(windows, ignore = "…")]` on each test that Windows cannot do |
| a test that never ends the program | the key that quits, `wait_exit()?`, the status, and the terminal given back (rule 9) |
| `INSTA_UPDATE=always cargo test` | `cargo insta review`, and read every difference |
| `.unwrap()` on every step | `-> termlens::Result<()>` and `?` |

What changed in termlens itself from version to version, with the old and the
new way to write it, is in
[UPGRADING.md](https://github.com/vyncint/termlens/blob/main/docs/UPGRADING.md).
