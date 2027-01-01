//! What a terminal shows, in words that both terminals can be put into, and
//! the differences between two such pictures.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use unicode_normalization::UnicodeNormalization;

/// A colour as an application names it, before any theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Colour {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// The attributes, each with the word a message uses for it.
pub(crate) const ATTRIBUTES: [&str; 9] = [
    "bold",
    "dim",
    "italic",
    "underline",
    "double-underline",
    "blink",
    "reverse",
    "conceal",
    "strikethrough",
];

/// How a cell is drawn: bit `i` of `on` is `ATTRIBUTES[i]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Look {
    pub(crate) on: u16,
    pub(crate) fg: Colour,
    pub(crate) bg: Colour,
}

impl Look {
    pub(crate) fn set(&mut self, name: &str, on: bool) {
        let bit = ATTRIBUTES
            .iter()
            .position(|a| *a == name)
            .expect("an attribute from the list");
        if on {
            self.on |= 1 << bit;
        }
    }
}

impl fmt::Display for Look {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut words: Vec<String> = ATTRIBUTES
            .iter()
            .enumerate()
            .filter(|(i, _)| self.on & (1 << i) != 0)
            .map(|(_, name)| (*name).to_owned())
            .collect();
        for (name, colour) in [("fg", self.fg), ("bg", self.bg)] {
            match colour {
                Colour::Default => {}
                Colour::Indexed(i) => words.push(format!("{name}={i}")),
                Colour::Rgb(r, g, b) => words.push(format!("{name}=#{r:02x}{g:02x}{b:02x}")),
            }
        }
        if words.is_empty() {
            return f.write_str("plain");
        }
        f.write_str(&words.join(" "))
    }
}

/// One cell: the low 16 bits of its character, which is all xterm says of
/// it, and its look. The second column of a wide character holds 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cell {
    pub(crate) code: u16,
    pub(crate) look: Look,
}

/// The rows that have left the top of the main screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum History {
    /// A terminal that says where each row ends.
    Rows(Vec<String>),
    /// xterm prints its history and its screen in one piece, a wrapped row
    /// joined to the next.
    Printed(String),
    /// The alternate screen is up, and xterm then prints nothing else.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    /// Row by row.
    pub(crate) cells: Vec<Cell>,
    /// Each row's text in full, combining marks and all, without the blanks
    /// at its end.
    pub(crate) lines: Vec<String>,
    /// Whether the text goes on in the next row, by a wrap.
    pub(crate) wrapped: Vec<bool>,
    pub(crate) history: History,
    /// Row and column, counted from 1 on the screen.
    pub(crate) cursor: (u16, u16),
    /// The answer to `CSI 6 n`, which counts from the margin in origin mode.
    pub(crate) reported: (u16, u16),
    /// The modes a terminal knows, and whether each is on. `?` for the
    /// private ones, as in `?25`.
    pub(crate) modes: BTreeMap<String, bool>,
    /// The cursor as `DECSCUSR` numbers it: 1 to 6.
    pub(crate) shape: u8,
    pub(crate) title: String,
}

/// What can differ, in the order it is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Part {
    Text,
    Look,
    Cursor,
    Wrap,
    History,
    Mode,
    Shape,
    Title,
}

impl Part {
    pub(crate) const ALL: [Part; 8] = [
        Part::Text,
        Part::Look,
        Part::Cursor,
        Part::Wrap,
        Part::History,
        Part::Mode,
        Part::Shape,
        Part::Title,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Part::Text => "text",
            Part::Look => "look",
            Part::Cursor => "cursor",
            Part::Wrap => "wrap",
            Part::History => "history",
            Part::Mode => "mode",
            Part::Shape => "shape",
            Part::Title => "title",
        }
    }
}

/// One difference, with a sentence that says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Difference {
    pub(crate) part: Part,
    pub(crate) says: String,
}

/// Text as xterm keeps it: a letter and an accent are one character where
/// Unicode has one.
pub(crate) fn composed(text: &str) -> String {
    text.nfc().collect()
}

impl Picture {
    fn cell(&self, row: usize, col: usize) -> Cell {
        self.cells[row * usize::from(self.cols) + col]
    }

