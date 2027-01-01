//! What real programs send: the sequences that the description of their
//! terminal gives them, and those that they try without asking. termlens
//! carries each one here out, so a screen after it has an empty
//! `Screen::unsupported`.

use super::vt100::Vt100Emulator;
use super::Emulator as _;
use crate::vt::upstream::Numbers;
use crate::{Color, Screen};

/// A screen of `cols` by `rows` after `reads`, one after the other.
fn after(cols: u16, rows: u16, reads: &[&[u8]]) -> Screen {
    let mut emu = Vt100Emulator::new(rows, cols, 20, crate::graphics::DEFAULT_CAPTURE, false);
    for read in reads {
        let mut at = 0;
        while at < read.len() {
            at += emu.process(&read[at..]).consumed;
        }
    }
    emu.snapshot()
}

/// The screen after `stream`, which is the same wherever a read ends: fed
/// whole, in two reads cut at every place, and a byte at a time.
fn screen(cols: u16, rows: u16, stream: &str) -> Screen {
    let bytes = stream.as_bytes();
    let whole = after(cols, rows, &[bytes]);
    for cut in 1..bytes.len() {
        let (start, end) = bytes.split_at(cut);
        assert_eq!(
            after(cols, rows, &[start, end]),
            whole,
            "{stream:?} cut at {cut}"
        );
    }
    let bytewise: Vec<&[u8]> = bytes.chunks(1).collect();
    assert_eq!(
        after(cols, rows, &bytewise),
        whole,
        "{stream:?} a byte at a time"
    );
    whole
}

/// A program puts the title of the window aside before it sets its own, and
/// gives it back when it ends.
#[test]
fn a_program_gives_the_title_back() {
    for (start, end) in [
        // Every curses program, by `smcup` and `rmcup`.
        ("\x1b[?1049h\x1b[22;0;0t", "\x1b[?1049l\x1b[23;0;0t"),
        // vim, by `t_ST` and `t_RT` of its own.
        ("\x1b[22;2t\x1b[22;1t", "\x1b[23;2t\x1b[23;1t"),
    ] {
        let stream = format!("\x1b]0;~/project\x07{start}\x1b]2;a.txt - VIM\x07text{end}");
        let s = screen(20, 4, &stream);
        assert_eq!(s.title(), "~/project", "{stream:?}");
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    }
    // A form that no terminal takes for it is listed, and does nothing.
    for other in ["22;3t", "22:0t", "22;0 t", "?22;0t"] {
        let s = screen(
            20,
            4,
            &format!("\x1b]2;a\x07\x1b[{other}\x1b]2;b\x07\x1b[23t"),
        );
        assert_eq!(s.unsupported(), [format!("^[[{other}").as_str()]);
        assert_eq!(s.title(), "b", "{other:?}");
    }
}

/// Without line wrap a character that comes when the row is full takes the
/// place of the last one, as in xterm (`dotext`, charproc.c 7047-7151), and
/// no row is marked as wrapped. Ten columns have room for nine digits and
/// one more.
#[test]
fn without_line_wrap_the_last_column_is_written_again() {
    for (stream, text, cursor) in [
        ("\x1b[?7l123456789abc", "123456789c\n", (0, 9)),
        ("\x1b[?7l123456789abc\rx", "x23456789c\n", (0, 1)),
        ("\x1b[?7l123456789abc\r\nx", "123456789c\nx", (1, 1)),
        // Switched off for a moment, to draw the corner at the bottom right.
        (
            "\x1b[2;10H\x1b[?7lc\x1b[?7h\x1b[Hx",
            "x\n         c",
            (0, 1),
        ),
        // The wrap that is to come when the mode is switched stays to come:
        // xterm keeps a flag of its own for it, and looks at the mode when
        // the next character is there.
        ("123456789a\x1b[?7lb", "123456789b\n", (0, 9)),
        ("123456789a\x1b[?7l\x1b[?7hb", "123456789a\nb", (1, 1)),
        ("\x1b[?7l123456789ab\x1b[?7hc", "123456789b\nc", (1, 1)),
        // REP draws one after the other too.
        ("\x1b[?7l12345678a\x1b[9b", "12345678aa\n", (0, 9)),
        // In insert mode there is nothing behind the last column to move.
        (
            "abcdefghij\x1b[9G\x1b[4;20l\x1b[4h\x1b[?7lxyz",
            "abcdefghxz\n",
            (0, 9),
        ),
        // Both resets switch it on.
        ("\x1b[?7l\x1b[!p123456789ab", "123456789a\nb", (1, 1)),
        ("\x1b[?7l\x1bc123456789ab", "123456789a\nb", (1, 1)),
    ] {
        let s = screen(10, 2, stream);
        assert_eq!(s.text(), text, "{stream:?}");
        assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}");
        assert_eq!(
            s.row_wrapped(0),
            cursor == (1, 1) && !stream.contains('\n'),
            "{stream:?}"
        );
    }
}

