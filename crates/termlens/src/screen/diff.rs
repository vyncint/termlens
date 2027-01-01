//! [`Screen::diff`]: what changed between two screens, rendered as only
//! the rows that changed with the changed columns marked (#246). A 24-row
//! grid printed twice hides exactly the failure a TUI test produces — one
//! cell moved, one colour changed — and the derived `Debug` of a `Screen`
//! is deliberately the compact `Display`, right for one screen and
//! unhelpful for two. This is the other half of the "readable failures"
//! promise the embedded screens started.

use std::fmt;

use super::{same_cursor, Cell, Screen, Style};

/// The difference between two screens. Built by [`Screen::diff`]; render it
/// with `{}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenDiff {
    before_size: (u16, u16),
    after_size: (u16, u16),
    before_cursor: (u16, u16, bool),
    after_cursor: (u16, u16, bool),
    /// `(row, col, before, after)` for every cell — within the overlap of
    /// the two grids — whose contents or style differ, in reading order.
    cells: Vec<(u16, u16, Cell, Cell)>,
    /// Rows within the overlap with no changed cell.
    unchanged_rows: u16,
    /// The `styles:` runs of each changed row, before and after, where
    /// they differ.
    style_changes: Vec<(u16, String, String)>,
    /// The changed rows, `(row, before, after, changed columns)`, each
    /// side's text clipped to the overlap's columns as [`overlap_text`]
    /// clips it, so the two sides line up under one marker line (#649).
    rows: Vec<(u16, String, String, Vec<u16>)>,
}

impl Screen {
    /// What changed from `self` to `other`: every cell whose contents or
    /// style differ, the cursor and size deltas, and the style runs of the
    /// rows that changed. Empty when the two screens show the same picture
    /// — size, cursor and every cell — which is narrower than `==`, since
    /// the out-of-band state (bells, repaints, title) is not a picture.
    ///
    /// The documented way to compare two screens outside insta:
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().args(["-c", "printf 'Counter: 1'; read q"]).spawn("sh")?;
    /// # t.wait_until(|s| s.contains("Counter: 1"))?;
    /// let a = t.screen();
    /// let b = t.screen();
    /// assert!(a.diff(&b).is_empty(), "{}", a.diff(&b));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    ///
    /// Two cells are the same when they look the same: an erased cell and a
    /// written space in the same style are one blank on every terminal, so
    /// they do not differ here even though [`Cell::contents`] distinguishes
    /// them (`""` against `" "`). That is what lets a screen rendered through
    /// a PTY be held against one built cell by cell, where every blank was
    /// written.
    ///
    /// A cell holding any other whitespace is that same blank: a no-break
    /// space (U+00A0) does not differ from a space, nor an ideographic
    /// space (U+3000) and the second column it takes from two of them. The
    /// text format trims such a character from the end of a row with the
    /// padding, so this is also what lets a screen be held against its own
    /// snapshot read back, or a text save against a JSON one. To tell one
    /// blank from another, compare [`Cell::contents`]:
    ///
    /// ```
    /// use termlens::Screen;
    ///
    /// let nbsp = Screen::parse("size: 4x1  cursor: 0,0\na\u{a0}b")?;
    /// let space = Screen::parse("size: 4x1  cursor: 0,0\na b")?;
    /// assert!(nbsp.diff(&space).is_empty());
    /// assert_ne!(nbsp.cell(0, 1), space.cell(0, 1));
    /// # Ok::<(), termlens::Error>(())
    /// ```
    ///
    /// Sizes that differ diff what overlaps, and the rendering says what was
    /// clipped and prints each row clipped to the overlap's columns. The rendering is plain text — no colour, so CI logs stay
    /// readable — and shows only the rows that changed, with a marker line
    /// under the changed columns and the style runs before and after.
    #[must_use]
    pub fn diff(&self, other: &Screen) -> ScreenDiff {
        let cols = self.cols().min(other.cols());
        let rows = self.rows().min(other.rows());
        let mut cells = Vec::new();
        let mut rows_out = Vec::new();
        let mut style_changes = Vec::new();
        let mut unchanged_rows = 0;
        for row in 0..rows {
            let mut changed_cols = Vec::new();
            for col in 0..cols {
                let (Some(a), Some(b)) = (self.cell(row, col), other.cell(row, col)) else {
                    continue;
                };
                let both_blank = || draws_nothing(self, row, col) && draws_nothing(other, row, col);
                if !same_picture(a, b, both_blank) {
                    changed_cols.push(col);
                    cells.push((row, col, a.clone(), b.clone()));
                }
            }
            if changed_cols.is_empty() {
                unchanged_rows += 1;
                continue;
            }
            rows_out.push((
                row,
                overlap_text(self, row, cols),
                overlap_text(other, row, cols),
                changed_cols,
            ));
            let before = row_styles(self, row, cols);
            let after = row_styles(other, row, cols);
            if before != after {
                style_changes.push((row, before, after));
            }
        }
        ScreenDiff {
            before_size: self.size(),
            after_size: other.size(),
            before_cursor: self.cursor(),
            after_cursor: other.cursor(),
            cells,
            unchanged_rows,
            style_changes,
            rows: rows_out,
        }
    }
}

