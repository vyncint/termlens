//! A row in the form a search reads it, and what counts as a match there.
//!
//! [`Screen::contains`](super::Screen::contains) tells a test author the
//! rules. They are made here, once, for the screen and for the history: a
//! line is found before and after it scrolls off, or not at all (#983).

use std::borrow::Cow;
use std::ops::Range;

use unicode_normalization::UnicodeNormalization;

use crate::terminal::MAX_DIMENSION;
use crate::width::{char_columns, columns};

/// One row: its text, and the column that each byte of it came from.
#[derive(Clone)]
pub(super) struct Line {
    /// The row's cells one after another, each folded by itself, one with
    /// nothing in it as a space, and the white space at the end trimmed.
    text: String,
    /// The column of the cell a byte came from, for each byte of the text
    /// and of what was trimmed, and the column after the last cell. So an
    /// empty match at the end of the text has a column too: the one a
    /// character printed next would start at.
    ///
    /// Borrowed where every cell gave one byte: byte `n` is from column `n`
    /// in every such row.
    cols: Cow<'static, [u16]>,
}

/// The columns of a row where every cell gave one byte.
static ONE_BYTE_EACH: [u16; MAX_DIMENSION as usize + 1] = {
    let mut cols = [0; MAX_DIMENSION as usize + 1];
    let mut col = 0;
    while col <= MAX_DIMENSION {
        cols[col as usize] = col;
        col += 1;
    }
    cols
};

impl Line {
    /// The row whose cells hold `text`, one ASCII character each.
    pub(super) fn of_ascii_cells(text: String) -> Self {
        let cols = match ONE_BYTE_EACH.get(..=text.len()) {
            Some(cols) => Cow::Borrowed(cols),
            None => (0..=text.len()).map(column).collect(),
        };
        Self { text, cols }.trimmed()
    }

    /// Whether the row was made [of ASCII cells](Self::of_ascii_cells), so
    /// that its text is what the application sent, and no fold changes it.
    pub(super) fn is_ascii_cells(&self) -> bool {
        matches!(self.cols, Cow::Borrowed(_))
    }

    /// The row made of `cells`, as `(column, contents)`, each of them folded
    /// by `fold`. `end` is the column after the last.
    pub(super) fn of_cells<'a>(
        cells: impl Iterator<Item = (u16, &'a str)>,
        end: u16,
        fold: fn(&mut String, &str),
    ) -> Self {
        let mut line = Self::with_room(usize::from(end));
        for (col, contents) in cells {
            line.push(col, contents, fold);
        }
        line.ended(end)
    }

    /// A row of the history, which keeps the text of the cells and not the
    /// cells, as a literal needle is looked for in it. It is cut where the
    /// emulator cut it, so its columns are the ones the row had on the
    /// screen (#580).
    pub(super) fn of_history(text: &str) -> Self {
        let mut line = Self::with_room(text.len());
        let mut col = 0;
        for cell in cells(text) {
            line.push(column(col), cell, push_literal);
            col += columns(cell);
        }
        line.ended(column(col))
    }

    fn with_room(bytes: usize) -> Self {
        Self {
            text: String::with_capacity(bytes),
            cols: Cow::Owned(Vec::with_capacity(bytes + 1)),
        }
    }

    fn push(&mut self, col: u16, contents: &str, fold: fn(&mut String, &str)) {
        let before = self.text.len();
        fold(&mut self.text, contents);
        if self.text.len() == before {
            self.text.push(' ');
        }
        self.cols.to_mut().resize(self.text.len(), col);
    }

    fn ended(mut self, end: u16) -> Self {
        self.cols.to_mut().push(end);
        self.trimmed()
    }

