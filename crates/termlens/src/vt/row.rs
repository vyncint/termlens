#[derive(Clone, Debug)]
pub struct Row {
    cells: super::cells::Cells,
    /// How many blank cells [`trim`](Self::trim) has cut off the end.
    trimmed: usize,
    wrapped: bool,
}

impl Row {
    pub fn new(cols: u16) -> Self {
        Self {
            cells: super::cells::Cells::new(vec![super::Cell::new(); usize::from(cols)]),
            trimmed: 0,
            wrapped: false,
        }
    }

    fn cols(&self) -> u16 {
        self.cells
            .len()
            .try_into()
            // we limit the number of cols to a u16 (see Size)
            .unwrap()
    }

    pub fn clear(&mut self, attrs: super::attrs::Attrs) {
        for cell in self.cells.iter_mut() {
            cell.clear(attrs);
        }
        self.wrapped = false;
    }

    pub fn reset(&mut self) {
        self.cells.fill(super::Cell::new());
        self.wrapped = false;
    }

    pub fn cells(&self) -> &[super::Cell] {
        &self.cells
    }

    /// The row as snapshots have it, which `make` makes of its cells when
    /// they have changed since the last one.
    pub fn shown(
        &self,
        make: impl FnOnce(&[super::Cell]) -> crate::screen::Row,
    ) -> &std::sync::Arc<crate::screen::Row> {
        self.cells.shown(make)
    }

    /// The same, if nothing was written to the row since it was made. So as
    /// long as this is the same, the cells are.
    pub fn last_shown(&self) -> Option<&std::sync::Arc<crate::screen::Row>> {
        self.cells.last_shown()
    }

    pub fn get(&self, col: u16) -> Option<&super::Cell> {
        self.cells.get(usize::from(col))
    }

    pub fn get_mut(&mut self, col: u16) -> Option<&mut super::Cell> {
        self.cells.get_mut(usize::from(col))
    }

    /// Draws characters one column wide each from `col` on, as far as which
    /// the row has to reach.
    pub fn draw_narrow(&mut self, col: u16, run: &[char], attrs: super::attrs::Attrs) {
        let from = usize::from(col);
        let to = from + run.len();
        let cells = &mut *self.cells;
        // The other halves of the wide characters that begin or end in the
        // columns drawn over.
        if let Some(before) = from.checked_sub(1).map(|at| &mut cells[at]) {
            if before.is_wide() {
                before.clear(*before.attrs());
            }
        }
        if cells[to - 1].is_wide() {
            if let Some(after) = cells.get_mut(to) {
                after.set(' ', attrs);
            }
        }
        for (cell, c) in cells[from..to].iter_mut().zip(run) {
            cell.set_narrow(*c, attrs);
        }
    }

    /// Inserts empty cells without changing the size of the row.
    ///
    /// Cells at the end are dropped.
    pub fn insert(&mut self, i: u16, count: u16) {
        let count = usize::from(count).min(self.cells.len() - usize::from(i));
        if count == 0 {
            // Always "truncate", even when `count` is 0. However, because we
            // didn't actually insert any cells, we don't need to follow the
            // whole truncation procedure in `Self::set_truncated`; we can just
            // clear the `wrapped` flag.
            self.wrapped = false;
            return;
        }

        let is_wide_continuation = self.get_mut(i).is_some_and(|cell| {
            let is_wc = cell.is_wide_continuation();
            if is_wc {
                cell.set_wide_continuation(false);
            }
            is_wc
        });

        let slice = &mut self.cells[usize::from(i)..];
        slice.rotate_right(count);
        slice[..count].fill(super::Cell::new());
        if is_wide_continuation {
            self.get_mut(i).unwrap().set_wide_continuation(true);
        }
        self.set_truncated();
    }

    /// Removes cells without changing the size of the row.
    ///
    /// Empty cells are added to the end.
    pub fn remove(&mut self, range: core::ops::Range<u16>) {
        self.wrapped = false;
        if range.start >= range.end {
            return;
        }

        self.clear_wide(range.start);
        let last = range.end - 1;
        if last != range.start {
            self.clear_wide(last);
        }

        let count = usize::from(range.end - range.start);
        let slice = &mut self.cells[usize::from(range.start)..];
        slice[..count].fill(super::Cell::new());
        slice.rotate_left(count);
    }