/// Row `row` of `screen` as the diff prints it: the first `cols` columns —
/// the overlap of the two screens — trailing blanks trimmed. The rest is
/// clipped, as the header says, so each side is at most `cols` grid columns
/// and the `│` after it and the `^` under it stay in their columns (#649).
///
/// A wide character whose second column falls past `cols` — cut by the
/// overlap — or that has none — stranded by a narrowing resize, at a
/// screen's edge or before other text (#781) — is printed as one blank: it
/// does not fit, and printing it whole would push the frame a column right.
/// Its cell is still compared, and still marked.
fn overlap_text(screen: &Screen, row: u16, cols: u16) -> String {
    let mut out = String::new();
    for col in 0..cols {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        if cell.contents().is_empty()
            || (cell.is_wide() && col + 1 >= cols)
            || screen.stranded(row, col)
        {
            out.push(' ');
        } else {
            out.push_str(cell.contents());
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Whether two cells draw the same thing: equal, or both blank in the same
/// style. `both_blank` is [`draws_nothing`] for each of them; it needs the
/// cell before as well as the cell, and is asked only of two cells that
/// are not equal, which on most screens is none.
fn same_picture(a: &Cell, b: &Cell, both_blank: impl FnOnce() -> bool) -> bool {
    a.style() == b.style()
        && ((a.contents() == b.contents()
            && a.is_wide() == b.is_wide()
            && a.is_wide_continuation() == b.is_wide_continuation())
            || both_blank())
}

/// Whether the cell at `(row, col)` is a blank on a terminal: it holds no
/// text, or only whitespace, or it is the second column of a wide character
/// that is itself whitespace (U+3000, the one there is).
///
/// An erased cell (`""`) and a written space (`" "`) were the two blanks
/// here. A no-break space or an ideographic space is a third and a fourth,
/// and the text form cannot keep one at a row's end: it trims trailing
/// whitespace by this same test, `char::is_whitespace`, so the cell parses
/// back erased, and the diff of a screen against its own snapshot marked
/// a blank against a blank (#724). The wide flags are not compared between
/// two blanks for the same reason: U+3000 comes back as two narrow ones.
///
/// The second column of a wide character that draws something is not a
/// blank: it is half of that glyph.
fn draws_nothing(screen: &Screen, row: u16, col: u16) -> bool {
    let whitespace = |cell: &Cell| cell.contents().chars().all(char::is_whitespace);
    let Some(cell) = screen.cell(row, col) else {
        return false;
    };
    if !cell.is_wide_continuation() {
        return whitespace(cell);
    }
    col.checked_sub(1)
        .and_then(|before| screen.cell(row, before))
        .is_some_and(|lead| lead.is_wide() && whitespace(lead))
}

/// The `styles:` runs in the first `cols` columns of a row, `(none)` where
/// all are default — the same tokens `with_styles` renders, so a diff and a
/// snapshot agree.
pub(super) fn row_styles(screen: &Screen, row: u16, cols: u16) -> String {
    let mut spans: Vec<String> = Vec::new();
    let mut run: Option<(u16, u16, Style)> = None;
    let flush = |run: Option<(u16, u16, Style)>, spans: &mut Vec<String>| {
        if let Some((start, end, style)) = run {
            if !style.is_default() {
                let range = if start == end {
                    format!("{start}")
                } else {
                    format!("{start}-{end}")
                };
                spans.push(format!("{range} {}", style.tokens()));
            }
        }
    };
    for col in 0..cols {
        let style = screen
            .cell(row, col)
            .map_or_else(Style::default, |cell| *cell.style());
        match &mut run {
            Some((_, end, current)) if *current == style => *end = col,
            _ => {
                flush(run.take(), &mut spans);
                run = Some((col, col, style));
            }
        }
    }
    flush(run, &mut spans);
    if spans.is_empty() {
        "(none)".to_owned()
    } else {
        spans.join("; ")
    }
}

impl ScreenDiff {
    /// True when the two screens show the same picture: same size, same
    /// cursor, every cell drawing the same thing ([`Screen::diff`] says
    /// what that is for a blank).
    ///
    /// A *hidden* cursor's coordinates are not part of the picture — it
    /// draws nothing, and the snapshot text format does not record where it
    /// was, so a screen parsed back from its own snapshot used to report a
    /// difference no one could see (#298). Visibility itself is compared,
    /// and so is a visible cursor's position.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
            && self.before_size == self.after_size
            && same_cursor(self.before_cursor, self.after_cursor)
    }

    /// Every changed cell as `(row, col, before, after)`, in reading order,
    /// within the overlap of the two grids.
    pub fn cells(&self) -> impl Iterator<Item = (u16, u16, &Cell, &Cell)> {
        self.cells.iter().map(|(r, c, a, b)| (*r, *c, a, b))
    }

    /// The rows with at least one changed cell, ascending, each once —
    /// so "the highlight moved from row 1 to row 2 and nothing else
    /// changed" is one assertion rather than a dedup over
    /// [`cells`](Self::cells):
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// use termlens::Screen;
    ///
    /// let menu = "size: 10x3  cursor: 0,0\nitem a\nitem b\nitem c\n\nstyles:\n";
    /// let before = Screen::parse(&format!("{menu}1: 0-5 reverse"))?;
    /// let after = Screen::parse(&format!("{menu}2: 0-5 reverse"))?;
    ///
    /// let diff = before.diff(&after);
    /// assert_eq!(diff.changed_rows().collect::<Vec<_>>(), [1, 2]);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Within the overlap of the two grids, like `cells`; a size or cursor
    /// change alone leaves this empty while [`is_empty`](Self::is_empty)
    /// is false.
    pub fn changed_rows(&self) -> impl Iterator<Item = u16> + '_ {
        self.rows.iter().map(|(row, ..)| *row)
    }

    /// The `styles:` runs of each changed row whose runs differ, as
    /// `(row, before, after)` in the tokens [`Screen::with_styles`]
    /// writes (`(none)` for an all-default row), ascending by row. A row
    /// whose text changed under unchanged styles is not listed; a row
    /// whose styles changed under unchanged text is, since a changed
    /// style is a changed cell. The highlight from
    /// [`changed_rows`](Self::changed_rows) again, row by row:
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// use termlens::Screen;
    ///
    /// let menu = "size: 10x3  cursor: 0,0\nitem a\nitem b\nitem c\n\nstyles:\n";
    /// let before = Screen::parse(&format!("{menu}1: 0-5 reverse"))?;
    /// let after = Screen::parse(&format!("{menu}2: 0-5 reverse"))?;
    ///
    /// let diff = before.diff(&after);
    /// assert_eq!(
    ///     diff.style_changes().collect::<Vec<_>>(),
    ///     [(1, "0-5 reverse", "(none)"), (2, "(none)", "0-5 reverse")]
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub fn style_changes(&self) -> impl Iterator<Item = (u16, &str, &str)> {
        self.style_changes
            .iter()
            .map(|(row, before, after)| (*row, before.as_str(), after.as_str()))
    }
}

/// `a → b` when they differ, `a` alone when they do not.
fn arrow<T: PartialEq + fmt::Display>(a: T, b: T) -> String {
    if a == b {
        a.to_string()
    } else {
        format!("{a} → {b}")
    }
}

fn cursor_text((row, col, visible): (u16, u16, bool)) -> String {
    if visible {
        format!("{row},{col}")
    } else {
        "hidden".to_owned()
    }
}

/// `text` followed by blanks out to `width` columns, so the `│` closing the
/// row line lands in the same column as the one closing its marker line.
/// The `{:<width$}` formatter counts `char`s, and a row's text is exactly
/// where the two counts part ways (#380). The columns are the grid's, as
/// the markers' are: a ZWJ family takes four, `⚠️` two (#580).
fn pad(text: &str, width: usize) -> String {
    let missing = width.saturating_sub(crate::width::columns(text));
    let mut out = String::with_capacity(text.len() + missing);
    out.push_str(text);
    out.extend(std::iter::repeat_n(' ', missing));
    out
}

impl fmt::Display for ScreenDiff {
    /// Header with the size and cursor deltas; then, for each changed row,
    /// the row before and after side by side over a marker line with `^`
    /// under every changed column; a count of unchanged rows; and the
    /// style runs of the changed rows before and after, where they differ.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return write!(f, "no difference");
        }
        writeln!(
            f,
            "size: {}   cursor: {}",
            arrow(
                format!("{}x{}", self.before_size.0, self.before_size.1),
                format!("{}x{}", self.after_size.0, self.after_size.1)
            ),
            arrow(
                cursor_text(self.before_cursor),
                cursor_text(self.after_cursor)
            )
        )?;
        if self.before_size != self.after_size {
            let cols = self.before_size.0.min(self.after_size.0);
            let rows = self.before_size.1.min(self.after_size.1);
            writeln!(
                f,
                "compared over the {cols}x{rows} overlap; the rest is clipped"
            )?;
        }
        let width = usize::from(self.before_size.0.min(self.after_size.0));
        for (row, before, after, changed) in &self.rows {
            writeln!(f, "{row:>3} │{}│{after}", pad(before, width))?;
            let mut marks = vec![' '; width];
            for &col in changed {
                if let Some(mark) = marks.get_mut(usize::from(col)) {
                    *mark = '^';
                }
            }
            let marks: String = marks.into_iter().collect();
            let marks = marks.trim_end();
            writeln!(f, "    │{}│{marks}", pad(marks, width))?;
        }
        match self.unchanged_rows {
            0 => {}
            1 => writeln!(f, "… 1 row unchanged")?,
            n => writeln!(f, "… {n} rows unchanged")?,
        }
        for (row, before, after) in &self.style_changes {
            writeln!(f, "styles: {row}: {before} → {after}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::TermState;
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

    /// An 8-column row built the way the emulator builds one: a wide
    /// character takes a continuation cell, the rest is blank.
    fn row(text: &str) -> Screen {
        let mut cells = Vec::new();
        for ch in text.chars() {
            let wide = ch.width().unwrap_or(1) == 2;
            cells.push(Cell::new(ch.to_string(), Style::default(), wide, false));
            if wide {
                cells.push(Cell::new(String::new(), Style::default(), false, true));
            }
        }
        cells.resize(8, Cell::new(String::new(), Style::default(), false, false));
        Screen::from_parts(8, 1, 0, 0, true, cells, TermState::default())
    }

    /// The display column of every `│` in a rendered line.
    fn separator_columns(line: &str) -> Vec<usize> {
        let mut columns = Vec::new();
        let mut column = 0;
        for ch in line.chars() {
            if ch == '│' {
                columns.push(column);
            }
            column += ch.width().unwrap_or(0);
        }
        columns
    }

    /// #380: the row line and the marker line are padded to the same number
    /// of display columns, so the `│` frame sits in one place even when the
    /// row holds wide characters — `{:<width$}` counts `char`s, not columns.
    #[test]
    fn wide_rows_keep_the_frame_lines_aligned() {
        for (before, after, expected) in [
            (
                "東京ab",
                "東京aZ",
                "size: 8x1   cursor: 0,0\n  0 │東京ab  │東京aZ\n    │     ^  │     ^\n",
            ),
            (
                "😀ab",
                "😀aZ",
                "size: 8x1   cursor: 0,0\n  0 │😀ab    │😀aZ\n    │   ^    │   ^\n",
            ),
        ] {
            let rendered = row(before).diff(&row(after)).to_string();
            assert_eq!(rendered, expected, "the frame for {before:?}");
            let mut lines = rendered.lines().skip(1);
            let text = lines.next().expect("a row line");
            let marks = lines.next().expect("its marker line");
            assert_eq!(
                separator_columns(text),
                separator_columns(marks),
                "the │ separators sit at different display columns:\n{rendered}"
            );
            assert_eq!(
                UnicodeWidthStr::width(text),
                UnicodeWidthStr::width(marks),
                "the frame lines disagree in display width:\n{rendered}"
            );
        }
    }

    /// Screens of different sizes are compared over their overlap, and the
    /// header says the rest is clipped — so the rows are printed clipped
    /// too (#649). Printed whole, the wider side pushed its `│` out of line
    /// with the marker line's, and the after side's carets sat under the
    /// wrong cells.
    #[test]
    fn a_diff_across_sizes_prints_both_sides_clipped_to_the_overlap() {
        let wide = Screen::parse("size: 12x2  cursor: 0,0\nhello world!\nsame").unwrap();
        let narrow = Screen::parse("size: 6x2  cursor: 0,0\nhellO\nsame").unwrap();
        for (before, after, row) in [
            (&wide, &narrow, "  0 │hello │hellO"),
            (&narrow, &wide, "  0 │hellO │hello"),
        ] {
            let rendered = before.diff(after).to_string();
            let mut lines = rendered.lines().skip(2);
            let text = lines.next().expect("a row line");
            let marks = lines.next().expect("its marker line");
            assert_eq!(text, row, "{rendered}");
            assert_eq!(marks, "    │    ^ │    ^", "{rendered}");
            assert_eq!(
                separator_columns(text),
                separator_columns(marks),
                "{rendered}"
            );
        }

        // A wide character cut by the overlap's edge does not fit in it: one
        // blank, so the frame stays put, and its cell is still marked.
        let cut = Screen::parse("size: 8x1  cursor: 0,0\nabcde東").unwrap();
        let short = Screen::parse("size: 6x1  cursor: 0,0\nabcdeX").unwrap();
        let rendered = cut.diff(&short).to_string();
        let mut lines = rendered.lines().skip(2);
        let (text, marks) = (lines.next().unwrap(), lines.next().unwrap());
        assert_eq!(text, "  0 │abcde │abcdeX", "{rendered}");
        assert_eq!(marks, "    │     ^│     ^", "{rendered}");
        assert_eq!(separator_columns(text), separator_columns(marks));

        // The same for a character stranded at a screen's own last column,
        // the shape a narrowing resize leaves (#643), at equal sizes.
        let stranded = Screen::parse("size: 6x1  cursor: 0,0\nabcde東").unwrap();
        let rendered = stranded.diff(&short).to_string();
        let mut lines = rendered.lines().skip(1);
        let (text, marks) = (lines.next().unwrap(), lines.next().unwrap());
        assert_eq!(
            separator_columns(text),
            separator_columns(marks),
            "{rendered}"
        );
    }

    /// A bar over the whole width is the same bar on a wider screen.
    #[test]
    fn styles_past_the_overlap_are_no_change() {
        let bar = |text: &str, width: u16, to: u16| {
            let styles = format!("styles:\n0: 0-{to} reverse");
            Screen::parse(&format!("size: {width}x1  cursor: 0,0\n{text}\n\n{styles}")).unwrap()
        };
        let diff = bar("A", 10, 9).diff(&bar("B", 12, 11));
        assert_eq!(diff.changed_rows().collect::<Vec<_>>(), [0]);
        assert_eq!(diff.style_changes().count(), 0, "{diff}");
        assert!(!diff.to_string().contains("styles:"), "{diff}");
        // One that ends inside the overlap is another bar.
        let diff = bar("A", 10, 9).diff(&bar("A", 12, 7));
        assert_eq!(
            diff.style_changes().collect::<Vec<_>>(),
            [(0, "0-9 reverse", "0-7 reverse")]
        );
    }

    /// One unchanged row is "1 row", not "1 rows" (#652).
    #[test]
    fn the_unchanged_count_agrees_with_its_number() {
        let screen = |rows: &[&str]| {
            let mut cells = Vec::new();
            for text in rows {
                for ch in text.chars() {
                    cells.push(Cell::new(ch.to_string(), Style::default(), false, false));
                }
            }
            let height = u16::try_from(rows.len()).unwrap();
            Screen::from_parts(2, height, 0, 0, true, cells, TermState::default())
        };
        let one = screen(&["ab", "cd"])
            .diff(&screen(&["ab", "cX"]))
            .to_string();
        assert!(one.ends_with("\n… 1 row unchanged\n"), "{one}");
        let two = screen(&["ab", "cd", "ef"])
            .diff(&screen(&["ab", "cX", "ef"]))
            .to_string();
        assert!(two.ends_with("\n… 2 rows unchanged\n"), "{two}");
    }

    /// The text form trims a row's trailing whitespace whichever whitespace
    /// it is (`str::trim_end`), so a no-break space or an ideographic space
    /// the application drew there comes back from `Screen::parse` as a
    /// blank cell. Both are one blank on a terminal, so the parsed screen
    /// is the picture that was saved, and the diff used to say otherwise
    /// with a `^` under a cell no reader could tell apart (#724).
    #[test]
    fn a_cell_holding_only_whitespace_is_a_blank_whichever_it_holds() {
        for ch in [
            '\u{a0}', '\u{1680}', '\u{2003}', '\u{2028}', '\u{202f}', '\u{205f}', '\u{3000}',
        ] {
            let drawn = Screen::parse(&format!("size: 4x1  cursor: 0,0\na{ch}")).unwrap();
            assert_eq!(drawn.cell(0, 1).unwrap().contents(), ch.to_string());
            let saved = drawn.with_styles().to_string();
            assert_eq!(
                saved, "size: 4x1  cursor: 0,0\na\n\nstyles:\n(none)",
                "{ch:?} is trimmed with the padding"
            );
            let parsed = Screen::parse(&saved).unwrap();
            assert_eq!(parsed.cell(0, 1).unwrap().contents(), "");
            for (before, after) in [(&drawn, &parsed), (&parsed, &drawn)] {
                let diff = before.diff(after);
                assert!(diff.is_empty(), "{ch:?}:\n{diff}");
                assert_eq!(diff.cells().count(), 0, "{ch:?}");
            }
            // `==` is the same observation, not the same picture, and still
            // tells the two apart.
            assert_ne!(drawn, parsed, "{ch:?}");
        }

        // U+3000 is two columns: the wide cell and its second column are
        // two blanks, at a row's end and inside one, erased or written.
        let wide = Screen::parse("size: 5x1  cursor: 0,0\na\u{3000}b").unwrap();
        assert!(wide.cell(0, 1).unwrap().is_wide());
        assert!(wide.cell(0, 2).unwrap().is_wide_continuation());
        let spaces = Screen::parse("size: 5x1  cursor: 0,0\na  b").unwrap();
        assert!(!spaces.cell(0, 1).unwrap().is_wide());
        assert!(wide.diff(&spaces).is_empty(), "{}", wide.diff(&spaces));
        assert!(spaces.diff(&wide).is_empty(), "{}", spaces.diff(&wide));

        // The style of a blank is still part of the picture.
        let red = "size: 4x1  cursor: 0,0\na\u{a0}\n\nstyles:\n0: 1 bg=1";
        let red = Screen::parse(red).unwrap();
        let back = Screen::parse(&red.with_styles().to_string()).unwrap();
        assert_eq!(back.cell(0, 1).unwrap().contents(), "");
        assert!(red.diff(&back).is_empty(), "{}", red.diff(&back));
        let plain = Screen::parse("size: 4x1  cursor: 0,0\na\u{a0}").unwrap();
        assert_eq!(
            red.diff(&plain)
                .cells()
                .map(|(_, col, ..)| col)
                .collect::<Vec<_>>(),
            [1]
        );
    }

    /// What a blank is not (#724): a glyph, a mark drawn over a space, or
    /// the second column of a wide character that draws something. The last
    /// is the shape vt100 0.16 left when a resize cut a wide character and
    /// the screen widened again — the character wide, the cell after it an
    /// ordinary blank — and it is still told apart from the character whole.
    #[test]
    fn a_cell_that_draws_something_is_not_a_blank() {
        let cell = |contents: &str, wide: bool, continuation: bool| {
            Cell::new(contents.into(), Style::default(), wide, continuation)
        };
        let row = |cells: Vec<Cell>| {
            let cols = u16::try_from(cells.len()).unwrap();
            Screen::from_parts(cols, 1, 0, 0, true, cells, TermState::default())
        };
        let changed = |a: &Screen, b: &Screen| -> Vec<u16> {
            a.diff(b).cells().map(|(_, col, ..)| col).collect()
        };
        let blank = row(vec![cell("a", false, false), cell("", false, false)]);
        let glyph = row(vec![cell("a", false, false), cell("b", false, false)]);
        let nbsp = row(vec![cell("a", false, false), cell("\u{a0}", false, false)]);
        let marked = row(vec![
            cell("a", false, false),
            cell(" \u{301}", false, false),
        ]);
        assert_eq!(changed(&nbsp, &glyph), [1]);
        assert_eq!(changed(&blank, &marked), [1]);
        assert_eq!(changed(&nbsp, &marked), [1]);

        let whole = row(vec![cell("\u{6771}", true, false), cell("", false, true)]);
        let stranded = row(vec![cell("\u{6771}", true, false), cell("", false, false)]);
        assert_eq!(changed(&whole, &stranded), [1]);
        assert_eq!(changed(&stranded, &whole), [1]);
    }

    /// The pad measured a row as a string, where a ZWJ family is one
    /// two-column cluster and lam-alef one column — four and two on the
    /// grid, which is where the markers are placed (#580).
    #[test]
    fn rows_the_string_measure_misjudges_keep_the_frame_on_grid_columns() {
        let screen = |last: &str| {
            let blank = || Cell::new(String::new(), Style::default(), false, false);
            let cells = vec![
                Cell::new("\u{1f468}\u{200d}".into(), Style::default(), true, false),
                Cell::new(String::new(), Style::default(), false, true),
                Cell::new("\u{1f469}".into(), Style::default(), true, false),
                Cell::new(String::new(), Style::default(), false, true),
                Cell::new("\u{644}".into(), Style::default(), false, false),
                Cell::new("\u{627}".into(), Style::default(), false, false),
                Cell::new(last.into(), Style::default(), false, false),
                blank(),
                blank(),
                blank(),
            ];
            Screen::from_parts(10, 1, 0, 0, true, cells, TermState::default())
        };
        let rendered = screen("x").diff(&screen("y")).to_string();
        let mut lines = rendered.lines().skip(1);
        let text = lines.next().expect("a row line");
        let marks = lines.next().expect("its marker line");
        let grid_columns = |line: &str| {
            let mut columns = Vec::new();
            for (at, _) in line.match_indices('│') {
                columns.push(crate::width::columns(&line[..at]));
            }
            columns
        };
        assert_eq!(
            grid_columns(text),
            grid_columns(marks),
            "the │ separators sit at different grid columns:\n{rendered}"
        );
        assert_eq!(
            marks
                .find('^')
                .map(|at| crate::width::columns(&marks[..at])),
            Some(11)
        );
    }
}
