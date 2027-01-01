//! What the reader thread has taken out of the PTY and not applied yet, and
//! when the application wrote it.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::output::{Output, Waited};
use crate::stillness::Silence;
use crate::utf8::Utf8Sanitizer;
use crate::wait::{Monitor, Taken};

/// How much one read takes in, at most.
pub(crate) const READ_AT_ONCE: usize = 8192;

/// How much is taken in ahead of what is applied, for a stillness wait: about
/// as much again as a PTY holds, 14 to 22 KB on Linux. With more the screen
/// is far behind output that never pauses: what a wait found still with 64 KB
/// to go was gone for a tenth of a second when that had been applied, in a
/// debug build. With less the application's pauses are known too late: with
/// 8 KB there a wait settled on a 300x100 picture, 34 times in 36, although
/// another was left on display for 15 ms again and again.
const READ_AHEAD: usize = 16 * 1024;

/// How much is applied between two looks for more, for a stillness wait: half
/// a millisecond's work in a debug build, which is little beside a pause
/// ([`Kind::pause`](crate::console::Kind::pause)).
const LOOK_EVERY: usize = 512;

/// Output to apply at once: what the application wrote without a pause, up to
/// what one read takes in.
pub(crate) struct Piece<'a, S> {
    /// It counts as held until this has applied it.
    pub(crate) taken: Taken<'a, S>,
    /// How many bytes it was in the PTY, and what they are as valid UTF-8.
    pub(crate) read: usize,
    pub(crate) chunk: Vec<u8>,
    /// Whether it ends inside a character.
    pub(crate) utf8_pending: bool,
    /// From when until when the application had paused before it, if it had.
    pub(crate) pause: Option<(Instant, Instant)>,
    /// When it was read, if it left nothing in the PTY and nothing but the
    /// room left in the read says so (Windows).
    pub(crate) emptied: Option<Instant>,
}

/// The output on its way from the PTY to the screen.
///
/// The reader applies it one [`Piece`] at a time. While a stillness wait
/// watches, what is there is taken in before any of it is applied, and what
/// comes meanwhile soon after ([`catch_up`](Self::catch_up)): when the
/// application paused, and for how long, is then its own doing, and not that
/// of a reader with its hands full (#909). Otherwise the next read waits until
/// the last is applied, so that an application is held up by a slow reader as
/// it is by a slow terminal.
pub(crate) struct Intake<'a, S> {
    output: Box<dyn Output>,
    monitor: &'a Monitor<S>,
    /// Where the bytes taken out of the PTY are counted.
    bytes_taken: Arc<AtomicU64>,
    /// Whether a stillness wait watches.
    watching: Arc<AtomicBool>,
    buf: [u8; READ_AT_ONCE],
    /// Invalid UTF-8 becomes U+FFFD here, once, so both parsers see the same
    /// valid stream and a stray byte holds its column instead of vanishing
    /// (#217). A character split across two reads is carried, not replaced.
    sanitizer: Utf8Sanitizer,
    pieces: VecDeque<Piece<'a, S>>,
    /// The bytes in `pieces`.
    ahead: usize,
    /// The application's silence since the last read, and until when it is
    /// known to have lasted.
    silence: Silence,
    quiet_until: Instant,
    at_eof: bool,
}

impl<'a, S> Intake<'a, S> {
    pub(crate) fn new(
        output: Box<dyn Output>,
        monitor: &'a Monitor<S>,
        bytes_taken: Arc<AtomicU64>,
        watching: Arc<AtomicBool>,
        pause: Duration,
    ) -> Self {
        let now = Instant::now();
        Self {
            output,
            monitor,
            bytes_taken,
            watching,
            buf: [0; READ_AT_ONCE],
            sanitizer: Utf8Sanitizer::default(),
            pieces: VecDeque::new(),
            ahead: 0,
            silence: Silence {
                since: now,
                asked: false,
                pause,
            },
            quiet_until: now,
            at_eof: false,
        }
    }

    /// Go by this as the shortest pause, once the console is known.
    pub(crate) fn a_pause_is(&mut self, pause: Duration) {
        self.silence.pause = pause;
    }

