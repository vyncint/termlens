//! How many synchronized-update frames a stretch of output completes, and
//! whether it ends the update that is open, read without feeding it to
//! anything (#900, #918).
//!
//! The reader keeps the newest frames in a ring (`FRAME_HISTORY` in
//! `terminal.rs`), and a frame the ring evicts before the read that
//! completed it ends is never seen by a wait, so its snapshot need not be
//! built. Knowing that takes the number of frames still ahead in the read,
//! which this counts: a scan over the bytes that mirrors the tracker's
//! parse states (`SeqTracker::transition` in `seq.rs`) byte for byte, so it
//! agrees with the tracker on where every escape sequence, string and
//! control sequence begins and ends.
//!
//! What it reads of a control sequence is less than the tracker reads, and
//! the count is a lower bound by construction. Only the spellings
//! applications write, `CSI ? 2026 h` and `CSI ? 2026 l` with nothing else
//! in them, are read as a Begin and an End. Any other control sequence
//! ending in `h` or `l` whose digits could spell 2026 (a mode list naming
//! it, a leading zero, a control between its digits) may begin or end an
//! update, and so may a soft reset; after one the update is not known to be
//! open, and only a plain Begin makes it so again. An End is counted only
//! while an update is known to be open, so a frame counted here is a frame
//! the tracker completes; a frame the tracker completes may go uncounted,
//! which costs a snapshot and nothing else.

use super::seq::PassingChar;

/// The tracker's parse states, with the same transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    EscIntermediate,
    Csi,
    Osc,
    Dcs,
    OscEsc,
    DcsEsc,
}

const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const BEL: u8 = 0x07;

/// The bytes between `CSI` and the final byte of the two forms read.
const PLAIN_2026: &[u8] = b"?2026";

/// The digits a parameter naming the mode holds, in order, whatever else
/// lies between them.
const DIGITS_2026: &[u8] = b"2026";

/// A lower bound on the DEC 2026 frames the tracker completes on `bytes`,
/// starting where processing stops at a frame end: in ground state, with
/// no update open.
pub(super) fn frame_ends_ahead(bytes: &[u8]) -> u64 {
    let mut scan = Scan::new(false);
    for &b in bytes {
        scan.step(b);
    }
    scan.ends
}

/// Whether the tracker ends the update that is open on `bytes`, with a frame
/// or without, starting where processing stops at a Begin: in ground state. A
/// `false` may be wrong, for the reasons above, and a `true` never is.
pub(super) fn update_ends_in(bytes: &[u8]) -> bool {
    let mut scan = Scan::new(true);
    for &b in bytes {
        scan.step(b);
        if !scan.open {
            // Ended for certain, or by something that may have.
            break;
        }
    }
    scan.ended
}

struct Scan {
    state: State,
    /// An update is known to be open: set by a plain Begin, and cleared by
    /// anything that may end one.
    open: bool,
    /// Inside a control sequence, how much of [`PLAIN_2026`] it has matched
    /// so far, or `None` once it is something else.
    plain: Option<usize>,
    /// How much of [`DIGITS_2026`] its digits have spelled so far, in
    /// order: all of it unless no parameter of it can be 2026.
    digits: usize,
    /// It has a `!`, so it may be a soft reset (`DECSTR`).
    bang: bool,
    /// The character arriving inside the escape that is open.
    passing: PassingChar,
    /// How many updates a plain End has ended.
    ends: u64,
    /// One known to be open has ended for certain: with a plain End, or
    /// without a frame, by a hard reset.
    ended: bool,
}

impl Scan {
    fn new(open: bool) -> Self {
        Self {
            state: State::Ground,
            open,
            plain: None,
            digits: 0,
            bang: false,
            passing: PassingChar::default(),
            ends: 0,
            ended: false,
        }
    }

