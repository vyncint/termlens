//! The picture a stillness wait last looked at, kept so the reader can
//! compare the live one with it as output arrives (#899).
//!
//! `wait_stable` judged stillness from its own snapshots alone, so a
//! picture that changed and changed back between two of them read as
//! still. A snapshot converts every cell, far too costly to take at every
//! read, and so is reading the grid a cell at a time: vt100 finds each
//! cell's row by walking its scrollback. What it reads fast is a whole
//! row at a time, in its own rendering of the row. So the copy holds every
//! row of the grid and of the shadow in that rendering, and comparing
//! renders the live rows again, stopping at the first that differs. A row
//! renders from its cells alone (wrapping is left out), so a picture that
//! has not changed never compares different, and on a grid that holds
//! still the comparison costs about what keeping it did.
//!
//! That is still a sizeable part of a snapshot on a large grid, so the
//! reader compares the whole picture only now and then (`WATCH_SPACING`
//! in `terminal.rs`). At every read it compares the size, the cursor and
//! a few rows kept cell by cell: the cursor's row, where an application
//! that animates usually draws, and the last rows a change was found in.
//!
//! A look that found the picture still copies every row as well, since
//! whole comparisons will follow. One that found it changing keeps only
//! what the cheap comparison reads, and every row is rendered for the copy
//! at the first whole comparison after it, if the cheap one has found
//! nothing by then: output that changes at every read, a paint, is found
//! changed by the cheap one first, and rendering the whole grid at each
//! look for nothing slowed a settle through the largest paint by a fifth.
//! A change the cheap comparison cannot see, made before that first whole
//! one, becomes part of the copy: a look finds it if it stays, as it
//! would have, and one undone before then is missed, as one undone
//! between any two whole comparisons is.
//!
//! It reads what `Screen::same_picture` compares: the cells of the grid
//! on display (text, width and style; the second column of a wide
//! character goes with its first), the shadow's cells, whose three
//! carriers are blink, conceal and strikethrough, the cursor, whose
//! position counts only while it is shown, and the size.

use ::vt100::{Cell, Screen};

use crate::screen::same_cursor;

/// How many rows a change was found in are watched at every read.
pub(super) const HOT_ROWS: usize = 4;

/// Where the picture on display was found to differ from the kept one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    /// In this row of the grid or the shadow.
    Row(u16),
    /// In the size or the cursor.
    Frame,
}

/// A copy of the picture on display, as vt100 and the shadow hold it.
pub(super) struct Picture {
    /// `(rows, cols)`.
    size: (u16, u16),
    /// `(row, col, visible)`, as a snapshot reports it.
    cursor: (u16, u16, bool),
    /// Each row of the grid, then of the shadow, as [`rendered`] renders it:
    /// `None` until the first whole comparison renders them.
    whole: Option<(Vec<String>, Vec<String>)>,
    /// Rows of the grid kept cell by cell, to compare at every read.
    rows: Vec<(u16, Vec<Option<Cell>>)>,
}

/// Every row of `screen` in vt100's rendering, each from its own cells
/// only: a width past the last column leaves out the wrap carried from the
/// row above, which is no part of the picture.
fn rendered(screen: &Screen) -> impl Iterator<Item = String> + '_ {
    screen.rows_formatted(0, u16::MAX)
}

/// Row `row` of `screen`, cell by cell.
fn row_cells(screen: &Screen, row: u16, cols: u16) -> Vec<Option<Cell>> {
    (0..cols)
        .map(|col| screen.cell(row, col).cloned())
        .collect()
}

/// Whether row `row` of `screen` differs from `kept`. The second column of
/// a wide character is skipped, as a snapshot reads it with the first.
fn row_differs(screen: &Screen, row: u16, kept: &[Option<Cell>]) -> bool {
    let mut after_wide = false;
    for (col, kept) in (0..).zip(kept) {
        let live = screen.cell(row, col);
        if std::mem::take(&mut after_wide) {
            continue;
        }
        if live != kept.as_ref() {
            return true;
        }
        after_wide = live.is_some_and(Cell::is_wide);
    }
    false
}

/// The first row that `screen` renders other than `kept`.
fn first_different(screen: &Screen, kept: &[String]) -> Option<u16> {
    let row = rendered(screen)
        .zip(kept)
        .position(|(live, kept)| live != *kept)?;
    Some(u16::try_from(row).unwrap_or(u16::MAX))
}

impl Picture {
    /// Copy the size, the cursor and the cursor's row of the picture on
    /// display, with `watched` rows, in-range ones, kept cell by cell
    /// besides the cursor's. Every row too, given the `shadow`; without
    /// it, every row is copied by the first whole [`differs`](Self::differs).
    pub(super) fn keep(
        primary: &Screen,
        shadow: Option<&Screen>,
        size: (u16, u16),
        cursor: (u16, u16, bool),
        watched: &[u16],
    ) -> Self {
        let (rows, cols) = size;
        let mut kept: Vec<u16> = Vec::with_capacity(watched.len() + 1);
        for &row in std::iter::once(&cursor.0).chain(watched) {
            if row < rows && !kept.contains(&row) {
                kept.push(row);
            }
        }
        Self {
            size,
            cursor,
            whole: shadow.map(|shadow| (rendered(primary).collect(), rendered(shadow).collect())),
            rows: kept
                .into_iter()
                .map(|row| (row, row_cells(primary, row, cols)))
                .collect(),
        }
    }

