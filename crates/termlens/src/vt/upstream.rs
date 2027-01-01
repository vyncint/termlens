//! The module beside the crate it was copied from: both are fed the same
//! bytes, with nothing of termlens in front, and must show the same. What the
//! copy does otherwise on purpose is kept out of these bytes (see
//! [`Pair::comparable`] and [`Pair::set_size`]), or not compared.
//!
//! The crate is a dev-dependency for this alone. When a new version of it is
//! tried, a test that fails here names something upstream has changed, to be
//! read and carried over or left.

use core::num::NonZeroU16;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// What one cell shows, in either crate: its text, whether it is the first or
/// the second half of a wide character, its attributes and its colours. The
/// attributes the crate does not have are left out (see
/// [`the_copy_differs_where_it_means_to`]).
pub(crate) type Shown<'a> = (&'a str, [bool; 6], super::Color, super::Color);

macro_rules! shown {
    ($cell:expr, $color:expr) => {
        (
            $cell.contents(),
            [
                $cell.is_wide(),
                $cell.is_wide_continuation(),
                // Both can be on here. There the last one puts the other out.
                $cell.bold() || $cell.dim(),
                $cell.italic(),
                $cell.underline(),
                $cell.inverse(),
            ],
            $color($cell.fgcolor()),
            $color($cell.bgcolor()),
        )
    };
}

/// A cell of the module.
pub(crate) fn ours(cell: &super::Cell) -> Shown<'_> {
    shown!(cell, |color| color)
}

/// A cell of the crate.
pub(crate) fn theirs(cell: &::vt100::Cell) -> Shown<'_> {
    shown!(cell, same_color)
}

/// A cell with nothing on it.
const BLANK: Shown<'_> = ("", [false; 6], super::Color::Default, super::Color::Default);