/// A character of two columns is not drawn where there is only one, and one
/// whose second half is drawn over leaves a blank in the colours in force.
#[test]
fn without_line_wrap_a_wide_character_needs_its_two_columns() {
    for (stream, text) in [
        ("\x1b[?7l12345678\u{6771}", "12345678\u{6771}"),
        ("\x1b[?7l123456789\u{6771}", "123456789"),
        ("\x1b[?7l123456789\u{6771}x", "123456789x"),
        ("\x1b[?7l123456789a\u{6771}", "123456789a"),
        ("\x1b[?7l12345678\u{6771}\u{6771}", "12345678\u{6771}"),
        ("\x1b[?7l12345678\u{6771}xy", "12345678 y"),
        // It ends the wrap that was to come, as in xterm.
        ("123456789a\x1b[?7l\u{6771}\x1b[?7hx", "123456789x"),
        // A mark has no column and joins the last character.
        ("\x1b[?7l123456789abe\u{301}", "123456789e\u{301}"),
        // U+FE0F asks for an emoji of two columns. In the last one there is
        // no room for it, so the character stays as it was.
        (
            "\x1b[?7l12345678\u{26a0}\u{fe0f}",
            "12345678\u{26a0}\u{fe0f}",
        ),
        ("\x1b[?7l123456789\u{26a0}\u{fe0f}", "123456789\u{26a0}"),
        ("\x1b[?7l123456789\u{26a0}\u{fe0f}x", "123456789x"),
        ("\x1b[4h\x1b[?7l123456789\u{26a0}\u{fe0f}x", "123456789x"),
        ("\x1b[4h\x1b[?7l123456789\u{6771}x", "123456789x"),
    ] {
        let s = screen(10, 2, stream);
        assert_eq!(s.text(), format!("{text}\n"), "{stream:?}");
        assert!(!s.row_wrapped(0), "{stream:?}");
        assert!(s.unsupported().is_empty(), "{stream:?}");
    }
    let s = screen(10, 1, "\x1b[?7l12345678\x1b[7;41m\u{6771}\x1b[0;1;42mx");
    let half = s.cell(0, 8).unwrap();
    assert_eq!((half.contents(), half.style().bg), ("", Color::Indexed(2)));
    assert!(
        !half.style().reverse && !half.style().bold,
        "{:?}",
        half.style()
    );
    assert_eq!(s.cell(0, 9).unwrap().contents(), "x");
}

/// xterm's own way to draw text, one character at a time: the cursor never
/// leaves the last column, and a flag says that a wrap is to come.
struct Xterm {
    /// `'\0'` is the second half of a wide character.
    rows: Vec<Vec<char>>,
    row: usize,
    col: usize,
    do_wrap: bool,
    wraparound: bool,
}

impl Xterm {
    /// `WrapLine`, charproc.c 6966-6980.
    fn wrap_line(&mut self) {
        self.col = 0;
        if self.row + 1 < self.rows.len() {
            self.row += 1;
        } else {
            self.rows.remove(0);
            self.rows.push(vec![' '; self.rows[0].len()]);
        }
    }

    /// `dotext` with one character, charproc.c 7033-7172.
    fn draw(&mut self, c: char, width: usize) {
        let cols = self.rows[0].len();
        if std::mem::take(&mut self.do_wrap) && self.wraparound {
            self.wrap_line();
        }
        if self.col + width > cols {
            if !self.wraparound {
                return;
            }
            self.wrap_line();
        }
        let row = &mut self.rows[self.row];
        if row[self.col] == '\0' {
            row[self.col - 1] = ' ';
        }
        if row.get(self.col + width) == Some(&'\0') {
            row[self.col + width] = ' ';
        }
        row[self.col] = c;
        if width == 2 {
            row[self.col + 1] = '\0';
        }
        self.do_wrap = self.col + width == cols;
        self.col = (self.col + width).min(cols - 1);
    }

    fn text(&self) -> String {
        let rows = self.rows.iter().map(|row| {
            let text: String = row.iter().filter(|&&c| c != '\0').collect();
            text.trim_end().to_owned()
        });
        rows.collect::<Vec<_>>().join("\n")
    }
}

/// Whatever is written while line wrap is switched on and off, the screen is
/// the one that xterm's way to draw gives.
#[test]
fn line_wrap_on_and_off_draws_as_xterm_does() {
    for stream in 0..600 {
        let mut numbers = Numbers(stream);
        let (rows, cols) = numbers.size();
        let mut xterm = Xterm {
            rows: vec![vec![' '; cols.into()]; rows.into()],
            row: 0,
            col: 0,
            do_wrap: false,
            wraparound: true,
        };
        let mut sent = String::new();
        for _ in 0..30 {
            match numbers.below(8) {
                0 => {
                    sent.push_str("\x1b[?7l");
                    xterm.wraparound = false;
                }
                1 => {
                    sent.push_str("\x1b[?7h");
                    xterm.wraparound = true;
                }
                2 => {
                    sent.push('\u{6771}');
                    xterm.draw('\u{6771}', 2);
                }
                3 => {
                    let col = numbers.below(cols.into());
                    sent.push_str(&format!("\x1b[{}G", col + 1));
                    (xterm.col, xterm.do_wrap) = (col, false);
                }
                _ => {
                    for _ in 0..1 + numbers.below(12) {
                        let c = char::from(b'a' + u8::try_from(numbers.below(26)).unwrap());
                        sent.push(c);
                        xterm.draw(c, 1);
                    }
                }
            }
        }
        let bytes = sent.as_bytes();
        let whole = after(cols, rows, &[bytes]);
        assert_eq!(whole.text(), xterm.text(), "{cols}x{rows}: {sent:?}");
        let cursor = (whole.cursor().0.into(), whole.cursor().1.into());
        assert_eq!(cursor, (xterm.row, xterm.col), "{cols}x{rows}: {sent:?}");
        assert_eq!(whole.line_wrap(), xterm.wraparound, "{sent:?}");
        let bytewise: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(after(cols, rows, &bytewise), whole, "{sent:?}");
    }
}