    /// The next piece to apply, waited for if there is none yet. `None` at
    /// the end of the output, and once the terminal is dropped.
    pub(crate) fn next_piece(&mut self) -> Option<Piece<'a, S>> {
        // Without waiting at first: what has come since the last look would
        // pass for output that came just now, after a pause.
        self.catch_up();
        if self.pieces.is_empty() && !self.at_eof {
            let waited = self.output.wait();
            #[cfg(unix)]
            if waited == Waited::Dropped {
                return None;
            }
            self.read(waited == Waited::Ready, None);
            self.catch_up();
        }
        let piece = self.pieces.pop_front()?;
        self.ahead -= piece.chunk.len();
        Some(piece)
    }

    /// For a stillness wait, take in what has come by now, without waiting
    /// for any. Says whether there is nothing left.
    pub(crate) fn catch_up(&mut self) -> bool {
        while self.watched() && !self.at_eof && self.ahead < READ_AHEAD {
            // From before the look: what comes after it was not there yet.
            let now = Instant::now();
            match self.output.more() {
                Some(true) => {
                    // What comes after so little is being written just now,
                    // and is for the next look, which is soon. An application
                    // that writes a byte at a time would keep this one going.
                    if self.read(true, Some(self.quiet_until)) < LOOK_EVERY {
                        break;
                    }
                }
                Some(false) => {
                    self.quiet_until = now;
                    return true;
                }
                None => break,
            }
        }
        false
    }

    /// How much of `rest`, the piece being applied, to apply before the next
    /// [`catch_up`](Self::catch_up). It ends with a character.
    pub(crate) fn until_the_next_look(&self, rest: &[u8]) -> usize {
        if !self.watched() || rest.len() <= LOOK_EVERY {
            return rest.len();
        }
        let more = rest[LOOK_EVERY..].iter().take_while(|&b| b & 0xc0 == 0x80);
        LOOK_EVERY + more.count()
    }

    /// The silence there is once the last piece has been applied: `None` if
    /// more has come. `asked` says that it ended with a query that got a
    /// reply.
    pub(crate) fn silence(&mut self, asked: bool) -> Option<Silence> {
        let empty = self.catch_up();
        if !self.pieces.is_empty() {
            return None;
        }
        if !empty {
            // Nothing says since when, or nobody has looked.
            self.silence.since = Instant::now();
        }
        self.silence.asked = asked;
        Some(self.silence)
    }

    fn watched(&self) -> bool {
        self.watching.load(Ordering::SeqCst)
    }

    /// Read once, and return how many bytes that was. `ready` says that this
    /// does not have to wait, and `came` when the output came, if not just now.
    fn read(&mut self, ready: bool, came: Option<Instant>) -> usize {
        // Without a pause in between it joins the last piece while that has
        // room. Each is applied under a lock of its own, with a comparison and
        // a turn for whoever waits, and an application that writes a few bytes
        // at a time would have the reader do little else.
        let room = match (came, self.pieces.back()) {
            (Some(came), Some(last)) if came < self.silence.pause_from() => {
                READ_AT_ONCE.saturating_sub(last.read)
            }
            _ => 0,
        };
        // Said before anything leaves the PTY: at every moment what the
        // application wrote is there, or held, or applied, and a look at the
        // first two tells whether it all is (`output_is_in`, #921). The piece
        // it joins says so already. Not so ahead of a read that may wait for
        // output, which would count as held all the while.
        let taken = (ready && room == 0).then(|| self.monitor.take());
        let mut chunk = Vec::new();
        let read = self.read_into(&mut chunk, if room == 0 { READ_AT_ONCE } else { room });
        self.bytes_taken.fetch_add(read as u64, Ordering::SeqCst);
        self.at_eof = read == 0;
        let now = Instant::now();
        let came = came.unwrap_or(now);
        let pause = (came >= self.silence.pause_from()).then_some((self.silence.since, came));
        self.silence = Silence {
            since: now,
            asked: false,
            ..self.silence
        };
        self.quiet_until = now;
        if self.at_eof && chunk.is_empty() {
            return read;
        }
        self.ahead += chunk.len();
        let utf8_pending = self.sanitizer.pending();
        match self.pieces.back_mut().filter(|_| room > 0) {
            Some(last) => {
                last.read += read;
                last.chunk.append(&mut chunk);
                last.utf8_pending = utf8_pending;
            }
            None => self.pieces.push_back(Piece {
                taken: taken.unwrap_or_else(|| self.monitor.take()),
                read,
                chunk,
                utf8_pending,
                pause,
                emptied: (!ready && (1..READ_AT_ONCE).contains(&read)).then_some(now),
            }),
        }
        read
    }

    /// Read what is there, `room` bytes at most, onto the end of `chunk`, as
    /// valid UTF-8, and return how many bytes that was in the PTY: none at the
    /// end of the output.
    fn read_into(&mut self, chunk: &mut Vec<u8>, room: usize) -> usize {
        loop {
            match self.output.read(&mut self.buf[..room]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // Any hard error is the end of the output too. Whatever the
                // sanitizer still holds was never completed.
                Ok(0) | Err(_) => {
                    chunk.extend(self.sanitizer.finish());
                    return 0;
                }
                Ok(n) => {
                    chunk.extend(self.sanitizer.feed(&self.buf[..n]));
                    return n;
                }
            }
        }
    }
}