    /// What differs, `self` being xterm's picture.
    pub(crate) fn differences(&self, other: &Picture) -> Vec<Difference> {
        let mut found = Vec::new();
        let mut note = |part: Part, says: String| found.push(Difference { part, says });
        assert_eq!((self.cols, self.rows), (other.cols, other.rows));
        for row in 0..usize::from(self.rows) {
            for col in 0..usize::from(self.cols) {
                let (a, b) = (self.cell(row, col), other.cell(row, col));
                let at = format!("row {}, column {}", row + 1, col + 1);
                if a.code != b.code {
                    note(
                        Part::Text,
                        format!(
                            "{at} holds {} in xterm, {} in termlens",
                            code(a.code),
                            code(b.code)
                        ),
                    );
                }
                if a.look != b.look {
                    note(
                        Part::Look,
                        format!("{at} is {} in xterm, {} in termlens", a.look, b.look),
                    );
                }
            }
            if self.lines[row] != other.lines[row] {
                note(
                    Part::Text,
                    format!(
                        "row {} reads {:?} in xterm, {:?} in termlens",
                        row + 1,
                        self.lines[row],
                        other.lines[row]
                    ),
                );
            }
            if self.wrapped[row] != other.wrapped[row] {
                let (yes, no) = if self.wrapped[row] {
                    ("xterm", "termlens")
                } else {
                    ("termlens", "xterm")
                };
                note(
                    Part::Wrap,
                    format!(
                        "row {} goes on in the next row in {yes}, and ends there in {no}",
                        row + 1
                    ),
                );
            }
        }
        if self.cursor != other.cursor {
            note(
                Part::Cursor,
                format!(
                    "the cursor is at row {}, column {} in xterm, at row {}, column {} in termlens",
                    self.cursor.0, self.cursor.1, other.cursor.0, other.cursor.1
                ),
            );
        }
        if self.reported != other.reported {
            note(
                Part::Cursor,
                format!(
                    "`CSI 6 n` is answered {};{} by xterm, {};{} by termlens",
                    self.reported.0, self.reported.1, other.reported.0, other.reported.1
                ),
            );
        }
        if let Some(says) = history(self, other) {
            note(Part::History, says);
        }
        for (mode, xterm) in &self.modes {
            if let Some(termlens) = other.modes.get(mode) {
                if xterm != termlens {
                    let word = |on: bool| if on { "on" } else { "off" };
                    note(
                        Part::Mode,
                        format!(
                            "mode {mode} is {} in xterm, {} in termlens",
                            word(*xterm),
                            word(*termlens)
                        ),
                    );
                }
            }
        }
        if self.shape != other.shape {
            note(
                Part::Shape,
                format!(
                    "the cursor's shape (DECSCUSR) is {} in xterm, {} in termlens",
                    self.shape, other.shape
                ),
            );
        }
        if self.title != other.title {
            note(
                Part::Title,
                format!(
                    "the title is {:?} in xterm, {:?} in termlens",
                    self.title, other.title
                ),
            );
        }
        found
    }

    /// The screen as rows between bars, for somebody to look at. A cell with
    /// a look of its own shows in the list under the rows.
    pub(crate) fn drawn(&self, name: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{name}: {}x{}, cursor at row {}, column {}",
            self.cols, self.rows, self.cursor.0, self.cursor.1
        );
        // Blank rows at the end say nothing, and 80x24 has many.
        let blank = (0..usize::from(self.rows))
            .rev()
            .take_while(|row| *row > 0 && self.lines[*row].is_empty() && !self.wrapped[*row])
            .count();
        for row in 0..usize::from(self.rows) - blank {
            out.push_str("    |");
            // The character from the row's text, which has it in full.
            let mut text = self.lines[row].chars().peekable();
            for col in 0..usize::from(self.cols) {
                match self.cell(row, col).code {
                    0 => {}
                    code => match text.next() {
                        Some(c) => {
                            out.push(c);
                            while let Some(mark) = text.next_if(|c| crate::stream::joins(*c)) {
                                out.push(mark);
                            }
                        }
                        None => out.push(if code == 0x20 { ' ' } else { '?' }),
                    },
                }
            }
            out.push_str(if self.wrapped[row] {
                "| wraps\n"
            } else {
                "|\n"
            });
        }
        if blank > 0 {
            let _ = writeln!(out, "    and {blank} blank below");
        }
        for row in 0..usize::from(self.rows) {
            let mut col = 0;
            while col < usize::from(self.cols) {
                let look = self.cell(row, col).look;
                let from = col;
                while col < usize::from(self.cols) && self.cell(row, col).look == look {
                    col += 1;
                }
                if look != Look::default() {
                    let _ = writeln!(
                        out,
                        "    row {}, columns {}-{}: {look}",
                        row + 1,
                        from + 1,
                        col
                    );
                }
            }
        }
        out
    }
}

