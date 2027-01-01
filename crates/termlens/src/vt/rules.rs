//! Where the module follows xterm and the crate it was copied from does not:
//! one test for each rule, with the function of xterm 407 that it is from. What
//! both do alike is compared in `upstream.rs`.

use core::num::NonZeroU16;

use super::{Attrs, Parser, Screen};

/// What happens to a terminal, in order.
#[derive(Clone, Copy, Debug)]
enum Step {
    Feed(&'static str),
    /// To so many rows and columns.
    Resize(u16, u16),
}
use Step::{Feed, Resize};

struct Silent;

impl super::Callbacks for Silent {}

/// A terminal with a history of four rows, after `steps`. Byte by byte they
/// have to come to the same.
fn after(rows: u16, cols: u16, steps: &[Step]) -> Parser<Silent> {
    let nz = |n| NonZeroU16::new(n).expect("a size above 0");
    let run = |at_once: bool| {
        let mut parser = Parser::new_with_callbacks(nz(rows), nz(cols), 4, Silent);
        for step in steps {
            match *step {
                Feed(bytes) if at_once => parser.process(bytes.as_bytes()),
                Feed(bytes) => bytes.bytes().for_each(|byte| parser.process(&[byte])),
                Resize(rows, cols) => parser.set_size(nz(rows), nz(cols)),
            }
        }
        parser
    };
    let (whole, bytewise) = (run(true), run(false));
    assert_eq!(
        format!("{:?}", whole.screen()),
        format!("{:?}", bytewise.screen()),
        "{steps:?}"
    );
    whole
}

/// The rows from the top, each without the blanks at its end.
fn text(screen: &Screen) -> String {
    let rows = screen
        .rows()
        .map(|row| row.contents().trim_end().to_owned());
    rows.collect::<Vec<_>>().join("|")
}

fn history(screen: &Screen) -> String {
    let rows = screen.scrollback_from(0);
    let rows = rows.map(|row| row.contents().trim_end().to_owned());
    rows.collect::<Vec<_>>().join("|")
}

/// For each row a `+` when its line goes on in the next one, and a `-` when it
/// ends there.
fn marks<'a>(rows: impl Iterator<Item = &'a super::Row>) -> String {
    rows.map(|row| if row.wrapped() { '+' } else { '-' })
        .collect()
}

/// A character in the last column leaves the cursor there, and the next one
/// starts the row below (`WriteText`, util.c, which sets `do_wrap`). What moves
/// the cursor, erases or shifts cells calls `ResetWrap` and goes on from the
/// last column.
#[test]
fn what_moves_or_erases_ends_a_wrap_to_come_from_the_last_column() {
    for (sequence, cursor) in [
        ("\x1b[A", (0, 4)),
        ("\x1b[9A", (0, 4)),
        ("\x1b[B", (2, 4)),
        ("\x1b[C", (1, 4)),
        ("\x1b[D", (1, 3)),
        ("\x1b[2D", (1, 2)),
        ("\x1b[9D", (1, 0)),
        ("\x1b[E", (2, 0)),
        ("\x1b[F", (0, 0)),
        ("\x1b[G", (1, 0)),
        ("\x1b[5G", (1, 4)),
        ("\x1b[5`", (1, 4)),
        ("\x1b[H", (0, 0)),
        ("\x1b[2;5f", (1, 4)),
        ("\x1b[2d", (1, 4)),
        ("\x1b[3d", (2, 4)),
        ("\x1b[2;3r", (0, 0)),
        ("\x1b[?6h", (0, 0)),
        ("\x1b[?6l", (0, 0)),
        ("\r", (1, 0)),
        ("\x08", (1, 3)),
        ("\n", (2, 4)),
        ("\x0b", (2, 4)),
        ("\x0c", (2, 4)),
        ("\x1bD", (2, 4)),
        ("\x1bE", (2, 0)),
        ("\x1bM", (0, 4)),
        ("\x1b[@", (1, 4)),
        ("\x1b[P", (1, 4)),
        ("\x1b[X", (1, 4)),
        ("\x1b[J", (1, 4)),
        ("\x1b[1J", (1, 4)),
        ("\x1b[2J", (1, 4)),
        ("\x1b[?J", (1, 4)),
        ("\x1b[K", (1, 4)),
        ("\x1b[1K", (1, 4)),
        ("\x1b[2K", (1, 4)),
        ("\x1b[?2K", (1, 4)),
        ("\x1b[L", (1, 0)),
        ("\x1b[M", (1, 0)),
        // Nothing was saved, and that has no wrap to come.
        ("\x1b8", (0, 0)),
        ("\x1b[u", (0, 0)),
        ("\x1b[?1048l", (0, 0)),
        // The alternate screen is cleared before it is left.
        ("\x1b[?47h\x1b[?1047l", (1, 4)),
        ("\x1bc", (0, 0)),
    ] {
        let parser = after(4, 5, &[Feed("\x1b[2Habcde"), Feed(sequence)]);
        let screen = parser.screen();
        let now = (screen.cursor_position(), screen.wrap_next());
        assert_eq!(now, (cursor, false), "{sequence:?}");
    }
    // At a margin the region scrolls instead, and the wrap is over all the same
    // (`xtermIndex`, util.c; `RevIndex`, cursor.c).
    for (row, sequence) in [(1, "\x1bM"), (4, "\n"), (4, "\x0c"), (4, "\x1bD")] {
        let at = if row == 1 {
            "\x1b[1Habcde"
        } else {
            "\x1b[4Habcde"
        };
        let parser = after(4, 5, &[Feed(at), Feed(sequence)]);
        let screen = parser.screen();
        let now = (screen.cursor_position(), screen.wrap_next());
        assert_eq!(now, ((row - 1, 4), false), "{sequence:?} in row {row}");
    }
    // The cells change from the last column on too.
    for (sequence, row) in [
        ("\x1b[@", "abcd"),
        ("\x1b[P", "abcd"),
        ("\x1b[X", "abcd"),
        ("\x1b[K", "abcd"),
        ("\x1b[J", "abcd"),
        ("\x1b[1K", ""),
        ("\x1b[D\x1b[X", "abc e"),
    ] {
        let parser = after(1, 5, &[Feed("abcde"), Feed(sequence)]);
        assert_eq!(text(parser.screen()), row, "{sequence:?}");
    }
}

