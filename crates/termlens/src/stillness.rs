//! Whether the picture on display has held still, judged by what the reader
//! sees of it between a stillness wait's own looks.

use std::time::{Duration, Instant};

use crate::Screen;

/// Nothing has come from the application since a read.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Silence {
    /// When that read ended, or on a system that does not say whether more
    /// has come since, when the reader was ready for more.
    pub(crate) since: Instant,
    /// The read ended with a query that got a reply, so the application may
    /// be waiting for that.
    pub(crate) asked: bool,
}

impl Silence {
    /// How long a silence is before the application has paused: long enough
    /// for one that is writing to fill the PTY again, and short enough that
    /// a picture shown for a hundredth of a second is one it left there.
    ///
    /// On Windows it is conhost that writes, drawing what the application
    /// wrote, and it sleeps for 8 ms between two drawings, by a clock that
    /// may tick only every 15.6 ms. So the rest of a repaint comes up to
    /// 24 ms behind its first part, and no shorter silence says that the
    /// application left on display what is there.
    pub(crate) const PAUSE: Duration = Duration::from_millis(if cfg!(windows) { 25 } else { 2 });

    /// From when on this is a pause, if nothing comes before. The wait for
    /// an answer is one, however short.
    pub(crate) fn pause_from(self) -> Instant {
        if self.asked {
            self.since
        } else {
            self.since + Self::PAUSE
        }
    }
}

/// A stillness wait's watch over the picture on display, between its looks
/// (#899).
///
/// A look is a snapshot, too costly to take at every read, so `wait_stable`
/// judged stillness from its looks alone, and a picture that changed and
/// changed back between two of them read as still. So while one waits, the
/// reader compares what is on display with the picture the last look found,
/// each time before it applies more output. An identical repaint compares
/// equal and still settles.
///
/// What that finds means one thing where the application had paused and
/// another where its output went on. Another picture at a pause is one it
/// left there, a change. At any other end of a read it may be the first part
/// of a repaint whose rest was on its way: a read gives no more than the PTY
/// holds, 4,095 bytes on Linux, and a wait that took each for a change never
/// settled on an unchanging screen repainted in several (#909). It may also
/// be one of two pictures in turn, faster than there is ever a pause. The
/// pauses tell which: see [`settles_in`](Self::settles_in).
///
/// While a DEC 2026 update is open the grid is not what is on display: that
/// is the screen from before it began (`EmuState::on_display`), and it is
/// what looks and comparisons read (#918). A frame completed and replaced
/// within one read is not compared, with a recorder attached or without
/// (#926).
#[derive(Default)]
pub(crate) struct Watch {
    /// The picture the last look found, once there has been one.
    pub(crate) looked: Option<Screen>,
    /// The emulator keeps a copy of that picture too, which is cheaper to
    /// compare the grid with (`Emulator::keep_picture`). Not so after a look
    /// inside an update, when the grid held another.
    pub(crate) kept: bool,
    /// When the whole picture may next be compared where output went on.
    pub(crate) whole_after: Option<Instant>,
    /// Another picture was on display at a pause. Nothing more is compared
    /// until the next look.
    pub(crate) moved: bool,
    /// When another picture was last on display where output went on.
    pub(crate) strayed: Option<Instant>,
    /// When this one was last found, by a look or at a pause.
    seen_at: Option<Instant>,
    /// The application's pauses since the picture was first found, all with
    /// it on display, oldest first: when each began, and how long it paused
    /// from there until the next one listed.
    pauses: Vec<(Instant, Duration)>,
}

impl Watch {
    /// How many pauses are listed, at most. Beyond that every two become
    /// one, which keeps the time and forgets where the second began.
    const PAUSES: usize = 256;

    /// A look has found the picture: `anew` if it is to hold still from here
    /// on, whatever was seen before.
    pub(crate) fn found(&mut self, anew: bool, now: Instant) {
        self.seen_at = Some(now);
        if anew {
            (self.moved, self.strayed) = (false, None);
            self.pauses.clear();
        }
    }

    /// What was on display until `now` has been compared with the picture,
    /// and is `another` or not. `pause` is from when until when the
    /// application had paused with it there, if it had.
    pub(crate) fn compared(
        &mut self,
        another: bool,
        pause: Option<(Instant, Instant)>,
        now: Instant,
    ) {
        match (pause, another) {
            (Some(_), true) => self.moved = true,
            (Some((since, until)), false) => self.paused(since, until),
            (None, true) => self.strayed = Some(now),
            (None, false) => {}
        }
    }

    /// The application paused from `since` until `until`, with the picture
    /// on display.
    fn paused(&mut self, since: Instant, until: Instant) {
        if self.pauses.len() == Self::PAUSES {
            self.pauses = self
                .pauses
                .chunks(2)
                .map(|pair| (pair[0].0, pair.iter().map(|(_, long)| *long).sum()))
                .collect();
        }
        self.pauses
            .push((since, until.saturating_duration_since(since)));
        self.seen_at = Some(until);
    }