    /// Where the picture on display differs from this one, if it does:
    /// the size, the cursor and the rows kept cell by cell, and with
    /// `whole` every row, up to the first that differs. The first `whole`
    /// that finds none of those different copies every row instead, and
    /// finds no difference.
    pub(super) fn differs(
        &mut self,
        primary: &Screen,
        shadow: &Screen,
        size: (u16, u16),
        cursor: (u16, u16, bool),
        whole: bool,
    ) -> Option<Change> {
        if size != self.size || !same_cursor(cursor, self.cursor) {
            return Some(Change::Frame);
        }
        if let Some((row, _)) = self
            .rows
            .iter()
            .find(|(row, cells)| row_differs(primary, *row, cells))
        {
            return Some(Change::Row(*row));
        }
        if !whole {
            return None;
        }
        let Some((kept_primary, kept_shadow)) = &self.whole else {
            self.whole = Some((rendered(primary).collect(), rendered(shadow).collect()));
            return None;
        };
        first_different(primary, kept_primary)
            .or_else(|| first_different(shadow, kept_shadow))
            .map(Change::Row)
    }
}

#[cfg(test)]
mod tests {
    use crate::emu::{Emulator, Vt100Emulator};

    fn feed(emu: &mut Vt100Emulator, bytes: &[u8]) {
        let mut offset = 0;
        while offset < bytes.len() {
            offset += emu.process(&bytes[offset..]).consumed;
        }
    }

    fn emu_with(bytes: &[u8]) -> Vt100Emulator {
        let mut emu = Vt100Emulator::new(4, 12, 0, 0, false);
        feed(&mut emu, bytes);
        emu
    }

    /// Keep a copy of every row, as a look that found the picture still
    /// does.
    fn keep(emu: &mut Vt100Emulator) {
        emu.keep_picture(true);
    }

    /// A look that found the picture changing copies the cheap
    /// comparison's part of it, and every row only at the first whole
    /// comparison: a change outside the cursor's row made before then is
    /// part of the copy, found once it is undone.
    #[test]
    fn every_row_is_copied_at_the_first_whole_comparison() {
        let mut emu = emu_with(b"\x1b[?25l\x1b[Hone\x1b[3;1Hthree\x1b[3;1H");
        emu.keep_picture(false);
        feed(&mut emu, b"\x1b[HONE\x1b[3;1H");
        assert!(!emu.picture_changed(true), "copied with the change");
        assert!(!emu.picture_changed(true), "the copy holds it");
        feed(&mut emu, b"\x1b[Hone\x1b[3;1H");
        assert!(emu.picture_changed(true), "undone, against the copy");

        // A change the cheap comparison finds is found at the first whole
        // one too, before any row is copied.
        let mut emu = emu_with(b"\x1b[?25l\x1b[Hone\x1b[3;1Hthree\x1b[3;1H");
        emu.keep_picture(false);
        feed(&mut emu, b"\x1b[3;1HTHREE\x1b[3;1H");
        assert!(emu.picture_changed(true), "the cursor's row");
    }

    #[test]
    fn with_no_copy_kept_nothing_has_changed() {
        let mut emu = emu_with(b"one");
        assert!(!emu.picture_changed(true));
        keep(&mut emu);
        feed(&mut emu, b" two");
        assert!(emu.picture_changed(true));
        emu.forget_picture();
        assert!(!emu.picture_changed(true));
    }

    #[test]
    fn an_identical_repaint_is_no_change_and_a_change_shows_until_undone() {
        let mut emu = emu_with(b"\x1b[Hhello \xe4\xb8\xad");
        keep(&mut emu);
        feed(&mut emu, b"\x1b[Hhello \xe4\xb8\xad");
        assert!(!emu.picture_changed(true), "the same text over itself");
        feed(&mut emu, b"\x1b[HJello \xe4\xb8\xad");
        assert!(emu.picture_changed(true), "another character");
        feed(&mut emu, b"\x1b[Hhello \xe4\xb8\xad");
        assert!(!emu.picture_changed(true), "back as it was");
    }

    #[test]
    fn a_style_or_a_carrier_alone_is_a_change() {
        for change in [
            "\x1b[H\x1b[31mX\x1b[m",
            "\x1b[H\x1b[1mX\x1b[m",
            "\x1b[H\x1b[5mX\x1b[m",
            "\x1b[H\x1b[8mX\x1b[m",
            "\x1b[H\x1b[9mX\x1b[m",
            "\x1b[2;1H\x1b[44m\x1b[K\x1b[m",
        ] {
            let mut emu = emu_with(b"\x1b[HX\x1b[2;1H");
            keep(&mut emu);
            feed(&mut emu, change.as_bytes());
            assert!(emu.picture_changed(true), "{change:?}");
        }
    }

