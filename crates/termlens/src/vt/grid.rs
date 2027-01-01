#[derive(Clone, Debug)]
pub struct Grid {
    size: Size,
    /// Where the cursor is, which is always on the screen.
    pos: Pos,
    /// The character drawn last has filled its row, so the next one starts
    /// the row below. The cursor stays on the last column until then. This is
    /// xterm's `do_wrap`, and what ends it there ends it here.
    wrap_next: bool,
    saved: SavedCursor,
    rows: Vec<super::row::Row>,
    scroll_top: u16,
    scroll_bottom: u16,
    origin_mode: bool,
    scrollback: Option<ScrollbackState>,
}

/// What `ESC 7` saves and `ESC 8` brings back. Each screen has its own, and
/// one that was never saved is at the top left corner with no attributes.
#[derive(Clone, Copy, Debug, Default)]
struct SavedCursor {
    pos: Pos,
    wrap_next: bool,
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
            wrap_next: false,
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

        if let Some(row) = self.rows.last_mut() {
            // The last row is maintained to always be a valid row
            row.wrap(false);
        }
        for row in &mut self.rows {
            row.resize(size.cols(), super::Cell::new());
        }

        // Both cursors go with the text. The saved one is brought onto the
        // screen when it is restored, as in xterm, and not before: a screen
        // that is small for a while does not change it.
        for row in [&mut self.pos.row, &mut self.saved.pos.row] {
            *row = if size.rows() < self.size.rows() {
                row.saturating_sub(pos_diff)
            } else {
                row.saturating_add(pos_diff)
            };
        }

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
        self.pos.col + u16::from(self.wrap_next)
    }

    /// Whether the next character starts the row below.
    pub fn wrap_next(&self) -> bool {
        self.wrap_next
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
        self.wrap_next = false;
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
            pos: self.pos,
            wrap_next: self.wrap_next,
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
        self.place_cursor(Pos {
            row: saved.pos.row.min(last),
            ..saved.pos
        });
        self.wrap_next = saved.wrap_next;
        saved.attrs
    }

    /// Takes over the cursor, the scroll region and origin mode of the grid
    /// that was on display. The terminal has one of each, and only the rows
    /// and the saved cursor belong to a screen (`SwitchBufs`, charproc.c
    /// 9564).
    pub fn take_cursor(&mut self, from: &Self) {
        self.pos = from.pos;
        self.wrap_next = from.wrap_next;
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
            wrap_next: self.wrap_next,
            ..SavedCursor::default()
        };
    }

    pub fn drawing_rows(&self) -> impl Iterator<Item = &super::row::Row> {
        self.rows.iter()
    }

    pub fn drawing_row(&self, row: u16) -> Option<&super::row::Row> {
        self.drawing_rows().nth(usize::from(row))
    }

    pub fn drawing_row_mut(&mut self, row: u16) -> Option<&mut super::row::Row> {
        self.rows.get_mut(usize::from(row))
    }

    pub fn current_row_mut(&mut self) -> &mut super::row::Row {
        self.drawing_row_mut(self.pos.row)
            // we assume self.pos.row is always valid
            .unwrap()
    }

    pub fn drawing_cell(&self, pos: Pos) -> Option<&super::Cell> {
        self.drawing_row(pos.row).and_then(|r| r.get(pos.col))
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
        self.wrap_next = false;
        for row in &mut self.rows {
            row.clear(blank);
        }
    }

    pub fn erase_all_forward(&mut self, blank: super::Cell) {
        for row in self.rows.iter_mut().skip(usize::from(self.pos.row) + 1) {
            row.clear(blank);
        }
        self.erase_row_forward(blank);
    }

    pub fn erase_all_backward(&mut self, blank: super::Cell) {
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

    pub fn erase_row(&mut self, blank: super::Cell) {
        self.wrap_next = false;
        self.current_row_mut().clear(blank);
    }

    pub fn erase_row_forward(&mut self, blank: super::Cell) {
        self.erase_cells(self.size.cols(), blank);
    }

    pub fn erase_row_backward(&mut self, blank: super::Cell) {
        self.wrap_next = false;
        let end = self.pos.col + 1;
        self.current_row_mut().erase(0..end, blank);
    }

    pub fn insert_cells(&mut self, count: u16, blank: super::Cell) {
        self.wrap_next = false;
        let col = self.pos.col;
        self.current_row_mut().insert(col, count, blank);
    }

    pub fn delete_cells(&mut self, count: u16, blank: super::Cell) {
        self.wrap_next = false;
        let col = self.pos.col;
        self.current_row_mut().remove(col, count, blank);
    }

    pub fn erase_cells(&mut self, count: u16, blank: super::Cell) {
        self.wrap_next = false;
        let col = self.pos.col;
        let end = col.saturating_add(count).min(self.size.cols());
        self.current_row_mut().erase(col..end, blank);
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
        // self.scroll_bottom is maintained to always be a valid row
        self.rows[usize::from(self.scroll_bottom)].wrap(false);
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
        self.wrap_next = false;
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
            self.wrap_next = false;
            self.scroll_up(1, blank, on_row);
        } else {
            self.row_inc_clamp(1);
        }
        scrolls
    }

    /// Goes up, and not past the top margin, unless the cursor is above it
    /// already (`CursorUp`, cursor.c 271).
    pub fn row_dec_clamp(&mut self, count: u16) {
        self.wrap_next = false;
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
            self.wrap_next = false;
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

    /// Goes behind what was drawn up to column `end`. When that is the end of
    /// the row the cursor stays on the last column, and the next character
    /// starts the row below.
    pub fn col_end(&mut self, end: u16) {
        let last = self.size.cols() - 1;
        self.pos.col = end.min(last);
        self.wrap_next = end > last;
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
        self.wrap_next = false;
    }

    pub fn col_wrap<F>(&mut self, width: u16, wrap: bool, blank: super::Cell, on_row: F)
    where
        F: FnMut(&super::row::Row),
    {
        if !self.wrap_next && self.pos.col <= self.size.cols() - width {
            // there is room left in the row
            return;
        }

        let mut prev_pos = self.pos;
        self.pos.col = 0;
        let scrolled = u16::from(self.row_inc_scroll(blank, on_row));
        if prev_pos.row == 0 && scrolled > 0 {
            // we're trying to scroll but we're already at the top of the
            // grid - this can happen when the grid height is set to 1. in
            // this case, we want to do the scrolling (via row_inc_scroll)
            // but don't want to set the wrap state (since it never makes
            // sense on a 1-height grid).
            return;
        }

        prev_pos.row -= scrolled;
        let new_pos = self.pos;
        self.drawing_row_mut(prev_pos.row)
            // we assume self.pos.row is always valid, and so prev_pos.row
            // must be valid because it is always less than or equal to
            // self.pos.row
            .unwrap()
            .wrap(wrap && prev_pos.row + 1 == new_pos.row);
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