/// A scroll, a tab, a save and a mode do not call `ResetWrap`, and `IL` and `DL`
/// do nothing outside the region. `SwitchBufs` (charproc.c) and `ScreenResize`
/// (screen.c) leave the flag as well.
#[test]
fn what_leaves_the_cursor_leaves_a_wrap_to_come() {
    for steps in [
        &[Feed("\x1b[2Habcde\x1b[S")][..],
        &[Feed("\x1b[2Habcde\x1b[T")],
        &[Feed("\x1b[2Habcde\x1b[3J")],
        &[Feed("\x1b[2Habcde\t")],
        &[Feed("\x1b[2Habcde\x07\x1b[1;31m\x1b[5 q\x1b]2;title\x07")],
        &[Feed("\x1b[2Habcde\x1b[4h\x1b[?1h\x1b[?25l\x1b[?2004h")],
        &[Feed("\x1b[2Habcde\x1b7")],
        &[Feed("\x1b[2Habcde\x1b7\x1b[H\x1b[2J\x1b8")],
        &[Feed("\x1b[2Habcde\x1b[s\x1b[H\x1b[2J\x1b[u")],
        &[Feed("\x1b[2Habcde\x1b[?1048h\x1b[H\x1b[2J\x1b[?1048l")],
        &[Feed("\x1b[2Habcde\x1b[!p")],
        &[Feed("\x1b[2Habcde\x1b[?47h")],
        &[Feed("\x1b[2Habcde\x1b[?47h\x1b[?47l")],
        &[Feed("\x1b[2Habcde\x1b[?1047h")],
        &[Feed("\x1b[2Habcde\x1b[?1047h\x1b[?47l")],
        // On the main screen this clears nothing, and ends nothing.
        &[Feed("\x1b[2Habcde\x1b[?1047l")],
        &[Feed("\x1b[2Habcde\x1b[?1049hx\x1b[?1049l")],
        &[Feed("\x1b[3;4r\x1b[2Habcde\x1b[L\x1b[M")],
        &[Feed("\x1b[2Habcde"), Resize(5, 5)],
        &[Feed("\x1b[2Habcde"), Resize(3, 5)],
        &[Feed("\x1b[2Habcde"), Resize(4, 3)],
        &[Feed("\x1b[2Habcde"), Resize(4, 7)],
        &[
            Feed("\x1b[2Habcde"),
            Resize(5, 7),
            Resize(3, 9),
            Resize(4, 5),
        ],
    ] {
        let parser = after(4, 5, steps);
        let screen = parser.screen();
        assert_eq!(screen.cursor_position().0, 1, "{steps:?}");
        assert!(screen.wrap_next(), "{steps:?}");
        let parser = after(4, 5, &[steps, &[Feed("X")]].concat());
        let screen = parser.screen();
        assert_eq!(screen.cell(2, 0).unwrap().contents(), "X", "{steps:?}");
        assert_eq!(screen.cursor_position(), (2, 1), "{steps:?}");
    }
    // The row that a wider screen gives back has room again, and the next
    // character starts the row below all the same.
    let parser = after(3, 5, &[Feed("abcde"), Resize(3, 8), Feed("X")]);
    assert_eq!(text(parser.screen()), "abcde|X|");
    // `place_cursor` is how a tab moves, back too, and after it the same holds.
    let mut parser = after(3, 5, &[Feed("abcde")]);
    parser.screen_mut().place_cursor((0, 1));
    assert_eq!(parser.screen().cursor_position(), (0, 1));
    parser.process(b"X");
    assert_eq!(text(parser.screen()), "abcde|X|");
    parser.screen_mut().place_cursor((9, 9));
    assert_eq!(parser.screen().cursor_position(), (2, 4));
}

/// A margin stops a cursor that moves towards it, also from the other side of
/// the region, and one that is past it already goes as far as the screen
/// (`CursorUp` and `CursorDown`, cursor.c). Only at the margin itself does a
/// line feed or `RI` scroll (`xtermIndex`, util.c, and `RevIndex`, cursor.c).
#[test]
fn the_margins_stop_what_moves_towards_them() {
    // Six rows, and the region is the three from row 1 on. By the row that the
    // cursor is on: where many steps up and many down lead, and `RI` and a line
    // feed, and what those two scroll.
    const STILL: &str = "a|b|c|d|e|f";
    const DOWN: &str = "a||b|c|e|f";
    const UP: &str = "a|c|d||e|f";
    for (from, up, down, (reverse, reversed), (feed, fed)) in [
        ("\x1b[1;2H", 0, 3, (0, STILL), (1, STILL)),
        ("\x1b[2;2H", 1, 3, (1, DOWN), (2, STILL)),
        ("\x1b[3;2H", 1, 3, (1, STILL), (3, STILL)),
        ("\x1b[4;2H", 1, 3, (2, STILL), (3, UP)),
        ("\x1b[5;2H", 1, 5, (3, STILL), (5, STILL)),
        ("\x1b[6;2H", 1, 5, (4, STILL), (5, STILL)),
    ] {
        for (sequence, cursor, rows) in [
            ("\x1b[9A", (up, 1), STILL),
            ("\x1b[9B", (down, 1), STILL),
            ("\x1b[9F", (up, 0), STILL),
            ("\x1b[9E", (down, 0), STILL),
            ("\x1bM", (reverse, 1), reversed),
            ("\n", (feed, 1), fed),
            ("\x1bD", (feed, 1), fed),
            ("\x1bE", (feed, 0), fed),
        ] {
            let screen = [
                Feed("a\r\nb\r\nc\r\nd\r\ne\r\nf\x1b[2;4r"),
                Feed(from),
                Feed(sequence),
            ];
            let parser = after(6, 4, &screen);
            let now = (parser.screen().cursor_position(), text(parser.screen()));
            assert_eq!(now, (cursor, rows.to_owned()), "{from:?} {sequence:?}");
        }
    }
}

/// `CSI r` needs a last row below the first. It then goes to the first row of
/// the screen, and under origin mode to the region's. Otherwise it does nothing
/// at all (`CASE_DECSTBM`, charproc.c 4773).
#[test]
fn a_region_is_set_with_the_cursor_or_not_at_all() {
    for (sequence, region, cursor) in [
        ("\x1b[2;4r", (1, 3), (0, 0)),
        ("\x1b[4r", (3, 5), (0, 0)),
        ("\x1b[;3r", (0, 2), (0, 0)),
        ("\x1b[2;99r", (1, 5), (0, 0)),
        ("\x1b[r", (0, 5), (0, 0)),
        ("\x1b[4;4r", (2, 4), (3, 2)),
        ("\x1b[4;2r", (2, 4), (3, 2)),
        ("\x1b[6r", (2, 4), (3, 2)),
        ("\x1b[9;12r", (2, 4), (3, 2)),
    ] {
        let parser = after(6, 4, &[Feed("\x1b[3;5r\x1b[4;3H"), Feed(sequence)]);
        let screen = parser.screen();
        let now = (screen.scroll_region(), screen.cursor_position());
        assert_eq!(now, (region, cursor), "{sequence:?}");
    }
}

/// Under origin mode the rows that the application names count from the top
/// margin and end at the bottom one (`CursorSet`, cursor.c 62). To switch it on
/// or off goes to the first of them.
#[test]
fn origin_mode_counts_rows_from_the_top_margin() {
    for (sequence, cursor) in [
        ("", (1, 0)),
        ("\x1b[2;3H", (2, 2)),
        ("\x1b[9;9H", (3, 3)),
        ("\x1b[;2H\x1b[3d", (3, 1)),
        ("\x1b[;2H\x1b[9d", (3, 1)),
        ("\x1b[2;3H\x1b[G", (2, 0)),
        ("\x1b[3;5r", (2, 0)),
        ("\x1b[r", (0, 0)),
        ("\x1b[3H\x1b[?6h", (1, 0)),
        ("\x1b[3H\x1b[?6l", (0, 0)),
        ("\x1b[?6l\x1b[3H", (2, 0)),
    ] {
        let parser = after(6, 4, &[Feed("\x1b[2;4r\x1b[?6h"), Feed(sequence)]);
        let screen = parser.screen();
        assert_eq!(screen.cursor_position(), cursor, "{sequence:?}");
    }
}

/// How many rows went, and which of them from the alternate screen.
#[derive(Default)]
struct Dropped([usize; 2]);

impl super::Callbacks for Dropped {
    fn on_scroll(&mut self, alternate_screen: bool) {
        self.0[usize::from(alternate_screen)] += 1;
    }
}