    pub fn erase(&mut self, i: u16, attrs: super::attrs::Attrs) {
        let wide = self.cells[usize::from(i)].is_wide();
        self.clear_wide(i);
        self.cells[usize::from(i)].clear(attrs);
        // `wide` is captured pre-erase on purpose: a 2-wide char occupies the
        // logical last column at cols() - 2. saturating_sub guards the
        // degenerate case of an orphaned wide cell in a one-column row, where
        // cols() - 2 would underflow.
        if i == self.cols().saturating_sub(if wide { 2 } else { 1 }) {
            self.wrapped = false;
        }
    }

    pub fn truncate(&mut self, len: u16) {
        self.cells.truncate(usize::from(len));
        self.set_truncated();
    }

    fn set_truncated(&mut self) {
        self.wrapped = false;
        if let Some(last_cell) = self.cells.last_mut() {
            if last_cell.is_wide() {
                last_cell.clear(*last_cell.attrs());
            }
        }
    }

    fn grow_unchecked(&mut self, len: u16, cell: super::Cell) {
        debug_assert!(self.cells.len() < usize::from(len));
        self.cells.resize(len.into(), cell);
        self.wrapped = false;
    }

    pub fn resize(&mut self, len: u16, cell: super::Cell) {
        self.trimmed = 0;
        match usize::from(len).cmp(&self.cells.len()) {
            core::cmp::Ordering::Equal => {}
            core::cmp::Ordering::Less => {
                self.truncate(len);
            }
            core::cmp::Ordering::Greater => {
                self.grow_unchecked(len, cell);
            }
        }
    }

    /// Trims trailing blank cells from the row.
    pub fn trim(&mut self) {
        let mut kept = self.cells.len();
        while kept > 0 && self.cells[kept - 1].is_blank() {
            kept -= 1;
        }
        self.trimmed = self.cells.len() - kept;
        self.cells.truncate(kept);
        self.cells.shrink_to_fit();
    }

    /// How many cells the row had before it was trimmed.
    pub fn width(&self) -> usize {
        self.cells.len() + self.trimmed
    }

    pub fn wrap(&mut self, wrap: bool) {
        self.wrapped = wrap;
    }

    pub fn wrapped(&self) -> bool {
        self.wrapped
    }

    pub fn clear_wide(&mut self, col: u16) {
        let col_idx = usize::from(col);
        let cell = &self.cells[col_idx];
        let other = if cell.is_wide() {
            let next = col_idx + 1;
            if next >= self.cells.len() {
                // Wide char at the last column with no continuation
                // (e.g. a shrinking resize that split the pair).
                // Clear the cell in place instead of indexing past
                // the end.
                let attrs = *self.cells[col_idx].attrs();
                self.cells[col_idx].clear(attrs);
                return;
            }
            &mut self.cells[next]
        } else if cell.is_wide_continuation() {
            &mut self.cells[usize::from(col - 1)]
        } else {
            return;
        };
        other.clear(*other.attrs());
    }

    /// The text of the row, with a space for each blank cell.
    pub fn contents(&self) -> String {
        let cells = self.cells();
        let mut text = Vec::with_capacity(cells.len());
        let mut col = 0;
        while col < cells.len() {
            match cells[col].bytes() {
                [] => text.push(b' '),
                [byte] => text.push(*byte),
                bytes => text.extend_from_slice(bytes),
            }
            col += if cells[col].is_wide() { 2 } else { 1 };
        }
        // Each cell holds whole characters.
        String::from_utf8(text).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // An orphaned wide cell (wide flag set, no continuation) in a
    // one-column row must not make Row::erase underflow when it derives the
    // logical last column as cols() - 2. Covers the Copilot review note on
    // the clear_wide OOB fix: clear_wide itself was hardened, but its caller
    // erase computed cols() - 2 == 1 - 2 from the captured `wide` value.
    #[test]
    fn erase_wide_cell_in_one_column_row_does_not_underflow() {
        let attrs = super::super::attrs::Attrs::default();
        let mut row = Row::new(1);
        // A 2-wide char in the only column: a wide cell with no room for a
        // continuation cell.
        row.get_mut(0).unwrap().set('中', attrs);
        assert!(row.get(0).unwrap().is_wide());

        row.erase(0, attrs);

        let cell = row.get(0).unwrap();
        assert!(!cell.is_wide(), "erased cell must no longer be wide");
        assert!(!cell.has_contents(), "erased cell must be empty");
    }
}