/// What is compared of a cell. Of one that is blank, or has nothing but a mark
/// on it, the look is not: the copy clears a cell to the colours in force, as
/// xterm does, and the crate to all attributes in force or to none. The crate
/// also leaves a space where it clears half a wide character.
fn compared((text, flags, fg, bg): Shown<'_>) -> Shown<'_> {
    let drawn = text.trim_start_matches(' ');
    if !text.is_empty() && drawn.len() == text.len() {
        return (text, flags, fg, bg);
    }
    let halves = [flags[0], flags[1], false, false, false, false];
    (drawn, halves, BLANK.2, BLANK.3)
}

fn same_color(color: ::vt100::Color) -> super::Color {
    match color {
        ::vt100::Color::Default => super::Color::Default,
        ::vt100::Color::Idx(i) => super::Color::Idx(i),
        ::vt100::Color::Rgb(r, g, b) => super::Color::Rgb(r, g, b),
    }
}

/// Every call of a callback, in order.
#[derive(Default)]
struct Calls(Vec<String>);

macro_rules! record_calls {
    ($callbacks:path, $screen:ty, on_scroll($($contents:ident: $row:ty)?)) => {
        impl $callbacks for Calls {
            fn visual_bell(&mut self, _: &mut $screen) {
                self.0.push("visual bell".to_owned());
            }
            fn set_window_icon_name(&mut self, _: &mut $screen, name: &[u8]) {
                self.0.push(format!("icon {name:?}"));
            }
            fn unhandled_control(&mut self, _: &mut $screen, b: u8) {
                self.0.push(format!("control {b}"));
            }
            fn unhandled_escape(&mut self, _: &mut $screen, i1: Option<u8>, i2: Option<u8>, b: u8) {
                self.0.push(format!("escape {i1:?} {i2:?} {b}"));
            }
            fn unhandled_csi(
                &mut self,
                _: &mut $screen,
                i1: Option<u8>,
                i2: Option<u8>,
                params: &[&[u16]],
                c: char,
            ) {
                // Which SGR is handed over differs on purpose, and insert
                // mode is carried out here.
                if (i1, i2) != (None, None) || !matches!(c, 'm' | 'h' | 'l') {
                    self.0.push(format!("csi {i1:?} {i2:?} {params:?} {c}"));
                }
            }
            fn unhandled_osc(&mut self, _: &mut $screen, params: &[&[u8]]) {
                // A clipboard string, which the crate hands to callbacks of
                // its own where it reads it, is the tracker's here.
                if params.first() != Some(&&b"52"[..]) {
                    self.0.push(format!("osc {params:?}"));
                }
            }
            fn on_scroll(&mut self, $($contents: $row,)? alternate_screen: bool) {
                $(let _ = $contents;)?
                self.0.push(format!("scrolled off {alternate_screen}"));
            }
        }
    };
}
record_calls!(super::Callbacks, super::Screen, on_scroll());
record_calls!(
    ::vt100::Callbacks,
    ::vt100::Screen,
    on_scroll(row: ::vt100::capture::RowContents<'_>)
);

/// All that can be read of a screen, its history aside.
#[derive(Debug, PartialEq)]
struct State<'a> {
    cursor: (u16, u16),
    /// Alternate screen, application cursor keys, bracketed paste, hidden
    /// cursor.
    modes: [bool; 4],
    /// The attributes and colours that text drawn now would have.
    pen: ([bool; 4], super::Color, super::Color),
    history: usize,
    rows: Vec<Line<'a>>,
}

/// The cells of a row. Whether it goes on in the next one is not compared: the
/// copy says so wherever xterm does, and the crate more seldom.
type Line<'a> = Vec<Shown<'a>>;

macro_rules! pen {
    ($pen:expr, $fg:expr, $bg:expr) => {
        (
            [
                $pen.bold() || $pen.dim(),
                $pen.italic(),
                $pen.underline(),
                $pen.inverse(),
            ],
            $fg,
            $bg,
        )
    };
}

macro_rules! state {
    ($screen:expr, $cursor:expr, $pen:expr, $line:expr) => {{
        let screen = $screen;
        State {
            cursor: $cursor,
            modes: [
                screen.alternate_screen(),
                screen.application_cursor(),
                screen.bracketed_paste(),
                screen.hide_cursor(),
            ],
            pen: $pen,
            // The copy tells the main screen's behind the alternate one too.
            history: if screen.alternate_screen() {
                0
            } else {
                screen.scrollback_len()
            },
            rows: (0..screen.size().0.get()).map($line).collect(),
        }
    }};
}

fn our_line(row: &super::Row) -> Line<'_> {
    row.cells().iter().map(ours).map(compared).collect()
}

/// A row of the view on display, as wide as it is.
fn their_line(screen: &::vt100::Screen, row: u16) -> Line<'_> {
    let cells = (0..).map_while(|col| screen.cell(row, col));
    cells.map(theirs).map(compared).collect()
}

/// Every row of the history, oldest first.
fn our_history(screen: &super::Screen) -> Vec<String> {
    let rows = screen.scrollback_from(0);
    rows.map(|row| history_row(our_line(row))).collect()
}

/// The same, from a copy of the screen, since the crate's history is read
/// through a view that has to be moved, which changes the rows in it.
fn their_history(screen: &::vt100::Screen) -> Vec<String> {
    let mut screen = screen.clone();
    let (rows, _) = screen.size();
    let mut read = Vec::new();
    while read.len() < screen.scrollback_len() {
        let left = screen.scrollback_len() - read.len();
        screen.set_scrollback(left);
        let view = 0..u16::try_from(left.min(rows.get().into())).unwrap();
        read.extend(view.map(|row| history_row(their_line(&screen, row))));
    }
    read
}

/// A row of the history up to the last cell that shows something. Both cut
/// blank cells off the end of a row that goes there, and only some of them.
fn history_row(mut cells: Line<'_>) -> String {
    while cells.last() == Some(&BLANK) {
        cells.pop();
    }
    format!("{cells:?}")
}

/// Both, fed alike.
struct Pair {
    ours: super::Parser<Calls>,
    theirs: ::vt100::Parser<Calls>,
}

impl Pair {
    fn new(rows: u16, cols: u16, history: usize) -> Self {
        let (rows, cols) = (nz(rows), nz(cols));
        Self {
            ours: super::Parser::new_with_callbacks(rows, cols, history, Calls::default()),
            theirs: ::vt100::Parser::new_with_callbacks(rows, cols, history, Calls::default()),
        }
    }