/// A cell's code for a message.
fn code(code: u16) -> String {
    match code {
        0 => "the second half of a wide character".to_owned(),
        0x20 => "a blank".to_owned(),
        _ => match char::from_u32(u32::from(code)) {
            Some(c) if !c.is_control() && !crate::stream::joins(c) => format!("`{c}`"),
            _ => format!("U+{code:04X}"),
        },
    }
}

/// Whether both keep the same history.
fn history(xterm: &Picture, termlens: &Picture) -> Option<String> {
    let (History::Printed(printed), History::Rows(rows)) = (&xterm.history, &termlens.history)
    else {
        return None;
    };
    // xterm's print goes on with the screen, whose rows are compared on
    // their own. So the screen's rows are its own here.
    let all: Vec<&str> = rows
        .iter()
        .map(String::as_str)
        .chain(xterm.lines.iter().map(String::as_str))
        .collect();
    if printed_as(printed, &all) {
        return None;
    }
    Some(format!(
        "with its history xterm prints {printed:?}, and termlens holds the history {rows:?}"
    ))
}

/// Whether `printed` is `rows`, one after another, with the end of a row
/// printed as a line end, or as nothing where it wrapped. xterm prints the
/// blanks a program wrote at the end of a row and leaves out those it did
/// not, and termlens does not tell the two apart.
pub(crate) fn printed_as(printed: &str, rows: &[&str]) -> bool {
    let Some((last, before)) = rows.split_last() else {
        return printed.is_empty();
    };
    // Where the next row can begin. Between two rows that are joined, a
    // blank can be the end of the one or the beginning of the other.
    let mut starts = vec![printed];
    for row in before {
        let mut next = Vec::new();
        for start in starts {
            let Some(after) = start.strip_prefix(row.trim_end_matches(' ')) else {
                continue;
            };
            let past = after.trim_start_matches(' ');
            if let Some(line) = past.strip_prefix('\n') {
                next.push(line);
            } else {
                // A row that wrapped holds something, if only blanks.
                let least = usize::from(after.len() == start.len());
                next.extend((least..=after.len() - past.len()).map(|blanks| &after[blanks..]));
            }
        }
        next.sort_by_key(|rest| rest.len());
        next.dedup_by_key(|rest| rest.len());
        starts = next;
    }
    starts.iter().any(|start| {
        start
            .strip_prefix(last.trim_end_matches(' '))
            .is_some_and(|rest| rest.trim_matches(' ').is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of `rows`, plain, with the cursor in the corner.
    pub(crate) fn plain(cols: u16, rows: &[&str]) -> Picture {
        let mut cells = Vec::new();
        for row in rows {
            let mut codes: Vec<u16> = row.chars().map(|c| c as u32 as u16).collect();
            codes.resize(usize::from(cols), 0x20);
            cells.extend(codes.into_iter().map(|code| Cell {
                code,
                look: Look::default(),
            }));
        }
        Picture {
            cols,
            rows: u16::try_from(rows.len()).unwrap(),
            cells,
            lines: rows.iter().map(|r| (*r).to_owned()).collect(),
            wrapped: vec![false; rows.len()],
            history: History::Unknown,
            cursor: (1, 1),
            reported: (1, 1),
            modes: BTreeMap::new(),
            shape: 2,
            title: String::new(),
        }
    }

    #[test]
    fn two_equal_pictures_do_not_differ() {
        let a = plain(4, &["ab", "", "cd"]);
        assert_eq!(a.differences(&a.clone()), []);
    }

    #[test]
    fn each_part_of_a_picture_is_compared() {
        type Change = fn(&mut Picture);
        let changes: [(Part, Change); 12] = [
            (Part::Text, |p| p.cells[1].code = 0x78),
            (Part::Text, |p| p.cells[2].code = 0),
            (Part::Text, |p| p.lines[0] = "a\u{353}b".to_owned()),
            (Part::Look, |p| p.cells[0].look.set("dim", true)),
            (Part::Look, |p| p.cells[3].look.bg = Colour::Indexed(4)),
            (Part::Look, |p| p.cells[3].look.fg = Colour::Rgb(1, 2, 3)),
            (Part::Cursor, |p| p.cursor.1 = 2),
            (Part::Cursor, |p| p.reported.0 = 2),
            (Part::Wrap, |p| p.wrapped[0] = true),
            (Part::Mode, |p| {
                p.modes.insert("?25".to_owned(), false);
            }),
            (Part::Shape, |p| p.shape = 5),
            (Part::Title, |p| p.title = "x".to_owned()),
        ];
        let mut a = plain(4, &["ab", "", "cd"]);
        a.modes.insert("?25".to_owned(), true);
        for (part, change) in changes {
            let mut b = a.clone();
            change(&mut b);
            let found = a.differences(&b);
            assert!(
                !found.is_empty() && found.iter().all(|d| d.part == part),
                "{}: {found:?}",
                part.name()
            );
        }
    }

    #[test]
    fn a_mode_only_one_terminal_knows_is_not_compared() {
        let a = plain(4, &["ab"]);
        let mut b = a.clone();
        b.modes.insert("?2026".to_owned(), true);
        assert_eq!(a.differences(&b), []);
        assert_eq!(b.differences(&a), []);
    }

    #[test]
    fn a_history_is_compared_past_the_line_ends_a_wrap_leaves_out() {
        let mut xterm = plain(4, &["efgh", "i"]);
        xterm.history = History::Printed("one\nabcdefgh\ni".to_owned());
        let mut termlens = plain(4, &["efgh", "i"]);
        let rows = |rows: &[&str]| History::Rows(rows.iter().map(|r| (*r).to_owned()).collect());
        termlens.history = rows(&["one", "abcd"]);
        assert_eq!(xterm.differences(&termlens), []);
        for wrong in [
            rows(&["abcd"]),
            rows(&["one", "", "abcd"]),
            rows(&["one", "abxd"]),
            rows(&[]),
        ] {
            termlens.history = wrong;
            let found = xterm.differences(&termlens);
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].part, Part::History);
        }
    }

    #[test]
    fn blanks_at_the_end_of_a_row_do_not_count() {
        assert!(printed_as("ab  \ncd\n\n", &["ab", "cd", "", ""]));
        assert!(printed_as("ab\n\n\n  x  ", &["ab", "", "", "  x"]));
        // A wrapped row with blanks at its end, and one before the next.
        assert!(printed_as("ab  cd", &["ab", "  cd"]));
        assert!(printed_as("ab  cd", &["ab", "cd"]));
        assert!(printed_as("ab  cd", &["ab", " cd"]));
        assert!(!printed_as("ab\ncd", &["ab"]));
        assert!(!printed_as("ab\ncd", &["ab", "", "cd"]));
        assert!(!printed_as("ab\n\ncd", &["ab", "cd"]));
    }

    #[test]
    fn a_picture_is_drawn_with_its_looks_under_it() {
        let mut a = plain(5, &["a漢", "b", "", ""]);
        a.cells[2].code = 0;
        a.cells[5].look.set("bold", true);
        a.cells[5].look.fg = Colour::Indexed(1);
        a.wrapped[0] = true;
        assert_eq!(
            a.drawn("xterm"),
            "xterm: 5x4, cursor at row 1, column 1\n    \
             |a漢  | wraps\n    |b    |\n    and 2 blank below\n    \
             row 2, columns 1-1: bold fg=1\n"
        );
    }
}