    /// Whether the picture may be gone for good without a pause that said
    /// so: another has been on display, and this one was at no pause for
    /// `quiet`.
    pub(crate) fn lost(&self, quiet: Duration, now: Instant) -> bool {
        self.strayed.is_some()
            && self
                .seen_at
                .is_none_or(|at| now.saturating_duration_since(at) >= quiet)
    }

    /// How long until the picture, first found at least `quiet` ago, has
    /// held still for that long by all the reader has seen, if nothing more
    /// comes: no time if it has by `now`. `pause` is when the pause began
    /// that there is now, if there is one.
    ///
    /// It has if no other was on display in that time. If one was, but at
    /// no pause, it has once there are pauses that make up seven tenths of
    /// the time since the first of them: what showed in between were then
    /// the first parts of repaints. Of two pictures in turn neither is there
    /// for that long, as two of its turns and the other's between them are
    /// two thirds and more turns are less, so it does not matter how many of
    /// the other's pauses a reader with its hands full came to too late. Two
    /// in turn every millisecond pause by accident only.
    pub(crate) fn settles_in(
        &self,
        quiet: Duration,
        now: Instant,
        pause: Option<Instant>,
    ) -> Duration {
        let mut least = self.strayed.map_or(Duration::ZERO, |at| {
            quiet.saturating_sub(now.saturating_duration_since(at))
        });
        let Some(began) = pause else { return least };
        let mut paused = Duration::ZERO;
        let this_one = (began, now.saturating_duration_since(began));
        for (since, long) in std::iter::once(this_one).chain(self.pauses.iter().rev().copied()) {
            paused += long;
            let held = now.saturating_duration_since(since);
            // This pause going on for `short` makes it seven tenths:
            // paused + short = (held + short) * 7 / 10.
            let short = (held * 7).saturating_sub(paused * 10) / 3;
            least = least.min(short.max(quiet.saturating_sub(held)));
        }
        least
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Silence, Watch};

    const MS: Duration = Duration::from_millis(1);
    const QUIET: Duration = Duration::from_millis(100);

    /// An application that repaints: for `there` the picture is on display
    /// with nothing written, and then for `gone` output goes on, with
    /// another on display until the last of it is applied.
    struct Repainting {
        there: Duration,
        gone: Duration,
    }

    impl Repainting {
        /// When a wait that asks once in every pause, `into` it, settles, if
        /// it does in `rounds` of them.
        fn settles(&self, rounds: u32, into: Duration) -> Option<Duration> {
            let start = Instant::now();
            let mut watch = Watch::default();
            watch.found(true, start);
            for round in 0..rounds {
                let since = start + (self.there + self.gone) * round;
                let asked = since + into;
                if asked - start >= QUIET {
                    let left = watch.settles_in(QUIET, asked, Some(since));
                    if left.is_zero() {
                        return Some(asked - start);
                    }
                    // And what it says is left is what it takes, if this
                    // pause goes on.
                    let later = watch.settles_in(QUIET, asked + left, Some(since));
                    assert!(later <= MS / 100, "{left:?} left, then {later:?}");
                }
                let until = since + self.there;
                watch.compared(false, Some((since, until)), until);
                watch.compared(true, None, until + self.gone);
                assert!(watch.pauses.len() <= Watch::PAUSES, "without bound");
            }
            None
        }
    }

    #[test]
    fn a_silence_becomes_a_pause_or_is_one_at_once_behind_a_question() {
        let since = Instant::now();
        let silence = |asked| Silence { since, asked };
        assert_eq!(silence(false).pause_from(), since + Silence::PAUSE);
        assert_eq!(silence(true).pause_from(), since);
    }

    /// Nothing else was on display: no time is left, in a pause or not.
    #[test]
    fn a_picture_nothing_replaced_has_held_still() {
        let start = Instant::now();
        let mut watch = Watch::default();
        watch.found(true, start);
        let now = start + QUIET;
        assert_eq!(watch.settles_in(QUIET, now, None), Duration::ZERO);
        assert_eq!(watch.settles_in(QUIET, now, Some(now)), Duration::ZERO);
        // Output that left it as it was is nothing else either.
        watch.compared(false, None, now);
        assert_eq!(watch.settles_in(QUIET, now, None), Duration::ZERO);
        assert!(!watch.lost(QUIET, now + QUIET * 9));
    }

