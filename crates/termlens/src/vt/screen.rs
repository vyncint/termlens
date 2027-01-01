use unicode_width::UnicodeWidthChar as _;

const MODE_INSERT: u8 = 0b0000_0001;
const MODE_APPLICATION_CURSOR: u8 = 0b0000_0010;
const MODE_HIDE_CURSOR: u8 = 0b0000_0100;
const MODE_ALTERNATE_SCREEN: u8 = 0b0000_1000;
const MODE_BRACKETED_PASTE: u8 = 0b0001_0000;
/// Line wrap is switched off. A terminal begins with it on.
const MODE_NO_LINE_WRAP: u8 = 0b0010_0000;
/// The whole screen is asked for in swapped colours. No cell shows it.
const MODE_SWAPPED_COLORS: u8 = 0b0100_0000;
/// A line feed goes to the start of the next row.
const MODE_NEW_LINE: u8 = 0b1000_0000;

/// Represents the overall terminal state.
#[derive(Clone, Debug)]
pub struct Screen {
    grid: super::grid::Grid,
    alternate_grid: super::grid::Grid,

    attrs: super::attrs::Attrs,

    modes: u8,

    last_char: Option<char>,

    drawn_by_a_console: bool,
}

impl Screen {
    pub(crate) fn new(size: super::grid::Size, scrollback_capacity: usize) -> Self {
        let mut grid = super::grid::Grid::new(
            size,
            super::grid::Scrollback::Enabled {
                capacity: scrollback_capacity,
            },
        );
        grid.allocate_rows();
        Self {
            grid,
            alternate_grid: super::grid::Grid::new(size, super::grid::Scrollback::Disabled),

            attrs: super::attrs::Attrs::default(),

            modes: 0,

            last_char: None,

            drawn_by_a_console: false,
        }
    }

    /// Returns the current size of the terminal.
    ///
    /// The return value will be (rows, cols).
    #[must_use]
    pub fn size(&self) -> (core::num::NonZeroU16, core::num::NonZeroU16) {
        let size = self.grid().size();
        (size.rows, size.cols)
    }

    /// Returns the number of lines in the scrollback, which is the main
    /// screen's, whichever is on display: the alternate screen has none.
    #[must_use]
    pub fn scrollback_len(&self) -> usize {
        self.grid.scrollback_len()
    }

    /// Returns the rows of the scrollback from the `from`th on, oldest first,
    /// each without the blank cells at its end.
    pub fn scrollback_from(&self, from: usize) -> impl Iterator<Item = &super::Row> {
        self.grid.scrollback_from(from)
    }

    /// Returns the rows of the terminal from the top.
    pub fn rows(&self) -> impl Iterator<Item = &super::Row> {
        self.grid().drawing_rows()
    }

    /// Returns the colors and text attributes that newly drawn text has.
    #[must_use]
    pub fn attrs(&self) -> super::Attrs {
        self.attrs
    }

    /// Sets the colors and text attributes that newly drawn text has, as an
    /// SGR would.
    pub fn set_attrs(&mut self, attrs: super::Attrs) {
        self.attrs = attrs;
    }

    /// Says whether a Windows console draws what comes. Where a program wrote
    /// spaces, such a console sends an erase, so what that leaves has all the
    /// attributes in force. And behind a full row it sends one that has nothing
    /// left to erase: the next character still starts the row below.
    pub fn set_drawn_by_a_console(&mut self, drawn: bool) {
        self.drawn_by_a_console = drawn;
    }

    /// Returns the current cursor position of the terminal, which is on the
    /// last column while the next character is to start the row below.
    ///
    /// The return value will be (row, col).
    #[must_use]
    pub fn cursor_position(&self) -> (u16, u16) {
        let pos = self.grid().pos();
        (pos.row, pos.col)
    }

    /// Puts the cursor there as a tab or an image does in xterm: the position
    /// counts from the corner of the screen, whatever the margins, and a wrap
    /// that is to come still comes.
    pub fn place_cursor(&mut self, (row, col): (u16, u16)) {
        self.grid_mut().place_cursor(super::grid::Pos { row, col });
    }

    /// Returns the first and the last row of the scroll region.
    #[must_use]
    pub fn scroll_region(&self) -> (u16, u16) {
        self.grid().scroll_region()
    }

