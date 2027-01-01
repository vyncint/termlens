#[derive(Clone, Debug)]
pub struct Grid {
    size: Size,
    /// Where the cursor is, which is always on the screen.
    pos: Pos,
    filled: Filled,
    saved: SavedCursor,
    rows: Vec<super::row::Row>,
    scroll_top: u16,
    scroll_bottom: u16,
    origin_mode: bool,
    scrollback: Option<ScrollbackState>,
}

/// Whether the character drawn last has filled its row. It is in the cursor's
/// column then, as the cursor stays on the last one, and otherwise before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Filled {
    /// Or the cursor has moved since.
    #[default]
    No,
    /// The next character starts the row below. This is xterm's `do_wrap`, and
    /// what ends it there ends it here.
    WrapNext,
    /// No wrap is to come any more: see [`Grid::stay_in_row`].
    Stay,
}

/// What `ESC 7` saves and `ESC 8` brings back. Each screen has its own, and
/// one that was never saved is at the top left corner with no attributes.
#[derive(Clone, Copy, Debug, Default)]
struct SavedCursor {
    /// Counted from the top of the screen, and below 0 for as long as a
    /// shorter window keeps the row in the history. None is the top row
    /// whatever the size, for a cursor that was never saved.
    row: Option<i32>,
    col: u16,
    filled: Filled,
    origin_mode: bool,
    attrs: super::attrs::Attrs,
}

#[derive(Clone, Debug)]
struct ScrollbackState {
    rows: std::collections::VecDeque<super::row::Row>,
    capacity: usize,
}

#[derive(Clone, Copy, Debug)]
pub enum Scrollback {
    Disabled,
    Enabled { capacity: usize },
}

impl Grid {
    pub fn new(size: Size, scrollback: Scrollback) -> Self {
        let scrollback = match scrollback {
            Scrollback::Disabled => None,
            Scrollback::Enabled { capacity } => Some(ScrollbackState {
                rows: std::collections::VecDeque::new(),
                capacity,
            }),
        };
        Self {
            size,
            pos: Pos::default(),
            filled: Filled::No,
            saved: SavedCursor::default(),
            rows: Vec::new(),
            scroll_top: 0,
            scroll_bottom: size.rows() - 1,
            origin_mode: false,
            scrollback,
        }
    }

