#[derive(Clone, Debug)]
pub struct Row {
    cells: super::cells::Cells,
    /// How many blank cells [`trim`](Self::trim) has cut off the end.
    trimmed: usize,
    /// The line goes on in the next row. This is xterm's `LINEWRAPPED`. An
    /// insertion, a resize and an erase from the left keep it, and so does
    /// text that is drawn over the row.
    wrapped: bool,
}

impl Row {
    pub fn new(cols: u16, blank: super::Cell) -> Self {
        Self {
            cells: super::cells::Cells::new(vec![blank; usize::from(cols)]),
            trimmed: 0,
            wrapped: false,
        }
    }

    /// Makes every cell blank, and ends the line here.
    pub fn clear(&mut self, blank: super::Cell) {
        self.cells.fill(blank);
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

    /// Draws characters one column wide each from `col` on, as far as which
    /// the row has to reach.
    pub fn draw_narrow(&mut self, col: u16, run: &[char], attrs: super::attrs::Attrs) {
        let from = usize::from(col);
        let to = from + run.len();
        self.clear_cut(from, to, super::Cell::blank(attrs));
        for (cell, c) in self.cells[from..to].iter_mut().zip(run) {
            cell.set_narrow(*c, attrs);
        }
    }

    /// Puts `cell` at `col`, and its second half in the column after it when
    /// it is wide, which the row has to have.
    pub fn put(&mut self, col: u16, cell: super::Cell, blank: super::Cell) {
        let from = usize::from(col);
        let to = from + if cell.is_wide() { 2 } else { 1 };
        self.clear_cut(from, to, blank);
        let cells = &mut self.cells[from..to];
        cells[0] = cell;
        cells[1..].fill(super::Cell::second_half());
    }

    /// Adds a character without a column of its own to the character at
    /// `col`, which may be the second half of a wide one. Returns the column
    /// of that character when it has become wide by it.
    pub fn add(&mut self, col: u16, c: char) -> Option<u16> {
        let col = if self.cells[usize::from(col)].is_wide_continuation() {
            col - 1
        } else {
            col
        };
        let cell = &mut self.cells[usize::from(col)];
        let was_wide = cell.is_wide();
        cell.append(c);
        (!was_wide && cell.is_wide()).then_some(col)
    }

    /// Gives the character at `col`, which has become wide, the column after
    /// it for its second half.
    pub fn widen(&mut self, col: u16, blank: super::Cell) {
        let second = usize::from(col) + 1;
        self.clear_cut(second, second + 1, blank);
        self.cells[second] = super::Cell::second_half();
    }

    /// Clears what would be left of the wide characters that lie only in part
    /// in the columns from `from` up to `to`, which are about to be written
    /// over. xterm clears such a character whole (`WriteText`, util.c).
    fn clear_cut(&mut self, from: usize, to: usize, blank: super::Cell) {
        let whole = self.whole_characters(from, to);
        let cells = &mut *self.cells;
        cells[whole.start..from].fill(blank);
        cells[to..whole.end].fill(blank);
    }

    /// The columns from `from` up to `to`, with the other half of each wide
    /// character that lies only in part in them.
    fn whole_characters(&self, from: usize, to: usize) -> core::ops::Range<usize> {
        let second_half = |col| {
            let cell: Option<&super::Cell> = self.cells.get(col);
            cell.is_some_and(super::Cell::is_wide_continuation)
        };
        let start = from - usize::from(second_half(from));
        start..to + usize::from(second_half(to))
    }

    /// Moves the cells from `col` on `count` columns to the right, and brings
    /// blank ones in. Cells at the end are dropped.
    ///
    /// Two wide characters are cleared whole first, as xterm's `InsertChar`
    /// does: one that `col` is the second half of, and one that the end of the
    /// row would cut in two.
    pub fn insert(&mut self, col: u16, count: u16, blank: super::Cell) {
        let (from, cols) = (usize::from(col), self.cells.len());
        let count = usize::from(count).min(cols - from);
        if count == 0 {
            return;
        }
        for cut in [from, cols - count] {
            self.clear_cut(cut, cut, blank);
        }
        let moved = &mut self.cells[from..];
        moved.rotate_right(count);
        moved[..count].fill(blank);
    }

    /// Removes `count` cells from `col` on, and brings as many blank ones in
    /// at the end. A wide character that loses a half is cleared whole first.
    /// The line ends here, as in xterm (`ScrnDeleteChar`, screen.c).
    pub fn remove(&mut self, col: u16, count: u16, blank: super::Cell) {
        self.wrapped = false;
        let (from, cols) = (usize::from(col), self.cells.len());
        let count = usize::from(count).min(cols - from);
        if count == 0 {
            return;
        }
        let whole = self.whole_characters(from, from + count);
        self.cells[whole].fill(blank);
        self.cells[from..].rotate_left(count);
    }

    /// Clears the columns of `range`, and the other half of each wide
    /// character that has only one in them.
    pub fn erase(&mut self, range: core::ops::Range<u16>, blank: super::Cell) {
        if range.is_empty() {
            return;
        }
        let whole = self.whole_characters(range.start.into(), range.end.into());
        self.cells[whole].fill(blank);
    }

    pub fn truncate(&mut self, len: u16) {
        self.cells.truncate(usize::from(len));
        if let Some(last) = self.cells.last_mut().filter(|cell| cell.is_wide()) {
            last.clear_text();
        }
    }

    fn grow_unchecked(&mut self, len: u16, cell: super::Cell) {
        debug_assert!(self.cells.len() < usize::from(len));
        self.cells.resize(len.into(), cell);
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
    use super::super::{attrs::Attrs, Cell, Color};
    use super::*;

    const COLS: u16 = 5;

    /// The characters of a row, each with the column it begins at.
    type Line = Vec<(u16, char)>;

    fn width(c: char) -> u16 {
        if c.is_ascii() {
            1
        } else {
            2
        }
    }

    /// Every way to fill a row with characters one and two columns wide. No
    /// character is there twice.
    fn lines() -> Vec<Line> {
        let mut full = vec![];
        let mut begun = vec![(0, Line::new())];
        while let Some((at, line)) = begun.pop() {
            if at == COLS {
                full.push(line);
                continue;
            }
            let (narrow, wide) = [
                ('a', '東'),
                ('b', '京'),
                ('c', '大'),
                ('d', '阪'),
                ('e', '市'),
            ][usize::from(at)];
            for c in [narrow, wide] {
                if at + width(c) <= COLS {
                    let mut line = line.clone();
                    line.push((at, c));
                    begun.push((at + width(c), line));
                }
            }
        }
        full
    }

    fn cell(c: char) -> Cell {
        let mut cell = Cell::new();
        cell.set(c, Attrs::default());
        cell
    }

    /// What an edit leaves in a cleared cell.
    fn blank() -> Cell {
        Cell::blank(Attrs {
            bgcolor: Color::Idx(4),
            ..Attrs::default()
        })
    }

    fn row(line: &Line) -> Row {
        let mut row = Row::new(COLS, Cell::new());
        for &(col, c) in line {
            row.put(col, cell(c), Cell::new());
        }
        row
    }

    /// Reads a row back, and checks each cell: a wide character has its second
    /// half behind it, no half is alone, and a cleared cell is a `blank`.
    fn line(row: &Row) -> Line {
        let (mut line, mut col) = (Line::new(), 0);
        while let Some(cell) = row.get(col) {
            assert!(!cell.is_wide_continuation(), "a half alone: {row:?}");
            match cell.contents().chars().next() {
                Some(c) => line.push((col, c)),
                None => assert_eq!(*cell, blank(), "{row:?}"),
            }
            col += 1;
            if cell.is_wide() {
                let half = row.get(col).expect("no room for the second half");
                assert!(half.is_wide_continuation(), "no second half: {row:?}");
                col += 1;
            }
        }
        line
    }

    /// The characters of `line` without a column in `range`.
    fn outside(line: &Line, range: core::ops::Range<u16>) -> Line {
        let clear = |&&(col, c): &&(u16, char)| col + width(c) <= range.start || col >= range.end;
        line.iter().filter(clear).copied().collect()
    }

    /// Of all that changes a row only a deletion ends its line, and clearing
    /// it. Where an erase does, the grid takes the mark away.
    #[test]
    fn a_row_keeps_its_mark_but_for_a_deletion() {
        type Edit = fn(&mut Row, u16, u16);
        let edits: [(Edit, bool); 7] = [
            (|row, at, count| row.insert(at, count, blank()), true),
            (|row, at, count| row.erase(at..at + count, blank()), true),
            (|row, at, _| row.put(at, cell('x'), blank()), true),
            (|row, _, count| row.resize(count, blank()), true),
            (
                |row, at, count| row.resize(COLS + at + count, blank()),
                true,
            ),
            (|row, _, _| row.trim(), true),
            (|row, at, count| row.remove(at, count, blank()), false),
        ];
        for before in lines() {
            for (at, count) in (0..COLS).flat_map(|at| (1..=COLS - at).map(move |n| (at, n))) {
                for (number, (edit, stays)) in edits.iter().enumerate() {
                    for marked in [false, true] {
                        let mut row = row(&before);
                        row.wrap(marked);
                        edit(&mut row, at, count);
                        let whence = format!("{before:?}, edit {number} at {at}, {count}");
                        assert_eq!(row.wrapped(), marked && *stays, "{whence}");
                    }
                }
            }
        }
        let mut cleared = row(&lines()[0]);
        cleared.wrap(true);
        cleared.clear(blank());
        assert!(!cleared.wrapped());
    }

    #[test]
    fn a_wide_character_that_an_edit_cuts_in_two_is_cleared_whole() {
        for before in lines() {
            for at in 0..COLS {
                for count in 1..=COLS - at {
                    let end = at + count;
                    let edited = |edit: &dyn Fn(&mut Row)| {
                        let mut row = row(&before);
                        edit(&mut row);
                        line(&row)
                    };

                    let erased = edited(&|row| row.erase(at..end, blank()));
                    assert_eq!(erased, outside(&before, at..end), "{before:?} {at}..{end}");

                    let mut left = outside(&before, at..end);
                    for (col, _) in left.iter_mut().filter(|(col, _)| *col >= end) {
                        *col -= count;
                    }
                    let removed = edited(&|row| row.remove(at, count, blank()));
                    assert_eq!(removed, left, "{before:?} {at} -{count}");

                    let mut moved = vec![];
                    for &(col, c) in &before {
                        if col + width(c) <= at {
                            moved.push((col, c));
                        } else if col >= at && col + count + width(c) <= COLS {
                            moved.push((col + count, c));
                        }
                    }
                    let inserted = edited(&|row| row.insert(at, count, blank()));
                    assert_eq!(inserted, moved, "{before:?} {at} +{count}");

                    let run = ['v', 'w', 'x', 'y', 'z'];
                    let run = &run[..usize::from(count)];
                    let mut over = outside(&before, at..end);
                    over.extend((at..).zip(run.iter().copied()));
                    over.sort_unstable();
                    let drawn = edited(&|row| row.draw_narrow(at, run, *blank().attrs()));
                    assert_eq!(drawn, over, "{before:?} {at} {run:?}");
                }

                let mut short = row(&before);
                short.truncate(at);
                let kept: Line = outside(&before, at..COLS);
                // A cut character keeps its look, so only the text is read.
                assert_eq!(short.contents().trim_end(), {
                    let text: String = kept.iter().map(|(_, c)| c).collect();
                    text
                });

                if at + 2 <= COLS {
                    let mut over = outside(&before, at..at + 2);
                    over.push((at, '外'));
                    over.sort_unstable();
                    let mut put = row(&before);
                    put.put(at, cell('外'), blank());
                    assert_eq!(line(&put), over, "{before:?} {at}");

                    // `⚠` is one column wide until U+FE0F makes it two.
                    let mut grown = row(&before);
                    grown.put(at, cell('⚠'), blank());
                    assert_eq!(grown.add(at, '\u{fe0f}'), Some(at));
                    grown.widen(at, blank());
                    let second = usize::from(at) + 1;
                    assert!(grown.cells()[second].is_wide_continuation());
                    over.iter_mut()
                        .filter(|(col, _)| *col == at)
                        .for_each(|(_, c)| *c = '⚠');
                    assert_eq!(line(&grown), over, "{before:?} {at}");
                }
            }
        }
    }
}
