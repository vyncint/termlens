//! What a terminal shows, in words that both terminals can be put into, and
//! the differences between two such pictures.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use unicode_normalization::UnicodeNormalization;

use crate::generate::Size;

/// A colour as an application names it, before any theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Colour {
    #[default]
    Default,
    /// One of the palette. xterm can name one past its end: a restored
    /// background of red, green and blue, which it no longer knows for one.
    Indexed(u32),
    Rgb(u8, u8, u8),
}

/// The attributes, each with the word a message uses for it.
pub(crate) const ATTRIBUTES: [&str; 8] = [
    "bold",
    "dim",
    "italic",
    "underline",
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
    /// The emulator panicked, with this message, and nothing else here
    /// means anything.
    pub(crate) panicked: Option<String>,
}

/// What can differ, in the order it is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Part {
    Panic,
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
    pub(crate) const ALL: [Part; 9] = [
        Part::Panic,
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
            Part::Panic => "panic",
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

/// Text as xterm keeps it. What draws nothing is left out: xterm drops the
/// marks for a direction and the joiners, and a variation selector where it
/// changes nothing. Whether a selector made a character wider is seen in the
/// cells. Then a letter and an accent are one character where Unicode has
/// one, also where a joiner was between them.
pub(crate) fn as_drawn(text: &str) -> String {
    let draws = |c: &char| {
        !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}')
    };
    text.chars().filter(draws).nfc().collect()
}

/// A cell's character without its accents. Of a letter with two accents
/// xterm keeps one and the letter together, and Unicode's order decides
/// which one that should be, so two that read the same differ here. What the
/// accents are is seen in the row's text.
fn base(code: u16) -> u16 {
    char::from_u32(u32::from(code))
        .and_then(|c| c.nfd().next())
        .map_or(code, |c| u32::from(c) as u16)
}

impl Picture {
    /// Of an emulator that panicked.
    pub(crate) fn none(size: Size, panicked: String) -> Self {
        let Size { cols, rows } = size;
        let blank = Cell {
            code: 0x20,
            look: Look::default(),
        };
        Self {
            cols,
            rows,
            cells: vec![blank; usize::from(cols) * usize::from(rows)],
            lines: vec![String::new(); usize::from(rows)],
            wrapped: vec![false; usize::from(rows)],
            history: History::Unknown,
            cursor: (1, 1),
            reported: (1, 1),
            modes: BTreeMap::new(),
            shape: 2,
            title: String::new(),
            panicked: Some(panicked),
        }
    }

    fn cell(&self, row: usize, col: usize) -> Cell {
        self.cells[row * usize::from(self.cols) + col]
    }