    /// What both are fed for `piece`, so that neither gets to where the copy
    /// differs on purpose, or nothing if the piece itself is such a place.
    /// The module's `README.md` lists the differences.
    fn comparable(&self, mut piece: Vec<u8>) -> Option<Vec<u8>> {
        let screen = self.ours.screen();
        let (row, col) = screen.cursor_position();
        let (rows, cols) = (screen.size().0.get(), screen.size().1.get());
        let (top, bottom) = screen.scroll_region();
        let outside = row < top || row > bottom;
        if screen.wrap_next() && starts_from_the_cursor(&piece) {
            // The cursor is on the last column here, and behind it there.
            piece.insert(0, b'\r');
        }
        // A selector widens a character in the last column. The crate loses it
        // where the row has to scroll, and then panics.
        let selector = "\u{fe0f}".as_bytes();
        if col + 1 >= cols && piece.windows(selector.len()).any(|at| at == selector) {
            piece.insert(0, b'\r');
        }
        let csi = piece.iter().position(|&b| b == b'[').filter(|&at| {
            let before = piece[..at].last();
            before == Some(&b'\x1b')
        });
        // A sub-parameter leaves out every control but SGR here.
        if csi.is_some() && piece.contains(&b':') && piece.last() != Some(&b'm') {
            return None;
        }
        let plain_csi = csi.is_some_and(|at| !matches!(piece[at + 1], b'<'..=b'?'));
        match piece.last() {
            // The margins stop a cursor outside them as well here, when it
            // moves towards them, and do not scroll by it.
            Some(b'A' | b'B' | b'E' | b'F') if plain_csi && outside => return None,
            Some(b'M') if piece.ends_with(b"\x1bM") && outside => return None,
            // Rows count from the top margin under origin mode here.
            Some(b'd') if plain_csi && screen.origin_mode() => return None,
            // A region that is none is no region here, and one that is puts
            // the cursor in the corner. A cursor saved under origin mode goes
            // no further down than the region there is when it is restored.
            Some(b'r') if plain_csi => {
                let (first, last) = margins(&piece, rows);
                if first >= last {
                    return None;
                }
                piece.extend(b"\x1b[H\x1b7");
            }
            // They save the cursor and restore it here, and do nothing there.
            Some(b's' | b'u') if plain_csi => return None,
            // The history is the terminal's here, and the main screen's there.
            Some(b'J') if screen.alternate_screen() && piece.contains(&b'3') => return None,
            // Both screens have one cursor, region and origin mode here, and
            // each its own there. Each has a save of its own for the
            // attributes here, and both have one there.
            Some(b'h' | b'l') if !plain_csi && switches_screens(&piece) => {
                if outside || (top, bottom) != (0, rows - 1) || screen.origin_mode() {
                    piece.splice(0..0, *b"\x1b[?6l\x1b[r");
                }
                piece.extend(b"\x1b[?6l\x1b[r\x1b[H\x1b[m\x1b7");
            }
            Some(b'@') if plain_csi => {
                // The crate inserts behind a wide character that the cursor is
                // on the second half of.
                let cells = screen.rows().nth(row.into())?.cells();
                if cells.iter().any(super::Cell::is_wide) {
                    return None;
                }
            }
            // Lines deleted from the top of the screen go to the history, and
            // the cursor goes to the left margin with both.
            Some(b'M') if plain_csi && row == 0 => return None,
            Some(b'L' | b'M') if plain_csi => piece.insert(0, b'\r'),
            // The kinds of an underline, which the crate does not know.
            Some(b'm') if plain_csi => {
                let mut params = piece[2..].split(|&b| b == b';');
                if params.any(|param| param.starts_with(b"4:")) {
                    return None;
                }
            }
            // Two ways to move that the crate does not have.
            Some(b'a' | b'e') if plain_csi => return None,
            // Insert mode, which the crate does not have.
            Some(b'h') if plain_csi => piece.extend(b"\x1b[4l"),
            // Swapped colours, whose end is a visual bell here.
            Some(b'h') if piece.starts_with(b"\x1b[?") => {
                let mut modes = piece[3..piece.len() - 1].split(|&b| b == b';');
                if modes.any(|mode| mode == b"5") {
                    return None;
                }
            }
            // A request for another size, which comes to a callback of its own
            // there, filled in with the size there is.
            Some(b't') if csi.is_some_and(|at| piece[at + 1..].starts_with(b"8")) => return None,
            _ => {}
        }
        Some(piece)
    }

