//! The module beside the crate it was copied from: both are fed the same
//! bytes, with nothing of termlens in front, and must show the same.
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
pub(crate) type Shown<'a> = (&'a str, [bool; 7], super::Color, super::Color);

macro_rules! shown {
    ($cell:expr, $color:expr) => {
        (
            $cell.contents(),
            [
                $cell.is_wide(),
                $cell.is_wide_continuation(),
                $cell.bold(),
                $cell.dim(),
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

/// A cell that nothing was drawn on.
const BLANK: Shown<'_> = ("", [false; 7], super::Color::Default, super::Color::Default);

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
            fn resize(&mut self, _: &mut $screen, request: (u16, u16)) {
                self.0.push(format!("resize {request:?}"));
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
                // Which SGR is handed over differs on purpose.
                if (i1, i2, c) != (None, None, 'm') {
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
    pen: ([bool; 5], super::Color, super::Color),
    history: usize,
    rows: Vec<Line<'a>>,
}

/// A row: whether it wraps into the next, and its cells.
type Line<'a> = (bool, Vec<Shown<'a>>);

macro_rules! pen {
    ($pen:expr, $fg:expr, $bg:expr) => {
        (
            [
                $pen.bold(),
                $pen.dim(),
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
    ($screen:expr, $pen:expr, $line:expr) => {{
        let screen = $screen;
        State {
            cursor: screen.cursor_position(),
            modes: [
                screen.alternate_screen(),
                screen.application_cursor(),
                screen.bracketed_paste(),
                screen.hide_cursor(),
            ],
            pen: $pen,
            history: screen.scrollback_len(),
            rows: (0..screen.size().0.get()).map($line).collect(),
        }
    }};
}

fn our_line(row: &super::Row) -> Line<'_> {
    (row.wrapped(), row.cells().iter().map(ours).collect())
}

/// A row of the view on display, as wide as it is.
fn their_line(screen: &::vt100::Screen, row: u16) -> Line<'_> {
    let cells = (0..).map_while(|col| screen.cell(row, col));
    (screen.row_wrapped(row), cells.map(theirs).collect())
}

/// Every row of the history, oldest first.
fn our_history(screen: &super::Screen) -> Vec<String> {
    let cols = usize::from(screen.size().1.get());
    let rows = screen.scrollback_from(0);
    rows.map(|row| history_row(our_line(row), cols)).collect()
}

/// The same, from a copy of the screen, since the crate's history is read
/// through a view that has to be moved, which changes the rows in it.
fn their_history(screen: &::vt100::Screen) -> Vec<String> {
    let mut screen = screen.clone();
    let (rows, cols) = screen.size();
    let mut read = Vec::new();
    while read.len() < screen.scrollback_len() {
        let left = screen.scrollback_len() - read.len();
        screen.set_scrollback(left);
        let view = 0..u16::try_from(left.min(rows.get().into())).unwrap();
        read.extend(view.map(|row| history_row(their_line(&screen, row), cols.get().into())));
    }
    read
}

/// A row of the history up to the last cell that shows something, and whether
/// it wraps into the next.
///
/// The blank cells after it are not compared: both cut them off a row that goes
/// into the history, but one erased while blink was on is kept here, and the
/// crate has no blink. And where the crate has to widen a row to show it, the
/// row no longer wraps.
fn history_row((wrapped, mut cells): Line<'_>, cols: usize) -> String {
    while cells.last() == Some(&BLANK) {
        cells.pop();
    }
    format!("{:?}", (wrapped && cells.len() >= cols, cells))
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

    /// False when the crate panics, as it does at a selector that widens the
    /// last character of the last row. termlens draws that one itself
    /// (`draw_selector`), so neither is ever fed it.
    fn process(&mut self, bytes: &[u8]) -> bool {
        let theirs = AssertUnwindSafe(|| self.theirs.process(bytes));
        if catch_unwind(theirs).is_err() {
            return false;
        }
        self.ours.process(bytes);
        true
    }

    fn set_size(&mut self, rows: u16, cols: u16) {
        self.ours.set_size(nz(rows), nz(cols));
        self.theirs.set_size(nz(rows), nz(cols));
    }

    fn assert_same(&mut self, whence: &dyn Fn() -> String) {
        let (a, b) = (self.ours.screen(), self.theirs.screen());
        let (pen, fg, bg) = (a.attrs(), same_color(b.fgcolor()), same_color(b.bgcolor()));
        assert_eq!(
            state!(a, pen!(pen, pen.fgcolor, pen.bgcolor), |row| {
                our_line(a.rows().nth(row.into()).unwrap())
            }),
            state!(b, pen!(b, fg, bg), |row| their_line(b, row)),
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
    "\x1bD",
    "\x1bE",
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
    "\x1b[8;5;20t",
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
    "4:3",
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
                let bytes = (0..1 + numbers.below(5)).flat_map(|_| numbers.piece());
                let bytes: Vec<u8> = bytes.collect();
                fed.push_str(&format!("\n  fed \"{}\"", bytes.escape_ascii()));
                if !pair.process(&bytes) {
                    cut_short += 1;
                    continue 'streams;
                }
            }
            pair.assert_same(&|| fed.clone());
        }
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

/// How many CSI sequences were handed over as not carried out.
#[derive(Default)]
struct HandedOver(usize);

impl super::Callbacks for HandedOver {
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
    // A colour cut short or malformed is handed over here. The crate drops it,
    // and the rest of the sequence with it, and says nothing.
    for sgr in ["38", "48;5", "38;2;1;2", "48;5;300", "38;2;1:1;2;3"] {
        let seen = handed_over(format!("\x1b[{sgr}m").as_bytes());
        assert_eq!(seen, (1, 0), "SGR {sgr}");
    }
}
