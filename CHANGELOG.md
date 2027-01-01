# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

**0.12.0 is the stability candidate**: from that release no promised item
changes incompatibly before 1.0. A change that must break one ships as a
new candidate (0.13.0) with a migration table and restarts the observation
window of the [1.0 readiness criteria](https://github.com/vyncint/termlens/blob/main/docs/STABILITY.md#the-10-readiness-criteria);
a patch release does not. 1.0 follows those criteria, not a date.

A breaking change is always listed under a **Changed** or **Removed**
heading, in a bullet that begins **Breaking:** — the semver gate in CI
reads that marker.

## [Unreleased]

## [0.12.0] - 2027-01-01

### In short

**New:** on Windows, tests have complete frames and pictures, with Microsoft's
newer console and one line in GitHub Actions. A wait returns the screen it
accepted. A failed one names its line in your test, shows colours too, and says
how the program ended.

**Faster:** one step of a test takes 0.1 ms where it took 3, in debug builds.

**Look at your snapshots if you** save screens as SVG, HTML or JSON, or with
styles. Plain text changes if saved too early after a key, and for programs that
switch line wrap off or save the cursor.

**Look at your tests if they** match on `Error`, end a helper function with a
wait, use `wait_idle` before the program draws, look for a letter without the
mark on it, pin what `unsupported()` lists, or on Windows name a program that is
not on `PATH`.
[docs/UPGRADING.md](https://github.com/vyncint/termlens/blob/main/docs/UPGRADING.md)
shows what to write instead.

### Security

- On Windows, the console of a terminal is no longer looked for in the current
  folder. When a process opened its first terminal, a `conpty.dll` in that
  folder was loaded, and its code ran. `termlens inspect` opens a terminal too.
  So it was enough to run that command, with any program, in a folder that came
  from somebody else and held such a file. The console is looked for in the
  folder of the running program, in those of Windows and in those on `PATH`.
  This concerns all versions before 0.12.0, on Windows only. (#1085)
- On Windows, an argument for a batch file such as `npm.cmd` can no longer start
  a command of its own. Windows' shell runs such a file, and it took an `&` in
  an argument for the end of the command: what stood behind it ran as the next
  one. This matters for a test that passes on text from somebody else. It
  concerns all versions before 0.12.0, on Windows only. (#1088)

### Changed

- **Breaking:** the quiet time of `wait_idle`, `wait_stable`, `snapshot_after`
  and `assert_screen_snapshot!` counts from the last output or the last input,
  whichever came later, and it does not begin before the program has drawn
  something. On a screen at rest the four returned at once after a key, with
  the picture from before it. So a test could record that picture as the
  answer to the key, and pass for good. And a program that took longer than
  the quiet time to its first text was recorded as a blank screen. A timeout
  now says so where the program has drawn nothing since it was started.
  (#988)

  | 0.11 | 0.12 |
  | --- | --- |
  | `t.send(key)?; t.wait_stable(q)?;` could return at once, with the screen from before the key | takes `q` at least, and returns the screen with the answer if that begins within `q`. A snapshot that was recorded too early fails: look at the difference, and accept the new one |
  | `t.wait_idle(q)?;` as a pause before the first input to a program that draws nothing, such as `cat` | times out. Send at once: the terminal keeps the input until the program reads it |

- **Breaking:** `wait_until` and `wait_until_for` return the `Screen` that
  the predicate accepted, and `wait_idle` and `wait_idle_for` the one that was
  quiet, as every other wait for a picture does. A test that looked at
  `screen()` next looked at another instant, and the program could have drawn
  in between. `t.wait_until(…)?;` compiles as before, without a new warning.
  (#982)

  | 0.11 | 0.12 |
  | --- | --- |
  | `t.wait_until(a)?; assert!(!t.screen().contains("b"));` | still compiles; better is `let s = t.wait_until(a)?; assert!(!s.contains("b"));` |
  | `t.wait_until(a)` as the last expression of a helper that returns `Result<()>` | `t.wait_until(a).map(drop)`, or return the `Screen` |
  | an arm `Ok(()) => …` | `Ok(_) => …` |
  | `.map(\|()\| t.screen())` | nothing: the wait returns that screen |

- **Breaking:** a needle matches whole characters. `contains`, `find`,
  `find_all`, `find_all_styled`, `locate` and `mask_matching` found a base
  under a mark wherever Unicode has no single character for the two: `q` in
  `q` with U+0353 under it, or a Thai consonant without its vowel sign, but
  not `e` in `é`. Now none of them is found. The presentation selectors
  U+FE0E and U+FE0F are left out on both sides, so `⚠ Low` finds `⚠️ Low`.
  `locate` follows the same rules in the history, and `mask_matching` masks
  what `find_all` finds. The `regex` methods are unchanged. (#983)

  | 0.11 | 0.12 |
  | --- | --- |
  | `s.contains("q")` is true where the screen shows `q` with U+0353 under it | false; write the whole character, `s.contains("q\u{353}")` |
  | `s.contains("\u{353}")` looks for a mark alone | `s.text().contains('\u{353}')` |
  | `s.contains("⚠ Low")` is false where the screen shows `⚠️ Low` | true |

- **Breaking:** the variants of `Error` have named fields and are
  `#[non_exhaustive]`, all but `Io`, so that one can get a further field
  without breaking a test that matches it. `Pty`, `Size`, `Input` and `Parse`,
  which held one `String`, have a `message`, and `Parse` has the number of the
  `line` beside it, which stood in its text alone. (#992)

  | 0.11 | 0.12 |
  | --- | --- |
  | `Error::Timeout { waiting_for, timeout, screen }` in a pattern | `Error::Timeout { waiting_for, timeout, screen, .. }`, and `..` in the patterns of `Eof`, `Spawn`, `Emulator` and `Write` too |
  | `Error::Size(_)`, and so `Pty`, `Input` and `Parse` | `Error::Size { .. }` |
  | `Error::Input(message)` | `Error::Input { message, .. }` |
  | the line number cut out of the text of `Error::Parse(text)` | `Error::Parse { line, .. }`, an `Option<usize>` |
  | a test that builds such a variant itself | not possible outside of termlens; call something that fails that way |

- **Breaking:** `Screen::unsupported()` no longer lists a sequence that only
  switches off what was never on. A program made with `ratatui` takes the
  colour of underlines back in every frame (`CSI 59 m`), and `tput reset` asks
  for 80 columns instead of 132 (`CSI ? 3 l`). termlens has neither, so its
  screen is right, and a test had to name such a sequence for nothing. What
  switches the thing on is listed as before. A control character for which no
  terminal does anything is not listed any more either, such as NUL.

  | 0.11 | 0.12 |
  | --- | --- |
  | `assert_eq!(s.unsupported(), ["^[[59m"]);` after a program made with `ratatui` | `assert!(s.unsupported().is_empty());` |
  | `^[[?3;4l`, `^[[>4;0m`, `^[[<1u`, `^[]104` or `^@` in such a list | leave it out |
  | a screen saved as JSON has one of them under `unsupported` | the new one has not: accept it |

- **Breaking:** `Screen::title()` is the title from before a program again,
  once the program has given it back. Every curses program puts the title aside
  before it sets its own (`CSI 22 ; 0 ; 0 t`) and brings it back at its end
  (`CSI 23 ; 0 ; 0 t`). vim does the same in its own way. termlens carries
  both out now, with ten places for titles, as xterm has them. So
  `Screen::unsupported()` no longer lists the two.

  | 0.11 | 0.12 |
  | --- | --- |
  | `assert_eq!(s.unsupported(), ["^[[22;0;0t", "^[[23;0;0t"]);` after a curses program | `assert!(s.unsupported().is_empty());` |
  | `s.title()` after such a program is the title that it had set | the title from before it |

- **Breaking:** a program can switch line wrap off (`CSI ? 7 l`), as `fzf` and
  many programs written in Go do. What is too long for its row then ends in the
  last column, where each character takes the place of the one before, as in
  xterm. In termlens it went on in the next row, over what stood there, and
  `Screen::unsupported()` listed the sequence. A program that asks for the mode
  (`CSI ? 7 $ p`) is told whether it is on, and no longer that it always is.

  | 0.11 | 0.12 |
  | --- | --- |
  | `assert_eq!(s.unsupported(), ["^[[?7l"]);` after such a program | `assert!(s.unsupported().is_empty());` |
  | a line that such a program writes past the edge goes on in the next row | it is cut off. A snapshot can change: look at the difference, then accept the new one |

- **Breaking:** a program can save the cursor with `CSI s` and go back to it with
  `CSI u`, as programs made with `termion` or with `ansi-escapes` for Node.js do.
  In termlens the cursor stayed, so what came next was drawn in the wrong place,
  and `Screen::unsupported()` listed both. Carried out as in xterm are now also
  `CSI ? 1048 h` and `l`, which do the same, and `CSI ? 1047 h` and `l`, which go
  to the alternate screen and back. A program that asks for the mode 1048 gets
  xterm's answer. (#997)

  | 0.11 | 0.12 |
  | --- | --- |
  | `assert_eq!(s.unsupported(), ["^[[s", "^[[u"]);` after such a program | `assert!(s.unsupported().is_empty());` |
  | what it writes after `CSI u` begins where the cursor was | it begins where the program saved the cursor. A snapshot can change: look at the difference, then accept the new one |

- **Breaking:** on Windows, `Screen::title()` is empty until the program sets
  a title, as its documentation says. It began with the path of the program,
  which Windows' own console gives itself. An SVG or JSON snapshot of a
  program that sets no title held that path, so accept it once more on
  Windows. (#978)
- **Breaking:** `GraphicsTransmission` is `#[non_exhaustive]`, like
  `GraphicsProtocol`, `GraphicsAction` and `GraphicsFormat` (#984). It came
  later than the three (#429) and missed the attribute, so a variant for a
  medium that kitty adds would have broken every exhaustive `match` on it.
  None of the 21 public projects that use termlens (2026-12-22) matches on
  it.

  | 0.11 | 0.12 |
  | --- | --- |
  | a `match` on a `GraphicsTransmission` that names all five variants | needs a `_` arm: a minor release can add a variant |

- A failed wait names the file and line that called it, at the end of its
  first line. So a test with several waits that ends in `?` says which one
  failed. With `assert_screen_snapshot!` it is the line of the macro, and a
  helper marked `#[track_caller]` names its own caller. The two most common
  messages are in plainer words: ``timed out after 1s: the condition of
  `wait_until` never became true`` and ``terminal closed (EOF) before the
  condition of `wait_until` became true``. They begin as before, with
  `timed out after` and `terminal closed (EOF)`. (#995)
- An error says how the program ended. A wait or an input that met a closed
  terminal said the same of a program that had finished too early and of one
  that had crashed. Now its first line says `the program has ended: exit code
  0`, or `killed by signal: Segmentation fault`, or that the program closed its
  terminal and is still running. A wait that runs out of time says it too,
  where something that the program started holds the terminal open, or where
  termlens is still at work on what the program wrote last.

  The status is only looked at: `wait_exit` returns it afterwards, and the drop
  stops helpers that were left behind, as before. An exit code of Windows with
  the first bit set, its way to report a crash, is written as `0xc0000005`.
  (#996)
- An error shows the colours and styles of its screen too, listed below the text
  as in a saved screen. In many programs the selected row differs by its colour
  alone, and the message did not say which one it was. `Debug` of a `Screen` has
  them as well: two screens that differ in a colour looked the same in a failed
  `assert_eq!`. A picture with more than 500 stretches of colour is shown without
  the list, and the line above it says so. And `wait_until` says when the program
  has drawn nothing since it was started, as the waits for a quiet time do.
  (#1083)
- All errors of a `Terminal` but `Error::Io` name the file and line of the
  call, as the failed waits do: a key, a paste, the mouse, the focus, a signal
  and a resize, and so does `Recorder::stop`. In the message of a failed send
  the reason follows a colon: ``failed to send Char('x') to `app`: the program
  has ended: exit code 7 (tests/app.rs:12)``. A command or a pattern of several
  lines is named on one, with `\n` for each break, so that the first line says it
  all. (#996)
- A wait that runs out of time names the last thing the application wrote,
  where that is a sequence that termlens does not carry out: the application
  may be waiting for an answer to it. Only the questions that termlens knows
  were named, and a program blocked on any other looked as if it hung by
  itself. (#993)
- `wait_frame` and `wait_frame_for` ask the predicate once about each frame
  in a call. A frame that arrived apart from the ones before it made them ask
  about those again. So with five frames 30 ms apart, a predicate that counted
  to three was answered by the second. One that counts or keeps state sees
  other frames than it did, and for one that depends on the frame alone nothing
  changes. A frame that a call refused is still offered to the next call. The
  rustdoc now says the predicate should depend on the frame alone, and that
  it can be asked about up to eight frames after the deadline, so it should
  be quick. (#990)
- A wait looks at the screen after each read of the program's output, and a
  look now costs what has changed since the last one. It read every cell again.
  `wait_stable` compares only the rows that were written to, as well. Screens
  that a test, `wait_frame` or a recording keeps share the rows that are the
  same. (#1006)

  | One step of a test, a key and the wait for its picture, in a debug build | 0.11 | 0.12 |
  | --- | --- | --- |
  | two rows change, 80x24 | 3 ms | 0.1 ms |
  | two rows change, 300x100 | 44 ms | 0.2 ms |
  | the whole picture is drawn again, 80x24 | 4 ms | 0.7 ms |
  | the whole picture is drawn again, 300x100 | 76 ms | 8 ms |

- What a program writes is taken in faster, and a program that writes much waits
  for it. (#1007)

  | A second takes in | 0.11 | 0.12 |
  | --- | --- | --- |
  | lines of plain text, in a debug build | 1.7 MB | 15 MB |
  | the same, in a release build | 14 MB | 69 MB |
  | pictures in 24-bit colours, in a debug build | 3.9 MB | 13 MB |
  | the same, in a release build | 21 MB | 69 MB |

- A terminal starts faster on Linux with glibc 2.34 or newer: in 1.4 ms,
  where it took 2 ms in a small test process and 29 ms in one that held a
  gigabyte, and no other terminal could start or end meanwhile. termlens used
  to `fork`, which copies the memory tables of the test process. It now lets
  the C library do the whole start, with `posix_spawn`. macOS, musl and older
  systems still `fork`. (#1003)
- A terminal ends faster too. `wait_exit` returns 0.1 to 0.3 ms after the
  program's end, where that could take 20 ms, because the thread that reads
  the output notices the end first and now wakes the wait. Windows, macOS,
  musl and a glibc before 2.34 keep the old intervals. On Linux, dropping a
  `Terminal` whose program still waits for input takes 0.9 ms instead of 4.3,
  in a debug build on a machine with 540 processes. 300 terminals on 12
  threads take 0.7 s instead of 2.1 with this and the faster start. (#1008)
- With Microsoft's newer console on Windows, `wait_exit` returns a tenth of a
  second after the program has ended, where it took half a second, and
  `wait_stable` goes by the same short pauses as on Linux and macOS. Windows'
  own console still gets the longer times: it draws the output itself, and is
  later with it. A helper that the program leaves behind is not waited for with
  the newer one. (#978)
- A saved screen in JSON is refused over a key that termlens does not know in
  a cell or a style. The message names the key and says that a newer termlens
  may have written the file, and so does the one for an unknown token in the
  text format. The key was skipped, so `termlens diff` would have said "no
  difference" about two pictures that differ in an attribute of a later
  release. No release has written such a key. (#991)
- The JSON of a `GraphicsTransmission` reads in both spellings, `"File"`
  and the `"file"` that the other graphics enums use (#984). It is still
  written as `"File"`, because 0.11.2 to 0.11.16 refuse a whole saved
  screen over the other one.
- The `report` action heads each screen with the name of its test and what
  happened, such as `main_screen`: changed, where it showed the path of the
  file; the path now stands below. The first screen is open, and a `styles:`
  block has a line that says how to read it. The action's page shows such a
  result, a whole workflow, where to click and the questions people ask first,
  and the README links it. (#1028)
- The `report` action installs the version of the `termlens` command that it
  was released with, where it installed the newest one. An action pinned to a
  commit or a tag now runs the same program every day. `cli-version: latest`
  asks for the newest release. (#1010)
- The help of the `termlens` command is shorter, shows examples and fits a
  window of 80x24, where the main help had lines of 89 columns and `inspect
  --help` had 34 lines. The command's page is in a new order, with real
  output, a table of every option and how to read a saved screen, and the
  README links it. (#1027)
- The skill for coding agents is a folder. An agent reads its `SKILL.md` for
  every task, and that is a fifth of its former size. Seven pages in
  `references/` are read when a task needs them: the cookbook, all messages,
  all methods, faults to look for in a review, and more. Install it again with
  the command in the README, because the one file alone is no longer enough.
  (#1029)

### Added

- **Windows with Microsoft's newer console.** The console that ships with
  Windows draws a program's output again before a test sees it. Frames,
  pictures and the program's questions get lost there. Microsoft publishes a
  newer one that sends the output on as it is, and termlens works with it once
  its folder is on PATH. `wait_frame`, `record`, `graphics`, `focus_events`,
  `unsupported` and the answers to the program's questions then work as on
  Linux and macOS, and on Windows Server 2022 so does the mouse. In GitHub
  Actions one line does that:
  `uses: vyncint/termlens/.github/actions/conpty@v0.12.0`.
  [The action's page](https://github.com/vyncint/termlens/blob/main/.github/actions/conpty/README.md)
  has a whole workflow and the same for your own PC. CI runs the whole suite
  of termlens with each of the two. (#978)
- A wait that runs out on Windows says so if the console itself never sent a
  byte. The program has then not started, and the empty screen is not its
  fault. In the first four seconds the advice is to wait longer, and after
  that to run the test again. (#978)
- `Screen::line_wrap()` says whether a line that is too long goes on in the next
  row. A program that switches this off and ends without switching it on again
  leaves its user a shell that cuts long lines off. A test finds that with
  `assert!(s.line_wrap())`. A saved screen in JSON has the key `line_wrap` only
  where it is off.
- `assert_screen_snapshot!` takes `after = …` and `styles = …` in either order.
  With `styles` first, the compiler refused the other.
- `termlens inspect` reaches a screen behind a key: `--wait TEXT`, `--press KEY`
  and `--type TEXT` are done in the order in which they are written, and then
  the screen is printed. If the text does not come or a key cannot be sent, the
  exit code is 1, nothing goes to standard output, and the message and the
  screen go to standard error. (#1034)
- A cookbook (`docs/COOKBOOK.md`): eleven everyday jobs, such as a form, the
  mouse, a clock or a crash, each with its screen, a complete test to copy and
  what goes wrong most often. CI runs the tests on the page against a small
  program, `fixtures/cookbook`, and compares the page's screens with what it
  draws. (#1023)
- `docs/WHEN-A-TEST-FAILS.md` says for each message what happened and what to
  do. It also explains a saved screen part by part, helps with a test that
  fails only now and then, and lists which failures leave a file for the
  report. Tests provoke the failures and compare the messages with the page.
  (#1021)
- `docs/UPGRADING.md` shows what to change in your tests for a new version,
  before and now, and the notes of a release begin with a part "In short": what
  is new, and when to look at your snapshots and tests. (#1030)
- The README begins with a table of what one may want to do and where it is
  described, and `docs/README.md` is an index of all documents. Every long
  page begins with links to its sections. The pages on crates.io and docs.rs,
  `termlens --help` and the agent skill link the documents of their own
  release, where they linked the ones on `main`, which can describe something
  that is not released yet. (#1031)
- The README and the start page on docs.rs begin with a picture of a program
  and five lines of a test. The README also explains its first saved screen
  part by part, and shows a failed test as two pictures. termlens draws them
  itself, and CI compares them with what the program shows. (#1019)
- The README answers "which wait?" with a picture and a time line, states the
  three rules for race-free waits itself, and shows what to do with a screen
  that never stands still, a message that is visible only for a short time,
  and a picture of such a moment. The README and the rustdoc of `wait_until` now
  name the same calls for the third rule, `snapshot_after` and
  `assert_screen_snapshot!`, where the rustdoc said `wait_idle`. (#1020)
- A cheat sheet (`docs/CHEATSHEET.md`) covering keys, coordinate orders,
  colour numbers, environment variables and defaults on one page, backed by
  integration tests and linked from `README.md`, `docs.rs` and `SKILL.md`. (#1022)
- On docs.rs, the methods of `Terminal`, `Screen` and `TerminalBuilder` stand in
  groups with headings, and the ones that a newcomer needs come first. Each has
  an example, or a link to one. The search also finds them by words that are not
  in their names, such as `hover` or `window size`. (#1026)
- `docs/LIMITATIONS.md` begins with a table that answers "Can I test …?". Below
  it stands one entry for each limit: what you notice, why, and what to do
  instead. What needs Microsoft's newer console on Windows is in one table
  there and at each method on docs.rs, and CI compares the two. (#1025)
- `docs/STABILITY.md` says what is promised, what checks each promise, and when
  1.0 comes. `docs/DESIGN.md` is for those who change termlens now: what a test
  has to know stands at the method or in the README. (#1033)
- `docs/SNAPSHOT-FORMAT.md` says what each line of a saved screen means, as text
  and as JSON, what the two readers accept, and how the files of older versions
  are read. A test holds each of its rules to what termlens does. The reasons
  behind them stay in `docs/DESIGN.md`. (#1033)
- A page that shows how to test a program written in any language, with a
  Python program as the example. CI follows it. `termlens inspect` also asks
  whether you meant a command without quotes when you pass a whole command
  line as one word. (#1024)
- The documentation now explains what a failed test can disclose in
  logs and artifacts, including text hidden by SGR 8. (#1011)

### Fixed

- **Running this repository's tests leaves your shell history alone.** Since
  0.11.12 each run of `cargo test` in a checkout had added a line to
  `~/.bash_history`, and had cut the file to its last 500 lines: one test starts
  an interactive `bash`, and did not give it a history of its own. Only people
  who work on termlens itself were affected.
  [#1078](https://github.com/vyncint/termlens/issues/1078) says how to see it,
  and what may still bring the old lines back. (#1078)
- The sides of a box are unbroken lines in a screen drawn as SVG or HTML. Each
  row was higher than a line character, so every side was a dashed line. An
  SVG row is 16 px high now, and was 18. (#1019)
- The cursor is where xterm has it in the last cases that differed. When a row
  is full, the next character starts a new one. That now holds after a back tab
  (`CSI Z`) and after a resize to a wider screen too. A resize in the middle of
  an escape sequence counts at once, where parts of it waited for the end of the
  sequence. A tab in such a place goes to the tab stops that are set. And a list
  of modes such as `CSI ? 6 ; 1049 h` is carried out one by one. A saved screen
  can change by this: look at the difference, then accept the new one. (#997)
- A line that goes on in the next row stays one line for
  `Screen::row_wrapped` and `Screen::logical_text` as long as it does in xterm.
  They took it for two after a character was inserted into it, and after
  `Terminal::resize` to another width. They also did where a wide character,
  such as 漢, had to go to the next row because only one column was left. And
  `CSI X` in a row now ends its line there, as `CSI K` does. `CSI 2 K` ends it
  too, as before, though it does not in xterm.

  Where the screen has become wider, `logical_text` has no gap between the two
  rows. Both can give another answer now, and the `wrapped` of a screen saved as
  JSON with them: look at the difference, then accept the new one. (#994)
- A saved cursor (`ESC 7`) is at its text again after the window was shorter for
  a while. If the text was in the history meanwhile, `ESC 8` went to a row too
  far down. And a program that has saved nothing goes to the top left corner,
  also when a taller window has brought rows back from the history.
- The colours of blank cells are xterm's in three more places. The row that
  comes in at the bottom where text wraps has the background in force to its
  end, as it does after a line feed. The alternate screen has it when
  `CSI ? 1049 h` opens it. And when a character is drawn over half of a wide
  one, the other half is a blank in the colours in force, where it kept bold,
  reverse and the other attributes too. A snapshot with a `styles:` block can
  change: look at the difference, then accept the new one. (#818, #822, #997)
- A cell can be bold and dim at once, as in xterm. After `CSI 1 ; 2 m` it was
  dim only, and after `CSI 2 ; 1 m` bold only. `CSI 22 m` ends both, as before.
  A snapshot with a `styles:` block can change: look at the difference, then
  accept the new one.
- Text with two lines below it (`CSI 21 m`), or with a curly, dotted or dashed
  one (`CSI 4:3 m` to `4:5`), has `underline` in its `Style`, and `CSI 4:0 m`
  ends it. Neovim writes the curly one, and so does crossterm's `Undercurled`.
  `Screen::unsupported()` listed these, and nothing else was left of them. Which
  kind of line it is, is not kept. A snapshot with styles can change: look at the
  difference, then accept the new one. (#997)
- Insert mode pushes the row to the right in two more cases, where the row was
  drawn over: for the characters that REP (`CSI n b`) repeats, and for one that
  wraps in the last row, below the scroll region. (#997)
- A wide emoji keeps its two columns behind both of its selectors, `👍` with
  U+FE0E and then U+FE0F. It became narrow there, and left its second half alone
  in the next column.
- A character set that xterm does not know, such as `ESC ( z`, leaves the one in
  force, and `Screen::unsupported()` lists it. It put ASCII there, so the lines
  that a program drew after it came out as letters. (#997)
- New line mode (`CSI 20 h`) is carried out as in xterm. A line feed goes to the
  start of the next row, where each line began in the column that the one before
  had ended in. `Key::Enter` sends `\r\n` while it is on, and a program that asks
  for the mode (`CSI 20 $ p`) is told how it stands. `Screen::unsupported()`
  listed it.
- Three sequences that `Screen::unsupported()` listed are carried out as in
  xterm: `CSI a` and `CSI e` move the cursor to the right and down from where it
  is, and `ESC # 8` fills the screen with an `E` in every cell.
- `Screen::visual_bells()` counts a flash that `flash()` of ncurses or
  `tput flash` makes. With `TERM=xterm-256color`, which termlens sets, they swap
  the colours of the whole screen and, after a short pause, swap them back
  (`CSI ? 5 h`, `CSI ? 5 l`). Only `ESC g` was counted, which they send for tmux.
- A large repeat count (`CSI n b`) does no more than a few screens full of
  characters do. 400 times `CSI 65535 b`, 4 KB in one write, held up a wait of
  500 ms for 11.7 s in a debug build. Now it takes the emulator 0.1 s. The
  screen, the history and the number of rows that scrolled off are the same.
  (#997)
- `CSI n b` repeats nothing after a character that only steers the text, such as
  U+200D, as in xterm. It repeated the character before that one. (#997)
- A control with a colon among its numbers, such as `CSI 2:3 H`, is left out and
  listed by `Screen::unsupported()`. Only SGR has such numbers. termlens took the
  one before the colon and carried the control out, so a test did not notice the
  typo. `CSI 2:1 b` did nothing and was not listed. The entry is what the
  application wrote, also where there is nothing behind the colon: `^[[2:J`.
  (#997)
- `Screen::unsupported()` names a colour that is cut short or malformed, such
  as `CSI 48 m`. Such a colour changes nothing, and the list said so only when
  blink, conceal or strikethrough stood in the same sequence. These three are
  now read like bold and the other attributes: not behind such a colour, and
  not past the 32nd parameter of a sequence. (#987)
- `Screen::unsupported()` lists a title, a link or a copied text of more than
  64 KiB. termlens keeps the first 64 KiB of such a title and refuses the others,
  as before. Only the copied text showed that something was missing. (#997)
- `Screen::unsupported()` lists a request for another size of the window as the
  application wrote it. `CSI 8 t` was `^[[8;6;40t` on a screen of 6 rows, with
  numbers that nobody had sent. (#997)
- `GraphicsPayload::cells()` has the one side that an application gives a kitty
  image, with 0 for the other: `c=4` alone is `Some((4, 0))`. It was `None`, and
  `c=4,r=0`, which asks kitty for the same, was not. With neither side it is
  `None`, also where both are written as 0. So it is in the escapes about an
  animation, where the two keys are numbers of frames. A saved screen can differ
  by this. (#997)
- An SVG's `<title>` and the JSON of `termlens render --json` hold no DEL and no
  character from U+0080 to U+009F any more, which a window title can have. The
  SVG has U+FFFD there, as for the control characters below U+0020. The JSON
  writes them out, as `\u009b`, and reads back the same.
- The comparison of two screens of different widths, `Screen::diff`, looks at
  the styles in the part that both have, as it does at the text. So
  `ScreenDiff::style_changes` has no row any more in which only the wider screen
  goes on.
- On Windows Server 2022, with the console that ships with Windows, two things
  were drawn wrong since 0.11.12. The row below one that the program filled to
  the right edge stood a column too far to the left. And the highlight of a
  list could end with its text, and not at the edge of the list. That console
  erases where the program wrote spaces, and means something else by it than
  xterm. termlens now takes its erases as it means them. (#978)
- On Windows, Ctrl+C reaches a program in every workflow step. Git's bash makes
  all that it starts without a terminal ignore Ctrl+C, and so in a step with
  `shell: bash` a program went on after `send(Key::Ctrl('c'))`. The same test
  passed at a desk. A program that reads single keys got the key in any case, and
  on Linux and macOS a program always hears it. (#1083)
- On Windows, a program has the variables of the test process, as the
  documentation says. It had the value of the registry wherever there is one,
  above all for `PATH`. So a program that a step of a workflow or an activated
  Python environment had put on `PATH` was not found, or another one was
  started.
- On Windows, a program is found as on the other systems, and one that does not
  start is an error in the same few words. A path may leave `.exe` out:
  `target/debug/myapp`. A name is taken as it is written, where `git.exe status`
  ran `git.exe`, and `python3.11` could run `python3.exe`. For `npm` the file
  `npm.cmd` is started, and not the one for other systems beside it, which
  Windows cannot start. And a name alone is looked for on `PATH`, and no longer
  in the current folder: write `./myapp.exe` for that. A program that was started
  by a relative path has the whole path as its own name.
- On Windows, a batch file in a folder with a blank in its name was not found
  when one of its arguments had a blank too: `npm` in `C:\Program Files\nodejs`
  ended with "'C:\Program' is not recognized". Windows takes the quotes around
  the name away there. termlens hands such a file to Windows' shell itself now.
- On Windows, a batch file such as `npm.cmd` gets its arguments as they were
  given. Windows' shell runs it, and read some characters for itself: of
  `http://localhost/?a=1&b=2` the program got what stands before the `&`, and
  `react@^18` lost its `^`. termlens writes them now as `std::process::Command`
  does. An argument with a line end in it is an error, and so are more than 8,191
  characters in all: a batch file takes neither.
- On Windows, the program and its folder can be paths that `std::fs::canonicalize`
  has returned, `\\?\C:\…`. Windows' shell and many programs cannot read those.
  termlens takes the `\\?\` away where the path means the same without it, as
  `std::process::Command` does.
- On Windows, a zero byte in a variable of `env` cut it off without a word, and
  could end all variables behind it too. `spawn` returns an error, as on the other
  systems.
- On Windows, a test process could end without a word (0xc0000409) when two
  tests at once started a file that is called `.exe` and is no program, as a
  failed download leaves one. That is a fault of Windows, in what it does for
  programs of 16 bits. termlens looks at the file first now, and says that
  Windows cannot start it.
- On Windows, `spawn` could wait for a click. Of a program that was built for
  another processor Windows shows a box that says so, unless such boxes are
  switched off, as they are in the steps of a workflow on GitHub. Now `spawn`
  returns the error.
- A test built for 32-bit Windows ended in its first `spawn`, with an access
  violation and without a word. `spawn` now returns `Error::Pty`, which says to
  build for 64 bits.
- On Windows, the console of a terminal is looked for in the folder of the
  running program, in those of Windows and in those on `PATH`, as the
  documentation says, and no longer in the current folder.
- On Windows, a program started with `answer_queries(false)` never showed
  anything: the console asks the terminal a question of its own before it
  starts the program, and that went unanswered too. termlens now answers the
  console's own questions always, and no timeout names them. (#978)
- **An Esc arrives as the Escape key, whatever follows it.** A program could
  read `t.send(Key::Esc)?` and the next key in one go. Then it saw Alt and that
  key, or an Esc and the text `[B` in the place of a down arrow, and the test
  timed out. With crossterm, which `ratatui` uses, that happened to 4 to 18 of
  100 pairs of keys. An answer of termlens to a question of the program did the
  same. And with Microsoft's newer console on Windows, which asks one after a
  resize, the Esc was lost. What follows now waits until the program has read
  the Esc. On Linux, which says when that is, the two calls together take less
  than 0.1 ms, and 150 ms if the program does not read it. Elsewhere they take 50
  ms. Some programs themselves wait for more after an Esc, such as vim and those
  made with Node.js. For those there is `send_after`, as before. (#978)
- The documentation said that with Windows' own console no test learns that a
  program has the mouse on, and that the focus does not reach one. Since Windows
  Server 2025 both work. `docs/LIMITATIONS.md` says now what each method gives
  with each console, as measured on three versions of Windows. `line_wrap` and
  `insert_mode` need the newer console, for example. (#978)
- `wait_frame` after a `resize`, and `resize_and_wait`, no longer return a
  picture that the application had finished before the resize. What it had
  written, and termlens had not read yet, counted as drawn after it: at 80x24
  that went wrong in 12 to 20 of 20 runs, and on larger screens in nearly all.
  A resize now takes that output in first. Mostly there is none, and it costs
  nothing, or 2 ms with Microsoft's newer console on Windows; it waits for a
  second at most. With Windows' own console nothing changes, as it draws the
  old screen again after a resize. (#989)
- `resize_and_wait` takes an image for the answer to a resize. It timed out
  on a program that draws its new layout as one sixel or kitty image, without
  a character. (#988)
- `spawn` no longer hangs in a test binary whose memory allocator takes a
  lock, as a heap profiler's does. Between `fork` and the start of the
  program, termlens asked that allocator for memory. When another thread held
  its lock at that moment, the new process waited for ever, `spawn` with it,
  and every other test that wanted a terminal. No timeout covers that. Nothing
  there asks for memory now, on any system. (#1003)
- A file that is no program for this machine is an error of `spawn`. An empty
  file, as an interrupted build leaves it, "started" and exited with code 0,
  so a test that asked no more passed. A program built for another processor
  "started" and ended in a syntax error of the shell. Both now say `Exec
  format error` and why. A script without a `#!` line still runs. (#1002)
- `spawn` no longer says "it does not exist" of a program that is there. With
  `./x` or an absolute path it did so when a directory on the way may not be
  entered, and when the path is a link to itself. The error now has the
  system's own reason, as with `sub/x` since 0.11.8. So has the one for a program
  that is not there: ``cannot execute ./x: No such file or directory (os error
  2)``. (#1002)
- On Linux and macOS, a program that is not installed is an error of one line:
  ``failed to spawn `myapp`: there is no program `myapp` on PATH (PATH is …)``.
  That line ended in `because:`, and the reason stood on the next one, which a
  short log leaves out. A file of that name that cannot be run is named too.
- In a test process that ignores `SIGCHLD`, a program that cannot be executed
  is an error of `spawn` on Linux with glibc 2.34 or newer. It looked like a
  program that had started and died. (#1003)
- On musl, a script without a `#!` line runs. `/bin/sh` reads it, as on every
  other system, where `spawn` gave `Exec format error`. (#1003)
- Dropping a `Terminal` runs the `SIGHUP` handler of a program that is stopped
  at that moment. A stopped program handles a signal only once it goes on, and
  nothing continued it. So it was killed 200 ms later, its state unsaved. The
  drop continues it now, as the system does when a terminal window closes.
  (#1000)
- On Linux, a helper that a program's `SIGHUP` handler starts to save the state
  has the same 200 ms at the drop of the `Terminal` as the handler itself. If
  the program had no other process, the helper was killed at once, and the
  state was lost. And helpers that the handler starts in process groups of
  their own are stopped now, where they ran on. (#1009)
- On Linux, dropping a `Terminal` no longer signals a program that has nothing
  to do with it. That could happen in two cases. One is a sandbox with process
  numbers of its own that shows the `/proc` of the system outside. The other is
  a test process that ignores `SIGCHLD`, once the number of a program that had
  ended belonged to another, even to the program of another terminal.
  `Terminal::signal` could reach that one too. For the same reason a helper
  that the program starts only as it is hung up is left alone in such a test
  process. (#1009, #1008)
- A program that the test may not signal, such as one started through `sudo`,
  no longer makes every drop take two seconds and leave a zombie process. The
  drop now closes its terminal first, which tells it to end. And
  `Terminal::signal` says which signal it could not deliver to which program,
  where it only said `Operation not permitted`. Compare the `kind()` of that
  error, which is as before: its `raw_os_error()` is `None` now. (#1000)
- A panic over a wrong argument names the line that made the call, not a
  line inside termlens. That is a key without an encoding for `send` and
  `send_after`, and a row off the screen for `Screen::row_text`. For
  `rect_text` and `mask_rect` it is a backwards range, and for `mask_matching`
  and `mask_matches` a fill that is not one column wide. `send` and
  `send_after` now document their panic. (#999)
- The text of `termlens::bin!` said that nothing of your machine reaches the
  program. But a program finds your home folder without `HOME` too, because the
  system knows it. So a test of one that keeps settings there depended on those
  of whoever ran it, and could change them. The documents say so now, and
  recipe 10 of the cookbook tests such a program in a folder of its own.
  (#1078)
- `cargo add --dev termlens` works in a project with `ratatui` 0.29. It ended
  in ``failed to select a version for `unicode-width` ``, because that version
  of `ratatui` allows `unicode-width` 0.2.0 only and the crate `vt100`, which
  termlens draws its screens with, asks for 0.2.2. termlens now carries the
  source of `vt100` 0.18.1, by Jesse Luehrs and under MIT, as a private module,
  and takes any `unicode-width` 0.2. The library's licence field therefore
  reads `(MIT OR Apache-2.0) AND MIT`. If your `Cargo.toml` has the lines
  `[profile.dev.package.vt100]`, take them out: Cargo warns that they match
  nothing, and `[profile.dev.package.termlens]` alone is as fast. (#987)
- The `report` action reads regular files only. A link named like a new
  snapshot, `*.snap.new`, put the first line of the file it points at into the
  log of the job. (#1010)
- Fourteen statements in the documentation that were wrong or missing are
  corrected. They are about trailing blanks in `contains`, about what a program
  inherits from `bin!` and from `Terminal::builder()`, and about what
  `FrameTiming` measures, for example. (#998)

## [0.11.16] - 2026-12-23

### Changed

- A test that fails through `?`, `unwrap()` or `expect()` prints the
  readable message with the screen under it: `Error: timed out after 5s
  while waiting for …`, where it used to be `Error: Timeout { waiting_for:
  "…", timeout: 5s, screen: Screen(…) }`. `Debug` for `Error` now writes
  what `Display` writes. The screen consists of whole lines, so it can be
  copied out of a log into `termlens render` and `termlens diff`, which
  took the `) }` behind the last row for text. `Debug` for `Screen` gives
  the screen lines of its own for the same reason. (#1015, #1001)

### Added

- `assert_screen_snapshot!` accepts an inline snapshot after `after = …`,
  `styles = …`, or both. For example, `assert_screen_snapshot!(t, after =
  |s| s.contains("Ready"), styles = false, @"")` waits for "Ready" and
  records the settled screen as plain text in the test file. (#1004)
- The documentation now shows the two `Cargo.toml` lines that lift the
  large-screen limits of debug builds without running tests with
  `--release` — `[profile.dev.package.termlens]` and
  `[profile.dev.package.vt100]`, each with `opt-level = 3`, in the
  workspace root: in `docs/LIMITATIONS.md` beside the limits they lift,
  in the README under "Waiting without flakes", in the rustdoc of
  `TerminalBuilder::size`, and in `skills/termlens/SKILL.md`. (#981)

### Fixed

- The README's way to test a resize returned a half-drawn screen where the
  program draws its size first: 82 times in 100 with a small ratatui program.
  README, SKILL.md and the rustdoc of `resize_and_wait` now show two ways:
  one for a snapshot of the new layout, one for a single fact. (#1013)
- A wait that fails after a resize names a second possible reason: the
  resize may have come before the application looked for events for the first
  time, and then it is lost. `wait_until`, `snapshot_after` and
  `assert_screen_snapshot!` say so too when nothing has been read since the
  last resize. The documents say what to do before the first resize: press a
  key and wait for its effect. (#1014)
- `Screen::unsupported()` writes DEL as `^?` and C1 controls as `\xNN` in the
  entry of an `OSC` it does not handle. They were handed on as they are, and
  a terminal that prints the list acts on some of them. (#1012)
- `termlens::bin!` in a test that is not under `tests/`, or with a name that
  no program of the package has, says so in its compile error. Until now
  Cargo's own advice came up, `std::env::var`, which leads nowhere there.
  (#1016)
- The README's Quick start is complete: a small program and its test with
  their file names, a first run that is red, how to accept the snapshot, and
  what to do next. CI follows it as written, from an empty folder, on Linux,
  macOS and Windows. (#1017)
- Eleven places in the documents contradicted each other or led nowhere:
  "every failure carries the screen", which a plain `assert!` does not do; a
  mask example that never matched a running clock; the third way in which a
  wait ends, with the program; and "rule 1", which was one rule here and
  another there. (#1018)

### Security

Three points about saved screens and files that may come from somebody else,
such as a snapshot in a pull request:

- An error message no longer hands control characters to the terminal. For
  a JSON screen with an unknown colour or mouse mode, `termlens render` and
  `termlens diff` quoted that name as the file has it, and they printed the
  name of a file as it is. An escape sequence in either could change the
  terminal or make up a line of output. Such characters are now written
  out, as `\u{1b}`, and so they are in the error that reading a `Screen`
  with serde gives. A message about a line quotes its first 80 characters
  rather than all of it. (#1038)
- A write that fails in `termlens render --out PATH` no longer deletes the
  file that a link points at. 0.11.15 looked `PATH` up again to remove its
  own unfinished file, and if a link had been put there in the meantime, the
  file it pointed at was removed. The unfinished file is now removed by the
  name it was made under. A file that is there already is opened as the
  shell's `>` does it, so that Linux refuses another user's file in a
  directory such as `/tmp` (`fs.protected_regular`). (#1038)
- A saved screen with thousands of variation selectors (U+FE0F) in one cell
  is read in no time. The cell was measured again at each of them, so 6 KB
  took ten seconds, and twice as much eight times as long. A screen that a
  terminal can show reads as before. (#1038)

## [0.11.15] - 2026-12-22

The release after 0.11.12: there is no 0.11.13 and no 0.11.14.

### Changed

- The `regex` methods fold only a pattern's runs of literal characters to
  NFC, so a quantifier keeps the character it applies to. 0.11.12 folded
  the pattern's whole text, which turned `cafe\u{301}?` ("cafe", then an
  optional U+0301) into `caf\u{e9}?` ("caf", then an optional `\u{e9}`):
  on a row reading `cafe menu` it matched `caf` and `mask_matches` left
  the `e`, and `cafe\u{301}? menu` matched nothing. A class that lists a
  base and a mark (`[e\u{301}]`) is a class of two characters again,
  and a lone literal that NFC writes as two characters stays one atom
  under its quantifier. `regex::escape` of decomposed text still matches
  the composed text on screen, and a flag given inline still applies. A
  test that expected 0.11.12's match of such a pattern should expect the
  match the pattern makes on the row as written, as in 0.11.11. (#904)
- A sixel colour definition xterm refuses drops the byte at which xterm
  finds the error, as its data error does, and a definition with more than
  five parameters, or one left empty, is refused. `#1;2;150;0;0~~~` paints
  two columns, not three; `#1;2;100;0;0;7` and `#1;2;;100;0` no longer
  redefine register 1; and a `#` that ends a refused definition selects
  nothing, so the digits after it are stray and the register the refused
  one named paints. For a parameter left empty the byte dropped is the one
  right after it, and where that is a `;`, what follows the definition is
  still carried out. Whitespace inside the parameters is skipped, as xterm
  skips it, and an HLS definition out of range (hue over 360) is refused
  like any other rather than failing the decode with `Unsupported`. The
  height that moves the cursor past the image skips the dropped byte too,
  so a `-` dropped that way ends no band. A test that expected the column
  after a refused definition, or the colour of a six-parameter one,
  should expect neither. (#904, #939)
- `to_html` draws no underline or strikethrough under a concealed run,
  as `to_svg` draws none and xterm, which draws a concealed cell with the
  background as its foreground, shows none: the run was blanks with a
  `text-decoration` line under them. A test that expected
  `text-decoration` on a concealed span should expect none. (#904)
- `termlens diff` and `termlens render` keep a screen's last row when it
  reads like an `inspect` trailer (`--- exited: exit code 0 ---`) but is
  one of the rows the header declares. They dropped it as the trailer a
  0.10 `inspect` printed to stdout, so in a screen saved without its
  `styles:` block, such as a program's that runs `inspect` in its own
  terminal, `diff` called two screens that differ only in that row the
  same (exit 0), and `render` drew the row blank. A trailer past the
  declared rows, where 0.10 printed it, is still dropped. A script that
  expected `diff` to exit 0 on such a pair should expect 1. (#904)
- `CSI 0 T`, and `CSI T` with more than one parameter (`CSI 1;2 T`,
  `CSI ; T`), scroll nothing, as in xterm, which takes them for mouse
  highlight tracking and draws nothing without a highlight-tracking press
  to answer; only `CSI Ps T` with one parameter other than 0 is `SD`.
  termlens scrolled the region down for every one, reading the 0 as 1,
  and filled the rows it brought in with the colours in force. A test
  that expected the scroll should expect the screen as it was, or the
  application should write `CSI T` or `CSI 1 T`. (#905)
- An insert that pushes a wide character across the right margin erases
  both its halves in the colours in force first, as xterm's `InsertChar`
  does: `ICH` (`CSI @`), and every character drawn in insert mode. The
  half left on the row was a blank in the character's own attributes, so
  on eight columns `CSI 7 m` `abcdef漢` `CSI 0 m` `CSI H` `CSI @` left a
  reverse blank in the last column, where xterm leaves a default one. A
  test that expected the character's attributes there should expect the
  colours in force. (#905)
- A character drawn on the second half of a wide character erases the
  character first, both halves, in the colours in force, as xterm's
  `WriteText` does. The first half was left a blank in the character's
  own attributes, so `CSI 7 m` `東` `CSI 0 m` `CSI 2 G` `X` showed a
  reverse blank before the `X`, where xterm shows a default one. Only the
  first character after a control or a sequence can land on a second
  half. One that draws nothing there erases nothing: a combining mark
  joins the wide character, and a wide character sent at the last column
  goes to the next row. A row that wrapped into the next stays wrapped
  when the character erased was its last. A character drawn over a first
  half, at the start of a run or in the middle of one, still strands the
  second half in the attributes in force (LIMITATIONS). A test that
  expected the wide character's attributes on its first half should
  expect the colours in force. (#905, #911, #915)
- `HTS` (`ESC H`) and `TBC` (`CSI g`, `CSI 0 g`) at a pending wrap set
  and clear the tab stop at the last column, where xterm's cursor is.
  They set and cleared no stop there, which showed once the grid was
  widened: on ten columns, `abcdefghij` `ESC H` and a resize to twenty
  put the second tab at column 16, where xterm stops at 9. A test that
  expected the old stops should expect the last column's. (#905)
- An extended colour is read in every spelling xterm's
  `parse_extended_colors` reads: the form and its values as the next
  parameter's sub-parameters (`38;5:n`, `38;2:r:g:b`, and
  `38;2:id:r:g:b` with a colour-space id), and the colon form with any
  colour-space id (`38:2:id:r:g:b`), for `48` too. termlens ignored the
  colon form with an id, and gave up on the whole SGR at the mixed form
  and listed it, so `38;5:100;1;4` lost the bold and the underline too.
  A mixed form xterm reads no colour from is skipped, and still listed.
  A test that expected the colour or the rest of the SGR to be dropped
  should expect them applied. (#905)
- `unsupported()` lists an SGR that termlens rewrites for its backend, and
  any with a `:` in it, with its parameters as the application wrote them.
  It listed the rewritten form, so `58;5;3` was listed as `^[[58:5:3m`,
  the same entry as `58:5:3`, and an empty sub-parameter as 0:
  `58:2::255:0:0` was `^[[58:2:0:255:0:0m`. Any other SGR is listed by its
  numbers, as before, so `021` is `^[[21m`. A test that expected the
  rewritten form should expect the written one, `^[[58;5;3m` and
  `^[[58:2::255:0:0m`. (#905, #969)
- A 0x9C byte inside a DCS no longer ends it on the grid. The backend's
  parser read the raw byte as ST, so a payload with “ (`e2 80 9c`), М
  (`d0 9c`) or U+009C in it drew the rest of the payload as text, where
  xterm, which decodes UTF-8 first and ignores a C1 control that came
  from it, draws nothing until the `ESC \`. A test that expected that
  text on the grid should expect none. (#905)
- A dynamic-colour string with an empty parameter among its questions,
  `OSC 10;?;` or `OSC 10;;?`, is no longer listed by `unsupported()`.
  It was answered and listed (#833 exempted only a list of `?`), where an
  empty parameter sets nothing, in xterm as in termlens. A test that
  expected the entry should expect none. (#905)
- ANSI-mode DECRQM answers the modes xterm's `do_ansi_rqm` answers:
  `4`, permanently reset, for GATM, SRTM, VEM, HEM, PUM and FEAM to EBM
  (1, 5, 7, 10, 11, 13 to 19), `2`, reset, for CRM (3), and for KAM (2),
  SRM (12) and LNM (20) the state termlens carries out whatever the
  application sets, xterm's default: reset, set and reset. It answered
  `0`, not recognized, for all of them, and the 0.11.12 entry for #830
  claimed wrongly that this was how xterm answers. A test that expected
  `^[[20;0$y` should expect `^[[20;2$y`, and so on. (#905)
- The rows a sixel image scrolls in are filled with the colours in
  force, as xterm fills them and as a line feed's scroll has been filled
  since #818. They were left in the default colours: after `CSI 44 m`,
  a sixel three rows tall drawn on the bottom row left the two rows it
  scrolled in default. A kitty image's rows stay default, as kitty
  leaves them. A test that expected default rows there should expect
  the colours in force. (#905)
- `wait_stable`, `snapshot_after` and `assert_screen_snapshot!` no
  longer settle on a picture that changes and changes back between two
  of their snapshots. They judged stillness from the snapshots alone,
  spaced by their cost on a large grid, so a spinner drawing a frame
  every 20 ms settled at 300x300 in a debug build in every run measured,
  and two pictures drawn in turn could settle at any size. While one
  waits, the reader now compares what is on display with the picture the
  wait last looked at. Another one that the application left there, pausing
  for 2 ms (25 ms on Windows) or for a reply, is a change; one in the
  middle of its output may be the first part of a repaint, so an unchanging
  screen still settles, however many reads a repaint of it takes. A wait
  that settled on such a screen now times out saying the screen did not
  hold still: wait on what the application shows with `wait_until`, or on
  frames with `wait_frame`. (#899, #909, #926, #943)
- `signal` fails with `Error::Input` for a program that has already
  exited, as it did once `wait_exit` had returned, and as `send` and
  `resize` do. It said `Ok` and did nothing, so a test of a clean shutdown
  passed for a program that had quit by itself before the signal, whether
  or not it handles one. A test that signals a program which may have
  ended should expect the error, or call `wait_exit` instead. (#925)
- A line typed at a prompt is edited by characters on Linux and macOS.
  The PTY was opened without `iutf8`, which xterm sets in UTF-8 mode, and
  kitty and tmux always, so the terminal driver took each byte for a
  character: after `a`, `é`, Backspace, `b` and Enter the screen showed
  `ab`, and the program read `a`, `0xC3`, `b`, which Rust's `read_line`
  refuses as invalid UTF-8. On Linux Ctrl-W stopped at an accent, and
  Ctrl-U cleared a column too many for each. A program that reads keys in
  raw mode sees no difference. A test that shows `stty -a` should expect
  `iutf8` where it had `-iutf8`. (#924)
- Sixel data that is wrapped or malformed is read as xterm's parser reads
  it. White space may stand inside a number: `!5 ~` repeats five times,
  not once, and `"1;1;10; 45` declares 10x45. A byte after a repeat that
  is no sixel is dropped, so `!5-~` paints one band, not two. A `#`
  without a register drops everything up to the next digit. And a colour
  definition or raster attributes that the string ends in have no effect.
  A test that expected the old size or colours of such an image, or the
  row the text went on from, should expect xterm's. (#938)
- A sixel's raster attributes (`"1;1;width;height`) count wherever they
  stand, and the larger of each side counts, as in xterm. termlens moved
  the cursor by the first ones and decoded by the last, so
  `~"1;1;10;45$` decoded to an image 45 pixels tall and moved the text on
  as if it were six. An empty or zero side is 1, where the attributes were
  ignored, and a column with no pixel set does not widen the image:
  `~????` decodes to 1x6, not 5x6. A test that expected the old
  `GraphicsPayload::size()`, decoded size or row should expect xterm's.
  (#961)
- A sixel that reaches the bottom margin scrolls the screen as far as
  xterm scrolls it. xterm makes room twice: at each `-` in the data for
  one text row more than the image covers by then, and at the end for the
  image's last row. termlens knew only the second, and most images printed
  at the bottom of a screen need a row more: under `Graphics::Sixel` with
  `cell_size(10, 20)`, one of 60 pixels drawn from the bottom row scrolls
  3 rows, not 2, and the text goes on a row above the bottom one. An image
  drawn from below the scroll region scrolled nothing, where xterm scrolls
  the region and goes on inside it. A test that reads the screen, the
  history or the cursor after such an image should expect xterm's. (#929)
- A kitty image that kitty refuses for what its keys declare is refused
  here too: raw pixels (`f=24`, `f=32` or no `f=`) with `s=` or `v=`
  missing or 0, a format other than 24, 32 and 100, and a PNG with an `S=`
  over 400 MB. A query for one was answered `OK`, and a transmission was
  counted, kept as a payload and placed. Now the query gets kitty's error,
  `EINVAL:Zero width/height not allowed` for the first, and the
  transmission is no image and moves nothing; one that names an image is
  named in the next timeout, as kitty would answer it. A placement
  (`a=p`) of an image whose last upload was refused so, was dropped, or is
  still open moves nothing either, as kitty has no data to show. A test
  that expected `OK` for a probe without a size, such as `a=q,i=31`, or an
  image from such a transmission, should expect the error and no image, or
  have the application declare what it sends. (#940)
- An erase (`ECH`, `EL` or `ED`, and the private `CSI ? K` and
  `CSI ? J`) that starts or ends in the middle of a wide character clears
  the character's other half too, in the colours in force, as xterm's
  does. That half was left a blank in the character's own attributes, or
  in the default colours: on eight columns, `CSI 7 m` `東東東東`
  `CSI 0 m` `CSI 44 m` `CSI 2 G` `CSI K` left a reverse blank in the first
  column of a blue row. A `REP` whose first repeat is drawn on a second
  half erases the character first too. A test that expected the
  character's attributes, or the default colours, on the half beside an
  erase should expect the colours in force. (#930)
- A character above U+00FF inside an escape sequence, such as an ellipsis
  or a CJK character, ends the sequence with no effect, as in xterm. It was
  ignored there, so the next letter was taken for the sequence's final byte
  and lost: an application that shortens a coloured string by characters
  and appends `…` printed `CSI 1`, `…`, `done` as `one`, on the first row.
  A test that expected the letter to be missing, or the sequence it
  completed to act, should expect the text after the character whole.
  (#931)
- A private mode or erase with an intermediate byte, such as
  `CSI ? 1049 $ h`, `CSI ? 25 SP l` or `CSI ? 3 SP J`, does nothing and is
  listed by `unsupported()`. It is another sequence, which xterm ignores;
  the backend took it for the one without the byte, so it switched
  screens, hid the cursor or dropped history, and the result depended on
  where a read ended. `CSI 2 $ SP q` no longer sets the cursor's style
  either. A test that expected such a sequence to act should expect the
  screen as it was, and the sequence in `unsupported()`. (#958)
- After an SGR `38` or `48`, a colour form other than `5` or `2` is
  skipped alone, as in xterm, and the parameters after it apply:
  `38;1;31` is red, `38;3;1` bold and `48;9;4` underlined. They were lost,
  and the form itself could set an attribute: `48;9;4` was struck through.
  A form or a code with a leading zero is read by its value, so `05` is
  `5` and `058;5;3` is the underline colour `58;5;3` is. And a colour with
  a 58 in it is no longer taken for an underline colour: `38;2;58;5;9`,
  and any other with a 5 or a 2 right after the 58, was lost with the rest
  of its SGR. A test that expected the missing style, or the attribute
  that was not asked for, should expect the style xterm shows. (#956)
- A query is read by its first parameter, whatever follows it, as xterm
  reads it: `CSI 6;1 n`, `CSI ? 6;1 n`, `CSI 5;1 n`, `CSI ? 25;1 $ p`,
  `CSI 4;1 $ p`, `CSI 18;1 t` and the pixel reports `14 t` and `16 t` got
  no reply. `CSI 14;2 t`, which asks for the whole window's size, is still
  a query of its own. The ones termlens does not answer, `CSI > 0;1 q`
  (XTVERSION) and the other window reports among them, are named in the
  next timeout and no longer listed by `unsupported()`. And `CSI 2;1 SP q`
  sets the cursor's style. A test that expected no reply, or such a query
  in `unsupported()`, should expect what the query gives with its first
  parameter alone. (#957)
- `DECRQM` for autowrap (`CSI ? 7 $ p`) answers `CSI ? 7 ; 3 $ y`,
  permanently set, whatever the application asked for with `CSI ? 7 l`:
  termlens always wraps. It answered 0, "not recognized". A test that
  expected 0 should expect 3. (#959)
- `Screen::cursor_blink()` follows DEC private mode 12, which starts
  (`CSI ? 12 h`) and stops (`CSI ? 12 l`) the cursor's blinking: the last
  of it and `DECSCUSR` counts, as in xterm. `DECRQM` answers 1 or 2 for the
  mode instead of 0, and `Screen::unsupported()` no longer lists it. An
  ncurses program that calls `curs_set(1)` sends `CSI ? 12 l`, and could
  not have an empty list. A test that expected `None` from
  `cursor_blink()` for a program that sends the mode without a `DECSCUSR`
  should expect `Some(true)` or `Some(false)`, and one that expected
  `^[[?12l` or `^[[?12h` in the list should drop it. (#933)
- `Screen::unsupported()` lists a `DCS`, `APC`, `PM` or `SOS` string that
  nothing carried out, by its introducer and the first 64 bytes of its
  content: a tmux passthrough as `^[Ptmux;…`, the older synchronized
  update as `^[P=1s`. A sixel, a kitty image or a question is listed only
  where its string was cut short, by an ESC that starts another sequence,
  by CAN or by SUB. None of these left a trace, so a test that asserts an
  empty list passed for an application that wraps its whole output for
  another terminal. `XTGETXRES` (`DCS + Q`) is a question, and the next
  timeout names it. A test that pins the list of an application that sends
  such a string should add its entry. (#934)
- Resetting mouse mode 1001 (`CSI ? 1001 l`, highlight tracking) turns
  mouse reporting off, as it does in xterm and as a reset of any other
  tracking mode does. It was on the `unsupported()` list and changed
  nothing, so `click` and `scroll` typed a report at an application a
  terminal sends nothing. A test that clicks after such a reset gets an
  error now, `mouse_mode()` is `None`, and the reset is not on the list.
  Setting 1001 stays on it. (#962)
- `Terminal::drag` reports its motions with the lowest-numbered button that
  is down, as `mouse_move` does and as xterm does. It looked at its own
  button only, so with the left button held by `mouse_down` a right drag
  sent right-button motions. A drag with nothing else held sends the bytes
  it always sent. A test of a drag begun while a lower-numbered button is
  held should expect motions of that button; the press and the release are
  the dragged button's, as before. (#963)
- Lines an application deletes from the top of the main screen (`CSI H`,
  `CSI M`) go to the scrollback, as in xterm and as lines that scroll off
  do. They were dropped, so `scrollback_text()` and `full_text()` held an
  earlier line after one way to scroll a screen up and not after the
  other. A test that pins the history of an application that scrolls this
  way should expect these lines in it, and `scrollback_rows()` to count
  them. (#952)
- `CSI 3 J` sent on the alternate screen erases the terminal's saved lines,
  as in xterm and as it does on the main screen. It was ignored there, and
  a taller `resize` after the application had left the alternate screen
  pulled the erased lines back onto the main one. A test that makes the
  window taller after such a clear should expect the screen's text to stay
  at the top, with blank rows below it. `scrollback_text()` keeps the lines
  it had, as before. (#954)
- `Screen::locate` gives the column of the cell a match starts in when the
  needle starts with a combining mark and the row is in the history, as
  `find` gives it on the screen. It gave the column after that cell. A test
  that pins such a history column should expect the one the needle had on
  the screen. (#965)
- Dropping a `Terminal` closes its PTY whoever still has it open. A helper
  that left the program's process group with `setsid`, as the docs tell one
  that must outlive the terminal to, and kept the terminal as its input or
  output, kept the dropped terminal's two threads and two descriptors too,
  for as long as it ran, wherever the application had turned echo off; one
  that wrote on kept a core busy as well. The PTY is now closed within 50 ms
  of the drop, or once termlens is through with what was written by then: the
  helper's reads end and its writes fail with `EIO`, as they did with echo on.
  A test whose helper writes to the terminal after the drop should have it
  write to a file. (#917)
- A recording counts the scrolled-off rows that only its frames still
  hold against `record_budget`, each once, as the cells that take as much
  memory: two or three for 80 columns of text, and the row's width
  besides with `scrollback_styles`. Every frame keeps the scrollback as
  it was, so the recording of an application that scrolls kept each row
  the terminal had dropped since, whatever the budget. With 200 lines
  scrolled before each of 400 updates at 80x24 and styles retained, it
  took 588 MB, and now takes 231 MB, as it does after 1,000. The oldest
  frames are dropped for it, and `Recording::dropped()` counts them: at
  that rate the default budget has room for about 800 frames, or 110 with
  styles, where it had for 1,041. A recording with no more rows scrolled
  off than `scrollback` keeps holds the frames it did. A test that
  expects every frame of a longer one should give `record_budget` more.
  (#922)
- The note in a failed wait's error gives the number of rows that have
  scrolled off the top, also where the history did not keep them all, and
  says how many it kept. It gave the number kept as the number scrolled
  off, and sent its reader to `full_text()` for text that is not there:
  after 500 lines on five rows with `scrollback(10)`, 10 rows rather than
  496. With `scrollback(0)` it was missing. It now names
  `TerminalBuilder::scrollback` as what to raise in both cases. A test
  that matched the note with a full history should expect the larger
  number, and one with `scrollback(0)` the note. (#955)

### Fixed

- `Screen::full_text` keeps a history that is exactly one blank row. It
  wrote the line break after the history only when the history's text was
  non-empty, so one blank scrolled-off row was dropped and `full_text`
  returned `b\nc\nd` where it should return `\nb\nc\nd`. (#964)
- `Screen::parse`'s rustdoc and DESIGN §3 describe every shape the reader
  accepts beyond what termlens writes: `\r\n` line ends, loose
  whitespace in the header and the span lines, a `+` or leading zeros on
  any number, an upper-case hex colour, rows in any order. They listed
  some (#849) and then said any other line was an error. They also say
  what overlapping spans mean: the later span's style replaces the
  earlier one's for the cells they share, so `0: 0-1 bold; 1 italic`
  reads column 1 as italic only. The reader is unchanged. (#904)
- `termlens render --out PATH` leaves a file already at PATH as it was
  when the write fails, as `--help` and the CLI README promise, and no
  file where there was none. It truncated PATH and then wrote, so a full
  disk or a file size limit left the start of the new rendering where the
  old one had been. It now writes the part past the file's end first,
  which is the part that needs room, and cuts it off again when there is
  none. PATH stays the same file, as before, with its links, its owner,
  its group, its permissions and its ACL. A run past its file size limit
  (`ulimit -f`) exits with code 2 and says so, where `SIGXFSZ` ended it,
  and one that `SIGINT`, `SIGTERM` or `SIGHUP` ends in the middle of the
  write finishes the write first. (#904, #912, #913, #927, #928)
- The report action's summary says a relative artifact directory went
  unsearched whenever one is given, as its README says, not only when
  nothing at all was found (#712). A failing run that left a `.snap.new`,
  found from the workspace root, and screens in a crate's relative
  `TERMLENS_ARTIFACT_DIR` showed the one and said nothing of the others
  but the step's warning. (#904)
- STABILITY.md's list of the methods whose `regex::Regex` parameter
  follows `regex`'s major version names `wait_until_matches_for`, which
  takes one as `wait_until_matches` does; the list ends "and nothing else
  is delegated", so by its letter that parameter was termlens's own
  promise. A test now holds the list to the library's signatures. (#904)
- `wait_frame` after a `resize` offers the application's repaint when a
  hard reset that closes the update open at the resize arrives in the
  same read as the next update. The reader took the frame that update
  ended for the old update's and stepped past it, so the wait timed out
  saying the application had not repainted since the resize. Updates
  are now told apart by number, and only the frame of the one open at
  the resize is skipped. (#907)
- A flood of DEC 2026 updates no longer holds the state lock for
  seconds a read on a large grid. The reader built a whole-grid snapshot
  at every frame end, under the lock every wait and `screen()` need,
  for a ring that keeps the newest eight: a read holding a hundred
  frames at 300x300 in a debug build held it for about four seconds.
  It now counts the frames still ahead in the read and builds no
  snapshot of a frame the ring drops before the read ends, which no
  wait could be offered; with a recorder attached it still builds
  every one. `screen()` during such a flood waited 4.4 s at the median
  and now waits 0.37 s. (#900)
- `wait_exit` returns once the screen shows all that the program wrote. It
  gave the PTY half a second after the exit to reach its end, and where
  termlens was further behind than that, as with many frames on a large grid
  in a debug build, the screen after it was one from before the end, and
  nothing said so. It can take longer now, up to its timeout, and where that
  cuts it short the next call waits for the rest. A helper that keeps the
  terminal open costs it half a second, as before. One that writes without a
  pause costs it as long as termlens takes over what a terminal holds of
  that, if this is longer. On Windows the other waits no longer take the
  terminal for closed either while output written before the exit is on its
  way to the screen. (#921)
- On Windows `wait_idle` and `wait_stable` notice that the program has
  exited half a second after it did, as the other waits do. They looked for
  it only once their quiet time was over, so with one longer than half a
  second they returned late, or timed out where they return `Ok` on Unix.
  (#950)
- On Windows `wait_stable`, `snapshot_after` and
  `assert_screen_snapshot!` settle on an unchanging screen that the
  application repaints every 50 ms. conhost draws a repaint in two goes,
  up to 24 ms apart, and with every first part taken for a change they
  timed out in 59 of 60 runs on an idle machine. A pause of the
  application is 25 ms there (LIMITATIONS). (#909)
- A `wait_frame` that times out counts as gone "before a wait could see
  them" only the frames that no wait was offered. After a wait that timed
  out itself the next one counted every frame since the last one returned
  that the ring no longer holds, those included that the first was offered
  and turned down. (#953)
- A send to an application that reads its input, slowly, no longer
  fails saying the application "is not reading its input". The writer
  handed a send to `write(2)` in one piece, which says nothing until all
  of it is in, so an application still taking bytes in at the deadline
  looked exactly like one that had stopped. It now writes a piece at a
  time, on Linux whenever the terminal has room for one, and a send that
  gives up on an application it saw read says it "is reading its input
  more slowly than the deadline allows", with how many of its bytes were
  written. One that reads less than about 300 bytes in the whole wait
  still passes for one that does not read (LIMITATIONS). A piece ends
  between two keys, never inside an escape sequence, a mouse report or a
  character, so a send that reaches the application in more than one read
  is not cut there. On Windows, where ConPTY takes input in whether or
  not the application reads it, such a send says only that the input was
  still going in, and how much went. (#907, #916, #919)
- `record()` and `resize()` no longer build a snapshot of the whole grid
  to read its size. Each built one under the lock the reader needs, when
  the grid had changed since the last: at 1000x1000 in a debug build a
  `resize` took 605 ms and a `record` 588 ms, and they now take 0.14 ms
  and 4 µs. (#907)
- `wait_stable`, `snapshot_after` and `assert_screen_snapshot!` settle on
  an application that repaints one picture in DEC 2026 updates, without a
  pause between them or with so much in each that one takes several reads.
  Such output is inside an update at almost every look, and the wait
  settled only where it found the stream between two, judging by the
  half-painted grid, so it timed out saying the application was inside an
  unfinished update: in a debug build at 80x24 without a pause in every run
  measured, and at 120x200 with sixty updates a second in most.
  A terminal shows the screen from before an update until it ends, so that
  is now the picture the wait judges and returns. An update begun before
  that has held still for `quiet`, and never ended, is still waited for, and
  only one that may be such, open for `quiet` or with none ended since the
  wait began, is blamed in the timeout of `wait_stable` and `wait_idle`.
  (#907, #918)
- A send succeeds as soon as its own bytes are written, whatever is queued
  behind them. The writer takes everything queued at once and told each
  send of it only when all of it was out, so a key the application had
  read, and drawn, failed at the deadline when more query replies were
  queued behind it than the application read. A send that gives up behind
  other input now says how many bytes of it are ahead of its own. (#944)
- A wait that times out while the reply to a query is queued behind input
  the application is still reading, such as the rest of a send that gave
  up, says so. It said that the application "is not reading its input",
  while it read 50 KB of it. An application that does not read is named as
  before, and one reply is no longer "1 terminal replies". (#942)
- `click`, `drag`, `mouse_move`, `mouse_down`, `mouse_up`, `scroll` and
  their `_with` forms no longer build a snapshot of the whole grid to
  check the position against its size. Each built one, under the lock the
  reader needs, when anything had been drawn since the last: at 1000x1000
  in a debug build a click took half a second. (#945)
- `Drop` gives a program's `SIGHUP` handler its 200 ms also when a shell
  started the program (`sh -c 'app; true'`, a wrapper script). The grace
  ended as the child exited, and the child is then the shell, which dies
  of the hang-up at once, so the program was killed within milliseconds,
  in the middle of saving its state. The grace now lasts until nothing the
  hang-up reached is left running. A drop with a helper that ignores the
  hang-up takes the whole 200 ms, and off Linux a job in a process group
  of its own is still not waited for, nor killed. (#920)
- `spawn` of a path to a named pipe fails at once and says what the path
  is. It never returned: when the system refuses a program, `spawn` looks
  into the file for a `#!` line to say why, and opening a named pipe waits
  for a writer. Every other spawn and drop in the process waited with it.
  A socket, or anything else that is no regular file, is named too, where
  the error read "Permission denied". (#951)
- A child inherits the test process's working directory also when that
  directory has been deleted, as a child of `std::process::Command` does.
  It ran in its `$HOME` without a word, where a program that reads its
  configuration from the working directory finds the developer's own, and
  one that writes there writes into it. A `current_dir(dir)` that goes away
  between the builder's check and the start of the program is an error, as
  one that was never there is. (#935)
- On Windows a builder that clears the environment and passes `Path` on
  finds a program by its bare name. Windows spells the variable that way,
  and so does `std::env::vars_os()`, but the builder looked for `PATH` to
  the letter and refused: "env_clear() removed PATH, so nothing can
  resolve it". A `TERM` spelled another way is found as well, and named in
  a recording's header. Elsewhere the case of a name counts, as before.
  (#949)
- `termlens render` and `diff` name the file's own line when a saved
  screen does not parse. They dropped an insta header and blank lines
  before the screen and counted from below them, so for an insta snapshot
  the line was too small by the length of its header, four lines as a
  rule, in the text format and in JSON alike. (#941)
- `docs/LIMITATIONS.md` says how the cursor moves after a kitty PNG
  (`f=100`) placed without `c=` and `r=`: by the size `s=` and `v=` give,
  and not at all without them. It said such a PNG never moves the cursor.
  kitty reads the size from the file, so the two agree only where the keys
  match it. (#968)
- The `regex` methods fold a pattern in verbose mode (`(?x)`) to NFC
  however it is laid out. With white space or a comment between a letter
  and its accent, as in `(?x) caf e \u{301}`, the match still wants one
  right after the other, but the pattern was used as written and matched
  nothing on a row reading `café`. Korean letters written apart had the
  same trouble. (#960)
- termlens asks for `vt100 = "0.18.1"`. It asked for 0.18, which allows
  0.18.0, and it does not compile with that one. Cargo keeps the version a
  project has locked, so a project with vt100 0.18.0 that added termlens
  for its tests got errors from inside a dependency, and nothing in them
  said that `cargo update -p vt100` is the cure. The `regex` feature had
  the same trouble with `unicode-normalization` before 0.1.6. The
  requirements on `unicode-width`, `libc` and `serde` now name the
  versions that vt100, portable-pty and insta ask for. CI builds the
  library with every direct dependency at its lowest version. (#923)
- The attribution gate reads a commit message to its end. It piped the
  message into `grep -q`, which stops at its first match, and under
  `pipefail` that match read as none once the message was longer than the
  64 KiB a pipe holds, so a banned trailer at the top of one passed. In
  the DCO gate the same pipe refused a sign-off that was there, and in the
  feature-isolation gate it was a race. A new gate,
  `.github/scripts/check-grep-pipes.sh`, keeps the pipe out of this
  repository's scripts. (#937)
- The gates-listed check fails a job of `ci.yml` that `required-green`
  does not need. The ruleset on `main` asks for `required-green`, so
  such a job could fail on a pull request that merged all the same.
  Every job is needed today; nothing would have said so of a new one.
  (#946)
- The link check reads every markdown file of the repository. CI did not
  give it `crates/termlens-cli/README.md`, the page crates.io shows for
  the command, nor the report action's README, this file and five others,
  so a broken link there went unseen, and a published README stays as it
  is until the next release. No link in them is broken today. (#947)
- The report action can be used more than once in a job. Each use rendered
  into the same directory, `$RUNNER_TEMP/termlens-report`, which nothing
  emptied, so the second use's artifact held the first one's screens too,
  next to a summary that did not list them. Each use has a directory of
  its own now. `.snap.new` files are still searched for in the whole
  workspace every time, as the action's README now says. (#948)
- A release candidate, tagged `v1.0.0-rc.1`, will be a pre-release on
  GitHub, as it is on crates.io. The release workflow created every GitHub
  Release alike, so GitHub could have shown a candidate as the latest
  release. No candidate has been tagged so far. (#967)
- The release checklist commits the saved screens it freezes for the new
  release. `docs/RELEASING.md` said `git commit -a`, which leaves out new
  files, and no gate asked for them. The compatibility test now fails when
  a release in the CHANGELOG has none. Those of 0.10.2 and 0.10.3, which
  had been left out, are there now, and read as they should. (#936)
- Some statements in the docs did not hold. `SKILL.md` offered chords on
  any key: only the arrow, navigation and function keys have them, and
  `ctrl`, `alt` and `shift` panic on the others. The README gave the
  `insta` feature as the reason for Rust 1.85, but the library needs it
  without that feature too, because `vt100` does. The rustdoc said that
  history is text only, which is not so with `scrollback_styles(true)`,
  that xterm writes the clipboard and the primary selection when `OSC 52`
  names none, where it writes the one it is configured to use and cut
  buffer 0, and that a frame of an asciicast clears the screen before it
  moves home, not after. (#969)
- `cargo install termlens-cli --locked` installs serde_json 1.0.157 and
  serde 1.0.230. With 0.11.12 it installs serde_json 1.0.154, which has
  three advisories (RUSTSEC-2026-0649, RUSTSEC-2026-0650 and
  RUSTSEC-2026-0659), and serde 1.0.229, which was yanked. The command
  does not reach the code they are about: two need serde_json's
  `raw_value` feature, which is off, and one a map with `bool` keys. To
  be rid of both versions, install this release, or leave `--locked` out.
  (#903, #969)
- An `XTGETTCAP` request longer than 128 bytes, about twenty names, gets a
  reply for every name in it. The names after the first 128 bytes got
  none, and the one the cut fell in was answered as its first half, a
  name nobody had asked for. A program that waited for the last reply
  hung, and the timeout did not say why. A request is now read up to 4096
  bytes, and the timeout names a longer one. (#932)
- The rustdoc of `Terminal::resize`, DESIGN and LIMITATIONS say how a
  change of height moves the screen that is not on display. The rustdoc
  said that rows move as in xterm and that nothing reaches the history
  while the alternate screen is up. The main screen behind it does push
  rows into the history, by its own cursor, where xterm drops them. That
  stays as it is, since it loses no text. (#966)
- Waits, sends, `screen()` and `resize` no longer block for seconds beside
  an application that keeps the reader busy. All of them take the lock the
  reader applies output under, and with more output already waiting the
  reader had it back before a thread asleep on it could run. On a 300x100
  grid in a debug build, with a counter redrawn a hundred times a second, a
  one-second `wait_idle` returned after 3.5 s and a `resize` after 8.5 s.
  The reader now lets every thread that wants the lock have it first. (#910)
- A `Recorder` can be stopped or dropped in a wait's predicate, to end
  the recording with the screen the wait was for. Both took the lock that
  a wait holds while it runs its predicate, so the wait waited for
  itself, never looked at its deadline again, and the test hung until its
  CI job was killed. That was so in `wait_until`, `wait_frame`,
  `snapshot_after` and `resize_and_wait` alike. (#914)

## [0.11.12] - 2026-12-06

### Changed

- An `OSC 10` to `OSC 19` string is read as xterm reads it, each `?`
  asking for the colour of the code it stands at: `OSC 10 ; ? ; ?` gets
  the foreground and the background replies, in that order, and
  `OSC 10 ; ? ; rgb:…` the foreground's. The colours termlens does not
  hold (12 to 19) are named in the next timeout, alone (`OSC 17 ; ?`) or
  after the ones answered (`OSC 11 ; ? ; ?`). And `ESC Z` (DECID) gets
  the DA1 reply, as in xterm. Each got no reply and no name, so a
  program blocked on one waited out the test's timeout undiagnosed. A
  test that expected one of these strings in `Screen::unsupported()`
  should expect the reply or the timeout's note; a string that also sets
  a colour is still listed. (#833)
- A reset of any mouse tracking mode (`CSI ? 9 l`, `? 1000 l`,
  `? 1002 l`, `? 1003 l`) empties the set `Screen::mouse_modes()`
  reports, and DECRQM answers every tracking mode reset until one is set
  again, as xterm's one tracking mode is then off. The reset took out
  only the mode it named, so after `CSI ? 1003 h CSI ? 1000 l` DECRQM
  reported 1003 set while termlens itself sent no mouse report. A test
  that expected the modes a reset did not name in `mouse_modes()` should
  expect an empty set. (#832)
- ANSI-mode DECRQM (`CSI Ps $ p`) is answered: insert mode
  (`CSI 4 $ p`) reports set or reset, and every other ANSI mode `0`,
  not recognized. It got no reply, so a program that asked
  waited out its own timeout, which named the request. And `CSI ? 6 $ p`
  reports origin mode set or reset, where it reported `0` though the
  mode is followed per screen. A test that expected `^[[4$p` in a
  timeout's note should expect the reply. (#830)
- DA1 and DA2 are answered whatever follows a first parameter of 0
  (`CSI 0;1 c`, `CSI > 0;1 c`), as xterm answers them by that parameter
  alone. They got no reply, so a program that asked that way waited out
  its own timeout, and `Screen::unsupported()` listed the sequence. DA3
  is named in a timeout only as `CSI = c` or `CSI = 0 c`: xterm does not
  answer `CSI = 1 c`, which `unsupported()` now lists, as it lists DA1
  and DA2 with a first parameter other than 0 (#804). A test that
  expected `^[[0;1c` in `unsupported()` should expect the reply, and one
  that expected `^[[=1c` in a timeout's note should expect it in
  `unsupported()`. (#807)
- An erase at a pending wrap starts from the last column and cancels the
  wrap, as xterm's erase does. After a character in the last column,
  `CSI K`, `CSI J` (0, 1 and 2), `CSI X` and the selective `CSI ? K` and
  `CSI ? J` erase from that column and leave the cursor on it, so the
  next character overwrites it: on five columns, `abcde` `CSI K` `X` is
  `abcdX`, and with `CSI 2 K` it is `    X`. termlens kept the cursor
  past the margin, where `CSI K` erased nothing and the next character
  started the next row. A soft reset right after such an erase finds no
  wrap to keep. `CSI 3 J` erases no cell and leaves the wrap pending, as
  in xterm. A test that expected the next character on the next row
  should expect it in the last column of the erased row. (#809)
- A zlib-compressed kitty RGB or RGBA payload (`o=z` with `f=24` or
  `f=32`) more than 1024 bytes longer than its `s=` x `v=` declares is
  refused with `DecodeError::Malformed`, as kitty refuses it: kitty loads
  compressed data into a buffer of the declared size plus 1024 bytes and
  aborts a load that outgrows it ("Too much data") before inflating it.
  It decoded whenever it inflated to the declared size. Only padding makes
  a payload that long, since deflate output for a picture is far smaller
  than the picture. A test that decoded such a payload should expect
  `Malformed`, or the application should send it unpadded. (#810)
- A sixel pixel decodes in the colour its register holds where the data
  ends, as xterm draws it, not the colour it held when the pixel was
  painted. xterm keeps each pixel's register and draws through the
  registers as they stand, so a register redefined after painting
  recolours everything it painted. `decode()` kept the earlier colour, so
  `#1;2;100;0;0#1!3~#1;2;0;0;100!3~` decoded as three red columns and
  three blue where xterm shows six blue, and one register could decode
  in two colours, painted and filled. A test that expected the colour a
  register had at the time it painted should expect its last colour.
  (#842)
- The `regex` methods fold the pattern to NFC, as `contains`, `find` and
  `mask_matching` fold a needle. Only the row was folded, so a pattern
  holding decomposed text, such as `regex::escape` of a macOS file name
  (`cafe` + U+0301), never matched the same text on screen: `matches` was
  false, `wait_until_matches` timed out and `mask_matches` left the text in
  the snapshot. A pattern that is not NFC is matched as a copy compiled
  from its NFC form with the default options, so a `RegexBuilder` option
  such as `case_insensitive` does not reach it; a test that built one
  with a decomposed literal should give the flag inline, as `(?i)`. (#847)
- The asciicast header describes the recording it heads. `timestamp` is
  the second `Terminal::record` was called in, the "beginning of the
  recording session" the asciicast v2 spec defines, rather than the time
  of the export, so two exports of one recording are the same document.
  `env.TERM` is the `TERM` the child was given, where it was always
  `xterm-256color`, and a recording with no frame takes the terminal's
  size at `record` rather than 80x24. A test that bounded `timestamp` by
  the export should bound it by the call to `record`. (#850)
- `ICH` (`CSI @`) with the cursor on the second half of a wide character
  erases the character before it inserts, as xterm's `InsertChar` does:
  `漢x`, `CSI 2 G`, `CSI @` shows three blank columns and then `x`.
  termlens kept the character whole and inserted the blank after it,
  `漢 x`. A test that expected the character after such an insert should
  expect blanks in its place. (#822)
- The scroll region and origin mode move the cursor as xterm's do.
  `DECSTBM` homes the cursor to row 0 outside origin mode, where it went
  to the top margin, and a region whose bottom is not below its top is
  ignored, where it removed the region. `CUU` and `CPL` from below the
  region stop at its top margin, and `CUD` and `CNL` from above it at its
  bottom margin, where they went on to the screen's edge. `RI` above the
  region moves the cursor up and scrolls nothing, where at row 0 it
  scrolled the region down. And `VPA` under origin mode counts from the
  top margin and stops at the bottom one, where it counted from row 0. A
  test that expected the old positions should expect xterm's: a program
  that writes a header with `CSI 3;5 r` then text now draws it at the
  top-left. (#821)
- A switch of screens keeps the cursor, the scroll region and origin
  mode, as xterm's does, which keeps one of each for both screens.
  `CSI ? 1049 h` and `CSI ? 47 h` left the cursor at the top-left of the
  alternate screen with no region and origin mode off, and `CSI ? 47 l`
  put it back where the main screen last had it; `CSI ? 1049 l` still
  restores the cursor `CSI ? 1049 h` saved. A full-screen program enters
  through `smcup` (`CSI ? 1049 h`), so a test that asserted the cursor at
  0,0 right after start-up should expect it where the program left it on
  the main screen, or have the program position it first. (#820)
- At a pending wrap, the motions and edits xterm starts from the cursor's
  column start from the last column and cancel the wrap, as xterm's do.
  After a character in the last column, `CUU`, `CUD` and `VPA` leave the
  cursor on the last column of the row they reach, `CUB` and `BS` count
  left from it, `ICH` and `DCH` act on it, and a line feed (`LF`, `VT`,
  `FF`, `IND`) and `RI` move from it, so on five columns `abcde`
  `CSI D` `X` is `abcXe` and `abcde` LF `X` puts the `X` under the `e`.
  `HT` and `CHT` there keep the wrap, and so does a resize to a screen no
  wider, unless it arrives inside an escape sequence (see LIMITATIONS), so
  the next character starts the next row. A cursor saved at a
  pending wrap keeps the wrap across any resize, as xterm's save keeps
  it, so after `DECRC` or `CSI ? 1049 l` the next character starts the
  row after the save's. termlens kept the cursor past the margin: the
  motions left the wrap pending, `CUB` and `BS` landed a column right of
  xterm's, `ICH` and `DCH` changed nothing, and the tab motions and a
  resize cancelled the wrap, a saved cursor's too. A test that expected
  the next character on the following row after one of the motions or
  edits, over the last column after a tab or a resize, or on the save's
  row after a restore that followed a resize, should expect xterm's
  place. (#814)
- A `CSI ? 2026 h` while a synchronized update is open is no new frame,
  as in kitty, which takes it for a no-op. It restarted the frame's clock
  and its printable count, so an application whose drawing helpers open
  an update inside one it opened itself reported, for Begin, ten
  characters, 300 ms, Begin, two characters, End, a repaint of 4µs and
  two characters. A `FrameTiming` now spans from the first Begin to the
  End; a test that expected a nested Begin to start the measurement over
  should expect the whole update. (#838)
- An erase (`ED`, `EL`, `ECH`, `DECSED`, `DECSEL`) gives the cells it
  clears the colours in force and nothing else, as xterm's `ClearCells`
  does. They took every attribute in force, so `CSI 7m` ` title `
  `CSI K`, the usual title bar, read as reverse video across the whole
  row, and a cleared row under `CSI 5;8m` blinked and was concealed, in
  the grid, `styles:` and the HTML and SVG renderings. A test that
  expected a bold, underlined, reverse, blinking, concealed or struck
  cell where the application erased should expect the colours alone, and
  one that held a highlight to the whole row should draw it there.
  (#817)
- What a scroll brings in takes the colours in force, as xterm fills it
  for the `bce` that `xterm-256color` declares: the row a line feed,
  `IND` or `NEL` scrolls in at the bottom margin, or `RI` at the top, the
  rows `IL`, `DL`, `SU` and `SD` bring in, and the cells `ICH` and `DCH`
  do. They were default, so a program drawing on a coloured background
  that scrolled its region or inserted a line showed a default-coloured
  stripe in the grid, `styles:` and the renderings. A test that expected
  default cells there should expect the colours in force. A row a
  character's own wrap scrolls in is still default past the character
  (see LIMITATIONS). (#818)
- A cursor save (`ESC 7`, `CSI ? 1049 h`, and the one `DECSTR` makes)
  keeps the attributes and colours per screen, as xterm keeps a save per
  screen, and the alternate screen's saved position outlives the next
  `CSI ? 1049 h`. Both screens shared one slot for them, so a full-screen
  program that saved the cursor while it drew handed its colours and
  attributes to whatever the shell printed after it exited, a `DECRC` on
  the main screen restored what the alternate screen saved last, and a
  restore after a second `CSI ? 1049 h` went to the top-left. A test that
  expected text after a full-screen program exits in the colours that
  program saved should expect the main screen's own. (#819)
- A kitty control block that repeats a key is read with the key's last
  value, as kitty reads it: `a=t,…,a=T` transmits and places,
  `a=T,c=3,…,c=5` covers five columns, `a=q,…,a=T` is a transmission and
  not a query, and `a=q,i=31,…,i=32` is answered `i=32`. Each reader took
  the first value, and the query test took any `a=q` in the block, so an
  application that appends overrides to a set of defaults was read with
  the defaults. A test that relied on the first of two values should
  expect the last. (#843)
- A kitty graphics escape that kitty 0.49's parser refuses is no command:
  an unknown key (`W=`, or `e=`, the feature query kitty 0.50 added), a
  flag value outside its set (`o=x`), a value with no digits (`X=-1`) or
  past `u32`, anything but `,` or `;` after a value, and a `,` right
  before the `;`. Its bytes are counted, but no image is captured or
  placed, the cursor does not move, an upload in progress goes on, and a
  query is not answered: a malformed or feature query got `OK`. A
  transmission or query declaring more than 10000 pixels a side (`s=`,
  `v=`) is refused as kitty refuses it, and the query is answered with
  kitty's `EINVAL` error. `m=` is read as kitty reads it, any nonzero
  value meaning more chunks follow, where only `m=1` did. A test that
  expected an image or an `OK` from such an escape should expect none.
  (#841)
- `wait_until` (and the waits built on it: `snapshot_after`,
  `resize_and_wait`, the regex waits) and `wait_stable` (the settle of
  `snapshot_after` and `assert_screen_snapshot!`) space their snapshots by
  their own cost on a large grid: after one that took d, 5 ms or more, the
  next waits until d has passed, then looks at the screen as it is by
  then. A snapshot holds the lock the reader needs for every read, so on
  a large grid the reader got one read of at most 8 KiB in per snapshot,
  and one paint of a 1000x1000 grid took 8 to 16 s to wait through, past
  the default 5 s timeout. On a machine where the paint takes 0.95 s to
  arrive with no wait pending, `wait_until` now waits through it in 1.7 s
  in release and 3.3 s in debug, and `snapshot_after` in 1.9 s and 3.1 s;
  a slower machine takes longer for both. An ordinary screen's snapshots
  cost less than 5 ms, are not spaced, and nothing changes there. The
  `TerminalBuilder::size` table is measured again: a 1000x1000 snapshot
  costs about 90 ms in release and 620 ms in debug, not the 10 ms and
  297 ms it claimed. A predicate that counted its evaluations, or that
  held only on a screen lasting less than one evaluation on a large grid,
  should wait on the last thing painted instead. (#854)
- `wait_stable`, and with it `snapshot_after` and
  `assert_screen_snapshot!`, no longer takes the time a snapshot holds the
  lock for stillness, nor `wait_idle` for silence. Once one snapshot cost
  more than `quiet` (at `snapshot_after`'s 100 ms settle, a grid of about
  400x400 in a debug build), nothing could change while it ran, and the
  wait returned at once, on a screen the application was still painting.
  `wait_stable` now waits for the bytes the reader held, kept out by the
  lock, when it finds the picture still, and counts the picture still only
  if they leave it so; output that never pauses but changes no cell, such
  as a bell rung in a loop, still settles. `wait_idle` does not answer
  while the reader holds any. A test that settled on such a grid should
  expect the finished screen, or a timeout from an application that never
  stops painting, though one whose pictures come round again between two
  snapshots can still settle, as it could in 0.11.11 (see LIMITATIONS).
  (#893)
- A 96-character designation (`ESC - A`, `ESC . A`, `ESC / A`) and a
  `%` one (`ESC ( % 5` and the other finals xterm takes at its default
  level) replace the set in their slot and read as ASCII, as
  `docs/LIMITATIONS.md` says of every designation but `0` and `A`. They
  kept the previous set, so a program that left line drawing that way
  went on drawing box characters, and `Screen::unsupported()` listed
  them. A test that expected box characters after such a designation, or
  the designation in `Screen::unsupported()`, should expect ASCII and no
  entry. (#824)
- A change of size ends origin mode (`DECOM`) with the scroll margins, as
  xterm's resize does, and leaves the cursor where it was. Origin mode
  stayed on, so once the program set a new region, `CUP 1;1` drew at
  that region's top row rather than the screen's corner. A test that
  resized and then expected `CUP` to count from a new region's top should
  expect it to count from the screen's corner until the program sets
  origin mode again. (#826)
- IND (`ESC D`) and NEL (`ESC E`) are carried out, as xterm carries them
  out: IND moves the cursor down a row and NEL to the start of the next,
  each scrolling at the bottom margin as a line feed does. Both were
  ignored, so the text after `tput nel` went on along the same row, and
  `Screen::unsupported()` listed `^[D` and `^[E`. A test that expected the
  text after IND or NEL on the same row, or `^[D` and `^[E` in
  `Screen::unsupported()`, should expect it on the next row and neither
  listed. (#816)
- An extended colour with an index or a channel past 255 (`38;5;256`,
  `48;2;300;0;0`, either form) is ignored and the rest of the SGR
  applies, as xterm applies it: `CSI 38;5;256;1 m` draws bold and keeps
  the colour in force. Every parameter after such a colour was lost, and
  `Screen::unsupported()` named nothing. A test that expected the
  parameters after such a colour lost should expect them applied. (#823)
- `Screen::unsupported()` lists a parameter the application left empty
  as empty: `CSI 22 ; t` is `^[[22;t`, `CSI ; 5 h` is `^[[;5h`. Every
  empty parameter but a sole one was listed as a `0` the application
  never wrote. A `0` it wrote is still listed. A test that expected
  `^[[22;0t` for `CSI 22 ; t` should expect `^[[22;t`. (#827)
- `DCH` (`CSI P`) with the cursor on the second half of a wide character
  blanks the first half in the colours in force, as xterm's `DeleteChar`
  does, and a `DCH` that ends on a first half blanks the second half the
  same way: `CSI 7 m` `ab漢` `CSI 0 m`, `CSI 4 G`, `CSI P` leaves `ab` in
  reverse video and a default blank after it. termlens kept the
  attributes the character was drawn in on that blank, so it read as
  reverse video, in the grid, `styles:` and the HTML and SVG renderings,
  and gave the second half's blank the default colours. A test that
  expected the character's attributes where its first half stood, or the
  default colours where its second half stood, should expect the colours
  in force. (#891)
- `DECRC` (`ESC 8`) under origin mode puts a cursor saved below the
  scroll region back on the region's bottom margin, as xterm's
  `CursorRestore` does, and so does the restore of `CSI ? 1049 l`: on
  five rows, `CSI ? 6 h` `CSI 9 d` `ESC 7` `CSI 2;4 r` `ESC 8` `Z` draws
  the `Z` on row 3, the region's last. termlens put the cursor back on
  the saved row, row 4, below the region, though origin mode keeps the
  cursor inside it. A cursor saved above the region comes back where it
  was, and one saved at a pending wrap keeps the wrap, as in xterm. A test
  that expected the cursor below the region after such a restore should
  expect it on the bottom margin. (#892)
- An empty regex match at the end of a row is reported one past the
  last cell the text covers, by one rule for every row, as `find` reports
  a match after a wide character: on six columns `find_all_matches($)`
  gave `(0, 5, "")` on `abcdef`, the column of `f`, and `(2, 5, "")` on
  `abcd中`, the second column of `中`, where `ab` gave `(1, 2, "")`. It
  now gives `(0, 6, "")` and `(2, 6, "")`. A test that expected the last
  cell's column for such a match should expect the column after it. (#853)
- The HTML rendering stops a blinking run under `prefers-reduced-motion`.
  The run's `animation` is in its own `style` attribute, which outranks
  every normal declaration from a style sheet, so the `animation:none`
  rule matched the run and changed nothing; it is now `!important`. A test
  that compared `to_html` output with a blinking run should expect the
  rule's `!important`. (#848)
- A sixel colour definition in a colour space other than HLS (`1`) or
  RGB (`2`), such as `#1;3;10;20;30`, is ignored and the register keeps
  its colour, as xterm does. Decoding failed with `termlens does not
  decode sixel HLS colours`, naming a colour space the image did not
  use. HLS is still refused. A test that expected the decode error for
  such an image should expect it decoded, with the register's colour
  unchanged. (#846)
- A sixel colour definition with an RGB component over 100, as an encoder
  that writes 0-255 values gives, is ignored and the register keeps its
  colour, as xterm does. Each component was clamped to 100 and applied,
  so the image decoded in colours xterm never shows. A test that checked
  such an image's colours should expect the register's earlier colour.
  (#845)
- A kitty placement decides whether it moves the cursor by the values of
  `U=` and `P=`, as kitty does. `P=0` names no parent, so it moves the
  cursor, and any nonzero `U=` makes the placement virtual, so it does
  not; termlens took `P=` by its presence and `U=` only at 1, so the text
  a client wrote after `P=0` landed on the image. A test of a placement
  with `P=0` should expect the cursor moved past the image, and one with a
  `U=` above 1 should expect it where it was. (#844)
- A `drag` whose two ends are the same cell sends a press and a release,
  with no motion report between them. It sent one at that cell, but xterm
  reports motion only when the pointer enters another cell, so an
  application that tells a click from a drag by a motion report saw a drag
  where a terminal delivers a click. A test that expected a motion report
  from a `drag` within one cell should expect a press and a release alone.
  (#834)
- `unsupported()` no longer lists a DEC private mode list that pairs a
  mode vt100 carries out with one termlens tracks, such as
  `CSI ? 2004 ; 1004 h` or `CSI ? 25 ; 2026 h`. Every mode in it took
  effect, but the list was judged by the tracked modes alone, so a
  program that set its modes in one sequence could never have an empty
  record. A list with a mode nobody honours, such as `CSI ? 25 ; 12 h`,
  is still listed. A test that expected such a list in
  `Screen::unsupported()` should expect none. (#829)
- `Unsupported::overflow` counts distinct shapes, as its rustdoc says. Past
  the 32 retained it added one for every report, so a shape sent once a
  frame drove it into the thousands, and an SGR or DEC mode list vt100
  declines parameter by parameter counted once per parameter. It now
  remembers up to 256 shapes past the 32 by hash and counts each once;
  past those, a shape counts each time it is sent. A test that asserted an
  `Unsupported::overflow` count should expect each shape counted once.
  (#828)
- Two timeouts say what was awaited. `wait_until_matches` names its
  pattern ("a row matching `version \d+`") instead of "the screen
  predicate to hold", and a `wait_frame` timeout after a burst longer than
  the 8 frames kept says how many of its frames left the ring before a
  wait could see them: "20 complete frames observed" read as twenty frames
  the predicate rejected, when only the newest eight were offered. A test
  that matched either whole message, not a part of it, should expect the
  new wording. (#840)
- A program named with a directory part that is a directory
  (`build/App.app`, `tdir/sub`) fails to spawn with `cannot execute …: it
  is a directory`. execve(2) refuses a directory with `EACCES`, so the
  reason read "Permission denied", which sends the reader to a mode
  `chmod +x` cannot fix; `./tdir` and `/usr` already said it was a
  directory. A test that matched the whole message should expect `it is a
  directory`. (#839)
- The characters REP (`CSI b`) repeats inside an `OSC 8` span are part of
  the link's label. The emulator draws them, so they never reached the
  label: `ab` `CSI 3 b` drew `abbbb` and `Link::label` was `Some("ab")`.
  A run of one character that ncurses writes with REP, such as `===`,
  lost its run. Repeats that take the label past its bound make it
  unknown, as a long label does. A test that asserted the label of a link
  drawn with REP should expect the repeated characters in it. (#825)
- A `wait_frame` timeout and `Recorder::stop` name a DEC 2026 update the
  application began and has not ended, as `wait_idle` does. An
  application stalled inside one, on a read or on a query's reply, was
  described as one that never emitted a synchronized update, or as one
  that had not repainted in response to the input, with advice to use
  `wait_until`; `wait_frame` is the right wait for it, and returns once
  the update ends. A test that matched either whole message should expect
  the update named. (#837)
- XTGETTCAP answers a key capability with what `send` writes for the key
  in the cursor-key mode the application has set, as xterm does: after
  `CSI ? 1 h`, which ncurses sends for `keypad()`, `kcuu1` is `\eOA`
  where it was `\e[A`, and `khome` and `kend` likewise. Each key is
  answered by its termcap name too (`kb`, `ku`, `kd`, `kr`, `kl`, `kh`,
  `@7`, `kD`, `kP`, `kN`), the names Vim asks by, which were declined.
  A test that expected `\e[A` for `kcuu1` after `CSI ? 1 h`, or a decline
  for a termcap name, should expect the application-mode sequence and an
  answer. (#831)
- `wait_frame` after a `resize` no longer offers the frame of a DEC 2026
  update that was open when the resize landed. The application finishes
  that frame before it handles `SIGWINCH`, so it was drawn at the old
  size, and it was the first frame offered: a predicate the old layout
  satisfied passed on it. A timeout while that update is still open
  names it. An update a hard reset closes without a frame leaves the
  next frame offered. A test that passed on that frame should name
  something only the new layout has. (#836)
- A running `Recorder` no longer keeps every image the application sent.
  Each recorded frame holds the graphics log as it stood, so a recording
  of 400 repaints each carrying a 1 MiB image held 400 MiB while the
  terminal kept 4. A recording now keeps no more image data than
  `capture_graphics` across its frames, each image counted once, and
  drops its oldest frames, counted in `Recording::dropped()`, to stay
  within it. A test that counted a recording's frames should expect its
  oldest dropped, and counted in `Recording::dropped()`, once its images
  would pass `capture_graphics`. (#855)

### Fixed

- A snapshot taken with `assert_screen_snapshot!` records the caller's
  expression, `t` or `t.screen()`, as its `expression`. It recorded the
  macro's own binding, `__screen.with_styles()` or `__screen`, so every
  `.snap` file the macro wrote, and every failure summary, named a
  variable the test never wrote. Snapshots already committed still match;
  `cargo insta test --force-update-snapshots` rewrites their header. (#851)
- `Screen::parse`'s rustdoc and DESIGN §3 no longer say it accepts
  "exactly" what `Display` and `with_styles` write. It also reads a few
  shapes they never write, such as `size: +4x+1` or a row's spans split
  over two lines, each into the screen its canonical form gives; the docs
  now list them, and a test pins each one. (#849)
- Both published crates, `termlens` and `termlens-cli`, ship `LICENSE-MIT`
  and `LICENSE-APACHE`. They are `MIT OR Apache-2.0`, and both licences ask
  for their text in every copy, but the texts sat only at the repository
  root, so no crates.io tarball since 0.4.2 carried them. Each crate links
  them to the root's, and the package contents check fails a crate that
  does not ship them. (#863)
- `assert_screen_snapshot!(t, after = ready)` accepts a predicate that
  only reads in a non-`mut` binding, as `snapshot_after` does; it was
  refused with E0596. A predicate named this way is borrowed for the
  snapshot, not moved, so it can serve several snapshots and be called
  after them, as in 0.11.11. An `FnMut` predicate still needs `let mut`,
  as calling it does, and a `let mut` binding of one that only reads,
  which 0.11.11 required, now draws rustc's `unused_mut` warning: drop the
  `mut`. Closure literals still infer their screen argument without a
  type annotation. (#852)
- The report action renders a screen whose file name comes near the 255
  bytes a file name may hold, as a long test name gives an insta
  snapshot. With the counter ahead of it and `.html` after, its
  renderings' names were longer than that, so the artifact held none and
  the count of rendered screens left it out. Such a name is cut to its
  first 200 bytes and a hash of the whole, as the library cuts the names
  it writes to `TERMLENS_ARTIFACT_DIR` (#773). The summary shows it
  whole. (#808)
- The snippet gate compiles a Rust block fenced with tildes. CommonMark
  and GitHub take `~~~rust` as a fence as they take three backticks, but
  the gate read backticks alone, so a `~~~rust` block in the skill or the
  README was neither compiled nor refused, and a broken one passed. It is
  compiled now, `~~~rust,no_run` fails by name as `rust,no_run` does, and
  a fence closes only on its own character, so a backtick line inside a
  `~~~text` example opens nothing. (#860)
- The unsafe-count gate counts `unsafe` code rather than lines holding
  `unsafe {`. An `unsafe impl Send` passed it at SECURITY.md's count of
  nine blocks, and two blocks on one line counted once, so it passed only
  when SECURITY.md was wrong. Every `unsafe` keyword outside comments and
  literals is counted: one opening a block counts once, wherever it sits,
  and an `unsafe impl`, `fn`, `trait` or `extern` fails the gate, since
  SECURITY.md documents blocks alone and now says what is counted. A
  selftest, `tools/unsafe-gate-selftest/run.sh`, holds both cases. (#864)
- The gates-listed check holds CONTRIBUTING §1 to what CI gives each
  gate, and to the gates CI still runs. It removed `RUSTDOCFLAGS` and a
  `+toolchain` from §1's lines before comparing them and only looked for
  CI's gates in §1, so §1 could drop `-D warnings` from `cargo doc`, name
  the wrong MSRV toolchain or list a gate CI no longer ran, and
  `tools/preflight.sh` then ran that weaker list. It now reads a step's
  `RUSTDOCFLAGS` and `RUSTUP_TOOLCHAIN` (the msrv job's as Cargo.toml's
  `rust-version`) into the command, and fails a §1 gate CI does not run.
  `tools/preflight.sh` skips whichever `+toolchain` §1 names when it is
  not installed, not only 1.85. (#858)
- A release tag whose `CHANGELOG.md` has no section for its version, or an
  empty one, fails in `release.yml`'s first job, before anything is
  published. The notes were first extracted after both crates were on
  crates.io, so such a tag published them and then failed, with no GitHub
  Release and no check of what crates.io served. The release-notes
  selftest in CI also extracts the workspace version's section, so a
  release pull request that bumps the version without moving
  `[Unreleased]` goes red. (#857)
- On Linux, `Drop` stops the jobs a shell with job control started, each
  in a process group of its own in the child's session. The kernel's
  hang-up as the session leader exits reaches the foreground group only,
  so a background job that ignored `SIGHUP`, typed at an interactive
  `bash` or started by `sh` after `set -m`, ran on after the drop, on a
  PTY nobody held. The session's other groups are now hung up and killed
  with the child's. macOS and the other Unixes still stop the child's
  group only, as `docs/LIMITATIONS.md` says. (#835)
- A snapshot shares the retained history with the emulator and with the
  snapshots before it, rather than collecting an index of every row, so a
  wait evaluation and a recorded frame no longer cost O(history). The
  history is kept in sealed chunks of 256 rows: a snapshot with no row
  scrolled since the last is one refcount, and one after a scroll a
  pointer per chunk. On an 80x24 terminal with 32,000 rows of history,
  one snapshot took 606 µs and now takes 128 µs, as at 1,000 rows, and a
  recording of 1,000 frames grew the process by 591 MiB and now by
  102 MiB. The `scrollback_styles` and `record_budget` docs say what a
  snapshot and a frame now hold. (#856)
- The link gate reads single-quoted `href='…'` and `src='…'`, so a missing
  target written that way fails it. Its pattern spelled the quote as
  `\047`, which grep's extended regular expressions do not read, so such
  links were never checked. (#859)
- CONTRIBUTING §7's list of required checks names `illumos-check`, and the
  gates-listed job fails when that list and `required-green`'s `needs:`
  differ. (#861)
- SECURITY.md says four of the nine `unsafe` blocks are single lines, as
  the code has them; it said three. (#862)

## [0.11.11] - 2026-11-25

### Added

- `Screen::find_all_styled(needle, style)` and `Screen::runs_where(style)`
  find text by its style. `find_all_styled` matches as `find_all` does,
  counting only the occurrences whose every cell passes `style`, so "which
  `beta` is the selected one" is one call where `find_all` found both and
  `find_by` named one cell and no text. `runs_where` returns each stretch of a row
  whose cells pass, as a `Run` with its row, its columns and its text: the
  selected row of a list, what an error colour covers. A wide character
  is judged by the cell that holds it and counts both of its columns.
  Several outside test suites carried a helper for this. (#787)
- `Terminal::mouse_move(col, row)`, `mouse_down(button, col, row)` and
  `mouse_up(button, col, row)` send a pointer move, a press and a release
  as calls of their own: a hover, which crossterm reads as `Moved`, and a
  drag driven a step at a time, with the screen asserted in the middle of
  it. They encode as `click` does, in every encoding, and refuse with
  `Error::Input` what the application's tracking mode would not report: a
  move needs `?1003`, or `?1002` while a button is held, so the terminal
  keeps which buttons `mouse_down` pressed until `mouse_up` releases them,
  and X10 reports neither a move nor a release. A motion carries the held
  press's button and modifiers, so a press, a move per cell and a release
  send what `drag` sends; with several buttons held, it carries the
  lowest-numbered one, left before middle before right, as xterm reports
  it. Only hand-written bytes (`\x1b[<35;10;5M`) produced a hover before.
  (#789)
- `Terminal::resize_and_wait(cols, rows, predicate)` and
  `resize_and_wait_for(cols, rows, predicate, timeout)` resize, then wait
  until the predicate holds once the application has drawn after the
  resize, and return that screen. `resize` gives the grid the new size at
  once and keeps the old content until the application repaints, so
  `wait_until(|s| s.contains("ready"))` after `resize(100, 30)` returned at
  once on a screen still reading `size 80x24 ready`; outside suites wrote
  the same helper to avoid it. Drawn means a printable character written,
  a repaint of exactly what was there included, or a cell whose text or
  style changed, a clear included; output that draws nothing, a cursor
  hidden, a mode set, a query, does not count, since the old frame is
  still on the grid after it. A resize to the size the grid has reaches
  no one, and the screen as it is answers. A timeout says when nothing was
  read after the resize at all, or when what was read drew nothing. What
  is drawn after the resize can still be the old layout where an
  application paints on its own. On Windows ConPTY repaints the screen
  itself after a resize, with the text from before it, measured, so a
  predicate the old content satisfies can pass with nothing drawn by the
  application: there the predicate must name something only the new
  layout has. (#788)

### Changed

- `Screen::unsupported()` lists a CSI with a `<` private marker with the
  marker before the parameters, as it lists the `?`, `=` and `>` ones. The
  kitty keyboard pop that crossterm sends (`CSI < 1 u`) was listed as
  `^[[1<u`, which is not a sequence; it is now `^[[<1u`. A test that pins
  the old spelling needs the new one. (#759)
- `termlens render` and `diff` read a JSON saved screen of any length, as
  termlens writes them. They refused every input past 1 GiB as larger
  than any saved screen (#653), but JSON is not bounded by its grid: its
  history and images grow with `scrollback(n)` and `capture_graphics(n)`,
  and 50,000 rows of styled history on 120x40 came to 1.25 GiB of the
  compact JSON `TERMLENS_ARTIFACT_DIR` writes, which `render` refused with
  exit 2. JSON is now parsed as it is read, holding memory for the screen
  and history it declares (#778) rather than for the file; its strings and
  its nesting are held to what a saved screen has. `render --json` writes
  the document as it makes it, as `render`'s other formats, `diff` and
  `inspect` now write theirs, so that screen renders back to JSON in the
  484 MB it is read in, where building the document and a copy of it took
  5.6 GB. Only the text format, which holds a grid alone and is at most
  about 110 MB, is still held to 1 GiB, and the refusal says so: a script
  that matched `which no saved screen is` needs `which no screen in the
  text format is`. (#777)
- Masking a stranded wide character masks its one cell. A wide character
  a resize left without its second column, which files 0.11.6 and earlier
  wrote, is one cell, but `mask_matching`, `mask_rect` and the other masks
  blanked the cell after it too, as though it were the second half:
  `abcd東Zyw` masked at `東` read `abcd##yw`, and `find("Z")` lost the `Z`.
  It now reads `abcd#Zyw`; a whole wide character still masks both of its
  columns. A snapshot of such a masked screen shows the character after
  the stranded one again. (#780)
- A stranded wide character keeps its row on the grid in `to_ansi`,
  `to_html`, the diff and `termlens diff --color`. Those printed its glyph
  whole, two columns for a cell of one, so `render --ansi` of a 5-column
  0.11.6 file wrote a 6-column row and the diff's frame and `^` marker
  stood a column right of the cell that changed. Each now prints it as
  the one blank its column holds, as the diff already did at a screen's
  edge; the SVG still fits the glyph to its cell. A snapshot of such a
  rendering shows a blank where the glyph was. (#781)
- `Screen::parse` strands a wide character in a row's first column last.
  A text row 0.11.6 or earlier wrote with a wide character stranded by a
  resize, and only fitting with one at one column, read with the leftmost
  stranded, even the one in column 0, which no resize strands. When the
  writer had stranded a later one, every cell, `styles:` span and cursor
  between the two read a column left of its JSON twin: `東abc東Zy` with
  `abc` red read `find("abc")` as `(0, 1)` against the twin's `(0, 2)`.
  The first column's is now stranded only when no other reading fits, so
  that row reads as its twin and no row that read stops reading. The
  0.11.9 note that such rows read "the leftmost first, as its JSON twin
  holds them" was true only where the stranded character was the row's
  leftmost wide one. A row that fits still reads every wide character
  whole, so one stranded with nothing redrawn after it differs from its
  twin in the blank after it; DESIGN §3 and LIMITATIONS now describe both
  shapes, and the corpus holds a pair of each that the published 0.11.6
  wrote. A test that pinned the old reading of such a row sees the cells
  after the first column's wide character one column right. (#782)
- `termlens render` and `diff` refuse a screen saved as UTF-32 by name:
  "the byte-order mark says UTF-32, which termlens does not read (it
  reads UTF-8 and UTF-16)". UTF-32 is what PowerShell's `Out-File
  -Encoding utf32` writes. Its little-endian mark begins with UTF-16LE's,
  so such a file was decoded as UTF-16 and refused with a header error
  full of NULs, and a big-endian one as "not valid UTF-8". The exit code
  is 2 as before; a script that matched either old diagnosis needs the
  new one. (#784)
- `termlens inspect` of a bare program name, with no PATH in its
  environment, says what a user of the CLI can do: give the program's
  absolute path, or a PATH with `--env PATH=DIR`. It passed on the
  library's advice to remove `env_clear()` or call `.env("PATH", …)`,
  which the CLI's user never wrote, and under `--inherit-env` the PTY
  layer's "Unable to resolve the PATH". The exit code is 2 as before; a
  script that matched either message needs the new one. (#785)

- A send blocked on a full input queue fails as soon as the application
  releases the terminal, and names the exit: "the child released the
  terminal (EOF) before this write of 1048576 bytes finished; nothing can
  read what it had not written". It waited out the whole deadline, since
  Linux does not wake a master write when the other side closes, and then
  reported "the application is not reading its input … reaches the
  application if it reads again" about an application that was gone. The
  send now waits for its write in 50 ms slices and looks at the terminal
  between them; a write that fails as the terminal closes, rather than
  blocking, is reported the same way. A test that matched "not reading its
  input" on a send into an application that exits during it should match
  "released the terminal (EOF) before this write" instead. (#770)
- A `wait_idle` or `wait_stable` timeout on a terminal whose output went
  quiet inside an escape sequence or a UTF-8 character it never finished
  names it, as an open DEC 2026 update was already named: "…while waiting
  for 100ms of output silence — the output has been silent that long, but
  it stopped inside an unfinished escape sequence (`^[]0;title`), and the
  terminal is still waiting for the rest of it", or "…inside an incomplete
  UTF-8 character…". The sequence is shown as received, its first 24
  bytes. Both waits refused such a terminal before too, and said only
  "100ms of output silence" or "the screen to hold still for 100ms" about
  one that had been silent all along; `snapshot_after`'s settle says the
  same now. A test that matched the whole message, not a part of it,
  should expect the added clause. (#772)
- With SIGCHLD ignored in the test process, dropping a terminal whose
  program is still running kills a helper in the program's process group
  that ignores SIGHUP, as the drop already did with the default
  disposition. The drop's hang-up ended the program, the kernel reaped it
  at once, and teardown took that reap for the end of the group and
  stopped before its SIGKILL, so the helper ran on. The group is now
  killed after such a reap too: POSIX reuses no process group id while a
  member of the group exists. A program reaped before the drop, by
  `wait_exit` or by the kernel, still has nothing signalled. A test whose
  program leaves a helper running on purpose under SIGCHLD ignored must
  have the helper leave the group (`setsid`), as it already had to under
  the default disposition. (#774)
- A wait that times out on Linux or macOS names the input the application
  left unread, when it left any: "…while waiting for the screen predicate
  to hold — note: the application left 100 bytes of input unread". Keys an
  application has stopped reading sit in the terminal's input queue, and
  the timeout said nothing of them, so its screen read as an application
  that drew nothing in answer; one outside suite blamed the harness for
  keys queued behind a stalled read. The count is the terminal's own, so
  in canonical mode it counts complete lines only, and on Linux it stops
  at the 4,095 bytes the line discipline's 4 KiB read buffer holds, where
  more can wait behind them: at that count the note says "at least 4095
  bytes". Windows and the other Unixes leave the note out rather than
  guess. A test that matched a whole timeout message, not a part of it,
  should expect the added clause. (#790)

- An image taller than the screen scrolls it as far as kitty and xterm
  scroll it: by as many rows as its last row is past the bottom margin, and,
  as kitty caps it, by no more than the screen is tall. The cap applied to
  the line feeds that move the cursor past the image, the first of which
  only walk it down to the margin, so the screen scrolled short by that
  walk: under `Graphics::Kitty` with `cell_size(10, 20)`, 24 numbered rows
  on a 20x24 screen and the cursor on row 2, `a=T,c=1,r=30` left `L03` on
  row 0 and 3 rows of history where kitty leaves `L08` and 8, and a 600 px
  sixel under `Graphics::Sixel` did the same. (xterm scrolls that one by 9
  rows, not by the 8 this entry named and this release scrolls: #929.) The
  cursor lands where it did. A test that reads the screen or the history
  after such an image should expect it scrolled by the whole overshoot, up
  to a screenful. (#765)
- A sixel decodes with the background its header selects. With the
  default header (`ESC P q`) or a background select (`P2`) of 0 or 2, the
  area its leading raster attributes declare is filled with colour
  register 0 before anything is painted, as xterm and Windows Terminal
  fill it, so a pixel no sixel painted there decodes as register 0, opaque
  black in the VT340 colour map unless the image redefines it. Only
  `P2 = 1` (`ESC P 0;1;0 q`) leaves it `[0, 0, 0, 0]`. `P2` never reached
  the decoder, so the three headers decoded alike, and an application that
  forgot `P2=1` passed an assertion that its corners were transparent
  while those terminals drew them black. The payload keeps `P2` under a
  new JSON key, `background_select`, written only where it is not 0: a
  JSON screen saved by an earlier release still reads, and its sixels,
  whose `P2` it never recorded, decode as `P2 = 0`; 0.11.10 reads a newer
  file, skipping the key. A test that expected a transparent pixel inside
  a sixel's declared area should expect register 0's colour there, or the
  application should send `P2 = 1`. (#766)
- A raw kitty RGB or RGBA payload (`f=24`, `f=32`) holding more than 10
  bytes past what its `s=` and `v=` declare is refused with
  `DecodeError::Malformed`, as kitty refuses it: kitty loads raw data into
  a buffer of the declared size plus 10 bytes and aborts a load that
  outgrows it ("Too much data"). It decoded `Ok` as its first `s=` x `v=`
  pixels. A surplus of 10 bytes or fewer still does, as kitty draws it:
  two RGBA pixels sent as `f=24`, the RGB/RGBA mix-up, are a 2x1 image
  whose second pixel is magenta, as before. A test that decoded a payload
  more than 10 bytes too long should expect `Malformed`, or the
  application should send the declared size. (#767)
- An APC holding only `G` (`ESC _ G ESC \`) is no kitty escape, as kitty
  drops an APC shorter than two bytes before reading it. It was counted
  as a kitty transmission of one byte, so `graphics().kitty()` counted an
  image the application never sent, and in a chunked upload it was taken
  as the last chunk, which made the real last chunk a second image. #735
  fixed the empty APC only. A test that counted such an APC should expect
  one image fewer, and an upload it interrupted to be one image of all its
  chunks. (#768)
- A chunked kitty upload that asks for quiet (`q=1` or `q=2`) in a middle
  chunk is no longer named in the next timeout. kitty copies the nonzero
  `q=` of every chunk onto the command that started the upload, so it
  sends no `OK` at the end; termlens read `q=` off the first and the last
  chunk only, and named `a=T,i=5,m=1`, then `m=1,q=1`, then `m=0` as
  "the application queried the terminal (^[_Ga=T,i=5,m=1;…)". A test that
  matched that note for such an upload should expect it gone. (#758)
- A soft reset (`DECSTR`, `CSI ! p`) at a pending wrap leaves the wrap
  pending, as xterm's soft reset does and as 0.11.8 did: the next
  character starts the next row, and on the last row the screen scrolls.
  Since 0.11.9 the reset put the cursor back onto the last column, so the
  next character overwrote it, and a wide character in the last two
  columns was erased. A test that pinned the overwritten row should expect
  the last column kept and the text after the reset on the next row.
  (#753)
- `Screen::unsupported()` no longer lists an SGR that mixes the
  attributes the shadow parser recovers (blink, conceal, strikethrough
  and their resets) with ones the backend draws, such as `ESC[0;5m` and
  `ESC[0;8m`, which ncurses's `sgr` writes for blinking and for invisible
  text under the default `TERM`. The cell showed every attribute, but
  only an SGR made of recovered ones alone was left out of the list. A
  parameter nobody honours still puts the whole sequence on the list
  (`^[[5;59m`), and so does an extended colour the backend cannot read.
  A test that expected an entry for such a mix should expect none. (#754)
- A C0 control inside an SGR (`ESC [ 3` BEL `m`, or a BS or CR there) is
  carried out and the SGR still applies, as vte and xterm read it, so the
  cell gets exactly the attributes the SGR sets. The attribute shadow
  took the backend's own attributes for blink, conceal and strikethrough
  there: `ESC[3` BEL `m` came out italic and concealed, `ESC[8` BEL `m`
  concealed nothing, and `ESC[58;5;1` BEL `m` was bold and blinking. A
  DEL or a non-ASCII byte inside an SGR did the same, and is now ignored
  there as vte ignores it. A test that pinned the extra or the missing
  attribute should expect exactly the ones the SGR names. (#755)
- `Screen::unsupported()` lists a query or a mode written with a
  sub-parameter, such as `CSI ? 996:1 n`, `CSI 6:1 n`, `CSI 4:4 h` or
  `CSI ? 1000:1000 h`. termlens answers and names no such query and sets
  no such mode, as xterm ignores them, but the list read their values
  alone and left them out, so they were reported nowhere; `CSI ? 996:1 n`
  was listed until 0.11.9. A test that expected an empty list beside one
  of these should expect its entry. (#757)
- `Screen::unsupported()` lists `OSC 1 ; name`, which sets the icon name
  and is modelled nowhere, as `^[]1;name`; only the form with a further
  `;` was listed. `OSC 0`, which sets the icon name and the title at
  once, is still not listed, since its title is read. A test that
  expected an empty list beside an `OSC 1` should expect its entry.
  (#760)
- `Screen::unsupported()` lists an `OSC` holding U+FFFD, or invalid UTF-8,
  which the reader turns into U+FFFD, with U+FFFD in it, as the grid and
  the title show it. The entry held U+FDD0, the noncharacter termlens
  feeds its parsers in place of U+FFFD. A test that pinned `\u{fdd0}` in
  an entry should expect `\u{fffd}`. (#761)
- An `OSC` with more than sixteen parameters, the most the backend keeps,
  is read whole for `Screen::unsupported()`. Its entry ends in `…` after
  the sixteenth, where it ended there with nothing to say it was cut, so
  two that differed only past it read as one; and a palette query for
  eight colours or more (`OSC 4 ; 0 ; ? ; … ; 8 ; ?`) is not listed, as
  the shorter ones are not, since the timeout already names it. It was
  named and listed both. A test that pinned such an entry should expect
  the `…`, or for the palette query no entry. (#762)
- `Screen::unsupported()` lists no query the responder answers or names,
  whatever shape the backend reads it in. A trailing `;` is a parameter to
  the backend and none to the responder, so `CSI 18 ; t` was answered and
  listed as `^[[18;0t`, with a `0` the application never wrote, `CSI 14 ;
  t` likewise, and `CSI > ; q` was named in the timeout and listed as
  `^[[>0;0q`. `CSI 18 ; 0 t`, which the responder does not take, is still
  listed. A test that expected such an entry should expect none. (#763)
- `Screen::unsupported()` lists a CSI with a space intermediate in its
  own shape: SL (`CSI 2 SP @`, scroll left) as `^[[2 @`, SR
  (`CSI 2 SP A`) as `^[[2 A`, and `CSI 2 SP t` as `^[[2 t`. The backend
  reports every such sequence but `DECSCUSR` without its intermediate, so
  they were listed as `^[[2@`, `^[[2A` and `^[[2t`, which name ICH, CUU
  and a window operation, and `CSI 1 SP c` was not listed at all, taken
  for DA1. A test that pinned the old shapes needs the new ones. (#764)
- REP (`CSI n b`) repeats as xterm does: the character printed just
  before it, through the character set invoked now, and nothing when any
  other byte came between. The backend repeated the last glyph it drew,
  whatever followed it, so `x`, `ESC[31m`, `CSI 2 b` showed `xxx` where
  xterm shows `x`; a REP after a character-set switch repeated the old
  glyph, and one after a single-shifted character repeated it through the
  single shift. A screen built with REP after any non-printing sequence,
  an SGR included, now shows what xterm shows: a test that pinned the
  repeated characters there should expect them gone, and one after a
  single shift should expect them in the set now invoked. (#756)
- A soft reset written with a parameter (`CSI 1 ! p`) is a soft reset, as
  xterm's parser takes it whatever the parameters. It reset nothing: the
  rendition, the scroll margins and origin mode stayed as they were, and
  nothing was listed. `CSI SP ! p`, which xterm does not take for one, no
  longer resets either, and is listed. Written after the `!`
  (`CSI ! 1 p`), a parameter makes the sequence ignored, as xterm and vte
  ignore it. A test that expected `CSI Ps ! p` to leave the screen's
  state alone should expect it reset as by `CSI ! p`. (#801)
- CHT, CBT and TBC written with more than one parameter act on the first,
  as xterm's do: `CSI 1;2 I` moves to the next tab stop, `CSI 1;2 Z` to
  the previous one, and `CSI 3;5 g` clears every stop. They did nothing,
  and nothing was listed. A test that expected such a sequence to leave
  the cursor or the stops alone should expect it to act as with its first
  parameter alone. (#802)
- A `DECRC` right after a soft reset taken at a pending wrap leaves the
  next character at the start of the second row, as in xterm, whose soft
  reset saves the cursor with its wrap flag and zeroes only the saved row
  and column. The character overwrote the top-left cell instead. A test
  that pinned that cell should expect the top row as it was and the
  character on the second row. (#803)
- `Screen::unsupported()` lists DA1 and DA2 with a parameter other than 0
  (`CSI 1 c`, `CSI > 1 c`), TBC with one other than 0 or 3 (`CSI 1 g`),
  and DECSCUSR with a sub-parameter (`CSI 2:1 SP q`). termlens carries
  none of them out, and xterm does nothing for them either, so the screen
  was right, but nothing said the sequence had been dropped. A test that
  expected an empty list beside one of these should expect its entry.
  (#804)
- A parameter written after an intermediate makes a CSI one termlens
  ignores, as xterm and vte do: vte reads such a sequence to its final
  byte and dispatches nothing, and xterm's tables after `SP` and `$` send
  the parameter to `CASE_CSI_IGNORE`. So `CSI SP 2 q` no longer sets the
  cursor shape (`CSI 2 SP q` still does), `CSI ? $ 2026 p` is no longer
  answered as a mode request, and `CSI $ 4 p` is no longer named in a
  timeout. A test that expected `CSI SP Ps q` to change
  `Screen::cursor_shape()`, or a reply or a timeout note for such a
  request, should expect the shape the last well-formed `DECSCUSR` set,
  and no reply or note. (#801)

### Fixed

- Saved JSON screens with leading spaces, tabs or carriage returns are
  recognized as JSON by `render` and `diff`, rather than rejected as text
  snapshots with a missing `size:` header. (#786)
- The JSON reader holds the out-of-band state to what the file declares,
  as #713 held the grid. The state was read with no bound: a 1x1 screen
  whose history held 67 million empty rows, 201 MB on disk, took 1.77 GB,
  and `termlens render` aborted with exit 134 under a memory cap. History
  has no row count to hold it to, since `scrollback(n)` takes any `n`, so
  each row is held instead: to 1000 cells of at most 22 bytes, the most a
  terminal's row and vt100's cell hold, or as text to the 22,000 bytes
  those come to. The empty row is one allocation for all of them, and room
  the allocator refuses is an error, so `render` and `diff` exit 2 naming
  it. The unsupported sequences and the links are read to the 32 and 64 a
  terminal keeps. Every file a release wrote reads as before; the JSON
  format does not change. (#778)
- `Screen::parse` walks the lines after the grid instead of gathering
  every line of its input first. It kept a 16-byte pointer for each, so a
  1x1 screen followed by 20 MB of blank lines took 351 MB to read and one
  followed by 200 MB aborted `termlens render` with exit 134 under a
  2 GB cap. Both now read in the memory the input and the declared grid
  take, with or without a `styles:` block. (#779)
- The report action says when `termlens diff` cannot read a `.snap` pair,
  such as an insta value snapshot beside a screen one: "(termlens could
  not compare these files)" under its "Against" line. The diff's exit 2
  was ignored, and the summary showed an empty code block there, which
  reads as no difference. The step's log line and the summary's closing
  line count and claim SVG and HTML renderings for only the files
  termlens read, and the log names how many it could not. (#783)

- On Windows every write into the terminal goes through the writer
  thread, so a send keeps the terminal's deadline there as it does on Unix.
  The thread was started only with a duplicate of the master, which
  portable-pty does not expose on Windows, so there every send was written
  on the test thread with no deadline, and every query reply on the reader
  thread under the same lock: a full ConPTY input pipe would have hung the
  test and stopped the drain behind it. The thread is now handed the PTY
  layer's own writer where there is no duplicate. (#771)
- A failure screen is written to `TERMLENS_ARTIFACT_DIR` for a test whose
  path is too long to be a file name whole. `<test>-<n>.screen.txt` (or
  `.json`) used the path all of it, so one past about 230 bytes, which
  generated cases and deeply nested modules reach, made a name longer than
  the 255 bytes a filesystem allows; the write failed with "File name too
  long" and only a line on stderr was left. A name past 222 bytes is now
  cut to its first 200 and 16 hex digits of a hash of the whole name, which
  keeps two such tests apart. Names up to 222 bytes are unchanged; one of
  223 to about 240 that fitted with a small `<n>` is now cut too, so each
  test keeps one name whatever its count. (#773)
- After an emulator panic, `Error::Emulator`'s screen and `screen()` show
  the screen the test last saw, through a wait or `screen()`. They showed
  the last one `screen()` had stored, since the waits kept none of theirs:
  after a `wait_until` that had seen `ready`, the blank grid from the
  spawn, or an older screen if `screen()` had been called earlier. Every
  wait now keeps the screen it takes, which costs nothing measurable on a
  full-throughput stream, and `wait_frame` keeps the live screen when it
  returns a frame. Found by fault injection: no input is known to make the
  emulator panic. (#775)
- `Recorder::stop` after an emulator panic returns that panic,
  `Error::Emulator`, as every wait and `resize` do. It said the
  application "never emitted a DEC 2026 synchronized update" when its
  frames came after the emulator had stopped seeing anything, and with
  frames recorded before the panic it returned `Ok`, a recording cut at
  the panic with nothing to say so. Found by fault injection: no input is
  known to make the emulator panic. (#776)

- `docs/LIMITATIONS.md` says which kitty placements leave the cursor
  where it is. It said a placement of an image whose transmission has
  left the payload log does, but given `c=` and `r=` one moves it by
  those, taken to succeed as every placement is; only without them does
  it stay, as a PNG placed without them does. (#769)

## [0.11.10] - 2026-11-17

### Fixed

- termlens builds on illumos. `waitid` takes its id as `id_t`, which is
  `i32` on illumos and Solaris where Linux and macOS have `u32`, and the
  widening conversion the teardown used did not compile there ("the trait
  bound `i32: From<u32>` is not satisfied"). The pid is now converted with
  a checked conversion. illumos is not in CI: this was run by the
  contributor on an illumos machine, and the workspace cross-compiles for
  `x86_64-unknown-illumos` with clippy clean. Solaris shares the type but
  does not build yet: `nix 0.28`, which `portable-pty 0.9` depends on, does
  not compile for it. (#748)

## [0.11.9] - 2026-11-11

### Changed

- `DECSTR` (soft reset, `CSI ! p`) resets what xterm's soft reset resets
  and keeps what it keeps. It turned off mouse tracking and its encoding,
  focus reporting and bracketed paste and restored the default tab stops,
  all of which xterm resets only on `RIS`; and it left the attributes, the
  scroll margins, origin mode and the saved cursor alone, which xterm
  resets. Now those five stay as the application set them, text after the
  reset is plain, the margins and origin mode are cleared with the cursor
  left where it was, and a `DECRC` after the reset returns to the top-left
  corner. A test that expected `DECSTR` to end mouse, focus or
  bracketed-paste reporting or to restore the tab stops should expect them
  kept, as a real xterm keeps them, and have the application reset each
  mode itself or send `RIS`. (#687)
- A reset of any mouse tracking mode turns mouse reporting off, whichever
  mode is in force, as xterm does and as `Screen::mouse_mode` says. After
  `CSI ? 1002 h` and then `CSI ? 1000 l`, or `CSI ? 9 h` and then
  `CSI ? 1000 l`, `mouse_mode()` still named the mode that was set, and
  `click`, `drag` and `scroll` typed reports at an application a terminal
  would have sent none: the backend ends reporting only on a reset of the
  mode it holds. The protocol is now the tracking mode set last, and none
  after a reset of `?9`, `?1000`, `?1002` or `?1003`. `mouse_modes()` and
  the `DECRQM` replies are unchanged: they report each mode the
  application set and has not itself reset. The refusal now says that a
  reset turns reporting off, where it said that no `h` was seen. A test
  that read `mouse_mode()` or clicked after such a reset should expect
  `MouseMode::None` and `Error::Input`, and an application that means to
  go on receiving reports has to set its mode again after the reset, as
  it must on xterm. (#693)
- `unsupported()` no longer lists the prefixed queries the responder
  answers or names in the timeout: `CSI ? 6 n` (answered), every other
  `CSI ? Ps n` and `CSI = Ps n`, `CSI = c` (DA3), `CSI > q` (XTVERSION)
  and `OSC 12 ; ?`. They were listed beside the note that named them, so
  a sequence termlens handled was reported twice, once as one it did not,
  which the rustdoc of `Screen::unsupported` says it is not. A test that
  pinned `unsupported()` exactly after one of these should drop that
  entry; the query is in the timeout note, where it always was. (#691)
- The timeout note names xterm's window reports it did not:
  `CSI 15 t` (the screen's size in pixels), `CSI 13 ; 2 t` and
  `CSI 14 ; 2 t`. They are questions termlens does not answer, and an
  application blocked on one timed out with nothing naming it, while
  `unsupported()` listed it as a sequence nobody honoured. And the note
  no longer names `CSI > Ps n`, XTMODKEYS's "disable", which is a setting
  with no reply: it said the application was blocked waiting for an
  answer to it. A test that matched `^[[15t`, `^[[13;2t` or `^[[14;2t` in
  `unsupported()` should find it in the timeout's note instead, and one
  that expected `^[[>4n` in the note should find it in `unsupported()`,
  where it was listed already. (#692)
- `unsupported()` keeps an `OSC` to the first 64 bytes of its content,
  ending the entry in `…` where it was cut. Each unhandled `OSC` was kept
  whole, so an iTerm2 inline image (`OSC 1337 ; File=… : <base64>`) left
  its payload in the list, as far as the 64 KiB the tracker lets through,
  once per image up to 32, in every snapshot. Two `OSC`s that agree in
  their first 64 bytes are now one entry. A test that pinned a longer
  `OSC` entry exactly should expect `^[]`, the first 64 bytes of its
  content and a `…`, or match the entry's start with `starts_with`. (#695)
- The timeout's note names the most recent unanswered query, and says it
  may be the cause unless output arrived after it. Past the eight shapes
  the record keeps, a program that sent eight unanswered queries, printed,
  then blocked on a ninth had the ninth hidden in "and 1 more", and the
  verdict came from the eight it had moved past: "probably not why this
  wait failed". And "and N more" counted queries, so a ninth sent five
  times was "and 5 more"; it counts distinct shapes now. A test that
  matched the note after more than eight distinct unanswered queries
  should expect the most recent named, first when it is the cause, and a
  smaller count. (#690)
- A mouse release keeps the modifier keys in the legacy, UTF-8 (`?1005`)
  and urxvt (`?1015`) encodings, as xterm and Windows Terminal send it:
  button `3` plus the modifier bits. `click_with` and `drag` sent a bare
  `3`, so a ctrl+click under `?1000` was released as `CSI M` and the byte
  0x23 where xterm sends 0x33. SGR (`?1006`) always kept them. A test that
  reads the release bytes of a modified click or drag in one of those
  three encodings should expect the modifier bits on the release too: `+4`
  for shift, `+8` for alt, `+16` for ctrl. (#701)
- A kitty placement that runs past the bottom of a scroll region leaves
  the cursor where kitty 0.49 leaves it: on the image's last row, below the
  margin, clamped to the screen, with the region scrolled by as many rows
  as that row is past the margin. termlens moved it a line feed at a time,
  so the region scrolled the same but the cursor stopped on the margin:
  `CSI 1;10 r`, the cursor on row 7 and `a=T,c=2,r=5` left it on row 9
  where kitty leaves it on row 11. The protocol leaves this position open;
  `docs/LIMITATIONS.md` now says termlens follows kitty, and that it does
  not where the cursor starts below the region, which kitty scrolls too. A
  test that placed an image past a scroll region's bottom and asserted
  where the next text lands should expect it that many rows lower, below
  the margin, and no lower than the screen's last row. (#697)
- A kitty transmission or placement that names an image (`i=` or `I=`)
  and does not ask for quiet is named in the next timeout, as an
  unanswered query is: kitty answers it `i=…;OK`, and termlens, which
  cannot know whether the image loaded, sends nothing, so an application
  waiting for that reply timed out with no note at all. A chunked upload is
  named at its last chunk, by its first, and `q=1` or `q=2` keeps one out of
  the note. Nothing is sent on the wire either way, and an upload cut by a
  sixel or a hard reset is still dropped, as `docs/LIMITATIONS.md` now says
  of both. A test that matches a timeout's text after its application
  drew a kitty image with `i=` or `I=` should expect
  `the application queried the terminal (^[_G…)`, or have the application
  send `q=2`. (#680)
- A spawned program no longer inherits `COLUMNS` or `LINES` from the test
  process, and `termlens inspect --inherit-env` no longer passes the
  caller's (#709). curses and `tput` take both over the terminal's own
  size, so a suite run from a shell that exported them had its program
  lay out at that shell's size rather than at `size()` or `--size`, and
  keep it after a resize. Without them the program asks the PTY. Set with
  `.env()` or `--env`, either still reaches the program as given. A test
  that relied on an inherited `COLUMNS` or `LINES` should set it with
  `.env()`, or size the terminal with `size()` instead.
- `Screen::diff` and `termlens diff` take a cell that holds only
  whitespace for the blank a terminal shows, whichever whitespace it is.
  The text format strips a row's trailing whitespace by Unicode's
  definition, so a no-break space (U+00A0) or an ideographic space
  (U+3000) an application drew there parses back as blank cells, and the
  diff of a screen against its own snapshot, or of a text save against its
  JSON twin, marked a blank against a blank and `termlens diff` exited 1.
  A no-break space is now the same as a space or an erased cell in the
  same style, at the end of a row or inside one, and U+3000 with the
  second column it takes is the same as two. `==` on `Screen`, the text
  and the JSON are unchanged, and DESIGN §3 lists the case with what else
  the text does not carry. A test that used `diff` to tell a no-break
  space from a space should compare `cell(row, col).contents()` instead.
  (#724)
- `Screen::to_svg` draws its text on the 9×18 px grid its backgrounds are
  on. Each run was one `<text>` laid out at the font's own advance, about
  8.4 px where a cell is 9 and 14 px where a wide character takes 18, so
  text drifted left of its highlights along a row, ten CJK characters
  covered fifteen columns, and in an 80-column box the right border sat
  near column 74 on rows drawn as one run and at column 79 on a row where
  a highlight started a new one. Every `<text>` now says how long it is,
  `textLength` at 9 px a cell with `lengthAdjust="spacingAndGlyphs"`, and
  a run is split where narrow cells meet wide ones, so a viewer that
  honours it (browsers, Inkscape) fits each glyph to its cells; a CJK
  glyph is stretched to its two columns. A test holding a `to_svg`
  snapshot should re-accept it after checking that each `<text>` gained
  those two attributes and that a run which opens with blanks before wide
  characters now starts at the first wide one, its leading blanks left
  out as its trailing ones were. (#725)
- A `wait_frame` timeout after a `resize` names the resize as what the
  application has not repainted since: "…has not completed a repaint since
  the resize to 30x6…", or "1 complete frame since the resize to 30x6, 2
  in total" when it repainted and no frame matched. It read "since the
  frame this terminal last returned", with advice about "this input",
  though the resize had moved the frame cursor, no frame had been returned
  and nothing typed. Once `wait_frame` returns a frame, the message is
  about that frame again. A test that matched "since the frame this
  terminal last returned" or "since the last one returned" on a timeout
  after a resize should match "since the resize to" instead. (#705)
- On Unix, dropping a `Terminal` stops the program's process group, not
  the program alone, and so does `termlens inspect` when it kills a
  program still running at the end of its wait. A member that ignores
  SIGHUP, a `nohup`ed helper or a background job that traps it, kept
  running after the drop, attached to a PTY nobody held: the hang-up went
  to the child's pid, and the kernel's own, as the session leader exits,
  the member ignores. The group is now hung up, then killed once the child
  has exited or has outlived the hang-up's grace, and the child is reaped
  last, so the group's id is still the child's when it is signalled. Once
  the child is reaped, by `wait_exit` or by the kernel where SIGCHLD is
  ignored, nothing is signalled, as before; `signal` still reaches the
  child alone. A test whose program leaves a helper running on purpose
  must have the helper leave the program's process group (`setsid`), or
  the drop now kills it. (#714)
- Insert Line and Delete Line (`CSI L`, `CSI M`) with the cursor inside
  the scroll region move the cursor to the start of its row and cancel a
  pending wrap, as xterm does (#686). The cursor kept its column, so text
  written after one began part-way along the row, and after a full row the
  next character wrapped onto the line the insert had just moved down.
  Outside the region both are still ignored and the cursor stays. A test
  that expected the cursor's column, or text written after one of them,
  where the application left it should expect column 0, as in xterm.
- A resize that makes the screen taller moves the text down only by the
  rows the history holds, as xterm does, and adds the rest of the new rows
  below it (#684). It moved the text down by every row that had ever
  scrolled off, and filled the top with blank rows the history did not
  have: with `scrollback(0)` a taller screen always opened blank rows
  above the text, and the cursor and a saved cursor moved down with it.
  The main screen behind the alternate one is resized the same way. A test
  that expected blank rows above the text after a taller resize, or a
  cursor row counted from them, should expect the text to stay where it
  was, moved down only by the rows that came back out of history.
- A resize while the alternate screen is up is settled in the history at
  once, as if the main screen were on display (#678). It was settled only
  when the main screen came back: a row the resize pushed into history was
  read at the width the screen had by then, a row pulled back and pushed
  again cut to a narrower screen kept the text it was first copied with,
  and a row the terminal's bounded history dropped meanwhile stayed in
  `scrollback_text()`. A resize that arrives while a read has left an
  escape sequence open is still settled on the way back, as
  `docs/LIMITATIONS.md` says. A test that read the history after resizing
  behind a full-screen application should expect what the same resizes
  give with the main screen up.

### Fixed

- The character sets a cursor save keeps are kept per screen, as in xterm,
  and `?1049h` and `?1049l` save and restore them around the alternate
  screen. A line-drawing set designated by a full-screen application
  leaked onto the main screen after it left, so `quit` printed there drew
  `─┤␋├`, and a `DECRC` on the main screen restored the sets the alternate
  screen had saved. `CSI s` and `CSI u` without parameters and `?1048h`
  and `?1048l` save and restore the sets too; the backend still moves no
  cursor for them, and `unsupported()` still names them. (#685)
- A cursor position report (`CSI 6 n`, `CSI ? 6 n`) under origin mode
  (`DECOM`) counts rows from the top margin, as xterm's does. It gave the
  absolute row, so an application that restored the position with `CUP`,
  which counts from the margin there, put the cursor as many rows too low
  as the margin was deep. (#689)
- `SECURITY.md` counts the eight `unsafe` blocks there are: 0.11.8 added
  `waitid(2)` (#630), and `fcntl(2)` and `tcflush(2)` in teardown (#628).
  A new gate, `.github/scripts/check-unsafe-blocks.sh`, fails CI when the
  count there and the blocks in `crates/*/src` disagree (#706).
- `docs/RELEASING.md` step 2 notes that release notes consist of the
  section plus the definitions it links (#658), and are unaffected by the
  compare definitions added at the foot (#722).
- `Screen::parse` and `termlens render` read a text snapshot 0.11.6 wrote
  and every later release refused (#683): a wide character a narrowing
  resize stranded without its second half, left before other text when the
  screen widened again and the program redrew after it. The row was read
  two columns per wide character and refused as wider than the header
  declares. A row that only fits with some wide characters at one column
  now reads with as many of them as it needs stranded, the leftmost first,
  as its JSON twin holds them. The file, written by the published 0.11.6,
  is in the compatibility corpus.
- The JSON reader checks a screen's rows and cells against its header
  while it reads them (#713). It read every row first, so the 1 GiB input
  bound did not bound memory: a 1x1 screen whose `cells` held 67 million
  empty rows, 201 MB on disk, took 1.77 GB, and `termlens render` aborted
  with exit 134 under a memory cap. The first row or cell past the declared
  size is now refused at once, and `render` and `diff` exit 2 naming it.
  The JSON format does not change.

- Leaving the alternate screen keeps the history right after a taller
  resize (#682), a regression in 0.11.8. When the terminal grew while the
  alternate screen was up, and the application left it (`?1049l`, `?47l`
  or `?1047l`) in the same read as output that scrolled, `scrollback_text()`
  kept a row the resize had pulled back onto the grid and lost the row that
  scrolled off, by where the PTY split the read. The exit is now settled
  before the rest of the read, as the entry is since #622.

- An unterminated OSC string no longer grows the test process without
  bound (#694). termlens kept 64 KiB of it, but both of the emulator's
  parsers kept the whole body until a terminator came: a 64 MiB body
  raised peak memory by 129 MiB. The body past 64 KiB is now withheld from
  them, and the same body costs about 1 MiB. The title reads back as
  before, capped at 64 KiB; an unsupported OSC past the cap is reported
  with its first 64 KiB rather than whole, and one under it is unchanged.

- A sixel that paints with a colour register it never defined decodes in
  the VT340's colours, as the VT340 draws it (#699). Registers 0 to 15
  start with its colour map and the rest black, and drawing starts in
  register 15, its 80 % grey. Those pixels were transparent, so `~~`
  decoded to a 2x0 image while the cursor moved past six rows of it. A
  pixel no sixel touched is still transparent.
- After the emulator panics, `resize` returns the stored
  `Error::Emulator`, as every wait does, and touches neither the PTY nor
  the grid (#702). It called `set_size` on the panicked emulator and
  returned `Ok`: the child was told the new size while `screen()` kept the
  old one, and a resize back was then skipped as a no-op. Typed input and
  mouse reports are encoded with the modes the emulator last reported
  before it panicked, rather than read from it.
- The DCO gate spares a commit whose committer is `noreply@github.com` the
  sign-off-equals-author match only on the push run to main, which names
  the squash GitHub composed (#718). On a pull request it accepted anyone's
  sign-off on such a commit, and the committer is set locally. The rule
  holds for every commit in that push, not only its tip, since one push can
  carry several squashes. The one pull-request exemption left is
  Dependabot's own commit: Dependabot signs off as
  `dependabot[bot] <support@github.com>`, never as its author address, so it
  is let through when its author and its sign-off are both Dependabot's.
- `tools/preflight.sh` runs each gate with an empty standard input. Each
  gate was given the rest of the gate list as its input, so a gate that
  read it took every later gate with it: they never ran, the totals counted
  only the gates before them, and the run passed. No gate in CONTRIBUTING
  §1 reads its input today. (#719)
- A GitHub Release's notes keep a wrapped line that starts with a link
  label and a colon, a regression in 0.11.8. `extract-changelog.sh` read
  every such line as a link definition, so the line went missing from its
  section's notes and stood in for the real definition in the notes of
  every other section linking that label. A definition is now taken only
  where CommonMark lets one start, and under a line of text the line is
  text. No line of this file has the shape, and every released section
  extracts byte for byte as before. (#717)
- `docs/DESIGN.md` §2 lists three rules for race-free waits, the number
  its heading, the README, `docs/LIMITATIONS.md` and the rustdoc give. It
  listed four. The last was a note on rule 1 under `wait_frame` and is now
  written as one, and the two rustdoc sentences that cited "rule 4" name
  the note. (#721)
- `AGENTS.md` lists the two commit rules CI enforces, the DCO sign-off and
  no AI attribution. It listed Conventional Commits with a subject under 72
  characters as a third that "will fail CI", and no job checks either. The
  commit style stays, as a convention review holds, and `CONTRIBUTING.md`
  §4 says so too. Both files now say which subject lands on `main`: a pull
  request of one commit lands under that commit's subject and one of
  several under its title, where they said the title always did. (#720)
- A sixel repeat with a count of zero or with none (`!0~`, `!~`) repeats
  its sixel once, as xterm and Windows Terminal read it. It painted nothing
  and did not advance, so `~!0~~` decoded two pixels wide where it is
  three. (#698)
- A kitty control block is read whole, however long it is. Its keys were
  read from the first 128 bytes of the escape, so in a longer block a value
  that straddled byte 127 was cut short and every key after it was lost: a
  first chunk whose `m=1` sat there ended the upload at once, and one image
  sent in two chunks was counted as two. A block that names every key of a
  transmission and its placement at long values is about 140 bytes. The
  block is now kept up to 256 KiB, the length at which kitty itself gives
  up on an escape that is still arriving. (#700)
- A kitty placement that names its image by number (`a=p,I=7`) moves the
  cursor under `Graphics::Kitty`, as kitty moves it: by `c=` and `r=`, or
  sized from the newest transmission with that number. It never moved,
  since termlens looked only for an image id. An `i=0` is no id, as in
  kitty: with a number beside it the number decides, and without one
  kitty places nothing, so `a=p,i=0,c=2,r=3` no longer moves the cursor
  by its `c=` and `r=`. (#696)
- An empty APC (`ESC _ ESC \`) after a kitty escape is not a kitty
  escape. It was counted as a kitty transmission of 0 bytes, so
  `graphics().kitty` counted an image the application never sent, and in
  an upload it was taken as the last chunk. Whether an APC is kitty's was
  read off a buffer slot the previous escape had left its `G` in. (#735)
- `termlens diff - missing.snap` reports the missing file at once, as
  `diff missing.snap -` has since #651. With `-` on the left, standard
  input was read to its end before the right operand was opened, which at
  a terminal meant Ctrl-D. The operand that is not `-` is now opened and
  measured first, so one that is missing, is a directory or is past the
  1 GiB bound is refused before standard input is read. The two screens
  are still read in argument order. (#715)
- `termlens render` and `termlens diff` read a saved screen behind a
  byte-order mark, and in UTF-16 (#716). Windows PowerShell 5.1's `>`
  writes what `termlens inspect` prints as UTF-16LE behind a mark, and
  `Out-File -Encoding utf8` puts a UTF-8 mark in front, so the CLI could
  not read back its own output saved in the default Windows shell: the
  first was refused as not UTF-8 and the second as a bad header, JSON
  included. A UTF-8 mark is now dropped, and UTF-16 in either byte order is
  decoded behind its mark; without one the input is UTF-8 as before. The
  1 GiB bound holds for the decoded text too, and UTF-16 that is cut short
  or holds a lone surrogate is refused as not valid UTF-16.
- A screen written to `TERMLENS_ARTIFACT_DIR` never replaces a file
  already there (#711). The `<n>` in `<test>-<n>.screen.*` counts per
  process, and `<test>` is the test's path inside its binary, so two test
  binaries with a failing test of the same name, or a test that
  cargo-nextest retried, both wrote `<test>-1`, and the report showed only
  the second screen. The file is now created exclusively, and a taken
  name moves `<n>` on. Names are unchanged when nothing collides.
- The report action escapes a carriage return in a file name as `&#13;`,
  as it has escaped a newline since #648 (#708). It wrote the CR raw, and
  CommonMark ends a line at a lone CR, so `\r\r` in a snapshot's path
  ended the HTML block the name sits in and the rest of the name rendered
  as Markdown: a heading, emphasis or a link in the step summary. The name
  now renders as one line of text.
- The report action warns when its artifact directory is relative, and the
  docs say `TERMLENS_ARTIFACT_DIR` must be absolute (#712). `cargo test`
  runs each test binary in its own package's directory, so a relative value
  put each crate's screens in that crate's directory; the action looked
  for the value from the workspace root and said the failures left no
  screen behind. It now prints a warning annotation naming the value, and
  its summary says the path is relative instead of that no screen was
  left. The value is still searched as before, so a workflow that works
  today is unchanged.
- The report action keeps its step summary under GitHub's 1 MiB limit
  (#710). It appended every screen whole and never counted, and past the
  limit GitHub replaces the step's whole summary with an error, small
  entries included: three failing 250x80 coloured snapshots came to
  720 KB, so five lost the report. The action now stops adding screens
  before the next would pass about 900 KiB and ends the summary with a
  line saying how many more there are. Every screen is still rendered into
  the artifact.
- DESIGN §3, `Screen::parse` and LIMITATIONS say what a text screen saved
  by 0.11.6 or earlier reads as when a row holds an emoji with a
  presentation selector (`⚠️`) and has room after it. Those releases drew
  the emoji one column wide, the text does not say so, and the reader lays
  it out two columns wide, as 0.11.7 writes it: every cell after it moves
  a column right, while the `styles:` spans and the cursor keep their
  columns and land a character left of what they marked. The 0.11.7 entry
  said such a row "still reads", which is true of parsing and not of the
  picture. The corpus now holds a pair 0.11.6 wrote, with tests pinning
  that reading and its difference from the JSON twin. (#723)
- `Screen::contains` and `Screen::find` describe their matching as it is:
  NFC on both sides, then a substring search. They called it
  "grapheme-shaped", but NFC joins a mark to its base only where Unicode
  has a precomposed character, so a needle matches a base character under
  any other mark (`contains("q")` on a screen showing `q` with U+0353
  under it), and a multi-row needle must include the mark on a row that
  ends in one. Which needles match is unchanged; a doctest, a unit test
  and LIMITATIONS now say so. (#726)
- Query replies queued behind a blocked send stay under the 1 MiB reply
  bound until they are written themselves. The writer thread took every
  byte it wrote off the count of queued reply bytes, typed input included,
  so once an application read a 200,000-byte `send_str` it had kept
  waiting, the count read 0 with 120,000 reply bytes still queued, and the
  bound let in as many bytes over 1 MiB as the test had typed. Each write
  now carries how many of its bytes are replies, and only those come off
  the count. (#704)
- The comment in `Terminal`'s drop on the order it closes its handles in
  states the constraint the code has. It said the writer had to close
  before the master because the reader thread polled the master while
  holding the PTY lifecycle lock. The reader reads with no lock held and
  takes that one only to close its own duplicate of the master, which a
  test now pins; the order that matters is that teardown is unblocked
  before the writer, whose drop writes, is closed. (#707)
- `docs/DESIGN.md` §1 and `docs/LIMITATIONS.md` no longer say that on
  Linux the replies an application never reads are lost without a count.
  That is canonical mode's behaviour, where `n_tty` keeps 4,095 bytes,
  about 680 replies, and discards the rest. In raw mode, the mode of an
  application that reads its replies, Linux blocks the write once about
  2,300 replies (13.8 KB) are queued, as macOS blocks, and the next wait's
  error counts the replies stuck behind it, on Linux too. (#703)
- An SGR parameter written with a sub-parameter no longer sets or clears
  blink, conceal or strikethrough (#688). `CSI 9:1 m` struck the cell
  through, and `5:1` and `8:0` made it blink or concealed it, while
  `unsupported()` listed the same sequence as dropped; `25:1`, `28:0`,
  `29:1` and `0:1` cleared an attribute the same way. xterm reads
  sub-parameters only on SGR 38 and 48, and the backend ignores such a
  group too, so the style is now left as it was. `unsupported()` also
  lists the sequences it had missed because every value in them was one
  of those parameters, such as `^[[5:6m`.
- An unterminated CSI no longer grows the test process without bound
  (#730). Both SGR rewriters held every byte of a CSI until its final
  byte, to see whether it was an SGR, so a 16 MiB run of parameter bytes
  raised peak memory by 48 MiB. A rewriter now holds at most 256 bytes of
  one: past that a CSI of plain parameters is held as the parser holds it,
  32 values at most and each capped at 65535, and any other passes through
  as it comes. A long SGR draws what the same SGR written short draws.

## [0.11.8] - 2026-11-03

### Changed

- A `Graphics::Kitty` terminal answers kitty's `a=q` query as kitty does
  (#639): `ESC _Gi=<id>;OK ESC \` for a query naming an image id, and
  nothing for one that names none (`i=` absent or 0, or `I=` alone) or asks
  for quiet (`q=1` suppresses an `OK`, `q=2` every reply). termlens used to
  answer all of these `OK`, with `i=0` when there was no id, which put bytes
  into the input of an application that had asked for none. A query without
  an id is now named in the next timeout instead; a quiet one is not, since
  the application asked for silence. A test that read the `i=0;OK` reply
  should send `i=` with a nonzero id, as kitty requires.

- A kitty `a=q` query naming both an image id and an image number is
  refused as kitty refuses it (#672): the reply echoes its `i=` and `I=`
  (and `p=`, if it names one) with
  `EINVAL:Must not specify both image id and image number`, and only `q=2`
  silences it. It was answered `OK`. A test that read `OK` there should
  drop one of the two keys.

- A kitty query with its data in the escape is part of the upload in
  progress, as in kitty (#672): its data is the upload's next chunk.
  Without `m=1` it is the last one, and the upload's image is counted and
  placed before the query is answered `OK`. With `m=1` kitty removes the
  image being loaded: no image comes of the upload, the query gets no
  reply (and is named in the next timeout), and the next chunk is refused —
  a query sent then is answered `EILSEQ`. termlens used to leave the upload
  alone and answer the query `OK` on its own. A test should finish an
  upload before it probes, as the protocol requires of the client.

- `unsupported()` is right about three more shapes (#625, #641). A window
  title with a `;` in it (`OSC 2 ; make; test`) is no longer listed: the
  title was always honoured, and `title()` reported it whole. An ANSI mode
  list that names insert mode with another mode (`CSI 4;20 h`) is listed,
  as `CSI 20;4 h` already was, since LNM is dropped either way.
  XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`) is no longer listed; it is a
  question now, named in the next timeout as LIMITATIONS promises for a
  program blocked on one. A test that pins `unsupported()` exactly drops
  any `^[]0;…`, `^[]2;…` or `^[[?…S` entry from its expected list and adds
  a mode list such as `^[[4;20h` where its application sends one.

- The urxvt mouse encoding (mode 1015) is honoured (#640). An application
  that enables it gets xterm's `CSI 32;5;3M` form, decimal and with no 222
  limit, where it got the legacy bytes; DECRQM answers for 1015; and the
  last of 1005, 1006 and 1015 set is the one in force, as in xterm, so
  resetting the one in force returns to the legacy form. The error for a
  click past column 222 no longer says the application selected the legacy
  encoding; it names the extended ones that would reach that far. A test
  that read legacy reports from an application enabling 1015 reads the
  urxvt form instead.

- X10 mouse tracking (`CSI ? 9 h`) reports what xterm reports (#642).
  `click_with` sends the button alone, without the modifier bits, and
  `scroll` and `scroll_with` return `Error::Input`, since the mode reports
  no wheel. A test that scrolled under X10 expects that error, or has its
  application enable `?1000` instead.

- Insert mode (`CSI 4 h`) reserves room a character at a time, at the
  cursor, so the screen no longer depends on where the PTY split the output
  (#624). A run that reached the right margin wrapped onto the next row over
  its text when it arrived in one read, and pushed that row right from its
  second character when it arrived in pieces; now the next row is pushed
  right from the first character, as xterm does, which removes the
  exception `docs/LIMITATIONS.md` documented. An emoji-presentation
  selector that arrives in a read of its own reserves the column it widens
  the emoji into, where it used to overwrite the next character. A test
  that asserted the overwritten row should assert the pushed one.

- The plain output of `termlens diff` ends with one newline, not a blank
  line, and an unchanged-row count of one reads `… 1 row unchanged`
  (#652). `ScreenDiff`'s `Display` already ended its last line, and the CLI
  printed a second newline after it; "no difference" and the coloured
  output were not affected. The library's `Display` says "1 row" too. A
  script that compares `diff --color never` output byte for byte against a
  file saved from 0.11.7 or earlier should drop that file's final empty
  line and, where the count is one, the `s` of `rows`.

- A multi-row needle no longer matches in cells a previous match used, in
  `Screen::find_all` and `mask_matching` (#670). The scan resumed on the
  row a match ended on and took any match starting there, so on four rows
  reading `a`, `find_all("a\na")` was three matches, each sharing a cell
  with the next, and the mask covered all of them, where the rustdoc said
  matches do not overlap. A match may still start on that row to the right
  of the last cell the previous one used, counted in grid columns, so on
  `xxxa`, `axxxa`, `axxx` the needle is still found twice. A test that
  asserts `find_all(…).len()` for such a needle expects the
  non-overlapping count, `[(0, 0), (2, 0)]` above rather than three, and a
  snapshot of such a mask shows the rows no match now covers unmasked.

### Fixed

- The report action writes each screen into the step summary verbatim
  (#648). A screen with a row of three backticks closed the action's code
  block early, the rows after it rendered as Markdown, and every later
  entry came out inside out; the fence is now longer than any run of
  backticks in the text. File names are HTML-escaped in the summary, and a
  name holding a newline is one entry rather than two that name no file.
  Characters upload-artifact refuses in a path are replaced in the
  artifact's file names, so one odd name no longer fails the upload.

- The CI snippet in the README, the action's README and the skill works in
  a matrix and with any directory (#654). It passes the artifact `name:`
  per matrix leg, since upload-artifact refuses a second artifact of one
  name in a run and only one failing leg's screens were kept, and passes
  `artifact-dir:`, since the test step's `env:` never reaches the action:
  the default worked only while the directory was `$RUNNER_TEMP/termlens`.

- The skill says `record().stop()` refuses an application without DEC 2026
  synchronized updates; it said `Terminal::record()`, which cannot fail,
  and a `?` on it does not compile (#659).

- The README's decode and masking examples compile (#660): `decode()` and
  `Regex::new` fail with errors of their own that `?` cannot turn into a
  `termlens::Error`. README's Rust blocks are now compiled in CI as the
  skill's are.

- A GitHub Release's notes carry the link definitions their section uses
  (#658). They sit at the foot of CHANGELOG.md, and the v0.11.0 notes
  showed `` [`Unsupported`] `` in brackets, linked to nothing, as v0.11.1's
  did `[Keep a Changelog]`.
- A label quoted inside a code span or a fenced block no longer counts as a
  use, so release notes no longer end with definitions nothing in them links
  to (#674). Quoting the two above in this file was enough to append both
  to these notes, and the v0.11.1 notes gained today's `[Unreleased]`
  compare link. A link whose text is code, as in 0.11.0, still counts.

- A kitty `a=p` placement takes its size from the newest transmission of
  its image id (#626). When that one declared no size, a PNG for instance,
  the size of an older transmission of the same id moved the cursor, though
  kitty replaces an image on retransmission.

- A kitty placement with a huge `c=`, `r=`, `s=` or `v=` no longer panics
  the emulator in a debug build, or moves the cursor by a wrapped amount in
  a release one (#634). The cells are computed in 64 bits and saturate.

- A sixel past the capture bound keeps its declared size, and the cursor
  still moves past it by its full height (#635). Both were read off the
  retained data, so `capture_graphics(0)` reported `size() == None` and left
  the cursor where the image started. They are now measured as the stream
  arrives, at no extra memory.

- A kitty placement (`a=p`), animation (`a=a`) or compose (`a=c`) that
  arrives during a chunked upload is a payload of its own, and the upload
  goes on to its last chunk (#636). It used to be swallowed as the upload's
  next chunk, so the placement was lost and neither image decoded. A
  transmission from a file or shared memory (`t=f`, `t=t`, `t=s`) arriving
  mid-upload starts an image of its own, as kitty does.

- Kitty data whose chunks each end in base64 padding decodes (#637). kitty
  decodes every escape's payload on its own and the protocol allows a padded
  chunk, but `decode()` read the joined body once and called it bad base64.

- A sixel that paints past its declared raster size decodes to everything it
  painted (#638), as xterm draws it: the larger of the declared and the
  painted extent on each axis, still within the 4096-pixel cap. It was
  cropped to the declared size.

- A kitty `a=p` of an image a delete freed no longer moves the cursor
  (#672). After `d=I` of its id, or `d=R` over a range that holds it, kitty
  has forgotten the image and refuses the placement; termlens sized it from
  the deleted image, `c=` and `r=` or not. A lower-case delete keeps the
  image, as in kitty. The deletes termlens cannot attribute are listed in
  `docs/LIMITATIONS.md`.

- `Screen::parse` and `termlens render` read two text snapshots earlier
  releases wrote and 0.11.7 refused (#643): a visible cursor one past the
  last column (`cursor: 1,6` on a 6-column screen), which releases up to
  0.11.1 wrote after a write filled the last cell, and a wide character a
  narrowing resize stranded in the last column with no second half, which
  releases up to 0.11.6 wrote. The cursor reads onto the last cell, as the
  JSON reader already read it, and the stranded character reads as that
  cell, so the JSON twin's own text also parses again. Both files, written
  by the published releases, are in the compatibility corpus.

- `Screen::rect_text` and `mask_rect` clamp an open-ended range that starts
  past the edge, as they clamp an explicit one (#644). `rect_text(12.., ..)`
  on a 10-column screen panicked with "column range starts at 12 but ends
  at 10", a range the caller never wrote, so a pane read such as
  `rect_text(split.., ..)` panicked as soon as the terminal was narrowed
  below `split`. A range written backwards still panics.

- `Screen::to_html` dims a run's text and no longer its background (#645).
  The run's span carried `opacity:0.6`, which faded a coloured background
  into the page, while `to_svg` faded only the text over a full-strength
  `<rect>`. The span now carries the foreground blended 60% over the
  background, the colour the SVG's text composites to, so the two
  renderings paint the same picture.

- `Recording::to_asciicast` places each frame's cursor (#646). An event
  repainted the grid and wrote nothing for the cursor, so `asciinema play`
  and `agg` drew a visible cursor after the last row of every frame, even
  for a program that had hidden it. Each event now ends by moving the
  cursor to where the test saw it and showing or hiding it as it was.

- `Screen::find`, `find_all` and `mask_matching` with a needle that spans
  rows no longer slow down with the needle's height (#647). Every row was
  rebuilt for each candidate start row it was compared from, so on a
  1000x1000 screen a 400-row needle took 565 ms where `contains` took
  5 ms. Each row is now built once per call and the whole rows in the
  middle of the needle are matched in one pass; the same search takes as
  long as `contains` whatever the needle's height.

- A `ScreenDiff` between screens of different sizes prints each row clipped
  to the overlap it compares (#649). The wider screen's rows were printed
  whole under the note saying the rest is clipped, so the `│` separators
  left the marker line's columns and the after side's `^` sat under the
  wrong cells. `termlens diff --color` clips the same way and no longer
  leaves painted blanks at the end of the after side. A wide character cut
  by the overlap's edge prints as one blank, and its cell is still marked.

- Every wait takes `Duration::MAX` as "no deadline", per call or as the
  builder's `timeout` (#629). Each one added the timeout to the current
  instant and panicked with "overflow when adding duration to instant"; the
  deadline is now the furthest instant the clock can represent.

- A send under a builder `timeout` of zero, or of a few microseconds, no
  longer fails while its bytes are delivered (#632). It waited for the
  writer thread's acknowledgement for exactly the deadline, which expired
  before that thread had run, and the error then said the application was
  not reading and the buffer was full. A send now waits at least a tenth of
  a second, and the error claims a full buffer only when a write into it is
  seen blocked; it reads "a write into it was still blocked after …" where
  it read "no progress in …".

- `spawn("sub/prog")` of a file in the working directory that cannot be
  executed, or is not there, fails with the reason the OS gave for that
  file, "cannot execute …/sub/prog: Permission denied (os error 13)" or
  "No such file or directory (os error 2)" (#631). It reported a PATH
  search, "No viable candidates found in PATH", the one place the file was
  never meant to be; the usual case is a `target/debug/app` downloaded as
  an artifact without its executable bit. A program a PATH entry provides
  under the same name is still found.

- In a test process that ignores SIGCHLD, a terminal drops at once instead
  of taking two seconds, and nothing is signalled after the child has gone
  (#630). The kernel reaps every child itself there, and teardown read the
  child it had already reaped as one still running: it sent SIGHUP and
  SIGKILL to a pid that could belong to another process by then, and waited
  out its whole reap grace. `wait_exit` now fails naming the cause ("…the
  kernel reaped it, because SIGCHLD is ignored…") where it gave a bare "No
  child processes", and `signal` refuses with `Error::Input`, as it does for
  a child already waited for.

- Dropping a terminal returns when the application left more input unread
  than its terminal holds, which a raw-mode application that stops reading
  allows (#628). The PTY layer writes an end-of-file as its writer is
  dropped, and that write waited forever on the full queue, with the child
  already gone, while holding the lock every spawn in the test binary takes:
  the binary never exited. Teardown now makes the terminal's writes give up
  rather than wait and empties the queue nothing will read, so the writer
  thread stuck behind it ends too, instead of keeping the PTY open.

- A spawn that fails closes the terminal it opened before it releases the
  PTY lifecycle lock (#633). It released the lock first, so on macOS the
  close could revoke a device another thread had just opened, the failure
  the lock exists to prevent; and a spawn that failed after opening the
  terminal but before starting the child could deadlock on the lock it
  held, instead of reporting why.

- A cursor-position or size query is answered without building a snapshot
  (#618). Each reply copied the whole grid, history and graphics log to
  read two numbers, and 0.11.7 doubled that in debug builds, so 2000
  `CSI 6 n` at 200x50 took 10 s to answer under `cargo test` and the
  replies left in bursts several seconds apart; a reader with an
  inter-byte timeout, like termlens-demo's, saw them stop. The same 2000
  now take about 20 ms, and the reply is the one the snapshot gave.

- `CSI ? 3 J` and `CSI 3:1 J` keep the history termlens had retained, as
  `CSI 3 J` does (#621). vt100 erases its saved lines for both, and the
  tracker missed them, so the emptied history read as rows pulled back
  onto the screen and the kept copy was popped.

- RIS turns focus reporting off and ends an open synchronized update
  (#623). After `ESC c`, `focus_in` still typed `^[[I`, DECRQM answered
  `Set` for 1004 and 2026, and an update begun before the reset never
  ended, so every later `wait_stable` timed out. The half-drawn frame is
  dropped.

- A control character inside an escape sequence is carried out and the
  sequence goes on, as the parser that feeds the grid does (#627). The
  tracker dropped to plain text there, so `ESC CR` before line-drawing
  text blanked the rest of the write, and the query in `ESC BEL [6n` went
  unanswered with its bell uncounted. The same holds inside a CSI.

- An emoji with a presentation selector (`⚠️`, `❤️`) drawn into the
  bottom-right cell no longer panics the emulator when the row is redrawn
  (#619). vt100 0.18.1 moved the wrong cell to the new bottom row and left
  the emoji wide in the last column of the row above, where the next write
  over it panicked on the reader thread and the screen stopped advancing.
  termlens now moves the emoji itself, to the start of the new row, as
  xterm does.

- A resize round trip over a soft-wrapped line no longer makes the attribute
  shadow diverge from the grid (#620). Copying the rows a wider, shorter
  screen pushed into history widened them and cleared their wrap flags, in
  the primary grid only unless styled history was on, so the resize back
  pulled different rows into the two and a debug build panicked on the next
  snapshot; with both moved, `row_wrapped` turned false and `logical_text()`
  split the line.

- A history at its retention bound is copied a row at a time, as below it,
  rather than read again whole on every output. vt100's length stops
  changing at the bound, so termlens re-read the window, and that read cut
  every retained row to the screen's width at the moment, losing the text
  past it after a narrower resize, and cleared the wrap flag of a row a
  wider resize had left narrow. The rows vt100 drops off the front are
  counted instead. The count also settles a resize made while the
  alternate screen is up: a shorter screen that pushed a row, then a
  taller one that pulled it back, dropped the newest retained row from
  `scrollback_text()` although vt100 still held it (#671).

- Rows that scroll off in the same read that switches to the alternate
  screen (`CSI ? 1049 h`, `? 47 h`, `? 1047 h`) are in `scrollback_text()`
  while the alternate screen is up, and survive a reset before it comes
  down (#622). They were copied only once the main screen was back, and a
  RIS before that lost them for good.

- `termlens render` and `termlens diff` accept `--` as the end of their
  options, as `inspect` does (#650), so a file whose name begins with `-`
  can be named: `termlens render --text -- -x.snap`. A `-` after `--` is
  still standard input.

- `termlens diff missing.snap -` reports the missing file at once (#651).
  Both operands were read before either result was looked at, so `diff`
  first waited for standard input to end, which at a terminal meant
  Ctrl-D.

- `termlens render` and `termlens diff` refuse an input larger than 1 GiB
  with exit code 2 and a message saying so (#653). They read a whole file
  or stream into memory with no bound, so `render --text /dev/zero` or
  `yes | termlens render --text -` grew until the allocator or the OOM
  killer stopped them. The largest screen termlens writes — 1000x1000
  cells, each styled differently, as the pretty-printed JSON — is about
  600 MB, so every saved screen an earlier release wrote still reads. A
  regular file past the bound is refused before it is read.

## [0.11.7] - 2026-10-27

### Changed

- The terminal emulator is vt100 0.18.1, up from 0.16.2 (#608), which brings
  the screen a test sees closer to xterm's in ways a snapshot can show. A
  change of height moves rows as xterm does: a shorter screen drops the rows
  below the cursor, then pushes rows off the top into history, and a taller
  one pulls the newest back onto the grid. 0.16 cut rows off the bottom, so
  after a shrink the line the cursor was on could vanish. A VS16
  emoji-presentation sequence (`⚠️`, `❤️`) is two columns wide, as
  `unicode-width` and ratatui lay it out; it was one, which shifted the rest
  of the row against the application's own layout. HVP (`CSI f`) and HPA
  (`` CSI ` ``) move the cursor, which they silently did not; ED 3
  (`CSI 3 J`) empties the terminal's history, and termlens keeps the rows it
  had already retained, as it does across RIS; IL and DL with the cursor
  outside the scroll region do nothing, where they used to edit rows outside
  it. None of these is listed by `unsupported()` any more. The MSRV stays
  1.85.

### Fixed

- Leaving the alternate screen no longer copies the whole retained history
  a second time (#576). The alternate screen's grid has no history of its
  own, and its empty one was read as the main screen's history emptied, so
  every trip through a full-screen program repeated every scrolled-off row
  in `scrollback_text()`, `full_text()` and the styled history.
- Narrowing the terminal through a wide character and then erasing that row
  no longer panics the emulator (#577); vt100 0.18 keeps the row consistent.
- REP (`CSI n b`) repeats the last character drawn (#578). The
  `xterm-256color` terminfo termlens sets advertises it, and ncurses uses it
  for runs of one character outside a UTF-8 locale, so a horizontal line or
  a row of `=` drew as a single character. Under insert mode the repeated
  characters still overwrite rather than insert, as `docs/LIMITATIONS.md`
  says.
- An underline colour in the form crossterm writes it (`CSI 58;5;n m`,
  `CSI 58;2;r;g;b m`) no longer reads as attributes (#579). The emulator
  took `5` for blink and `n` for an attribute of its own, so a cell lost its
  style (`58;5;0` reset it) or turned bold (`58;5;1`); ratatui writes
  underline colours by default. The sequence is still listed by
  `unsupported()`, now as one parameter (`^[[58:5:1m`).
- Text is measured in the columns the grid gives it (#580). Insert mode
  reserved room for a run by its string width, so a ZWJ family, lam-alef or
  a skin-toned emoji overwrote the characters after it instead of pushing
  them right; `Screen::locate` reported a history column that
  `scrollback_cell` did not address; and the `termlens diff` frame sat a
  column or two off on such rows. A saved screen holding an emoji the
  presentation selector widened (`⚠️`) reads back with the columns it was
  written at, and a row an earlier release wrote with one column for it
  still reads.
- `CSI ? 7 h`, which every ncurses program sends at startup, is no longer
  listed by `unsupported()` (#581). It asks for autowrap, the only
  behaviour the emulator has, so no ncurses application could pass
  `unsupported().is_empty()`. `CSI ? 7 l` is still listed: autowrap cannot
  be turned off, as `docs/LIMITATIONS.md` now says.
- `Screen::row_wrapped` and `docs/LIMITATIONS.md` say that a wide character
  which moved to the next row because it did not fit in an empty last
  column is not recorded as a wrap, so `logical_text()` splits the line
  there (#585).
- Dropping a `Terminal` no longer holds the process-wide PTY lock while
  the child stops (#589). It sent SIGHUP and polled in portable-pty's fixed
  50 ms steps under the lock, so a drop took 50 ms (200 ms when the child
  ignores SIGHUP), and every spawn in the test binary waited it out. The
  child is now stopped first, polled from 1 ms, and the lock is taken only
  to close the descriptors: measured, 1 ms per drop and no wait for a
  concurrent spawn. The responder threads' copies of the master now close
  under the lock too.
- `Error::Write` at the deadline says what happens to the bytes (#590): the
  write is not withdrawn, the rest of it reaches the application if it
  reads again, and later input queues behind it. The message and the docs
  said the write "gave up", so a retry typed its input twice.
- A query's reply is queued before the screen the query is drawn on can be
  seen (#591). A test that waited for that screen and typed could have its
  keystroke reach the application ahead of the reply: 11 runs in 9,600 at
  32 threads, and none since.
- On Unix, a program named with a directory part, such as
  `target/debug/app`, is found from the working directory, as
  `std::process::Command` finds it (#592). Only `PATH` was searched, so the
  spawn failed with "No viable candidates found in PATH", or under
  `env_clear()` could not resolve `PATH` at all. `PATH` is still searched
  after.
- On Windows, a reaped child is the terminal closing 500 ms after the reap,
  however short the waits that follow (#593). Each wait restarted that
  grace, so waits shorter than it never saw EOF, and a send to the dead
  child was not refused.
- `termlens inspect` no longer leaves screens in `TERMLENS_ARTIFACT_DIR`
  for a run that ended normally (#596). It takes the library's `Eof` and
  `Timeout` as outcomes — a program that exits, one still running at the
  deadline — and the library records every error that carries a screen, so
  `inspect true` wrote a failure screen the report action then listed among
  the failing tests. The program under inspection still gets the variable
  when it inherits the environment. The library's documentation of the
  variable now says an expected error is recorded too.
- `termlens` no longer panics with exit code 101 (#594). A closed or full
  stderr (`2>&1 | true`, `2>/dev/full`) made every diagnostic and the
  `inspect` trailer panic; the write is now checked, and a trailer that cannot
  be written is exit 2. Arguments are read with `args_os`, so one that is not
  UTF-8 no longer panics: termlens's own options and operands are refused with
  exit 2, and the program `inspect` runs gets its arguments untouched. A
  `--timeout` too large to add to the clock is refused by name instead of
  panicking after the spawn, and `render --out ""` says `--out needs a PATH
  argument` as `--out=` already did (#451). The `inspect` example mirrors all
  of it, `--help` under `| true` included.
- `Screen::parse` and the JSON reader refuse a saved screen whose declared
  size is past the 1000-per-axis limit a terminal has (#583), with an
  `Error::Parse` that names it. The grid was allocated from the header before
  any line was read, so a 31-byte file declaring `65535x65535` made `termlens
  render` try to allocate 206 GB and abort. No termlens ever wrote a screen
  that large.
- A coloured `termlens diff` no longer takes time quadratic in the number of
  changed cells (#595). Painting checked each cell against the whole list of
  changed cells, so a full-screen change on a large terminal took seconds
  (8 s at 80,000 cells). The changed cells are now collected once.
- `Screen::to_svg` draws an underlined or struck-through run of blanks, such
  as an empty form field, with its line (#586); it trimmed the run to nothing
  and dropped it. The trailing blanks of any underlined or struck-through run
  are now drawn with the line too, as in `to_html`. `to_svg` and `to_html`
  also write a character XML 1.0 forbids, a C0 control other than tab, LF and
  CR or U+FFFE/U+FFFF, as U+FFFD, so a window title holding `\x01` or a cell
  holding U+FFFF no longer makes an SVG no parser opens.
- A terminal declared to speak kitty or sixel graphics (`graphics()`)
  moves the cursor past an image it places, as that terminal does (#588):
  kitty to the placement's last row, one column past its right edge,
  wrapping and scrolling as kitty does, unless `C=1`, `U=1` or `P=` says
  otherwise; xterm's sixel, given a `cell_size()`, to the image's last text
  row. The cursor stayed where the image began, so text an application
  wrote after an image overwrote it, and `docs/DESIGN.md` claimed neither
  protocol moves the cursor. The default, `Graphics::None`, still moves
  nothing: a terminal without the protocol ignores the escape. A kitty
  transmission that names no action is now reported as `a=t`, transmit
  only, the protocol's default; it was reported as an image placed.
- A chunked kitty upload (`m=1`) is no longer completed by an escape that
  cannot continue it (#587). A sixel sent mid-upload was built on top of
  it: one payload, a sixel carrying the kitty `s=`, `c=`/`r=`, `t=` and
  `i=`, that decoded to a transparent 4x6 instead of the red it painted. A
  delete (`a=d`) was taken as the upload's last chunk, so `kitty()` counted
  an image and `deletes()` missed the teardown; any other APC was taken as
  a chunk too, and after `RIS` the next transmission completed the upload.
  Only a kitty escape continues an upload now: a delete aborts it, as the
  protocol requires, and is counted, and a sixel or `RIS` abandons it. An
  abandoned upload is no image, and its bytes still count in `bytes()`.
- `Screen::find`, `find_all`, `locate`, `mask_matching` and, with `regex`,
  `matches`, `find_match`, `find_all_matches` and `mask_matches` no longer
  take time quadratic in the size of the screen (#584), and neither does
  `contains` once the first non-ASCII cell comes late. Every row a search
  visited re-read the whole grid to ask whether it was ASCII, so one `find`
  on 1000x1000 took 3 s in a release build where `contains` took 6 ms; it
  now takes 5 ms. A `wait_until` calling `find`, and `wait_until_matches`,
  paid that on every wake-up.
- The JSON reader refuses a cell no termlens could have written (#582). A
  saved screen whose cell held an escape sequence loaded, and `termlens
  render --text`, `--ansi` and `diff` then wrote it to the terminal: an OSC
  set the window title and `ESC [2J` cleared the screen. Refused now, in
  the grid and the styled history, naming the cell: a control character
  (C0, DEL or C1, as `Screen::parse` refuses it), printable ASCII after a
  cell's first character, an empty cell marked wide or an ASCII one with
  no U+FE0F after it, and a wide character's second column that holds text
  or follows none; and a screen of no columns or rows. A tracking-mode set
  keeps only its four mode bits, so `MouseModes::len` and `iter` agree. No
  check refuses a file a termlens wrote: a keycap such as `1️⃣`, a cell
  whose width only this build's width tables dispute, and a wide character
  that vt100 0.16 left in the last column after a resize all still read.
- The `report` action writes its summary when the workspace holds a
  directory `find` cannot read, such as a root-owned cache or a `chmod 000`
  test fixture (#597). The step used to stop there with exit 1 before
  writing anything. The CI snippets in the README, the action's README and
  the skill now set `INSTA_UPDATE: new` beside `TERMLENS_ARTIFACT_DIR`:
  insta's default writes no `.snap.new` when `CI` is set, so on GitHub
  Actions a failing snapshot left the action nothing to show. Inline
  snapshots are not rendered, and the action's README and its "nothing
  found" summary now say so.
- The README's resize recipe for ratatui users waits with `wait_until`
  instead of `wait_frame` (#600). `wait_frame` waits for DEC 2026
  synchronized updates, which stock ratatui does not emit, so the recipe
  timed out for exactly the readers it addressed. The torn-frame row now
  says it applies to an application that does emit them.

## [0.11.6] - 2026-10-14

### Fixed

- On Unix, a program that exists but cannot be executed now fails
  `TerminalBuilder::spawn` with an `Error::Spawn` that says why, and
  `termlens inspect` exits 2 with that message (#563). Typical causes are a
  missing `#!` interpreter, an interpreter that is not a program, a missing
  dynamic loader, and an argument list over the kernel's limit. The message
  names the interpreter, with any `\r` that CRLF line endings left on it
  shown escaped. `spawn` used to return `Ok` with a child already killed by
  SIGABRT (`fatal runtime error: assertion failed:
  output.write(&bytes).is_ok()`), which inspect showed as `exited: killed
  by signal: Aborted`. portable-pty closed the pipe std reports a failed
  exec through, so on Unix termlens now starts the child itself. Program
  resolution, the environment, the session and the signals are unchanged,
  and the child still inherits no descriptor besides its terminal. A
  working directory the child cannot enter is now named in the error. A
  few rare setups are still left to portable-pty, as before, and
  `docs/DESIGN.md` lists them.
- The second writer termlens opens on the PTY master is close-on-exec. A
  process the test started while a terminal was alive inherited it before,
  which kept the master open in a process unrelated to the terminal.
- With `TERM` set twice through `.env`, XTGETTCAP's `TN` reply reports the
  later value, the one the child gets. It reported the first, so an
  application could get two answers to "which terminal is this?".

## [0.11.5] - 2026-10-07

### Changed

- The documentation was reviewed against the code, and each correction was
  checked by reading the code or running it:
  - `README.md` and the skill recommend `cargo install termlens-cli
    --locked`, the dependency set a release is tested with (#552), and
    `AGENTS.md`'s layout lists the `termlens-cli` crate (#553).
  - The skill's rule 9 gives the true reason to return
    `termlens::Result`: a failing test prints the error's `Debug` form,
    screen included, as `unwrap()` would. §6 now reads that form as well
    as `Display`, and its unanswered-probe row links to
    `docs/LIMITATIONS.md` (#559). Rule 10, §6 and the mask row no longer
    say that `format!("{:?}")` equals `Display`, that every error carries
    a screen, or that `mask_matching` matches across a soft wrap (#562).
  - The rustdoc gains runnable examples for `Screen::mask_matching` (#551)
    and `ScreenDiff::changed_rows` and `style_changes` (#560). On docs.rs,
    `Unsupported` no longer shows `Clipboard`'s summary, and `Clipboard`
    has one of its own (#562).
  - `docs/DESIGN.md`, `CONTRIBUTING.md`, `docs/RELEASING.md`,
    `docs/LIMITATIONS.md` and `SECURITY.md` now match the code. They cover
    the two translated character sets and `DECSC` saving the charset state,
    the `SHELL=/bin/sh` pin under `env_clear`, the `tools/` directory, and
    the release checklist's two ungated copies of the version (#558). They
    also cover the unbounded writer queue, which `CSI … t` reports are
    answered, and Dependabot's carve-out from the bot-identity rule (#562).

### Fixed

- A relative `TerminalBuilder::current_dir`, and so `termlens inspect --cwd
  ./dir`, runs a relative program path such as `./myapp` inside that
  directory. The directory was applied twice — the program was looked up
  as `dir/./myapp` from inside `dir` — and the child died of a Rust runtime
  abort it could not report (`fatal runtime error: assertion failed:
  output.write(&bytes).is_ok()`), which inspect showed as `exited: killed
  by signal: Aborted`. A relative directory is now taken from the test
  process's own, as `std::process::Command` does. An absolute directory,
  or a bare program name found on `PATH`, was never affected.
- `termlens inspect --help` and `examples/inspect.rs --help` describe the
  wait and the environment as they are: the silence window starts only
  once the program has drawn something; the child also gets
  `TERM=xterm-256color` and `SHELL=/bin/sh`; and `--inherit-env` still
  replaces the caller's `TERM` unless `--env TERM=…` sets it. `--cwd`'s
  argument is called `DIR` in the help and in its diagnostic, beside a
  paragraph about the `PATH` variable, and the help says a relative program
  path is found inside it. The CLI README's `--cwd` example ran a program
  from the wrong directory and is corrected.

## [0.11.4] - 2026-09-27

### Changed

- The published `termlens-cli` no longer ships its tests (#519), as the
  library stopped shipping its own in 0.11.2 (#385). Its corpus test read
  `../termlens/tests/compat`, a directory outside the package, so `cargo
  test` on the download failed for everyone; the rest drove a binary built
  from the workspace. `src/` and the README are unchanged. A new gate,
  `check-package-contents.sh`, fails CI if either crate ships `tests/` again.
- The rustdoc gains runnable examples for `Key::encode` (#511) and
  `Screen::cell`, whose coordinates are row first, the opposite of
  `Screen::size` (#512), and an `# Errors` section on `Screen::parse`
  (#510). Ten doctests stopped discarding the `Result` of the `send` that
  ends them (#513).
- `SECURITY.md` counts the three `unsafe` blocks there are,
  `File::from_raw_fd` included, and says the lint enforces each block's
  `#[allow]` rather than the count (#520).
- `docs/DESIGN.md` names all seven `_for` wait twins (#507), says what
  `DECSTR` resets instead of "not modelled at all", and counts
  `visual_bells` among four cumulative counters (#508). CONTRIBUTING lists
  every job `required-green` needs (#509), and `tools/preflight.sh -h`
  prints its usage instead of refusing the flag as misuse (#518).

### Fixed

- `termlens diff --help` and `termlens render --help` say what exit code 2
  means, as the top-level help does: bad arguments, or a file that is
  missing or not a saved screen, and for `render` an `--out` path that
  cannot be written. `diff --help` said only "a file could not be read",
  and `render --help` stated no exit codes at all (#514).
- Every `--help` — `termlens inspect`, `diff`, `render` and
  `examples/inspect.rs` — names the `--flag=value` spelling their parsers
  have accepted since 0.11.2 (#515).
- On Windows, `termlens inspect` and `examples/inspect.rs` give a program
  2 s after the wait ends to report its exit, up from 500 ms (#501).
  ConPTY never reports the terminal closing, so a program that has just
  exited ends the wait by the silence window instead, and a shell that took
  more than 800 ms from its last byte to its exit status was reported
  `still running (killed on exit)`. A program that is still running, as a
  TUI is, now waits the extra 1.5 s before it is killed. Nothing changes
  on Unix.

## [0.11.3] - 2026-09-23

### Changed

- `termlens render` refuses a second format flag or a second `--out`,
  naming the conflict, printing its usage and exiting 2, instead of
  silently keeping the last one (#450). `render --svg --html screen.snap`
  asked for an SVG and got HTML at exit 0; `--out first.txt --out
  second.txt` wrote only `second.txt` and said nothing. This is #364's
  defect in the other argument position, refused for its reason: in a
  script the two usually come from two variables, and the loser is the one
  somebody meant. A repeat of the *same* flag is refused too. Both
  spellings of `--out` count, a refused render creates no file, and one
  format with one `--out` behaves exactly as before. Neither form was ever
  documented — the usage has always read `(--svg | --html | …) [--out
  PATH]` — but a script that passed two saw exit 0 and now sees 2.

- The 1.0 readiness criteria are a section of `docs/STABILITY.md` — "The
  1.0 readiness criteria", the seven of #335 verbatim — instead of an issue
  (#472). #335 closed on 2026-09-16 while the candidate statement in the
  README, this file and STABILITY.md, and three places in
  `docs/RELEASING.md`, still cited it as the live record; all of them now
  link the section, which is where a criterion is recorded as met.

- `skills/termlens/SKILL.md`'s reference tables: `locate` has one row
  instead of two that disagreed, with its accessors and why there is no
  `row()` (#459); `Screen::visual_bells()` and `Terminal::frame_timings()`
  have rows (#460); `.record_budget(cells)` states its unit and its default,
  2,000,000 cells (#476). §9b names every `render` format, not only SVG.

- CONTRIBUTING §3 states the rule the skill gives agents first — no `sleep`
  as a wait — and names the suite's two sleeps as its exceptions, each with
  a comment where it sits saying why (#474).

- `docs/LIMITATIONS.md` names one more Unix-only assertion: the tab-stop
  extension a `resize` performs. ConPTY applies `ResizePseudoConsole` on its
  own thread, so a program's output written right after a resize can be laid
  out at the old width; the stress run for this release caught the test that
  pins the rule doing exactly that, once in 300 Windows iterations. On
  Windows, wait for the program's own repaint after `resize()` before
  asserting on layout. `resize` itself is unchanged and still claimed there.

### Fixed

- `termlens inspect --help` documents `--`, the end-of-options marker it
  has always accepted (#453). It changes the outcome in exactly one case,
  a program whose name begins with `-`, which is the one case where a user
  could not discover it: the help they were pointed at did not have it.
  `examples/inspect.rs` has documented it since 0.9.0; the command now
  says the same thing, and a test tells a flag-shaped program name from an
  option by which failure comes back.

- `examples/inspect.rs --help` says what `--ansi` does, in the command's
  words (#473). The two usage texts were each missing a line the other
  had.

- `termlens-cli`'s crates.io description names every format `render`
  writes — SVG, HTML, ANSI, the text format and JSON — instead of the
  three that are not byte-promised (#458). The two it left out, `--text`
  and `--json`, are the durable ones another program can parse. The module
  documentation says the same.

- `termlens --verbose` and `termlens -v` report an unknown option, the same
  word every subcommand uses for a `-`-prefixed token, instead of an unknown
  command (#475). The exit is still 2 and the hint is still `--help`.
  `termlens nonesuch` is unchanged, and so is a bare `termlens -`: every
  subcommand reads `-` as standard input, not as an option.

- `termlens render --out -` writes to stdout, the same stream every other
  `-` operand already is, instead of creating a file named `-` (#469).
  Both spellings (`--out -` and `--out=-`) do; a file named `-` is still
  `./-`. A failing render still creates nothing (#313).

- `termlens inspect --ansi > file` writes a saved screen — the text format
  with its `styles:` block — instead of raw ANSI escapes that `diff` and
  `render` refused as a control character (#478). On a terminal `--ansi`
  still paints. `examples/inspect.rs` mirrors the command, so it moves
  with it.

- `termlens inspect > file` writes the `with_styles` rendering, so a
  colour-only change is a difference `diff` names, instead of the plain
  text that made bold red and bold green compare as the same picture
  (#454). `render --text` already wrote the block; the two text
  renderings now agree. At a terminal `inspect` prints exactly what it
  printed before — the block is what a *saved* screen needs, not what a
  person reading one does, and `is_terminal` tells the two apart. A golden
  an earlier `inspect` saved has no block, so `diff` against a new one names
  every styled cell as changed: save it again once, with this release.

- `termlens diff --color` with no WHEN after it says `--color needs a WHEN
  argument`, the diagnostic every other flag's missing value gets, instead of
  printing the raw `Some("…")`/`None` and quietly eating the operand that
  followed the flag; a WHEN that is none of the three words is named quoted
  and alone, in both spellings of the flag (#452).

- `termlens inspect` ends its wait on whichever comes first — the program
  exits, or its output has been silent for `--idle` — instead of waiting
  the whole `--timeout` and only then consulting `--idle` (#374). A TUI
  that never exits paid the full deadline on every run, however complete
  the screen already was: 6.07s for a screen done in 1ms in the issue's
  reproduction, 0.76s now. The exit codes are unchanged and the wait is
  still bounded by `--timeout`. A child that outlives the wait now has two
  trailers rather than one, because the wait can end two ways and only one
  of them is the deadline: `--- still running (killed on exit) ---` when
  the silence window or an EOF ended it, and the existing
  `--- still running at the deadline (killed on exit) ---` when the
  deadline did. Both are stripped from a saved screen, as is the single
  form every release up to 0.11.2 wrote. `examples/inspect.rs` mirrors the
  command, so it moves with it. A test that matched `still running at the
  deadline` against a TUI that goes quiet now sees the first form; match
  `still running`, which both carry.

  The silence window starts at the program's **first output**, not at its
  spawn. As first written it started at the spawn, so a program slower than
  `--idle` to print anything — a cold `sh` under ConPTY, a JVM, anything
  that works before it paints — came back as a blank screen at exit 0,
  killed as still running: `sh -c 'sleep 1; echo late'` showed nothing,
  where 0.11.2 showed `late`. That was caught before release, by the
  Windows leg, where ConPTY makes `sh` slow enough to trip it. A program
  that never paints and never exits still ends at `--timeout`, as it did in
  0.11.2, and one that exits without painting (`inspect true`) is still
  instant.

- `termlens render --out=` with nothing after the `=` says `--out needs a
  PATH argument`, the diagnostic the spelled-out `--out` already gave,
  instead of passing the empty path to the filesystem and reporting
  `termlens: : No such file or directory` — a message naming neither the
  flag nor the file (#451). An unset variable is how the empty value
  usually arrives, and `--out=` was the only `=`-spelled flag that did not
  name itself when handed one.

## [0.11.2] - 2026-09-17

### Added

- `termlens render --json` writes the screen as the format-1 JSON document
  of `docs/STABILITY.md`, pretty-printed and newline-terminated like the
  corpus files (#373). `render` and `diff` read that document from the
  start and nothing produced one, so converting text to JSON took a Rust
  program; now the two promised saved-screen formats are interchangeable
  through the CLI, in both directions.

- `termlens inspect` accepts the `--flag=value` spelling of `--size`,
  `--timeout`, `--idle`, `--cwd` and `--env`, the form `diff --color=`
  and `render --out=` already took (#366). `--env=A=b` splits on the first
  `=` only, so `A` is set to `b`, and a bad value keeps the diagnostic
  naming the flag the user typed.

### Changed

- The published crate no longer ships the integration suite (#385). 86 of
  its 109 files were tests that cannot run from the tarball at all: they
  spawn fixture binaries built from workspace siblings a package cannot
  carry, so inside the unpacked crate that build fails outright. The
  frozen `tests/compat/` corpus went with them — it is release
  engineering evidence about this repository, not material a consumer can
  use. `src/`, `examples/inspect.rs` and the README are unchanged, and
  the doctests still run.

- `termlens render` refuses anything but one file operand, printing its
  usage and exiting 2, instead of silently rendering the last one (#364).
  With `--out` the wrong screen was written and nothing printed to reveal
  it, and a stale path left on the line after an edit went unseen. Two
  operands were never a documented form — the usage has always said `<a>`
  — but a script that passed them saw exit 0 and now sees 2.

### Fixed

- The `inspect` example now keeps `termlens inspect`'s promised contract.
  It exits 2 when inspect itself cannot run, instead of 1; the
  `--- exited: … ---` trailer goes to stderr, instead of trailing the
  screen on stdout, so `inspect … > file` saves a screen `termlens diff`
  and `termlens render` read back (#340); and `--version` prints the CLI's
  one `termlens <version>` line, instead of `inspect (termlens …)`. It
  also takes `--cwd PATH` like the command it mirrors (#312). (#372)
- An SGR the attribute shadow keeps nothing from — `ESC[31m`, `ESC[7m`,
  `ESC[38;5;1m` — is rewritten to `ESC[39m` instead of the empty string.
  The ESC introducing the sequence also terminates an unterminated OSC or
  aborts a half-written CSI in the primary stream, and deleting it from the
  shadow's stream let that parser swallow the next printable character: a
  debug build panicked on the divergence, and a release build read blink,
  conceal or strikethrough from the wrong cell (#390).

- A kitty `t=f`, `t=t` or `t=s` transmission is refused by `decode()`
  instead of having its body decoded as pixels (#402). The body of those
  three is a path or a shared-memory name, not image data, so a small
  declared size returned an `Ok` bitmap holding the ASCII of `/tmp`, and a
  larger one blamed a short payload. `kitty +kitten icat` uses temp-file
  and shared-memory transmission by default, so this was the common path
  for a real image, not a synthetic one. An unknown medium is refused for
  the same reason. `GraphicsPayload::transmission()` reports which one it
  was, as a new `GraphicsTransmission`; termlens still never opens the
  path or the mapping.

- A kitty transmission declaring a width or a height of zero is refused as
  malformed instead of decoding to an empty bitmap (#404). `s=` and `v=`
  are the pixel dimensions of a picture, so a zero contradicts the
  protocol; returning `Ok` of a 0x0 bitmap made `decode()?` succeed and
  the assertion after it silently see nothing. Sixel already declined
  this by falling back to the painted extent.

- `Screen::parse` rejects a control character in a grid row instead of
  folding it into the cell before it: `unicode_width` answers `None` for an
  `ESC`, a tab or a `DEL` and `Some(0)` for a combining mark, and the parser
  read both as zero width, so the raw byte survived into every rendering.
  An `ESC` from a snapshot made `render --svg` write a document `xmllint`
  refuses to open, and `to_ansi` clear the screen of the reader it was
  printed to; a combining mark still joins its cell as before (#376).

- `Screen::diff` frames a row of wide characters with `│` at the same
  display column on the text line and on the marker line. The row columns
  were padded with `{:<width$}`, which counts `char`s, so a CJK or emoji
  row pushed the text line's `│` right of the marker line's; both now pad
  by display width (#380).

- `Screen::unsupported()` preserves parameterless CSI sequences in their
  written
  form instead of inserting a synthetic `0` parameter (#394).

- `Screen::unsupported()` reports the xterm title-stack operations
  `CSI 22 t` and `CSI 23 t`, which were silently dropped (#393). The whole
  `CSI … t` family was exempt from the record on the grounds that the
  responder handles it, but the responder only answers the three size
  reports and names five more in a timeout; push and pop are honoured by
  nobody. A program that brackets its run with them left `Screen::title()`
  reporting the pushed-away title and `unsupported()` empty — the pairing
  the accessor exists to prevent.

- `Screen::unsupported()` reports the set forms of `OSC 4`, `OSC 10` and
  `OSC 11`, which were silently dropped (#392). Those numbers were exempt
  from the record outright, but only their `?` queries are handled —
  `10;?` and `11;?` are answered, `4;n;?` is named in a timeout — while
  the same codes also *set* a palette, foreground or background colour,
  and a set is honoured by nobody. An application that repainted its
  palette got the wrong colours with nothing saying so. The query forms
  still do not appear in the record, and `OSC 8` and `OSC 52` remain
  exempt in every form.

- `Screen::to_svg` and `Screen::to_html` render blink (`SGR 5`) instead of
  dropping it (#378). Every other `Style` attribute already reached all
  three renderings, so a blinking cell produced the very same SVG and HTML
  as a steady one — and blink is the attribute the shadow parser exists to
  recover, so the regression was invisible in exactly the artefact a
  reviewer looks at. The SVG gets an `<animate>` child on the blinking
  `<text>`; the HTML gets a `termlens-blink` keyframes rule in a `<style>`
  element inside the `<pre>`, written only when a run blinks, animating
  the glyph's colour so a dim blink keeps its dim and the background keeps
  painting.

- A cursor pending wrap at the right margin is reported on the last cell
  rather than one column past it (#401). vt100 parks it at `col == cols`;
  no real terminal reports a column its own width does not have, and the
  snapshot format refuses one — so a program that filled its last row made
  `termlens inspect` print a screen `render` and `diff` would not read. The
  cursor-position report and a graphics placement at the margin were off by
  the same column. Tab stops still read the raw column, so `HTS` at the
  margin is dropped rather than clamped onto the last cell.

- The JSON reader clamps a cursor one column past the right edge onto the
  last cell, instead of reading a column the grid does not have (#375).
  The column bound was `>` where the row bound beside it was `>=`, so
  `col == cols` passed validation, and `termlens render --text` turned a
  JSON file it had accepted into a text file its own parser then refused.
  That column is the pending-wrap position a screen carries after a write
  fills the last row, and every release up to 0.11.1 wrote it — so
  refusing the file, the first fix considered, would have made JSON those
  releases saved unreadable, which the format promise in
  `docs/STABILITY.md` forbids. Clamping reads it onto the cell #401 now
  reports it on; a cursor anywhere else off the grid is refused as before,
  and `tests/compat/0.11.1/pending-wrap.json`, written by the published
  0.11.1, holds every later reader to it.

- A hard reset (`ESC c`, RIS) no longer drops scrollback rows. The reset
  rebuilt the backend's screen and emptied its history while the
  high-water mark of rows already captured survived, so rows scrolling
  after it were compared against a stale mark and skipped — and which
  rows were lost depended on how the PTY chunked the writes (#391). Rows
  that scrolled before the reset are now taken before the reset reaches
  the screen, and the mark starts over afterwards.

- XTVERSION probes are named in unanswered-query timeout diagnostics (#403).

- The 222-coordinate ceiling applies only to the legacy mouse encoding
  (#395). `CSI ?1005h` exists precisely so a coordinate above 222 can be
  sent as a UTF-8 scalar, and termlens already encoded it correctly — the
  guard simply ran before the encoding was consulted. So a click on the
  right half of a wide terminal was refused against an application that
  had chosen 1005, and the refusal named an encoding the application had
  not selected.

- `Screen::logical_text()` keeps the blank rows above the first row with
  content, so on a screen with no wraps it is `Screen::text()` exactly —
  leading blanks and an all-blank screen included. A TUI that left its top
  row blank had every logical line shifted up, since trailing blank rows
  were kept and leading ones were not. (#377)

- A `Recorder` dropped without `stop()` stops collecting frames (#396). An
  early return, a `?` or a panic between `record()` and `stop()` left the
  reader thread cloning a whole grid into the recorder on every repaint,
  filling its 2M-cell budget — about 200 MB once measured — for the
  life of
  the terminal, while the test that paid for it was whichever one ran
  longest afterwards. Dropping a recorder now deregisters it exactly as
  `stop` does.

- `Terminal::resize` to the size the grid already has is a true no-op: no
  `TIOCSWINSZ`, no `SIGWINCH`, and the frame cursor stays where it was, so
  the `wait_frame` its rustdoc recommends still sees the frame the
  application last drew. The cursor used to advance although the
  application was never told, and the wait could only run out its
  deadline — the shape a parameterised layout test produces when its size
  list repeats one (#397).

- An asciicast export emits a v2 resize event whenever a frame's geometry
  differs from the one before it (#398). The header took its width and
  height from the first frame and nothing ever corrected them, so a
  recording spanning a `resize` replayed every later frame into a player
  told the terminal was still the original size — `asciinema play` and
  `agg` wrapped and clipped it. A responsive-layout bug is exactly the
  kind you attach a recording of, so it was the one recording that
  rendered wrong.

- The JSON `style` object writes its eight attribute booleans in SGR order,
  as DESIGN §3 specifies. `Style` declared `reverse` before `blink` — serde
  follows declaration order — so the emitted document put reverse (SGR 7)
  before blink (SGR 5) where the spec, the text format's `styles:` block
  and the ANSI rendering all put blink first. Serde reads by key, so every
  existing document still deserialises; only the emitted key order and the
  `Debug` order moved, and a test pins the order now (#381).
- `termlens diff --color always` prints the line saying a comparison of
  differently sized screens was partial (#365). `colored()` took exactly
  one header line and its prefix filter then dropped the overlap note,
  which starts with neither `…` nor `styles:` — so the note stood in a CI
  log and vanished at a terminal. The header is now passed through up to
  the first row, detected by the row shape, and a header line added later
  will survive the same way. Rows, the `…` line and the `styles:` lines
  render as before, and `no difference` still prints alone.

## [0.11.1] - 2026-09-16

### Added

- `Recording::duration()` — how long a recording spans, `Duration::ZERO`
  when it holds no frame (#307). The span runs from `Terminal::record` to
  the end of the last *complete* frame, not the program's lifetime; it is
  the `frames().last()` arithmetic every caller was writing by hand.

- The asciicast header carries `timestamp`, `duration` and `title` (#309).
  A `.cast` attached to a bug report or a CI artifact now has a date and a
  name in `asciinema` and in the web player, where before it had neither.
  The title is the command the terminal spawned; the timestamp is taken at
  export, and is omitted rather than written as `0` if the clock is set
  before the epoch.

- `Screen::to_svg` gives the image an accessible name: `role="img"` on the
  root and a `<title>` first child reading `termlens screen, 80x24`, with
  the application's own `Screen::title` after it when one was set (#316).
  These files exist to be attached to a pull request, where an image with
  no accessible name is announced as nothing at all. The title is escaped
  with the same helper the text rows use.

- `termlens diff` and `termlens render` read `-` as standard input (#317).
  A saved screen most often arrives on a pipe, and `-` is the convention
  for that. Only one of `diff`'s two operands may be `-`; both is a
  one-line diagnostic and exit 2, since stdin is read once.

- `termlens render --out PATH` writes the rendering to a file instead of
  stdout, and creates nothing when the render fails (#313). A shell
  redirect cannot promise that: `> file.svg` truncates before termlens
  runs, so a failed render leaves an empty image behind.

- `termlens inspect --cwd PATH` runs the program in `PATH`, which
  `TerminalBuilder::current_dir` could already do and the command line
  could not (#312). A path that is not an existing directory is refused by
  name, in one line, with exit 2.

### Changed

- Every version heading in this file now links to its compare view, as
  [Keep a Changelog] specifies and this file's own header claimed (#319).
  `[Unreleased]` compares the newest tag to `HEAD`. Release notes are
  unaffected: `extract-changelog.sh` stops collecting at the definitions,
  so the notes for every published version are byte-identical to before.

- `docs/DESIGN.md` §3 now names `Screen::parse` and says what a round trip
  through the text format preserves and what it does not (#305). The spec
  had never mentioned its own reader.

- The `report` action writes each SVG and HTML rendering with `render
  --out` instead of a shell redirect, so a screen the CLI cannot read
  leaves no empty file in the uploaded artifact. Pin the action at the same
  tag as the CLI it installs (`report@v0.11.1`); the flag is new in 0.11.1.

### Fixed

- Four `queries.rs` tests, and the class they belong to, no longer put a
  sub-second deadline on the wait that also had to cover the spawn (#360).
  On a loaded Windows runner ConPTY holds a child through its startup
  handshake for longer than 500 ms, and the stress workflow saw them time
  out with an empty grid. Test-only; nothing a consumer installs changed.

## [0.11.0] - 2026-09-11

### Changed

- **Breaking:** `Screen::unsupported()` returns an [`Unsupported`] view
  instead of `&[Arc<str>]`, and `Screen::unsupported_overflow()` is
  removed — the view carries the count (#330). The one breaking change of
  the 0.11 stability candidate, and the last before 1.0.

  The old return type was the storage: `Arc<str>` is how the screen keeps
  the list cheap to clone, and exposing the slice locked that
  representation into the public API for good. The ergonomics showed it —
  consumers wrote `.iter().map(|q| &**q)` to get at plain strings, and
  "nothing was dropped" took two calls. The view is `Copy`, borrows the
  screen, and compares equal to an array or slice of `&str` when the
  retained shapes match in order *and* nothing overflowed, so a pin is one
  line: `assert_eq!(s.unsupported(), ["^[[59m"]);`.

  | 0.10 | 0.11 |
  | --- | --- |
  | `s.unsupported().is_empty()` | unchanged (and now also false when shapes overflowed) |
  | `s.unsupported().len()` | unchanged — the retained count, at most 32 |
  | `s.unsupported().iter().map(\|q\| &**q)` | `s.unsupported().iter()` |
  | `s.unsupported().iter().map(\|q\| q.to_string()).collect::<Vec<_>>()` | `s.unsupported().iter().map(str::to_owned).collect::<Vec<_>>()` |
  | `s.unsupported().iter().any(\|q\| &**q == "^[[5m")` | `s.unsupported().contains("^[[5m")` |
  | `&*s.unsupported()[0]` | `s.unsupported().iter().next()` |
  | `s.unsupported_overflow()` | `s.unsupported().overflow()` |
  | `assert!(s.unsupported().is_empty()); assert_eq!(s.unsupported_overflow(), 0);` | `assert_eq!(s.unsupported(), []);` or `assert!(s.unsupported().is_empty())` |

  `Debug` prints `["^[[59m"]`, or `["^[[20h", …] (+8 more)` when shapes
  overflowed. `UnsupportedIter` is the view's `IntoIterator` type.

  What the semver gate saw, forced to `patch` against 0.10.3, in all three
  feature views: `inherent_method_missing: Screen::unsupported_overflow`.
  The changed return type of `unsupported()` itself is *not* a lint
  `cargo-semver-checks` 0.50.0 has, which is worth knowing about the gate:
  it catches a removed or gated item, not a re-typed one; the in-tree tests
  and every consumer's compile do.

- **`docs/STABILITY.md` now states the contract the candidate freezes
  under** (#328), and every sentence of it names the job or test that
  checks it or says that nothing does. Promised: the documented public API
  of every termlens-owned item in every supported feature configuration
  (`semver` and `features` jobs), the snapshot text format and the
  versioned JSON (the compatibility corpus), the CLI's commands, flags,
  exit codes and input formats (`check-cli-contract.sh` against the tree
  and the published binary), the coordinate conventions, the platform list
  and the MSRV policy. Named as third-party boundaries, and nothing else
  delegated: the `insta` re-export and macro, the `regex::Regex` parameter
  type, the serde traits. Not promised: diagnostic prose, internal
  representation, the *timing* of the settle heuristics, the budgets'
  defaults, the renderers' exact bytes. The former "versioned with the
  feature's dependency" clause — which exempted termlens-owned items such
  as `Bitmap`, `find_match` and the JSON shape from termlens's own
  versioning — is gone. The README and this header carry the candidate
  statement in the same words, and
  `.github/scripts/check-candidate-statement.sh` fails when one drifts.

- **The release and contribution process for the candidate is written
  down** (#334). `docs/RELEASING.md`: what may break and how a break is
  declared (the `breaking` label, the pasted diagnostics, the
  `- **Breaking:**` bullet), release candidates as `v1.0.0-rc.N`
  pre-releases, the stress workflow on the exact commit to be tagged, the
  corpus directory frozen at each release, and the semver baseline moved
  after publish. `CONTRIBUTING.md` §1 lists every new gate and §7 says the
  API is frozen. The skill describes 0.11: the stability statement, the
  `Unsupported` view, `cursor_visible()`, the new accessors, and that
  `inspect`'s stdout is a saved screen.

### Added

- **A frozen saved-screen corpus** (#327). Nothing pinned that a file
  written by 0.10.1 still parses: the insta snapshots are re-recorded when
  output changes, so a change to the header, the `styles:` block or the
  JSON shape would have updated them and passed.
  `crates/termlens/tests/compat/0.10.1/` holds six shapes — plain text,
  every style token, a hidden cursor, wide and combining characters, a
  masked screen, and the style-blind text of a styled screen — each with
  its JSON twin, written by the **published** 0.10.1 through a registry
  dependency. A file there is never edited; a new version adds a
  directory. `tests/compat.rs` parses every text file and re-renders it
  byte for byte, reads every JSON twin as the same picture and
  re-serialises it to its own document, and the CLI suite renders each
  file with `termlens render --text`. Editing a corpus file was observed
  to fail the test.

- **The JSON a `Screen` serialises to carries `"format": 1`** (#329),
  first in the document. `termlens diff` and `termlens render` read that
  JSON back as a saved artifact, so it is a persisted format, not a wire
  between two copies of one version, and it now says which shape it is.
  A file written by 0.10 has no such field and reads as format 1, since
  that is what it is; a number this build does not know is refused with a
  message naming both numbers. The shape is specified in
  `docs/DESIGN.md` §3 beside the text format: field names, the cursor
  object, how a hidden cursor and wide/continuation cells are encoded,
  and that nothing a `Screen` holds is omitted.

- **`Screen::cursor_visible()`** (#331). The tuple `cursor()` returns is
  unchanged; the new accessor is for the assertion that reads
  `s.cursor().2` today and says nothing at the call site.

- **`termlens::ScreenWithStyles` is exported** (#332). `Screen::with_styles`
  returned it, but the type lived in a private module and was not in the
  crate's re-export list — reachable but unnameable, so it could not be
  stored in a field or returned from a helper. A doctest names it from a
  consumer.

- **`Location::is_on_screen()`, `is_in_history()` and `col()`** (#306),
  for the one-fact questions `Screen::locate` is asked most — "still
  visible?" and "what column?" — without a `match`. Deliberately no
  `row()`: a grid row and a history row are different things, and the
  rustdoc says so.

- **`ScreenDiff::changed_rows()` and `style_changes()`** (#308). The diff
  computed both and exposed neither, so a test that wanted "the highlight
  moved from row 1 to row 2 and nothing else changed" dedup'd `cells()` or
  matched a substring of the rendering. Both read fields already stored;
  the rendering is unchanged.

- **`Color` implements `Display`** (#315), producing exactly the `styles:`
  block token — `4` for an indexed colour, `#1e1e2e` for RGB, and the word
  `default` for [`Color::Default`], which the block never writes because a
  default-styled span is omitted. The block now uses it, so the two
  halves of the documented format — this and `Screen::parse` — sit
  together; every existing snapshot is unchanged.

- **A semver gate on every pull request, forced and per feature view**
  (#323). The only check was in `release.yml`, on the tag, and it let the
  version number decide how much to check: a `0.10 -> 0.11` bump is
  inferred as a major release and every check is skipped, so a public
  function removed in the same PR as the bump passed. And `--all-features`
  cannot see an item moved behind a feature — that view never loses the
  item — while Cargo calls exactly that a major change.

  `ci.yml` now runs `cargo-semver-checks` against the last published
  release with the release type forced to `patch`, three times: default
  features, only explicit features, all features. A deliberate break
  carries the `breaking` pull-request label and is recorded in this file as
  a `- **Breaking` bullet, which is what keeps `main` green after the merge
  where no label exists; either declaration switches the run to `major`
  (`minor` still fails a removed item on a 0.x crate — measured, and pinned).
  `tools/semver-gate-selftest/` holds three one-file model crates and a
  script that asserts the gate fails on a removed item and on a gated item,
  and passes the baseline against itself, so the gate was seen to fail
  before it was trusted to pass. The baseline is a literal in `ci.yml`,
  moved after each publish (`docs/RELEASING.md`).

- **The MSRV job compiles every feature configuration** (#325). It ran
  `--all-targets` under the default set only, so `decode`, `regex` and the
  library's `serde` code had never met Rust 1.85 in CI while the README
  advertised one MSRV for the crate. Both ends of the feature axis compile
  at the floor today, without a bump.

### Fixed

- **`termlens inspect … > file` saves a screen `diff` and `render` read**
  (#340). `inspect` was the only command that produced a screen and the
  only two that consumed one refused its output: the `--- exited: … ---`
  trailer went to stdout under the screen, so a redirect captured it and
  `render` exited 2 on line 26. Measured against the published 0.10.2; no
  flag suppressed it, and the workaround was a `sed` a user had to
  invent. The trailer now goes to **stderr** — a human at a terminal
  still sees both — and stdout carries the screen alone. The CLI also
  drops exactly those three trailer shapes when they are the last line of
  a file, so a screen saved by a 0.10 `inspect` reads too; a grid row
  that merely begins with `---` is content. `docs/DESIGN.md` §3 now says
  what a reader skips at each end of a file and that `Screen::parse`
  skips neither. `.github/scripts/check-cli-contract.sh` asserts the
  round trip against the published binary on every release; run against
  the published 0.10.3 it fails on exactly this.

- **The minimal library build is now actually tested** (#324). Cargo
  unifies features across every package in one invocation, and
  `termlens-cli` depends on the library with `features = ["serde"]`, so
  `cargo test --workspace --no-default-features` tested a library with
  `serde` on. The `features` job selects the library alone for each
  reduced configuration and asserts the isolation
  (`.github/scripts/check-feature-isolation.sh`). It was not hypothetical:
  `tests/record.rs` used `serde_json` unconditionally, and
  `cargo test -p termlens --no-default-features` did not build until this
  release added it as a dev-dependency.

## [0.10.3] - 2026-09-10

### Fixed

- **Every link on the crates.io page pointed at a 404** (#341). The root
  README is shipped as this crate's readme (`readme = "../../README.md"`),
  and crates.io rewrites a *relative* link against the crate's directory in
  the repository rather than the repository root — so `docs/DESIGN.md`
  became `…/blob/HEAD/crates/termlens/docs/DESIGN.md`, and all ten relative
  links on the 0.10.2 page were dead: the design, stability, limitations and
  backends documents, the skill, the changelog, contributing, security, both
  licences and the stress workflow.

  Nothing here could see it. The same file renders correctly on GitHub,
  where it really is at the root, so the bug existed only on the surface
  most new readers arrive at.

  The links are absolute now, and `.github/scripts/check-readme-links.sh`
  (in `ci.yml`) refuses a relative one — and separately checks that every
  absolute target still exists in the repository, offline, which catches a
  renamed file that a link checker asking GitHub would miss.

  Fixed for future releases only: crates.io renders each version's readme as
  published, so the 0.10.2 page and earlier stay as they are.

## [0.10.2] - 2026-09-10

### Added

- **The published CLI is installed and held to its documented contract**
  (#326). `install.yml` verified `cargo add termlens` and never
  `cargo install termlens-cli`, so #310 — `termlens inspect --version`
  exiting 2 — shipped in 0.10.0, shipped again in 0.10.1, and was found by a
  user of the published binary rather than by anything here.

  A `cli` job installs `termlens-cli` from crates.io on Linux and macOS —
  every run, never from a cache — and asserts every exit code
  `termlens --help` documents: `--version` in all four positions returning
  the same string, `inspect` printing a screen with its header and trailer,
  `render` in all four formats, and `diff` returning **0** for the same
  picture, **1** for a different one and **2** for input it cannot read.

  The assertions live in `.github/scripts/check-cli-contract.sh` and take
  the binary to exercise, so the same script runs against a path build. `ci.yml`
  does exactly that on every pull request: the published check is the net,
  the tree check is the fast feedback. Re-introducing #310 locally was
  observed to fail it.

### Fixed

- **`unsupported()` no longer names the four SGR parameters the attribute
  shadow implements** (#320). `5`/`25` (blink), `9`/`29` (strikethrough),
  and `6`/`8`/`28` with them are exactly what `emu/shadow.rs` exists to
  recover: vt100 drops them, the shadow parser puts the attribute on the
  cell, and the tracker then reported the *backend's* gap under an accessor
  documented as naming the emulator's.

  The consequence was the one the accessor was added to prevent, inverted: a
  screen said `Style::blink` was true and `unsupported()` said `^[[5m` had
  been dropped, at the same instant — so a reader checking the list before
  trusting a blink or masked-password assertion concluded a correct
  assertion was unreliable, and
  `assert!(screen.unsupported().is_empty())` could never pass for an
  application that uses either attribute.

  Found by `termlens-demo` driving a real ratatui application against the
  published 0.10.1, which is what the testing tier is for.

  **What still gets named.** An SGR with one parameter nobody models keeps
  the whole sequence: `^[[59m` (underline colour) alone, and `^[[5;59m`,
  where blink is recovered and `59` is not. Dropping a mixed sequence
  because part of it is implemented would hide a real gap.

  **The residue, measured rather than assumed.** `^[[1;5;31m` is still
  named although bold, red *and* blink all reach the cell — `1` and `31`
  are vt100's to implement, and this tracker knows what the shadow
  recovers, not what the backend does. Narrowing that needs vt100's own SGR
  surface enumerated, which is more than a patch should claim; a test
  records the behaviour so it is a documented edge rather than a surprise.

- **`termlens <subcommand> --version` is no longer an unknown option.**
  The flag was handled only in the top-level dispatch, so `termlens inspect
  --version` exited 2 while `-h`/`--help` worked in that position. All three
  subcommands now print the same version string as the top-level command. (#310)

## [0.10.1] - 2026-09-08

### Changed

- **The stress workflow runs on Windows too.** It hunted flakes on Linux
  and macOS only, which left the newest leg — required since 0.10 — as the
  one whose liveness is *synthesized* rather than observed: Unix reads the
  terminal-closed edge off the kernel (EOF on the master), while Windows
  manufactures it from a reaped child plus a drain grace, and polling with
  a grace window is the shape a one-in-N flake lives in. `fixtures`'
  in-test `cargo build -p` is the other, on the one filesystem that
  refuses to relink a running `.exe`. Same five `--test-threads` shards,
  different faults at the ends of the axis, and double the per-shard clock
  because a Windows iteration costs two to three times a Linux one. (#290)

### Fixed

- **An exported recording scrolled every frame up by one row.**
  `Screen::to_ansi` ends every row with a newline, the bottom one included
  — right for a file, wrong for a repaint: replayed, that last linefeed
  sits on the last row and scrolls the picture away, so `asciinema` showed
  a screen the test never saw. `Recording::to_asciicast` now drops exactly
  that newline. The regression test replays each exported event into a
  terminal of the recorded size and compares every row against the frame it
  came from, rather than checking the event's shape. (#295)

- **`Screen::parse` deleted grid rows that read like a styles block.** The
  split between grid and metadata was a search for a `styles:` marker, and
  a screen can *contain* that word: a snapshot of one came back blank. The
  header's row count now decides where the grid ends, which is unambiguous
  for anything `Display` wrote. The one input that cannot be read both ways
  — a hand-trimmed grid that also carries a styles block — resolves as
  content and says so in the rustdoc, because a wrong row of text shows up
  in a diff and a silently dropped one does not. (#296)

- **`Screen::parse` rejected a combining mark after a wide character** —
  its own format, for a cell the emulator stores correctly. A wide glyph
  advances two columns, so stepping one back lands on the continuation
  half, which holds no text; the mark now attaches to the leading cell that
  owns the glyph. (#297)

- **A hidden cursor made a snapshot differ from itself.** The text format
  records `cursor: hidden` without a position, so a parsed screen came back
  at `0,0` and `ScreenDiff::is_empty` compared the coordinates anyway —
  a difference with nothing visible behind it, on a screen state most TUIs
  are in. A hidden cursor draws nothing, so its position is no longer part
  of the picture, for `diff` and for `wait_stable` alike; visibility, and a
  visible cursor's position, still are. (#298)

- **`Screen::parse` panicked on a non-ASCII hex colour.** `fg=#a€bc` is six
  *bytes*, so the length check passed and slicing in pairs landed inside a
  character — an unwind out of the one function whose job is turning bad
  text into `Error::Parse`, and the CLI shares it. Every byte is now
  checked as an ASCII hex digit before any of them is read. (#299)

- **`mask_matching` left a needle that spans rows fully visible.** It is
  documented as matching "the way `find_all` matches", and `find_all`
  crosses row boundaries — but the mask ran its matcher one row at a time,
  where a newline can never appear. It reported the match and masked
  nothing, which is precisely the failure a mask exists to prevent.
  `find_all` and the masks now share one multi-row engine, so they cannot
  disagree about what matched. (#300)

- **A fixture announced it was ready before it could be resized.**
  `form-echo` (and the new `ratatui-app`) drew their first frame — the one
  a test synchronizes on — before the first `event::read()`, and crossterm
  registers its `SIGWINCH` listener on that call. A resize landing in the
  gap was lost for good, since SIGWINCH's default disposition is ignore,
  and `wait_frame` then ran out a full deadline against an application that
  had simply never heard. `resize-echo` already guarded against this; the
  other two now do the same. Found by the stress workflow on macOS at one
  thread. (#292)

- **A query test raced its own fixture's pause.**
  `a_query_the_app_moved_past_is_context_not_a_cause` spent one 400 ms
  budget on both of its waits — the one that must *succeed* and the one
  that must *expire* — while the fixture deliberately sleeps 200 ms before
  printing the marker the first one waits for. A spawn plus that pause on
  a loaded macOS runner at four threads exceeded the budget, and the test
  failed claiming the harness had blamed a probe it should not have. The
  short deadline now sits on the wait that must expire and nowhere else,
  the split `probe` already made. Found by the stress workflow's first run
  on the new three-OS matrix, at 1 in 5 iterations on that shard. (#290)

## [0.10.0] - 2026-09-08

### Added

- **Styled history, opt in: `TerminalBuilder::scrollback_styles(true)` and
  `Screen::scrollback_cell`.** A row lost every style the moment it scrolled
  off, so the masked-password assertion — the one v0.4 paid a second parser
  for — silently degraded to text the instant the screen filled. With the
  knob, the scrolled rows are retained as cells beside the text, the shadow
  parser keeps the same history and is read in lockstep so conceal, blink
  and strikethrough come along, and a snapshot still pays one refcount per
  retained row. Off by default, because the cost lands where a suite feels
  it — every read that scrolls captures cells, and a full history is re-read
  on each — and measured in the knob's rustdoc: about 90 ms against 40 ms
  for 20,000 lines. (#146)

- **`Screen::locate`**: where a needle is, on the grid or in history, as a
  `Location` that says which. The addressing half of the scrolled-off-text
  problem, honest about what history can promise: a history column is the
  row's display column as it was captured, not a grid coordinate, and does
  not survive a narrowing resize. (#147)

- **`Terminal::record()`.** Every complete frame from that moment on,
  timestamped, until `stop()`: `Recording::frames()` for asserting on the
  sequence of repaints an animation went through, and `write_asciicast()`
  for a file `asciinema` plays and `agg` turns into a GIF — each frame a full
  repaint through `to_ansi`. Bounded by `TerminalBuilder::record_budget`
  (cells; default about a thousand 80x24 frames), oldest frames dropped and
  the drop reported; refuses, with `wait_frame`'s diagnosis, an application
  that never emits synchronized updates, because a sampled recording is the
  torn-frame problem in a new hat. (#254)

- **`Screen::diff`.** Two screens that differed printed as two whole grids;
  `a.diff(&b)` renders only the rows that changed, side by side over a
  marker line under the changed columns, the size and cursor deltas, a count
  of unchanged rows and the style runs before → after. `is_empty()` and
  `cells()` for assertions; `assert!(a.diff(&b).is_empty(), "{}", a.diff(&b))`
  is the documented way to compare two screens outside insta. A `wait_frame`
  timeout now shows the diff from the frame it last returned to the live
  screen. Plain text, so CI logs stay readable. An erased cell and a
  written space in the same style are one blank, not a difference. (#246)

- **`docs/STABILITY.md`: what 1.0 means.** Not a feature list — three
  decisions written down with the measurement that decided each: Windows
  (screen assertions yes, frame assertions no; the ConPTY probe), the
  emulator backend (`vt100` stays and so does the shadow parser;
  `docs/BACKENDS.md` compares it with `alacritty_terminal`, which drops
  blink and brings an event loop, and `wezterm-term`, which is not on
  crates.io), and styled history (a knob, off by default, 90 ms against
  40 ms). Plus which public items the promise covers, which stay behind
  features, and which are heuristics. `docs/RELEASING.md` requires all
  three sections for a 1.0 tag. (#256, #150)

- **`termlens-cli`: the `termlens` command, and `Screen::parse`.** Two
  saved screens could be compared only by `cargo insta review`, on the
  machine that ran the tests. `cargo install termlens-cli` provides
  `termlens inspect` (the example grown a command: a program in a PTY, its
  screen printed, `--ansi` for colour), `termlens diff a b` (the cell diff
  of two saved screens — an insta `.snap` with or without its header, the
  block a wait error prints, a `TERMLENS_ARTIFACT_DIR` file, or the JSON
  the `serde` feature writes — coloured on a terminal, plain in a pipe,
  exit 1 when they differ) and `termlens render --svg|--html|--ansi|--text`.
  The genuinely new piece is in the library: `Screen::parse` reads the
  snapshot text format of DESIGN §3 back, `styles:` block included, so the
  format round-trips — `Screen::parse(&s.with_styles().to_string())`
  renders to the same text and diffs empty against `s`. A text that is not
  the format is `Error::Parse`, naming the line. The CLI's own tests drive
  it through a PTY with termlens. (#255)

- **`TERMLENS_ARTIFACT_DIR`, and the `report` action.** A failing wait's
  screen reached the CI log and stopped there. With the variable set, every
  error that carries a screen also writes it to that directory —
  `<test>-<n>.screen.json` with the `serde` feature, `.screen.txt` (the
  `with_styles` rendering) without — and
  `vyncint/termlens/.github/actions/report`, run with `if: failure()`,
  renders those files and every `.snap.new` (with the diff against its
  `.snap`) into the pull request's step summary, SVG and HTML uploaded as
  an artifact. Off when unset; documented on `Error`. This repository's
  own `test` job runs the action. (#251)

- **`fixtures/ratatui-app` and its fidelity test.** No fixture was a
  ratatui application, so the one check only a PTY harness can make for
  ratatui users was never made here. The fixture is a counter/list with
  every repaint in a DEC 2026 bracket, `j`/`k`/`q`, and a resize
  acknowledged on its status line; `fixtures/ratatui-app/tests/fidelity.rs`
  renders the same `draw` through the PTY and through `TestBackend` and
  diffs the two cell by cell — cells and styles, at two sizes with a resize
  between. The README's comparison section now lists what `TestBackend`
  structurally cannot see, each with the termlens assertion that does.
  ratatui 0.30 needs Rust 1.88, so the fixture carries its own
  `rust-version` and the MSRV check excludes it; the library's floor is
  unchanged. (#252)

- **`Screen::to_ansi`, `to_svg`, `to_html`.** Three renderings a person can
  see — paste the ANSI into a terminal and the failure is on screen in
  colour; the SVG is self-contained for a bug report or a README; the HTML
  is a `<pre>` of `<span style>`s for a step summary or a PR comment. Pure
  functions of the cells and styles, no dependency, a wide character one
  glyph over two columns. (#248)

- **A `serde` feature** (off by default): `Serialize`/`Deserialize` on
  `Screen`, `Cell`, `Style`, `Color`, `CursorShape`, `MouseMode`,
  `MouseModes`, `Link`, `Clipboard` and the graphics types. A `Screen` is
  rows of cells, so a JSON snapshot diffs by row; `Color` is a tagged enum
  (`{"indexed": 1}`, `{"rgb": [30, 30, 46]}`) so nothing needs a parser on
  the way back; deserializing re-checks that every row holds exactly `cols`
  cells. `insta::assert_json_snapshot!(t.screen())` works. (#247)

- **`Screen::find_all`.** Every occurrence of a needle in reading order,
  from the same scan `find` is the first element of — NFC-folded, trimmed
  per row, real columns across wide characters — so the two cannot drift.
  Non-overlapping, multi-row needles supported, a `Vec`; the reasons for each
  are in the rustdoc. "This warning appears exactly once" and "click the
  second item" are writable without opting out of normalisation. (#264)

- **A `regex` feature** (off by default): `Screen::matches`, `find_match`,
  `find_all_matches`, `mask_matches`, and `Terminal::wait_until_matches` /
  `_for`, which returns the screen it matched on. Matching is per row over
  the row's text as `contains` sees it, and the column reported is a cell
  column — the expect-style wait, pointed at a row of the rendered screen
  rather than at the byte stream. (#245)

- **Grid-aware masks: `Screen::mask_rect`, `mask_matching`, `mask_cells`.**
  Each returns a new `Screen` with cell *contents* replaced and the size,
  cursor, styles and wide-character structure kept, so a clock or a PID can
  be redacted without moving a column — which is what insta's text filters
  cannot do for a grid. A masked screen snapshots, `find`s and compares like
  any other, and its `styles:` block is unchanged, so a colour regression
  stays visible through the redaction. (#250)

- **`Screen::unsupported()`: the sequences the emulator did not implement,
  so a plausible-looking wrong grid can be told from a right one.** The
  backend reports every escape it cannot render and termlens installed the
  no-op callbacks and threw the list away. It is kept now — distinct shapes,
  first seen first, in the timeout messages' form (`^[[20h`), 32 kept and
  the rest counted in `unsupported_overflow()` — filtered to what *termlens*
  did not honour, since the character sets, tab stops, insert mode and every
  query the responder answers still reach the backend's callbacks. A request
  to resize the window is listed rather than obeyed; `visual_bells()` counts
  `ESC g` separately from `bells()`, since a flash is not a beep. (#266)

- **`Screen::row_wrapped()` and `Screen::logical_text()`.** A line long
  enough to wrap is two rows, and a needle spanning the wrap was found by
  nobody although a reader plainly saw it. The backend has always recorded
  which rows soft-wrapped and was never asked; each snapshot now carries the
  bit, and `logical_text()` joins wrapped rows back together so
  `logical_text().contains("brown fox jumps")` is true. `contains` and `find`
  are unchanged and document the trap beside the scrollback one. The two
  sentences that said history could not be reflowed *for lack of the
  record* now give the true reason, cost. (#265)

- **Windows.** The crate builds and the whole suite runs on `windows-latest`
  in CI, over ConPTY. Screen assertions work; the features ConPTY renders
  away — `wait_frame`, graphics, the responder's outbound claims, mouse
  modes, focus reporting, link ids — are documented as Unix-only in the
  README, with their tests marked so and the probe that measured them in
  `tests/conpty_probe.rs`. Two things a Windows user would have hit first
  are fixed on the way: `bin!` refused an absolute `C:\…` path as a bare
  program name, and a child that had exited was still "listening" — a
  pseudoconsole never reports EOF, so the reaped child now closes the
  terminal there. (#149)

- **A skill for AI coding agents.** `skills/termlens/SKILL.md` teaches an
  agent how to test a terminal program with termlens without the mistakes
  agents make on their own: no `sleep`, `snapshot_after` for whole-screen
  snapshots, the 2x2 geometry floor, `bin!` for hermetic spawns, the two
  coordinate orders, `wait_frame` only for applications that emit
  synchronized updates (stock ratatui does not), and four copy-paste recipes
  — a CLI snapshot, a ratatui navigation flow, overriding defaults, targeted
  cell and style assertions. Every Rust block in it is compiled against the
  crate in CI, and the README shows the one-line install for Claude Code.

### Changed

- **The `windows-latest` leg is a required check.** It ran non-required
  from #279 and held on every push to `main` since; a ConPTY surprise now
  blocks a merge, which is what claiming the platform in
  `docs/STABILITY.md` means. `windows.yml` stays as the on-demand report
  with the probe. (#280)

- **`assert_screen_snapshot!` earns its name.** It was `insta::assert_snapshot!`
  under another name. Given a `Terminal` it now settles the picture
  (`wait_stable(100ms)`, or `snapshot_after(pred)` with `after = pred`) and
  snapshots **with styles** by default; `styles = false` is text-only, the
  inline `@""` form still works, and a `Screen` argument still records the
  screen as it is. Built on `snapshot_after`/`wait_stable`, so it adds no
  waiting logic of its own; its rustdoc is now the home of the race rules.
  The README's first example uses it and drops the rule-2 paragraph it no
  longer needs. The macro uses `?`, so the test returns `Result` — which
  every test should. (#253)

- **`Screen::row_text` rejects an out-of-bounds row instead of returning an
  ambiguous empty string.** Callers with a potentially invalid index should
  bounds-check against `rows()` first, or use `cell(row, 0)` and treat `None`
  as absent. (#260)

- **`Terminal::drag` takes four column-first coordinate arguments instead of
  two unlabelled tuples.** This matches the other mouse methods and prevents a
  row-first `Screen::find` result from being passed through transposed. (#257)

- **`Style` is non-exhaustive so new terminal attributes can be added without
  another breaking change.** Downstream struct literals should migrate to
  `Style::default()` followed by assignments to relevant fields. (#259)

- **The `inspect` example clears the child environment by default.** It keeps
  `PATH` so bare program names work; `--env` adds selected values and
  `--inherit-env` restores the previous behavior. (#263)

### Fixed

- **Insert mode (`CSI 4 h`) is honoured.** `smir`/`rmir` are in the
  terminfo entry every child is handed, and ncurses uses the mode for
  `insch`; it was parsed and dropped, so an inserted character ate the rest
  of the line and a snapshot could bless the eaten tail. The flag lives in
  the sequence tracker beside the character sets; while it is set the
  emulator reserves room for each printable run with the `ICH` the backend
  does dispatch — in columns, so a wide character counts twice, and never
  past the right margin. `RIS` and `DECSTR` clear it, and
  `Screen::insert_mode()` reports an application that left it on. (#261)

- **Custom tab stops are honoured: `HTS`, `TBC`, `CHT` and `CBT` do what
  they say.** Stops were fixed at every eighth column — the backend's
  hardcoded value — and all four escapes reached a dispatch table with no
  entry for them and vanished, though `hts`, `tbc` and `cbt` are all in the
  terminfo entry termlens hands every child. An application that laid a
  table out by setting its own stops and tabbing between them drew every
  column in the wrong place, and did it *silently*: the characters were all
  present, so `contains` still passed and only a column assertion or a
  whole-screen snapshot could catch it. The stop set now lives in the
  sequence tracker beside the character sets, and the emulator rewrites each
  motion as a `CHA` the backend does dispatch. Plain `\t` is rewritten too,
  or the backend's eight and a custom stop would disagree the moment one was
  set. `RIS` and `DECSTR` restore the every-eighth default; a resize extends
  the set into its new columns with that same pattern and leaves the stops
  it already had alone. `CBT` is also what `Shift-Tab` sends, so an
  application echoing one now moves. (#262)

- **docs.rs labels APIs gated by the `decode` and `insta` features.** Optional
  items no longer appear to be available in every build. (#258)

## [0.9.0] - 2026-09-05

### Added

- **`Error::Emulator`: an emulator panic is a diagnosis, not a timeout.** The
  emulation runs on the reader thread, so a panic there propagated nowhere —
  the drain died, the screen froze, and every wait burned its full deadline
  reporting a predicate that could never come true. The reader now catches it,
  records it, and keeps draining (a stalled drain blocks the child writing
  into a full buffer); `wait_until`, `wait_frame` and `wait_idle` fail at once
  with the emulator's own message and the last screen taken before the
  failure. The emulator is never asked for a screen again — after a panic its
  state means nothing. `wait_exit` is deliberately unaffected: the child's
  exit status is still true. (#211)

- **`snapshot_after` and `wait_stable`: the whole-screen snapshot as one
  call, and a settle that output changing nothing cannot hold up.**
  `snapshot_after(pred)` waits for the predicate, then for the picture to
  hold still for 100ms, and returns that screen — DESIGN §2's three rules
  for race-free waits without having to remember them. `wait_stable(quiet)`
  is the settle on its own, and differs from `wait_idle` in what resets the
  clock: changes rather than bytes, so a bell, a cell rewritten with the
  glyph already in it or an answered query — output `wait_idle` can never
  see silence through — is invisible to it. Both have `_for` twins, refuse
  to settle inside an open synchronized update, count stillness that
  predates the call, and return the screen they settled on.
- **`termlens::bin!("myapp")` spawns one of your package's binaries under
  the harness defaults.** Every integration test of a binary opened with the
  same five lines — a fixed 80x24 grid, `env_clear()`, a five-second
  deadline, `spawn(env!("CARGO_BIN_EXE_myapp"))` — so the chain has a name.
  Builder calls follow the name and override any default:
  `termlens::bin!("myapp", size(120, 40), env("NO_COLOR", "1"))?`. A
  misspelled binary is a compile error naming the variable, not a spawn
  failure at run time.
- **`Screen::mouse_modes` reports every mouse tracking mode the application
  enabled, and `DECRQM` answers each one on its own evidence.** The backend
  collapses `?9`/`?1000`/`?1002`/`?1003` into the one protocol a terminal
  reports in — right for the input path, and unchanged there — so it could
  not say which members of the group an application asked for: crossterm's
  `EnableMouseCapture` sends three at once and only the last survived, a
  regression from any-motion to button-motion tracking (losing hover) was
  invisible, and a `DECRQM` probe for any member but the last had to be
  answered "not recognized". The sequence tracker now keeps the requested
  set; `mouse_mode()` still reports the protocol. (#151)
- **The fresh-install check verifies a `--no-default-features` consumer as
  well as a `decode` one.** `install.yml` is the only job that builds
  termlens from outside this workspace, and it did so in one shape — the
  one the fewest real consumers use: of the three in-house ones, two declare
  `default-features = false`. Its matrix now runs both shapes on Ubuntu and
  macOS, the registry check demands the `decode` feature only on the leg
  that asks for it, and the no-defaults leg fails if the consumer's tree
  still resolves `insta`. (#238)
- **The `inspect` example answers `--help`, and takes its deadline and
  silence window from flags.** `inspect --help` used to look for a program
  called `--help`, and both timings were hardcoded, so an application slower
  than five seconds to paint its first screen could not be inspected at all.
  `--timeout SECONDS` (default 5) and `--idle MILLIS` (default 300) now sit
  beside `--size`; `--help`/`-h` print one usage text to stdout and exit 0,
  a missing program prints the same text to stderr and exits 1, and
  `--version` names the termlens version the example was built from. An
  unknown option is refused rather than spawned. (#229, #236)

### Changed

- **The smallest terminal is 2x2, not 1x1.** One column panics the emulator on
  a double-width character, and one row panics it on a line that *wraps* — on
  the reader thread, in both profiles, where the panic propagates nowhere: the
  grid froze, every later wait ran to its deadline against a plausible-looking
  screen, and `cargo test` printed `test result: ok` over a suite that had
  stopped testing anything. `80x1` is an ordinary shape, not an exotic one.
  `spawn` and `resize` now refuse a dimension below 2 with `Error::Size`, the
  way they already refused 0 — #49's "no path can reach the emulator with a
  zero" was satisfied exactly one value too low. `2x8` and `2x2` render both
  trigger shapes correctly, so the floor is the smallest guard that closes
  them. (#211)

- **A child starts in the test process's working directory, not `$HOME`.**
  Without `current_dir` the PTY layer fell back to the home directory, so a
  relative `spawn()` path and a directory-sensitive program behaved unlike
  every other Rust process API — while `current_dir`'s rustdoc promised the
  test runner's directory all along. The default is now what
  `std::process::Command` does; `current_dir` still overrides it. A test that
  relied on the old fallback should say `.current_dir(std::env::home_dir())`
  explicitly. (#215)

### Fixed

- **G2/G3 designation and SS2/SS3 single shifts are modelled, so a
  one-character line-drawing shift draws `┌` rather than `l`.** `ESC * 0`
  / `ESC + 0` designate the DEC Special Graphics set into G2/G3, and
  `ESC N` (SS2) / `ESC O` (SS3) invoke that set for exactly one character
  before the locking shift resumes. The designation was already consumed;
  the shift did nothing, so a mixed line of text and box-drawing showed
  the letter. A pending single shift is consumed by the next character —
  including a multi-byte UTF-8 one — and does not survive `RIS`. Locking
  shifts remain G0/G1 only (`SO`/`SI`); `LS2`/`LS3` and `DECSC`/`DECRC` of
  charset state are still unmodelled. (#235)

- **`DECSC`/`DECRC` save and restore the character-set state.** Save,
  jump, draw the frame, restore is how a full-screen application draws a
  border, and the restore lost the designation, so the border after it
  rendered as `lqk` — the failure #204 fixed, arriving through a different
  door. `ESC 7` now saves G0–G3 and the locking shift alongside the cursor
  the backend already saved, `ESC 8` restores them, a restore with nothing
  saved returns to ASCII as xterm does, and `RIS` clears the slot so a
  restore cannot resurrect a designation from before the reset. (#232)
- **`DECSTR` (soft reset, `CSI ! p`) is modelled.** The polite reset a
  well-behaved TUI sends on startup and teardown parsed cleanly and did
  nothing, so text printed after it kept rendering in the character set the
  application had told the terminal to forget, while `RIS` got this right.
  It now returns the character sets and the `DECSC` slot to power-on, the
  cursor shape to the terminal's default, and turns off cursor-key mode,
  bracketed paste, every mouse tracking mode and encoding, and focus
  reporting; the cursor becomes visible and the alternate screen is left
  alone, as specified. Attributes, margins, origin and insert modes and the
  keypad are not replayed — nothing on `Screen` observes them — and the
  README says so. (#233)
- **The UK character set is translated: `ESC ( A` then `#` draws `£`.**
  The designation was parsed and then rendered as ASCII, so an application
  printing a price in the UK set showed `#42` on the grid, a test asserting
  `£42` failed against a correct application, and a snapshot that blessed
  `#42` kept passing. The set differs from ASCII in that one position, so
  that is the one byte translated; the alternate-ROM sets and the other
  national sets still read as ASCII, and the docs now say which sets are
  translated. (#234)
- **`find` no longer matches the blank padding past the end of a row.** Its
  single-row path searched the row padded out to the terminal width while
  `contains` searched the trimmed text, so `find("Total: ")` was `Some` on
  a screen whose row read `Total:` — against the invariant both rustdocs
  state, that a needle is found precisely when `contains` is true. Both now
  trim trailing whitespace per row first; the trim treats a drawn trailing
  U+00A0/U+3000 as padding too, and both rustdocs say so. (#212)
- **`env_clear()` no longer leaks the machine's login shell.** The PTY layer
  fills `SHELL` from the host when the variable is absent, so a child's
  supposedly hermetic environment differed between two machines with
  different shells. `SHELL=/bin/sh` is now pinned under `env_clear` the way
  `TERM` is, an explicit `.env("SHELL", …)` still wins, and a test asserts
  the whole environment rather than probing one name. (#221)
- **A bare program name under `env_clear()` is refused with the remedies.**
  Clearing the environment removes `PATH`, so `spawn("sh")` could not
  resolve and failed with the PTY layer's "Unable to resolve the PATH",
  which named neither the cause nor a way out. `spawn` now refuses it up
  front with an `Error::Spawn` that says `env_clear` removed `PATH` and
  offers both fixes: an absolute path, or `.env("PATH", …)`. (#222)
- **A byte that is not UTF-8 shows as U+FFFD instead of vanishing.** The
  backend drops both a byte it cannot decode and the U+FFFD its own parser
  substitutes for one, so a Latin-1 `é` in a file name left no trace on the
  grid and every column after it shifted left — a test asserting on the
  column of what followed passed against the wrong screen. Bytes are now
  decoded once on the reader thread: an invalid sequence becomes the
  replacement character a terminal shows (carried through the backend as a
  noncharacter it will draw, and restored in the snapshot), and a character
  split across two reads is carried rather than replaced. `wait_idle` treats
  a stream that stopped mid-character as not yet idle. (#217)
- **A highlight over CJK or emoji is one span again.** A wide character's
  continuation column carried no style, so `with_styles()` rendered a bar
  over `ab汉cd` as two spans with a hole and `cell(row, col).style()` on
  the second column reported `Default` — DESIGN §3 rule 5 and `find_by`'s
  rustdoc both promised the opposite. The snapshot now gives the
  continuation the leading cell's style, as a terminal paints it. (#218)

## [0.8.0] - 2026-08-29

### Added

- **DEC Special Graphics is translated, so an ncurses border reads as
  `┌───┐` rather than `lqqqk`.** `ESC ( 0` selects the line-drawing set —
  it is what `smacs`/`rmacs` are on an xterm terminfo, so it is how every
  ncurses application and plenty that are not draw their frames — and the
  bytes used to reach the grid untranslated. That put the crate's own
  promise in the wrong: a user sees a box, and a test asserting a border was
  right failed against an application that was correct, while a snapshot
  that had blessed `lqqqk` went on passing after the border broke. The
  `vt100` backend drops the designation entirely, so termlens tracks the
  G0/G1 designations (`ESC ( Ps` / `ESC ) Ps`) and the `SO`/`SI` locking
  shifts itself and hands both parsers the glyph a byte draws. Scope is
  stated rather than implied: only the DEC Special Graphics set is
  translated, other designations read as ASCII, G2/G3 and the single shifts
  are not modelled, and a hard reset (`RIS`) returns both sets to ASCII.

- **`Terminal::scroll_with`, with `Scroll::ctrl()` / `alt()` / `shift()`
  and a `ScrollChord` type.** `Ctrl`-wheel is zoom and `Shift`-wheel is
  horizontal scrolling in a large share of terminal applications, and
  neither could be sent: `scroll` took a bare direction, so the binding most
  likely to be wired to the wrong handler was the one with no coverage. The
  modifier bits ride on the wheel's button code exactly as they do on a
  click, and `scroll` is now the unmodified case of `scroll_with`, as
  `click` is of `click_with`. The wheel gets a chord type of its own rather
  than a wider `MouseChord`, so a wheel direction cannot be handed to
  `click_with`: a notch has no release, and the type keeps that from being a
  runtime surprise.

- **`Screen` implements `PartialEq` and `Eq`.** It was the only public
  value type without them, so "did anything change?" was written by
  comparing `to_string()` renderings — which is text only, and so passes
  two screens that differ in a highlight, a colour or a concealed field.
  Equality means *the same observation*: cells, cursor, size, and every
  piece of out-of-band state including the cumulative `repaints` and
  `bells` counters, so two visually identical snapshots either side of a
  bell compare unequal because they are different moments. The doc says
  which comparison to reach for when "looks the same" is what is meant.

- **A content wait that fails while rows have scrolled off says so.** The
  most-copied line in these docs, `wait_until(|s| s.contains(..))`, reads
  the visible grid, so text the application printed and then scrolled away
  in the same burst can never satisfy it — and the screen embedded in the
  timeout does not show the text either, so the failure read as "the app
  never printed it". `Error::Timeout` and `Error::Eof` from `wait_until`
  and `wait_frame` now say how many rows have scrolled off the top and
  point at `Screen::full_text`. The note is conditional, because the wait
  cannot know what an arbitrary closure was looking for; it is silent when
  nothing has scrolled. `contains` and `find` document where they stop.

### Changed

- **`resize` is refused once the child has released the terminal**, with
  the same `Error::Write` that `send` returns, naming the child and its exit
  status. It used to succeed, and the snapshot then reported a geometry no
  application ever rendered at with the dead child's last frame clipped
  underneath it — the one operation on a departed child that silently
  mutated observable state. The final screen stays readable at the size the
  child exited with. A size that cannot work is still `Error::Size`, checked
  first.

### Fixed

- **`Bitmap::colours` is linear in the pixel count, and its order is
  defined.** It counted distinct colours with a scan of the distinct set per
  pixel — O(pixels × colours), 9 ms for 96x96 and extrapolating to seconds
  for a screenshot, in a test suite, where a wait that takes seven seconds
  looks like a hang. It now counts in one pass. Ties, which the old
  implementation happened to order by first appearance through a stable
  sort, are now ordered that way on purpose and the doc says so: a test
  asserting on `colours()[0]` has one answer.

- **`wait_frame` after `resize` could miss the repaint that answered it.**
  `resize` sent the `SIGWINCH` first and took the frame cursor afterwards, so
  a fast application's acknowledging repaint could complete in that gap, be
  counted as a frame from *before* the resize, and never be offered — the
  wait then timed out reporting that the application had not repainted,
  while the live screen showed that it had. Found by the stress workflow at
  16 threads, once in 25 runs. The grid is now resized and the cursor taken
  before the signal goes out, under one lock, so a frame drawn in answer to
  the resize is always newer than the cursor and always lands in a grid of
  the new size.

- **`resize` documents the resize-then-type trap.** A keystroke that reaches
  a crossterm application in the same instant as the `SIGWINCH` can be lost:
  its event reader returns the `Resize` as soon as the poll reports the
  signal and abandons the input readiness delivered alongside, and the poll
  is edge-triggered, so the byte is not offered again until more input
  arrives. The stress workflow caught termlens's own suite doing exactly that
  — a resize followed at once by `Esc` hung the fixture about one run in
  forty. The test now waits for the application to acknowledge the resize,
  which is the advice the doc gives.

- **`resize` documents what happens to history.** Rows already in scrollback
  keep the width they were captured at and rows captured afterwards have the
  new width, so `full_text()` after a narrowing resize can hold both
  geometries. That was true before and said nowhere a caller would meet it;
  it is now a recorded decision on `resize` and `scrollback_text`, with the
  alternative — discarding history on resize — rejected in writing rather
  than by omission.

- **Doc comments on `TerminalBuilder::size`, `spawn` and `resize` name
  `Error::Size`** for a rejected size, not `Error::Input`. The links
  resolved, to the wrong variant, so following them gave a `match` arm that
  never fires — and `Error` is `#[non_exhaustive]`, so a wildcard elsewhere
  would have swallowed the mistake silently.

- **Colon-form SGR colours now reach cell styles.** `38:2::r:g:b`,
  `38:2:r:g:b`, and indexed foreground and background colours are normalized
  before the backend parses them, matching their semicolon-form equivalents.

- **Mouse `click` / `click_with` / `drag` / `scroll` refuse coordinates
  outside the current grid.** A real terminal cannot produce an off-window
  mouse event; sending one was the same class of mistake as clicking with
  no tracking enabled. The error names the position and the grid size at
  the time of the call (so a post-`resize` rejection is obvious). `drag`
  checks both endpoints only — the interpolated path cannot leave the
  rectangle they span. Separately, the SGR encoder no longer wraps or
  panics at `u16::MAX`: the 1-based `+ 1` is done in `u32`.

### Security

- **`SECURITY.md` no longer claims the crate has no `unsafe`.** It has two
  blocks, both FFI and both present since the features they serve landed:
  `dup(2)`, which opens the responder thread's writer on the PTY master, and
  `kill(2)` behind `Terminal::signal`. Neither touches memory the child can
  influence and the parsing path has none, which is the claim that matters;
  the policy now says exactly that rather than something stronger and
  false.

## [0.7.0] - 2026-08-27

### Added

- **`TerminalBuilder::envs` sets several child environment variables from an
  iterator of key-value pairs.** Values keep their iteration and builder-call
  order, and remain explicit when `env_clear` disables inherited variables.

- **`Screen::links` reports the `OSC 8` hyperlinks an application emitted.**
  A hyperlink changes no cell — its label renders exactly as unlinked text
  would — so the URL existed nowhere a test could reach, and an assertion
  that a TUI linked an issue, a file or a doc page **passed identically
  against an application that emitted no link at all, or linked the wrong
  target**. Captured rather than answered, on the same grounds as the
  `OSC 52` clipboard: the only evidence otherwise available is the
  application's own visible output, which proves the code path ran and
  nothing about where it points.

  Each span reports its `uri`, its `id` (spans sharing one are one logical
  link), the `label` it wrapped, and whether the application ever `closed`
  it — an unterminated link is a real defect, because in a real terminal
  every character written afterwards joins it. Two bounds keep the capture
  honest: the log holds the most recent 64 spans and evicts oldest-first, so
  a TUI that redraws its links every frame still reports the current
  frame's; and a label past the capture bound is reported as *unknown*
  rather than as a prefix, since a prefix of the wrong length is a wrong
  answer.

- **`Screen::cursor_shape` and `Screen::cursor_blink` report `DECSCUSR`.**
  A screen where the application asked for a bar and one where it never
  asked used to be the same `Screen`. The shape is load-bearing behaviour
  rather than decoration — a modal editor switches to a bar for insert and
  back to a block for normal, and "the mode indicator says INSERT" and "the
  terminal was actually put into insert" are different claims. It also makes
  the *restore* assertable, which is the half that ships broken: a program
  that changes the cursor and never changes it back leaves the user's
  terminal wrong after exit, the same class of defect `alternate_screen()`
  already catches.

  Shape and blink are one `DECSCUSR` parameter but two facts, so they are
  reported apart. `CursorShape::Default` — the application never sent the
  escape — is a third state and is reported as itself rather than folded
  into `Block`.

- **`Key::Insert`**, encoding `ESC [ 2 ~`, and chording like its
  neighbours (`Key::Insert.shift()` → `ESC [ 2 ; 2 ~`). It was the `2`
  missing from a navigation run that already had `3`, `5` and `6`, so an
  application binding Insert could not be tested without hand-writing the
  escape.

### Changed

- **`Key` and `Signal` are now `#[non_exhaustive]`.** This is breaking for
  downstream code that `match`es either without a wildcard arm; adding a
  `_ => …` fixes it, and equality and construction are unaffected.

  Worth doing now rather than later. Adding a variant to an exhaustive
  public enum is itself a breaking change, so every future key and every
  future signal would have cost a version of its own — `Key` has no F13+ and
  no keypad, and `Signal` carries seven of POSIX's thirty, missing
  `SIGWINCH` and `SIGCONT`, which are exactly what a terminal application
  reacts to. Both types are *constructed* far more often than matched
  (`t.send(Key::Enter)`, `t.signal(Signal::Int)`), so the cost falls almost
  entirely on the crate and not on its users. `#[non_exhaustive]` is
  breaking to add, which makes the cheapest moment the earliest one.

  `Color` is deliberately left exhaustive. Default, palette index and 24-bit
  RGB is the whole terminal colour model — there is no fourth variant
  waiting — and `Color` is the one enum here that downstream code really
  does match on.

### Security

- **A decoded image can no longer choose how much memory it allocates.**
  `GraphicsPayload::decode` trusted four sizes that the program under test
  writes: kitty's `s=`/`v=`, sixel's raster attributes, its `!n` repeat count
  and its `#n` colour-register index. A compressed kitty payload was also
  inflated with no output limit, and zlib reaches about 1000:1. Each turned a
  handful of bytes into a request for tens of gigabytes — `!4294967295~` is
  twelve bytes; a declared `65535x65535` is about twenty and asks for 17 GB
  before the pixel data is touched at all.

  Decoding is now bounded: no image above 4096x4096 (far beyond what a
  terminal can place, and 64 MiB of RGBA once built), sixel colour registers
  capped at 65536, and a compressed payload inflated only as far as its
  declared size needs. Refusals are a new `DecodeError::TooLarge` rather than
  a silent clamp — `DecodeError` is `#[non_exhaustive]`, so matching on it
  already required a wildcard.

  Present in every release before this one. It sits behind the off-by-default
  `decode` feature and is reached only when a test calls `decode()`, so a
  suite that merely counts images was never exposed. `SECURITY.md` now
  enumerates these bounds with the rest.

### Fixed

- **A hard reset (`RIS`, `ESC c`) returns the cursor shape to the terminal's
  default and closes any open `OSC 8` span.** `printf '\033c'` is one of the
  ways a program hands the terminal back on exit, so reporting the last
  `DECSCUSR` after one claimed a shape the terminal no longer held — and it
  did so in exactly the case `cursor_shape` exists to check. The window
  title, the clipboard, the bell count and the link *log* are deliberately
  left alone: the title is a window property `RIS` does not restore in
  xterm, and the rest are records of what the application emitted rather
  than state the terminal still holds.

- **The crate's doctests build with default features disabled.** The bundled
  snapshot macro example is compiled only when its `insta` feature exists,
  and CI now runs `cargo test --workspace --no-default-features` so this
  supported configuration cannot silently rot again.

## [0.6.1] - 2026-08-23

### Fixed

- **`spawn` no longer fails when the machine is briefly out of PTY devices.**
  On macOS a PTY is torn down with `revoke()` and its device recycled, and a
  suite asking for devices faster than the kernel returns them gets `ENXIO` —
  "Device not configured", which reads like a broken machine and is really a
  queue. `cargo test` runs one test per core by default, so this is what a
  sixteen-core Mac does with any suite of this shape; the failure was not
  exotic, it was Tuesday. `openpty` is now retried for about 1.6 seconds
  before giving up, **releasing the PTY lifecycle lock between attempts** —
  that lock is the one a teardown also takes, so waiting under it would have
  blocked the only work capable of freeing a device.

  Found by the stress workflow the first time it ran the suite at sixteen
  threads, on macOS; Linux had run the same suite twenty-five times over
  without noticing. `tests/concurrency.rs` now applies the same pressure on
  purpose — two dozen terminals at once, and eight rounds of open-and-recycle
  — so it is reproducible rather than a matter of which shard drew the short
  straw.

## [0.6.0] - 2026-08-21

What an application *drew*, as against how many bytes it spent drawing it.

Inline graphics were observable only as a count and a size: an image had
gone out, and it had been about so big. Three things were wrong with that,
and the first two were wrong rather than merely thin — the count was of
escapes, not of images, so the kitty protocol's own 4096-byte chunking
inflated it and a delete posed as a transmission.

### Added

- **`GraphicsSeen::payloads` — the transmissions themselves.** Each
  `GraphicsPayload` carries its protocol, action, format, compression,
  image id, the pixel size and cell extent the application declared, the
  bytes it cost, the chunks it took, and the data itself. Placement is the
  one fact that lives in the grid rather than in the payload, so `at()`
  reports the cursor position at the terminator — the image's top-left
  corner for both protocols. An application that lays out in characters and
  draws in pixels can now be held to keeping the two in step, which is a
  failure nothing on screen shows: a picture that slides out from under its
  own labels leaves every cell exactly as it was.
- **`GraphicsSeen::deletes`**, counting kitty `a=d` — images taken *off*
  the screen — apart from images transmitted.
- **The `decode` feature: `GraphicsPayload::decode` and `Bitmap`.** Kitty
  `f=24`/`f=32`, zlib'd or not, and the sixel data stream decode into
  pixels, so an assertion can be about the picture rather than about its
  size. Off by default: it is the one thing here needing a dependency of
  its own (zlib), and every other fact about a payload stays free. Refusals
  name their reason — `f=100` (PNG) is unsupported rather than guessed, a
  delete carries no image, and a payload past the capture bound says so
  instead of decoding a prefix of itself into a plausible wrong picture.
- **`TerminalBuilder::capture_graphics`**, the retention budget: 4 MiB by
  default, `0` to keep counts and drop every byte. Bounded like scrollback,
  and the counters stay exact whatever the bound.
- **The `image-echo` fixture**, which transmits a known image over kitty
  (compressed, plain, and chunked), over sixel, and with a delete after it.

### Fixed

- **A chunked kitty transmission is one image, not one per escape.** The
  protocol caps a payload at 4096 bytes and continues with `m=1`, so a
  4.9 KB chart counted as two images and the continuations — which carry no
  control block — counted as pictures nothing could be said about. The
  chunks are joined before anything is counted.
- **A kitty delete is no longer counted as an image transmitted.** `a=d`
  carries no picture. Every byte of it is still counted in `bytes()`: a
  delete is traffic.

### Changed

- **`GraphicsSeen` is `Clone` rather than `Copy`**, since it now carries the
  payload list. Existing code that reads a counter is unaffected; code that
  copied the value into two bindings needs a `clone`.

## [0.5.0] - 2026-08-20

What the harness could not observe, could not reach, and quietly got wrong.

Seventeen issues, every one verified against the published 0.4.2 before a
line was written — four by reproductions that contradicted the report, and
one of those by a reproduction that contradicted *me*. Three themes:
behaviour a test could not see at all (repaints, bells, images, focus),
applications that could not be driven down a path they probe for first, and
accessors that answered confidently where they had nothing to say.

Two API changes are breaking, both in the direction of honesty:
`send`/`send_str`/`paste` return `Result`, and `ExitStatus::code` returns
`Option`.

### Changed

- **`send`, `send_str` and `paste` return `Result<()>`** and no longer
  panic. Every input call in the crate is now fallible, so a write that
  cannot be delivered is something a test can see, handle, or propagate
  with `?` — previously the only route from a failed write to the test was
  aborting it. Call sites grow a `?`; that is the whole migration.
- **Typed input to a closed terminal is refused identically on Linux and
  macOS.** It was not: a write to a master whose slave descriptors are all
  closed fails with `EIO` on macOS and *succeeds* on Linux, queueing the
  bytes for a reader that no longer exists. The same keystroke was
  therefore an error on one CI runner and silently discarded on the other.
  Every sender now checks for a closed terminal before writing, so the
  answer is the same everywhere and no keystroke is lost quietly.
- **A batch of startup probes is answered in full**, and the reply queue is
  now bounded by **memory rather than by queue slots** — which took three
  attempts to get right, each one teaching what the invariant actually is.
  200 queries asked back to back returned 173 answers; 400 returned 235; 1000
  returned 285. The stated cause — the application had stopped reading — was
  wrong: the same 200 queries a millisecond apart were all answered, so
  nothing was blocked anywhere. The reader was enqueueing one entry per
  *reply* while the writer issued one `write(2)` per entry, so it outran the
  writer and the 64-slot queue overflowed. Batching per *read* fixed that on a
  fast machine — but on a slow one an application's writes dribble out, the
  same 400 queries arrive in hundreds of small reads, and 64 slots ran out
  again at 235 of 400. Slots were never the thing worth bounding: the queue is
  now unbounded with a 1 MiB ceiling on undelivered reply *bytes*, so the
  reader can never block, a real application is never shorted, and a hostile
  one still cannot grow memory without limit. The writer coalesces whatever is
  queued into a single write.
- **Undelivered replies are counted whether dropped or blocked mid-write**, so
  a non-reading application is named in the wait error rather than producing a
  plain timeout.
  **One diagnosis got weaker on Linux, and that is the price of the fix
  above.** The note used to appear there because replies overflowed *our* queue
  — the same overflow that was losing a well-behaved application's answers.
  With that fixed, the replies reach the kernel, and the platforms diverge: a
  write into a full terminal input queue blocks on macOS, where the backlog
  stays visible and the count is exact, while Linux's `n_tty` *discards* input
  once its 4 KB buffer is full — the write succeeds, the bytes are gone, and
  nothing distinguishes that from delivery. We cannot report what we were never
  told. `docs/DESIGN.md` §1 states the split; the trade is a diagnosis for a
  pathological application in exchange for a well-behaved one actually
  receiving its answers.
- **`drag` reports one motion per cell crossed**, on a straight interpolated
  path, instead of a single report at the destination. Seven cells crossed
  used to produce one motion event. Invisible to an application that only
  asks "where did it start, where is it now" — which is why it went unnoticed
  — and wrong for every application that does something *along* the path: a
  drawing surface painting each crossed cell, a selection highlighting
  incrementally, a drag that must cross a pane edge to register. The
  mode-aware refusals are unchanged: `?1000` still hears no motion at all,
  and X10 is still a typed error.
- **A mouse action at a departed child names the child.** `click`, `drag`
  and `scroll` check liveness *before* the mouse-tracking mode, because a
  child that has exited necessarily never enabled tracking either — so the
  old order reported a missing `CSI ?1000 h` for a terminal whose
  application was simply gone. The tracking-mode error is unchanged for a
  live application that really has not enabled it.
- **`ExitStatus::code` returns `Option<u32>`**, `None` when a signal killed
  the child. A signalled process has no exit status — POSIX gives one or
  the other — and the OS placeholder (1) that filled the slot made
  `assert_eq!(status.code(), 1)` pass on a `SIGTERM` path, which would keep
  passing if the application later started exiting 1 for a real reason.
  `Display` no longer prints the invented `(code 1)` tail either. Mirrors
  `std::process::ExitStatus::code`.
- **`Screen::rect_text` panics on a backwards range** instead of returning
  `""` or a bare `"\n"`, and both axes now behave identically — they did
  not. It reads as "this pane is empty", a plausible assertion outcome, so
  a call with its arguments swapped passed for the wrong reason and kept
  passing. A panic rather than an error for the same reason `&slice[3..0]`
  panics: a backwards literal range is a mistake in the calling source, not
  a fact about the terminal. Out-of-range bounds are a different thing and
  stay clamped.
- **An implausible terminal size is refused**, at most 1000 per axis, with
  the limit named. `5000x5000` used to spawn happily and then spend 16
  seconds inside the first wait before timing out with a message about the
  predicate — a transposed `.size()` turned a sub-second test into a wedged
  one with no hint of why. `resize` is held to the same limit.

- **`Screen::contains` and `Screen::find` fold both sides to NFC**, so a
  needle finds text the application normalized the other way. A terminal
  draws `caf\u{e9}` and `cafe\u{301}` identically — and so do the failure
  output and the diff, which is what made the mismatch a trap rather than a
  limitation: an author types NFC (what editors produce) while text from a
  filesystem path, a git author name or macOS input is frequently NFD.
  Unconditional, and no escape hatch is needed because the raw form is never
  taken away: `text`, `row_text`, `rect_text`, `cell` and `title` all still
  return exactly the codepoints the application sent. One consequence worth
  knowing: matching is grapheme-shaped, so on a screen showing `caf\u{e9}`,
  `contains("cafe")` is now false — the screen does not show `cafe`.

### Added

- **`Screen::repaints`** — how many synchronized updates the application has
  completed, as of this observation, on every snapshot **including the frames
  `wait_frame` returns**. It counts *repaints, not changes*, so a
  Begin/End pair that drew nothing still counts, which is exactly the
  property an amplification test needs: "one wheel notch produced four
  repaints" is invisible to every content predicate, because each
  intermediate frame shows correct content.
- **`Terminal::frame_timings` and `FrameTiming`** — per-repaint wall-clock cost
  and printable-character count, so a suite can hold a performance line as well
  as a correctness one. A TUI's most common regression is not wrong output; it
  is a repaint that got slower or larger, and no content predicate sees either.
  Both ends of the span are stamped at the byte carrying the marker, not when
  the read arrived, so a burst delivered in one read is still timed per frame.
  The docs state what the span includes rather than leaving it to be assumed:
  it is measured through a PTY and covers the application's write pacing, so it
  is a trend to watch and not a render benchmark. Bounded at 512 repaints,
  independently of the eight frames `wait_frame` retains, since a timing is
  three words where a frame is a whole grid.
- **`Screen::bells`** — how many times the application rang `BEL`. The bell
  is often the only feedback a rejected input produces, so "an invalid key
  does nothing" and "an invalid key is refused with a bell" used to be the
  same screen. A count, not a flag, so twice differs from once; and only a
  `BEL` in ground state counts, since the one terminating an `OSC` string is
  punctuation and one inside a DCS-class string is payload.
- **`Screen::graphics`** and **`GraphicsSeen`** — kitty (`APC G … ST`) and
  sixel (`DCS q … ST`) payloads transmitted, by protocol, with total bytes.
  The assertion this exists for is as often the negative one —
  `assert!(s.graphics().is_empty())`, "this must render as text in every
  terminal and never go out as an image" — so `is_empty` is a method rather
  than something to spell out. Observing is not rendering and claims
  nothing: DA1 still declines both protocols.
- **The kitty graphics query is diagnosed.** `APC _G…a=q…ST` was swallowed
  whole — no answer *and* no mention in the timeout note, alone among the
  startup probes, because `string_final` inspected only `+q`/`$q` and an APC
  matches neither. An application blocked on it now gets the same one-line
  diagnosis `^[[?u` and `^[P+q…` already got. Only an explicit `a=q` counts
  as a question: a transmission is an instruction, and treating one as a
  query would put "the application queried the terminal" into the next
  timeout of every application that draws.
- **`XTGETTCAP` is answered** — the last of the common startup probes with no
  reply. A capability termlens genuinely implements gets a truthful
  `DCS 1 + r <name>=<value> ST`; anything else gets an explicit
  `DCS 0 + r <name> ST`, which is the half that turns a hang into a decision:
  the application learns the answer is no instead of waiting for one. The set
  is `TN`/`name` (whatever `TERM` the child was actually given, so the two
  cannot disagree), `Co`/`colors`, and the cursor, home/end, delete, page and
  backspace keys — each the exact bytes `Key::encode` emits, checked against
  the code that emits them rather than copied from a terminfo file. One reply
  per requested capability, because the status flag is per-reply and a mixed
  request cannot be answered in one frame without lying about half of it.
- **`TerminalBuilder::cell_size`** — pixels per character cell, which is the
  one number every layout decision in an image-drawing application rests on.
  `CSI 16 t` then answers `CSI 6 ; h ; w t`, `CSI 14 t` answers the window
  size in pixels, and `TIOCGWINSZ` carries the same geometry instead of
  contradicting it; a `resize` recomputes all three. Opt-in: unset, the two
  reports stay unanswered and the ioctl reports zero pixels — which is what a
  real terminal reports when it has none, so the default is not a lie and no
  existing suite moves onto a pixel branch.
- **`TerminalBuilder::graphics` and `Graphics`** — declare the inline-graphics
  support of the terminal being simulated. `Graphics::Sixel` adds `4` to the
  DA1 reply; `Graphics::Kitty` answers the `a=q` capability probe with
  `APC _G i=<id> ; OK ST`, echoing the id the probe named. Default unchanged:
  nothing claimed. This is not the harness lying — it is the test author
  stating which terminal is simulated, the way `background_rgb` states a
  background — and it matters because for an application that *probes first*
  the pixel path is not merely unasserted, it is unreachable: the code never
  runs, so nothing about it is testable.
- **`Terminal::send_after`** — wait, then send, so this write and the previous
  one land in separate reads. The remedy for the `Esc` wire ambiguity when the
  `Esc` has no observable effect to wait for: a vim-style TUI where `Esc`
  leaves insert mode silently and `j` then moves down could not be driven at
  all, because sending them together is byte-identical to `Alt+j`. The delay
  is a named argument, not a hidden constant, and `send(Key::Esc)` carries no
  default separation — most suites send `Esc` with nothing behind it, and a
  hidden sleep would slow all of them for a hazard they do not have while
  making the tests that need it work for a reason invisible at the call site.
- **`Terminal::focus_in` / `Terminal::focus_out`** and
  **`Screen::focus_events`** — focus reporting (mode 1004). The unfocused
  branch of a UI was not merely unasserted, it was **unreachable**: no input
  existed that could enter it, so the code never ran. Mode-aware like every
  other input — refused with a typed error when the application never enabled
  1004, exactly as `click` is refused without mouse tracking. `DECRQM` now
  answers for 1004 as well, since termlens tracks it exactly, which is the
  honesty rule's precondition; it previously reported "not recognized" even
  immediately after the application enabled it.
- **`Error::Write`**, carrying the screen at the moment of the failed
  write, the way `Error::Timeout` and `Error::Eof` already do.
  `Error::screen()` returns it.
- **`Screen` is 40 bytes instead of 80**, with all out-of-band state behind
  one `Arc`. A `Screen` is embedded in every `Error`, so this shrinks every
  `Result` in the crate, and a clone — taken on each wait evaluation — is
  now one refcount bump rather than a field-by-field copy.

### Documented

- **The README, crate docs and design notes describe 0.5.** The README's
  headline example now propagates the `Result` that `send` returns — it is the
  first code anyone copies — its limitations section drops `XTGETTCAP` (0.5
  answers it) and gains the two bounds this release introduced: graphics are
  observed and offered but never rendered, and a reply the terminal's own
  input queue cannot hold may not arrive, undetectably so on Linux. The
  docs.rs landing page and `docs/DESIGN.md` §6 gained the observability
  counters, focus events, per-cell drag motion and `send_after`.
- **`SECURITY.md`'s resource bounds match the code again.** The reply queue is
  a 1 MiB byte cap rather than "a fixed depth", and the note now says why a
  depth bounds the wrong thing: two earlier versions counted slots and both
  shorted a well-behaved application, while a byte bound leaves the queue
  unbounded so the drain can never block on it.
- **What a large grid costs**, on `TerminalBuilder::size`: a snapshot holds
  one entry per cell and is rebuilt on every state change, so the cost is
  O(cells) and shape-independent, while repeat reads of an unchanged screen
  are cached and free. The table gives release *and* debug figures, because
  `cargo test` builds unoptimized by default and the two differ by 16-29x —
  the debug column is the one most suites actually see.

## [0.4.2] - 2026-08-19

The documentation set, brought up to what 0.4 actually does.

Two statements were wrong and the rest understated the crate by a
release or two. No library code changed.

*0.4.1 was tagged for exactly this content and never published: its
release run caught a latent race in this suite's own UTF-8 mouse test —
padding written after a click could be read by the script's exit guard
instead of by `head`, ending the child early so the next write failed
with EIO. Fixed before publishing, so the version on crates.io is the one
whose gates all passed.*

### Fixed

- **The README no longer contradicts itself about scrollback.** Its
  limitations section was still headed `(v0.3)` and still opened with "No
  scrollback assertions" — sixty lines below the paragraph explaining that
  scrollback is retained, 1000 rows by default. Since the README is the
  crates.io front page, the first thing a reader learned about 0.4's
  headline feature was that it did not exist. The section now states the
  bounds that actually hold: history is capped, text only and unreflowed;
  `wait_frame` needs the application to opt into DEC 2026 and retains eight
  frames; and the questions termlens declines to guess at are named.
- **`SECURITY.md` no longer claims the emulator runs with zero
  scrollback.** That sentence was the whole memory-bound argument in the
  resource-exhaustion note, and 0.4 made it false — the emulator is
  constructed with the configured history length. Every bound a child's
  output can reach is listed in its place: history length, retained frames,
  the read buffer, the `OSC 52` capture cap, the reply queue, and the
  diagnostics set.

### Documented

- **The crate-level docs describe 0.4, not 0.2.** The docs.rs landing page
  never mentioned `wait_frame`, retained scrollback, per-call deadlines or
  the clipboard accessor, so the crate's own front page understated it by
  two releases. It now names them, in the same breath as the guarantees
  that make them worth using.
- **`docs/DESIGN.md` §2 records the per-call deadlines.** The document that
  calls itself the contract for wait semantics had never mentioned the
  `_for` variants. It also now records the `wait_idle` timeout that names
  an unfinished frame instead of reporting silence against a quiet
  terminal.
- **`docs/HANDOFF.md` is marked as the historical v0.1 record it is**,
  rather than reading as a description of the project today — it described
  a private repository and an unfinished go-public checklist. The checklist
  keeps its original text, with the outcome recorded beneath it, including
  the one item resolved differently on purpose (required approvals stay at
  0: a solo maintainer cannot approve their own pull request).
- The announcement draft carried v0.1's limitations, two of which have
  since shipped; it now describes 0.4, and no longer claims to be untracked
  while sitting in the repository. The bug-report template no longer offers
  `0.1.0` as its example version.

No library code changed in this release.

## [0.4.0] - 2026-08-18

What termlens could not do, and where it quietly did the wrong thing.

Three gaps each made a whole category of subject untestable, and four
defects were found by adversarially probing the 0.3.0 release rather than
by reading its source — two of them undercutting the frame guarantee that
is this crate's headline.

### Changed

- **`wait_frame` and `wait_frame_for` return `Result<Screen>`** — the
  frame the predicate matched. Assert on that rather than on a later
  `screen()`, which can already be a newer state; the old shape let a
  test assert on one instant and read another. The dominant
  `t.wait_frame(..)?;` call form still compiles unchanged.
- **`wait_frame` no longer offers a frame twice.** Each call scans only
  frames newer than the one it last returned. A frame that satisfied a
  wait cannot satisfy the next, so N calls observe N distinct frames, a
  burst is observable in emission order (asking backwards now fails), and
  `send(key)` followed by `wait_frame(|s| s.contains(OLD_STATE))` times
  out instead of passing on the superseded frame while the assertion
  after it reads the old screen. A frame completed before the call but
  never yet returned still matches, deliberately: a fast application must
  not be able to slip one past two waits. `resize` advances the cursor
  too — a frame drawn at the old size is not the repaint that answers the
  new one.
- **`Style` gained the public fields `blink`, `conceal` and
  `strikethrough`**, so struct literals need updating
  (`..Style::default()` keeps working). `with_styles()` emits the new
  tokens in SGR order — `bold dim italic underline blink reverse conceal
  strikethrough` — which leaves an existing span's tokens unchanged
  unless the cell carries one of the three.
- **Scrollback is retained by default** (1000 rows;
  `TerminalBuilder::scrollback(0)` restores the old behaviour). Snapshots
  now carry history, which is invisible in the text rendering, so
  existing snapshot files stay valid.

### Added

- **Scrollback retention.** Content that scrolled off the top used to
  cease to exist, which ruled out every application that hands finished
  output *back* to the terminal — a pager, a log view, a TUI that commits
  completed blocks into native scrollback and keeps a small live region.
  `TerminalBuilder::scrollback(rows)` sizes the history, and `Screen`
  gained `scrollback_rows`, `scrollback_text` and `full_text` — history
  followed by the visible screen, which is the assertion an author
  actually writes when the application moves content between regions as
  it runs. Two limits are stated rather than papered over: history is
  bounded, and resize does not reflow. It costs nothing where unused: the
  alternate screen accumulates no history at all.
- **`Style::conceal`, `blink` and `strikethrough`.** `SGR 5`/`6`, `8` and
  `9` reached nothing, so three renderings collapsed into one value.
  Conceal was not a missing nicety but a trap: a test asserting that a
  password field is masked **passed against an application that printed
  the secret in clear**, and `with_styles()` could not break the tie
  either. That was the one failure mode in this crate where a green test
  certified the bug it was written to catch.
- **`OSC 52` clipboard capture.** `Screen::clipboard()` reports the most
  recent write — the decoded text and the target selections as the
  application named them — so "did it copy the right thing?" is
  answerable instead of resting on the application's own toast. An
  undecodable payload reports `None`, never `Some("")`: bad base64, bytes
  that are not UTF-8 and a payload past the capture bound are all
  distinct from a real write of nothing. Clipboard *reads* stay
  named-but-unanswered.

### Fixed

- **A stray `?2026l` no longer publishes a phantom frame.** The frame
  publisher fired on any End, whether or not a Begin was seen. The
  damaging case was not a false pass but a suppressed diagnosis:
  applications reset terminal modes defensively at startup and on crash,
  and such a string contains `?2026l`, so one stray End pushed the frame
  count off zero and replaced "the application never emitted a DEC 2026
  synchronized update — use `wait_until`" with a count implying the
  predicate was at fault. A frame is now one *completed* update; a
  Begin/End pair that changed nothing still counts, because the count is
  of repaints rather than of changes.
- **`DECRQM` no longer calls the mouse tracking modes "not recognized"
  when none is active.** The old answer set was self-contradictory —
  claiming the SGR mouse *encoding* while denying the tracking *modes*
  those reports come from — and it closed a loop on itself: an
  application doing ordinary probe-then-enable detection concluded the
  terminal had no mouse, never enabled tracking, and `click` then refused,
  blaming it for a decision termlens caused. With nothing tracking,
  nothing was collapsed and every tracking mode is genuinely reset. The
  ambiguous case — probing `1000` while `1002` is active — stays "not
  recognized", since the backend keeps only the last of a group.
- **`wait_idle` timeouts name an unfinished frame.** An application stuck
  inside an open synchronized update is silent, so it used to time out
  "waiting for 100ms of output silence", which reads as nonsense next to
  a quiet terminal. The message now says the application is inside an
  unfinished DEC 2026 update and that the screen below is a half-painted
  frame.
- Timeout messages from `wait_frame` carry the reason as well as the
  count: when every frame has already been returned, the message says the
  application has not repainted rather than implying the predicate is
  wrong. Pluralization fixed while there.

### Documented

- **A snapshot may be a half-painted frame**, including for an
  application that brackets every repaint in DEC 2026 exactly as
  intended: `wait_frame` is frame-gated, `screen()` is not. Now stated on
  `screen`, on `wait_until`'s third rule, and in `docs/DESIGN.md` §2 with
  the three routes to a frame-consistent read — one per way of waiting.
  The behaviour is deliberate: substituting the newest complete frame
  would let a `wait_until` predicate match content the following
  `screen()` does not show, and a torn read is what you want when
  diagnosing an application hung mid-repaint.
- **`wait_idle` will not declare idleness while a synchronized update is
  open** — it treats a begun-and-unfinished repaint the way it treats a
  half-received escape sequence. That is what makes the "settle before
  whole-screen snapshots" rule work, and it is now a stated guarantee
  rather than an implementation detail.

## [0.3.0] - 2026-08-17

The features the first real user's coverage study asked for, in the
order it ranked them, plus the terminal-query work that lets
capability-probing applications run against termlens unmodified.

### Changed

- `Scroll` gained `Left` and `Right` variants and is now
  `#[non_exhaustive]`. Exhaustive `match` on it needs a wildcard arm;
  marking it non-exhaustive means later additions won't break code
  again.

### Added

- Writes now respect the terminal's deadline. `send`, `send_str`,
  `paste`, `click` and `scroll` used to block indefinitely if the
  application stopped reading its input and the PTY buffer filled — the
  one place the crate's own "no unbounded waits" rule wasn't applied.
  They now fail at the deadline with the screen attached and a message
  naming the real cause, instead of hanging a CI job.
- A fuller mouse API: `click_with(button, col, row)` for middle and
  right buttons, `drag(button, from, to)`, modifier chords
  (`MouseButton::Left.ctrl()`, mirroring `Key::Right.ctrl()`), and
  horizontal wheel via `Scroll::Left` / `Scroll::Right`. Everything
  stays mode-aware: encoded for the tracking mode and encoding the
  application enabled, and refused with a typed error when the mode
  cannot express the gesture — a drag under X10, which reports no
  release, is an error rather than a misleading half-gesture.
- termlens answers **`DECRQM`** ("is private mode *n* set?"), so an
  application that probes before using synchronized output enables it
  against termlens — `wait_frame` works against programs nobody
  modified for the harness. Replies are truthful or absent: modes whose
  state the emulator holds exactly report set/reset, everything else
  reports "not recognized" rather than a guess. `DECRQSS`, `OSC 4`
  palette reads and `OSC 52` clipboard reads are now recognized too, so
  an application blocked on one is named in the timeout instead of
  hanging silently.
- `TerminalBuilder::foreground_rgb` configures the `OSC 10` answer,
  which was hardcoded white. Applications that pick a theme by
  comparing foreground and background luminance can now be tested
  against both.
- Every wait now takes a per-call deadline: `wait_frame_for`,
  `wait_idle_for` and `wait_exit_for` join `wait_until_for`. One
  known-slow step no longer forces the builder timeout up for every
  other wait in the suite — which is what made a genuinely stuck
  application burn the long timeout on its first failure. Timeout errors
  report the deadline that actually applied.
- `wait_frame` retains the **last 8 completed frames** and evaluates
  them oldest first, so a burst of frames arriving in a single read is
  observable step by step — a progress counter ticking `1`, `2`, `3` in
  one write used to be visible only at `3`. The retention bound and its
  two consequences (a longer burst drops its oldest frames; a retained
  frame stays matchable, so a predicate satisfied earlier resolves at
  once) are documented on `wait_frame` and in `docs/DESIGN.md` §2.

## [0.2.1] - 2026-08-12

Correctness patch. Every entry below was found by probing the published
0.2.0 rather than reading the source, and each one is a case where the
harness quietly did the wrong thing, panicked inside a dependency, or —
in the worst of them — hung itself.

### Changed

- `paste` now transforms the text the way a real terminal does, so what
  the application receives matches what a user pasting would produce.
  Line breaks become `\r` (the byte Enter sends; applications in raw
  mode never see `\n` from a terminal), and while bracketed paste is
  active, paste markers embedded in the text are removed — previously an
  `ESC[201~` inside the text ended the paste early and the remainder
  arrived as ordinary key presses. `send_str` remains the untransformed
  path.

### Fixed

- **The harness can no longer deadlock itself.** Query replies were
  written by the reader thread, so an application that emitted queries
  faster than it read the answers filled the PTY's input queue, blocked
  that write, and stopped the drain — after which the child blocked
  writing and neither side could proceed. Reproduced in the default
  configuration with no test input at all: the wait timed out with a
  stale screen and then `Drop` never returned. Replies now go to a
  dedicated responder thread, so the drain never writes; undeliverable
  replies are counted and reported ("the application is not reading its
  input") instead of stalling anything. `Drop`'s reap is bounded too —
  teardown must always terminate.
- Mouse reports now follow the **UTF-8 encoding** (mode 1005) when the
  application selects it. The encoding was collapsed to "SGR or not", so
  a 1005 application received the legacy form — identical below column
  95, and a bare non-UTF-8 byte past it, which such an application
  cannot decode.
- The unanswered-query diagnosis no longer misattributes unrelated
  failures. It was recorded once and never cleared, so a single
  deliberately-unanswered probe at startup (kitty's `CSI ? u` is the
  common one) claimed to be the cause of every later timeout. A query is
  now only blamed while the application has produced no output since
  asking; otherwise it is reported as context. Every unanswered query is
  named rather than just the most recent, the set is bounded, and
  `wait_frame` and the `Eof` errors carry the note too — previously
  `wait_frame` withheld it, which is the worst place for it to be
  missing, since an application blocked on a probe never reaches its
  first repaint.
- `wait_frame` timeouts embed the **live** screen, like every other
  wait. They previously embedded the last completed frame — which can be
  arbitrarily old — under a header saying "screen at timeout", so the
  one place a CI log is the only evidence showed the wrong screen. The
  count of observed frames is still in the message.
- A zero terminal dimension is now a typed `Error::Input` from `spawn`
  and `resize` instead of a panic inside the emulator. In release builds
  — the profile the stress workflow uses — it was worse than a panic:
  the arithmetic wrapped, both calls returned `Ok`, and the emulator
  panicked on the reader thread, silently killing the drain so every
  later snapshot was blank and a careless test went green.
- `current_dir` pointing at a path that is not an existing directory now
  fails the spawn instead of being **silently ignored**: the PTY layer
  falls back to the home directory, so a directory-sensitive test could
  pass against the wrong tree with no error anywhere.
- `spawn("")` now fails with a one-line `Error::Spawn` naming the problem
  instead of surfacing the PTY layer's entire `PATH` search. Genuine
  "program not found" failures keep their underlying diagnosis.

## [0.2.0] - 2026-08-11

### Added

- The three rules for race-free waits — one predicate, wait on the last
  thing painted, settle before whole-screen snapshots — and the resize
  **stale-frame trap** are now documented where you'll meet them: on
  `wait_until` and `resize` in the rustdoc, and in `docs/DESIGN.md` §2
  with the first real user's before/after failures.
- Process ergonomics: `TerminalBuilder::current_dir(dir)` runs the child
  in a chosen working directory (no more `cd … && …` through a shell);
  `Terminal::pid()` exposes the child's process id;
  `Terminal::signal(Signal::Term)` (Unix) delivers real signals so
  graceful-shutdown paths are testable — with a guard that refuses to
  signal an already-reaped pid, which the OS may have reused; and
  `wait_until_for(pred, timeout)` gives the one known-slow wait its own
  deadline instead of dragging the builder default up for every wait.
- Three `Screen` query helpers, each earned by a documented pain in the
  first real user's test suite: `rect_text(cols, rows)` — the text
  inside a rectangle (any range expression, clamped to the screen), for
  asserting on one pane of a split layout; `find_by(|cell| …)` — the
  first cell matching a predicate, for "where did the highlight go";
  and `find` now locates **multi-row needles** (`find("one\ntwo")`)
  with exactly the matching semantics `contains` always had for them.
- Out-of-band terminal state is readable from every `Screen` snapshot:
  `title()` (tracked from `OSC 0`/`OSC 2` by termlens itself — the
  emulator backend doesn't need to support it), `alternate_screen()`,
  `bracketed_paste()`, `application_cursor()`, and `mouse_mode()` (the
  new public `MouseMode` enum, reporting the exact tracking mode the
  application enabled). State that previously could only be inferred
  from grid contents is now a plain assertion:
  `wait_until(|s| s.alternate_screen())`. None of it appears in the
  snapshot text format — existing snapshot files stay valid.
- Cursor keys are **mode-aware**: while the application has DECCKM
  (application cursor mode) set, `send(Key::Up)` emits the `ESC O A`
  form a real terminal would — the emulator knows the mode. `Key::encode`
  still documents the default-mode bytes, and the `Esc`-then-key wire
  ambiguity (identical to an Alt chord) is now documented on `Key::Esc`
  with the working idiom.
- `Terminal::paste(text)`: pastes the way a terminal pastes — wrapped in
  bracketed-paste markers when the application enabled mode 2004 (one
  `Paste` event, not a burst of key presses), plain bytes when it
  didn't.
- Modifier chords over special keys: `Key::Right.ctrl()`,
  `Key::Up.shift()`, `Key::F(5).ctrl().shift()` — the xterm
  CSI-modifier encodings, chainable, accepted by the same
  `Terminal::send`. Character chords stay `Key::Ctrl(c)` / `Key::Alt(c)`
  (the builder methods say so loudly if you mix them up).
- `Terminal::click(col, row)` and `Terminal::scroll(col, row, Scroll)`:
  typed mouse input, encoded exactly as the tracking mode and encoding
  **the application enabled** (SGR 1006 or the legacy byte form), with a
  press-only form for X10 mode. Clicking while the app never enabled
  mouse tracking is a typed `Error::Input` instead of bytes the app
  would misparse.
- `Screen::with_styles()`: the plain snapshot rendering followed by a
  compact `styles:` block (run-length spans per row, format specified in
  `docs/DESIGN.md` §3) — a highlight moving to another row or a color
  changing is now a visible snapshot diff. Plain snapshots stay
  text-only; this is the opt-in.
- termlens now **answers terminal queries** (on by default): DSR cursor
  position — exact as of the query byte — operating status, DA1/DA2
  device attributes, `CSI 18 t` text-area size, and `OSC 10/11` color
  queries (`TerminalBuilder::background_rgb` configures the reported
  background). Capability-probing applications run instead of hanging.
  Recognized-but-unanswerable questions (XTGETTCAP, kitty `CSI ? u`,
  pixel-size reports, …) are named inside the next wait timeout error,
  turning a silent hang into a diagnosis; `answer_queries(false)` mutes
  the responder while keeping the diagnosis.
- `Terminal::wait_frame(pred)`: evaluates the predicate only on **complete
  frames** for applications that bracket repaints in DEC 2026 synchronized
  updates — a torn, half-painted repaint is never observable. Apps that
  don't emit synchronized output get a timeout error that says so and
  points at `wait_until`.

### Changed

- `wait_idle` no longer resolves while a synchronized update is open: a
  begun-but-unfinished repaint is mid-update by definition.

## [0.1.1] - 2026-08-09

### Changed

- Publishing runs exclusively through crates.io Trusted Publishing
  (short-lived OIDC tokens), bound to a tag-restricted GitHub
  environment; the repository stores no secrets at all.

### Fixed

- README install instructions now include `insta`, which the snapshot
  examples use — copying the example verbatim previously failed on an
  unresolved import.
- README comparison table links `teatest` like every other row (first
  external contribution).
- CONTRIBUTING documents the fork-PR experience: the first-run approval
  gate and where commit-policy failures are explained when the courtesy
  comment cannot post.

## [0.1.0] - 2026-08-09

### Changed

- Renamed the project from `termtest` to `termlens` before first publish:
  an active Go library of the same name occupies the identical niche
  (github.com/ActiveState/termtest), and the new name says what the crate
  actually does — assert on what is *seen* through the terminal.

### Added

- Initial implementation of the `termlens` crate: spawn any terminal program
  in a real PTY, drive it with typed key input, and assert or snapshot on the
  emulated screen grid.
- `Terminal` / `TerminalBuilder` with strict environment control, size
  configuration, and a default deadline applied to every `wait_*` call.
- `Screen` value type with cell/row/cursor accessors and a deterministic
  text `Display` format designed for `insta` snapshots.
- `Key` enum covering chars, control chords, alt chords, and xterm special
  keys (arrows, Home/End, PageUp/Down, F1–F12, Tab/BackTab, Delete, …).
- `wait_until`, `wait_idle`, `wait_exit`, and `resize` (TIOCSWINSZ +
  SIGWINCH) semantics; timeout errors embed the current screen dump.
- `insta` cargo feature (default): re-exports `insta` and provides the
  `assert_screen_snapshot!` helper macro.
- Deterministic PTY fixture apps (`hello-tui`, `form-echo`, `resize-echo`,
  `unicode-torture`) used by the integration suite.
- `inspect` example: run any command and print its rendered screen.
- `ExitStatus::signal()`: the terminating signal's name when the child died
  from a signal instead of exiting; `Display` now says
  `killed by signal: … (code …)` so harness-level kills are never mistaken
  for application exit codes. (`ExitStatus` is `Clone` but no longer `Copy`.)
- `Screen`'s `Debug` is now the compact header+text rendering: a failing
  `Result` test prints a readable screen instead of a one-line cell dump.
- `Screen::cols()` and `Screen::rows()`: named size accessors, so nobody
  has to remember that `size()` is `(cols, rows)` while cells are
  addressed `(row, col)`.

### Performance

- Snapshots are cached per state generation: `Terminal::screen()` on a
  quiescent terminal now costs an `Arc` clone (~ns) instead of a full grid
  conversion (~16µs at 80×24), and `wait_until` skips re-evaluating its
  predicate on wakes where nothing changed. Streaming throughput is
  unaffected (verified with interleaved A/B benchmarks).

### Fixed

- PTY lifecycle edges (open+spawn / kill+reap+close) are serialized behind
  a process-wide lock: on macOS, a concurrent teardown's `revoke()` could
  hit another thread's freshly recycled pty device and kill its child at
  birth. Found by the stress workflow; see `docs/DESIGN.md` §2.
- The PTY reader thread now attaches **before** the child is spawned, so a
  program that writes and exits within its first millisecond meets a drain
  that is already running. This narrows (but cannot fully close — see the
  instant-exit caveat in `docs/DESIGN.md`) an output-loss race in the OS
  pty teardown, found by the stress workflow at roughly 1 in 80
  instant-exit spawns on macOS.

[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
[`Unsupported`]: https://docs.rs/termlens/0.11.0/termlens/struct.Unsupported.html

[Unreleased]: https://github.com/vyncint/termlens/compare/v0.12.0...HEAD
[0.12.0]: https://github.com/vyncint/termlens/compare/v0.11.16...v0.12.0
[0.11.16]: https://github.com/vyncint/termlens/compare/v0.11.15...v0.11.16
[0.11.15]: https://github.com/vyncint/termlens/compare/v0.11.12...v0.11.15
[0.11.12]: https://github.com/vyncint/termlens/compare/v0.11.11...v0.11.12
[0.11.11]: https://github.com/vyncint/termlens/compare/v0.11.10...v0.11.11
[0.11.10]: https://github.com/vyncint/termlens/compare/v0.11.9...v0.11.10
[0.11.9]: https://github.com/vyncint/termlens/compare/v0.11.8...v0.11.9
[0.11.8]: https://github.com/vyncint/termlens/compare/v0.11.7...v0.11.8
[0.11.7]: https://github.com/vyncint/termlens/compare/v0.11.6...v0.11.7
[0.11.6]: https://github.com/vyncint/termlens/compare/v0.11.5...v0.11.6
[0.11.5]: https://github.com/vyncint/termlens/compare/v0.11.4...v0.11.5
[0.11.4]: https://github.com/vyncint/termlens/compare/v0.11.3...v0.11.4
[0.11.3]: https://github.com/vyncint/termlens/compare/v0.11.2...v0.11.3
[0.11.2]: https://github.com/vyncint/termlens/compare/v0.11.1...v0.11.2
[0.11.1]: https://github.com/vyncint/termlens/compare/v0.11.0...v0.11.1
[0.11.0]: https://github.com/vyncint/termlens/compare/v0.10.3...v0.11.0
[0.10.3]: https://github.com/vyncint/termlens/compare/v0.10.2...v0.10.3
[0.10.2]: https://github.com/vyncint/termlens/compare/v0.10.1...v0.10.2
[0.10.1]: https://github.com/vyncint/termlens/compare/v0.10.0...v0.10.1
[0.10.0]: https://github.com/vyncint/termlens/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/vyncint/termlens/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/vyncint/termlens/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/vyncint/termlens/compare/v0.6.1...v0.7.0
[0.6.1]: https://github.com/vyncint/termlens/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/vyncint/termlens/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/vyncint/termlens/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/vyncint/termlens/compare/v0.4.0...v0.4.2
[0.4.0]: https://github.com/vyncint/termlens/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/vyncint/termlens/compare/v0.2.1...v0.3.0
[0.2.1]: https://github.com/vyncint/termlens/compare/v0.2.0...v0.2.1
[0.2.0]: https://github.com/vyncint/termlens/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/vyncint/termlens/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/vyncint/termlens/releases/tag/v0.1.0