    /// False when the crate panics.
    fn process(&mut self, bytes: &[u8]) -> bool {
        let theirs = AssertUnwindSafe(|| self.theirs.process(bytes));
        if catch_unwind(theirs).is_err() {
            return false;
        }
        self.ours.process(bytes);
        true
    }

    fn feed_both(&mut self, bytes: &[u8]) {
        self.ours.process(bytes);
        self.theirs.process(bytes);
    }

    /// A resize, and around it what keeps to what both do alike. The copy ends
    /// origin mode and keeps a wrap that is to come. It brings a saved cursor
    /// onto the screen when that is restored, and the crate at once.
    fn set_size(&mut self, rows: u16, cols: u16) {
        let screen = self.ours.screen();
        let (was, alternate) = (screen.size(), screen.alternate_screen());
        let (origin, wrap) = (screen.origin_mode(), screen.wrap_next());
        if origin {
            self.feed_both(b"\x1b[?6l");
        }
        if wrap {
            self.feed_both(b"\r");
        }
        self.ours.set_size(nz(rows), nz(cols));
        // The crate's history is that of the screen on display.
        if alternate {
            self.theirs.process(b"\x1b[?47l");
        }
        resize_as_the_copy_does(&mut self.theirs, rows, cols);
        if alternate {
            self.theirs.process(b"\x1b[?47h");
        }
        if rows < was.0.get() || cols != was.1.get() {
            self.feed_both(b"\x1b7");
        }
    }

    fn assert_same(&mut self, whence: &dyn Fn() -> String) {
        let (a, b) = (self.ours.screen(), self.theirs.screen());
        let (pen, fg, bg) = (a.attrs(), same_color(b.fgcolor()), same_color(b.bgcolor()));
        // With a wrap to come the crate's cursor is behind the last column.
        let (row, col) = a.cursor_position();
        let cursor = (row, col + u16::from(a.wrap_next()));
        assert_eq!(
            state!(a, cursor, pen!(pen, pen.fgcolor, pen.bgcolor), |row| {
                our_line(a.rows().nth(row.into()).unwrap())
            }),
            state!(b, b.cursor_position(), pen!(b, fg, bg), |row| {
                their_line(b, row)
            }),
            "{}",
            whence()
        );
        let calls = core::mem::take(&mut self.ours.callbacks_mut().0);
        let their_calls = core::mem::take(&mut self.theirs.callbacks_mut().0);
        assert_eq!(calls, their_calls, "{}", whence());
    }

    fn assert_same_history(&self, whence: &dyn Fn() -> String) {
        let ours = our_history(self.ours.screen());
        let theirs = their_history(self.theirs.screen());
        assert_eq!(ours.len(), theirs.len(), "{}", whence());
        for (row, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
            assert_eq!(ours, theirs, "history row {row}, {}", whence());
        }
    }
}

/// Whether `piece` is a control that does something from where the cursor is.
fn starts_from_the_cursor(piece: &[u8]) -> bool {
    match piece {
        [b'\x08'..=b'\x0c', ..] | [b'\x1b', b'M'] => true,
        [b'\x1b', b'[', .., last] => b"@ABDJKLMPXd".contains(last),
        _ => false,
    }
}

/// Whether a list of private modes names one that switches screens.
fn switches_screens(list: &[u8]) -> bool {
    [&b"47"[..], b"1049"]
        .iter()
        .any(|mode| list.windows(mode.len()).any(|at| at == *mode))
}