    fn step(&mut self, b: u8) {
        self.state = match self.state {
            State::Ground => {
                if b == ESC {
                    State::Esc
                } else {
                    State::Ground
                }
            }
            State::Esc => self.escape(b),
            State::EscIntermediate => match b {
                0x20..=0x2f => State::EscIntermediate,
                ESC => State::Esc,
                CAN | SUB => State::Ground,
                0x30..=0x7e => State::Ground,
                0x80..=0xff if self.passing.ends_escape(b) => State::Ground,
                _ => State::EscIntermediate,
            },
            State::Csi => match b {
                0x40..=0x7e => {
                    self.csi_final(b);
                    State::Ground
                }
                ESC => State::Esc,
                CAN | SUB => State::Ground,
                0x80..=0xff if self.passing.ends_escape(b) => State::Ground,
                // Executed or ignored in passing by the tracker, and not
                // part of either plain form.
                0x00..=0x1f | 0x7f..=0xff => {
                    self.plain = None;
                    State::Csi
                }
                _ => {
                    self.plain = self
                        .plain
                        .filter(|&n| PLAIN_2026.get(n) == Some(&b))
                        .map(|n| n + 1);
                    if DIGITS_2026.get(self.digits) == Some(&b) {
                        self.digits += 1;
                    }
                    self.bang |= b == b'!';
                    State::Csi
                }
            },
            State::Osc => match b {
                BEL | CAN | SUB => State::Ground,
                ESC => State::OscEsc,
                _ => State::Osc,
            },
            State::Dcs => match b {
                ESC => State::DcsEsc,
                CAN | SUB => State::Ground,
                _ => State::Dcs,
            },
            // The tracker reads `ESC \` as the string terminator, stays on
            // another `ESC`, and otherwise reads the byte as it would after
            // any `ESC`.
            State::OscEsc | State::DcsEsc => match b {
                b'\\' => State::Ground,
                ESC => self.state,
                _ => self.escape(b),
            },
        };
    }

    /// The byte after an `ESC`.
    fn escape(&mut self, b: u8) -> State {
        match b {
            b'[' => {
                self.plain = Some(0);
                self.digits = 0;
                self.bang = false;
                State::Csi
            }
            b']' => State::Osc,
            b'P' | b'X' | b'^' | b'_' => State::Dcs,
            0x20..=0x2f => State::EscIntermediate,
            ESC => State::Esc,
            CAN | SUB => State::Ground,
            0x80..=0xff if self.passing.ends_escape(b) => State::Ground,
            0x00..=0x1f | 0x7f..=0xff => State::Esc,
            // RIS ends any open update without a frame.
            b'c' => {
                self.ended |= self.open;
                self.open = false;
                State::Ground
            }
            _ => State::Ground,
        }
    }