/// `REP` draws a character as if it came so often (`CASE_REP`, charproc.c
/// 6152), however many rows that fills.
#[test]
fn a_repeated_character_leaves_what_as_many_leave() {
    let nz = |n| NonZeroU16::new(n).expect("a size above 0");
    let all = |screen: &Screen| {
        let row = |row: &super::Row| (row.cells().to_vec(), row.wrapped(), row.width());
        (
            screen.rows().map(row).collect::<Vec<_>>(),
            screen.scrollback_from(0).map(row).collect::<Vec<_>>(),
            (screen.cursor_position(), screen.wrap_next()),
        )
    };
    for (rows, cols) in [(1, 1), (1, 3), (2, 2), (3, 1), (4, 3), (4, 5)] {
        // Every row is full, and two are in the history.
        let old = ('A'..='Z').cycle().take(usize::from((rows + 2) * cols));
        let old = old.collect::<String>();
        for begun in [
            "",
            "\x1b[H\x1b[44m",
            "\x1b[2;2H\x1b[4h",
            "\x1b[2;3r",
            "\x1b[2;3r\x1b[2;2H",
            "\x1b[1;2r\x1b[2H",
            "\x1b[1;2r\x1b[9H",
            "\x1b[1;2r\x1b[9H\x1b[4h",
            "\x1b[?1049h",
            // Without line wrap.
            "\x1b[2;2H\x1b[?7l",
            "\x1b[9;9H\x1b[?7l\x1b[4h",
        ] {
            for c in ['x', '\u{6f22}'] {
                let new = |history| {
                    let callbacks = Dropped::default();
                    let mut parser =
                        Parser::new_with_callbacks(nz(rows), nz(cols), history, callbacks);
                    parser.process(format!("{old}{begun}").as_bytes());
                    parser
                };
                for history in [0, 3] {
                    let mut written = new(history);
                    for count in 1..=(2 * rows + 5) * cols {
                        written.process(c.to_string().as_bytes());
                        let mut repeated = new(history);
                        repeated.repeat(c, count);
                        let what = format!("{rows}x{cols} {begun:?} {c} {count} {history}");
                        assert!(all(repeated.screen()) == all(written.screen()), "{what}");
                        let dropped = [&repeated, &written].map(|p| p.callbacks().0);
                        assert_eq!(dropped[0], dropped[1], "{what}");
                    }
                }
            }
        }
    }
}

/// One that has no column of its own is not repeated at all.
#[test]
fn a_mark_is_not_repeated() {
    let mut parser = after(2, 5, &[Feed("e\u{301}")]);
    parser.repeat('\u{301}', 3);
    assert_eq!(text(parser.screen()), "e\u{301}|");
    assert_eq!(parser.screen().cursor_position(), (0, 1));
}

/// And it takes no more time than to fill the screen a few times.
#[test]
fn a_repeated_character_is_not_drawn_more_often_than_the_screen_shows() {
    let nz = |n| NonZeroU16::new(n).expect("a size above 0");
    let size = super::grid::Size {
        rows: nz(4),
        cols: nz(5),
    };
    let mut screen = super::screen::WrappedScreen {
        screen: Screen::new(size, 0),
        callbacks: Dropped::default(),
        run: Vec::new(),
    };
    screen.repeat('x', u16::MAX);
    assert!(screen.run.capacity() <= 64, "{}", screen.run.capacity());
    assert_eq!(screen.callbacks.0, [65_535 / 5 - 4, 0]);
}

/// The sequences that were handed over, as they came.
#[derive(Default)]
struct HandedOver(Vec<String>);

impl super::Callbacks for HandedOver {
    fn unhandled_csi(
        &mut self,
        _: &mut Screen,
        first: Option<u8>,
        second: Option<u8>,
        params: &[&[u16]],
        fin: char,
    ) {
        let collected = [first, second].map(|byte| byte.map_or('-', char::from));
        self.0.push(format!("{collected:?} {params:?} {fin}"));
    }
}

