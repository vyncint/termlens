//! The picture a stillness wait last looked at, kept so the reader can
//! compare the live one with it as output arrives (#899).
//!
//! `wait_stable` judged stillness from its own snapshots alone, so a
//! picture that changed and changed back between two of them read as
//! still. A snapshot converts every row that was written to, too costly to
//! take at every read. So the copy holds the emulator's own cells, row by
//! row, and the comparison reads the live rows beside it, stopping at the
//! first that differs. Wrapping is left out, so a picture that has not
//! changed never compares different.
//!
//! A row that nothing was written to since a snapshot read it is neither
//! copied nor compared again. That helps nothing where an application draws
//! all of a large grid again and again, and a comparison is a sizeable part
//! of a snapshot. So where output follows output the reader compares the
//! whole picture only now and then (`WATCH_SPACING` in `terminal.rs`). At the
//! end of every read it compares the size, the cursor and a few rows: the
//! cursor's row, where an application that animates usually draws, and the
//! last rows a change was found in.
//!
//! It reads what `Screen::same_picture` compares: the cells of the grid
//! on display (text, width and style; the second column of a wide
//! character goes with its first), the cursor, whose position counts only
//! while it is shown, and the size.

use std::sync::Arc;

use crate::screen::same_cursor;
use crate::vt::{Cell, Row, Screen};

/// How many rows a change was found in are watched at every read.
pub(super) const HOT_ROWS: usize = 4;

/// Where the picture on display was found to differ from the kept one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    /// In this row of the grid.
    Row(u16),
    /// In the size or the cursor.
    Frame,
}

/// A copy of the picture on display.
pub(super) struct Picture {
    /// `(rows, cols)`.
    size: (u16, u16),
    /// `(row, col, visible)`, as a snapshot reports it.
    cursor: (u16, u16, bool),
    /// The rows, from the top.
    rows: Vec<Kept>,
    /// The rows compared at every read.
    watched: Vec<u16>,
}

/// The copy of a row.
struct Kept {
    cells: Vec<Cell>,
    /// What a snapshot had made of the row, if one had.
    shown: Option<Arc<crate::screen::Row>>,
}

impl Kept {
    /// Whether nothing was written to `live` since this copy of it.
    fn is_untouched(&self, live: &Row) -> bool {
        let both = self.shown.as_ref().zip(live.last_shown());
        both.is_some_and(|(kept, live)| Arc::ptr_eq(kept, live))
    }

    fn differs(&self, live: &Row) -> bool {
        !self.is_untouched(live) && row_differs(live.cells(), &self.cells)
    }
}

/// Whether two states of a row differ. The second column of a wide
/// character is skipped, as a snapshot reads it with the first.
fn row_differs(live: &[Cell], kept: &[Cell]) -> bool {
    live.len() != kept.len()
        || live.iter().zip(kept).any(|(live, kept)| {
            live != kept && !(live.is_wide_continuation() && kept.is_wide_continuation())
        })
}

impl Picture {
    /// Copy the picture on display, and watch the cursor's row and those of
    /// `watched` that are on the screen. `last` is the copy before this one,
    /// whose rows are taken over where nothing was written to them.
    pub(super) fn keep(
        screen: &Screen,
        size: (u16, u16),
        cursor: (u16, u16, bool),
        watched: &[u16],
        last: Option<Self>,
    ) -> Self {
        let mut rows_watched: Vec<u16> = Vec::with_capacity(watched.len() + 1);
        for &row in std::iter::once(&cursor.0).chain(watched) {
            if row < size.0 && !rows_watched.contains(&row) {
                rows_watched.push(row);
            }
        }
        let mut last = last.into_iter().flat_map(|last| last.rows);
        let rows = screen.rows().map(|row| match last.next() {
            Some(kept) if kept.is_untouched(row) => kept,
            _ => Kept {
                cells: row.cells().to_vec(),
                shown: row.last_shown().cloned(),
            },
        });
        Self {
            size,
            cursor,
            rows: rows.collect(),
            watched: rows_watched,
        }
    }

