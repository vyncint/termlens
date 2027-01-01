//! One row of a screen, with the text that the searches read.

#[cfg(feature = "regex")]
use std::borrow::Cow;
use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

#[cfg(feature = "regex")]
use super::search::push_nfc;
use super::search::{push_literal, Line};
use super::Cell;

/// One row of a screen. Every screen that shows it unchanged shares it
/// (#1006): a wait looks after each read, and most of them change a row or two.
pub(crate) struct Row {
    cells: Box<[Cell]>,
    /// The row as a literal needle is looked for in it. Made by the first
    /// search, and there for the next screen that has this row.
    line: OnceLock<Line>,
}

impl Row {
    pub(crate) fn new(cells: Vec<Cell>) -> Self {
        Self {
            cells: cells.into(),
            line: OnceLock::new(),
        }
    }

    /// The row as a literal needle is looked for in it.
    pub(super) fn line(&self) -> &Line {
        self.line.get_or_init(|| self.folded(push_literal))
    }

    /// The row as a pattern reads it, with the presentation selectors.
    #[cfg(feature = "regex")]
    pub(super) fn pattern_line(&self) -> Cow<'_, Line> {
        let line = self.line();
        if line.is_ascii_cells() {
            Cow::Borrowed(line)
        } else {
            Cow::Owned(self.folded(push_nfc))
        }
    }

    /// The row in searchable form: each cell folded by `fold`, and the
    /// column that produced each byte.
    ///
    /// Folding is **per cell**, not over the joined string, and that is the
    /// load-bearing detail: a cell holds a base character together with its
    /// combining marks (the emulator appends them to the cell being
    /// written), so folding cell by cell composes exactly what the terminal
    /// draws in one cell and can never compose across a cell boundary. It
    /// also keeps the byte-to-column map exact, which is what
    /// [`Screen::find`](super::Screen::find) reports.
    fn folded(&self, fold: fn(&mut String, &str)) -> Line {
        #[cfg(test)]
        super::search_work::tick();
        // No fold changes ASCII, and a row of it, one character a cell, is
        // what nearly every row is.
        if let Some(text) = self.ascii_cells() {
            return Line::of_ascii_cells(text);
        }
        let end = u16::try_from(self.cells.len()).unwrap_or(u16::MAX);
        let cells = (0..end)
            .zip(&self.cells)
            .filter(|(_, cell)| !cell.is_wide_continuation())
            .map(|(col, cell)| (col, cell.contents()));
        Line::of_cells(cells, end, fold)
    }

    /// The text of a row whose cells hold one ASCII character each or none,
    /// with the blank ones as spaces. No such row has a wide character in it.
    fn ascii_cells(&self) -> Option<String> {
        let mut text = String::with_capacity(self.cells.len());
        for cell in &self.cells {
            match cell.contents().as_bytes() {
                [] => text.push(' '),
                [byte] => text.push(char::from(*byte)),
                _ => return None,
            }
        }
        Some(text)
    }

    /// Append the text of the cells as the application sent them, a blank
    /// one as a space.
    pub(super) fn push_text(&self, out: &mut String) {
        Self::push_cells(&self.cells, out);
    }

    /// The same up to the last cell that holds something, for a row whose line
    /// goes on in the next one. The blank cells behind it are not of the line:
    /// a wide character did not fit there, or the screen has become wider.
    pub(super) fn push_drawn(&self, out: &mut String) {
        let last = self.cells.iter().rposition(|c| !c.contents().is_empty());
        Self::push_cells(&self.cells[..last.map_or(0, |last| last + 1)], out);
    }

    fn push_cells(cells: &[Cell], out: &mut String) {
        for cell in cells {
            if cell.is_wide_continuation() {
                continue;
            }
            if cell.contents().is_empty() {
                out.push(' ');
            } else {
                out.push_str(cell.contents());
            }
        }
    }

    /// The same without the white space at the end.
    pub(super) fn push_trimmed(&self, out: &mut String) {
        // A search may have been here before, and it reads this very text
        // where no cell was folded.
        if let Some(line) = self.line.get().filter(|line| line.is_ascii_cells()) {
            out.push_str(line.text());
            return;
        }
        let start = out.len();
        self.push_text(out);
        out.truncate(start + out[start..].trim_end().len());
    }
}

/// `cells`, whole rows of `cols` one after another, as rows.
pub(super) fn in_rows(cells: Vec<Cell>, cols: u16) -> Arc<[Arc<Row>]> {
    let mut cells = cells.into_iter();
    std::iter::from_fn(|| {
        let row: Vec<Cell> = cells.by_ref().take(usize::from(cols)).collect();
        (!row.is_empty()).then(|| Arc::new(Row::new(row)))
    })
    .collect()
}

impl Deref for Row {
    type Target = [Cell];

    fn deref(&self) -> &[Cell] {
        &self.cells
    }
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.cells == other.cells
    }
}

impl Eq for Row {}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.cells.fmt(f)
    }
}