    fn trimmed(mut self) -> Self {
        self.text.truncate(self.text.trim_end().len());
        self
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// The column of the cell that byte `at` came from.
    pub(super) fn col(&self, at: usize) -> Option<u16> {
        self.cols.get(at).copied()
    }

    /// The column of each byte in `bytes`, a part of the text.
    pub(super) fn cols(&self, bytes: Range<usize>) -> &[u16] {
        &self.cols[bytes]
    }

    /// The first match of `needle`, a [`literal`], at or after byte `from`.
    pub(super) fn find(&self, needle: &str, mut from: usize) -> Option<Range<usize>> {
        while let Some(found) = self.text.get(from..)?.find(needle) {
            let start = from + found;
            let end = start + needle.len();
            if self.begins_cell(start) && self.ends_cell(end) {
                return Some(start..end);
            }
            from = self.after(start);
        }
        None
    }

    /// The byte after the character that begins at byte `at`.
    pub(super) fn after(&self, at: usize) -> usize {
        at + self.text[at..].chars().next().map_or(1, char::len_utf8)
    }

    /// Whether the row starts with `part`, as whole characters.
    pub(super) fn starts_with(&self, part: &str) -> bool {
        self.text.starts_with(part) && self.ends_cell(part.len())
    }

    /// Whether the row ends with `part`, as whole characters.
    pub(super) fn ends_with(&self, part: &str) -> bool {
        self.text.ends_with(part) && self.begins_cell(self.text.len() - part.len())
    }

    /// Whether a match may begin at byte `at`: where a cell begins, since
    /// what comes later in a cell is a mark on its character.
    fn begins_cell(&self, at: usize) -> bool {
        at == 0 || at == self.text.len() || self.cols[at - 1] != self.cols[at]
    }

    /// Whether a match may end before byte `at`: where a cell ends, or where
    /// the rest of the cell shows nothing of its own, such as the joiner
    /// behind each person of a family but the last.
    fn ends_cell(&self, at: usize) -> bool {
        let Some(last) = at.checked_sub(1).map(|byte| self.cols[byte]) else {
            return true;
        };
        self.text[at..]
            .char_indices()
            .take_while(|(byte, _)| self.cols[at + byte] == last)
            .all(|(_, ch)| shows_nothing(ch))
    }
}

/// A history row is at most 22,000 bytes, so this loses nothing.
fn column(col: usize) -> u16 {
    u16::try_from(col).unwrap_or(u16::MAX)
}

/// `text` cut into what the grid would put in one cell each: a character
/// that has a width, and the characters without one behind it.
fn cells(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let end = rest
            .char_indices()
            .skip(1)
            .find(|&(_, ch)| char_columns(ch) != Some(0))
            .map_or(rest.len(), |(at, _)| at);
        let (cell, after) = rest.split_at(end);
        rest = after;
        (!cell.is_empty()).then_some(cell)
    })
}