/// The first and the last row that a plain `CSI r` sets, both from 0.
fn margins(csi: &[u8], rows: u16) -> (u16, u16) {
    let text = core::str::from_utf8(csi).expect("a CSI is ASCII");
    let text = text.trim_start_matches(['\r', '\x1b', '[']);
    let mut given = text.trim_end_matches('r').split(';').map(|param| {
        let first = param.split(':').next().unwrap_or_default();
        first.parse().unwrap_or(0)
    });
    let (top, bottom) = (given.next().unwrap_or(0), given.next().unwrap_or(0));
    let bottom = if bottom == 0 { rows } else { bottom.min(rows) };
    (u16::max(top, 1) - 1, bottom - 1)
}

/// The crate fills a taller screen with a blank row for each one that its
/// history has dropped, and the copy does not (see [`super::grid`]).
fn resize_as_the_copy_does<CB: ::vt100::Callbacks>(
    parser: &mut ::vt100::Parser<CB>,
    rows: u16,
    cols: u16,
) {
    let was = parser.screen().size().0.get();
    let held = u16::try_from(parser.screen().scrollback_len()).unwrap_or(u16::MAX);
    if rows > was && held < rows - was {
        parser.set_size(nz(was + held), nz(cols));
        parser.screen_mut().clear_scrollback();
    }
    parser.set_size(nz(rows), nz(cols));
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).expect("a size above 0")
}

/// A fixed sequence of numbers, so that a failure can be repeated.
pub(crate) struct Numbers(pub(crate) u64);

impl Numbers {
    pub(crate) fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % n
    }

    pub(crate) fn size(&mut self) -> (u16, u16) {
        let (rows, cols) = (2 + self.below(7), 2 + self.below(18));
        (rows.try_into().unwrap(), cols.try_into().unwrap())
    }

    fn one_of<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
        of[self.below(of.len())]
    }

    /// A piece of what an application writes, most of it well formed.
    pub(crate) fn piece(&mut self) -> Vec<u8> {
        match self.below(16) {
            0..=2 => (0..1 + self.below(30))
                .map(|_| b' ' + u8::try_from(self.below(95)).unwrap())
                .collect(),
            3..=4 => self.one_of(CHARACTERS).as_bytes().to_vec(),
            5..=6 => self.one_of(CONTROLS).as_bytes().to_vec(),
            7 => self.one_of(SEQUENCES).as_bytes().to_vec(),
            8 => b"\r\n".repeat(1 + self.below(9)),
            9 => self.one_of(SCREENS).as_bytes().to_vec(),
            10..=11 => {
                let mut sgr = b"\x1b[".to_vec();
                for i in 0..self.below(4) {
                    if i > 0 {
                        sgr.push(b';');
                    }
                    sgr.extend(self.one_of(RENDITIONS).bytes());
                }
                sgr.push(b'm');
                sgr
            }
            _ => {
                let mut csi = b"\x1b[".to_vec();
                if self.below(6) == 0 {
                    csi.push(b"?>=!"[self.below(4)]);
                }
                for i in 0..self.below(4) {
                    if i > 0 {
                        csi.push(if self.below(12) == 0 { b':' } else { b';' });
                    }
                    csi.extend(self.one_of(PARAMETERS).bytes());
                }
                if self.below(12) == 0 {
                    csi.push(b" $\"'"[self.below(4)]);
                }
                csi.push(FINALS[self.below(FINALS.len())]);
                csi
            }
        }
    }
}

