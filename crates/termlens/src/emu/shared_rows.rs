//! Tests that a snapshot shares every row with the last one but those that
//! were written to in between (#1006).
//!
//! That a shared row is what the grid holds is checked at every snapshot that
//! a unit test takes, here and elsewhere (`shown` in `vt100.rs`).

use std::sync::Arc;

use super::{Emulator, Vt100Emulator};
use crate::screen::Screen;
use crate::vt::upstream::Numbers;

fn feed(emu: &mut Vt100Emulator, bytes: &[u8]) {
    let mut offset = 0;
    while offset < bytes.len() {
        offset += emu.process(&bytes[offset..]).consumed;
    }
}

/// The rows of `new`, from 0, that `old` does not have: those that were read
/// from the emulator again.
fn read_again(old: &Screen, new: &Screen) -> Vec<usize> {
    let old = old.shared_rows();
    (0..)
        .zip(new.shared_rows())
        .filter(|(_, row)| !old.iter().any(|kept| Arc::ptr_eq(kept, row)))
        .map(|(at, _)| at)
        .collect()
}

#[test]
fn only_the_rows_that_were_written_to_are_read_again() {
    let all: &[usize] = &[0, 1, 2, 3, 4, 5];
    let cases: &[(&str, &[usize])] = &[
        // Nothing of this is in a cell.
        ("\x1b[H\x1b[31m\x1b[?25l\x1b[5 q\x1b]2;title\x07\x07", &[]),
        ("\x1b[3Hx\x1b[5Hy", &[2, 4]),
        ("\x1b[3Ha line that wraps", &[2, 3]),
        // Rows that move are the same rows.
        ("\x1b[6H\n", &[5]),
        ("\x1b[H\x1bM", &[0]),
        ("\x1b[2;4r\x1b[4H\n", &[3]),
        ("\x1b[2S", &[4, 5]),
        ("\x1b[2T", &[0, 1]),
        ("\x1b[3H\x1b[L", &[2]),
        ("\x1b[3H\x1b[M", &[5]),
        ("\x1b[3H\x1b[K", &[2]),
        ("\x1b[3H\x1b[@", &[2]),
        ("\x1b[3H\x1b[P", &[2]),
        ("\x1b[3H\x1b[X", &[2]),
        ("\x1b[3;2H\x1b[J", &[2, 3, 4, 5]),
        ("\x1b[3;2H\x1b[1J", &[0, 1, 2]),
        ("\x1b[2J", all),
        ("\x1b[?1049h", all),
        ("\x1b[?1049hvim\x1b[?1049l", &[]),
        ("\x1b[?1047hvim\x1b[?1047l", &[]),
        ("\x1b[s\x1b[2;5H\x1b[u", &[]),
        ("\x1bc", all),
    ];
    for &(bytes, expected) in cases {
        let mut emu = Vt100Emulator::new(6, 12, 0, 0, false);
        feed(&mut emu, b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
        let old = emu.snapshot();
        let text = old.to_string();
        feed(&mut emu, bytes.as_bytes());
        assert_eq!(read_again(&old, &emu.snapshot()), expected, "{bytes:?}");
        assert_eq!(old.to_string(), text, "{bytes:?} changed an old screen");
    }
}

#[test]
fn a_resize_reads_the_rows_it_changes() {
    let mut emu = Vt100Emulator::new(4, 12, 0, 0, false);
    feed(&mut emu, b"one\r\ntwo\r\nthree\r\nfour");
    for (rows, cols, expected) in [
        (6, 12, &[4, 5][..]),
        (3, 12, &[]),
        (3, 13, &[0, 1, 2]),
        (3, 4, &[0, 1, 2]),
        (3, 4, &[]),
    ] {
        let old = emu.snapshot();
        emu.set_size(rows, cols);
        assert_eq!(read_again(&old, &emu.snapshot()), expected, "{cols}x{rows}");
    }
}

/// The history has a text of its own, and would hold what a snapshot made of
/// a row for as long as it holds the row.
#[test]
fn a_row_that_scrolls_off_does_not_keep_what_was_read_from_it() {
    for full_row in [false, true] {
        let mut emu = Vt100Emulator::new(3, 12, 100, 100, false);
        let first = if full_row { "one of twelve" } else { "one" };
        feed(
            &mut emu,
            format!("{first}\x1b[2;1Htwo\x1b[3;1Hthree").as_bytes(),
        );
        let row = Arc::clone(&emu.snapshot().shared_rows()[0]);
        assert_eq!(Arc::strong_count(&row), 2, "the grid's and this one");
        feed(&mut emu, b"\r\nfour");
        assert_eq!(emu.snapshot().history_text().len(), 1);
        assert_eq!(Arc::strong_count(&row), 1, "full row: {full_row}");
    }
}

/// Whatever is written, with a look after each piece of it: `shown` compares
/// every one with the grid, and the last is what it is without them.
#[test]
fn a_look_after_every_piece_shows_what_the_grid_holds() {
    for stream in 0..300 {
        let mut numbers = Numbers(stream);
        let (rows, cols) = numbers.size();
        let new = || Vt100Emulator::new(rows, cols, 50, 50, stream % 2 == 0);
        let (mut looked_at, mut not) = (new(), new());
        for _ in 0..25 {
            if numbers.below(8) == 0 {
                let (rows, cols) = numbers.size();
                looked_at.set_size(rows, cols);
                not.set_size(rows, cols);
            } else {
                let piece = numbers.piece();
                feed(&mut looked_at, &piece);
                feed(&mut not, &piece);
            }
            looked_at.snapshot();
        }
        assert_eq!(looked_at.snapshot(), not.snapshot(), "stream {stream}");
    }
}