/// A number with a colon behind it is for SGR alone. Any other control with one
/// is left out and handed over, as xterm means to do (charproc.c 3486).
#[test]
fn a_sub_parameter_leaves_out_every_control_but_sgr() {
    let nz = |n| NonZeroU16::new(n).expect("a size above 0");
    let new = || {
        let mut parser = Parser::new_with_callbacks(nz(4), nz(6), 4, HandedOver::default());
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n\x1b[2;3r\x1b7\x1b[1m\x1b[2;3Hab");
        parser
    };
    let untouched = format!("{:?}", new().screen());
    for fin in '@'..='~' {
        for (begin, between, collected) in [
            ("", "", "['-', '-']"),
            ("?", "", "['?', '-']"),
            ("", "!", "['!', '-']"),
            ("?", "$", "['?', '$']"),
        ] {
            if fin == 'm' && begin.is_empty() && between.is_empty() {
                continue;
            }
            for (params, read) in [
                ("2:1", "[[2, 1]]"),
                ("1;4:0", "[[1], [4, 0]]"),
                ("47:1;25", "[[47, 1], [25]]"),
                (":", "[[0, 0]]"),
            ] {
                let mut parser = new();
                let sequence = format!("\x1b[{begin}{params}{between}{fin}");
                parser.process(sequence.as_bytes());
                assert_eq!(format!("{:?}", parser.screen()), untouched, "{sequence:?}");
                let handed_over = [format!("{collected} {read} {fin}")];
                assert_eq!(parser.callbacks().0, handed_over, "{sequence:?}");
            }
        }
    }
    // SGR goes on behind a number that means nothing to it.
    let mut parser = new();
    parser.process(b"\x1b[3;4:9;38:5:1m");
    let attrs = parser.screen().attrs();
    assert!(attrs.bold() && attrs.italic() && !attrs.underline());
    assert_eq!(attrs.fgcolor, super::Color::Idx(1));
    assert_eq!(parser.callbacks().0.len(), 1);
}

/// Bold and dim are two attributes. Each has a number that sets it, and one
/// number ends both (`CASE_SGR`, charproc.c 4356 to 4418).
#[test]
fn bold_and_dim_are_two_attributes() {
    for (sequence, bold, dim) in [
        ("\x1b[1m", true, false),
        ("\x1b[2m", false, true),
        ("\x1b[1;2m", true, true),
        ("\x1b[2;1m", true, true),
        ("\x1b[2m\x1b[1m", true, true),
        ("\x1b[1m\x1b[2m\x1b[22m", false, false),
        ("\x1b[2;22;1m", true, false),
        ("\x1b[1;22;2m", false, true),
        ("\x1b[1;2;0m", false, false),
        ("\x1b[1;2m\x1b7\x1b[22m\x1b8", true, true),
    ] {
        let parser = after(1, 4, &[Feed(sequence), Feed("a")]);
        let screen = parser.screen();
        let cell = &screen.rows().next().unwrap().cells()[0];
        assert_eq!((cell.bold(), cell.dim()), (bold, dim), "{sequence:?}");
        let attrs = screen.attrs();
        assert_eq!((attrs.bold(), attrs.dim()), (bold, dim), "{sequence:?}");
    }
}

/// `ESC 7` saves the position, a wrap to come, origin mode and the attributes,
/// for the screen on display alone. `ESC 8` brings them back onto the screen as
/// it is then (`CursorSave2` and `CursorRestoreFlags`, cursor.c).
#[test]
fn each_screen_has_a_saved_cursor_of_its_own() {
    for (steps, cursor, bold) in [
        // Nothing saved: the corner, and no attributes.
        (&[Feed("\x1b[1m\x1b[3;3H\x1b8")][..], (0, 0), false),
        (
            &[Feed("\x1b[1m\x1b[3;3H\x1b7\x1b[m\x1b[H\x1b8")],
            (2, 2),
            true,
        ),
        // The alternate screen has none yet, and the main screen's is kept.
        (
            &[Feed("\x1b[1m\x1b[3;3H\x1b7\x1b[?47h\x1b8")],
            (0, 0),
            false,
        ),
        (
            &[Feed(
                "\x1b[1m\x1b[3;3H\x1b7\x1b[?47h\x1b[m\x1b[2H\x1b7\x1b[?47l\x1b8",
            )],
            (2, 2),
            true,
        ),
        // `?1049h` saves the main screen's, and `?1049l` goes back to it.
        (
            &[Feed("\x1b[1m\x1b[3;3H\x1b[?1049h\x1b[m\x1b[2H\x1b[?1049l")],
            (2, 2),
            true,
        ),
        // When the alternate screen is up already it saves that one's.
        (
            &[Feed(
                "\x1b[3;3H\x1b7\x1b[?47h\x1b[1m\x1b[2;4H\x1b[?1049h\x1b[m\x1b[H\x1b8",
            )],
            (1, 3),
            true,
        ),
        // A screen that was smaller for a while does not change what is saved.
        (
            &[
                Feed("\x1b[2;4H\x1b7"),
                Resize(6, 2),
                Resize(6, 8),
                Feed("\x1b8"),
            ],
            (1, 3),
            false,
        ),
        (
            &[Feed("\x1b[2;4H\x1b7"), Resize(6, 2), Feed("\x1b8")],
            (1, 1),
            false,
        ),
        (
            &[Feed("\x1b[6H\x1b7\x1b[H"), Resize(2, 4), Feed("\x1b8")],
            (1, 0),
            false,
        ),
        // The bottom margin stops it under origin mode, the top one does not.
        (
            &[Feed("\x1b[3;5r\x1b[?6h\x1b[3H\x1b7\x1b[1;3r\x1b8")],
            (2, 0),
            false,
        ),
        (
            &[Feed("\x1b[1;5r\x1b[?6h\x1b7\x1b[3;5r\x1b8")],
            (0, 0),
            false,
        ),
        (&[Feed("\x1b[3;3H\x1b7\x1bc\x1b8")], (0, 0), false),
    ] {
        let parser = after(6, 4, steps);
        let screen = parser.screen();
        let now = (screen.cursor_position(), screen.attrs().bold());
        assert_eq!(now, (cursor, bold), "{steps:?}");
    }
    // Origin mode is the one saved, and off when nothing was.
    for (steps, origin) in [
        (&[Feed("\x1b[?6h\x1b7\x1b[?6l\x1b8")][..], true),
        (&[Feed("\x1b7\x1b[?6h\x1b8")], false),
        (&[Feed("\x1b[?6h\x1b8")], false),
    ] {
        let parser = after(6, 4, steps);
        assert_eq!(parser.screen().origin_mode(), origin, "{steps:?}");
    }
}

/// The terminal has one cursor, one scroll region and one origin mode, and a
/// switch of screens changes none of them (`SwitchBufs`, charproc.c 9564).
#[test]
fn both_screens_have_one_cursor_and_one_region() {
    for (sequence, cursor, region, origin) in [
        ("\x1b[2;4r\x1b[3;3H\x1b[?47h", (2, 2), (1, 3), false),
        ("\x1b[2;4r\x1b[3;3H\x1b[?1049h", (2, 2), (1, 3), false),
        (
            "\x1b[?47h\x1b[2;4r\x1b[3;3H\x1b[?47l",
            (2, 2),
            (1, 3),
            false,
        ),
        ("\x1b[2;4r\x1b[?6h\x1b[2;2H\x1b[?47h", (2, 1), (1, 3), true),
        (
            "\x1b[2;4r\x1b[?6h\x1b[2;2H\x1b[?1047h",
            (2, 1),
            (1, 3),
            true,
        ),
        (
            "\x1b[?1047h\x1b[2;4r\x1b[3;3H\x1b[?1047l",
            (2, 2),
            (1, 3),
            false,
        ),
        // `?1049l` restores the cursor and the origin mode, and not a region.
        (
            "\x1b[3;3H\x1b[?1049h\x1b[2;4r\x1b[?1049l",
            (2, 2),
            (1, 3),
            false,
        ),
        (
            "\x1b[3;3H\x1b[?1049h\x1b[2;4r\x1b[?6h\x1b[?1049l",
            (2, 2),
            (1, 3),
            false,
        ),
        // A list is carried out mode by mode.
        ("\x1b[2;4r\x1b[3;3H\x1b[?6;1049h", (1, 0), (1, 3), true),
        ("\x1b[2;4r\x1b[3;3H\x1b[?1049;6h", (1, 0), (1, 3), true),
        ("\x1b[?47h\x1b[3;3H\x1b[?47;6l", (0, 0), (0, 5), false),
        ("\x1b[?47h\x1b[3;3H\x1b[?6;47l", (0, 0), (0, 5), false),
        (
            "\x1b[3;3H\x1b[?1049h\x1b[H\x1b[?6;1049l",
            (2, 2),
            (0, 5),
            false,
        ),
        (
            "\x1b[3;3H\x1b[?1049h\x1b[H\x1b[?1049;6l",
            (0, 0),
            (0, 5),
            false,
        ),
        ("\x1b[3;3H\x1b[?47;1049h\x1b[H\x1b8", (2, 2), (0, 5), false),
        // The screen that a list has come to is the one whose cursor is saved.
        (
            "\x1b[3;3H\x1b[?1047;1048h\x1b[H\x1b8",
            (2, 2),
            (0, 5),
            false,
        ),
        (
            "\x1b[3;3H\x1b[?1048;1047h\x1b[H\x1b8",
            (0, 0),
            (0, 5),
            false,
        ),
        (
            "\x1b[3;3H\x1b[?1048;1047h\x1b[H\x1b[?1047;1048l",
            (2, 2),
            (0, 5),
            false,
        ),
        (
            "\x1b[3;3H\x1b[?1048;1047h\x1b[2;2H\x1b[?1048;1047l",
            (0, 0),
            (0, 5),
            false,
        ),
        // Origin mode goes to the top margin first, and is saved as well.
        (
            "\x1b[2;4r\x1b[3;3H\x1b[?6;1048h\x1b[?6l\x1b8",
            (1, 0),
            (1, 3),
            true,
        ),
        (
            "\x1b[2;4r\x1b[3;3H\x1b[?1048;6h\x1b8",
            (2, 2),
            (1, 3),
            false,
        ),
        // To go where one is already does nothing.
        ("\x1b[3;3H\x1b[?47l", (2, 2), (0, 5), false),
        ("\x1b[3;3H\x1b[?1047l", (2, 2), (0, 5), false),
        ("\x1b[?47h\x1b[3;3H\x1b[?47h", (2, 2), (0, 5), false),
        ("\x1b[?47h\x1b[3;3H\x1b[?1047h", (2, 2), (0, 5), false),
    ] {
        let parser = after(6, 4, &[Feed(sequence)]);
        let screen = parser.screen();
        let now = (screen.cursor_position(), screen.scroll_region());
        assert_eq!(now, (cursor, region), "{sequence:?}");
        assert_eq!(screen.origin_mode(), origin, "{sequence:?}");
    }
}

/// `CSI s` and `?1048h` save the cursor as `ESC 7` does, and `CSI u` and
/// `?1048l` restore it as `ESC 8` does (`CASE_ANSI_SC`, `CASE_ANSI_RC` and
/// `srm_SAVE_CURSOR`, charproc.c).
#[test]
fn a_cursor_is_saved_and_restored_under_three_names() {
    let nz = |n| NonZeroU16::new(n).expect("a size above 0");
    let run = |stream: &str| {
        let mut parser = Parser::new_with_callbacks(nz(4), nz(5), 4, HandedOver::default());
        parser.process(stream.as_bytes());
        assert!(parser.callbacks().0.is_empty(), "{stream:?}");
        format!("{:?}", parser.screen())
    };
    for stream in [
        // Nothing is saved yet.
        "\x1b[1m\x1b[3;3H\x1b8x",
        "\x1b[1;31m\x1b[3;3H\x1b7\x1b[m\x1b[H\x1b8x",
        // With a wrap to come, and with origin mode.
        "abcde\x1b7\x1b[3H\x1b8x",
        "\x1b[2;4r\x1b[?6h\x1b[2H\x1b7\x1b[?6l\x1b8x",
        // On both screens, and after a soft reset.
        "\x1b[2;2H\x1b7\x1b[?47h\x1b[3;3H\x1b8a\x1b7\x1b[H\x1b[?47l\x1b8b\x1b[?47h\x1b8c",
        "\x1b[2;2H\x1b[?1049h\x1b[3;3H\x1b7\x1b[H\x1b8a\x1b[?1049l\x1b[H\x1b8b",
        "\x1b[2;2H\x1b7\x1b[!p\x1b8x",
    ] {
        let want = run(stream);
        for save in ["\x1b7", "\x1b[s", "\x1b[?1048h"] {
            for restore in ["\x1b8", "\x1b[u", "\x1b[?1048l"] {
                let named = stream.replace("\x1b7", save).replace("\x1b8", restore);
                assert_eq!(run(&named), want, "{named:?}");
            }
        }
    }
}

/// With a number `CSI s` sets a left and a right margin where `?69` allows it,
/// which nobody can switch on here, and else does nothing. `CSI u` with one
/// does nothing either. Behind a private marker each is another control: modes
/// that are saved, and the keyboard protocol of kitty.
#[test]
fn a_number_or_a_marker_makes_another_control_of_a_save() {
    let nz = |n| NonZeroU16::new(n).expect("a size above 0");
    let new = || {
        let mut parser = Parser::new_with_callbacks(nz(4), nz(6), 4, HandedOver::default());
        parser.process(b"\x1b[1m\x1b[3;3H\x1b7\x1b[m\x1b[2;2H");
        parser
    };
    let untouched = format!("{:?}", new().screen());
    for begin in [
        "5", "1;5", "0;0", ";", "97;5", "?", ">", "<", "=", ">1", "?1048",
    ] {
        for fin in ['s', 'u'] {
            let mut parser = new();
            let sequence = format!("\x1b[{begin}{fin}");
            parser.process(sequence.as_bytes());
            assert_eq!(format!("{:?}", parser.screen()), untouched, "{sequence:?}");
            assert_eq!(parser.callbacks().0.len(), 1, "{sequence:?}");
        }
    }
}

/// `?47` and `?1047` go to the alternate screen alike, and find there what was
/// left. `?1047l` clears it in the colours in force before it goes back, and
/// `?47l` does not (`srm_ALTBUF` and `srm_OPT_ALTBUF`, charproc.c 7741).
#[test]
fn the_alternate_screen_is_cleared_when_1047_leaves_it() {
    const LEFT: (&str, &str) = ("abcde|fg|", "+--");
    const CLEARED: (&str, &str) = ("||", "---");
    for (sequence, (rows, marked)) in [
        ("main\x1b[?1047h", CLEARED),
        ("main\x1b[?1047h\x1b[Habcdefg", LEFT),
        ("main\x1b[?1047h\x1b[Habcdefg\x1b[?1047l", ("main||", "---")),
        ("main\x1b[?1047h\x1b[Habcdefg\x1b[?47l", ("main||", "---")),
        // To look at it again, with each of the two.
        ("\x1b[?1047habcdefg\x1b[?1047l\x1b[?47h", CLEARED),
        ("\x1b[?1047habcdefg\x1b[?1047l\x1b[?1047h", CLEARED),
        ("\x1b[?47habcdefg\x1b[?1047l\x1b[?47h", CLEARED),
        ("\x1b[?1049habcdefg\x1b[?1047l\x1b[?47h", CLEARED),
        ("\x1b[?1047habcdefg\x1b[?47l\x1b[?1047h", LEFT),
        ("\x1b[?1047habcdefg\x1b[?1049l\x1b[?1047h", LEFT),
        // Where it is up already, and where it is not.
        ("\x1b[?1047habcdefg\x1b[?1047h", LEFT),
        ("abcdefg\x1b[?1047l", LEFT),
        ("\x1b[?47habcdefg\x1b[?47l\x1b[?1047l\x1b[?47h", LEFT),
        ("\x1b[?47habcdefg\x1b[?47;1047l\x1b[?47h", LEFT),
        ("\x1b[?47habcdefg\x1b[?1047;47l\x1b[?47h", CLEARED),
    ] {
        let parser = after(3, 5, &[Feed(sequence)]);
        let screen = parser.screen();
        let now = (text(screen), marks(screen.rows()));
        assert_eq!(now, (rows.to_owned(), marked.to_owned()), "{sequence:?}");
    }
    // In the background in force and in no other attribute, and the main
    // screen stays as it is.
    let coloured = "ab\x1b[?1047h\x1b[1;7;44m\x1b[?1047l\x1b[m";
    for (steps, color) in [
        (&[Feed(coloured)][..], super::Color::Default),
        (&[Feed(coloured), Feed("\x1b[?47h")], super::Color::Idx(4)),
    ] {
        let parser = after(3, 5, steps);
        let cells: Vec<_> = parser.screen().rows().flat_map(super::Row::cells).collect();
        assert!(
            cells.iter().all(|cell| cell.bgcolor() == color),
            "{steps:?}"
        );
        assert!(!cells.iter().any(|cell| cell.bold() || cell.inverse()));
    }
    // What it held goes nowhere: the history is the main screen's.
    let parser = after(
        3,
        5,
        &[Feed("1\r\n2\r\n3\r\n4\x1b[?1047habcdefg\x1b[?1047l")],
    );
    assert_eq!(history(parser.screen()), "1");
}

/// A character that has to go to the next row marks the one it leaves, whatever
/// is in the last column of it, and wherever the cursor comes to (`WrapLine`,
/// charproc.c 6965). A row that is only full has no mark yet.
#[test]
fn a_character_that_does_not_fit_marks_the_row_it_leaves() {
    for (sequence, rows, marked) in [
        ("abcde", "abcde||", "---"),
        ("abcde\r\nf", "abcde|f|", "---"),
        ("abcde\nf", "abcde|    f|", "---"),
        ("abcdef", "abcde|f|", "+--"),
        ("abcde\u{301}f", "abcde\u{301}|f|", "+--"),
        ("abcdefghijklmno", "abcde|fghij|klmno", "++-"),
        // A wide one leaves the last column empty.
        ("abcd\u{6771}", "abcd|\u{6771}|", "+--"),
        ("\x1b[1;5H\u{6771}", "|\u{6771}|", "+--"),
        ("\u{6771}\x1b[2b", "\u{6771}\u{6771}|\u{6771}|", "+--"),
        // So does one that a selector makes wide in the last column.
        ("\x1b[1;5H\u{26a0}\u{fe0f}", "|\u{26a0}\u{fe0f}|", "+--"),
        ("\x1b[4habcd\u{6771}", "abcd|\u{6771}|", "+--"),
        // The wrap that a soft reset saves comes in a row that is empty.
        ("\x1b[2Habcde\x1b[!p\x1b8X", "|Xbcde|", "+--"),
        // The mark goes along when the row scrolls for it, in a region too.
        ("\x1b[3Habcdef", "|abcde|f", "-+-"),
        ("\x1b[3;1Hend\x1b[1;2r\x1b[2Habcdef", "abcde|f|end", "+--"),
        // Below the region nothing scrolls, and the last row starts again.
        ("\x1b[1;2r\x1b[3;5Hab", "||b   a", "--+"),
    ] {
        let parser = after(3, 5, &[Feed(sequence)]);
        let screen = parser.screen();
        let now = (text(screen), marks(screen.rows()));
        assert_eq!(now, (rows.to_owned(), marked.to_owned()), "{sequence:?}");
    }
    // On a screen of one row it goes to the history with the row.
    let parser = after(1, 5, &[Feed("abcdefghijk")]);
    let screen = parser.screen();
    assert_eq!(history(screen), "abcde|fghij");
    assert_eq!(marks(screen.scrollback_from(0)), "++");
    assert_eq!(marks(screen.rows()), "-");
}

/// The mark goes with an erase from the cursor to the right, which `ECH` is as
/// well, with a deletion, and with the clearing of whole rows (`ClearRight`,
/// util.c, `ScrnDeleteChar` and `ClearBufRows`, screen.c). Nothing else takes it
/// away, so a row keeps it that is cleared from the left. `EL 2` takes it away
/// here alone: xterm keeps it (`ClearLine`, util.c), and then a program that
/// draws a shorter line over a long one seems to have written one long line.
#[test]
fn a_row_is_marked_until_it_is_cleared_to_the_right() {
    const LONG: &str = "abcdefghijklmnopq";
    const SAME: &str = "abcde|fghij|klmno|pq";
    for (sequence, rows, marked) in [
        ("", SAME, "+++-"),
        ("x", "abcde|fgxij|klmno|pq", "+++-"),
        ("\x1b[2;1Hvwxyz", "abcde|vwxyz|klmno|pq", "+++-"),
        ("\x1b[2;5H\u{6771}", "abcde|fghij|\u{6771}mno|pq", "+++-"),
        ("\t\x08\r\n\x1b[2;4H\x1b[A", SAME, "+++-"),
        ("\x1b[@", "abcde|fg hi|klmno|pq", "+++-"),
        ("\x1b[9@", "abcde|fg|klmno|pq", "+++-"),
        ("\x1b[4hx", "abcde|fgxhi|klmno|pq", "+++-"),
        ("\x1b[P", "abcde|fgij|klmno|pq", "+-+-"),
        ("\x1b[9P", "abcde|fg|klmno|pq", "+-+-"),
        ("\x1b[X", "abcde|fg ij|klmno|pq", "+-+-"),
        ("\x1b[9X", "abcde|fg|klmno|pq", "+-+-"),
        ("\x1b[K", "abcde|fg|klmno|pq", "+-+-"),
        ("\x1b[?K", "abcde|fg|klmno|pq", "+-+-"),
        ("\x1b[1K", "abcde|   ij|klmno|pq", "+++-"),
        ("\x1b[2;5H\x1b[1K", "abcde||klmno|pq", "+++-"),
        ("\x1b[2K", "abcde||klmno|pq", "+-+-"),
        ("\x1b[?2K", "abcde||klmno|pq", "+-+-"),
        ("\x1b[2;5H\x1b[2K", "abcde||klmno|pq", "+-+-"),
        ("\x1b[J", "abcde|fg||", "+---"),
        ("\x1b[1J", "|   ij|klmno|pq", "-++-"),
        ("\x1b[2J", "|||", "----"),
        ("\x1b[H\x1b[J", "|||", "----"),
        ("\x1b[L", "abcde||fghij|klmno", "+-++"),
        ("\x1b[M", "abcde|klmno|pq|", "++--"),
        ("\x1b[S", "fghij|klmno|pq|", "++--"),
        ("\x1b[T", "|abcde|fghij|klmno", "-+++"),
        ("\x1b[H\x1bM", "|abcde|fghij|klmno", "-+++"),
        ("\x1b[4H\n", "fghij|klmno|pq|", "++--"),
        // The last row of the region keeps its mark, whatever is below now.
        ("\x1b[2;3r\x1b[2H\x1b[L", "abcde||fghij|pq", "+-+-"),
        ("\x1b[2;3r\x1b[T", "abcde||fghij|pq", "+-+-"),
        ("\x1b[2;3r\x1b[2H\x1bM", "abcde||fghij|pq", "+-+-"),
        ("\x1b[2;3r\x1b[2H\x1b[9L", "abcde|||pq", "+---"),
        ("\x1b[2;3r\x1b[2H\x1b[M", "abcde|klmno||pq", "++--"),
        ("\x1b[2;3r\x1b[S", "abcde|klmno||pq", "++--"),
        // Each screen has rows of its own.
        ("\x1b[?47h", "|||", "----"),
        ("\x1b[?1049h\x1b[?1049l", SAME, "+++-"),
        (
            "\x1b[?47h\x1b[Habcdefg\x1b[?47l\x1b[?47h",
            "abcde|fg||",
            "+---",
        ),
        ("\x1b[?47h\x1b[Habcdefg\x1b[?1049h", "|||", "----"),
        ("\x1bc", "|||", "----"),
    ] {
        let parser = after(4, 5, &[Feed(LONG), Feed("\x1b[2;3H"), Feed(sequence)]);
        let screen = parser.screen();
        let now = (text(screen), marks(screen.rows()));
        assert_eq!(now, (rows.to_owned(), marked.to_owned()), "{sequence:?}");
    }
    // An erase from the last cell backwards is one of the whole screen, and so
    // the last row's mark is gone as well (`do_erase_display`, util.c).
    for (sequence, rows, marked) in [
        ("", "|||y   x", "---+"),
        ("\x1b[4;5H\x1b[1J", "|||", "----"),
        ("\x1b[4;4H\x1b[1J", "|||    x", "---+"),
        ("\x1b[4;5H\x1b[1K", "|||", "---+"),
        ("\x1b[3;5H\x1b[1J", "|||y   x", "---+"),
        ("\x1b[4;5H\x1b[J", "|||y", "----"),
    ] {
        let last = "\x1b[1;2r\x1b[4;5Hxy\x1b[r";
        let parser = after(4, 5, &[Feed(last), Feed(sequence)]);
        let screen = parser.screen();
        let now = (text(screen), marks(screen.rows()));
        assert_eq!(now, (rows.to_owned(), marked.to_owned()), "{sequence:?}");
    }
}

/// A resize copies the mark with the row (`copyLineData`, screen.c), into the
/// history and back as well, and whether the next row is still there or not.
#[test]
fn a_resize_keeps_the_marks() {
    for (steps, rows, marked) in [
        (&[Feed("abcdefg"), Resize(3, 8)][..], "abcde|fg|", "+--"),
        (&[Feed("abcdefg"), Resize(3, 3)], "abc|fg|", "+--"),
        (
            &[Feed("abcdefg"), Resize(3, 8), Resize(3, 5)],
            "abcde|fg|",
            "+--",
        ),
        (
            &[Feed("abcdefg"), Resize(3, 2), Resize(3, 9)],
            "ab|fg|",
            "+--",
        ),
        (&[Feed("abcdefg"), Resize(5, 5)], "abcde|fg|||", "+----"),
        (&[Feed("abcdefg"), Resize(1, 5)], "fg", "-"),
        (
            &[Feed("abcdefg"), Resize(1, 7), Resize(3, 7)],
            "abcde|fg|",
            "+--",
        ),
        (&[Feed("abcdefg\x1b[H"), Resize(1, 5)], "abcde", "+"),
        (
            &[
                Feed("abcdefg\x1b[?1049h"),
                Resize(3, 9),
                Resize(1, 4),
                Resize(3, 5),
                Feed("\x1b[?1049l"),
            ],
            "abcde|fg|",
            "+--",
        ),
    ] {
        let parser = after(3, 5, steps);
        let screen = parser.screen();
        let now = (text(screen), marks(screen.rows()));
        assert_eq!(now, (rows.to_owned(), marked.to_owned()), "{steps:?}");
    }
}

/// A resize in each direction, on either screen and behind the other one. The
/// cursor and the saved one go with the text and keep a wrap to come, and the
/// margins and origin mode end (`ScreenResize`, screen.c). Origin mode comes
/// back with the saved cursor, which has its own.
#[test]
fn a_resize_treats_the_cursor_alike_on_either_screen() {
    const MAIN: Step = Feed("\x1b[?47l");
    const ALTERNATE: Step = Feed("\x1b[?47h");
    // Two full rows, the cursor saved on the upper one. On the lowest row, a
    // saved cursor that did not move would end up right all the same.
    const FULL: Step = Feed("\x1b[2;4r\x1b[?6habcde\x1b7\x1b[3Hfghij");
    let check = |steps: &[Step], cursor: (u16, u16), saved: (u16, u16), then: [&str; 2]| {
        for (more, at, origin, then) in [
            ("", cursor, false, then[0]),
            ("\x1b[H\x1b8", saved, true, then[1]),
        ] {
            let steps = [steps, &[Feed(more)]].concat();
            let parser = after(5, 5, &steps);
            let screen = parser.screen();
            assert_eq!(screen.cursor_position(), at, "{steps:?}");
            assert!(screen.wrap_next(), "{steps:?}");
            let last = screen.size().0.get() - 1;
            assert_eq!(screen.scroll_region(), (0, last), "{steps:?}");
            assert_eq!(screen.origin_mode(), origin, "{steps:?}");
            let steps = [&steps[..], &[Feed("X")]].concat();
            assert_eq!(text(after(5, 5, &steps).screen()), then, "{steps:?}");
        }
    };
    for (size, cursor, saved, then) in [
        ((5, 3), (3, 2), (1, 2), ["|abc||fgh|X", "|abc|X|fgh|"]),
        (
            (5, 7),
            (3, 4),
            (1, 4),
            ["|abcde||fghij|X", "|abcde|X|fghij|"],
        ),
        ((3, 5), (2, 4), (0, 4), ["|fghij|X", "abcde|X|fghij"]),
        (
            (7, 5),
            (3, 4),
            (1, 4),
            ["|abcde||fghij|X||", "|abcde|X|fghij|||"],
        ),
        ((3, 7), (2, 4), (0, 4), ["|fghij|X", "abcde|X|fghij"]),
        ((7, 3), (3, 2), (1, 2), ["|abc||fgh|X||", "|abc|X|fgh|||"]),
    ] {
        for screen in [MAIN, ALTERNATE] {
            for shown in [MAIN, ALTERNATE] {
                let steps = [screen, FULL, shown, Resize(size.0, size.1), screen];
                check(&steps, cursor, saved, then);
            }
        }
    }
    // The rows that come back from the history take both along.
    let history = Feed("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7");
    check(
        &[history, FULL, Resize(7, 5)],
        (5, 4),
        (3, 4),
        ["1|2|3|abcde|5|fghij|X", "1|2|3|abcde|X|fghij|7"],
    );
}

/// The margins end before a shorter window lets rows go, so those go from the
/// top of the screen and into the history, and not from the top of the region.
#[test]
fn a_shorter_window_lets_rows_go_from_the_top_whatever_the_margins() {
    for margins in [
        "\x1b[1;2r",
        "\x1b[2;3r",
        "\x1b[3;4r",
        "\x1b[4;5r",
        "\x1b[2;4r",
    ] {
        let steps = [
            Feed("1\r\n2\r\n3\r\n4\r\n5"),
            Feed(margins),
            Feed("\x1b[5H"),
            Resize(3, 5),
        ];
        let parser = after(5, 5, &steps);
        let screen = parser.screen();
        let now = (history(screen), text(screen));
        assert_eq!(now, ("1|2".to_owned(), "3|4|5".to_owned()), "{margins:?}");
    }
}

/// A Windows console sends an erase where a program wrote spaces. What that
/// leaves has every attribute in force then, and not the colors alone. Behind a
/// full row there is nothing left to erase, so the next character still starts
/// the row below. A full reset does not change who draws.
///
/// `tests/styles.rs` holds the same against a real console.
#[test]
fn a_console_erases_where_a_program_wrote_spaces() {
    let show = |console: bool, bytes: &str| {
        let nz = |n| NonZeroU16::new(n).expect("a size above 0");
        let mut parser = Parser::new_with_callbacks(nz(2), nz(5), 0, Silent);
        parser.screen_mut().set_drawn_by_a_console(console);
        parser.process(bytes.as_bytes());
        let screen = parser.screen();
        let first = screen.rows().next().expect("a row");
        let reversed = first.cells().iter().map(|cell| cell.inverse());
        let reversed: String = reversed.map(|is| if is { 'r' } else { '.' }).collect();
        (text(screen), reversed)
    };
    for (bytes, from_a_program, from_a_console) in [
        ("\x1b[7mab\x1b[K", ("ab|", "rr..."), ("ab|", "rrrrr")),
        ("\x1b[7mab\x1b[2X", ("ab|", "rr..."), ("ab|", "rrrr.")),
        (
            "\x1b[7mabcde\x1b[K\x1b[mf",
            ("abcdf|", "rrrr."),
            ("abcde|f", "rrrrr"),
        ),
        (
            "\x1b[7mabcde\x1b[X\x1b[mf",
            ("abcdf|", "rrrr."),
            ("abcde|f", "rrrrr"),
        ),
        (
            "\x1bc\x1b[7mabcde\x1b[K\x1b[mf",
            ("abcdf|", "rrrr."),
            ("abcde|f", "rrrrr"),
        ),
    ] {
        for (console, (text, reversed)) in [(false, from_a_program), (true, from_a_console)] {
            let expected = (text.to_owned(), reversed.to_owned());
            assert_eq!(show(console, bytes), expected, "{console}: {bytes:?}");
        }
    }
}

/// A window that is shorter for a while leaves the saved cursor at its text,
/// also where that was in the history meanwhile. Until it is back, the top row
/// is the nearest one. A program that has saved nothing goes to the corner,
/// whatever the history has brought back above it.
///
/// xterm moves the one of the main screen only while the alternate screen is up
/// (`AdjustSavedCursor`, cursor.c), and otherwise goes back to the same row of
/// the window.
#[test]
fn a_saved_cursor_finds_its_text_after_a_shorter_window() {
    const SIX: Step = Feed("one\r\ntwo\x1b7\r\nthree\r\nfour\r\nfive\r\nsix");
    const BACK: Step = Feed("\x1b8X");
    for (steps, then) in [
        (&[SIX, Resize(3, 9), BACK][..], "fouX|five|six"),
        (
            &[SIX, Resize(3, 9), Resize(6, 9), BACK],
            "one|twoX|three|four|five|six",
        ),
        (
            &[SIX, Resize(4, 9), Resize(2, 9), Resize(3, 9), BACK],
            "fouX|five|six",
        ),
        (
            &[
                SIX,
                Resize(4, 9),
                Resize(2, 9),
                Resize(3, 9),
                Resize(6, 9),
                BACK,
            ],
            "one|twoX|three|four|five|six",
        ),
        // The history holds four rows, so the first of the five is gone.
        (
            &[SIX, Resize(1, 9), Resize(6, 9), BACK],
            "twoX|three|four|five|six|",
        ),
        // The one of the main screen, behind the alternate screen.
        (
            &[
                SIX,
                Feed("\x1b[?47h"),
                Resize(3, 9),
                Resize(6, 9),
                Feed("\x1b[?47l"),
                BACK,
            ],
            "one|twoX|three|four|five|six",
        ),
        // The alternate screen has no history, and its text is gone.
        (
            &[Feed("\x1b[?47h"), SIX, Resize(3, 9), Resize(6, 9), BACK],
            "fouX|five|six|||",
        ),
        // Nothing was saved, and rows have come back above the corner.
        (
            &[
                Feed("one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix"),
                Resize(3, 9),
                Resize(6, 9),
                BACK,
            ],
            "Xne|two|three|four|five|six",
        ),
        (
            &[SIX, Resize(3, 9), Feed("\x1b[!p"), Resize(6, 9), BACK],
            "Xne|two|three|four|five|six",
        ),
    ] {
        let parser = after(6, 9, steps);
        assert_eq!(text(parser.screen()), then, "{steps:?}");
    }
}

/// A soft reset ends the region, origin mode, insert mode, the attributes and
/// the modes of the cursor and its keys. The cursor stays where it is, with a
/// wrap to come. What it saves is the corner, and the wrap with it, since xterm
/// saves the cursor and then clears its row and column alone (`ReallyReset`,
/// charproc.c 14314).
#[test]
fn a_soft_reset_keeps_the_cursor_and_saves_the_corner() {
    let before = "\x1b[2;4r\x1b[?6h\x1b[4h\x1b[?1h\x1b[?25l\x1b[?2004h\x1b[1;31m\x1b[2;2Hx\x1b7";
    for reset in ["\x1b[!p", "\x1b[1!p", "\x1b[0;2!p"] {
        let parser = after(6, 4, &[Feed(before), Feed(reset)]);
        let screen = parser.screen();
        assert_eq!(screen.cursor_position(), (2, 2), "{reset:?}");
        assert_eq!(screen.scroll_region(), (0, 5), "{reset:?}");
        assert_eq!(screen.attrs(), Attrs::default(), "{reset:?}");
        for (mode, on) in [
            ("origin", screen.origin_mode()),
            ("insert", screen.insert_mode()),
            ("cursor keys", screen.application_cursor()),
            ("hidden cursor", screen.hide_cursor()),
        ] {
            assert!(!on, "{mode} after {reset:?}");
        }
        assert!(screen.bracketed_paste(), "{reset:?}");
        let parser = after(6, 4, &[Feed(before), Feed(reset), Feed("\x1b8")]);
        assert_eq!(parser.screen().cursor_position(), (0, 0), "{reset:?}");
    }
    // At a wrap to come, and with a tab or a motion before the next character.
    for (sequence, rows) in [
        ("\x1b[2Habcd\x1b[!pX", "|abcd|X"),
        ("\x1b[2Habcd\x1b[!p\x1b8X", "|Xbcd|"),
        ("\x1b[2Habcd\x1b[!p\x1b8\rX", "X|abcd|"),
        ("\x1b[2Habc\x1b[!p\x1b8X", "X|abc|"),
        // The alternate screen's save is its own here too.
        ("\x1b[2;2H\x1b7\x1b[?47h\x1b[!p\x1b[?47l\x1b8X", "| X|"),
    ] {
        let parser = after(3, 4, &[Feed(sequence)]);
        assert_eq!(text(parser.screen()), rows, "{sequence:?}");
    }
    // With a second intermediate, or with none, it is another one.
    for other in ["\x1b[! p", "\x1b[p", "\x1b[?p"] {
        let parser = after(6, 4, &[Feed(before), Feed(other)]);
        assert!(parser.screen().origin_mode(), "{other:?}");
    }
}

/// A resize ends the region and origin mode (`ScreenResize`, screen.c 2458). A
/// taller screen takes back the rows that the history holds, and has the others
/// below. The crate counts the rows that its history has dropped as well, and
/// puts a blank one above the text for each.
#[test]
fn a_taller_screen_takes_back_the_rows_there_are() {
    for (steps, rows, kept, cursor) in [
        // Of nine rows four are in the history and three are lost.
        (
            &[
                Feed("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9"),
                Resize(4, 3),
            ][..],
            "6|7|8|9",
            "4|5",
            (3, 1),
        ),
        (
            &[
                Feed("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9"),
                Resize(8, 3),
            ],
            "4|5|6|7|8|9||",
            "",
            (5, 1),
        ),
        // Nothing left to take back.
        (
            &[Feed("1\r\n2\r\n3\r\n4\x1b[3J"), Resize(4, 3)],
            "3|4||",
            "",
            (1, 1),
        ),
        // A shorter one gives rows to the history for a cursor low down.
        (&[Feed("1\r\n2"), Resize(1, 3)], "2", "1", (0, 1)),
        (&[Feed("1\r\n2\x1b[H"), Resize(1, 3)], "1", "", (0, 0)),
        // Behind the alternate screen the same happens to the main one.
        (
            &[
                Feed("1\r\n2\r\n3\r\n4\r\n5\x1b[?1049h"),
                Resize(4, 3),
                Feed("\x1b[?1049l"),
            ],
            "2|3|4|5",
            "1",
            (3, 1),
        ),
    ] {
        let parser = after(2, 3, steps);
        let screen = parser.screen();
        assert_eq!(text(screen), rows, "{steps:?}");
        assert_eq!(history(screen), kept, "{steps:?}");
        assert_eq!(screen.cursor_position(), cursor, "{steps:?}");
    }
    for size in [(5, 4), (7, 4), (6, 3), (6, 5)] {
        let steps = [Feed("\x1b[2;4r\x1b[?6h"), Resize(size.0, size.1)];
        let parser = after(6, 4, &steps);
        let screen = parser.screen();
        assert_eq!(screen.scroll_region(), (0, size.0 - 1), "{size:?}");
        assert!(!screen.origin_mode(), "{size:?}");
    }
}

/// The lines that are saved are the terminal's, so `ED 3` erases them from the
/// alternate screen too (`do_erase_display`, util.c).
#[test]
fn the_history_is_the_main_screens_and_erased_from_either() {
    let lines = Feed("1\r\n2\r\n3\r\n4");
    for (sequence, kept) in [
        ("", "1|2"),
        ("\x1b[3J", ""),
        ("\x1b[?47h", "1|2"),
        ("\x1b[?47hx\r\ny\r\nz", "1|2"),
        ("\x1b[?47h\x1b[3J", ""),
        ("\x1b[?1049h\x1b[3J\x1b[?1049l", ""),
        ("\x1bc", ""),
    ] {
        let parser = after(2, 3, &[lines, Feed(sequence)]);
        assert_eq!(history(parser.screen()), kept, "{sequence:?}");
    }
}
