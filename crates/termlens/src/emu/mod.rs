//! Emulator abstraction.
//!
//! The public types ([`Screen`](crate::Screen) et al.) are termlens's own;
//! the VT emulator sits behind this small internal trait so the backend can
//! be swapped (e.g. for `wezterm-term` or `alacritty_terminal`) without any
//! public API change. There is one backend: the source of the crate `vt100`, in
//! [`crate::vt`].

mod colors;
mod lookahead;
mod picture;
mod seq;
#[cfg(test)]
mod shared_rows;
mod unhandled;
mod vt100;

#[cfg(feature = "decode")]
pub(crate) use self::seq::decode_base64;
#[cfg(test)]
pub(crate) use self::seq::KittyRefusal;
pub(crate) use self::seq::{KittyLoad, Query, TERMCAP_NAMES_MAX};
pub(crate) use self::vt100::Vt100Emulator;

use crate::screen::MouseMode;
use crate::Screen;

/// What one completed repaint cost, measured between the application's own
/// markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameSpan {
    pub(crate) duration: std::time::Duration,
    pub(crate) printable: u32,
}

/// Why the emulator stopped consuming mid-segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stop {
    /// A synchronized update ended (DEC 2026 ESU): the screen at this
    /// instant is a complete frame, and the span is what it cost.
    FrameComplete(FrameSpan),
    /// A synchronized update began (DEC 2026 BSU): until it ends a terminal
    /// goes on showing the screen as it is at this instant.
    UpdateBegun,
    /// The application asked the terminal a question; the screen state
    /// (cursor, size) is exactly as of the query.
    Query(Query),
}

/// Outcome of feeding one segment of PTY bytes into the emulator.
#[derive(Debug, Clone)]
pub(crate) struct Processed {
    /// How many input bytes were consumed (> 0 for non-empty input).
    pub(crate) consumed: usize,
    /// Set when consumption stopped before the end of the input.
    pub(crate) stop: Option<Stop>,
}

/// Input-affecting terminal modes the application has set — the emulator
/// knows them, and the input path uses them so sent bytes match what the
/// application configured the "terminal" to send.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InputModes {
    pub(crate) mouse: MouseMode,
    pub(crate) mouse_encoding: MouseEncoding,
    pub(crate) bracketed_paste: bool,
    pub(crate) application_cursor: bool,
    /// Focus reporting (mode 1004). Lives here rather than behind a new
    /// trait method: it is an input-affecting mode like the others, and the
    /// `Emulator` surface is deliberately the narrowest the terminal loop
    /// needs.
    pub(crate) focus_events: bool,
}

/// How the application asked for mouse coordinates to be encoded. The
/// legacy and UTF-8 schemes agree below column/row 95 and diverge past it,
/// so sending the wrong one of those fails only at a position boundary —
/// which is a miserable thing to debug from a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MouseEncoding {
    /// The original byte-valued form: `ESC [ M Cb Cx Cy`, unusable past
    /// coordinate 222.
    Legacy,
    /// SGR (mode 1006): `ESC [ < b ; col ; row M`, unbounded.
    Sgr,
    /// UTF-8 (mode 1005): like the legacy form, but coordinates above 95
    /// are encoded as two-byte UTF-8 rather than a bare byte.
    Utf8,
    /// urxvt (mode 1015): `ESC [ Cb ; col ; row M`, decimal and unbounded,
    /// with the legacy `+ 32` kept on the button and a release sent as
    /// button 3.
    Urxvt,
}

/// What a `DECRQM` request can be told about a mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModeState {
    /// The mode is implemented and currently set.
    Set,
    /// The mode is implemented and currently reset.
    Reset,
    /// The mode is one the terminal knows and never sets, as xterm
    /// answers for most of the ANSI modes it does not implement
    /// (`do_ansi_rqm`, misc.c 5408-5454).
    PermanentlyReset,
    /// The mode is one the terminal has set and cannot reset: autowrap,
    /// which the backend carries out whatever `CSI ? 7 l` says (#959).
    PermanentlySet,
    /// Not implemented, or implemented but not tracked precisely enough
    /// to answer honestly. Reported as "not recognized", never guessed:
    /// an application told a mode is reset when it may be set is worse
    /// off than one told nothing.
    NotRecognized,
}

impl ModeState {
    /// The `Ps` value of the `DECRPM` reply.
    pub(crate) fn report_value(self) -> u32 {
        match self {
            ModeState::Set => 1,
            ModeState::Reset => 2,
            ModeState::PermanentlySet => 3,
            ModeState::PermanentlyReset => 4,
            ModeState::NotRecognized => 0,
        }
    }
}

/// A VT emulator: consumes raw PTY bytes, maintains a screen grid.
pub(crate) trait Emulator: Send {
    /// Feed raw bytes from the PTY into the emulator. Stops early — with
    /// `consumed < bytes.len()` — when a synchronized update begins or ends
    /// or the application issues a query, so the caller can act on the exact
    /// screen state at that instant before feeding the rest.
    fn process(&mut self, bytes: &[u8]) -> Processed;

    /// Snapshot the current screen as an owned value.
    fn snapshot(&self) -> Screen;

    /// The cursor as a position report (`CSI 6 n`, `CSI ? 6 n`) gives it,
    /// as `(row, col)`, 0-based: where [`snapshot`] puts it, with the row
    /// counted from the top margin under origin mode, where a `CUP` counts
    /// from it too (#689).
    ///
    /// The query responder reads this rather than a snapshot, which it took
    /// once per query to answer with two numbers: an application that probes
    /// in a batch waited seconds for the replies on a large grid (#618).
    ///
    /// [`snapshot`]: Self::snapshot
    fn reported_position(&self) -> (u16, u16);