    /// Where the picture on display differs from this one, if it does:
    /// the size, the cursor and the rows watched, and with `whole` every
    /// row, up to the first that differs.
    pub(super) fn differs(
        &self,
        screen: &Screen,
        size: (u16, u16),
        cursor: (u16, u16, bool),
        whole: bool,
    ) -> Option<Change> {
        if size != self.size || !same_cursor(cursor, self.cursor) {
            return Some(Change::Frame);
        }
        let differs = |row: u16| {
            let row = usize::from(row);
            match (screen.rows().nth(row), self.rows.get(row)) {
                (Some(live), Some(kept)) => kept.differs(live),
                _ => true,
            }
        };
        if let Some(&row) = self.watched.iter().find(|&&row| differs(row)) {
            return Some(Change::Row(row));
        }
        if !whole {
            return None;
        }
        let row = screen
            .rows()
            .zip(&self.rows)
            .position(|(live, kept)| kept.differs(live))?;
        Some(Change::Row(u16::try_from(row).unwrap_or(u16::MAX)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Picture, Screen};
    use crate::emu::unhandled::Unhandled;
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

    #[test]
    fn with_no_copy_kept_nothing_has_changed() {
        let mut emu = emu_with(b"one");
        assert!(!emu.picture_changed(true));
        emu.keep_picture();
        feed(&mut emu, b" two");
        assert!(emu.picture_changed(true));
        emu.forget_picture();
        assert!(!emu.picture_changed(true));
    }

    #[test]
    fn an_identical_repaint_is_no_change_and_a_change_shows_until_undone() {
        let mut emu = emu_with(b"\x1b[Hhello \xe4\xb8\xad");
        emu.keep_picture();
        feed(&mut emu, b"\x1b[Hhello \xe4\xb8\xad");
        assert!(!emu.picture_changed(true), "the same text over itself");
        feed(&mut emu, b"\x1b[HJello \xe4\xb8\xad");
        assert!(emu.picture_changed(true), "another character");
        feed(&mut emu, b"\x1b[Hhello \xe4\xb8\xad");
        assert!(!emu.picture_changed(true), "back as it was");
    }

    #[test]
    fn a_style_alone_is_a_change() {
        for change in [
            "\x1b[H\x1b[31mX\x1b[m",
            "\x1b[H\x1b[1mX\x1b[m",
            "\x1b[H\x1b[5mX\x1b[m",
            "\x1b[H\x1b[8mX\x1b[m",
            "\x1b[H\x1b[9mX\x1b[m",
            "\x1b[2;1H\x1b[44m\x1b[K\x1b[m",
        ] {
            let mut emu = emu_with(b"\x1b[HX\x1b[2;1H");
            emu.keep_picture();
            feed(&mut emu, change.as_bytes());
            assert!(emu.picture_changed(true), "{change:?}");
        }
    }

    #[test]
    fn the_cursor_counts_only_while_it_is_shown() {
        let mut emu = emu_with(b"\x1b[?25lx");
        emu.keep_picture();
        feed(&mut emu, b"\x1b[3;5H");
        assert!(!emu.picture_changed(true), "a hidden cursor moved");
        feed(&mut emu, b"\x1b[?25h");
        assert!(emu.picture_changed(true), "the cursor shown");
        emu.keep_picture();
        feed(&mut emu, b"\x1b[3;6H");
        assert!(emu.picture_changed(true), "a shown cursor moved");
    }

    /// The cheap comparison sees the cursor's row, and a row the whole one
    /// found a change in from then on, and nothing else.
    #[test]
    fn the_cheap_comparison_watches_the_cursor_row_and_learns_others() {
        let mut emu = emu_with(b"\x1b[?25l\x1b[Hone\x1b[3;1Hthree\x1b[3;1H");
        emu.keep_picture();
        feed(&mut emu, b"\x1b[3;1HTHREE\x1b[3;1H");
        assert!(emu.picture_changed(false), "the cursor's row");

        let mut emu = emu_with(b"\x1b[?25l\x1b[Hone\x1b[3;1Hthree\x1b[3;1H");
        emu.keep_picture();
        feed(&mut emu, b"\x1b[HONE\x1b[3;1H");
        assert!(
            !emu.picture_changed(false),
            "another row is not watched yet"
        );
        assert!(emu.picture_changed(true), "the whole picture");
        emu.keep_picture();
        feed(&mut emu, b"\x1b[Hone\x1b[3;1H");
        assert!(emu.picture_changed(false), "the row found is watched now");
        emu.forget_picture();
        emu.keep_picture();
        feed(&mut emu, b"\x1b[HONE\x1b[3;1H");
        assert!(!emu.picture_changed(false), "forgotten with the copy");
    }

    /// It sees every attribute there. It did not see strikethrough, blink
    /// and conceal, so on a large grid, where the whole picture is compared
    /// now and then, a wait settled on a word that began and ceased to
    /// blink (#943).
    #[test]
    fn the_cheap_comparison_sees_every_attribute() {
        for sgr in ["31", "44", "1", "3", "4", "7", "5", "8", "9"] {
            let styled = |row: u16| format!("\x1b[{row}H\x1b[{sgr}mword\x1b[m\x1b[3H");
            let plain = |row: u16| format!("\x1b[{row}Hword\x1b[3H");

            let mut emu = emu_with(format!("\x1b[?25l{}", plain(3)).as_bytes());
            emu.keep_picture();
            feed(&mut emu, styled(3).as_bytes());
            assert!(emu.picture_changed(false), "{sgr} on the cursor's row");
            feed(&mut emu, plain(3).as_bytes());
            assert!(!emu.picture_changed(false), "{sgr} gone from it");

            let mut emu = emu_with(format!("\x1b[?25l{}", plain(1)).as_bytes());
            emu.keep_picture();
            feed(&mut emu, b"\x1b[HWORD\x1b[3H");
            assert!(emu.picture_changed(true), "another word");
            feed(&mut emu, plain(1).as_bytes());
            emu.keep_picture();
            feed(&mut emu, styled(1).as_bytes());
            assert!(emu.picture_changed(false), "{sgr} on the row found before");
        }
    }

    /// So what a wait does beside an application costs what that draws,
    /// however large the grid is.
    #[test]
    fn a_row_that_nothing_was_written_to_is_neither_copied_nor_compared_again() {
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut parser =
            crate::vt::Parser::new_with_callbacks(size(3), size(8), 0, Unhandled::default());
        let keep = |screen: &Screen, last| {
            for row in screen.rows() {
                row.shown(|_| crate::screen::Row::new(Vec::new()));
            }
            Picture::keep(screen, (3, 8), (2, 0, true), &[], last)
        };
        let differs =
            |screen: &Screen, kept: &Picture| kept.differs(screen, (3, 8), (2, 0, true), true);

        parser.process(b"one\r\ntwo\r\nsix");
        let mut kept = keep(parser.screen(), None);
        // With this copy the first row differs, if it is looked at.
        kept.rows[0].cells.clear();
        assert_eq!(differs(parser.screen(), &kept), None);
        parser.process(b"\x1b[2Hten\x1b[2Htwo");
        assert_eq!(differs(parser.screen(), &kept), None, "back as it was");
        let kept = keep(parser.screen(), Some(kept));
        assert!(kept.rows[0].cells.is_empty(), "copied again");

        parser.process(b"\x1b[Hone");
        assert_eq!(differs(parser.screen(), &kept), Some(Change::Row(0)));
        let kept = keep(parser.screen(), Some(kept));
        assert_eq!(differs(parser.screen(), &kept), None);
    }

    #[test]
    fn a_new_size_is_a_change() {
        let mut emu = emu_with(b"x");
        emu.keep_picture();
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
            "\x1b[?1047h",
            "\x1b[?1047l",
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
                emu.keep_picture();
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
