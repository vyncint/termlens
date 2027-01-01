# Known limitations

What termlens cannot test, and where it differs from a real terminal. Each entry
says what you notice, why it is so, and what you can do instead. These are known
limits, and a change to one of them stands in the [changelog](../CHANGELOG.md).

On this page:
[Can I test …?](#can-i-test-) · [Windows](#windows) ·
[What a failed test can disclose](#what-a-failed-test-can-disclose) ·
[The window and its history](#the-window-and-its-history) ·
[Text and lines](#text-and-lines) · [Waiting](#waiting) ·
[Questions that stay unanswered](#questions-that-stay-unanswered) ·
[Pictures](#pictures) · [Links](#links) ·
[Colours and styles](#colours-and-styles) · [Input](#input) ·
[The start and the end of a program](#the-start-and-the-end-of-a-program) ·
[Characters and their width](#characters-and-their-width) ·
[Saved screens of old versions](#saved-screens-of-old-versions)

## Can I test …?

| I want to test … | | How, or why not |
|---|---|---|
| text, colours, bold, reversed colours | yes | `contains`, `find`, `cell(row, col)`, or a saved screen |
| the cursor: its place, its shape, hidden, blinking | yes | `cursor()`, `cursor_shape()`, `cursor_visible()`, `cursor_blink()` |
| Chinese, Japanese, Korean, emoji, boxes of lines | yes | a character can take [two columns](#characters-and-their-width) |
| keys, typed text, pasted text | yes | the [cheat sheet](CHEATSHEET.md) has them all |
| clicks, dragging, the wheel | yes, but [not with every console](#windows) of Windows | `click`, `drag`, `scroll`, once the program has asked for the mouse |
| another size of the window | yes | `resize_and_wait` |
| text that has left the window at the top | yes | `full_text()` |
| the title, links, the clipboard, the bell | yes | `title()`, `links()`, `clipboard()`, `bells()` |
| whether the program gives the terminal back | yes | `alternate_screen()`, `cursor_visible()`, `mouse_mode()`, `bracketed_paste()`, `focus_events()`, `line_wrap()`. Raw mode only with `stty -a` in a shell around the program |
| the exit code, a crash | yes | `wait_exit()` |
| a stop by a signal | yes, not on Windows | `signal(Signal::Term)` |
| pictures (sixel, kitty) | [partly](#pictures) | what the program sent, and its pixels with the feature `decode`. They are not drawn into the screen |
| single frames of an animation | if the program [marks them](#waiting) | `wait_frame`, `record`. The marks are called synchronized updates, or DEC 2026 |
| a recording of a whole run, to play it | only if the program marks its frames | `record`. Of any other program, a wait that fails leaves the last screen |
| an overline, the kind and the colour of an underline | [no](#colours-and-styles) | a cell does not know them |
| how it looks on your screen: font, theme, the exact shade | no | termlens is a terminal of its own. It knows the number of a colour, and no pixels |

## Windows

On Windows a console stands between your program and termlens, and there are two.
The one that ships with Windows draws the program's output on a screen of its
own, and passes only its drawing on. Microsoft's newer one, a separate download,
passes the output on as the program wrote it. termlens uses it once its folder is
on `PATH`, and [the page of the `conpty` action](../.github/actions/conpty/README.md)
shows how to get it.

| Function | Windows' own console | The newer console |
|---|---|---|
| all that are not in this table | yes | yes |
| `wait_frame`, `wait_frame_for`, `frame_timings`, `record`, `record_budget`, `graphics`, `capture_graphics`, `background_rgb`, `foreground_rgb` | no | yes |
| `unsupported`, `line_wrap`, `insert_mode`, `focus_events` | no | yes |
| `alternate_screen`, `click`, `click_with`, `drag`, `mouse_move`, `mouse_down`, `mouse_up`, `scroll`, `scroll_with`, `mouse_mode`, `mouse_modes`, `focus_in`, `focus_out` | yes, but [not on Windows Server 2022](#with-windows-own-console) | yes |
| `resize`, `resize_and_wait`, `wait_stable`, `snapshot_after`, `assert_screen_snapshot!` | yes, [with a difference](#with-windows-own-console) | yes |
| `links`, `title`, `cursor`, `cursor_blink`, `cell`, `application_cursor`, `row_wrapped`, `logical_text`, `full_text`, `locate`, `scrollback_rows`, `scrollback_text`, `scrollback_cell` | yes, [with a difference](#with-windows-own-console) | yes |
| `send`, `send_str` | yes, but for [a few characters](#with-either-console) | yes, but for [a few characters](#with-the-newer-console) |
| `paste` | yes, but [as single keys](#with-either-console) for a program with crossterm | the same |
| `answer_queries` | no effect on most questions, which the console answers itself | yes |
| `signal` | no | no |

### With Windows' own console

- **After a resize, wait for something that only the new layout shows.** The
  console paints the old text again at the new size, all by itself. So a
  condition that the old text fulfils is true at once, even when the program has
  drawn nothing. Name the size as the program shows it, or text that needs the
  new width.
- **A quiet screen needs 25 ms without output, not 2 ms.** The console draws a
  repaint in two goes or more, some 24 ms apart. So a picture that is there for
  20 ms does not count as a change, and a screen that is repainted every 33 ms
  may never come to rest.
- **An input can wait for the next one,** when it arrives just as a program
  begins to read text. The program gets it once more is typed. On a quiet machine
  that moment is over in less than a millisecond. So a test that first waits for
  a prompt, or for the effect of a key, types later: of 167,975 lines typed at a
  prompt none waited. On a busy machine the moment is longer, and 52 of 238,887
  lines waited, also where one `send_str` typed a line together with its Enter.
  Wait for the effect of each key, or use the newer console, which held back
  nothing in 488,167 rounds. A program that uses crossterm is not affected.
- **A timeout cannot say in which sequence a program stopped.** The console keeps
  an unfinished sequence to itself, and termlens sees only silence.
- **Three answers never change:** `line_wrap()` and `focus_events()` are always
  true, and `insert_mode()` is always false. The console keeps these requests to
  itself and draws what they ask for, so the screen is right. But a test cannot
  see whether a program gives these modes back. New line mode (`CSI 20 h`) stays
  there as well, so Enter sends no line feed then. On Windows Server 2022 all
  that is so for `line_wrap()` alone.
- **`unsupported()` has only a part.** The console carries out some sequences
  itself and drops others, without a word. So an empty list proves nothing.
- **A link gets its text late,** once the program has written something behind it.
  Until then `label()` is `None`. And its `id` is one that the console made up.
- **The history lacks rows that leave the window without new text below them,** as
  after `CSI S` (`ScrollUp` in crossterm) or when a program deletes the first row.
- **Two rows can stay joined** in `logical_text()` after the program has erased the
  end of a long line, or after the window got wider. And where a wide character did
  not fit at the end of a row, there is a blank in the line.
- **An underline in a colour of its own looks wrong.** The console takes the
  numbers of that colour for styles, so `CSI 4;58;5;3 m` makes the text blink and
  italic too. `ratatui` writes such a colour for `underline_color`.
- **`cursor()` of a hidden cursor** is the place where it was last seen. And
  `application_cursor()` is true only for a program that reads its keys as escape
  sequences, as vim does.
- **`title()` also takes the name that a program gives its icon,** and misses a
  title that the program replaces at once.
- **A program that asks for a window of another size** (`CSI 8 ; 10 ; 60 t`) gets
  it from the console, and not from termlens. Then the two draw two screens.
- **The console of Windows Server 2022 has more differences.** That of Server 2025
  has none of these, but for one form of a colour.
  - *The mouse and the focus*, if the program uses crossterm. It asks Windows for
    them then, and this console does not tell termlens. So `mouse_mode()` stays
    `None`, `click`, `drag` and `scroll` refuse to send, and the program does not
    hear of the focus. A click that a test writes itself arrives:
    `send_str("\x1b[<0;11;6M\x1b[<0;11;6m")` is one at column 10, row 5.
  - *The alternate screen*: `alternate_screen()` stays false for the sequence that
    nearly all programs use (`CSI ? 1049 h`), and the rows of that screen are in
    the history.
  - *Insert mode* (`CSI 4 h`): `insert_mode()` is right there, and the screen is
    not, since the text behind the cursor does not move.
  - *The history* lacks rows that leave a scroll region too.
  - *Colours and underlines that are written with colons* (`38:2::10:20:30`,
    `4:3`) are lost. Server 2025 loses one form too: `38:2:10:20:30`, without the
    empty place.
  - *Ctrl+Space* does not arrive at a program that reads escape sequences.
  - *A link* has the `id` that the program gave it, and no text: `label()` is empty.
  - *A cursor that blinks* because of `CSI ? 12 h` is not noticed: `cursor_blink()`
    is `None`.
  - *A long line* is cut in `logical_text()` where a wide character did not fit at
    the end of a row.
- **Output right after a resize can have the old layout,** with the old tab stops
  too, because the console carries out a resize in its own time.

### With either console

- **The tests have to be built for 64 bits.** A 32-bit program cannot open a
  terminal there, and `spawn` says so.
- **Windows' shell runs a batch file, and many tools are one,** such as `npm`. The
  program behind it gets the arguments as they are. In the batch file itself, `%~1`
  has each quote twice. An argument with a line end in it is an error, and so are
  more than 8,191 characters in all.
- **When Ctrl+C has ended the program behind a batch file, Windows' shell asks**
  "Terminate batch job (Y/N)?" and waits. Wait for the question, and answer it before
  you call `wait_exit`. What is typed in the first moment after it can be lost, so leave
  a pause: `t.send_after(Duration::from_millis(200), Key::Char('y'))?`, and then Enter.
  A program that reads single keys, as most full-screen ones do, gets Ctrl+C as a key.
  Then nobody asks.
- **There are no signals.** `signal` exists on Linux and macOS only, so a test
  that uses it needs `#[cfg(unix)]` to compile on Windows. To interrupt a program,
  press Ctrl+C: `send(Key::Ctrl('c'))` works everywhere.
- **Nobody can say how much typed input a program left unread,** or whether it
  reads slowly or has stopped. The console takes input whether it is read or not.
- **A program that closes its terminal and goes on is not noticed.** The console
  stays open until the program ends.
- **Output that is not UTF-8 is changed by Rust** before it reaches the console.
  Since Rust 1.101 each such byte becomes `�`. Before, the write failed.
- **A typed tab is echoed as spaces,** and a program that uses crossterm sees a
  paste as single keys, and Ctrl+Space as Ctrl+2.
- **Of a `drag`, a program that uses crossterm may hear only the last cell.**
  Windows puts moves together that the program has not read yet. If the cells on
  the way matter, use `mouse_down`, `mouse_move` and `mouse_up`, and wait for the
  effect of each move.
- **`mouse_modes()` names one mode for such a program,** where it names three on
  Linux and macOS, and so does a screen saved as JSON. `mouse_mode()` is the same
  everywhere.
- **Some typed control characters do not arrive,** those from U+0080 to U+009F.
  Nobody types them. But a mouse report in an old form, mode 1005, has them for a
  column or a row from 96 to 127.
- **`termlens inspect` notices later that a program has ended.** No console says
  that the terminal was closed. So `inspect` waits for quiet, and then up to 2 s
  for the program. One that ends later than that is called "still running".
- **On a very busy machine a console may not start at all.** It is a known fault
  of Microsoft's newer one. The message of the wait then says that "the Windows
  console has sent nothing at all". Run the test again, and fewer at a time if it
  comes back.

### With the newer console

- **Text that a helper writes after the program has ended** is missed after a
  tenth of a second. Everywhere else it has half a second. If a test needs that
  text, have the program stay until `wait_until` has seen it.
- **A typed emoji does not arrive at a program that uses crossterm.** A program
  that reads escape sequences gets it, and with Windows' own console both do.
- **With `answer_queries(false)` a program can wait half a second after a
  resize,** because the console asks where the cursor is and gets no answer.

## What a failed test can disclose

A failed test prints the screen, and a saved screen or an uploaded file shows it
to others. So think about what the program shows:

- **A hidden password is hidden in pictures only.** A program hides characters
  with `SGR 8`. The SVG and the HTML of a screen leave their cells blank. The
  text, the error messages and the ANSI form have the characters.
- **A screen as JSON holds more than the picture:** the texts for the clipboard,
  the title, the targets of links, and sequences that termlens does not know.
- **The command line of the program** can stand in a message about input, and in
  the first line of a recording.
- **GitHub Actions masks known secrets in its log, and not in uploaded files.**
- **GitHub Actions can take a row of the screen for a command,** such as
  `::error::` or `::add-mask::`, because a row begins in the first column. Put
  `::stop-commands::TOKEN` before output that you do not trust and `::TOKEN::`
  after it, each on a line of its own, with a new random token for each run.

## The window and its history

- **A window has 2 to 1000 columns, and 2 to 1000 rows.** A saved screen holds
  every cell, so a larger one would be slow. In a single column there is no room
  for a wide character.
- **The history has 1000 rows, and only their text.** `scrollback(n)` sets
  another number, and `scrollback_styles(true)` keeps the colours too, at a cost
  that its documentation names. `locate` says whether a text is in the window or
  in the history.
- **A row in the history keeps the width it had.** Another size of the window
  does not wrap it again. So a column there counts as it did when the row left
  the window.
- **`clear` leaves the history alone.** In a terminal `CSI 3 J` and a reset throw
  it away. termlens keeps the rows, so that a test can still look at them. But a
  taller window brings back only what a terminal would still have.
- **When a window becomes shorter while a full-screen program runs, the shell's
  screen behind it keeps its last rows.** After the program has quit, they are on
  the screen, and the rows above them in the history. In xterm the first rows can
  be on the screen then, and the last ones lost. termlens differs on purpose,
  because that loses text.
- **A saved cursor moves with its text.** When a resize moves rows out of the
  window or back into it, `ESC 8` returns to the row where the text is now, or to
  the top row while the text is in the history. xterm returns to the same row of
  the window.

## Text and lines

- **`contains` and `find` look at one row at a time.** A long line that the
  terminal has wrapped is two rows. `logical_text()` joins them again, and
  `row_wrapped(row)` says whether a row goes on in the next. Two rows stay joined
  when a program only draws other text over them, and does not erase them first,
  as in xterm. But there they stay joined after `CSI 2 K` too, which erases a
  whole row.
- **Of the character sets that a program can switch to, two are known:** the one
  with lines and corners (`ESC ( 0`), and the British one (`ESC ( A`), where `#`
  is `£`. xterm shows the `£` only when national sets are switched on. In the
  others that xterm has, a letter stays the letter it is in ASCII. One that xterm
  does not know changes nothing, and `unsupported()` lists it.
- **The output is always read as UTF-8.** xterm reads single bytes instead while a
  program has a set in G2.
- **A program that repeats a character with `CSI n b` gets what xterm shows,** and
  that is less than kitty shows: nothing, when anything stood between the
  character and the repeat, a colour for example. kitty repeats the last
  character all the same.
- **A letter such as `í` in the middle of a sequence is ignored.** xterm takes the
  characters from U+00A0 to U+00FF for the ASCII character 128 below, so
  `CSI 3 í` switches italics on there.
- **Numbers with a colon are for colours and styles alone.** `CSI 2:3 H` does
  nothing, and `unsupported()` lists it. xterm carries it out as if no number were
  there, so the cursor goes to the top left corner. A program gets there only by a
  typo.
- **A title, a link or a copied text has 64 KiB at the most.** `title()` has the
  first 64 KiB of a longer one. A longer link is not in `links()`, and a longer
  copied text is `None`. `unsupported()` lists all three. xterm has no such limit.
- **Without line wrap, a wide character that has no room is left out,** as in
  xterm. kitty moves it one column to the left.
- **A soft hyphen (U+00AD) takes no column,** as in kitty and in Alacritty. In
  xterm it takes one, and so it does for a program in C that asks `wcwidth`. Such
  a program counts one column more than the screen shows.
- **A soft reset keeps what a program has asked the terminal for:** reports of
  the mouse, of pastes and of the focus, the tab stops and the alternate screen.
  xterm does the same. Only a full reset (`ESC c`) ends them, and even that leaves
  the title.

### What termlens does not carry out

Each of these leaves the screen as it was. And termlens says so: `unsupported()`
lists it. So a test can tell a screen that looks right from one that is. The
message of a failed wait names it too, where it is the last thing that the
program wrote.

| In a terminal it … | The sequence |
|---|---|
| swaps the colours of the whole screen. A short flash counts in `visual_bells()` | `CSI ? 5 h` |
| switches to the character sets G2 and G3 for good | `ESC n`, `ESC o` |
| clears the tab stops of other rows | `CSI 2 g` and the others. `CSI g` and `CSI 3 g` work |
| shows a picture as iTerm2 does | `OSC 1337` |
| passes something through tmux | `DCS tmux; …` |
| marks a frame, in the older form | `DCS = 1 s` |

`unsupported()` names a long sequence by its first 64 bytes, and ends with `…`
where it was cut.

## Waiting

- **A wait for a quiet screen does not know that an answer is still to come.**
  `wait_idle`, `wait_stable`, `snapshot_after` and `assert_screen_snapshot!`
  count their quiet time from the last output or the last input. A program that
  needs longer than that to *begin* its answer to a key gives you the screen
  from before the key. So say what the key changes: in the condition of
  `snapshot_after`, or with the macro's `after =`.

- **A picture in the old layout can come after a resize.** Two kinds of program
  do that: one that draws by itself, and once more before it learns of the new
  size, and one that writes more than termlens can take in. A resize waits a
  second at most for what was written before it. With such a program, wait for
  something that only the new layout shows.

- **`wait_frame` needs a program that marks its frames.** The marks are called
  synchronized updates, or DEC 2026. termlens keeps the last 8 frames. For every
  other program use `wait_until`.

- **For an animation, wait for what it shows.** `wait_until` sees a text that is
  there for a moment, and `wait_frame` sees whole frames. `wait_stable` is the
  wrong tool for a screen that never comes to rest.

**What `wait_stable` takes for a change.** It judges by what stays on the
screen, and `snapshot_after` and `assert_screen_snapshot!` do the same. Another
picture is a change if the program pauses after it, for 2 ms or for an answer
(on Windows [25 ms](#windows)). In the middle of output it may be the first part
of a repaint, so it does not count. From that follows:

| What the program does | What the wait does |
|---|---|
| It draws a picture and its replacement in one write. | It sees only the second, with a recorder too. |
| It shows a picture for less than 2 ms, between longer showings of another. | It ends on the other one: 1 ms of `A` and 49 ms of `B` in turn settle on `B`. |
| It shows a picture briefly while more than 16 KB of output are still to be read. | The same. |
| It shows two pictures in turn, faster than termlens reads. | Now and then it ends on one of them. |
| It repaints the same screen in pieces that are 2 ms or more apart. | It does not end, if a piece leaves something else than the whole, the cursor's place included. |
| It asks the terminal something in the middle of a repaint. | The same, when the rest of the repaint comes later than 1 ms after the question. |
| It begins its next marked frame before it pauses. | It does not end, if another picture is there for a moment between two frames. |
| It draws half a megabyte thirty times a second, such as 300x100 cells with a colour each. | It does not end in a debug build. [One entry in `Cargo.toml`](https://docs.rs/termlens/latest/termlens/struct.TerminalBuilder.html#method.size) helps. |

The picture that the wait returns may already have been replaced, in output that
was still to be read.

## Questions that stay unanswered

A program can ask its terminal something, and wait for the answer. termlens
answers what it knows. Where it would have to guess it stays silent, because a
wrong answer is worse than none:

| The program asks for | The question |
|---|---|
| the keyboard protocol of kitty | `CSI ? u` |
| the settings in force | DECRQSS |
| the terminal's name, version and number | XTVERSION, DA3 |
| the limits for sixel pictures | XTSMGRAPHICS, `CSI ? … S` |
| a colour other than the foreground and the background | `OSC 4`, `OSC 12` to `OSC 19`, also behind another in one list (`OSC 11 ; ? ; ?`) |
| the text on the clipboard | `OSC 52` with `?` |
| the size of the screen or the place of the window | `CSI 11 t`, `CSI 19 t` and the others. The size of the text, `CSI 18 t`, is answered, and that in pixels (`14 t`, `16 t`) once `cell_size` is set |

The next timeout names the question, so a program that waits for the answer does
not hang without a word. For a question that termlens has never heard of, the
timeout names the last thing the program wrote.

## Pictures

termlens keeps what a program sends as a sixel or kitty picture. It draws
nothing of it into the screen.

- **Say first that pictures are possible.** Most programs ask the terminal, and
  send none if it says no. termlens says yes once the test has set `graphics()`
  and `cell_size()`. What a program sends without asking is kept in any case.
- **How a picture looks over the text cannot be tested.** What can be tested is
  the picture itself, with the feature `decode`, and where the cursor is after
  it.
- **A PNG is not decoded,** because termlens has no decoder for image files
  (`f=100`). It is reported as unsupported.
- **A picture that kitty should load from a file or from shared memory is not
  loaded** (`t=f`, `t=t`, `t=s`). termlens opens nothing that a program under
  test points at. So is an unknown `t=`.
- **4 MiB are kept in all,** and `capture_graphics` sets another limit. Beyond it
  a picture is counted and described, and it says that its bytes are gone.
- **A picture larger than 4096x4096 is not decoded.** The program chooses every
  size in it, and one line could otherwise ask for gigabytes.
- **A sixel whose colours are given as HLS is not decoded.**

**A sixel decodes as xterm draws it.** With a background (`P2` is 0, 2 or left
out) the area that the picture declares is filled first, with the picture's
colour 0, black unless it says otherwise. With `P2 = 1` it stays transparent. A
sixel that declares no area is filled nowhere, where Windows Terminal fills to
the edge of the screen. A colour that is redefined after painting recolours what
it painted. A definition that xterm refuses changes nothing. A JSON screen from
before 0.11.11 does not say what `P2` was, and its sixels decode as with 0.

### Where the cursor is after a picture

**With `Graphics::Kitty`** it moves as in kitty 0.49, when the picture's size in
cells is known: from `c=` and `r=`, or from its pixels and `cell_size()`.

- It stays where it was when the size is not known: a PNG sent without `s=` and
  `v=`, a picture that termlens no longer keeps, or a placement that names no
  picture. The same goes for a picture that kitty has no data of.
- For a PNG, kitty reads the size from the file, and termlens takes `s=` and
  `v=`. Where the two differ, the cursor does too.
- Whether kitty could load the picture is not known here. termlens takes it that
  it could.
- Past the bottom of a scroll region the protocol leaves the place open, and
  termlens does as kitty does. For a cursor that starts below the region it does
  not scroll the region, where kitty does.

**With `Graphics::Sixel`** and a `cell_size()` the cursor ends on the picture's
last row, and the screen scrolls as in xterm. So a picture at the bottom usually
leaves the row under it free. Three things differ:

- A picture without a height that paints nothing moves nothing. xterm moves the
  cursor up a row.
- No picture scrolls further than its own height. xterm goes on when a picture
  ends more than a screen below the bottom.
- Sixel display mode (`CSI ? 80 h`) and sixel-scrolls-right (`CSI ? 8452 h`) are
  not carried out.

**With `Graphics::None`,** the default, nothing moves.

### What kitty does and termlens does not

termlens keeps what was sent, and not what kitty would still hold in memory.

- **Deleting.** A picture is gone here only when it is deleted by its id (`d=I`,
  or `d=R` for a range, without `p=`). In kitty it also goes with its last
  placement, when the screen is cleared or reset, and when its store is full.
  So a later `a=p` can move the cursor here and do nothing in kitty.
- **Answers.** A query is answered `OK` without loading the picture. kitty also
  answers each transmission and placement that names a picture, unless `q=` asks
  for silence. termlens leaves that answer out, since `OK` would say that the
  picture was loaded. The next timeout names it instead. Animation frames
  (`a=f`, `a=c`) are neither answered nor named.
- **A command that names a picture twice,** with `i=` and `I=`, is refused by
  kitty. A query is refused here too. A transmission is still kept and counted.
- **An upload that something else interrupts** is undefined in the protocol.
  termlens drops it, and the rest counts as a transmission that names no size.
- **Pieces whose length is not a multiple of four** break the protocol's rule.
  termlens joins them before it decodes, and kitty decodes each by itself.

What kitty 0.49 cannot read is no command here either: an unknown key, a value
outside its set or too large. What kitty refuses for its size is no picture, and
a query for it gets kitty's `EINVAL`: more than 10000 pixels on a side, raw
pixels without `s=` or `v=`, another `f=` than 24, 32 and 100, or a PNG with an
`S=` above 400,000,000.

## Links

**A link is known by its text, not by its cells.** `links()` has the target of
every `OSC 8` link, its `id` and the text in it, so you can test whether a text
leads to the right place. Which cells belong to it is not known. A link whose
text was overwritten later is still in the list, because the list says what the
program wrote. It has the last 64 links. A text that is too long is reported as
unknown, and not as a part of itself.

## Colours and styles

- **An overline is not known, and an underline is just an underline.** `SGR 53`
  leaves no trace in a [`Style`](https://docs.rs/termlens/latest/termlens/struct.Style.html).
  `underline` is true for one line, for two (`SGR 21`), and for a curly, a dotted
  and a dashed one (`SGR 4:3` to `4:5`). Which of them it is, and in which colour,
  is not kept. Every picture shows one line.
- **Blinking text in an SVG always blinks.** In the HTML form it stands still for
  a reader who has asked the system for less movement. An SVG cannot know that.

## Input

- **Answers can get lost when a program asks thousands of questions and does not
  read.** The system keeps only so much input for a program: about 1 KB on
  macOS, and 11 to 20 KB on Linux. A program in raw mode, which reads each key
  by itself, loses nothing: what does not fit waits, and the next error counts
  it. A program that reads whole lines gets 4 KB on Linux. The kernel drops what
  is beyond that, and nobody can see that it did.
- **Backspace can remove half a character at a line prompt** on a Unix that is
  neither Linux nor macOS. There the system removes one byte, and `é` has two.
- **A program that reads very slowly can look like one that has stopped.** A send
  that gives up says whether the program was reading. On Linux that shows only
  after some 300 bytes, and then after every 512. So a program that reads less
  than that in the whole wait is said not to read. What was not written stays in
  the queue, and the program gets it as it reads.
- **The number of bytes that a program left unread is known on Linux and macOS
  only.** In raw mode it counts every byte, answers of termlens included. When a
  program reads whole lines, it counts only complete ones. Linux counts up to
  4,095 bytes, and the message then says "at least".

## The start and the end of a program

- **A program that ends within its first milliseconds can lose its output,**
  above all on macOS. Programs that stay are not affected. For one that prints
  and ends, let a shell hold it: `sh -c 'program; read line'`, and send Enter
  after you have looked at the screen.
- **After `wait_exit` nothing that the program left behind is stopped** (not on
  Windows). Before that, a drop of the `Terminal` stops the program and all its
  helpers. Once the program is gone, the number of its group may belong to
  somebody else, so termlens signals nothing. Stop a helper before the program
  ends. One that is meant to stay leaves the group with `setsid`, and writes
  somewhere else, because its terminal is closed.
- **A program has 200 ms to save its work at the drop** (not on Windows). The
  drop sends SIGHUP, as the window of a terminal does when it is closed, and
  kills what still runs 200 ms later. A helper that the program starts to save
  its work has the same time. If 200 ms are not enough, have the program quit,
  and wait for it with `wait_exit`.
- **Background jobs of a shell can outlive the test, except on Linux.** An
  interactive shell puts each job into a group of its own. On Linux the drop
  finds these groups and stops them. On macOS and the other Unixes a job that
  ignores SIGHUP goes on. End the jobs first (`kill %1`), or start the shell
  without job control.
- **On Linux too such a job can get away in two cases.** One starts itself anew
  every few milliseconds, each time in a new group. The other runs in a
  container that has process numbers of its own, and shows the `/proc` of the
  system outside. Give the container a `/proc` of its own, or end the job before
  the drop.
- **A program that the test may not signal can outlive the test** (not on
  Windows). `sudo` starts one as another user, for example. The drop closes its
  terminal, which ends most programs. If it ignores that, the drop gives up after
  two seconds. Have such a program quit before the drop.
- **On macOS a closed terminal may stay open for a helper** when the test process
  has 1,024 files open or more. The system cannot ask about such a file with
  `select(2)`. The terminal is closed when the helper writes or ends.

- **An empty environment does not hide your home folder.** Without `HOME` a program
  asks the system, and finds the folder of whoever runs the test. There it reads its
  settings and adds to its history. Give it a folder of its own with
  `env("HOME", dir)`, and with `USERPROFILE` on Windows.

## Characters and their width

- **How wide a character is comes from the crate `unicode-width`,** in the
  version in your lock file. termlens takes any 0.2, and `ratatui` 0.29 needs
  0.2.0. Between 0.2.0 and 0.2.3, 1,487 characters changed their width, for
  example the trigrams ☰ to ☷, which take two columns since 0.2.1. Your program
  and termlens use the same version and agree. But a saved screen with such a
  character can change when the version does.
- **`contains` and `find` look for whole characters.** They find no `e` in `é`,
  and no consonant under a Thai vowel. A flag and a family emoji take several
  cells, so their parts are found: the first person of a family, or the first
  letter of a flag. A mark by itself is found nowhere. To look for single code
  points use `text().contains(…)`.
- **A cell keeps some 20 bytes of text.** That is a letter with nine marks on it.
  What is beyond is left out, without a word. It concerns the flags of England,
  Scotland and Wales, which are a black flag and six signs that draw nothing.
  `text().contains('\u{1f3f4}')` finds the flag.
- **A pattern of the `regex` methods looks at characters, not at cells.** Both
  sides are brought to the same form first (NFC). `q` matches a `q` with a mark
  under it, when Unicode has no single character for the two. The selector that
  makes an emoji colourful (U+FE0F) has to be in the pattern. And a pattern that
  keeps a letter and its mark apart, such as `e\u{301}?`, cannot match the one
  character that the two are joined into.

## Saved screens of old versions

A text screen that was saved by 0.11.6 or before can be read wrongly in two
cases. It still parses, and it is written again exactly as it was. The JSON form
of a screen does not have this problem, because it holds the columns.

- **An emoji with a selector, such as `⚠️`, was one column wide then and is two
  now.** The file does not say which. `Screen::parse` takes two columns whenever
  the row has room. Then every cell after the emoji is one column further right,
  while the styles and the cursor keep their columns.
- **A wide character that a resize had cut in half** was written like a whole
  one. `Screen::parse` reads it as a whole one whenever the row has room. If it
  has not, it takes the leftmost wide character for the cut one.