    pub fn allocate_rows(&mut self) {
        if self.rows.is_empty() {
            self.rows.resize_with(usize::from(self.size.rows()), || {
                super::row::Row::new(self.size.cols(), super::Cell::new())
            });
        }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn set_size<F>(&mut self, size: Size, on_row: F)
    where
        F: FnMut(&super::row::Row),
    {
        if size == self.size {
            return;
        }

        // xterm ends the scroll region and origin mode when the screen is
        // resized, and keeps a wrap that is still to come (`ScreenResize`,
        // screen.c 2458).
        self.scroll_top = 0;
        self.scroll_bottom = self.size.rows() - 1;
        self.origin_mode = false;

        let new_row = || super::row::Row::new(size.cols(), super::Cell::new());
        let diff = self.size.rows().abs_diff(size.rows());
        // `rows` might be empty if this is the alternate screen and the rows
        // haven't been allocated (Self::allocate_rows) yet.
        let is_empty = self.rows.is_empty();
        let pos_diff = if is_empty {
            0
        } else if size.rows() < self.size.rows() {
            let num_excess_bottom = self.size.rows() - self.pos.row - 1;
            let num_pushed = diff.saturating_sub(num_excess_bottom);
            self.scroll_up(num_pushed, super::Cell::new(), on_row);
            self.rows.truncate(size.rows().into());
            num_pushed
        } else if let Some(scrollback) = &mut self.scrollback {
            // As many as the history holds, and the rest of the new rows go
            // below (`ScreenResize`, screen.c, by `savedlines`). The rows a
            // bounded history has dropped do not come back as blank ones.
            let held = scrollback.rows.len();
            let num_pulled = u16::try_from(held).unwrap_or(u16::MAX).min(diff);
            let pulled = scrollback.rows.drain(held - usize::from(num_pulled)..);
            self.rows.splice(0..0, pulled);
            self.rows.resize_with(size.rows().into(), new_row);
            num_pulled
        } else {
            self.rows.resize_with(size.rows().into(), new_row);
            0
        };

        for row in &mut self.rows {
            row.resize(size.cols(), super::Cell::new());
        }

        // Both cursors go with the text. The saved one is brought onto the
        // screen when it is restored, as in xterm, and not before: a screen
        // that is small for a while does not change it.
        let down = if size.rows() < self.size.rows() {
            -i32::from(pos_diff)
        } else {
            i32::from(pos_diff)
        };
        let moved = |row: i32| row.saturating_add(down);
        self.pos.row = u16::try_from(moved(self.pos.row.into())).unwrap_or(0);
        self.saved.row = self.saved.row.map(moved);

        self.pos.col = self.pos.col.min(size.cols() - 1);
        self.scroll_bottom = size.rows() - 1;
        self.size = size;

        if !is_empty {
            debug_assert_eq!(self.rows.len(), usize::from(self.size.rows()));
        }
        debug_assert!(self.pos.row < self.size.rows());
        debug_assert!(self.pos.col < self.size.cols());
    }

    pub fn pos(&self) -> Pos {
        self.pos
    }

    /// The column after the character before the cursor: the cursor's, or the
    /// one after it when that character has filled the row.
    pub fn end(&self) -> u16 {
        self.pos.col + u16::from(self.filled != Filled::No)
    }

    /// Whether the next character starts the row below.
    #[cfg(test)]
    pub fn wrap_next(&self) -> bool {
        self.filled == Filled::WrapNext
    }

    /// How many columns the row has left for the next character. None when a
    /// wrap is to come, which a tab or a resize can leave in any column.
    pub fn room(&self) -> u16 {
        if self.filled == Filled::WrapNext {
            0
        } else {
            self.size.cols() - self.pos.col
        }
    }

    /// The first and the last row of the scroll region.
    pub fn scroll_region(&self) -> (u16, u16) {
        (self.scroll_top, self.scroll_bottom)
    }

    pub fn origin_mode(&self) -> bool {
        self.origin_mode
    }

    /// Goes to a position that the application names, which counts from the
    /// top margin under origin mode, and not past the bottom one then
    /// (`CursorSet`, cursor.c 76).
    pub fn set_pos(&mut self, pos: Pos) {
        let (first, last) = if self.origin_mode {
            (self.scroll_top, self.scroll_bottom)
        } else {
            (0, self.size.rows() - 1)
        };
        self.pos = Pos {
            row: pos.row.saturating_add(first).min(last),
            col: pos.col.min(self.size.cols() - 1),
        };
        self.filled = Filled::No;
    }

    /// Puts the cursor at a position counted from the corner of the screen,
    /// and as far as the screen goes. Nothing else changes: xterm moves the
    /// cursor so for a tab and after an image (`set_cur_row`, `set_cur_col`),
    /// and a wrap that is to come still comes.
    pub fn place_cursor(&mut self, pos: Pos) {
        self.pos = Pos {
            row: pos.row.min(self.size.rows() - 1),
            col: pos.col.min(self.size.cols() - 1),
        };
    }

    /// Saves the cursor, and `attrs` with it (`CursorSave2`, cursor.c).
    pub fn save_cursor(&mut self, attrs: super::attrs::Attrs) {
        self.saved = SavedCursor {
            row: Some(self.pos.row.into()),
            col: self.pos.col,
            filled: self.filled,
            origin_mode: self.origin_mode,
            attrs,
        };
    }

    /// Goes back to the saved cursor, and returns the attributes saved with
    /// it. Under the origin mode saved, the row is kept above the bottom
    /// margin, and may be above the top one (`CursorRestoreFlags`, cursor.c).
    pub fn restore_cursor(&mut self) -> super::attrs::Attrs {
        let saved = self.saved;
        self.origin_mode = saved.origin_mode;
        let last = if saved.origin_mode {
            self.scroll_bottom
        } else {
            self.size.rows() - 1
        };
        let row = saved.row.unwrap_or(0).clamp(0, last.into());
        self.place_cursor(Pos {
            row: u16::try_from(row).unwrap_or(last),
            col: saved.col,
        });
        self.filled = saved.filled;
        saved.attrs
    }

    /// Takes over the cursor, the scroll region and origin mode of the grid
    /// that was on display. The terminal has one of each, and only the rows
    /// and the saved cursor belong to a screen (`SwitchBufs`, charproc.c
    /// 9564).
    pub fn take_cursor(&mut self, from: &Self) {
        self.pos = from.pos;
        self.filled = from.filled;
        (self.scroll_top, self.scroll_bottom) = from.scroll_region();
        self.origin_mode = from.origin_mode;
    }

    /// Ends the scroll region and origin mode, where the cursor is. The cursor
    /// it saves is in the top left corner, and keeps a wrap that is to come
    /// (`ReallyReset`, charproc.c 14314, which clears only the row and the
    /// column of what it saved).
    pub fn soft_reset(&mut self) {
        (self.scroll_top, self.scroll_bottom) = (0, self.size.rows() - 1);
        self.origin_mode = false;
        self.saved = SavedCursor {
            filled: self.filled,
            ..SavedCursor::default()
        };
    }

    pub fn drawing_rows(&self) -> impl Iterator<Item = &super::row::Row> {
        self.rows.iter()
    }

    pub fn drawing_row_mut(&mut self, row: u16) -> Option<&mut super::row::Row> {
        self.rows.get_mut(usize::from(row))
    }

    pub fn current_row_mut(&mut self) -> &mut super::row::Row {
        self.drawing_row_mut(self.pos.row)
            // we assume self.pos.row is always valid
            .unwrap()
    }

    pub fn scrollback_capacity(&self) -> usize {
        self.scrollback.as_ref().map_or(0, |s| s.capacity)
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.as_ref().map_or(0, |s| s.rows.len())
    }

    /// The rows of the scrollback from the `from`th on, oldest first.
    pub fn scrollback_from(&self, from: usize) -> impl Iterator<Item = &super::row::Row> {
        let rows = self.scrollback.iter().flat_map(|s| &s.rows);
        rows.skip(from)
    }

    pub fn erase_all(&mut self, blank: super::Cell) {
        self.filled = Filled::No;
        for row in &mut self.rows {
            row.clear(blank);
        }
    }

    /// Puts `cell` in every place of the screen. A line that goes on in the
    /// next row still does.
    pub fn fill(&mut self, cell: super::Cell) {
        for row in &mut self.rows {
            let wrapped = row.wrapped();
            row.clear(cell);
            row.wrap(wrapped);
        }
    }

    pub fn erase_all_forward(&mut self, blank: super::Cell) {
        for row in self.rows.iter_mut().skip(usize::from(self.pos.row) + 1) {
            row.clear(blank);
        }
        self.erase_row_forward(blank);
    }

    /// Clears everything up to the cursor. From the last cell of the screen
    /// xterm takes this for an erase of all of it (`do_erase_display`, util.c),
    /// which ends the line in the last row too.
    pub fn erase_all_backward(&mut self, blank: super::Cell) {
        if usize::from(self.pos.row) + 1 == self.rows.len() && self.pos.col + 1 == self.size.cols()
        {
            self.erase_all(blank);
            return;
        }
        for row in self.rows.iter_mut().take(self.pos.row.into()) {
            row.clear(blank);
        }
        self.erase_row_backward(blank);
    }

    pub fn erase_all_scrollback<F>(&mut self, mut on_row: F)
    where
        F: FnMut(&super::row::Row),
    {
        if let Some(scrollback) = &mut self.scrollback {
            for row in scrollback.rows.drain(..) {
                on_row(&row);
            }
        }
    }

    /// The line ends in the row that is erased. In xterm it does not: only an
    /// erase to the right ends it there (`ClearLine` and `ClearRight`,
    /// util.c). But what a program writes next in a row that it has erased is
    /// a line of its own, like the one that replaces a question in a prompt.
    pub fn erase_row(&mut self, blank: super::Cell) {
        self.filled = Filled::No;
        self.current_row_mut().clear(blank);
    }

    pub fn erase_row_forward(&mut self, blank: super::Cell) {
        self.erase_cells(self.size.cols(), blank);
    }

    /// The line goes on in the next row if it did, as in xterm (`ClearLeft`,
    /// util.c).
    pub fn erase_row_backward(&mut self, blank: super::Cell) {
        self.filled = Filled::No;
        let end = self.pos.col + 1;
        self.current_row_mut().erase(0..end, blank);
    }

    pub fn insert_cells(&mut self, count: u16, blank: super::Cell) {
        self.filled = Filled::No;
        let col = self.pos.col;
        self.current_row_mut().insert(col, count, blank);
    }

    pub fn delete_cells(&mut self, count: u16, blank: super::Cell) {
        self.filled = Filled::No;
        let col = self.pos.col;
        self.current_row_mut().remove(col, count, blank);
    }

    /// Erases `count` cells from the cursor on. The line ends in this row
    /// then, also when cells are left behind them: in xterm this and an erase
    /// to the end of the row are one function (`ClearRight`, util.c).
    pub fn erase_cells(&mut self, count: u16, blank: super::Cell) {
        self.filled = Filled::No;
        let col = self.pos.col;
        let end = col.saturating_add(count).min(self.size.cols());
        let row = self.current_row_mut();
        row.erase(col..end, blank);
        row.wrap(false);
    }

    /// Brings `count` rows in above the cursor's, which the last ones of the
    /// region make room for. The cursor goes to the left margin, as xterm's
    /// does (`InsertLine`, util.c). Nothing happens outside the region.
    pub fn insert_lines(&mut self, count: u16, blank: super::Cell) {
        if !self.in_scroll_region() {
            return;
        }
        self.col_set(0);
        self.bring_in_above(self.pos.row, count, blank);
    }

    /// Takes `count` rows out from the cursor's on, and brings as many in at
    /// the end of the region. The cursor goes to the left margin, as xterm's
    /// does (`DeleteLine`, util.c). Nothing happens outside the region.
    ///
    /// From the top of a screen with a history the rows go there, as those do
    /// that scroll off.
    pub fn delete_lines<F>(&mut self, count: u16, blank: super::Cell, on_row: F)
    where
        F: FnMut(&super::row::Row),
    {
        if !self.in_scroll_region() {
            return;
        }
        self.col_set(0);
        if self.pos.row == 0 && self.scrollback.is_some() {
            self.scroll_up(count, blank, on_row);
            return;
        }
        let between = &mut self.rows[usize::from(self.pos.row)..=usize::from(self.scroll_bottom)];
        let num_removed = usize::from(count).min(between.len());
        for row in &mut between[..num_removed] {
            row.clear(blank);
        }
        between.rotate_left(num_removed);
    }

    pub fn scroll_up<F>(&mut self, count: u16, blank: super::Cell, mut on_row: F)
    where
        F: FnMut(&super::row::Row),
    {
        // This can be true even when `self.scrollback` is `None`; it controls
        // whether we call the `on_row` callback.
        let scrollback_enabled = self.scroll_top == 0;
        let between =
            &mut self.rows[usize::from(self.scroll_top)..=usize::from(self.scroll_bottom)];
        let num_between = between.len();
        let count = usize::from(count).min(num_between);

        // Number of to-be-removed rows.
        let num_removed = count.min(num_between);
        let new_row = || super::row::Row::new(self.size.cols(), blank);

        if let Some(scrollback) = self.scrollback.as_mut().filter(|_| scrollback_enabled) {
            // Number of rows that will be pushed to the scrollback.
            let num_pushed = count.min(scrollback.capacity);

            // Scrollback length is capped at `scrollback.capacity`. These rows
            // will be lost, so just remove them now to avoid allocating.
            let scrollback_overflow =
                (scrollback.rows.len() + num_pushed).saturating_sub(scrollback.capacity);
            for row in scrollback.rows.drain(0..scrollback_overflow) {
                on_row(&row);
            }

            // Number of rows that will simply be reset rather than pushed to
            // the scrollback.
            let num_reset = num_removed - num_pushed;

            for row in &mut between[..num_reset] {
                on_row(row);
                row.clear(blank);
            }

            scrollback
                .rows
                .extend(between[num_reset..num_removed].iter_mut().map(|row| {
                    row.trim();
                    core::mem::replace(row, new_row())
                }));
        } else {
            for row in &mut between[..num_removed] {
                if scrollback_enabled {
                    on_row(row);
                }
                row.clear(blank);
            }
        }

        // Finally, rotate the rows so the "removed" ones (which have now been
        // reset to empty) are at the bottom.
        between.rotate_left(num_removed);
    }

    /// Scrolls the region by `count` more rows, for a character that is drawn
    /// again and again and has filled the region. Each row that leaves it is
    /// then like the last one that did, and so is each that comes in: only the
    /// history changes.
    ///
    /// Below the region nothing scrolls. There the cursor starts the last row
    /// of the screen again and again.
    pub fn scroll_alike<F>(&mut self, count: usize, mut on_row: F)
    where
        F: FnMut(&super::row::Row),
    {
        if count == 0 || self.scroll_top > 0 || self.pos.row != self.scroll_bottom {
            return;
        }
        let mut dropped = count;
        if let Some(scrollback) = &mut self.scrollback {
            let (rows, capacity) = (&mut scrollback.rows, scrollback.capacity);
            dropped = (rows.len() + count).saturating_sub(capacity);
            if let Some(last) = rows.back().cloned() {
                rows.drain(..dropped.min(rows.len()));
                rows.extend(std::iter::repeat_n(last, count.min(capacity)));
            }
        }
        for _ in 0..dropped {
            on_row(&self.rows[0]);
        }
    }

    pub fn scroll_down(&mut self, count: u16, blank: super::Cell) {
        self.bring_in_above(self.scroll_top, count, blank);
    }

    /// Brings `count` rows in above row `at` of the region, which the last
    /// ones of the region make room for.
    fn bring_in_above(&mut self, at: u16, count: u16, blank: super::Cell) {
        if count == 0 {
            return;
        }
        let between = &mut self.rows[usize::from(at)..=usize::from(self.scroll_bottom)];
        let num_removed = usize::from(count).min(between.len());
        between.rotate_right(num_removed);
        for row in &mut between[..num_removed] {
            row.clear(blank);
        }
    }

    /// Sets the scroll region and goes to the first row, which under origin
    /// mode is the region's. A region without a row below its first is none,
    /// and nothing happens (`CASE_DECSTBM`, charproc.c 4773).
    pub fn set_scroll_region(&mut self, top: u16, bottom: u16) {
        let bottom = bottom.min(self.size().rows() - 1);
        if top < bottom {
            (self.scroll_top, self.scroll_bottom) = (top, bottom);
            self.set_pos(Pos::default());
        }
    }

    fn in_scroll_region(&self) -> bool {
        self.pos.row >= self.scroll_top && self.pos.row <= self.scroll_bottom
    }

    pub fn set_origin_mode(&mut self, mode: bool) {
        self.origin_mode = mode;
        self.set_pos(Pos::default());
    }

    /// Goes down, and not past the bottom margin, unless the cursor is below
    /// it already (`CursorDown`, cursor.c 251).
    pub fn row_inc_clamp(&mut self, count: u16) {
        self.filled = Filled::No;
        let last = if self.pos.row > self.scroll_bottom {
            self.size.rows() - 1
        } else {
            self.scroll_bottom
        };
        self.pos.row = self.pos.row.saturating_add(count).min(last);
    }

    /// Goes down a row. At the bottom margin the region scrolls up one
    /// instead (`xtermIndex`, util.c). Returns whether it did.
    pub fn row_inc_scroll<F>(&mut self, blank: super::Cell, on_row: F) -> bool
    where
        F: FnMut(&super::row::Row),
    {
        let scrolls = self.pos.row == self.scroll_bottom;
        if scrolls {
            self.filled = Filled::No;
            self.scroll_up(1, blank, on_row);
        } else {
            self.row_inc_clamp(1);
        }
        scrolls
    }

    /// Goes up, and not past the top margin, unless the cursor is above it
    /// already (`CursorUp`, cursor.c 271).
    pub fn row_dec_clamp(&mut self, count: u16) {
        self.filled = Filled::No;
        let first = if self.pos.row < self.scroll_top {
            0
        } else {
            self.scroll_top
        };
        self.pos.row = self.pos.row.saturating_sub(count).max(first);
    }

    /// Goes up a row. At the top margin the region scrolls down one instead
    /// (`RevIndex`, cursor.c 319).
    pub fn row_dec_scroll(&mut self, blank: super::Cell) {
        if self.pos.row == self.scroll_top {
            self.filled = Filled::No;
            self.scroll_down(1, blank);
        } else {
            self.row_dec_clamp(1);
        }
    }

    /// Goes to row `i` as the application counts them (see
    /// [`set_pos`](Self::set_pos)), in the same column.
    pub fn row_set(&mut self, i: u16) {
        self.set_pos(Pos {
            row: i,
            col: self.pos.col,
        });
    }

    /// Goes `count` rows down without a scroll. Other than in
    /// [`row_inc_clamp`](Self::row_inc_clamp), the bottom margin stops it in
    /// origin mode alone (`CASE_VPR`, charproc.c 3958).
    pub fn row_add(&mut self, count: u16) {
        self.filled = Filled::No;
        let last = if self.origin_mode {
            self.scroll_bottom
        } else {
            self.size.rows() - 1
        };
        self.pos.row = self.pos.row.saturating_add(count).min(last);
    }

    /// Goes behind what was drawn up to column `end`. When that is the end of
    /// the row the cursor stays on the last column, and the next character
    /// starts the row below.
    pub fn col_end(&mut self, end: u16) {
        let last = self.size.cols() - 1;
        self.pos.col = end.min(last);
        self.filled = if end > last {
            Filled::WrapNext
        } else {
            Filled::No
        };
    }

    pub fn col_inc_clamp(&mut self, count: u16) {
        self.col_set(self.pos.col.saturating_add(count));
    }

    pub fn col_dec(&mut self, count: u16) {
        self.col_set(self.pos.col.saturating_sub(count));
    }

    /// Goes to the next column of eight. A wrap that is to come still comes
    /// after a tab, as in xterm.
    pub fn col_tab(&mut self) {
        let col = (self.pos.col - self.pos.col % 8).saturating_add(8);
        self.place_cursor(Pos { col, ..self.pos });
    }

    pub fn col_set(&mut self, i: u16) {
        self.pos.col = i.min(self.size.cols() - 1);
        self.filled = Filled::No;
    }

    /// Ends a wrap that is to come, and the next character takes the place of
    /// the one that filled the row. A mark that comes first still joins that.
    pub fn stay_in_row(&mut self) {
        if self.filled == Filled::WrapNext {
            self.filled = Filled::Stay;
        }
    }

    /// Starts the next row, in which the line goes on. The row is marked for
    /// that whatever its last column holds, and before anything scrolls, so
    /// the mark goes with it. Below the scroll region nothing does, and in the
    /// last row of the screen there is no next one: the cursor starts the same
    /// row again (`WrapLine`, charproc.c 6965).
    pub fn wrap_line<F>(&mut self, blank: super::Cell, on_row: F)
    where
        F: FnMut(&super::row::Row),
    {
        self.current_row_mut().wrap(true);
        self.row_inc_scroll(blank, on_row);
        self.col_set(0);
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Size {
    pub rows: core::num::NonZeroU16,
    pub cols: core::num::NonZeroU16,
}

impl Size {
    pub fn rows(self) -> u16 {
        self.rows.get()
    }

    pub fn cols(self) -> u16 {
        self.cols.get()
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Pos {
    pub row: u16,
    pub col: u16,
}
