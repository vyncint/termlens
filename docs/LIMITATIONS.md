# Known limitations

The user-facing list of what termlens does not model, does not render, or
does not claim — each with the reason and, where one exists, the accessor
that says so. `docs/STABILITY.md` §1 (Windows) and §3 (styled history) are
the decisions behind two of these; `docs/DESIGN.md` has the mechanics. An
entry here is a documented boundary, not a bug; a change to one is a
CHANGELOG entry.

On this page:
[What a failed test can disclose](#what-a-failed-test-can-disclose) ·
[Grid and geometry](#grid-and-geometry) · [Scrollback](#scrollback) ·
[Character sets, modes and tab stops](#character-sets-modes-and-tab-stops) ·
[Waits, frames and queries](#waits-frames-and-queries) ·
[Graphics and hyperlinks](#graphics-and-hyperlinks) ·
[Out-of-band state and styles](#out-of-band-state-and-styles) ·
[The terminal input queue](#the-terminal-input-queue) · [Windows](#windows) ·
[Process lifetime and Unicode](#process-lifetime-and-unicode)

## What a failed test can disclose

SGR 8 sets `cell.style().conceal` and leaves the characters in the grid.
SVG and HTML leave those cells blank. Plain text, error messages and ANSI
renderings retain the characters, so a password can reach the test log.
A JSON screen can also carry OSC 52 clipboard writes, the title, link
destinations and unsupported sequences. The command line can appear in
input diagnostics and in the header of a recording.

GitHub Actions masks known secrets in logs. Uploaded artifacts get no
such protection. Rows start in column one, where the runner can read
`::error::` or `::add-mask::` as a command. Bracket untrusted output with
`::stop-commands::TOKEN` and `::TOKEN::` on separate lines, choosing a
fresh random token for each run.

## Grid and geometry

- **Terminal dimensions are 2–1000 cells per axis.** At one column, a
  double-width character overflows the backend's arithmetic; at one row, a
  line that wraps does the same (a one-row terminal that scrolls by newline
  is fine). Larger grids are refused because a screen that is drawn anew costs
  one entry per cell in every snapshot.

## Scrollback

- Scrollback is **bounded** (1000 rows by default) and **text only unless
  asked**: `scrollback_styles(true)` on the builder retains cells too, so
  `Screen::scrollback_cell` keeps a masked-password assertion alive after
  the line scrolls off, at a measured cost the knob's docs quote. Either
  way `Screen::locate` says which region — grid or history — holds a
  needle, and a history column is the row's *as captured*: history is not
  reflowed, so it does not survive a narrowing resize. Otherwise a
  scrolled-off row has no styles and no cell addressing — and is **not
  reflowed** by a `resize`: rows keep the width they were captured at, by
  decision (`Terminal::resize` says why). The visible grid stays the
  fully-featured surface. History also outlives what clears a terminal's
  own: RIS and ED 3 (`CSI 3 J`, which `clear` sends, and its `CSI ? 3 J`
  and `CSI 3:1 J` spellings) empty a terminal's scrollback, and termlens
  keeps the rows it had already retained. A taller `resize` pulls back only
  what the terminal still has, so nothing from before an ED 3, whichever
  screen it was sent on (#954).
- **A change of height moves each screen by its own cursor**, the one it
  was left with, and the main screen's rows go to its history and come
  back from it whether it is on display or behind the alternate screen.
  xterm has one cursor for both screens, and saves and restores rows for
  the screen on display alone, the alternate one included. A shorter
  window there takes as many rows off the top of the hidden screen as off
  the one on display, and keeps none of them. So after a full-screen
  program has been resized to fewer rows and has quit, the shell's last
  rows are on the main screen here and the ones above them in the history,
  where xterm can show the first rows and have lost the last. That is by
  choice: what xterm does loses text (#966). An alternate screen left by
  `CSI ? 47 l` goes by its own cursor too.
- A resize that pushes rows off the top of a screen, or pulls them back
  out of history, moves that screen's saved cursor with the text, so
  `ESC 8` returns to a different row than in xterm, which moves only the
  cursor and leaves the save where it was. xterm moves the main screen's
  save only while the alternate screen is up, and the alternate screen's
  never; termlens moves the main screen's with the main screen on
  display too, and the alternate screen's whichever screen is up. After
  a cursor saved above the bottom row, at a pending wrap or not, and a
  screen a row shorter with the cursor on the bottom row, termlens
  restores it a row higher, on the row its text moved to.
- A `resize` that arrives while the alternate screen is up **and** a read
  has left an escape sequence open is applied to the main screen behind it
  as vt100 applies it, and settled when the main screen is back: a taller
  screen there gains blank rows above the text, and a row it pulled back and
  pushed again keeps the text it was first copied with (#678, #684). A
  `RIS` before then leaves a row it pulled back in the history. A cursor
  the main screen saved at a pending wrap keeps its row through such a
  resize, where xterm moves it down by the rows a taller screen pulls
  back out of history. Any other resize is settled as it is made. The
  main screen is brought on display for it with bytes, and bytes would
  cut the open sequence. For the same reason, a resize inside an open
  sequence with the main screen up leaves a cursor the alternate screen
  saved at a pending wrap on its row, as xterm does, where between
  sequences it moves with that screen's text. And a resize inside a
  `DECSTBM` under origin mode ends origin mode only once the sequence is
  carried out, so the cursor goes to the new region's top, where xterm
  homes it to row 0.

## Character sets, modes and tab stops

- **Character sets: G0–G3 designation, SO/SI locking shifts, SS2/SS3
  single shifts, and two sets translated.** `ESC ( ) * + Ps` designations,
  the `SO`/`SI` locking shifts, and `ESC N`/`ESC O` (SS2/SS3, one character)
  are modelled; the DEC Special Graphics set (`0`) and the UK set (`A`,
  `£` at `#`) are translated, and every other designation — the alternate
  ROMs, the other national sets, the 96-character ISO Latin-1 set
  (`ESC - A`, `ESC . A`, `ESC / A` into G1–G3) and the `%` sets
  (`ESC ( % 5`, DEC Supplemental Graphics, and the others xterm takes at
  its default VT420 level) — is acknowledged and reads as ASCII. A
  designation xterm ignores at that level, such as the VT5xx `"` and `&`
  sets, leaves the set in force.
  `DECSC`/`DECRC` save and restore this state with the cursor, in one
  slot per screen as xterm keeps it, and `?1049h`/`l` save and restore it
  around the alternate screen. So do the attributes and colours a save
  keeps, and the alternate screen's saved position survives `?1049h`
  (#819). xterm's other cursor saves, `CSI s`/`CSI u` without parameters
  and `?1048h`/`l`, save and restore the sets too, but the backend moves
  no cursor for them, and `unsupported()` names them. Locking shifts
  remain G0/G1 only (`LS2`/`LS3` are not modelled).
- **Insert mode (`IRM`, `CSI 4 h`) pushes the rest of the row right**, as
  ncurses's `insch` expects on a terminal advertising `smir`; `RIS` and
  `DECSTR` clear it, and `Screen::insert_mode()` reports an application
  that left it on. A character that wraps pushes the next row right as
  well, as xterm does. One exception: the characters REP (`CSI n b`)
  repeats overwrite the row even in insert mode, where xterm inserts them.
  Other ANSI modes the backend drops (`LNM` and the rest) and cursor or
  screen-fill sequences it does not carry out — including `HPR` (`CSI a`),
  `VPR` (`CSI e`) and `DECALN` (`ESC # 8`) — are not
  modelled — and *say so*: `Screen::unsupported()` lists every sequence the emulator did
  not implement, in the form `^[[20h`, so a test can tell a
  plausible-looking wrong grid from a right one. An `OSC` is listed by the
  first 64 bytes of its content and at most its first sixteen parameters,
  ending in `…` where it was cut, so an iTerm2 inline image
  (`OSC 1337 ; File=…`) is named there, not kept. A `DCS`, `APC`, `PM` or
  `SOS` string that is no picture and no question is listed the same way
  (#934): a tmux passthrough as `^[Ptmux;…`, and the older synchronized
  update, which completes no frame here, as `^[P=1s`. ANSI-mode `DECRQM`
  reports KAM, SRM and LNM as termlens carries them out, xterm's
  defaults (the keyboard unlocked, no local echo, a line feed without a
  carriage return), whatever the application set.
- **REP (`CSI n b`) repeats what xterm repeats**: the character printed
  just before it, drawn through the character set invoked now, and
  nothing when any other byte came between — a control, an SGR, a
  character-set switch, another REP. So `x`, `ESC[31m`, `CSI 2 b` shows
  `x`, as in xterm. kitty (0.49.2, `screen_repeat_character`) remembers
  the last character it drew through every other sequence until a reset,
  and shows `xxx` there: an application tried only on kitty can rely on
  that and show less here. A REP written with a sub-parameter, which
  xterm does not take for one, draws nothing.
- **A soft-wrapped line is two rows.** `contains` and `find` read the grid
  row by row and do not span the wrap; `Screen::row_wrapped(row)` reports
  the backend's record of where a line wrapped, and
  `Screen::logical_text()` joins wrapped rows back together for the
  assertion that spans one. The backend records a wrap only where the last
  column held something: a wide character that does not fit in an empty
  last column moves to the next row unrecorded, so on six columns
  `abcde漢fg` reads as `abcde` and `漢fg` there.
- **Autowrap cannot be turned off.** `CSI ? 7 l` (DECAWM reset) is not
  modelled: text past the right margin still wraps, and `unsupported()`
  names the sequence. `CSI ? 7 h`, which every ncurses program sends, asks
  for what the emulator already does and is not named. `DECRQM` reports the
  mode permanently set (`CSI ? 7 ; 3 $ y`, #959).
- **A pending wrap is xterm's, but for five corners.** After a character
  in the last column, xterm keeps the cursor on that column with the wrap
  pending. `CUU`, `CUD`, `VPA`, `CUB`, `BS`, `ICH`, `DCH`, `RI`, a line
  feed and the erases cancel the wrap and work from that column, and
  `HT`, `CHT` and a resize keep it, here as there (#809, #814), as do
  `HTS` and `TBC`, which set and clear the stop at that column. The
  backend holds a pending wrap only as the column past the last, so five
  cases differ from xterm. `CBT` lands on its stop with no wrap pending,
  where xterm keeps the wrap pending there and the next character starts
  the next row. A resize to a wider screen leaves the cursor a column past
  the old last one, where xterm keeps it on that column with the wrap
  pending. A cursor saved at a pending wrap keeps the wrap across any
  resize, as xterm's save does, but after a wider one it comes back past
  the new last column, where xterm puts it on the old last one: the next
  character starts the next row in both, and a motion, an erase, a
  position report or a `?1049h` before it starts from another column. A
  resize to a screen no wider that arrives inside an escape sequence
  drops the wrap, since the backend can be given it back only between
  sequences: the next character is drawn on the last column, where xterm
  starts the next row, and a cursor saved before it is saved there. And
  a `BS` or a line feed inside an escape sequence, which a terminal
  carries out in passing, leaves the wrap as the backend has it.
- **A switch of screens keeps the cursor, the scroll region and origin
  mode**, as xterm's does: `?1049h`, `?47h` and `?47l` leave the cursor
  where it was, and `?1049l` restores the one `?1049h` saved. Two cases
  differ from xterm. A list naming origin mode with the set of `1049`,
  or with a `47` that switches screens, set or reset
  (`CSI ? 6 ; 1049 h`, `CSI ? 47 ; 6 l` on the alternate screen and the
  like), carries the cursor from before the list, where xterm homes it
  (#820); with the reset of `1049` the cursor is restored, and homed
  when `6` comes after it, as in xterm. And in a list naming both
  switches (`CSI ? 47 ; 1049 h`), xterm makes `1049`'s save on the
  alternate screen, which `47` has switched to, so an `ESC 8` there puts
  the cursor back where it was at the list; termlens leaves that
  screen's earlier save in place, and `ESC 8` restores it, or homes the
  cursor if there is none. `?1047` is not carried out at all, and
  `unsupported()` names it.
- **A row a character's wrap scrolls in is not filled.** A line feed,
  `IND`, `NEL`, `RI`, `IL`, `DL`, `ICH`, `DCH`, `SU`, `SD` and a sixel
  image's scroll fill what they bring in with the colours in force, as
  xterm does for the `bce` that `xterm-256color` declares (#818); a kitty
  image's scroll leaves its rows default, as kitty does. A character
  drawn past the right margin on the bottom margin scrolls a row in too,
  and there the backend leaves the rest of the row past the character in
  the default background, where xterm fills it; so does a line feed
  written inside an escape sequence, which the parser is still reading.
  Telling the wrap that scrolls would mean reading the cursor after every
  character drawn while a colour is in force.
- **A wide character's stranded half keeps the attributes in force.** A
  character drawn on a wide character's second half erases the whole
  character in the colours in force, as xterm does; only the first
  character after a control or a sequence can land there. But a character
  drawn over a wide character's first half, at the start of a run of text
  or in the middle of one, strands the second half, and so does a wide
  character whose right half lands on another's first half. The stranded
  half keeps all the attributes in force, where xterm keeps only the
  colours: `東京`, `CR`, `CSI 7 m`, `abc` gives `0: 0-3 reverse`, where
  xterm gives `0: 0-2 reverse`. The rows read the same but for one case.
  When the right half of a wide character lands on one that ends a
  wrapped row, the backend ends the row's soft wrap too: after
  `abcdef東NEXT` on eight columns and `CSI 1;6 H`, `京`,
  `Screen::row_wrapped(0)` is false and `Screen::logical_text` cuts the
  line there, where xterm keeps it whole (#915). Catching either would
  mean reading the grid before every character drawn.
- **A character up to U+00FF inside an escape sequence is ignored.** One
  above it, such as an ellipsis, ends the sequence with no effect, as in
  xterm (#931). But xterm reads one from U+00A0 to U+00FF as the ASCII
  character 128 below it, so `CSI 3 í` starts italics there (`í` stands for
  `m`), and here still waits for its final byte. A combining mark leaves the
  sequence open in both; xterm adds the mark to the character drawn before
  the sequence, and termlens drops it.
- **Tab stops are the application's to set.** `HTS` (`ESC H`), `TBC`
  (`CSI g`, `CSI 3 g`), `CHT` (`CSI I`) and `CBT` (`CSI Z`) all work, and a
  plain `\t` honours whatever stops are set rather than a fixed eight.
  `RIS` restores the every-eighth default (`DECSTR` keeps the stops, as
  xterm's soft reset does), and a resize extends
  the set into its new columns with that pattern while leaving existing
  stops alone. Back-tab moves to the nearest stop *strictly* left of the
  cursor, as xterm does. Only `TBC 0` and `TBC 3` are modelled; the rest of
  that family clears *line* tab stops, which this crate has no notion of.

## Waits, frames and queries

- `wait_frame` needs the application to bracket its repaints in DEC 2026
  synchronized updates, and only the last 8 completed frames are retained;
  everything else waits with `wait_until`, under the three rules in
  [DESIGN.md](DESIGN.md) §2.
- **A wait for a screen at rest does not know that an answer is still to
  come.** `wait_idle`, `wait_stable`, `snapshot_after` and
  `assert_screen_snapshot!` count their quiet time from the last output or
  the last input (#988). An application that takes longer than that to
  *begin* its answer to a key gives the screen from before it. Name what the
  key changes, in the predicate of `snapshot_after` or in the macro's
  `after =`.
- **A picture in the old layout can come after a resize**, from two kinds of
  application: one that draws on its own, and does so once more before it
  learns of the new size, and one that writes more than termlens can take in.
  A resize first puts on the grid what the application has written, and waits
  a second for that at most (#989). With these, wait for something that only
  the new layout shows.
- **`wait_stable` judges by what the application leaves on display**, and
  so do `snapshot_after` and `assert_screen_snapshot!`. While one waits, the
  reader compares the picture with the one the wait last looked at whenever
  more output comes, so one that changes and changes back between two of the
  wait's snapshots does not read as still (#899). Another picture is a
  change where the application paused, for 2 ms or for a reply. In the
  middle of its output it may be the first part of a repaint of the same
  screen, and counts only as time that screen was not there (#909). From
  that follows what is not seen, and what does not settle, with Windows' own
  console with 25 ms in place of the 2 ([Windows](#windows)):
  - A change made and undone within one read is not seen: the bytes of a
    read are applied together, and with them those of the next ones if there
    was no pause in between, up to 8 KB. So an application that draws a
    picture and its replacement in one write, in DEC 2026 frames or not,
    shows only the second, with a recorder attached or without (#926). Two
    pictures in turn faster than the reader follows can give it the same one
    at the end of every read, and settle now and then: whole 80x24 screens
    every few milliseconds, in a debug build on a machine with nothing to
    spare.
  - A picture shown for less than 2 ms between longer showings of another
    is not a change: 1 ms of `A` and 49 ms of `B`, in turn, settle on `B`.
    Nor is one that came and went while more than 16 KB of output, its own
    included, was still to be applied: in a debug build, a 120x40 one of
    60 KB that is there for 8 ms.
  - The picture returned may have been replaced by then, in output that the
    reader had yet to apply. Beside an application that hardly pauses that
    was up to 60 ms before in a debug build and 2 in a release build, on a
    fast machine; a slower one is further behind.
  - An unchanging screen whose repaints keep the reader busy for more than
    three tenths of the time may not settle, if each shows another picture
    on its way, as one that clears the screen first does: in a debug build,
    96 KB every 33 ms (a 120x40 screen with a 24-bit colour for every cell),
    or a plain screen of 300x100 every 20 ms or of 300x200 every 40 ms. A
    release build settles on all of these.
  - Nor does one repainted in pieces with 2 ms or more between them, or
    with a terminal query in the middle when 0.2 ms (release build) or 1 ms
    (debug build) pass between the query and the rest of the repaint — the
    application does not need to wait for the answer —
    where what a piece leaves differs from the whole, the cursor's place
    included.
  - Nor does one whose application begins its next DEC 2026 update before
    it pauses, if another picture is on display for a moment between any two
    of them, the cursor in another place included. The update that is open
    then looks like one that is never ended.
  - In the middle of output only the size, the cursor, the cursor's row and
    the last rows a change was found in are always compared, and the whole
    picture as often as a quarter of the reader's time allows, at 300x300 in
    a debug build about every 20 ms. A change elsewhere that is undone
    sooner, without a pause, can be missed.

  The limits above that name a debug build — two pictures in turn
  settling now and then, the 8 ms picture that is not a change, how far
  behind the returned picture can be, the repaints that may not settle,
  and the 20 ms between whole-picture comparisons at 300x300 — are
  reader speed, not rules, and a project need not run its tests with
  `--release` to lift them. Cargo can optimize a single dependency: in
  the `Cargo.toml` of the workspace root,

  ```toml
  [profile.dev.package.termlens]
  opt-level = 3
  ```

  This holds for `cargo test` too, whose profile inherits from `dev`,
  and the project's own code stays unoptimized. Measured with termlens
  0.11.15 on an Intel Core i5-13500 under Linux, `wait_stable_for(100 ms,
  1 s)` settled 12 times in 12 on a cleared-and-redrawn 120x40 screen of
  96 KB pausing 33 ms, on a plain 300x100 screen pausing 20 ms and on a
  plain 300x200 screen pausing 40 ms, where without the setting it
  settled 0, 5 and 0 times; and two 120x40 pictures of 60 KB shown in
  turn for 60 ms and 8 ms, which should not settle, settled 0 times
  instead of 12. The first build of a small test program took 5.6 s
  instead of 3.3 s; building again after a change to the program took
  0.1 s either way.

  Where an application animates, wait on what it shows with `wait_until`,
  or on complete frames with `wait_frame`.
- Some questions stay deliberately unanswered — kitty's `CSI ? u`, DECRQSS,
  DA3, XTVERSION, XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`, which sixel programs
  ask once DA1 claims sixel), the `OSC 4` palette query, `OSC 12` to
  `OSC 19` (the dynamic colours other than the foreground and background,
  alone or after them in one list, as in `OSC 11 ; ? ; ?`),
  `OSC 52` *reads*, and
  the other `CSI … t` reports, such as `11 t` and `19 t` (`18 t`, the
  text-area size, is answered, and the pixel sizes `14 t` and `16 t` are
  once a cell size is declared) — because a guessed reply is worse than
  none. An application blocked on one is **named in the next timeout** rather
  than left to hang unexplained. So is one blocked on a question that termlens
  does not know, as the last thing the application wrote.

## Graphics and hyperlinks

- **Graphics are captured, not rendered.** termlens can tell an application
  that kitty or sixel is available (`graphics()`, `cell_size()`), collect
  what it then transmits, and — with the `decode` feature — decode a payload
  into pixels. It still draws none: an image never reaches the screen grid,
  so what a picture looks like *composited over the text under it* is not
  assertable, and `f=100` (PNG) payloads are reported unsupported rather
  than decoded, since termlens carries no image codec. A kitty `t=f`, `t=t`
  or `t=s` transmission is captured and reported unsupported rather than
  decoded: its body is a path or a shared-memory name, not pixels, and
  termlens never opens what a program under test points at. An unknown
  `t=` is refused on the same ground. Retention is bounded
  (4 MiB by default, `capture_graphics`); past it a payload is counted and
  described but its bytes are dropped, and it says so rather than decoding a
  prefix of itself. Support stays opt-in, so by default an application that
  probes is truthfully told there is none. Decoding also refuses anything
  above 4096x4096: every size in a payload is chosen by the program under
  test, and a sixel `!n` repeat or a declared `65535x65535` would otherwise
  set the allocation directly. A sixel decodes with the background its
  header selects, as xterm and Windows Terminal draw it: with a background
  select (`P2`) of 0 or 2, or none (`ESC P q`), the area declared by the
  raster attributes before its first sixel is filled with colour register 0
  first, so a pixel no sixel painted there decodes as that colour, opaque
  black unless the image redefines it, and only `P2 = 1` leaves it
  transparent. A sixel without
  raster attributes is filled nowhere, as in xterm, where Windows Terminal
  fills to the edge of the screen. A JSON screen saved by a release before
  0.11.11 did not record `P2`, and its sixels decode as `P2 = 0`. Every
  pixel, painted or filled, decodes in its register's colour as the data
  leaves it, as xterm draws it: a register redefined after painting
  recolours what it painted. Malformed data is read as xterm's parser
  reads it. A colour definition it refuses (other than five parameters,
  one left empty, a component out of range, or a colour space other than
  HLS and RGB) leaves the register as it was, and the byte at which xterm
  finds the error is dropped; one in HLS that xterm accepts is reported
  unsupported rather than converted.
- **The cursor moves past an image as the declared terminal moves it**,
  and only as far as the escape says. A `Graphics::Kitty` terminal moves
  it for a placement whose size in cells is known: from `c=` and `r=`, or
  from the pixel size and `cell_size()` — for `a=p`, the pixel size of the
  newest transmission of that image id, or, for one that names its image
  by number (`I=`) alone, of the newest transmission with that number.
  The pixel size is what `s=` and `v=` say, for a PNG (`f=100`) too. kitty
  reads a PNG's size from the file instead, so where the two differ the
  cursor is not where kitty leaves it. A PNG sent without both, or an
  image whose transmission has left the payload log, does not move it when
  placed without `c=` and `r=`, and neither does a placement that names
  neither an id nor a number. Nor does one of an image for which kitty
  has no data: its last upload was refused for what its keys declare, was
  dropped, or is still open. Whether kitty could load the data it did get
  is not knowable here, so any other placement is taken to succeed.
  Past the bottom of a scroll region the protocol leaves the cursor's
  position open ("undefined, and up to implementations"), and termlens
  follows kitty 0.49: the region scrolls by as many rows as the image's
  last row is past the margin, and the cursor stays on that row, below the
  margin, clamped to the screen — or to the region, under origin mode, when
  only the wrap to the next row took it past the margin. It does not follow
  kitty for a cursor that starts below the region: kitty scrolls the
  region then too, and termlens moves the cursor as line feeds would there,
  scrolling nothing. A
  `Graphics::Sixel` terminal with a `cell_size()` moves it to the image's
  last text row, and scrolls as xterm does with sixel scrolling on: at each
  `-` in the data until there is room for one text row more than the image
  covers by then, and at the end until there is room for its last row. So
  most images drawn at the bottom of the screen leave the row under them
  free, and the text goes on a row above the bottom margin. A cursor below
  the scroll region scrolls the region by the same rules and ends inside
  it. An image that declares no height and paints nothing moves nothing,
  where xterm moves the cursor up a row. No image scrolls
  the screen further than its height, which is kitty's cap: xterm goes on
  scrolling under a sixel that ends more than a screen below the bottom
  margin, pushing the blank rows under it into history. Sixel display mode
  (`CSI ? 80 h`) and xterm's sixel-scrolls-right mode (`CSI ? 8452 h`) are
  not modelled. A `Graphics::None` terminal, the default, moves nothing: it
  ignores both escapes.
- **The kitty capture follows kitty's `graphics.c` (0.49) only as far as the
  escapes decide it.** A delete frees an image here only by id — `d=I`, or
  `d=R` over a range of ids, without `p=` — so an `a=p` after one is not
  moved. A delete that frees an image because its last placement went
  (`p=`, or a delete by position, z-index, number or frame), a screen clear
  or hard reset (kitty then frees every image left without a placement),
  the alternate screen's separate image store and kitty's storage quota are
  not modelled, since termlens does not track placements: an `a=p` after
  one is still sized from the payload log. A query is answered `OK` without
  kitty's test load, so one whose data kitty could not load gets an error
  from kitty and `OK` here. kitty also answers a transmission or a
  placement that names an image (`i=` or `I=`) with `i=…;OK`, unless `q=`
  asks for quiet; termlens answers only queries, because that `OK` reports
  that the image loaded, which it cannot know: it opens no file the program
  under test points at, and decodes only with the `decode` feature. Such a
  command is **named in the next timeout** instead, as an unanswered query
  is — an upload at its last chunk, by its first — unless it asked for
  quiet, an upload in any of its chunks (#680, #758). Frames (`a=f`) and
  composes (`a=c`), which kitty answers too, are neither answered nor
  named. A command naming both `i=` and `I=`
  is refused by kitty whatever its action; termlens answers a query so, but
  still captures, counts and places a transmission or placement that does,
  and names it unless `q=2` silenced kitty's error. An upload interrupted
  by a sixel or a hard reset is undefined — "the client **must** finish
  sending all chunks for a single image before sending any other graphics
  related escape codes" — and termlens drops it: the chunks still to come
  are a transmission of their own, refused for naming no size, and no
  reply to the upload is named.
  kitty 0.49 ignores the sixel and goes on with the upload, and after a
  reset its loader still names the image the reset removed, so it refuses
  the next transmission that carries its data. And chunks that break the protocol's rule that every chunk but
  the last is a multiple of four base64 characters are decoded joined, not
  one escape at a time as kitty decodes them (#637); a stream that keeps
  the rule decodes exactly as kitty decodes it. A control block is read as
  kitty 0.49's parser reads it, a repeated key keeping its last value
  (#843), and an escape that parser refuses is no command: an unknown key
  (`e=`, kitty 0.50's feature query, among them), a flag value outside its
  set, a value with no digits or past `u32`, or anything but `,` or `;`
  after a value (#841). A transmission or a query that kitty refuses for
  what its keys declare is no image either, and the query gets kitty's
  `EINVAL`: more than 10000 pixels a side; raw pixels (`f=24`, `f=32` or no
  `f=`) with `s=` or `v=` missing or 0; an `f=` other than 24, 32 and 100;
  and a PNG with an `S=` over 400,000,000 (#841, #940). Such a transmission
  is named like one kitty would answer `OK`, unless `q=2` silenced the
  error. Only one over 10000 pixels is not, since kitty addresses that
  error to the command that started its previous load. An animation frame
  (`a=f`) is refused for none of these.
- **Hyperlinks are captured, not attributed to cells.** `links()` reports
  every `OSC 8` span with its target, its `id`, and the text it wrapped, so
  "did it link the right place?" is assertable — but a `Cell` does not carry
  its link, so *which* cells sit inside a span is not, and a span whose label
  was later overwritten is still reported, because this is a record of what
  the application emitted rather than a property of the grid. Retention is
  bounded to the most recent 64 spans, and a label longer than the capture
  bound is reported as unknown rather than as a prefix.

## Out-of-band state and styles

- **Out-of-band state is what the application last asked for, not what a
  terminal would infer.** The cursor shape follows `DECSCUSR` and is cleared
  by a hard reset (`RIS`); the window title is not, because in xterm the
  title is a window property that `RIS` does not restore, and guessing either
  way would be the same error. `DECSTR` (soft reset) is xterm's: it resets
  cursor keys, the cursor's visibility and shape, the attributes, the
  character sets, insert mode, the scroll margins and origin mode (leaving
  the cursor where it was), and homes the saved cursor; it keeps bracketed
  paste, mouse tracking and its encoding, focus reporting, the tab stops
  and the alternate screen, which xterm resets only on `RIS`. The keypad
  mode is not modelled. A reset taken at a pending wrap keeps the wrap,
  and so does the cursor it saves, as in xterm, a resize since included:
  after a `DECRC` the next character starts the second row. The backend
  holds that save at the end of the top row rather than its start, so a
  cursor motion, an erase, a position report or a `?1049h` made before
  that character starts from there.
- **Two SGR style attributes are not modelled.** Overline (`SGR 53`) and
  double underline (`SGR 21`) do not reach [`Style`](https://docs.rs/termlens/latest/termlens/struct.Style.html),
  so `with_styles()` cannot distinguish those attributes from a plain cell.
  Blink reaches the ANSI, HTML and SVG renderings. The HTML one stops
  animating under `prefers-reduced-motion`; the SVG one cannot, since SMIL
  is not reachable from CSS — take the HTML rendering if the motion has to
  stop.

  And bold and dim are **one intensity state**, not two: the last of
  `SGR 1`/`SGR 2` written wins, so a cell never reports both.

## The terminal input queue

- **A reply the terminal's own input queue cannot hold may not arrive.**
  termlens no longer drops answers of its own accord, but the tty input
  queue is small (~1 KB on macOS; on Linux, 11 to 20 KB in raw mode,
  depending on how the input comes in, and 4 KB in canonical mode), so an
  application that asks thousands of questions without reading has to read
  as it asks — as it would against a real terminal. In raw mode, the mode
  of an application that reads its replies, a full queue blocks the write
  on both platforms, and the replies stuck behind it are counted and named
  in the next wait's error. Only a canonical-mode application on Linux
  loses replies silently: there the kernel discards what does not fit, so
  that loss is undetectable and goes unreported.
- **Off Linux and macOS a line prompt is edited by bytes** (Unix). The
  terminal driver erases a whole character only with `IUTF8` set on the
  PTY, which `libc` does not have for illumos, so Backspace after a typed
  `é` leaves half of it in the line the program reads (#924).
- **A very slow reader can pass for one that has stopped.** A send that
  gives up says whether the application was reading its input, which
  termlens can tell only from the terminal taking more in. On Linux a full
  queue does so after about 300 bytes have been read, and then after every
  512, so an application that reads less in the whole wait is said not to
  be reading: at a byte every millisecond, with a deadline under half a
  second. A long send that directly follows another can need 2,048 bytes
  read. The other Unixes are not measured. Either way the rest of the send
  stays queued, and reaches the application as it reads.
- **A timeout names the input the application left unread on Linux and
  macOS only.** The count is the terminal's own, the slave's `FIONREAD`,
  so it is what a read would return at once: in raw mode every byte
  queued, query replies included, and in canonical mode only complete
  lines, so a line still waiting for its Enter is not counted. On Linux it
  stops at 4,095 bytes, what n_tty's 4 KiB read buffer (`N_TTY_BUF_SIZE`)
  holds; a raw-mode program can have more queued behind that, so at 4,095
  the note says "at least 4095 bytes" (5,000 and 10,000 queued were both
  counted as 4,095). Elsewhere the note is left out rather than guessed:
  the other Unixes are not measured, and on Windows the console keeps typed
  input on its own side of the pipe, where nothing can count it.

## Windows

On Windows a console stands between an application and termlens, and there are
two: the one that ships with Windows, and a newer one that Microsoft publishes
by itself. termlens uses the newer one once its folder is on PATH, and
[the `conpty` action's page](../.github/actions/conpty/README.md) shows how to
get it. This is decision 1 of [STABILITY.md](STABILITY.md), and
`tests/conpty_probe.rs` measured what follows, on Windows Server 2022 and
2025 and on Windows 11 on ARM.

- **With Windows' own console: screen assertions yes, frame assertions no.**
  It draws the application's output on a screen of its own and sends its
  drawing. What survives that can be asserted: the grid (text, cells, styles,
  cursor, wide characters, box drawing, title, links by URL, clipboard,
  bracketed paste, cursor shape, bell, the alternate screen), resize, typed
  input, `wait_until`, `wait_stable`, `snapshot_after`, `wait_exit` and
  `bin!`. What does not survive:
  - `wait_frame`, `frame_timings` and `record`. The console ends a DEC 2026
    update *before* what was drawn in it.
  - `GraphicsPayload` and everything under `graphics`. Kitty and sixel
    pictures never arrive.
  - What `answer_queries` was told to answer: `Graphics`, `background_rgb`,
    `foreground_rgb` and `cell_size`. The console answers DA1, OSC 10/11,
    XTGETTCAP and DECRQM itself.
  - `focus_events`. On Server 2025 the console keeps the application's
    request back and makes one of its own, so this is true from the start.
  - `unsupported`, and the ids of links. The console drops what it does not
    know and gives links ids of its own.
  - A tab stop that a `resize` adds, and the layout of what is written right
    after one. The console applies the resize on a thread of its own, so
    both can be as for the old width. Wait for the application's own repaint
    first.
  - The name of an escape sequence that a quiet application stopped inside.
    The console keeps the unfinished sequence, so a wait sees silence.
  - On Windows Server 2022 also `alternate_screen`, insert mode (`CSI 4 h`)
    and colours written with colons (`38:2::10:20:30`). That console shows
    what is on the alternate screen and does not say that it is one, so the
    method is false all the time. The console of Server 2025 has all three.
  - On Windows Server 2022 also the mouse of an application that uses
    crossterm. The application asks for it with a console call, and that
    console does not pass it on: `mouse_mode` stays `None`, and `click`, `drag`
    and `scroll` refuse to send. A report that the test writes itself still
    arrives: `send_str("\x1b[<0;11;6M\x1b[<0;11;6m")` is a click at column 10,
    row 5. An application that writes the mouse modes itself, and reads its
    input as escape sequences, has the mouse there too.
- **With Microsoft's newer console: what Linux and macOS have, without what
  Windows has not.** It sends the output as the application wrote it, with
  frames, pictures, modes and questions. The next point is what remains.
- **What Windows does not have, with either console:**
  - `Terminal::signal`. Windows has no signals.
  - How much typed input an application left unread, and whether a send that
    ran out of time went to one that reads slowly or to one that stopped. The
    console takes typed input whether or not the application reads it, so the
    error says only that the input was still going in.
  - An application that closes its terminal and goes on. The console stays
    open until the test ends, so no wait ends with `Error::Eof` before the
    application has exited.
  - Bytes that are not UTF-8. Rust's standard output writes U+FFFD for them
    since Rust 1.101 and refused them before, and it keeps half a character
    until the rest of it is written.
  - A typed tab that is echoed as a tab: the console echoes spaces. And
    crossterm has no paste event there, so a paste arrives as keys.
  - Every cell of a `drag`, for an application that uses crossterm. The
    console puts moves of the mouse together that the application has not read
    yet. So it can hear the press, a move to the last cell and the release,
    and nothing of the cells on the way. If those matter, use `mouse_down`,
    `mouse_move` and `mouse_up`, and wait for the effect of each move.
  - The three mouse modes that crossterm asks for. On Windows the console asks
    in its place, and for `CSI ? 1003 h` alone. `mouse_mode` is `AnyMotion` as
    on Linux and macOS, but `mouse_modes` has one mode where it has three
    there, and so has a screen saved as JSON.
  - Typed control characters from U+0080 to U+009F. Windows' own console
    drops them all on Server 2025. On Server 2022 it takes five of them,
    U+0090, U+0098 and U+009D to U+009F, for the start of a control string,
    as the newer console does, and the application does not get what is typed
    behind one. A mouse report in the UTF-8 encoding, mode 1005, has such a
    character for each column and row from 96 to 127, counted from 1.
- **With Windows' own console, the last of several inputs can wait for the
  next one.** A test sends several keys close together, a call for each, and
  an application that reads its input as text gets the last one only once more
  is typed. On Server 2025 that happened in 45 of 31,119 rounds of five keys
  or mouse events. It never did where all five went in one write, nor with an
  application that uses crossterm, which reads events and not text (20,944
  and 23,756 rounds). So send a text with one `send_str`, and wait for the
  effect of a key before the next. The newer console holds nothing back.
- **With Windows' own console, a wait after a resize must name something only
  the new layout has.** It repaints the screen itself after a resize, with the
  text from before it, so output that draws arrives even when the application
  draws nothing, and a predicate the content from before the resize satisfies
  passes on that repaint. Measured on `windows-latest` (run 45393517904):
  `resize_and_wait` with `contains("READY")`, against a program that ignores
  the resize, returned on the text it had drawn before, where Linux and macOS
  time out. So the predicate has to tell the layouts apart — the size as the
  program reports it, or text that needs the new width, never `Screen::size`,
  which is new at once. Microsoft's newer console repaints nothing, and there
  `resize_and_wait` keeps the old screen from answering as it does on Linux
  and macOS.
- **With Windows' own console, `wait_stable` takes 25 ms without output for a
  pause**, and so do `snapshot_after` and `assert_screen_snapshot!`, where 2 ms
  are one everywhere else. What arrives is what the console draws, and it
  draws a repaint in two goes or more, up to 26 ms apart (measured on Windows
  Server 2022 and 2025). An unchanging screen repainted
  every 50 ms settles that way, and hardly ever did before, with every
  first part taken for a change. The price is that a picture shown for 20
  ms between longer showings of another is not a change either. A screen
  repainted every 33 ms leaves no such pause and did not settle on an idle
  machine, and DEC 2026 updates do not help, as the console ends each before
  what was drawn in it. Two pictures in turn faster than it draws can
  settle: it shows either, by chance the same for a while.
- **With Microsoft's newer console, `wait_exit` does not wait for a helper.**
  A program can leave one behind that writes to its terminal once the program
  has exited. On Linux and macOS, and with Windows' own console, such a helper
  has half a second. Here nothing says that it is there, and the wait ends
  after a tenth of a second (#978). If a test needs the helper's text, have
  the program stay until `wait_until` has seen it.
- **With Microsoft's newer console and `answer_queries(false)`, an application
  can wait half a second after a resize.** When it asks Windows for the size
  of its window or for the cursor, the console first asks the terminal where
  the cursor is, `CSI 6 n`. termlens cannot tell that question from one of the
  application's, so it leaves it unanswered too, and the console goes on
  without the answer after half a second.
- **On a busy Windows machine a console may never start.** This is a known
  fault of Microsoft's newer one
  ([reported](https://redirect.github.com/microsoft/terminal/issues/20970),
  still open): when hundreds start under heavy load, a few never send a
  byte. The program does not start then, and a wait runs out on an empty
  screen. termlens cannot prevent it, but the error says "the Windows console
  has sent nothing at all". Run the test again, and fewer at a time if it
  comes back.
- **`termlens inspect` on Windows learns of an exit from the reap, not the
  terminal.** No console reports the terminal closing, so a program that
  has just exited ends inspect's wait by the silence window rather than an
  EOF, and inspect then gives the reap 2 s (500 ms elsewhere) before its
  trailer calls the program still running. A program whose exit status
  lands later than that after its last output reads
  `still running (killed on exit)`, and a program that really is still
  running — any TUI — waits those 2 s before it is killed. The same holds
  for `examples/inspect.rs` (#501).

## Process lifetime and Unicode

- A child that writes and exits within its first milliseconds can lose
  output to the OS PTY teardown (macOS especially). Long-lived TUIs are
  unaffected; for run-and-exit programs, end the script with a `read` and
  release it after asserting — see the "instant-exit caveat" in
  [DESIGN.md](DESIGN.md).
- **After `wait_exit`, `Drop` signals nothing** (Unix). `Drop` stops the
  program's whole process group, a helper that ignores SIGHUP included,
  but only while the program is unreaped: once a wait has reaped it, or
  the kernel has before the drop (SIGCHLD ignored), the group's id may be
  another process's. A helper still running in the group then runs on.
  Stop it before the program exits, or have it leave the group with
  `setsid` if it is meant to outlive the terminal (#714). Its terminal does
  not: the drop closes the PTY, as closing a terminal window does, so what
  such a helper writes afterwards has to go elsewhere (#917). On macOS that
  takes a test process with fewer than 1,024 files open, which is all its
  `select(2)` can ask about: past that a dropped terminal such a helper
  keeps open is closed as the helper writes or exits. A program still
  running at the drop is the other case: where SIGCHLD is ignored, the
  drop's hang-up ends it and the kernel reaps it at once. What was there
  before the hang-up is killed all the same, since it keeps the group's id
  from being reused (#774). On Linux, a helper that the program starts only
  as it is hung up is left alone there, because nothing tells its group from
  another program's (#1009).
- **A hang-up handler has 200 ms at the drop** (Unix). `Drop` hangs the
  program and its helpers up and kills what still runs 200 ms later, so a
  program that saves its state on SIGHUP and needs longer is cut off in
  the middle. Have it quit and `wait_exit` for it before the drop. A
  helper that ignores the hang-up makes the drop take those 200 ms (#920),
  and so does one that the handler starts to save the state (#1009).
- **A program that the test may not signal can outlive the drop** (Unix). One
  that `sudo` started belongs to another user. The drop closes its terminal,
  which hangs it up. If it ignores that, the drop gives up after two seconds,
  and the program runs on. Have such a program quit before the drop (#1000).
- **Off Linux, a job in a process group of its own outlives the drop.** A
  shell with job control (an interactive one, or `sh` after `set -m`)
  starts each job in a group of its own in the program's session. On
  Linux `Drop` finds the session's groups in `/proc` and kills them too;
  on macOS and the other Unixes it stops the program's own group only, so
  such a job that ignores SIGHUP runs on, on a PTY nobody holds. End the
  jobs before the drop (`kill %1`, or `exit` twice at a bash prompt), or
  start the shell without job control (#835).
- **On Linux, a job in a process group of its own can outlive the drop in two
  cases** (#1009). One forks every few milliseconds and takes a new group
  each time: it is often gone when the drop asks about it, and its successor
  was not listed yet. The other runs in a container with process numbers of
  its own that shows the `/proc` of the system outside: the drop finds it
  only if its number happens to be in use outside too. Mount a `/proc` for
  the container, or end such a job before the drop.
- Exotic grapheme clusters render as the emulator renders them, whose source
  is that of the crate `vt100`; the unicode-torture fixture pins the current
  behaviour.
- **How wide a character is depends on the `unicode-width` in your lock
  file**, and termlens takes any 0.2. `ratatui` 0.29 allows 0.2.0 only, where
  1,487 characters have another width than in 0.2.3: the trigrams ☰ to ☷
  (U+2630 to U+2637), for example, take one column there and two since 0.2.2.
  The program and termlens then use the same version and agree. A saved
  screen with such a character can change when the version does (#987).
- **A needle matches whole cells, which is not always what a reader calls
  one character.** `contains`, `find`, `locate` and `mask_matching` find no
  `e` in `é`, and no consonant under a Thai vowel sign (#983). But a cell
  holds one character that has a width and the marks behind it, and a flag
  or a family emoji takes several cells, so its parts are found: the first
  person of a family, or the first letter of a flag. A mark by itself is
  found nowhere; `text().contains(..)` looks for code points.
- **A pattern reads characters, not cells.** The `regex` methods fold the
  row and the pattern's literal runs to NFC (#847) and compare what is then
  there: `q` matches `q` with U+0353 under it, because Unicode has no single
  character for the two, and a presentation selector (U+FE0F) has to be in
  the pattern. A pattern that keeps a base and a mark apart, under a
  quantifier (`e\u{301}?`) or in a class, cannot match the one character
  that NFC joins them into.
- **A saved text screen from before 0.11.7 can read a VS16 emoji a column
  too wide.** Releases up to 0.11.6 drew `⚠️` and other emoji with a
  presentation selector (U+FE0F) one column wide; later ones draw two,
  and the text format does not say which wrote a file. `Screen::parse`
  reads a row two columns wide whenever it fits, so on an old row with
  room after the emoji every cell after it is one column right of where
  it was drawn, and the `styles:` spans and the cursor, which keep their
  columns, land one character left of what they marked (#723). The file
  still parses and renders back as written. The JSON twin (`serde`)
  holds the columns its writer drew; keep that where they matter.
- **A saved text screen from before 0.11.7 can read a stranded wide
  character as a whole one, or take the wrong one as stranded.** Releases
  up to 0.11.6 narrowed a row by cutting it, so a wide character a resize
  cut kept one column, and the text format does not say which one did.
  `Screen::parse` reads a row whole whenever it fits, so `abcd東` written
  after a resize to 5 columns and back to 8, with nothing redrawn, reads
  `東` with both its columns where the writer had it stranded before a
  blank: the JSON twin and the text differ in that one cell, and
  `termlens diff` of the two exits 1. A row that only fits with some wide
  characters at one column reads with the leftmost stranded, though never
  one in the first column while another reading fits, since no resize
  strands that one (#782); where the writer had stranded a later one and
  left an earlier one whole, the cells, `styles:` spans and cursor between
  the two read a column off. The file still parses and renders back as
  written. The JSON twin holds the flags its writer had; keep that where
  they matter. Every rendering draws a stranded character as the one
  blank its column holds, the SVG excepted (#781).
