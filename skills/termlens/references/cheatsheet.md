# Cheat sheet

<!-- A copy of docs/CHEATSHEET.md, made by tools/skill.sh: change it there. -->

Keys, coordinates, colours, environment variables and defaults on one page.
Every line in the tables below is exercised by the repository's test suite
([`crates/termlens/tests/cheatsheet.rs`](https://github.com/vyncint/termlens/blob/v0.12.0/crates/termlens/tests/cheatsheet.rs),
and [`fixtures/ratatui-app/tests/colour_names.rs`](https://github.com/vyncint/termlens/blob/v0.12.0/fixtures/ratatui-app/tests/colour_names.rs)
for the names in ratatui and crossterm).

## Keys

| Key | Write |
| --- | --- |
| a letter | `t.send(Key::Char('j'))?` |
| a text | `t.send_str("Ada")?`, and Enter as a key of its own: `\n` in the text is not the Enter key |
| Enter, Esc, Tab, Shift+Tab, Backspace, Delete, Insert | `Key::Enter`, `Key::Esc`, `Key::Tab`, `Key::BackTab`, `Key::Backspace`, `Key::Delete`, `Key::Insert` |
| arrows, Home, End, Page Up, Page Down, F1 to F12 | `Key::Up`, `Key::Down`, `Key::Left`, `Key::Right`, `Key::Home`, `Key::End`, `Key::PageUp`, `Key::PageDown`, `Key::F(5)` |
| Ctrl+C, Alt+x | `Key::Ctrl('c')`, `Key::Alt('x')` |
| Ctrl, Alt or Shift with an arrow, Home, End, Page, Insert, Delete or F key | `Key::Right.ctrl()`, `Key::Up.shift()`, `Key::F(5).ctrl().shift()` |
| Alt+Enter | `t.send_str("\x1b\r")?` (`Key::Enter.alt()` compiles and panics) |
| a key right after Esc | `t.send(Key::Esc)?`, then the key. termlens lets the program read the Esc first, so the two are not Alt+key. Some programs wait for more after an Esc, vim for 0.1 s and those made with Node.js for 0.5: `t.send_after(Duration::from_millis(600), Key::Char('j'))?` |
| pasted text | `t.paste("…")?` |
| Ctrl+1, Ctrl+Enter, Shift+Enter | not possible: a classic terminal has no code for them |

## Row or column first?

```text
             column 0  column 10
             │         │
   row 0 ──  ....................
   row 1     ....................
   row 2 ──  ..........X.........
   row 3     ....................
```

| Order | Where |
| --- | --- |
| row first | a cell you look up: `find("X") == Some((2, 10))`, `cell(2, 10)`, `cursor()` |
| column first | the mouse, sizes and rectangles: `click(10, 2)`, `scroll(10, 2, …)`, `size(20, 4)`, `resize(20, 4)`, `rect_text(10..11, 2..3)` |

## Colours in a saved screen

A [saved screen](https://github.com/vyncint/termlens/blob/v0.12.0/docs/SNAPSHOT-FORMAT.md) writes a colour as its number: `fg=6` is
cyan text, `bg=1` a red background.

| Number | Colour | in ratatui | in crossterm | | Number | Colour | in ratatui | in crossterm |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | black | `Black` | `Black` | | 8 | dark grey | `DarkGray` | `DarkGrey` |
| 1 | red | `Red` | `DarkRed` | | 9 | bright red | `LightRed` | `Red` |
| 2 | green | `Green` | `DarkGreen` | | 10 | bright green | `LightGreen` | `Green` |
| 3 | yellow | `Yellow` | `DarkYellow` | | 11 | bright yellow | `LightYellow` | `Yellow` |
| 4 | blue | `Blue` | `DarkBlue` | | 12 | bright blue | `LightBlue` | `Blue` |
| 5 | magenta | `Magenta` | `DarkMagenta` | | 13 | bright magenta | `LightMagenta` | `Magenta` |
| 6 | cyan | `Cyan` | `DarkCyan` | | 14 | bright cyan | `LightCyan` | `Cyan` |
| 7 | light grey | `Gray` | `Grey` | | 15 | white | `White` | `White` |

`Color::Red` is `1` in ratatui and `9` in crossterm, so check the number when
reading a saved screen. `16` to `255` are the rest of the 256-colour palette,
and `#1e1e2e` is an exact RGB colour (`Color::Rgb(0x1e, 0x1e, 0x2e)`). In a
test, assert on `cell.style().fg == Color::Indexed(6)`. The real shade depends
on the terminal's theme, so termlens keeps the number.

## What the program sees of your environment

| Variable | `Terminal::builder()` | `termlens::bin!` or `env_clear()` |
| --- | --- | --- |
| `TERM` | `xterm-256color` | `xterm-256color` |
| `SHELL` | yours | `/bin/sh` |
| `COLUMNS`, `LINES` | not set: the size comes from the terminal | not set |
| `PATH`, `HOME`, `LANG`, `NO_COLOR`, `COLORTERM`, all others | yours | not set |
| to set one | `.env("NO_COLOR", "1")` | `bin!("app", env("NO_COLOR", "1"))` |

A program finds your home folder without `HOME` too, because the system knows
it. A shell or a Python prompt keeps its history there, and an editor its
settings. `.env("HOME", dir)` gives a program a folder of its own:
[recipe 10](cookbook.md#10-a-program-that-remembers-something) shows how.

## Limits, and how to change them

| Limit | Default | Change |
| --- | --- | --- |
| size of the screen | `80x24` | `size(cols, rows)`, 2 to 1,000 each |
| time a wait may take | 5 s | `timeout(…)` for all, `wait_until_for(…, time)` for one |
| rest that `snapshot_after` and `assert_screen_snapshot!` ask for | 100 ms after the last change or the last input | fixed; `wait_stable(time)` lets you choose |
| lines kept after they have left the window | 1,000, text only | `scrollback(n)`, colours too with `scrollback_styles(true)` |
| data of pictures (sixel, kitty) | 4 MiB | `capture_graphics(bytes)` |
| complete frames for `wait_frame` | the last 8 | fixed |