    #[test]
    fn the_cursor_counts_only_while_it_is_shown() {
        let mut emu = emu_with(b"\x1b[?25lx");
        keep(&mut emu);
        feed(&mut emu, b"\x1b[3;5H");
        assert!(!emu.picture_changed(true), "a hidden cursor moved");
        feed(&mut emu, b"\x1b[?25h");
        assert!(emu.picture_changed(true), "the cursor shown");
        keep(&mut emu);
        feed(&mut emu, b"\x1b[3;6H");
        assert!(emu.picture_changed(true), "a shown cursor moved");
    }

    /// The cheap comparison sees the cursor's row, and a row the whole one
    /// found a change in from then on, and nothing else.
    #[test]
    fn the_cheap_comparison_watches_the_cursor_row_and_learns_others() {
        let mut emu = emu_with(b"\x1b[?25l\x1b[Hone\x1b[3;1Hthree\x1b[3;1H");
        keep(&mut emu);
        feed(&mut emu, b"\x1b[3;1HTHREE\x1b[3;1H");
        assert!(emu.picture_changed(false), "the cursor's row");

        let mut emu = emu_with(b"\x1b[?25l\x1b[Hone\x1b[3;1Hthree\x1b[3;1H");
        keep(&mut emu);
        feed(&mut emu, b"\x1b[HONE\x1b[3;1H");
        assert!(
            !emu.picture_changed(false),
            "another row is not watched yet"
        );
        assert!(emu.picture_changed(true), "the whole picture");
        keep(&mut emu);
        feed(&mut emu, b"\x1b[Hone\x1b[3;1H");
        assert!(emu.picture_changed(false), "the row found is watched now");
        emu.forget_picture();
        keep(&mut emu);
        feed(&mut emu, b"\x1b[HONE\x1b[3;1H");
        assert!(!emu.picture_changed(false), "forgotten with the copy");
    }

    #[test]
    fn a_new_size_is_a_change() {
        let mut emu = emu_with(b"x");
        keep(&mut emu);
        emu.set_size(5, 12);
        assert!(emu.picture_changed(true));
    }

    /// The copy reads what a snapshot's `same_picture` reads, no more and
    /// no less: on random streams, the whole comparison finds a change
    /// exactly when the two snapshots are not the same picture, and the
    /// cheap one never finds one they do not show.
    #[test]
    fn a_change_is_found_exactly_when_the_snapshots_differ() {
        const PIECES: &[&str] = &[
            "a",
            "b",
            " ",
            "\u{4e2d}",
            "e\u{301}",
            "\x1b[H",
            "\x1b[2;3H",
            "\x1b[4;12H",
            "\x1b[1;11H",
            "\x1b[2;2H",
            "\x1b[C",
            "\r\n",
            "\x08",
            "\x1b[31m",
            "\x1b[1m",
            "\x1b[5m",
            "\x1b[8m",
            "\x1b[9m",
            "\x1b[7m",
            "\x1b[m",
            "\x1b[44m",
            "\x1b[K",
            "\x1b[2J",
            "\x1b[X",
            "\x1b[@",
            "\x1b[P",
            "\x1b[L",
            "\x1b[M",
            "\x1b[S",
            "\x1b[?25l",
            "\x1b[?25h",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[?7l",
            "\x1b[?7h",
            "\x07",
        ];
        let mut seed: u64 = 0x5851_f42d_4c95_7f2d;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % below as u64).unwrap()
        };
        let mut stream =
            |len: usize| -> String { (0..len).map(|_| PIECES[next(PIECES.len())]).collect() };
        // Several looks on one emulator, so that rows found changing are
        // watched by the copies kept after.
        let (mut changed, mut cheap) = (0, 0);
        for _ in 0..500 {
            let mut emu = Vt100Emulator::new(4, 12, 20, 0, false);
            feed(&mut emu, stream(8).as_bytes());
            for _ in 0..4 {
                let before = emu.snapshot();
                keep(&mut emu);
                let more = stream(3);
                feed(&mut emu, more.as_bytes());
                let after = emu.snapshot();
                let same = after.same_picture(&before);
                assert!(
                    !(same && emu.picture_changed(false)),
                    "the cheap comparison found a change after {more:?}:\n{after}"
                );
                cheap += usize::from(emu.picture_changed(false));
                assert_eq!(
                    emu.picture_changed(true),
                    !same,
                    "after {more:?}:\n{before}\n{after}"
                );
                changed += usize::from(!same);
            }
        }
        // Both answers, many times over, and the cheap comparison finding
        // much but not all of what changed.
        assert!((100..1900).contains(&changed), "{changed} of 2000 changed");
        assert!(
            cheap > changed / 3 && cheap < changed,
            "{cheap} of {changed} found cheaply"
        );
    }
}
