# The source of `vt100`, carried inside termlens

[`vt100`](https://crates.io/crates/vt100/0.18.1) is the crate that reads what a
terminal program writes and keeps the screen it draws. Jesse Luehrs wrote it.

This folder holds the source of its version 0.18.1, and termlens is built with
it. Its licence, MIT, is in
[`LICENSE`](https://github.com/vyncint/termlens/blob/main/crates/termlens/src/vt/LICENSE).
The folder's first commit holds the files as crates.io serves them, not one
byte changed.
[DESIGN.md](https://github.com/vyncint/termlens/blob/v0.11.16/docs/DESIGN.md)
section 4 says why termlens carries a copy.

## What was changed

- The files are formatted like the rest of this repository. `lib.rs` is called
  `mod.rs`, and paths begin with `super::` and `std::`, not with `crate::` and
  `alloc::`.
- What termlens never calls is gone: the mouse modes, the cursor's style, the
  keypad mode, the title, the bell and the clipboard, all of which
  `src/emu/seq.rs` keeps track of, and everything that writes a screen as
  escape sequences.
- Blink, conceal and strikethrough are attributes of a cell, where the crate
  hands them to `unhandled_csi`.
- Every kind of underline is one: `CSI 21 m`, and `CSI 4:1 m` to `4:5`, which
  `CSI 4:0 m` ends. The crate knows `CSI 4 m` alone.
- Line wrap can be switched off (`CSI ? 7 l`). A character that comes when the
  row is full then takes the place of the last one there. The crate has no such
  mode and hands the sequence to `unhandled_csi`.
- The end of swapped colours (`CSI ? 5 l` after `CSI ? 5 h`) is a visual bell. For
  the crate that is `ESC g` alone.
- `IND` (`ESC D`), `NEL` (`ESC E`), `HPR` (`CSI a`), `VPR` (`CSI e`) and `DECALN`
  (`ESC # 8`) are carried out. The crate has none of them.
- In new line mode (`CSI 20 h`) a line feed goes to the start of the next row. The
  crate has no such mode.
- A colour that is cut short or malformed (`CSI 48 m`) is handed to
  `unhandled_csi`, where the crate drops it without a word. The end of an
  attribute that no cell has here, such as `CSI 59 m`, is not.
- Every control but SGR that has a number with a sub-parameter (`CSI 2:3 H`) is
  handed to `unhandled_csi` too. The crate carries it out by the number before
  the colon.
- So is a request for another size of the window (`CSI 8 ; 24 t`). The crate has a
  callback for it, and fills in the size there is where it names none.
- `attrs` and `set_attrs` read and set the colours and attributes of the text
  drawn next.
- Bold and dim are two attributes. In the crate each puts the other out.
- The grid clears as xterm does. An erase keeps the colours in force alone, and
  what a scroll, an insert or a delete brings in has them too. Of a wide
  character that is cut in two no half is left. The crate keeps all attributes
  in an erase and none in a new row, and leaves half a character in places.
- `IL` and `DL` move the cursor to the left margin, and lines that are deleted
  from the top of the main screen go to the history, as in xterm.
- Insert mode (`CSI 4 h`) is carried out. The crate has none.
- When a row is full, the cursor stays on its last column, and a flag says that
  the next character starts the row below. What ends that in xterm ends it here.
  The crate has the cursor one column further, where an erase finds nothing.
- A row is marked as going on in the next one wherever a character goes there,
  also a wide one that leaves the last column empty. The mark stays through an
  insertion, a resize and an erase from the left. A deletion, an erase to the
  right and the clearing of whole rows take it away. The crate marks fewer rows
  and takes the mark away for more. For `CSI 2 K` alone this module goes with the
  crate: xterm keeps the mark of a row that is erased as a whole.
- The cursor, the scroll region and origin mode belong to the terminal, and each
  screen has a saved cursor with its attributes. In the crate each screen has
  its own of the first three, and both have one save for the attributes.
- The margins stop a cursor that moves towards them, also from outside. A scroll
  region needs two rows, and setting it goes to the top left corner. `VPA`
  counts rows from the top margin under origin mode.
- `IND`, `NEL` and the soft reset (`CSI ! p`) are carried out. The crate hands
  them over.
- `CSI s` and `CSI ? 1048 h` save the cursor as `ESC 7` does, and `CSI u` and
  `CSI ? 1048 l` restore it as `ESC 8` does. The crate hands them over. With a
  number `CSI s` and `CSI u` are other sequences, and handed over here as well.
- `CSI ? 1047 h` goes to the alternate screen as `CSI ? 47 h` does, and
  `CSI ? 1047 l` clears that screen and goes back. The crate hands both over.
- A resize ends origin mode, keeps a wrap that is to come, and leaves a saved
  cursor that is off the screen until it is restored. A taller screen takes back
  the rows that its history holds, and the crate a blank one for each row that
  the history has dropped.
- The history is the main screen's, and can be read and erased (`CSI 3 J`) while
  the alternate screen is up.
- U+FE0F behind the last character of a row moves it to the next one when it
  becomes wide, also where the screen has to scroll for it. The crate loses it
  there, and then panics. And a character that is wide stays so behind U+FE0E and
  U+FE0F, where the crate makes it narrow and leaves its second half alone.
- The cells of a row are in `cells.rs`, with the row that the last snapshot
  made of them. Each change of a cell drops that row, and `shown` makes it
  again, so a snapshot reads only what has changed.
- Characters one column wide are put by as they come, and `draw_run` draws them
  together as far as they fit into a row. The crate draws one after the other.
- `repeat` draws a character as often as `CSI n b` says, which the crate does one
  by one. Rows that would only push one like them off the screen are counted.
- `rows` gives the rows on the screen, and `scrollback_from` those of the
  history. The crate shows its history only through a view that has to be moved,
  and moving it widens the rows in it.
- `on_scroll` says that a row was dropped and from which screen, no longer what
  was in it.
- `upstream.rs` is new. It is a test that feeds this copy and the published
  crate the same bytes and compares all that they show. `rules.rs` tests where
  the two differ on purpose, rule by rule, with the place in xterm's source.

To see the differences, run `cargo fetch --locked` and then:

```sh
cp -r ~/.cargo/registry/src/index.crates.io-*/vt100-0.18.1/src /tmp/vt100
cd /tmp/vt100
sed -i.orig 's/crate::/super::/g; s/alloc::/std::/g' *.rs && rm *.orig
mv lib.rs mod.rs
rustfmt --edition 2021 mod.rs
cd -
diff -r /tmp/vt100 crates/termlens/src/vt
```

## When `vt100` has a new version

The crate stays a dev-dependency, so Dependabot opens a pull request for a new
version. The tests in `upstream.rs` then say whether it draws anything
differently:

```sh
cargo test -p termlens --lib vt::upstream -- --include-ignored
```

Read what upstream changed, and carry over what is a repair. A difference that
is meant to stay needs a line in the list above.