    /// The grid as `(rows, cols)`, for the same reason as
    /// [`reported_position`](Self::reported_position).
    fn size(&self) -> (u16, u16);

    /// True while the byte stream ends inside an unfinished escape sequence
    /// or an incomplete UTF-8 character — used by `wait_idle` to avoid
    /// declaring idleness mid-update.
    fn mid_sequence(&self) -> bool;

    /// The escape sequence the stream ends inside, printably (`ESC` as
    /// `^[`), or `None` outside one: what a wait that will not call a
    /// silent terminal idle names as the reason (#772).
    fn open_sequence(&self) -> Option<String>;

    /// The sequence the stream ends in, as `Screen::unsupported` lists it,
    /// if nothing carried it out, and nothing has come after it: an
    /// application that waits for an answer to it gets none (#993).
    fn ends_unheeded(&self) -> Option<&str> {
        None
    }

    /// True while the stream is inside a DEC 2026 synchronized update —
    /// the app has begun a repaint and not finished it.
    fn in_sync_update(&self) -> bool;

    /// How many DEC 2026 synchronized updates the stream has begun, ever:
    /// never reset, so the update open at one reading and the one a later
    /// frame end closes can be told apart. A Begin inside an open update
    /// begins none. Read after a frame-end stop, it is the number of the
    /// update that just ended, since processing stops at its End.
    ///
    /// One `process` call can close an update with a hard reset and begin
    /// and end another, so whether an update is open at two readings does
    /// not say it is the same one (#836).
    fn updates_begun(&self) -> u64;

    /// At least how many DEC 2026 frames feeding `bytes` would complete,
    /// read without feeding them. Asked where processing stopped at a frame
    /// end, about the rest of the read, so the reader can skip the
    /// snapshots of frames its ring evicts before the read ends (#900).
    /// Zero is always a right answer; more than the frames completed never
    /// is.
    fn frame_ends_ahead(&self, _bytes: &[u8]) -> u64 {
        0
    }

    /// Whether feeding `bytes` would end the DEC 2026 update that is open,
    /// completing its frame or, by a hard reset, dropping it, read without
    /// feeding them. Asked where processing stopped at a
    /// Begin, about the rest of the read: the screen that update hides need
    /// not be kept if it ends before anybody can look. `false` is always a
    /// right answer; `true` for an update that does not end never is.
    fn update_ends_in(&self, _bytes: &[u8]) -> bool {
        false
    }

    /// Keep a copy of the picture on display now, what
    /// `Screen::same_picture` compares (every cell's text, width and style,
    /// the cursor and the size), for
    /// [`picture_changed`](Self::picture_changed) to compare the live one
    /// with (#899). Replaces the copy kept before. A stillness wait keeps
    /// one of the picture a look found, when it goes on waiting: cheaper
    /// than the snapshot it took there, and only of the rows that were
    /// written to since the copy before.
    fn keep_picture(&mut self);

    /// Drop the copy [`keep_picture`](Self::keep_picture) kept, and forget
    /// where changes were found.
    fn forget_picture(&mut self);

    /// Whether the picture on display differs from the kept copy, as
    /// `same_picture` would find a snapshot of each: a hidden cursor's
    /// position is no difference. False with no copy kept.
    ///
    /// Without `whole`, only the size, the cursor and a few rows are
    /// compared, cheaply: the cursor's row when the copy was kept, and the
    /// last rows a difference was found in, which later copies watch too.
    /// With it, every row that was written to is, up to the first that
    /// differs.
    fn picture_changed(&mut self, whole: bool) -> bool;

    /// How often the application has rung the bell, and flashed the screen
    /// (`ESC g`), so far: the counts a snapshot carries, without one.
    fn bells(&self) -> (u64, u64);

    /// How many printable characters the stream has written to the grid and
    /// how many images it has shown there, ever: never reset, so two readings
    /// tell whether anything was drawn between them. Other sequences and the
    /// controls are not counted, so a cursor hidden or a mode set draws
    /// nothing, and a repaint of exactly what was there already does count
    /// (#788).
    fn drawn(&self) -> u64;

    /// Whether any of that could be seen: a character other than a space, or
    /// an image. Blanks in the colours of a new terminal are what a program
    /// or a console paints to clear the screen, and nobody sees them (#988).
    fn has_shown(&self) -> bool;

    /// The input-affecting modes the application has currently set.
    fn input_modes(&self) -> InputModes;

    /// Whether DEC private mode `mode` is set, for answering `DECRQM`.
    fn mode_state(&self, mode: u32) -> ModeState;

    /// Whether ANSI mode `mode` is set, for answering the ANSI form of
    /// `DECRQM` (`CSI Ps $ p`). "Not recognized" unless the emulator holds
    /// the mode exactly, as for [`mode_state`](Self::mode_state), or knows
    /// what it carries out whatever the application asks.
    fn ansi_mode_state(&self, _mode: u32) -> ModeState {
        ModeState::NotRecognized
    }

    /// What follows comes through a Windows console that passes a program's
    /// output on, and asks for focus reports itself: next, and again behind
    /// whatever ends them. Those requests are not the program's (#978).
    fn console_asks_for_focus(&mut self) {}

    /// Whether what follows is drawn by a Windows console, and not written
    /// by the program. Such a console means something else by an erase than
    /// xterm does (#978).
    fn drawn_by_a_console(&mut self, _drawn: bool) {}

    /// Resize the emulated grid to `rows` × `cols`.
    fn set_size(&mut self, rows: u16, cols: u16);
}