    /// Without a pause, `quiet` has to pass from the last other picture on.
    #[test]
    fn another_picture_in_the_middle_of_output_starts_the_time_again() {
        let start = Instant::now();
        let mut watch = Watch::default();
        watch.found(true, start);
        watch.compared(true, None, start + 40 * MS);
        assert_eq!(watch.settles_in(QUIET, start + 100 * MS, None), 40 * MS);
        assert_eq!(
            watch.settles_in(QUIET, start + 140 * MS, None),
            Duration::ZERO
        );
        assert!(!watch.moved);
    }

    /// An unchanging screen repainted every 50 ms, the first parts of each
    /// repaint seen on the way (#909), settles in the first pause that ends
    /// `quiet` or later; so does one repainted at 60 Hz and one that is a
    /// quarter of the time in the making.
    #[test]
    fn a_picture_its_repaints_only_interrupt_holds_still() {
        for (there, gone) in [(47, 3), (15, 1), (12, 4)] {
            let app = Repainting {
                there: there * MS,
                gone: gone * MS,
            };
            let settled = app.settles(100, there * MS / 2);
            let at = settled.unwrap_or_else(|| panic!("{there} ms, {gone} ms: never"));
            let period = (there + gone) * MS;
            assert!(at <= QUIET + 2 * period, "{there} ms, {gone} ms: {at:?}");
        }
    }

    /// Of two pictures in turn, the other one's pauses all missed, neither
    /// ever has, however long the wait and however few turns `quiet` is.
    #[test]
    fn one_of_two_pictures_in_turn_never_holds_still() {
        for (there, gone) in [(3, 3), (5, 5), (16, 16), (60, 60), (99, 99), (30, 45)] {
            let app = Repainting {
                there: there * MS,
                gone: gone * MS,
            };
            let settled = app.settles(5_000, there * MS);
            assert_eq!(settled, None, "{there} ms, {gone} ms");
        }
    }

    /// A pause longer than `quiet` is enough by itself, whatever was seen
    /// before it.
    #[test]
    fn a_long_enough_pause_needs_no_other() {
        let start = Instant::now();
        let mut watch = Watch::default();
        watch.found(true, start);
        for at in 0..200 {
            watch.compared(true, None, start + at * MS);
        }
        let since = start + 200 * MS;
        assert_eq!(
            watch.settles_in(QUIET, since + 40 * MS, Some(since)),
            59 * MS,
            "that is QUIET after the last other picture"
        );
        assert_eq!(
            watch.settles_in(QUIET, since + QUIET, Some(since)),
            Duration::ZERO
        );
    }

    /// A great many pauses are held as fewer longer ones: the list is
    /// bounded, no time is lost, and the picture still holds still by them.
    #[test]
    fn any_number_of_pauses_is_held_in_a_bounded_list() {
        let start = Instant::now();
        let mut watch = Watch::default();
        watch.found(true, start);
        for round in 0..10_000 {
            let since = start + 10 * MS * round;
            watch.compared(false, Some((since, since + 9 * MS)), since + 9 * MS);
            assert!(watch.pauses.len() <= Watch::PAUSES);
        }
        let held: Duration = watch.pauses.iter().map(|(_, long)| *long).sum();
        assert_eq!(held, 90_000 * MS);
        assert_eq!(watch.pauses[0].0, start, "the first one's beginning");
        let now = start + 100_001 * MS;
        watch.compared(true, None, now - 2 * MS);
        assert_eq!(watch.settles_in(QUIET, now, Some(now - MS)), Duration::ZERO);
    }

    /// A picture that others have been seen after, and that was itself at no
    /// pause for `quiet`, may be gone, so the wait has to look.
    #[test]
    fn a_picture_not_seen_for_long_may_be_lost() {
        let start = Instant::now();
        let mut watch = Watch::default();
        watch.found(true, start);
        watch.compared(true, None, start + MS);
        assert!(!watch.lost(QUIET, start + 99 * MS));
        assert!(watch.lost(QUIET, start + 100 * MS));
        // Found again, by the reader or by a look, it is not.
        watch.compared(
            false,
            Some((start + 90 * MS, start + 95 * MS)),
            start + 95 * MS,
        );
        assert!(!watch.lost(QUIET, start + 194 * MS));
        watch.found(false, start + 194 * MS);
        assert!(!watch.lost(QUIET, start + 293 * MS));
        assert!(watch.lost(QUIET, start + 294 * MS));
        // Found anew, nothing else has been on display since.
        watch.found(true, start + 294 * MS);
        assert!(!watch.lost(QUIET, start + 999 * MS));
    }

    /// Another at a pause is a change, whatever else is seen.
    #[test]
    fn another_picture_at_a_pause_is_a_change() {
        let start = Instant::now();
        let mut watch = Watch::default();
        watch.found(true, start);
        watch.compared(true, Some((start, start + 3 * MS)), start + 3 * MS);
        assert!(watch.moved);
        watch.found(true, start + 4 * MS);
        assert!(!watch.moved);
    }
}