    /// What differs, `self` being xterm's picture.
    pub(crate) fn differences(&self, other: &Picture) -> Vec<Difference> {
        if let Some(message) = &other.panicked {
            return vec![Difference {
                part: Part::Panic,
                says: format!("termlens's emulator panicked: {message}"),
            }];
        }
        let mut found = Vec::new();
        let mut note = |part: Part, says: String| found.push(Difference { part, says });
        assert_eq!((self.cols, self.rows), (other.cols, other.rows));
        for row in 0..usize::from(self.rows) {
            if let Some(says) = self.text_of_row(other, row) {
                note(Part::Text, says);
            }
            for says in self.looks_of_row(other, row) {
                note(Part::Look, says);
            }
            // The last row has no next one to go on in. xterm notes a wrap
            // there all the same, below a scroll region that ends above it.
            if self.wrapped[row] != other.wrapped[row] && row + 1 < usize::from(self.rows) {
                let (yes, no) = if self.wrapped[row] {
                    ("xterm", "termlens")
                } else {
                    ("termlens", "xterm")
                };
                // `CSI 2 K` erases the cursor's own row and no other.
                let row = row + 1;
                let here = [self.cursor.0, other.cursor.0].map(usize::from) == [row; 2];
                let whose = if here { ", the cursor's," } else { "" };
                note(
                    Part::Wrap,
                    format!(
                        "row {row}{whose} goes on in the next row in {yes}, and ends there in {no}"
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

    /// How the characters of a row differ: what it reads, and the first
    /// column that is not the same. That one alone when both read the same.
    fn text_of_row(&self, other: &Picture, row: usize) -> Option<String> {
        let (a, b) = (&self.lines[row], &other.lines[row]);
        let cell = (0..usize::from(self.cols))
            .map(|col| (col, self.cell(row, col).code, other.cell(row, col).code))
            .find(|(_, a, b)| base(*a) != base(*b));
        let (row, column) = (row + 1, cell.map(|(col, ..)| col + 1).unwrap_or_default());
        if a != b {
            // Two that differ in an accent alone have the same cells.
            let from = match column {
                0 => String::new(),
                _ => format!(" (from column {column})"),
            };
            return Some(format!(
                "row {row} reads {a:?} in xterm, {b:?} in termlens{from}"
            ));
        }
        cell.map(|(_, a, b)| {
            let (a, b) = (code(a), code(b));
            format!("row {row}, column {column} holds {a} in xterm, {b} in termlens")
        })
    }

    /// The columns of a row that are drawn in another way, side by side ones
    /// together.
    fn looks_of_row(&self, other: &Picture, row: usize) -> Vec<String> {
        let looks = |col: usize| (self.cell(row, col).look, other.cell(row, col).look);
        let mut out = Vec::new();
        let mut col = 0;
        while col < usize::from(self.cols) {
            let from = col;
            let (a, b) = looks(col);
            while col < usize::from(self.cols) && looks(col) == (a, b) {
                col += 1;
            }
            if a != b {
                out.push(format!(
                    "row {}, {} is {a} in xterm, {b} in termlens",
                    row + 1,
                    counted("column", from, col)
                ));
            }
        }
        out
    }

    /// The screen as rows between bars, for somebody to look at. A cell with
    /// a look of its own shows in the list under the rows.
    pub(crate) fn drawn(&self, name: &str) -> String {
        if let Some(message) = &self.panicked {
            return format!("{name}: no screen, since the emulator panicked: {message}\n");
        }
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
            let after = (0..usize::from(self.cols))
                .rev()
                .take_while(|col| self.cell(row, *col).code == 0x20)
                .count();
            let _ = write!(out, "    |{}{}", self.lines[row], " ".repeat(after));
            out.push_str(if self.wrapped[row] {
                "| wraps\n"
            } else {
                "|\n"
            });
        }
        if blank > 0 {
            let _ = writeln!(out, "    and {blank} blank below");
        }
        let mut from = 0;
        while from < usize::from(self.rows) {
            let looks = self.looks(from);
            let mut end = from + 1;
            while end < usize::from(self.rows) && self.looks(end) == looks {
                end += 1;
            }
            for look in looks {
                let _ = writeln!(out, "    {}, {look}", counted("row", from, end));
            }
            from = end;
        }
        match &self.history {
            History::Printed(text) if !text.is_empty() => {
                let _ = writeln!(out, "    its history prints as {}", first_of(text));
            }
            History::Rows(rows) if !rows.is_empty() => {
                let _ = writeln!(out, "    its history has the rows {}", first_of(rows));
            }
            _ => {}
        }
        out
    }

    /// The cells of a row that are not plain: which columns, and how they
    /// are drawn.
    fn looks(&self, row: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut col = 0;
        while col < usize::from(self.cols) {
            let look = self.cell(row, col).look;
            let from = col;
            while col < usize::from(self.cols) && self.cell(row, col).look == look {
                col += 1;
            }
            if look != Look::default() {
                out.push(format!("{}: {look}", counted("column", from, col)));
            }
        }
        out
    }
}

/// The rows or columns from `from` to the one before `end`, which count from
/// 0 here and from 1 in what is said.
fn counted(what: &str, from: usize, end: usize) -> String {
    if from + 1 == end {
        format!("{what} {end}")
    } else {
        format!("{what}s {}-{end}", from + 1)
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

/// A history as it is quoted, and no more of it than somebody reads: a
/// thousand rows of 80 columns would bury the rest of the message.
fn first_of(history: &(impl fmt::Debug + ?Sized)) -> String {
    let quoted = format!("{history:?}");
    match quoted.char_indices().nth(MOST_OF_A_HISTORY) {
        Some((end, _)) => format!("{}…", &quoted[..end]),
        None => quoted,
    }
}

const MOST_OF_A_HISTORY: usize = 300;

/// How the two histories differ: in where their rows end, or in what they
/// say.
fn history(xterm: &Picture, termlens: &Picture) -> Option<String> {
    let (History::Printed(printed), History::Rows(rows)) = (&xterm.history, &termlens.history)
    else {
        return None;
    };
    if printed_as(printed, rows, usize::from(xterm.cols)) {
        return None;
    }
    let drawn = |text: &str| -> String { text.split_whitespace().collect() };
    let what = if drawn(printed) == drawn(&rows.concat()) {
        "the history has other row ends: it prints"
    } else {
        "the history prints"
    };
    Some(format!(
        "{what} as {} in xterm, and has the rows {} in termlens",
        first_of(printed),
        first_of(rows)
    ))
}

/// Whether `printed` is `rows` of `cols` columns, one after another, with
/// the end of a row printed as a line end, or as nothing where it wrapped.
/// xterm prints the blanks a program wrote at the end of a row, and termlens
/// leaves them out of its history.
pub(crate) fn printed_as(printed: &str, rows: &[String], cols: usize) -> bool {
    // Where the next row can begin. Between two rows that are joined, a
    // blank can be the end of the one or the beginning of the other.
    let mut starts = vec![printed];
    for row in rows {
        let row = row.trim_end();
        // A row ends at the last column or before it. One that wrapped was
        // full, but for a last column that a wide character did not fit in.
        // So a history of blank rows alone leaves two places for each row,
        // and not one for every blank in it.
        let most = cols.saturating_sub(width(row));
        let least = most.saturating_sub(1);
        let mut next = Vec::new();
        for start in starts {
            let Some(mut rest) = start.strip_prefix(row) else {
                continue;
            };
            for blanks in 0..=most {
                if let Some(line) = rest.strip_prefix('\n') {
                    next.push(line);
                }
                if blanks >= least {
                    next.push(rest);
                }
                let mut left = rest.chars();
                if !left.next().is_some_and(|c| c != '\n' && c.is_whitespace()) {
                    break;
                }
                rest = left.as_str();
            }
        }
        next.sort_by_key(|rest| rest.len());
        next.dedup_by_key(|rest| rest.len());
        starts = next;
    }
    starts.iter().any(|rest| rest.is_empty())
}

/// How many columns `text` takes.
fn width(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            c if crate::stream::joins(c) => 0,
            c if crate::stream::is_wide(c.encode_utf8(&mut [0; 4]).as_bytes()) => 2,
            _ => 1,
        })
        .sum()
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
        let size = Size {
            cols,
            rows: u16::try_from(rows.len()).unwrap(),
        };
        Picture {
            cells,
            lines: rows.iter().map(|r| (*r).to_owned()).collect(),
            panicked: None,
            ..Picture::none(size, String::new())
        }
    }

    #[test]
    fn a_panic_is_the_only_thing_that_is_said() {
        let size = Size { cols: 4, rows: 2 };
        let none = Picture::none(size, "index out of bounds".to_owned());
        let found = plain(4, &["ab", ""]).differences(&none);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].part, Part::Panic);
        assert!(found[0].says.ends_with("index out of bounds"), "{found:?}");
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

    /// The list of known differences goes by it: `CSI 2 K` ends the line of the
    /// row that it erases, and one that ends another line is a fault.
    #[test]
    fn a_row_that_goes_on_is_the_cursors_or_another() {
        let mut a = plain(4, &["ab", "", "cd"]);
        for (row, says) in [
            (
                1,
                "row 1, the cursor's, goes on in the next row in xterm, and ends there in termlens",
            ),
            (
                2,
                "row 1 goes on in the next row in xterm, and ends there in termlens",
            ),
        ] {
            a.cursor = (row, 1);
            a.reported = a.cursor;
            let mut b = a.clone();
            a.wrapped[0] = true;
            let found: Vec<String> = a.differences(&b).into_iter().map(|d| d.says).collect();
            assert_eq!(found, [says]);
            b.cursor.0 += 1;
            b.reported = b.cursor;
            assert!(
                a.differences(&b)
                    .iter()
                    .all(|d| !d.says.contains("the cursor's")),
                "where they differ it is nobody's"
            );
            a.wrapped[0] = false;
        }
    }

    /// A wide character takes two columns, so the place cannot be counted
    /// from what a row reads.
    #[test]
    fn a_row_that_reads_differently_says_from_which_column() {
        let mut a = plain(6, &["漢", "ab"]);
        a.cells[1].code = 0;
        let mut b = a.clone();
        b.lines[0] = "漢x".to_owned();
        b.cells[2].code = 0x78;
        b.lines[1] = "ab\u{353}".to_owned();
        let says: Vec<String> = a.differences(&b).into_iter().map(|d| d.says).collect();
        assert_eq!(
            says,
            [
                "row 1 reads \"漢\" in xterm, \"漢x\" in termlens (from column 3)",
                "row 2 reads \"ab\" in xterm, \"ab\\u{353}\" in termlens"
            ]
        );
    }

    #[test]
    fn a_mode_only_one_terminal_knows_is_not_compared() {
        let a = plain(4, &["ab"]);
        let mut b = a.clone();
        b.modes.insert("?2026".to_owned(), true);
        assert_eq!(a.differences(&b), []);
        assert_eq!(b.differences(&a), []);
    }

    fn rows(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|r| (*r).to_owned()).collect()
    }

    #[test]
    fn a_history_is_compared_row_by_row() {
        let mut xterm = plain(4, &["efgh", "i"]);
        xterm.history = History::Printed("1\nabcd".to_owned());
        let mut termlens = plain(4, &["efgh", "i"]);
        termlens.history = History::Rows(rows(&["1", "abcd"]));
        assert_eq!(xterm.differences(&termlens), []);
        for wrong in [
            &["abcd"][..],
            &["1", "", "abcd"],
            &["1", "abxd"],
            &["1"],
            &[],
        ] {
            termlens.history = History::Rows(rows(wrong));
            let found = xterm.differences(&termlens);
            assert_eq!(found.len(), 1, "{found:?}");
            assert_eq!(found[0].part, Part::History);
            // A blank row more, and the text is the same.
            assert_eq!(found[0].says.contains("other row ends"), wrong.len() == 3);
        }
    }

    #[test]
    fn a_long_history_does_not_bury_the_message() {
        let mut xterm = plain(4, &["efgh"]);
        xterm.history = History::Printed("漢漢\n".repeat(1000));
        let mut termlens = plain(4, &["efgh"]);
        termlens.history = History::Rows(rows(&["漢漢"; 999]));
        let says = &xterm.differences(&termlens)[0].says;
        assert!(says.chars().count() < 800, "{says}");
        assert!(says.ends_with("… in termlens"), "{says}");
        assert!(xterm.drawn("xterm").ends_with("…\n"));
        assert_eq!(first_of(&rows(&["a", "b"])), r#"["a", "b"]"#);
    }

    fn prints(printed: &str, history: &[&str]) -> bool {
        printed_as(printed, &rows(history), 4)
    }

    #[test]
    fn a_wrapped_row_is_printed_without_its_line_end() {
        assert!(prints("", &[]));
        assert!(prints("\n", &[""]));
        assert!(!prints("\n", &[]));
        assert!(!prints("", &[""]));
        assert!(prints("abcdefgh\n", &["abcd", "efgh"]));
        assert!(prints("東a京\n", &["東a", "京"]));
        // Wrapped, and the row it went on in is blank by now.
        assert!(prints("abcd\n", &["abcd", ""]));
        // Too short to have wrapped.
        assert!(!prints("ab\ncd\n", &["ab", "", "cd"]));
        assert!(!prints("abcd\n", &["ab", "cd"]));
        assert!(!prints("ab\n\ncd\n", &["ab", "cd"]));
    }

    #[test]
    fn blanks_at_the_end_of_a_row_do_not_count() {
        assert!(prints("ab  \ncd\n\n", &["ab", "cd", ""]));
        assert!(prints("ab\u{a0}\n  x \n", &["ab", "  x"]));
        // A wrapped row with blanks at its end, and one before the next.
        assert!(prints("ab   cd\n", &["ab", " cd"]));
        assert!(prints("ab  cd\n", &["ab", "cd"]));
        assert!(prints("    cd\n", &["", "cd"]));
    }

    /// So much that the next row can begin in two places at most, where every
    /// blank was one once. The list of them took gigabytes for a history of
    /// blank rows that wrapped.
    #[test]
    fn a_row_ends_at_the_last_column() {
        assert!(!prints("ab   \ncd\n", &["ab", "cd"]));
        assert!(!prints("ab   cd\n", &["ab", "cd"]));
        let blank = vec![String::new(); 300];
        assert!(printed_as(&" ".repeat(300 * 80), &blank, 80));
        assert!(!printed_as(&" ".repeat(300 * 80 + 1), &blank, 80));
    }

    #[test]
    fn a_wrap_on_the_last_row_goes_nowhere() {
        let a = plain(4, &["ab", "cd"]);
        let mut b = a.clone();
        b.wrapped[1] = true;
        assert_eq!(a.differences(&b), []);
        b.wrapped[0] = true;
        assert_eq!(a.differences(&b).len(), 1);
    }

    #[test]
    fn looks_side_by_side_are_one_difference() {
        let a = plain(6, &["abcdef"]);
        let mut b = a.clone();
        for col in [1, 2, 3, 5] {
            b.cells[col].look.set("italic", true);
        }
        let says: Vec<String> = a.differences(&b).into_iter().map(|d| d.says).collect();
        assert_eq!(
            says,
            [
                "row 1, columns 2-4 is plain in xterm, italic in termlens",
                "row 1, column 6 is plain in xterm, italic in termlens"
            ]
        );
    }

    #[test]
    fn what_draws_nothing_is_left_out_of_the_text() {
        assert_eq!(as_drawn("e\u{301}a\u{200d}\u{fe0f}b\u{353}"), "éab\u{353}");
        assert_eq!(as_drawn("a\u{200b}\u{308}"), "ä");
    }

    /// xterm keeps `x` and two marks, where Unicode puts the second one with
    /// the letter.
    #[test]
    fn two_accents_read_the_same_whichever_is_with_the_letter() {
        let mut a = plain(4, &["x\u{323}\u{308}"]);
        a.lines[0] = as_drawn(&a.lines[0]);
        a.cells.truncate(4);
        a.cells[0].code = 'x' as u32 as u16;
        let mut b = a.clone();
        b.cells[0].code = '\u{1e8d}' as u32 as u16;
        assert_eq!(a.differences(&b), []);
        b.cells[0].code = 'y' as u32 as u16;
        assert_eq!(a.differences(&b).len(), 1);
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
             row 2, column 1: bold fg=1\n"
        );
    }
}