    /// Returns whether the next character starts the row below, since the last
    /// one has filled its own.
    #[cfg(test)]
    pub(crate) fn wrap_next(&self) -> bool {
        self.grid().wrap_next()
    }

    /// Returns whether the application counts rows from the top of the scroll
    /// region.
    #[must_use]
    pub fn origin_mode(&self) -> bool {
        self.grid().origin_mode()
    }

    /// Returns the [`Cell`](super::Cell) object at the given location in the
    /// terminal, if it exists.
    #[cfg(test)]
    pub(crate) fn cell(&self, row: u16, col: u16) -> Option<&super::Cell> {
        self.rows().nth(row.into())?.get(col)
    }

    /// Returns whether the alternate screen is currently in use.
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.mode(MODE_ALTERNATE_SCREEN)
    }

    /// Returns whether a character moves the rest of its row to the right
    /// instead of taking the place of the one under the cursor.
    #[must_use]
    pub fn insert_mode(&self) -> bool {
        self.mode(MODE_INSERT)
    }

    /// Returns whether the terminal should be in application cursor mode.
    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.mode(MODE_APPLICATION_CURSOR)
    }

    /// Returns whether the terminal should be in hide cursor mode.
    #[must_use]
    pub fn hide_cursor(&self) -> bool {
        self.mode(MODE_HIDE_CURSOR)
    }

    /// Returns whether the terminal should be in bracketed paste mode.
    #[must_use]
    pub fn bracketed_paste(&self) -> bool {
        self.mode(MODE_BRACKETED_PASTE)
    }

    /// Returns whether a line that is too long goes on in the next row.
    #[must_use]
    pub fn line_wrap(&self) -> bool {
        !self.mode(MODE_NO_LINE_WRAP)
    }

    /// Returns whether a line feed goes to the start of the next row, and not
    /// straight down.
    #[must_use]
    pub fn new_line_mode(&self) -> bool {
        self.mode(MODE_NEW_LINE)
    }

    pub(crate) fn grid(&self) -> &super::grid::Grid {
        if self.mode(MODE_ALTERNATE_SCREEN) {
            &self.alternate_grid
        } else {
            &self.grid
        }
    }

    fn grid_mut(&mut self) -> &mut super::grid::Grid {
        if self.mode(MODE_ALTERNATE_SCREEN) {
            &mut self.alternate_grid
        } else {
            &mut self.grid
        }
    }

    // The screen left behind keeps where its cursor was, by which a resize
    // moves its rows.
    fn enter_alternate_grid(&mut self) {
        if !self.mode(MODE_ALTERNATE_SCREEN) {
            self.set_mode(MODE_ALTERNATE_SCREEN);
            self.alternate_grid.allocate_rows();
            self.alternate_grid.take_cursor(&self.grid);
        }
    }

    fn exit_alternate_grid(&mut self) {
        if self.mode(MODE_ALTERNATE_SCREEN) {
            self.clear_mode(MODE_ALTERNATE_SCREEN);
            self.grid.take_cursor(&self.alternate_grid);
        }
    }

    // Clears the alternate screen and then leaves it. On the main screen this
    // does nothing at all (`srm_OPT_ALTBUF`, charproc.c 7741).
    fn clear_and_exit_alternate_grid(&mut self) {
        if self.mode(MODE_ALTERNATE_SCREEN) {
            let blank = self.blank();
            self.alternate_grid.erase_all(blank);
            self.exit_alternate_grid();
        }
    }

    fn save_cursor(&mut self) {
        let attrs = self.attrs;
        self.grid_mut().save_cursor(attrs);
    }

    fn restore_cursor(&mut self) {
        self.attrs = self.grid_mut().restore_cursor();
    }

    fn set_mode(&mut self, mode: u8) {
        self.modes |= mode;
    }

    fn clear_mode(&mut self, mode: u8) {
        self.modes &= !mode;
    }

    fn mode(&self, mode: u8) -> bool {
        self.modes & mode != 0
    }

    // determine the width of the character we're about to draw, and whether
    // it makes sense to even attempt to draw a character of that width.
    fn calculate_width(&self, c: char) -> Option<u16> {
        let size = self.grid().size();

        let width = c.width();
        if width.is_none() && (u32::from(c)) < 256 {
            // don't even try to draw control characters
            return None;
        }
        let width = u16::try_from(width.unwrap_or(1))
            // char::width() can only return 0, 1, 2, or 3
            .unwrap();
        // TODO: this is invalid for U+17D8 which has a width of 3 for some
        // reason, but adding triple width characters is going to be a
        // massive pain just for this one character
        let width = width.min(2);

        // if the character is wider than the screen, we can't draw it, so
        // just ignore it
        if width > size.cols() {
            return None;
        }

        // a continuation character without a base character before it is
        // meaningless
        if width == 0 && self.grid().end() == 0 {
            return None;
        }

        Some(width)
    }

    /// Without line wrap, makes ready for a character of this width in the
    /// cursor's row, and returns whether it has room there.
    ///
    /// If the row is full, the character takes the place of the last one. One
    /// of two columns is not drawn where there is only one. xterm does so too
    /// (`dotext`, charproc.c 7047-7151), and then no wrap is to come any more.
    /// But xterm also drops what follows such a character in the same read.
    /// That depends on where a read ends, so it is left out here.
    fn stay_in_row(&mut self, width: u16) -> bool {
        let grid = self.grid_mut();
        // Nothing wraps, so the cursor is where it is from now on.
        grid.col_set(grid.pos().col);
        width <= grid.room()
    }

    // draws as many of these characters, each one column wide, as the row has
    // room for after the cursor, and returns how many that is
    fn draw_narrow(&mut self, run: &[char]) -> usize {
        let (attrs, blank, insert) = (self.attrs, self.blank(), self.insert_mode());
        let grid = self.grid_mut();
        let col = grid.pos().col;
        let run = &run[..run.len().min(grid.room().into())];
        if !run.is_empty() {
            // there is room for so many, so it is a column
            let width = run.len().try_into().unwrap();
            if insert {
                // One by one the cells would move as far, and as many of them
                // off the row.
                grid.insert_cells(width, blank);
            }
            grid.current_row_mut().draw_narrow(col, run, attrs);
            grid.col_end(col + width);
        }
        run.len()
    }

    /// What a cell is cleared to, or brought in as, with the colors in force.
    fn blank(&self) -> super::Cell {
        super::Cell::blank(self.attrs)
    }

    /// What an erase leaves of a cell.
    fn erased(&self) -> super::Cell {
        if self.drawn_by_a_console {
            super::Cell::bare(self.attrs)
        } else {
            self.blank()
        }
    }

    /// Whether an erase from the cursor on comes from a console that drew the
    /// row to its end.
    fn console_filled_the_row(&self) -> bool {
        self.drawn_by_a_console && self.grid().room() == 0
    }
}