const CHARACTERS: &[&str] = &[
    "\u{6771}", // two columns
    "e\u{301}",
    "\u{26a0}\u{fe0f}", // one column, then two
    "\u{fe0f}",
    "\u{301}",
    "\u{1f468}\u{200d}\u{1f469}",
    "\u{fffd}",
    "\u{85}",
    "\u{2500}",
    "\u{2500}\u{2500}\u{2500}\u{2510}x\u{2502}", // several of one column
    "\u{e01}\u{e47}",
    "\u{a0}",
    "\u{6f22}\u{5b57}\u{304b}\u{306a}",
];
const CONTROLS: &[&str] = &[
    "\r\n", "\n", "\r", "\t", "\x08", "\x0b", "\x0c", "\x0e", "\x07", "\x01", "\x1a", "\x7f",
];
const SEQUENCES: &[&str] = &[
    "\x1b7",
    "\x1b8",
    "\x1bc",
    "\x1bM",
    "\x1b=",
    "\x1b>",
    "\x1bg",
    "\x1b\\",
    "\x1b(0",
    "\x1b[?25l",
    "\x1b[?25h",
    "\x1b[?6h",
    "\x1b[?6l",
    "\x1b[?1h",
    "\x1b[?1l",
    "\x1b[?2004h",
    "\x1b[?1;2004l",
    "\x1b[?1000;1006h",
    "\x1b]0;t\x07",
    "\x1b]1;icon\x1b\\",
    "\x1b]2;a;b\x07",
    "\x1b]52;c;AAAA\x07",
    "\x1b]777;note\x07",
    "\x1bP1$r0m\x1b\\",
    "\x1b_Ga=d\x1b\\",
    "\x1b[3J",
    "\x1b[5 q",
    "\x1b[7 q",
    "\x1b[2;4r",
    "\x1b[r",
];
/// To the alternate screen and back, in both ways the crate knows.
const SCREENS: &[&str] = &["\x1b[?1049h", "\x1b[?1049l", "\x1b[?47h", "\x1b[?47l"];
/// Parameters of an SGR, a colour whole or cut short among them.
const RENDITIONS: &[&str] = &[
    "",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "7",
    "8",
    "9",
    "22",
    "23",
    "24",
    "27",
    "31",
    "39",
    "44",
    "49",
    "97",
    "104",
    "38;5;196",
    "48;5;22",
    "38;2;1;2;3",
    "48:2:4:5:6",
    "38:5:9",
    "38;5",
    "48;2;1",
    "48;5;300",
    "58;5;1",
    "9:1",
];
const PARAMETERS: &[&str] = &[
    "", "0", "1", "2", "3", "4", "5", "8", "9", "17", "25", "47", "1049", "65535",
];
const FINALS: &[u8] = b"@ABCDEFGHIJKLMPSTXZ`abcdefghlnqrstu";

fn compare(streams: u64, seed: u64) {
    let mut cut_short = 0;
    'streams: for stream in 0..streams {
        let mut numbers = Numbers(seed ^ stream.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let (rows, cols) = numbers.size();
        let history = [0, 3, 50][numbers.below(3)];
        let mut pair = Pair::new(rows, cols, history);
        let mut fed = format!("seed {seed}, stream {stream}: {rows}x{cols}, history {history}");
        for _ in 0..3 + numbers.below(12) {
            if numbers.below(5) == 0 {
                let (rows, cols) = numbers.size();
                fed.push_str(&format!("\n  resized to {rows}x{cols}"));
                pair.set_size(rows, cols);
            } else {
                fed.push_str("\n  fed ");
                for _ in 0..1 + numbers.below(5) {
                    let Some(bytes) = pair.comparable(numbers.piece()) else {
                        continue;
                    };
                    fed.push_str(&format!("\"{}\" ", bytes.escape_ascii()));
                    if !pair.process(&bytes) {
                        cut_short += 1;
                        continue 'streams;
                    }
                }
            }
            pair.assert_same(&|| fed.clone());
        }
        // The main screen's, which the crate does not tell behind the other.
        pair.feed_both(b"\x1b[?47l");
        pair.assert_same_history(&|| fed.clone());
    }
    assert!(cut_short <= streams / 50, "{cut_short} of {streams}");
}

#[test]
fn the_module_draws_what_the_crate_draws() {
    compare(1_500, 1);
}

#[test]
#[ignore = "a long random search, run by hand when upstream has a new version"]
fn the_module_draws_what_the_crate_draws_for_long() {
    compare(200_000, 2);
}

/// How many sequences were handed over as not carried out.
#[derive(Default)]
struct HandedOver(usize);