    fn csi_final(&mut self, b: u8) {
        let plain = self.plain == Some(PLAIN_2026.len());
        match b {
            b'h' if plain => self.open = true,
            b'l' if plain => {
                if self.open {
                    self.ends += 1;
                    self.ended = true;
                }
                self.open = false;
            }
            // Another set or reset that may name 2026, or a soft reset, may
            // begin or end one: what is open is no longer known.
            b'h' | b'l' if self.digits == DIGITS_2026.len() => self.open = false,
            b'p' if self.bang => self.open = false,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_ends_ahead, update_ends_in};
    use crate::emu::{Emulator, Stop, Vt100Emulator};

    /// The frame ends the emulator reports on `stream`, each with the
    /// offset processing stopped at.
    fn frame_ends(stream: &[u8]) -> Vec<usize> {
        let mut emu = Vt100Emulator::new(6, 20, 0, 0, false);
        let mut ends = Vec::new();
        let mut offset = 0;
        while offset < stream.len() {
            let processed = emu.process(&stream[offset..]);
            offset += processed.consumed;
            if matches!(processed.stop, Some(Stop::FrameComplete(_))) {
                ends.push(offset);
            }
        }
        ends
    }

    /// Where the emulator has read a Begin on `stream`, each with whether it
    /// goes on to end that update, with a frame or without.
    fn updates(stream: &[u8]) -> Vec<(usize, bool)> {
        let mut emu = Vt100Emulator::new(6, 20, 0, 0, false);
        let mut updates: Vec<(usize, bool)> = Vec::new();
        for (at, &b) in stream.iter().enumerate() {
            emu.process(&[b]);
            if emu.updates_begun() > updates.len() as u64 {
                updates.push((at + 1, false));
            }
            if let (false, Some((_, ended))) = (emu.in_sync_update(), updates.last_mut()) {
                *ended = true;
            }
        }
        updates
    }

    /// The update open at a Begin: whether the rest of the read ends it. A
    /// hard reset does too. Not claimed there, 40,000 updates each ended by
    /// one took a stillness wait 20 s on 300x100, a snapshot for each, where
    /// they had taken 2.4 (#918).
    #[test]
    fn the_end_of_the_open_update_is_seen_ahead() {
        for (rest, ends) in [
            ("frame\x1b[?2026l", true),
            ("frame\x1b[2J\x1b[?25h\x1b[?2026lmore", true),
            ("\x1b[?2026h\x1b[?2026l", true),
            ("x\x1bcmore", true),
            ("\x1b]0;title\x1bcmore", true),
            ("frame", false),
            ("frame\x1b[?2026", false),
            ("frame\x1b", false),
            ("frame\x1b]0;c", false),
            ("frame\x1b[c\x1b[!p", false),
        ] {
            let stream = format!("\x1b[?2026h{rest}");
            assert_eq!(updates(stream.as_bytes()), [(8, ends)], "{rest:?}");
            assert_eq!(update_ends_in(rest.as_bytes()), ends, "{rest:?}");
        }
        // Ended in a spelling it does not read, which it does not claim,
        // whatever ends the updates after it.
        for rest in [
            "x\x1b[?2026;25l\x1b[?2026hy\x1b[?2026l",
            "x\x1b[?2026;25l\x1b[?2026hy\x1bc",
        ] {
            let stream = format!("\x1b[?2026h{rest}");
            assert_eq!(updates(stream.as_bytes())[0], (8, true), "{rest:?}");
            assert!(!update_ends_in(rest.as_bytes()), "{rest:?}");
        }
    }

    #[test]
    fn the_plain_forms_are_counted_exactly() {
        let frame = "\x1b[?2026h\x1b[H\x1b[2J\x1b[1;31mframe\x1b[0m\x1b[?25l\x1b[2;1Hx\x1b[?2026l";
        let stream = frame.repeat(40);
        assert_eq!(frame_ends_ahead(stream.as_bytes()), 40);
        assert_eq!(frame_ends(stream.as_bytes()).len(), 40);
        // From a frame end, the frames after it.
        let ends = frame_ends(stream.as_bytes());
        for (done, &at) in ends.iter().enumerate() {
            assert_eq!(frame_ends_ahead(&stream.as_bytes()[at..]), 39 - done as u64);
        }
    }

    #[test]
    fn an_end_with_no_update_open_or_after_a_reset_is_not_counted() {
        // A defensive reset string, an End after RIS, and RIS with a
        // control inside the escape, which the tracker still reads as RIS.
        for stream in [
            "\x1b[?2026l\x1b[?2026l",
            "\x1b[?2026hx\x1bc\x1b[?2026l",
            "\x1b[?2026hx\x1b\rc\x1b[?2026l",
            "\x1b[?2026hx\x1b]0;t\x1bc\x1b[?2026l",
        ] {
            assert_eq!(frame_ends(stream.as_bytes()).len(), 0, "{stream:?}");
            assert_eq!(frame_ends_ahead(stream.as_bytes()), 0, "{stream:?}");
        }
    }

    #[test]
    fn a_spelling_it_does_not_read_leaves_the_update_unknown() {
        // Each ends the update in another spelling, so the plain End after
        // it ends nothing; then a plain Begin and End count again.
        for spelling in [
            "\x1b[?2026;25l",
            "\x1b[?25;2026l",
            "\x1b[?02026l",
            "\x1b[?20\r26l",
            "\x1b[?2\x7f026l",
            "\x1b[?1049;2026l",
        ] {
            let stream = format!("\x1b[?2026hx{spelling}\x1b[?2026l\x1b[?2026hy\x1b[?2026l");
            let truth = frame_ends(stream.as_bytes()).len() as u64;
            assert_eq!(truth, 2, "{spelling:?}");
            assert_eq!(frame_ends_ahead(stream.as_bytes()), 1, "{spelling:?}");
        }
    }

    #[test]
    fn a_plain_form_inside_a_string_is_text() {
        // An OSC body never holds an ESC; one written there ends the string
        // and starts the sequence, as in the tracker.
        let stream = "\x1b]0;\x1b[?2026h\x07x\x1b[?2026l\x1bP[?2026l\x1b\\";
        assert_eq!(frame_ends(stream.as_bytes()).len(), 1);
        assert_eq!(frame_ends_ahead(stream.as_bytes()), 1);
    }

    /// The bound holds on any stream: from every frame end, the frames
    /// counted ahead are never more than the frames the emulator goes on
    /// to complete; and from every Begin, an end is seen ahead only where
    /// the emulator goes on to end that update.
    #[test]
    fn the_count_never_exceeds_the_frames_completed() {
        const PIECES: &[&str] = &[
            "\x1b[?2026h",
            "\x1b[?2026l",
            "\x1b[?2026h",
            "\x1b[?2026l",
            "\x1b[!p",
            "\x1b[?2;0;2;6l",
            "\x1b[?2026;1049h",
            "\x1b[?1049;2026l",
            "\x1b[?2026;25l",
            "\x1b[?02026h",
            "\x1b[?2026:1l",
            "\x1b[?20\r26l",
            "\x1b[?2\x7f026h",
            "\x1b[?2026",
            "\x1b[?",
            "\x1b[",
            "\x1b",
            "\x1bc",
            "\x1b\rc",
            "\x1b\u{e9}c",
            "\x1b\u{2026}c",
            "\x1b(\u{2026}c",
            "\x1b\u{2026}[?2026h",
            "\x1b[?2026\u{2026}l",
            "\x1b[?2026\u{301}l",
            "\u{2026}",
            "\u{301}",
            "\x1b(",
            "\x1b(0",
            "\x1b#8",
            "\x1b]0;",
            "\x1bP",
            "\x1b_Ga=q;",
            "\x1b\\",
            "\x07",
            "\x18",
            "\x1a",
            "\r",
            "\x7f",
            "l",
            "h",
            "2026",
            "?",
            "\u{e9}",
            "\u{9b}?2026l",
            "frame",
            "\x1b[1;1H",
            "\x1b[?25l",
            "\x1b[c",
            "\x1b[6n",
        ];
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % below as u64).unwrap()
        };
        for _ in 0..3000 {
            let len = 1 + next(24);
            let stream: String = (0..len).map(|_| PIECES[next(PIECES.len())]).collect();
            let bytes = stream.as_bytes();
            let ends = frame_ends(bytes);
            assert!(
                frame_ends_ahead(bytes) <= ends.len() as u64,
                "{stream:?}: counted more frames than {}",
                ends.len()
            );
            for (at, ended) in updates(bytes) {
                assert!(
                    ended || !update_ends_in(&bytes[at..]),
                    "{stream:?}: the update begun by byte {at} never ends"
                );
            }
            for (done, &at) in ends.iter().enumerate() {
                let later = (ends.len() - done - 1) as u64;
                assert!(
                    frame_ends_ahead(&bytes[at..]) <= later,
                    "{stream:?} from byte {at}: counted more than the {later} frames after it"
                );
            }
        }
    }
}