/// `needle` as it is compared, or `None` where nothing of it is: an empty
/// one, and one of nothing but [presentation selectors](PRESENTATION).
pub(super) fn literal(needle: &str) -> Option<String> {
    let mut out = String::with_capacity(needle.len());
    if needle.is_ascii() {
        out.push_str(needle);
    } else {
        for cell in cells(needle) {
            push_literal(&mut out, cell);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// U+FE0E and U+FE0F ask for the text or the emoji look of the character
/// before them. An editor hardly shows whether one is there, so a literal
/// needle is compared without them.
const PRESENTATION: [char; 2] = ['\u{fe0e}', '\u{fe0f}'];

/// Append the contents of one cell, or a part of a needle that would be in
/// one, as a literal needle is compared: in NFC, without the
/// [presentation selectors](PRESENTATION).
pub(super) fn push_literal(out: &mut String, cell: &str) {
    if cell.is_ascii() {
        out.push_str(cell);
    } else {
        out.extend(cell.chars().filter(|ch| !PRESENTATION.contains(ch)).nfc());
    }
}

/// Append `s` in NFC, the form that the `regex` methods read a row in.
/// ASCII is NFC already — no ASCII character decomposes, or composes with
/// the one after it — so it is copied, and that is the shape of virtually
/// every cell and every needle.
#[cfg(feature = "regex")]
pub(super) fn push_nfc(out: &mut String, s: &str) {
    if s.is_ascii() {
        out.push_str(s);
    } else {
        out.extend(s.nfc());
    }
}

/// Whether `ch`, behind another character in its cell, shows nothing of its
/// own: joiners, direction marks, variation selectors, tags. Unicode calls
/// these `Default_Ignorable_Code_Point`. They can change how the characters
/// around them look, but a reader who sees `ش` sees it with and without the
/// non-joiner behind it, where a mark under it makes it another character.
fn shows_nothing(ch: char) -> bool {
    matches!(
        ch,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

#[cfg(test)]
mod tests {
    use super::{cells, literal, push_literal, shows_nothing, Line, PRESENTATION};
    use crate::screen::{Cell, Location, Screen, Style, TermState};
    use crate::width::{char_columns, columns};

    /// A screen of one row per line, 24 columns wide.
    fn shown(lines: &[&str]) -> Screen {
        let text = lines.join("\n");
        Screen::parse(&format!(
            "size: 24x{}  cursor: hidden\n{text}\n",
            lines.len()
        ))
        .expect("the lines fit")
    }

    /// What the search says of a screen that shows `line`, and of the same
    /// line in the history.
    fn found(line: &str, needle: &str) -> bool {
        let screen = shown(&[line]);
        let on_screen = screen.find(needle).map(|(_, col)| col);
        assert_eq!(screen.contains(needle), on_screen.is_some(), "{needle:?}");
        assert_eq!(
            screen.find_all(needle).first().map(|&(_, col)| col),
            on_screen
        );
        let in_history = literal(needle).and_then(|needle| {
            let line = Line::of_history(line);
            line.find(&needle, 0).and_then(|at| line.col(at.start))
        });
        assert_eq!(on_screen, in_history, "{needle:?} in {line:?}");
        on_screen.is_some()
    }

    /// The table of #983: a base is not found under a mark, whether or not
    /// Unicode has one character for the two, and a presentation selector
    /// makes no difference.
    #[test]
    fn a_match_is_whole_characters() {
        for (line, needle, expected) in [
            // `q` with U+0353, which NFC leaves as two characters.
            ("q\u{353}", "q", false),
            ("q\u{353}", "\u{353}", false),
            ("q\u{353}", "q\u{353}", true),
            ("xq\u{353}y", "xq", false),
            ("xq\u{353}y", "\u{353}y", false),
            ("xq\u{353}y", "y", true),
            ("xq\u{353}y", "xq\u{353}y", true),
            // `e` with U+0301, which NFC makes one.
            ("cafe\u{301}", "cafe", false),
            ("cafe\u{301}", "caf", true),
            ("cafe\u{301}", "caf\u{e9}", true),
            ("caf\u{e9}", "cafe\u{301}", true),
            // Thai: a consonant, a vowel sign above it and a tone mark.
            ("\u{e17}\u{e35}\u{e48}", "\u{e17}", false),
            ("\u{e17}\u{e35}\u{e48}", "\u{e17}\u{e35}", false),
            ("\u{e17}\u{e35}\u{e48}", "\u{e17}\u{e35}\u{e48}", true),
            // The sign with and without the selector of its emoji look.
            ("\u{26a0}\u{fe0f} Low", "\u{26a0}", true),
            ("\u{26a0}\u{fe0f} Low", "\u{26a0} Low", true),
            ("\u{26a0}\u{fe0f} Low", "\u{26a0}\u{fe0f} Low", true),
            ("\u{26a0} Low", "\u{26a0}\u{fe0f} Low", true),
            ("\u{26a0}\u{fe0e} Low", "\u{26a0}\u{fe0f} Low", true),
            ("\u{26a0}\u{fe0f} Low", "\u{fe0f}", false),
            ("\u{26a0}\u{fe0f} Low", "\u{fe0f} Low", true),
            // A keycap is a digit, a selector and a mark that shows.
            ("1\u{fe0f}\u{20e3} one", "1", false),
            ("1\u{fe0f}\u{20e3} one", "1\u{20e3}", true),
            // A family: each person but the last has a joiner behind it.
            ("\u{1f468}\u{200d}\u{1f469}", "\u{1f468}", true),
            ("\u{1f468}\u{200d}\u{1f469}", "\u{1f469}", true),
            (
                "\u{1f468}\u{200d}\u{1f469}",
                "\u{1f468}\u{200d}\u{1f469}",
                true,
            ),
            ("\u{1f468}\u{200d}\u{1f469}", "\u{1f468}\u{1f469}", false),
            ("\u{1f468}\u{200d}\u{1f469}", "\u{200d}", false),
            // The Persian for "books" is the word for "book", a non-joiner
            // and the ending.
            (
                "\u{6a9}\u{62a}\u{627}\u{628}\u{200c}\u{647}\u{627}",
                "\u{6a9}\u{62a}\u{627}\u{628}",
                true,
            ),
            // What shows nothing does not hide a mark behind it.
            ("q\u{200d}\u{353}", "q", false),
            // Another selector: the same character in another form.
            ("\u{845b}\u{e0100}", "\u{845b}", true),
            // A vowel sign of Kirat Rai has a column of its own, and NFC
            // makes one character of two of them. They are in two cells, so
            // the needle is two characters as well.
            ("\u{16d67}\u{16d67}", "\u{16d67}\u{16d67}", true),
            ("\u{16d67}\u{16d67}", "\u{16d67}", true),
        ] {
            assert_eq!(found(line, needle), expected, "{needle:?} in {line:?}");
        }
    }

    /// A needle that spans rows begins and ends with whole characters too.
    #[test]
    fn a_match_across_rows_is_whole_characters() {
        let s = shown(&["xq\u{353}", "q\u{353}x"]);
        for (needle, at) in [
            ("q\nq", None),
            ("q\u{353}\nq", None),
            ("\u{353}\nq\u{353}", None),
            ("q\u{353}\nq\u{353}", Some((0, 1))),
            ("q\u{353}\nq\u{353}x", Some((0, 1))),
            ("\nq", None),
            ("\nq\u{353}", Some((1, 0))),
        ] {
            assert_eq!(s.find(needle), at, "{needle:?}");
            assert_eq!(s.contains(needle), at.is_some(), "{needle:?}");
        }
        let s = shown(&["\u{26a0}\u{fe0f}", "\u{1f468}\u{200d}\u{1f469}"]);
        assert_eq!(s.find("\u{26a0}\n\u{1f468}"), Some((0, 0)));
    }

    /// A mask covers what `find_all` finds, and no mark or joiner more.
    #[test]
    fn a_mask_covers_what_is_found() {
        let s = shown(&["q\u{353}q \u{26a0}\u{fe0f}\u{26a0}", "q"]);
        assert_eq!(s.find_all("q"), [(0, 1), (1, 0)]);
        assert_eq!(
            s.mask_matching("q", '#').text(),
            "q\u{353}# \u{26a0}\u{fe0f}\u{26a0}\n#"
        );
        assert_eq!(s.find_all("\u{26a0}"), [(0, 3), (0, 5)]);
        assert_eq!(s.mask_matching("\u{26a0}", '#').text(), "q\u{353}q ###\nq");
        for nothing in ["", "\u{353}", "\u{fe0f}", "\u{200d}"] {
            assert_eq!(s.mask_matching(nothing, '#').text(), s.text());
        }
    }

    /// A cell that was never drawn, or was erased, is a space in a match.
    #[test]
    fn a_cell_with_nothing_in_it_is_a_space() {
        let cells = ["a", "", "", "b", ""]
            .map(|contents| Cell::new(contents.to_owned(), Style::default(), false, false));
        let s = Screen::from_parts(5, 1, 0, 0, true, cells.into(), TermState::default());
        assert_eq!(s.find("a  b"), Some((0, 0)));
        assert_eq!(s.find(" b"), Some((0, 2)));
        assert_eq!(s.find("ab"), None);
        assert_eq!(s.find("\u{26a0}"), None);
        assert_eq!(s.mask_matching(" ", '#').text(), "a##b");
    }

    /// A needle of no character is found nowhere, unlike an empty one, which
    /// every text holds.
    #[test]
    fn a_needle_of_selectors_alone_is_found_nowhere() {
        let s = shown(&["\u{26a0}\u{fe0f} Low", "plain"]);
        for needle in ["\u{fe0f}", "\u{fe0e}", "\u{fe0f}\u{fe0e}"] {
            assert!(!s.contains(needle), "{needle:?}");
            assert_eq!(s.find(needle), None);
            assert!(s.find_all(needle).is_empty());
            assert_eq!(s.locate(needle), None);
        }
        assert!(s.contains(""));
        assert_eq!(s.find(""), Some((0, 0)));
        assert_eq!(s.locate(""), Some(Location::Screen { row: 0, col: 0 }));
    }

    /// The regular expressions see the selectors: a pattern can name one, or
    /// leave it out.
    #[cfg(feature = "regex")]
    #[test]
    fn a_pattern_reads_the_selectors_as_they_are() {
        let s = shown(&["\u{26a0}\u{fe0f} Low"]);
        let found = |pattern: &str| s.matches(&regex::Regex::new(pattern).unwrap());
        assert!(found("\u{26a0}\u{fe0f} Low"));
        assert!(!found("\u{26a0} Low"));
        assert!(found(r"\u{26a0}\u{fe0f}? Low"));
        assert!(found("^\u{26a0}"));
    }

    /// What `find` has to answer, said another way: the needle and the row
    /// are cut into cells, and the needle's are looked for among the row's,
    /// one for one.
    fn by_cells(line: &str, needle: &str) -> Option<u16> {
        let folded = |text: &str| -> Vec<String> {
            let mut all = Vec::new();
            for cell in cells(text) {
                let mut out = String::new();
                push_literal(&mut out, cell);
                all.push(out);
            }
            all
        };
        let row = folded(line.trim_end());
        let wanted = folded(&needle.replace(PRESENTATION, ""));
        if wanted.first()?.chars().next().and_then(char_columns) == Some(0) {
            return None;
        }
        let at = (0..=row.len().checked_sub(wanted.len())?).find(|&at| {
            let (last, before) = wanted.split_last().expect("not empty");
            row[at..].starts_with(before)
                && row[at + before.len()]
                    .strip_prefix(last.as_str())
                    .is_some_and(|rest| rest.chars().all(shows_nothing))
        })?;
        let before: String = cells(line).take(at).collect();
        Some(u16::try_from(columns(&before)).unwrap())
    }

    /// Every part of many rows, and every part of one row in another, is
    /// found where the cells say, on the screen and in the history.
    #[test]
    fn the_search_agrees_with_the_cells() {
        const PIECES: [&str; 16] = [
            "q",
            "q\u{353}",
            "q\u{200d}",
            "q\u{200d}\u{353}",
            "e",
            "e\u{301}",
            "\u{e9}",
            "e\u{323}\u{302}",
            "\u{26a0}",
            "\u{26a0}\u{fe0f}",
            "\u{1f468}\u{200d}",
            "\u{1f468}",
            "\u{6771}\u{301}",
            "\u{6771}",
            " ",
            " \u{301}",
        ];
        // xorshift: the same rows on every run.
        let mut state = 0x9e37_79b9_u32;
        let mut pick = |n: usize| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as usize % n
        };
        let (mut hits, mut misses) = (0, 0);
        let mut previous = String::from("q");
        for _ in 0..150 {
            let line: String = (0..1 + pick(6)).map(|_| PIECES[pick(16)]).collect();
            for text in [&line, &previous] {
                let bounds: Vec<usize> = (0..=text.len())
                    .filter(|&at| text.is_char_boundary(at))
                    .collect();
                for (n, &start) in bounds.iter().enumerate() {
                    for &end in &bounds[n + 1..] {
                        let needle = &text[start..end];
                        let expected = by_cells(&line, needle);
                        let screen = shown(&[&line]);
                        assert_eq!(
                            screen.find(needle).map(|(_, col)| col),
                            expected,
                            "{needle:?} in {line:?}"
                        );
                        assert_eq!(found(&line, needle), expected.is_some());
                        if expected.is_some() {
                            hits += 1;
                        } else {
                            misses += 1;
                        }
                    }
                }
            }
            previous = line;
        }
        // Both answers often enough to mean something.
        assert!(hits > 2000 && misses > 2000, "{hits} found, {misses} not");
    }
}