impl super::Callbacks for HandedOver {
    fn unhandled_escape(&mut self, _: &mut super::Screen, _: Option<u8>, _: Option<u8>, _: u8) {
        self.0 += 1;
    }
    fn unhandled_csi(
        &mut self,
        _: &mut super::Screen,
        _: Option<u8>,
        _: Option<u8>,
        _: &[&[u16]],
        _: char,
    ) {
        self.0 += 1;
    }
}

impl ::vt100::Callbacks for HandedOver {
    fn unhandled_escape(&mut self, _: &mut ::vt100::Screen, _: Option<u8>, _: Option<u8>, _: u8) {
        self.0 += 1;
    }
    fn unhandled_csi(
        &mut self,
        _: &mut ::vt100::Screen,
        _: Option<u8>,
        _: Option<u8>,
        _: &[&[u16]],
        _: char,
    ) {
        self.0 += 1;
    }
}

/// What this copy does on purpose and the crate does not. A line that fails
/// says that the crate does it now too, so the change here can go.
#[test]
fn the_copy_differs_where_it_means_to() {
    let handed_over = |bytes: &[u8]| {
        let (rows, cols) = (nz(2), nz(4));
        let mut ours = super::Parser::new_with_callbacks(rows, cols, 0, HandedOver::default());
        ours.process(bytes);
        let mut theirs = ::vt100::Parser::new_with_callbacks(rows, cols, 0, HandedOver::default());
        theirs.process(bytes);
        (ours.callbacks().0, theirs.callbacks().0)
    };
    // Blink, conceal and strikethrough are attributes of a cell here.
    for sgr in ["5", "6", "8", "9", "25", "28", "29"] {
        let seen = handed_over(format!("\x1b[{sgr}m").as_bytes());
        assert_eq!(seen, (0, 1), "SGR {sgr}");
    }
    // Every kind of underline is one here.
    for sgr in ["21", "4:0", "4:1", "4:2", "4:3", "4:4", "4:5"] {
        let seen = handed_over(format!("\x1b[{sgr}m").as_bytes());
        assert_eq!(seen, (0, 1), "SGR {sgr}");
    }
    // Line wrap can be switched off here, and a line feed can return.
    for mode in ["?7h", "?7l", "20h", "20l"] {
        let seen = handed_over(format!("\x1b[{mode}").as_bytes());
        assert_eq!(seen, (0, 1), "mode {mode}");
    }
    // The end of swapped colours is a visual bell here.
    assert_eq!(handed_over(b"\x1b[?5h\x1b[?5l"), (1, 2));
    // The cursor goes down a row, or moves from where it is, and the screen is
    // filled, here.
    for sequence in ["D", "E", "[2a", "[2e", "#8"] {
        let seen = handed_over(format!("\x1b{sequence}").as_bytes());
        assert_eq!(seen, (0, 1), "ESC {sequence}");
    }
    // A colour cut short or malformed is handed over here. The crate drops it,
    // and the rest of the sequence with it, and says nothing.
    for sgr in ["38", "48;5", "38;2;1;2", "48;5;300", "38;2;1:1;2;3"] {
        let seen = handed_over(format!("\x1b[{sgr}m").as_bytes());
        assert_eq!(seen, (1, 0), "SGR {sgr}");
    }
    // A control other than SGR with a sub-parameter is handed over here, and
    // carried out there by the number before the colon.
    for sequence in ["2:1C", "1:1J", "2;3:1H", "1:3r"] {
        let seen = handed_over(format!("\x1b[{sequence}").as_bytes());
        assert_eq!(seen, (1, 0), "{sequence:?}");
    }
    // A request for another size of the window comes like any other.
    assert_eq!(handed_over(b"\x1b[8;5;20t"), (1, 0));
    // IND, NEL and DECSTR are carried out here, and so are the other names of a
    // save and of the switch of screens.
    for sequence in [
        "\x1bD",
        "\x1bE",
        "\x1b[!p",
        "\x1b[s",
        "\x1b[u",
        "\x1b[?1047h",
        "\x1b[?1047l",
        "\x1b[?1048h",
        "\x1b[?1048l",
    ] {
        let seen = handed_over(sequence.as_bytes());
        assert_eq!(seen, (0, 1), "{sequence:?}");
    }
}