/// Whether `c` is drawn in one column and does nothing to another character:
/// neither a wide character, nor one that joins the one before it, nor one
/// that is not drawn.
pub fn is_narrow(c: char) -> bool {
    matches!(c, ' '..='~') || (c != '\u{fffd}' && c.width() == Some(1))
}

pub struct WrappedScreen<CB: super::Callbacks> {
    pub screen: Screen,
    pub callbacks: CB,
    /// The [narrow](is_narrow) characters that have come since the last
    /// [`draw_run`](Self::draw_run).
    pub run: Vec<char>,
}

impl<CB: super::Callbacks> WrappedScreen<CB> {
    /// Gets the `on_row` callback for methods like
    /// [`super::grid::Grid::scroll_up`].
    fn on_row<'cb>(screen: &Screen, callbacks: &'cb mut CB) -> impl FnMut(&super::row::Row) + 'cb {
        let is_alternate = screen.mode(MODE_ALTERNATE_SCREEN);
        move |_| {
            callbacks.on_scroll(is_alternate);
        }
    }

    /// Resizes the screen, calling [`on_scroll`] for each row that is pushed
    /// off the top of the screen's scrollback.
    ///
    /// [`on_scroll`]: super::Callbacks::on_scroll
    pub fn set_size_with_cb(&mut self, rows: core::num::NonZeroU16, cols: core::num::NonZeroU16) {
        let callbacks = &mut self.callbacks;
        self.screen
            .grid
            .set_size(super::grid::Size { rows, cols }, |_| {
                callbacks.on_scroll(false);
            });
        self.screen
            .alternate_grid
            .set_size(super::grid::Size { rows, cols }, |_| {
                callbacks.on_scroll(true);
            });
    }

    /// Draws the characters of `run` as [`text`](Self::text) would draw one
    /// after the other, but all at once as far as they fit into a row.
    pub fn draw_run(&mut self) {
        let Some(&last) = self.run.last() else {
            return;
        };
        let run = std::mem::take(&mut self.run);
        let mut left = &run[..];
        if !self.screen.line_wrap() {
            // Those that come when the row is full take the place of its last
            // one, each in its turn. So it is the last of them that stays.
            self.screen.stay_in_row(1);
            let drawn = self.screen.draw_narrow(left);
            left = &left[drawn.max(left.len() - 1)..];
        }
        while let Some(&first) = left.first() {
            let drawn = self.screen.draw_narrow(left);
            left = &left[drawn..];
            if drawn == 0 {
                // The row is full, and this one starts the next.
                self.text(first);
                left = &left[1..];
            }
        }
        self.screen.last_char = Some(last);
        // Given back for the memory it holds.
        self.run = run;
        self.run.clear();
    }

    pub fn text(&mut self, c: char) {
        let screen = &mut self.screen;
        let Some(width) = screen.calculate_width(c) else {
            return;
        };
        if width == 0 {
            self.combine(c);
            return;
        }
        screen.last_char = Some(c);
        if !screen.line_wrap() && !screen.stay_in_row(width) {
            return;
        }
        let mut cell = super::Cell::new();
        cell.set(c, screen.attrs);
        self.draw(cell);
    }

    /// Draws a character in the cursor's row, or at the start of the next
    /// when that has too few columns left.
    fn draw(&mut self, cell: super::Cell) {
        let width = if cell.is_wide() { 2 } else { 1 };
        let (blank, insert) = (self.screen.blank(), self.screen.insert_mode());
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        let grid = self.screen.grid_mut();
        if grid.room() < width {
            grid.wrap_line(blank, on_row);
        }
        if insert {
            grid.insert_cells(width, blank);
        }
        let col = grid.pos().col;
        grid.current_row_mut().put(col, cell, blank);
        grid.col_end(col + width);
    }

    /// Adds a character that has no column of its own to the one before the
    /// cursor.
    ///
    /// U+FE0F asks for the emoji of a character, which takes two columns
    /// where the character took one. In the last column there is no second
    /// one, so the emoji moves to the next row, as a wide character does that
    /// has too little room. Without line wrap it cannot, and the character
    /// stays as it was.
    fn combine(&mut self, c: char) {
        let (attrs, blank) = (self.screen.attrs, self.screen.blank());
        let (insert, line_wrap) = (self.screen.insert_mode(), self.screen.line_wrap());
        let grid = self.screen.grid_mut();
        let (end, cols) = (grid.end(), grid.size().cols());
        let row = grid.current_row_mut();
        // There is a column before that one: see `calculate_width`.
        let Some(&before) = row.get(end - 1) else {
            return;
        };
        let Some(col) = row.add(end - 1, c) else {
            return;
        };
        if end < cols {
            if insert {
                row.insert(end, 1, blank);
            }
            row.widen(col, blank);
            grid.col_end(end + 1);
            return;
        }
        if !line_wrap {
            row.put(col, before, blank);
            return;
        }
        let Some(mut emoji) = row.get(col).copied() else {
            return;
        };
        emoji.set_attrs(attrs);
        row.erase(col..cols, blank);
        self.draw(emoji);
    }

    // control codes

    pub fn bs(&mut self) {
        self.screen.grid_mut().col_dec(1);
    }

    pub fn tab(&mut self) {
        self.screen.grid_mut().col_tab();
    }

    // `vt` and `ff` are line feeds too, and `ind` is none: new line mode
    // leaves it alone (`CASE_VMOT` and `CASE_IND`, charproc.c 3738 and 5430).
    pub fn lf(&mut self) {
        self.ind();
        if self.screen.new_line_mode() {
            self.cr();
        }
    }

    pub fn vt(&mut self) {
        self.lf();
    }

    pub fn ff(&mut self) {
        self.lf();
    }

    pub fn cr(&mut self) {
        self.screen.grid_mut().col_set(0);
    }

    // escape codes

    // ESC 7, CSI s
    pub fn decsc(&mut self) {
        self.screen.save_cursor();
    }

    // ESC 8, CSI u
    pub fn decrc(&mut self) {
        self.screen.restore_cursor();
    }

    // ESC D
    pub fn ind(&mut self) {
        let blank = self.screen.blank();
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().row_inc_scroll(blank, on_row);
    }

    // ESC E
    pub fn nel(&mut self) {
        self.ind();
        self.cr();
    }

    // ESC M
    pub fn ri(&mut self) {
        let blank = self.screen.blank();
        self.screen.grid_mut().row_dec_scroll(blank);
    }

    // ESC c
    pub fn ris(&mut self) {
        let drawn_by_a_console = self.screen.drawn_by_a_console;
        self.screen = Screen::new(
            self.screen.grid.size(),
            self.screen.grid.scrollback_capacity(),
        );
        self.screen.set_drawn_by_a_console(drawn_by_a_console);
    }

    // csi codes

    // CSI SP
    pub(crate) fn decscusr(&mut self, cursor_style: u16, mut unhandled: impl FnMut(&mut Self)) {
        // The style is the tracker's.
        if cursor_style > 6 {
            unhandled(self);
        }
    }

    // CSI @
    pub fn ich(&mut self, count: u16) {
        let blank = self.screen.blank();
        self.screen.grid_mut().insert_cells(count, blank);
    }

    // CSI A
    pub fn cuu(&mut self, offset: u16) {
        self.screen.grid_mut().row_dec_clamp(offset);
    }

    // CSI B
    pub fn cud(&mut self, offset: u16) {
        self.screen.grid_mut().row_inc_clamp(offset);
    }

    // CSI C
    pub fn cuf(&mut self, offset: u16) {
        self.screen.grid_mut().col_inc_clamp(offset);
    }

    // CSI D
    pub fn cub(&mut self, offset: u16) {
        self.screen.grid_mut().col_dec(offset);
    }

    // CSI E
    pub fn cnl(&mut self, offset: u16) {
        self.screen.grid_mut().col_set(0);
        self.screen.grid_mut().row_inc_clamp(offset);
    }

    // CSI F
    pub fn cpl(&mut self, offset: u16) {
        self.screen.grid_mut().col_set(0);
        self.screen.grid_mut().row_dec_clamp(offset);
    }

    // CSI G
    pub fn cha(&mut self, col: u16) {
        self.screen.grid_mut().col_set(col - 1);
    }

    // CSI `  (HPA - Horizontal Position Absolute, equivalent to CHA)
    pub(crate) fn hpa(&mut self, col: u16) {
        self.cha(col);
    }

    // CSI b (REP - Repeat last printed character)
    pub(crate) fn rep(&mut self, count: u16) {
        if let Some(c) = self.screen.last_char {
            self.repeat(c, count);
        }
    }

    /// Draws `c` `count` times, as if it came so often.
    ///
    /// A few bytes can ask for many screens full of it. After a while each row
    /// that leaves the screen is like the one that comes in, and the rest of
    /// them are counted and not drawn (#997).
    pub fn repeat(&mut self, c: char, count: u16) {
        let Some(width @ 1..) = self.screen.calculate_width(c) else {
            return;
        };
        let size = self.screen.grid().size();
        let (rows, in_row) = (usize::from(size.rows()), usize::from(size.cols() / width));
        let mut count = usize::from(count);
        if !self.screen.line_wrap() {
            // None goes to the next row. When this one is full, each takes the
            // place of the one before.
            count = count.min(in_row + 1);
        }
        // The cursor's row, the rows down to the bottom margin, and as many as
        // it takes to scroll by the whole region and one row more. The last
        // row that has left the region then has come in with nothing but `c`.
        let enough = (2 * rows + 1) * in_row;
        let alike = count.saturating_sub(enough) / in_row;
        let drawn = std::iter::repeat_n(c, count - alike * in_row);
        if is_narrow(c) {
            self.run.extend(drawn);
            self.draw_run();
        } else {
            drawn.for_each(|c| self.text(c));
        }
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().scroll_alike(alike, on_row);
    }

    // CSI H
    pub fn cup(&mut self, (row, col): (u16, u16)) {
        self.screen.grid_mut().set_pos(super::grid::Pos {
            row: row - 1,
            col: col - 1,
        });
    }

    // CSI J
    pub fn ed(&mut self, mode: u16, mut unhandled: impl FnMut(&mut Self)) {
        let blank = self.screen.erased();
        match mode {
            0 => self.screen.grid_mut().erase_all_forward(blank),
            1 => self.screen.grid_mut().erase_all_backward(blank),
            2 => self.screen.grid_mut().erase_all(blank),
            // The terminal's, whichever screen is on display.
            3 => {
                let callbacks = &mut self.callbacks;
                self.screen
                    .grid
                    .erase_all_scrollback(|_| callbacks.on_scroll(false));
            }
            _ => unhandled(self),
        }
    }

    // CSI ? J
    pub fn decsed(&mut self, mode: u16, unhandled: impl FnMut(&mut Self)) {
        self.ed(mode, unhandled);
    }

    // CSI K
    pub fn el(&mut self, mode: u16, mut unhandled: impl FnMut(&mut Self)) {
        let blank = self.screen.erased();
        match mode {
            0 if self.screen.console_filled_the_row() => {}
            0 => self.screen.grid_mut().erase_row_forward(blank),
            1 => self.screen.grid_mut().erase_row_backward(blank),
            2 => self.screen.grid_mut().erase_row(blank),
            _ => unhandled(self),
        }
    }

    // CSI ? K
    pub fn decsel(&mut self, mode: u16, unhandled: impl FnMut(&mut Self)) {
        self.el(mode, unhandled);
    }

    // CSI L
    pub fn il(&mut self, count: u16) {
        let blank = self.screen.blank();
        self.screen.grid_mut().insert_lines(count, blank);
    }

    // CSI M
    pub fn dl(&mut self, count: u16) {
        let blank = self.screen.blank();
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().delete_lines(count, blank, on_row);
    }

    // CSI P
    pub fn dch(&mut self, count: u16) {
        let blank = self.screen.blank();
        self.screen.grid_mut().delete_cells(count, blank);
    }

    // CSI S
    pub fn su(&mut self, count: u16) {
        let blank = self.screen.blank();
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().scroll_up(count, blank, on_row);
    }

    // CSI T
    pub fn sd(&mut self, count: u16) {
        let blank = self.screen.blank();
        self.screen.grid_mut().scroll_down(count, blank);
    }

    // CSI X
    pub fn ech(&mut self, count: u16) {
        let blank = self.screen.erased();
        if !self.screen.console_filled_the_row() {
            self.screen.grid_mut().erase_cells(count, blank);
        }
    }

    // CSI d
    pub fn vpa(&mut self, row: u16) {
        self.screen.grid_mut().row_set(row - 1);
    }

    // CSI e
    pub fn vpr(&mut self, offset: u16) {
        self.screen.grid_mut().row_add(offset);
    }

    // ESC # 8
    //
    // The picture that shows whether a monitor is set up well. As in xterm
    // (`CASE_DECALN`, charproc.c 4833), it has neither colors nor attributes,
    // and the text after it has the colors in force, but no attribute. A line
    // that goes on in the next row still does (`ScrnFillRectangle`, screen.c
    // 2653).
    pub fn decaln(&mut self) {
        let mut letter = super::Cell::new();
        letter.set_narrow('E', super::attrs::Attrs::default());
        self.screen.attrs = self.screen.attrs.colors_only();
        let grid = self.screen.grid_mut();
        grid.set_scroll_region(0, u16::MAX);
        grid.set_origin_mode(false);
        grid.fill(letter);
    }

    // CSI h
    pub fn sm(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            match param {
                [4] => self.screen.set_mode(MODE_INSERT),
                [20] => self.screen.set_mode(MODE_NEW_LINE),
                _ => unhandled(self),
            }
        }
    }

    // CSI ? h
    pub fn decset(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            let screen = &mut self.screen;
            match param {
                [1] => screen.set_mode(MODE_APPLICATION_CURSOR),
                // Kept for its end alone, in `decrst`.
                [5] => {
                    screen.set_mode(MODE_SWAPPED_COLORS);
                    unhandled(self);
                }
                [6] => screen.grid_mut().set_origin_mode(true),
                // A wrap that is still to come stays so, here and in
                // `decrst`: xterm switches its flag alone (charproc.c 7598).
                [7] => screen.clear_mode(MODE_NO_LINE_WRAP),
                [25] => screen.clear_mode(MODE_HIDE_CURSOR),
                // Of these two neither clears the screen it goes to, and
                // `?1047l` clears the one it leaves.
                [47 | 1047] => screen.enter_alternate_grid(),
                // The mouse modes are the tracker's.
                [9 | 1000 | 1002 | 1003 | 1005 | 1006] => {}
                // On the screen that the list has come to by then.
                [1048] => screen.save_cursor(),
                [1049] => {
                    self.decsc();
                    let blank = self.screen.blank();
                    self.screen.enter_alternate_grid();
                    self.screen.grid_mut().erase_all(blank);
                }
                [2004] => screen.set_mode(MODE_BRACKETED_PASTE),
                _ => unhandled(self),
            }
        }
    }

    // CSI l
    pub fn rm(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            match param {
                [4] => self.screen.clear_mode(MODE_INSERT),
                [20] => self.screen.clear_mode(MODE_NEW_LINE),
                _ => unhandled(self),
            }
        }
    }

    // CSI ? l
    pub fn decrst(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            let screen = &mut self.screen;
            match param {
                [1] => screen.clear_mode(MODE_APPLICATION_CURSOR),
                // Colours that were swapped and are so no longer are a flash.
                // The terminal description of xterm has both for `flash`, and
                // ncurses and `tput` send them with a short pause between.
                [5] if screen.mode(MODE_SWAPPED_COLORS) => {
                    screen.clear_mode(MODE_SWAPPED_COLORS);
                    self.callbacks.visual_bell(&mut self.screen);
                }
                [6] => screen.grid_mut().set_origin_mode(false),
                [7] => screen.set_mode(MODE_NO_LINE_WRAP),
                [25] => screen.set_mode(MODE_HIDE_CURSOR),
                [47] => {
                    screen.exit_alternate_grid();
                }
                // The mouse modes are the tracker's.
                [9 | 1000 | 1002 | 1003 | 1005 | 1006] => {}
                [1047] => screen.clear_and_exit_alternate_grid(),
                [1048] => screen.restore_cursor(),
                [1049] => {
                    screen.exit_alternate_grid();
                    self.decrc();
                }
                [2004] => screen.clear_mode(MODE_BRACKETED_PASTE),
                _ => unhandled(self),
            }
        }
    }

    // CSI m
    pub fn sgr(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        // XXX really i want to just be able to pass in a default Params
        // instance with a 0 in it, but vte doesn't allow creating new Params
        // instances
        if params.is_empty() {
            self.screen.attrs = super::attrs::Attrs::default();
            return;
        }

        let mut iter = params.iter();

        macro_rules! next_param {
            () => {
                match iter.next() {
                    Some(n) => n,
                    _ => return,
                }
            };
        }

        // a color that is cut short or malformed is reported, and ends the
        // sequence
        macro_rules! to_u8 {
            ($n:expr) => {
                if let Some(n) = u16_to_u8($n) {
                    n
                } else {
                    unhandled(self);
                    return;
                }
            };
        }

        macro_rules! next_param_u8 {
            () => {
                if let Some(&[n]) = iter.next() {
                    to_u8!(n)
                } else {
                    unhandled(self);
                    return;
                }
            };
        }

        loop {
            let screen = &mut self.screen;
            match next_param!() {
                [0] => screen.attrs = super::attrs::Attrs::default(),
                [1] => screen.attrs.set_bold(),
                [2] => screen.attrs.set_dim(),
                [3] => screen.attrs.set_italic(true),
                // One line, or two (21, and 4:2), a curly, dotted or dashed one
                // (4:3 to 4:5). Which of them it is, is not kept. xterm has 4
                // and 21 alone, and most other terminals have all.
                [4 | 21] | [4, 1..=5] => screen.attrs.set_underline(true),
                [5 | 6] => screen.attrs.set_blink(true),
                [7] => screen.attrs.set_inverse(true),
                [8] => screen.attrs.set_conceal(true),
                [9] => screen.attrs.set_strikethrough(true),
                [22] => screen.attrs.set_normal_intensity(),
                [23] => screen.attrs.set_italic(false),
                [24] | [4, 0] => screen.attrs.set_underline(false),
                [25] => screen.attrs.set_blink(false),
                [27] => screen.attrs.set_inverse(false),
                [28] => screen.attrs.set_conceal(false),
                [29] => screen.attrs.set_strikethrough(false),
                [n] if (30..=37).contains(n) => {
                    screen.attrs.fgcolor = super::Color::Idx(to_u8!(*n) - 30);
                }
                [38, 2, r, g, b] => {
                    screen.attrs.fgcolor = super::Color::Rgb(to_u8!(*r), to_u8!(*g), to_u8!(*b));
                }
                [38, 5, i] => {
                    screen.attrs.fgcolor = super::Color::Idx(to_u8!(*i));
                }
                [38] => match iter.next() {
                    Some([2]) => {
                        let r = next_param_u8!();
                        let g = next_param_u8!();
                        let b = next_param_u8!();
                        screen.attrs.fgcolor = super::Color::Rgb(r, g, b);
                    }
                    Some([5]) => {
                        screen.attrs.fgcolor = super::Color::Idx(next_param_u8!());
                    }
                    _ => {
                        unhandled(self);
                        return;
                    }
                },
                [39] => {
                    screen.attrs.fgcolor = super::Color::Default;
                }
                [n] if (40..=47).contains(n) => {
                    screen.attrs.bgcolor = super::Color::Idx(to_u8!(*n) - 40);
                }
                [48, 2, r, g, b] => {
                    screen.attrs.bgcolor = super::Color::Rgb(to_u8!(*r), to_u8!(*g), to_u8!(*b));
                }
                [48, 5, i] => {
                    screen.attrs.bgcolor = super::Color::Idx(to_u8!(*i));
                }
                [48] => match iter.next() {
                    Some([2]) => {
                        let r = next_param_u8!();
                        let g = next_param_u8!();
                        let b = next_param_u8!();
                        screen.attrs.bgcolor = super::Color::Rgb(r, g, b);
                    }
                    Some([5]) => {
                        screen.attrs.bgcolor = super::Color::Idx(next_param_u8!());
                    }
                    _ => {
                        unhandled(self);
                        return;
                    }
                },
                [49] => {
                    screen.attrs.bgcolor = super::Color::Default;
                }
                [n] if (90..=97).contains(n) => {
                    screen.attrs.fgcolor = super::Color::Idx(to_u8!(*n) - 82);
                }
                [n] if (100..=107).contains(n) => {
                    screen.attrs.bgcolor = super::Color::Idx(to_u8!(*n) - 92);
                }
                // These end what nothing here begins: another font (11 to 19),
                // letters as wide as they are (26), a frame (51, 52), a line
                // above (53), a colour of the underline (58), lines beside an
                // ideogram (60 to 64), raised or lowered text (73, 74).
                [10 | 50 | 54 | 55 | 59 | 65 | 75] => {}
                _ => unhandled(self),
            }
        }
    }

    // CSI ! p
    pub fn decstr(&mut self) {
        let screen = &mut self.screen;
        for mode in [
            MODE_INSERT,
            MODE_APPLICATION_CURSOR,
            MODE_HIDE_CURSOR,
            MODE_NO_LINE_WRAP,
        ] {
            screen.clear_mode(mode);
        }
        screen.attrs = super::attrs::Attrs::default();
        screen.grid_mut().soft_reset();
    }

    // CSI r
    pub fn decstbm(&mut self, (top, bottom): (u16, u16)) {
        self.screen
            .grid_mut()
            .set_scroll_region(top - 1, bottom - 1);
    }
}

fn u16_to_u8(i: u16) -> Option<u8> {
    if i > u16::from(u8::MAX) {
        None
    } else {
        // safe because we just ensured that the value fits in a u8
        Some(i.try_into().unwrap())
    }
}
