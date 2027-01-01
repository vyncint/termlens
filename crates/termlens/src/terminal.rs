//! [`Terminal`]: spawn a program in a real PTY, type into it, wait on its
//! rendered screen, resize it, and reap it.
//!
//! Architecture (see `docs/DESIGN.md`): a background reader thread drains
//! the PTY master into the emulator continuously, under a lock shared with
//! the test thread. Screens are immutable snapshots taken under that lock,
//! so no output is ever lost between two waits.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fmt;
// The asciicast header is assembled key by key because two of its keys
// are optional (#309); `write!` into a String needs this in scope, and the
// anonymous import keeps `Write` meaning `io::Write` everywhere else.
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::panic::{self, AssertUnwindSafe, Location};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use portable_pty::{native_pty_system, CommandBuilder, PtyPair, PtySize};

use crate::console::{Console, Kind};
use crate::emu::{
    Emulator, InputModes, KittyLoad, MouseEncoding, Query, Stop, Vt100Emulator, TERMCAP_NAMES_MAX,
};
use crate::error::{Error, Result, CONDITION_OF};
use crate::intake::{Intake, Piece};
use crate::keys::Input;
use crate::keys::{mouse_legacy, mouse_sgr, mouse_urxvt, mouse_utf8};
#[cfg(unix)]
use crate::output::Polled;
use crate::output::{left_to_read, Output, ReadOnly};
use crate::screen::{MouseMode, Screen};
use crate::spawn::{spawn_child, PtyChild};
use crate::stillness::{Silence, Watch};
use crate::wait::{
    deadline_after, next_backoff, Check, Expired, Monitor, Owed, INITIAL_BACKOFF, POLL_CAP,
};

/// How long a resize waits, at most, until what the application had written
/// before it is on the grid (#989). In a debug build that took up to 46 ms for
/// two frames on a 300x100 grid, and up to 360 ms on a busy machine. Beside an
/// application that draws frame after frame without a pause it would take 1.7
/// seconds there, and a fifth of one at 80x24.
const CATCH_UP: Duration = Duration::from_secs(1);

/// How long a program has to end once its terminal has closed, before an
/// error says that it is still running (#996): a program that exits closes its
/// terminal a moment before it is gone.
const EXIT_GRACE: Duration = Duration::from_millis(100);

/// How long the reader has to find the PTY empty, once the child is reaped,
/// before all of its output is in, where nothing says whether there is more
/// (Windows). Windows' own console draws some sixty times a second, and may
/// have a last drawing to send. Behind the newer one nothing is left to come
/// by then, and the time is for the reader, which waits for its turn on a busy
/// machine.
const DRAWN: Duration = Duration::from_millis(50);

/// Whether the child being reaped is what closes the terminal.
///
/// On Unix it is not: EOF on the master is the signal, because EOF means
/// every slave descriptor is closed — the exact condition under which no
/// one can read what we type — while a reaped child says nothing about a
/// grandchild that inherited the terminal and is still reading it. On
/// Windows the pseudoconsole's output pipe stays open until the console
/// itself is closed, whoever has exited, so EOF never arrives while a
/// `Terminal` is alive and the process is the only witness there is
/// (#149). There, a reaped child plus [`Kind::grace`] of drain is the
/// terminal closing.
const EXIT_CLOSES_THE_TERMINAL: bool = cfg!(windows);

/// Why a wait for quiet timed out on the screen of a new terminal (#988).
const NOTHING_DRAWN: &str = "the program has drawn nothing since it was started";

/// How long a wait for quiet sleeps at most while nothing changes. An EOF
/// wakes it, as all output does. An exit wakes nobody: where that is what
/// closes the terminal it has to be looked for, as every other wait does
/// from tick to tick, and not only once the quiet time is over (#950).
const QUIET_SLEEP: Duration = if EXIT_CLOSES_THE_TERMINAL {
    POLL_CAP
} else {
    Duration::MAX
};

/// Watches the child from inside a wait, on the platform where nothing
/// else will say it is gone: once it is reaped and [`Kind::grace`] has
/// passed with the terminal still open, the terminal is marked closed and
/// every wait sees the same EOF it would have seen on Unix. Not while the
/// reader is still busy with what the child wrote: a wait for text among it
/// would fail before the text is on the screen (#921).
///
/// A no-op where EOF is real. `try_wait` is a non-blocking probe of the
/// process handle, cheap enough for the poll-cap tick it rides on.
struct ExitWatch {
    shared: Arc<Monitor<EmuState>>,
    reaped: Option<Reaped>,
    /// Whether nothing had come for [`DRAWN`] when last asked, once the grace
    /// was over.
    idle: bool,
    /// See [`output_was_in`](Self::output_was_in).
    was_in: bool,
}

/// When the child was first seen reaped, and by which byte of the output all
/// that it wrote has come: what the reader had taken in by then, and what may
/// have been on its way ([`Kind::on_its_way`]).
#[derive(Clone, Copy)]
struct Reaped {
    at: Instant,
    output_ends_by: u64,
}

impl ExitWatch {
    fn new(shared: Arc<Monitor<EmuState>>) -> Self {
        Self {
            shared,
            reaped: None,
            idle: false,
            was_in: false,
        }
    }

    fn tick(
        &mut self,
        child: &mut PtyChild,
        exit_status: &mut Option<ExitStatus>,
        state: &mut EmuState,
    ) {
        if !EXIT_CLOSES_THE_TERMINAL || state.eof {
            return;
        }
        if exit_status.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => *exit_status = Some(ExitStatus::from_pty(&status)),
                _ => return,
            }
        }
        // From the first time anything saw the child reaped, kept on the
        // terminal: a watch made per wait restarted the grace at every wait,
        // so waits shorter than it never saw the terminal close (#593).
        let reaped = self.reaped(state, Instant::now());
        let grace = state.console.kind().grace();
        if reaped.at.elapsed() >= grace && self.output_is_in(state, None) {
            state.eof = true;
            // A wait that skips unchanged state must see this change: EOF
            // is a fact about the stream even when no byte carried it.
            state.generation += 1;
        }
    }

    /// When the child was first seen reaped: `at`, if nothing has said so
    /// before.
    fn reaped(&mut self, state: &mut EmuState, at: Instant) -> Reaped {
        *self.reaped.get_or_insert_with(|| {
            state.emptied = None;
            Reaped {
                at,
                output_ends_by: state.bytes_taken.load(Ordering::SeqCst)
                    + state.console.kind().on_its_way(state.size()),
            }
        })
    }

    /// Whether the screen shows all that the child wrote, with the state held
    /// and the child reaped, so that it writes no more. `left` says whether
    /// there is output nobody has read yet, looked up with the state held:
    /// `None` where nothing says.
    ///
    /// The reader can be seconds behind the PTY: it builds a snapshot for a
    /// frame, costly on a large grid. Once it has caught up with it, at any
    /// moment since the reap, the child's output is in, whatever a helper
    /// that has the terminal open has written since (#921). One that writes
    /// on and on never lets it catch up: the child's output is then in once
    /// as much is as can have been written by the time it was reaped.
    ///
    /// Where nothing says what is left, the reader has caught up when it finds
    /// the PTY empty [`DRAWN`] after it had found it so before: by a read that
    /// comes back with room to spare, or because nothing comes.
    ///
    /// A machine can stand still for longer than the newer Windows console's
    /// short grace. It then wakes the reader and this thread at once, and
    /// what the reader is about to take in would pass for silence. So behind
    /// that console it takes two looks, and the reader has its turn between
    /// them.
    fn output_is_in(&mut self, state: &EmuState, left: Option<bool>) -> bool {
        let Some(reaped) = self.reaped else {
            return false;
        };
        // Said to be held before it leaves the PTY, so output that is
        // neither left there nor held is applied.
        let held = self.shared.input_held();
        let caught_up = match left {
            Some(left) => !left && !held,
            None => {
                let idle = !held && state.last_output.elapsed() >= DRAWN;
                let seen_before = std::mem::replace(&mut self.idle, idle);
                let sure = seen_before || state.console.kind() != Kind::PassesOn;
                let twice = |(first, last): (Instant, Instant)| last.duration_since(first) >= DRAWN;
                (idle && sure) || state.emptied.is_some_and(twice)
            }
        };
        caught_up || state.bytes_read >= reaped.output_ends_by
    }

    /// Whether [`output_is_in`](Self::output_is_in) now, or was at an earlier
    /// call. The child writes no more, so what has come since is a helper's.
    fn output_was_in(&mut self, state: &EmuState, left: Option<bool>) -> bool {
        self.was_in = self.was_in || self.output_is_in(state, left);
        self.was_in
    }
}

/// How many distinct unanswered query shapes a terminal remembers for its
/// diagnostics. The set is filled by the application under test — every
/// distinct `CSI … n` is its own shape — so it is bounded; anything
/// beyond this is counted rather than kept.
const MAX_UNANSWERED: usize = 8;

/// How many distinct unanswered shapes past [`MAX_UNANSWERED`] a terminal
/// counts, each by a hash, so that a shape asked again is not counted
/// again (#690). Past this the note says "at least" this many.
const MAX_UNANSWERED_COUNTED: usize = 4096;

/// How many completed frames a terminal retains for [`wait_frame`].
///
/// Several frames can complete inside a single read, and only retained
/// frames are observable — so the bound is the bound on how much of a
/// burst a test can assert on. Eight covers realistic bursts (a repaint
/// is rarely under a hundred bytes, and a read is 8 KiB) while keeping
/// the worst case small: a retained frame that shares no row with another
/// takes about 92 KB at 80×24 and 580 KB at 200×60, so eight of them cost
/// 0.74 MB and 4.6 MB at most.
const FRAME_HISTORY: usize = 8;

/// How many per-frame timings a terminal keeps.
///
/// Deliberately larger than [`FRAME_HISTORY`], and bounded on its own terms:
/// a frame is a whole grid snapshot, while a timing is three words, so there
/// is no reason to forget a repaint's cost as soon as its content ages out. A
/// suite holding a p99 line wants a run's worth, not the last eight.
const FRAME_TIMING_HISTORY: usize = 512;

/// What one completed repaint cost.
///
/// Read the series with [`Terminal::frame_timings`].
///
/// # What the span does and does not include
///
/// The duration is the wall-clock time between the application's **own
/// markers** — its `BeginSynchronizedUpdate` and `EndSynchronizedUpdate` —
/// observed through a PTY. Both ends are stamped at the byte that carried the
/// marker, not when the read arrived, so a burst delivered in one read is
/// still measured per frame.
///
/// That means it includes the application's write pacing, not just its render
/// cost: a program that computes a frame quickly and then dribbles it out in
/// small writes measures slow, correctly, because that is what a terminal on
/// the other end experiences. It is not a render benchmark, and treating it as
/// one will mislead you. What it is good for is a *trend*: the same
/// application, the same fixture, a p99 that grew.
///
/// It is also, precisely, the span between **our observations** of the two
/// markers rather than the application's own clock. Alongside the read
/// latency at either end, it includes the time termlens spends processing
/// and drawing what lies between the two markers — which depends on the
/// build profile, on how much the frame writes, and on how the *test* is
/// waiting. In a debug build, a 3 KB frame the application writes in
/// 0.01 ms has measured 0.25 ms while the test sleeps and 1.15 ms while it
/// is in [`Terminal::wait_stable`]; an 8 KB frame written in 0.02 ms has
/// measured 2.0 ms and 3.3 ms. A repaint that slept 150ms inside its
/// update has measured 149.72ms here — the opening bytes reached the reader a
/// fraction late while the End still arrived 150ms after the application's
/// flush. So compare spans with a tolerance, and treat a p99 trend as
/// comparable only within the same build profile and the same way of
/// waiting; an exact expectation is a statement about scheduling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTiming {
    index: u64,
    duration: Duration,
    printable: u32,
}

impl FrameTiming {
    /// Which repaint this was, counting from 1 — the same numbering
    /// [`Screen::repaints`](crate::Screen::repaints) reports.
    #[must_use]
    pub fn index(&self) -> u64 {
        self.index
    }

    /// Wall-clock time between the application's Begin and End markers. See
    /// the type docs for what that includes.
    #[must_use]
    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// Printable characters the application wrote inside this repaint.
    ///
    /// The other half of a performance regression: a repaint can get slower,
    /// or it can get *bigger*, and no content predicate sees either. Counted
    /// per character rather than per byte, so a screen of CJK does not read as
    /// three times the work.
    #[must_use]
    pub fn printable_chars(&self) -> u32 {
        self.printable
    }
}

/// Rows of scrolled-off history a terminal retains by default.
///
/// On by default because the alternative is a whole class of application
/// being untestable rather than merely awkward: anything that hands
/// finished output *back* to the terminal — a pager, a log view, a TUI
/// that commits completed blocks into native scrollback and keeps a small
/// live region — has content that simply ceases to exist without this.
///
/// It costs nothing where it is not used. vt100 gives the alternate screen
/// zero scrollback of its own, so a full-screen TUI that switches to the
/// alt screen never accumulates history, and a retained row is one shared
/// string rather than a grid of cells.
const DEFAULT_SCROLLBACK: usize = 1000;

use crate::graphics::DEFAULT_CAPTURE;

/// Reply bytes that may be waiting for the writer thread before the drain
/// starts discarding query replies.
///
/// **Bytes, not entries**, and that distinction is the whole point. Two
/// earlier versions of this bound counted queue slots, and both were the wrong
/// invariant:
///
/// - One slot per *reply* filled at 64 answers, so a startup batch of 200
///   probes lost 27 of them with nothing blocked anywhere — the reader simply
///   built answers faster than the writer issued one `write(2)` each.
/// - One slot per *read* fixed that on a fast machine, where a batch of
///   queries arrives in a single read. On a slow one the application's writes
///   dribble out, the same 400 queries arrive across hundreds of small reads,
///   and 64 slots ran out again: 235 of 400 on a loaded macOS runner, twice,
///   at the same number both times.
///
/// What actually needs bounding is memory, so that is what is bounded. A DSR
/// reply is six bytes, so a mebibyte is on the order of a hundred thousand
/// undelivered answers — past any real application, and still a hard ceiling
/// against a hostile one. The queue itself is unbounded, so the reader can
/// never block on it and the drain can never stall.
const REPLY_QUEUE_BYTES: usize = 1 << 20;

/// One write handed to the writer thread.
///
/// Query replies are fire-and-forget; typed input carries an
/// acknowledgement channel so the calling thread can apply a deadline
/// and fail loudly instead of blocking forever inside `write(2)`.
struct WriteRequest {
    bytes: Vec<u8>,
    ack: Option<mpsc::SyncSender<io::Result<()>>>,
    /// How many query replies these bytes carry, so the writer can clear
    /// them from the pending count once they are genuinely out. Zero for
    /// typed input, which reports through `ack` instead.
    replies: usize,
    /// How many of `bytes` are those replies: all of them or none. The
    /// writer takes exactly these off the reply budget
    /// ([`REPLY_QUEUE_BYTES`]) once they are out. It took off every byte it
    /// wrote, so a send the application read at last cleared the budget of
    /// replies still queued behind it (#704).
    reply_bytes: usize,
    /// How many of `bytes` the writer has written so far, for a send that
    /// gives up to say. `None` for replies, which nobody waits on.
    written: Option<Arc<AtomicUsize>>,
}

/// The most the writer hands `write(2)` at once, past a burst's
/// [`OPENING`].
///
/// A write into a PTY reports nothing until all of it is in, so a send to
/// an application reading slowly looked exactly like one to an application
/// not reading at all: blocked, whatever it had taken in. Written a piece at
/// a time, it shows how far it got, and when it last got further. The size
/// decides how little an application may read and still be seen to: Linux
/// keeps the input no read can take yet in buffers of twice the piece, and
/// makes room for more only as one of them is read to its end. Measured with
/// a reader of a byte every millisecond, that is every 512 bytes, where
/// pieces of 1 KiB made it 2048. On Windows the size would show nothing, as
/// ConPTY takes input in whether or not the application reads it (#149).
const WRITE_CHUNK: usize = if cfg!(windows) { 1024 } else { 256 };

/// The most in each of the first pieces of a burst, which are larger.
///
/// Small pieces cost reads: 3000 bytes written 256 at a time reached a
/// program that reads 4096 at a time in six reads, where they had come in
/// one, and a program that takes each read for a whole key or paste sees the
/// difference. An empty queue passes what comes first on to where a read
/// finds it, so its size says nothing about the application, and the small
/// pieces begin where the queue can fill.
///
/// Linux itself takes a write 2048 bytes at a time. Of the 4095 bytes a read
/// can find there, the two large pieces fill 3584, in one buffer. The third
/// is sized for what is left of its own buffer, with two small pieces in it
/// too, to be 300 bytes when the queue is full: the first room then shows
/// after 300 bytes have been read, not 512, so that an application reading a
/// byte every millisecond is told from a stuck one within half a second.
/// Elsewhere nothing of the kind is measured, and macOS's whole queue holds
/// about 1 KB.
const OPENING: &[usize] = if cfg!(target_os = "linux") {
    &[2048, 1536, 299]
} else {
    &[1024]
};

/// The longest escape sequence that is kept whole, in a piece of its own if
/// need be. A reply to XTGETTCAP for many names can take hundreds of bytes.
const LONGEST_KEY: usize = 2048;

/// More than a terminal's input queue holds, so what goes in past this in
/// one burst went in because the application read. Linux takes about 20 KB
/// in before a write waits, macOS about 1 KB.
const QUEUE_HOLDS: usize = if cfg!(target_os = "macos") {
    4 * 1024
} else {
    32 * 1024
};

/// How long the terminal takes nothing in before its input queue counts as
/// full, where nothing says so sooner ([`PtyInput::unread`]).
const HELD_UP: Duration = Duration::from_millis(50);

/// The first pause between two looks for room in a full input queue. Each
/// one after it is twice as long, up to [`POLL_CAP`].
const FIRST_LOOK: Duration = Duration::from_millis(1);

/// What a terminal's input queue says before a piece is written into it.
// Only Linux can say; see `PtyWriter::room`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Room {
    /// It takes input in now.
    Free,
    /// It is full.
    Full,
    /// Nothing holds the other side of the terminal open any more.
    Closed,
    /// It cannot be asked: a write into a full one blocks.
    Unknown,
}

/// Where the writer thread writes: the PTY, or a unit test's stand-in.
trait PtyInput: Write {
    /// Whether the terminal takes input in, asked for up to `wait`.
    fn room(&mut self, wait: Duration) -> Room {
        let _ = wait;
        Room::Unknown
    }

    /// How much input a read would find, up to [`UNREAD_COUNT_CAP`], or 0
    /// where that is not asked.
    fn unread(&mut self) -> usize {
        0
    }
}

/// The writer thread's handle on the PTY: a duplicate of the master, or the
/// PTY layer's own writer where there is none.
struct PtyWriter {
    out: MasterDup<Box<dyn Write + Send>>,
    /// On Linux, the duplicate's descriptor, which `out` keeps open, and the
    /// name of the slave, to ask them for room.
    #[cfg(target_os = "linux")]
    ask: Option<(std::os::fd::RawFd, Option<PathBuf>)>,
}

impl Write for PtyWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.out.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

impl PtyInput for PtyWriter {
    /// Linux only. There a write into a full queue is let on only once 16 to
    /// 20 KB more have been read, and `poll` sees room as soon as a write
    /// would find some. Elsewhere a blocked write is let on by each read, or
    /// that is not known, and macOS's `POLLOUT` on a master says that there
    /// is room for a byte and not for a piece.
    #[cfg(target_os = "linux")]
    fn room(&mut self, wait: Duration) -> Room {
        use filedescriptor::{poll, pollfd, POLLOUT};

        let Some((fd, _)) = self.ask else {
            return Room::Unknown;
        };
        let mut asked = [pollfd {
            fd,
            events: POLLOUT,
            revents: 0,
        }];
        match poll(&mut asked, Some(wait)) {
            Ok(0) => Room::Full,
            Ok(_) if asked[0].revents & POLLOUT != 0 => Room::Free,
            // POLLHUP without room: Linux does not fail or wake a write into
            // a terminal whose other side has closed.
            Ok(_) => Room::Closed,
            // A signal ended it early, and the caller looks again.
            Err(filedescriptor::Error::Poll(e)) if e.kind() == io::ErrorKind::Interrupted => {
                Room::Full
            }
            Err(_) => Room::Unknown,
        }
    }

    #[cfg(target_os = "linux")]
    fn unread(&mut self) -> usize {
        match &self.ask {
            Some((_, Some(slave))) => unread_on(slave).unwrap_or(0),
            _ => 0,
        }
    }
}

/// How long ago, at least, the application may last have read its input and
/// still count as reading it ([`InputFlow::reading`]). One that slept for
/// 20 ms between two reads left up to 340 ms between them on an idle macOS
/// runner, whose sleeps took 50 to 115 ms in the median. With 100 allowed,
/// one wait in ten said that it was not reading its input.
const LATELY: Duration = Duration::from_millis(500);

/// How the input gets into the terminal, as the writer thread sees it. A
/// send that gives up, and a wait that finds replies undelivered, say from
/// this what became of the input.
#[derive(Debug, Default)]
struct InputFlow {
    /// Set while the writer thread has a burst to write.
    busy: AtomicBool,
    /// How many bytes were handed to the writer thread, ever, and how many
    /// of them it has written. A send notes the first as it queues its own,
    /// so the difference is what is queued ahead of it.
    queued: AtomicU64,
    written: AtomicU64,
    /// When the application was last seen to read its input, and how long
    /// that had taken it: input went in that a terminal which had been full
    /// could take only because of a read.
    read: Mutex<Option<(Instant, Duration)>>,
}

impl InputFlow {
    fn saw_a_read(&self, at: Instant, took: Duration) {
        *self.read.lock().unwrap_or_else(PoisonError::into_inner) = Some((at, took));
    }

    /// How long ago the application was last seen to read its input, if it
    /// still counts as reading: within `lately`, or within twice what the
    /// read before had taken it, since one that reads slowly makes room that
    /// much less often.
    fn reading(&self, lately: Duration) -> Option<Duration> {
        let (at, took) = (*self.read.lock().unwrap_or_else(PoisonError::into_inner))?;
        let ago = at.elapsed();
        (ago <= lately.max(took * 2)).then_some(ago)
    }
}

/// The least time a send waits for the writer to acknowledge its bytes,
/// whatever the terminal's deadline.
///
/// A write to an application that is reading returns in microseconds, but
/// it returns on another thread, and a zero deadline expired before that
/// thread had run: with `timeout(Duration::ZERO)` every send failed, telling
/// of a full buffer, while every byte was delivered (#632). Only a write
/// still unacknowledged past this is reported. A tenth of a second is far
/// past any write the application is reading, and still prompt for one that
/// is truly stuck.
const ACK_FLOOR: Duration = Duration::from_millis(100);

/// How long `Drop` will wait for a killed child to be reaped before
/// giving up. Teardown must terminate: a stuck child is a bad outcome, a
/// test binary that never exits is a worse one.
const DROP_REAP_GRACE: Duration = Duration::from_secs(2);

/// Serializes every PTY *lifecycle edge* (open+spawn on one side, the close
/// of each master descriptor on the other) across all `Terminal`s in this
/// process. The child is stopped before the lock is taken, while its
/// master is still open (#589).
///
/// Why: macOS tears PTYs down with `revoke()`, and PTY device numbers are
/// recycled immediately. With concurrent terminals, one thread's teardown
/// can race another thread's `openpty()` **on the same recycled device**,
/// and the late revoke hangs up the brand-new session — the fresh child
/// dies at birth (observed under stress as SIGHUP-style deaths, instant
/// EOF, and EIO on the first write, at roughly 1 in 800 spawns on loaded
/// macOS runners; Linux, whose teardown is not revoke-based, ran the same
/// suite 100/100). Holding this lock during both edges means the kernel
/// never sees the two windows overlap. Steady-state I/O is unaffected.
///
/// Unix only. ConPTY has no device table: each pseudoconsole is a pair of
/// pipes of its own, so there is nothing for one terminal's teardown to
/// revoke from under another's spawn, and the lock would be a tax paid for
/// a race that cannot happen (#149). Linux keeps it on purpose — its cost
/// is unmeasurable against a spawn, and dropping it there is a behaviour
/// change the stress workflow would need to bless, not a cleanup.
#[cfg(unix)]
static PTY_LIFECYCLE: Mutex<()> = Mutex::new(());

/// The lifecycle lock, held, or nothing: on a platform with nothing to
/// serialize, and on a thread that already holds it. Callers hold and drop
/// it the same way either way.
pub(crate) struct LifecycleGuard(Option<std::sync::MutexGuard<'static, ()>>);

#[cfg(unix)]
thread_local! {
    /// Whether this thread holds [`PTY_LIFECYCLE`].
    // Already `const`: clippy 1.100's `missing_const_for_thread_local`
    // still fires on x86_64-unknown-illumos, where `thread_local!` expands
    // differently, and the illumos gate (#791) runs clippy with -D warnings.
    #[allow(clippy::missing_const_for_thread_local)]
    static HOLDS_LIFECYCLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Take the lifecycle lock, unless this thread holds it already.
///
/// Re-entrant because a spawn that fails while it holds the lock drops what
/// it opened right there, and a [`MasterDup`] dropped there, or a responder
/// thread's closure when the thread cannot be started, takes the lock to
/// close: with a plain mutex, a spawn that failed at those steps deadlocked
/// on itself instead of reporting why (#633).
#[cfg(unix)]
pub(crate) fn pty_lifecycle_guard() -> LifecycleGuard {
    if HOLDS_LIFECYCLE.get() {
        return LifecycleGuard(None);
    }
    let guard = PTY_LIFECYCLE.lock().unwrap_or_else(PoisonError::into_inner);
    HOLDS_LIFECYCLE.set(true);
    LifecycleGuard(Some(guard))
}

#[cfg(not(unix))]
pub(crate) fn pty_lifecycle_guard() -> LifecycleGuard {
    LifecycleGuard(None)
}

impl Drop for LifecycleGuard {
    fn drop(&mut self) {
        // Only the guard that took the lock clears the mark; one handed out
        // re-entrantly leaves it to the outer guard. Never set off Unix.
        if self.0.is_some() {
            #[cfg(unix)]
            HOLDS_LIFECYCLE.set(false);
        }
    }
}

/// A duplicate of the PTY master owned by a responder thread, closed under
/// the lifecycle lock wherever the thread drops it.
///
/// The reader and writer threads each hold one, and end just after `Drop`
/// has returned: `Drop` tells the reader to stop, whoever still has the
/// terminal open (#917), and the writer ends once it has. They are never
/// joined, so that nothing they are in the middle of can hang teardown.
/// Their closes would then fall outside the lock, and on macOS the last
/// close of a master is the one that revokes the device; through this,
/// every close of a master is serialized against every open, whichever
/// comes last (#589).
struct MasterDup<T>(Option<T>);

impl<T> Drop for MasterDup<T> {
    fn drop(&mut self) {
        let _lifecycle = pty_lifecycle_guard();
        drop(self.0.take());
    }
}

impl<T: Read> Read for MasterDup<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            Some(inner) => inner.read(buf),
            None => Ok(0),
        }
    }
}

#[cfg(unix)]
impl<T: std::os::fd::AsRawFd> std::os::fd::AsRawFd for MasterDup<T> {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        // Only the drop empties it.
        self.0.as_ref().map_or(-1, T::as_raw_fd)
    }
}

impl<T: Write> Write for MasterDup<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            Some(inner) => inner.write(buf),
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            Some(inner) => inner.flush(),
            None => Ok(()),
        }
    }
}

/// A PTY a spawn is setting up, with the lifecycle lock held: whichever way
/// the spawn ends, every handle on it closes before the lock is released.
///
/// A failed spawn used to drop its bindings in reverse order, the lock first,
/// so the master and slave closed outside it, and the PTY layer's writer,
/// shared with the reader thread, closed on that thread whenever it ended
/// (#633). On macOS such a close can revoke a recycled device another thread
/// has just opened, which is what the lock exists to prevent (#589).
struct Opening {
    pair: Option<PtyPair>,
    /// The terminal's writer cell, once there is one: the PTY layer's writer
    /// in it is taken out and closed here on failure.
    writer: Option<SharedWriter>,
    lifecycle: Option<LifecycleGuard>,
}

impl Opening {
    fn pair(&self) -> &PtyPair {
        self.pair
            .as_ref()
            .expect("the pair is taken only by `spawned`, which consumes the opening")
    }

    /// The child is running: close the parent's slave handle, so the master
    /// sees EOF once the child and its descendants release the terminal,
    /// release the lock, and hand the master on.
    fn spawned(mut self) -> Box<dyn portable_pty::MasterPty + Send> {
        // The writer now belongs to the terminal.
        self.writer = None;
        let pair = self.pair.take().expect("the pair is taken only here, once");
        drop(pair.slave);
        pair.master
    }
}

impl Drop for Opening {
    /// In this order: the writer and the pair close, then the lock goes. The
    /// fields would drop in declaration order without this body, which is the
    /// right order too, but the order is the point and is not left to it.
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            drop(writer.lock().unwrap_or_else(PoisonError::into_inner).take());
        }
        drop(self.pair.take());
        drop(self.lifecycle.take());
    }
}

/// Attempts to open a PTY before giving up, and the step between them. The
/// ceiling is the sum, about 1.6s — long enough to outlast a burst of
/// teardowns, short enough that a genuinely broken environment still reports
/// promptly.
const PTY_OPEN_ATTEMPTS: u32 = 12;
const PTY_OPEN_BACKOFF: Duration = Duration::from_millis(25);

/// Open a PTY, handing back the lifecycle lock for the caller to hold through
/// spawn.
///
/// Retried, because on macOS `openpty` is not merely racy but transiently
/// **exhausted**. Devices are torn down with `revoke()` and recycled, and a
/// suite running one test per core — which is what `cargo test` does by
/// default, so sixteen on a sixteen-core machine — can ask for a device faster
/// than the kernel gives them back. The failure is `ENXIO`, "Device not
/// configured", which reads like a broken machine and is really a queue.
/// Found by the stress workflow at sixteen threads on macOS, where Linux ran
/// the same suite twenty-five times over without noticing.
///
/// **The lock is released between attempts, and that is the point.** It is the
/// same lock a teardown takes, so waiting for a device while holding it would
/// block the only work that can produce one — the retry would be guaranteed to
/// fail exactly when it was needed.
///
/// Every failure is retried rather than only the ones that look transient:
/// classifying an `anyhow` error by its text is guesswork, a permanent fault
/// still reports its own message at the end, and the cost of being wrong is
/// under two seconds on a spawn that was going to fail anyway.
///
/// On Linux and macOS the PTY is set to edit a line by characters, as UTF-8
/// terminals set theirs (`edit_lines_as_utf8`).
pub(crate) fn open_pty(size: PtySize) -> Result<(PtyPair, LifecycleGuard)> {
    let pty = native_pty_system();
    let mut last = String::new();
    for attempt in 0..PTY_OPEN_ATTEMPTS {
        let lifecycle = pty_lifecycle_guard();
        match pty.openpty(size) {
            Ok(pair) => {
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                edit_lines_as_utf8(pair.master.as_ref());
                return Ok((pair, lifecycle));
            }
            Err(error) => {
                drop(lifecycle);
                last = error.to_string();
                if attempt + 1 < PTY_OPEN_ATTEMPTS {
                    thread::sleep(PTY_OPEN_BACKOFF * (attempt + 1));
                }
            }
        }
    }
    Err(Error::pty(format!(
        "openpty failed after {PTY_OPEN_ATTEMPTS} attempts: {last}"
    )))
}

/// Tell the terminal driver that what is typed is UTF-8 (`IUTF8`), before
/// the child is there to read its settings (#924).
///
/// A program that reads whole lines leaves the editing to the driver, which
/// without the flag takes a byte for a character: Backspace erased the last
/// byte of an `\u{e9}`, and the program read the rest of it as a line that
/// is not UTF-8. xterm sets the flag in UTF-8 mode, and kitty and tmux
/// always do; the PTY layer does not. termlens sends UTF-8 and nothing else,
/// so there is no terminal it would be wrong for.
///
/// `libc` has no such flag for illumos, which termlens builds for too. A
/// driver that refuses it is left as it was: only the editing of a line
/// depends on it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn edit_lines_as_utf8(master: &dyn portable_pty::MasterPty) {
    let Some(fd) = master.as_raw_fd() else {
        return;
    };
    // SAFETY: `fd` is the live master descriptor, owned by the master the
    // caller holds for the whole of these calls. A zeroed termios is a valid
    // value for tcgetattr to overwrite, tcsetattr only reads the one it
    // filled, and neither keeps the pointer.
    #[allow(unsafe_code)]
    unsafe {
        let mut attributes: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut attributes) == 0 {
            attributes.c_iflag |= libc::IUTF8;
            libc::tcsetattr(fd, libc::TCSANOW, &attributes);
        }
    }
}

/// The PTY layer's own writer, held by the terminal, and by a spawn until it
/// succeeds, only so that it is closed under the lifecycle lock: every write
/// goes through the writer thread, which writes through a duplicate of the
/// master. `None` after teardown, and from the start where there is no
/// duplicate and the writer thread was handed this writer instead (#771).
type SharedWriter = Arc<Mutex<Option<Box<dyn Write + Send>>>>;

/// Open the same PTY master once more, for the reader and for the writer
/// thread. `take_writer` may only be called once, and the PTY layer's reader
/// can only be read, not waited for, so duplicate the descriptor instead:
/// all of them refer to the same open file description, which is what we
/// want — same terminal, independent blocking.
///
/// Close-on-exec, as std makes every descriptor it opens. A plain `dup` was
/// inherited by every child the test process started while the terminal was
/// alive, holding the master open in processes that have no business with
/// it.
#[cfg(unix)]
pub(crate) fn dup_master(master: &dyn portable_pty::MasterPty) -> Option<std::fs::File> {
    let fd = master.as_raw_fd()?;
    // SAFETY: `fd` is the live master descriptor, owned by the master the
    // caller holds for the whole of this borrow.
    #[allow(unsafe_code)]
    let master = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    master.try_clone_to_owned().ok().map(std::fs::File::from)
}

#[cfg(not(unix))]
fn dup_master(_master: &dyn portable_pty::MasterPty) -> Option<std::fs::File> {
    None
}

/// Inline-graphics support a test declares the simulated terminal has.
///
/// Default [`None`](Graphics::None): termlens claims nothing it cannot
/// render, so an application that probes is told there is no graphics
/// support and correctly takes its text path.
///
/// That default is right, and it has a consequence worth separating from
/// mere unassertability: for an application that **asks first**, the pixel
/// path is not just unasserted, it is **unreachable** — the code never runs,
/// so nothing about it is testable, well-behaved or not. Declaring support
/// is not the harness lying; it is the test author stating which terminal is
/// being simulated, exactly as
/// [`background_rgb`](TerminalBuilder::background_rgb) states a background.
///
/// One terminal is simulated at a time. Pair this with
/// [`cell_size`](TerminalBuilder::cell_size): an application that draws
/// pixels needs to know how big a cell is before it can lay anything out.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Graphics {
    /// Nothing claimed. DA1 reports `?62;22c` and the kitty probe goes
    /// unanswered — the default, and the honest one.
    #[default]
    None,
    /// Sixel: DA1 gains `4`, so a probing application sees the capability.
    Sixel,
    /// Kitty graphics: the `a=q` capability probe is answered as kitty
    /// answers it — `OK` echoing its `i=`, kitty's error where kitty refuses
    /// it, and not at all when it names no image id, asks for quiet with
    /// `q=`, joins an upload still waiting for chunks, or is an escape
    /// kitty 0.49's parser refuses, such as a feature query (`e=`).
    Kitty,
}

/// Scroll-wheel direction for [`Terminal::scroll`] and
/// [`Terminal::scroll_with`].
///
/// Add modifiers the same way [`MouseButton`] does — `Scroll::Up.ctrl()`
/// for the zoom idiom, `Scroll::Down.shift()` where an application maps
/// Shift-wheel to horizontal scrolling — and send the result with
/// [`Terminal::scroll_with`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scroll {
    /// Wheel up (away from the user).
    Up,
    /// Wheel down (toward the user).
    Down,
    /// Horizontal wheel left (or a trackpad swipe).
    Left,
    /// Horizontal wheel right.
    Right,
}

impl Scroll {
    /// The xterm button code: the wheel is buttons 64–67.
    fn code(self) -> u8 {
        match self {
            Scroll::Up => 64,
            Scroll::Down => 65,
            Scroll::Left => 66,
            Scroll::Right => 67,
        }
    }

    /// This wheel direction with `Ctrl` held — zoom, in most applications
    /// that bind it.
    #[must_use]
    pub fn ctrl(self) -> ScrollChord {
        ScrollChord::from(self).ctrl()
    }

    /// This wheel direction with `Alt` held.
    #[must_use]
    pub fn alt(self) -> ScrollChord {
        ScrollChord::from(self).alt()
    }

    /// This wheel direction with `Shift` held — horizontal scrolling, in
    /// most applications that bind it.
    #[must_use]
    pub fn shift(self) -> ScrollChord {
        ScrollChord::from(self).shift()
    }
}

/// A wheel direction plus modifier keys — `Scroll::Up.ctrl()`.
///
/// Mirrors [`MouseChord`] for the wheel; anything taking
/// `impl Into<ScrollChord>` accepts a bare [`Scroll`] too. A type of its own
/// rather than a wider `MouseChord`, so that `click_with` cannot be handed a
/// wheel direction and `scroll_with` cannot be handed a button: the two are
/// different gestures on the wire (a wheel notch has no release), and the
/// type keeps that from being a runtime surprise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScrollChord {
    direction: Scroll,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

impl From<Scroll> for ScrollChord {
    fn from(direction: Scroll) -> Self {
        Self {
            direction,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }
}

impl ScrollChord {
    /// Add `Ctrl`.
    #[must_use]
    pub fn ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    /// Add `Alt`.
    #[must_use]
    pub fn alt(mut self) -> Self {
        self.alt = true;
        self
    }

    /// Add `Shift`.
    #[must_use]
    pub fn shift(mut self) -> Self {
        self.shift = true;
        self
    }

    /// The xterm button code: the wheel direction, plus 4 for shift, 8 for
    /// alt and 16 for control — the same arithmetic a click uses.
    fn code(self) -> u8 {
        self.direction.code()
            + 4 * u8::from(self.shift)
            + 8 * u8::from(self.alt)
            + 16 * u8::from(self.ctrl)
    }
}

/// A mouse button, for [`Terminal::click_with`], [`Terminal::drag`],
/// [`Terminal::mouse_down`] and [`Terminal::mouse_up`].
///
/// Add modifiers the same way [`Key`](crate::Key) does:
/// `MouseButton::Left.ctrl()`.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The primary button — what [`Terminal::click`] sends.
    Left,
    /// The middle button (wheel click).
    Middle,
    /// The secondary button, conventionally a context menu.
    Right,
}

impl MouseButton {
    fn code(self) -> u8 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
        }
    }

    /// This button held with `Ctrl` — the usual multi-select idiom.
    #[must_use]
    pub fn ctrl(self) -> MouseChord {
        MouseChord::from(self).ctrl()
    }

    /// This button held with `Alt`.
    #[must_use]
    pub fn alt(self) -> MouseChord {
        MouseChord::from(self).alt()
    }

    /// This button held with `Shift`.
    #[must_use]
    pub fn shift(self) -> MouseChord {
        MouseChord::from(self).shift()
    }
}

/// A mouse button plus modifier keys — `MouseButton::Left.ctrl()`.
///
/// Mirrors the [`Chord`](crate::Chord) builder for keys; anything taking
/// `impl Into<MouseChord>` accepts a bare [`MouseButton`] too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MouseChord {
    button: MouseButton,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

impl From<MouseButton> for MouseChord {
    fn from(button: MouseButton) -> Self {
        Self {
            button,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }
}

impl MouseChord {
    /// Add `Ctrl`.
    #[must_use]
    pub fn ctrl(mut self) -> Self {
        self.ctrl = true;
        self
    }

    /// Add `Alt`.
    #[must_use]
    pub fn alt(mut self) -> Self {
        self.alt = true;
        self
    }

    /// Add `Shift`.
    #[must_use]
    pub fn shift(mut self) -> Self {
        self.shift = true;
        self
    }

    /// The xterm button code: the button, plus 4 for shift, 8 for alt
    /// and 16 for control.
    fn code(self) -> u8 {
        self.button.code()
            + 4 * u8::from(self.shift)
            + 8 * u8::from(self.alt)
            + 16 * u8::from(self.ctrl)
    }
}

/// The error of a call that the application cannot receive, with the file
/// and line of that call: every function between is `#[track_caller]`.
#[track_caller]
fn refused(message: impl Into<String>) -> Error {
    Error::input(message).placed(Location::caller())
}

/// The error every mouse action shares: bytes the application never
/// asked for would be misparsed as keys.
///
/// It names both ways of getting here. A reset of any tracking mode ends
/// reporting, whichever one was set (#693), so "no `h` was seen" is false
/// of an application that set one mode and reset another, and that is the
/// application whose author needs telling.
#[track_caller]
fn no_mouse_tracking() -> Error {
    refused(
        "the application has not enabled mouse tracking \
         (no CSI ?9/?1000/?1002/?1003 h is in force: none was seen, or \
         reporting was turned off after it, as a CSI ? … l of any of the \
         four does)",
    )
}

/// Refuse a mouse coordinate a real terminal cannot produce.
///
/// `cols`×`rows` is the grid **at the time of the call** — after a
/// [`Terminal::resize`] that shrank the window, a coordinate that was
/// in-bounds earlier is rejected against the new size, and the message
/// says so rather than leaving the size implicit.
#[track_caller]
fn check_mouse_in_grid(col: u16, row: u16, cols: u16, rows: u16) -> Result<()> {
    if col < cols && row < rows {
        return Ok(());
    }
    Err(refused(format!(
        "mouse at ({col}, {row}) is outside the {cols}x{rows} grid \
         (columns x rows at the time of the call; valid cells are \
         col 0..{}, row 0..{})",
        cols.saturating_sub(1),
        rows.saturating_sub(1),
    )))
}

/// A POSIX signal for [`Terminal::signal`]: the graceful-shutdown set.
///
/// Note the difference from typing: `send(Key::Ctrl('c'))` writes the
/// `0x03` byte *through the PTY* (an app in raw mode reads it; in cooked
/// mode the line discipline turns it into `SIGINT`), while
/// `signal(Signal::Int)` delivers the signal directly via `kill(2)`,
/// bypassing the terminal entirely.
///
/// Marked `#[non_exhaustive]`: these seven are the graceful-shutdown set,
/// not the signal set — POSIX has around thirty, and `SIGWINCH`,
/// `SIGCONT`, `SIGTSTP` and `SIGPIPE` are all things a terminal
/// application reacts to. Like [`Key`](crate::Key), a `Signal` is
/// constructed rather than matched, so the attribute leaves room for those
/// without spending a major version on each. Naming every variant is
/// therefore still not exhaustive:
///
/// ```compile_fail
/// # use termlens::Signal;
/// fn number(s: Signal) -> u8 {
///     match s {
///         Signal::Int => 2,
///         Signal::Quit => 3,
///         Signal::Kill => 9,
///         Signal::Term => 15,
///         Signal::Hup => 1,
///         Signal::Usr1 => 10,
///         Signal::Usr2 => 12,
///     }
/// }
/// ```
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Signal {
    /// `SIGINT` — interactive interrupt (what Ctrl-C means).
    Int,
    /// `SIGTERM` — the polite termination request.
    Term,
    /// `SIGHUP` — the controlling terminal hung up.
    Hup,
    /// `SIGQUIT` — quit (often with a core dump).
    Quit,
    /// `SIGUSR1` — user-defined; commonly "reload" or "toggle".
    Usr1,
    /// `SIGUSR2` — user-defined.
    Usr2,
    /// `SIGKILL` — uncatchable. Prefer letting `Drop` clean up; send this
    /// only to test how your supervisor reacts to a hard kill.
    Kill,
}

#[cfg(unix)]
impl Signal {
    fn raw(self) -> libc::c_int {
        match self {
            Signal::Int => libc::SIGINT,
            Signal::Term => libc::SIGTERM,
            Signal::Hup => libc::SIGHUP,
            Signal::Quit => libc::SIGQUIT,
            Signal::Usr1 => libc::SIGUSR1,
            Signal::Usr2 => libc::SIGUSR2,
            Signal::Kill => libc::SIGKILL,
        }
    }
}

/// Cells a recording holds before its oldest frames are dropped:
/// [`TerminalBuilder::record_budget`]'s default.
const DEFAULT_RECORD_BUDGET: usize = 2_000_000;

/// The frames a `Recorder` has collected, shared with the reader thread,
/// which pushes every completed frame here until the recorder is stopped,
/// and all else that [`Recorder::stop`] has to know of the terminal.
///
/// Its lock is taken with the terminal's state held, by the reader, so
/// nothing may take the state while it holds this. A recorder takes only
/// this one: whoever stops or drops it may be a wait's predicate, which
/// runs with the state held (#914).
#[derive(Debug)]
struct RecordingState {
    started: Instant,
    frames: VecDeque<(Duration, Screen)>,
    /// The frames' cells, and as many as take the memory of the history rows
    /// that only the frames still hold ([`Screen::history_beyond`]).
    cells: usize,
    budget: usize,
    /// The image data the frames hold, each payload once: the frames share
    /// it through `Arc`s, keyed by the data's address and length, with how
    /// many frames hold each. An address cannot be reused while a frame
    /// here keeps the allocation alive, and the entry goes with the last.
    images: HashMap<(usize, usize), usize>,
    image_bytes: usize,
    /// [`TerminalBuilder::capture_graphics`]: the recording keeps no more
    /// image data than the terminal does (#855).
    image_budget: usize,
    dropped: u64,
    /// Whether a frame has completed in the terminal, in this recording or
    /// before it.
    frame_seen: bool,
    /// Whether the application is inside an update, as of the last read.
    open_update: bool,
    /// How the emulator failed, once it has: with what message, and the
    /// screen it froze on.
    failure: Option<(String, Screen)>,
}

impl RecordingState {
    fn new(budget: usize, image_budget: usize) -> Self {
        Self {
            started: Instant::now(),
            frames: VecDeque::new(),
            cells: 0,
            budget,
            images: HashMap::new(),
            image_bytes: 0,
            image_budget,
            dropped: 0,
            frame_seen: false,
            open_update: false,
            failure: None,
        }
    }

    /// Take note of where the terminal is, beside the frames: at the start
    /// of the recording, since it may be over before the next read, and
    /// after each read.
    fn note(&mut self, terminal: &EmuState) {
        self.frame_seen = terminal.frames_seen > 0;
        self.open_update = terminal.in_open_update();
        self.failure = terminal
            .emu_panic
            .as_ref()
            .map(|detail| (detail.clone(), terminal.build_snapshot()));
    }

    fn push(&mut self, frame: Screen) {
        self.frame_seen = true;
        self.cells += usize::from(frame.cols()) * usize::from(frame.rows());
        // The history this frame holds is the terminal's own, and costs
        // nothing yet. What the terminal has let go of since the last frame,
        // that one still holds: such a row is gone from every later frame,
        // and lasts until the last that has it is dropped (#922).
        if let Some((_, last)) = self.frames.back() {
            self.cells += last.history_beyond(&frame);
        }
        self.hold_images(&frame, true);
        self.frames.push_back((self.started.elapsed(), frame));
        // Oldest first, on both bounds, and never the frame just pushed: a
        // frame larger than the cell budget alone is kept, as it always was,
        // and its images are within `capture_graphics` already, since the
        // terminal's own log is.
        //
        // Every frame holds the graphics log as it stood (#855), and with
        // it each image's data; cells alone left a recording of an
        // image-heavy application holding every image it showed, far past
        // the capture bound the terminal keeps.
        while self.frames.len() > 1
            && (self.cells > self.budget || self.image_bytes > self.image_budget)
        {
            if let Some((_, gone)) = self.frames.pop_front() {
                self.cells -= usize::from(gone.cols()) * usize::from(gone.rows());
                if let Some((_, next)) = self.frames.front() {
                    self.cells -= gone.history_beyond(next);
                }
                self.hold_images(&gone, false);
                self.dropped += 1;
            }
        }
    }

    /// Count `frame`'s image data in, or out, once per distinct payload.
    fn hold_images(&mut self, frame: &Screen, hold: bool) {
        for payload in frame.graphics().payloads() {
            let Some(data) = payload.data() else {
                continue;
            };
            let key = (data.as_ptr() as usize, data.len());
            if hold {
                let holders = self.images.entry(key).or_insert(0);
                if *holders == 0 {
                    self.image_bytes += data.len();
                }
                *holders += 1;
            } else if let Some(holders) = self.images.get_mut(&key) {
                *holders -= 1;
                if *holders == 0 {
                    self.images.remove(&key);
                    self.image_bytes -= data.len();
                }
            }
        }
    }
}

/// A recording in progress: every complete frame from
/// [`Terminal::record`] on, timestamped, until [`stop`](Self::stop).
///
/// Dropping it also stops the recording, so a recorder abandoned by an
/// early return or a `?` before `stop` does not leave the reader thread
/// cloning every repaint into a buffer no one can read (#396). The frames
/// are dropped with it; only `stop` hands back a [`Recording`].
///
/// Holds no borrow of the terminal, so the test drives it — `send`,
/// `wait_frame` — while the recording runs. A wait's predicate may stop or
/// drop it too, to end the recording with the screen it waited for.
pub struct Recorder {
    /// The only strong handle that lasts: the terminal's is weak, so the
    /// recording leaves the terminal as the recorder goes.
    state: Arc<Mutex<RecordingState>>,
    /// What the asciicast header says about the recording, taken from the
    /// terminal at [`Terminal::record`] because `stop` has no other way back
    /// to it.
    header: CastHeader,
}

/// The asciicast header fields that are not derived from the frames.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CastHeader {
    /// The command being recorded, for the `title` (#309).
    title: String,
    /// The `TERM` the child was given, for `env.TERM`. The v2 spec calls
    /// `env` "a map of captured environment variables", and termlens already
    /// makes XTGETTCAP's `TN` agree with the child's `TERM`; a constant here
    /// gave a third answer that could be neither (#850).
    term: String,
    /// The grid's (cols, rows) when recording began: the header's size for a
    /// recording with no frame, which otherwise described an 80x24 terminal
    /// that never existed (#850).
    size: (u16, u16),
    /// Unix seconds when recording began, `None` for a clock set before the
    /// epoch. The v2 spec defines `timestamp` as the "Unix timestamp of the
    /// beginning of the recording session"; #309 wrote the export time,
    /// which is later by the recording's length and any wait before the
    /// export, and made two exports of one recording differ (#555, #850).
    started: Option<u64>,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("Recorder")
            .field("frames", &state.frames.len())
            .field("dropped", &state.dropped)
            .finish_non_exhaustive()
    }
}

impl Recorder {
    /// Stop recording and hand back every frame collected, oldest first.
    ///
    /// # Errors
    ///
    /// [`Error::Input`] when the application has never completed a DEC 2026
    /// synchronized update — the diagnosis [`wait_frame`](Terminal::wait_frame)
    /// gives, which names an update begun and not yet ended apart from one
    /// never emitted. A recording is made of complete frames; sampling the grid on a
    /// timer instead would be the torn-frame problem in a new hat.
    /// [`Error::Emulator`] once the emulation has failed, as every wait
    /// returns it: no frame after the failure was seen, so the recording
    /// would end there without saying so.
    #[track_caller]
    pub fn stop(self) -> Result<Recording> {
        let state = self.take();
        // Ahead of the frames, as `resize` puts it ahead of its own refusal
        // (#702): frames completed after the panic were never seen, so
        // "never emitted a synchronized update" could be false, and frames
        // recorded before it made a recording cut at the panic (#776).
        if let Some((detail, screen)) = state.failure {
            return Err(Error::Emulator { detail, screen }
                .placed(Location::caller())
                .recorded());
        }
        if !state.frame_seen && state.open_update {
            // It emitted one and stalled inside it, which "never emitted"
            // misdescribed (#837): the wording wait_frame gives.
            return Err(refused(
                "nothing to record yet — the application began a DEC 2026 synchronized \
                 update and has not ended it (Begin with no End), so no frame has completed. \
                 A recording is made of complete frames, as wait_frame is; stop once the \
                 application has ended the update."
                    .to_owned(),
            ));
        }
        if !state.frame_seen {
            return Err(refused(
                "nothing to record — the application never emitted a DEC 2026 synchronized \
                 update. A recording is made of complete frames, as wait_frame is; an \
                 application that does not bracket its repaints has no frames to record, and \
                 sampling on a timer would record torn ones. Use snapshot_after for what the \
                 screen showed at a moment."
                    .to_owned(),
            ));
        }
        Ok(Recording {
            frames: state.frames.into(),
            dropped: state.dropped,
            header: self.header.clone(),
        })
    }

    /// Take the recording as it is, and leave an empty one with no room for
    /// another frame.
    fn take(&self) -> RecordingState {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut state, RecordingState::new(0, 0))
    }
}

impl Drop for Recorder {
    /// Free the frames now and here. The reader may be about to push one
    /// more, and would then free them all, with the terminal's state held.
    fn drop(&mut self) {
        self.take();
    }
}

/// What a [`Recorder`] collected: complete frames with the time each ended,
/// measured from [`Terminal::record`], oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    frames: Vec<(Duration, Screen)>,
    dropped: u64,
    header: CastHeader,
}

impl Recording {
    /// The frames, oldest first, each with the time its synchronized update
    /// ended, measured from the moment recording started.
    #[must_use]
    pub fn frames(&self) -> &[(Duration, Screen)] {
        &self.frames
    }

    /// How many frames are here.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether no frame was recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Frames dropped to stay within [`TerminalBuilder::record_budget`], for
    /// their cells and the history rows that only they still hold, or within
    /// [`TerminalBuilder::capture_graphics`] for the image data they keep —
    /// the oldest ones, so the recording is honest about being a tail.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// How long the recording spans: the timestamp of its last frame, and
    /// [`Duration::ZERO`] when no frame was recorded.
    ///
    /// The span is measured between [`Terminal::record`] and the end of the
    /// last **complete** frame — not the program's lifetime. A program that
    /// draws its final repaint and then sits at a prompt for a second has a
    /// recording a second shorter than its run, and one whose last repaint
    /// was never bracketed by DEC 2026 markers has no frame to end at.
    #[must_use]
    pub fn duration(&self) -> Duration {
        self.frames.last().map_or(Duration::ZERO, |(at, _)| *at)
    }

    /// The recording as an [asciicast v2] document: a header line, then one
    /// output event per frame at its timestamp, each a full repaint —
    /// home, clear, then the frame through [`Screen::to_ansi`], then the
    /// frame's cursor moved into place and shown or hidden as the test saw
    /// it — which is what the format expects and what `asciinema play` and
    /// `agg` render.
    /// A frame whose geometry differs from the one before it is preceded
    /// by a resize event, so a recording that spans a `resize` replays at
    /// the size each frame was drawn at rather than the first frame's.
    /// termlens ships no image encoder; this is the file those tools turn
    /// into a GIF.
    ///
    /// The header's `width` and `height` are the first frame's size, or the
    /// terminal's size at [`Terminal::record`] when no frame was recorded;
    /// `timestamp` is the second `record` was called in, the "beginning of
    /// the recording session" the format defines, so exporting one
    /// recording twice writes the same document; `env.TERM` is the `TERM`
    /// the child was given; `title` is the command.
    ///
    /// [asciicast v2]: https://docs.asciinema.org/manual/asciicast/v2/
    #[must_use]
    pub fn to_asciicast(&self) -> String {
        let (cols, rows) = self
            .frames
            .first()
            .map_or(self.header.size, |(_, frame)| frame.size());
        // The header is one line of JSON, assembled key by key because two of
        // the four optional keys the v2 spec defines may be absent (#309).
        // Without them a player shows a recording with no date and no name,
        // which is the first question asked of a file attached to a bug
        // report. Order follows the spec's own listing.
        let mut out = format!("{{\"version\": 2, \"width\": {cols}, \"height\": {rows}");
        // A clock set before the epoch has no honest unix timestamp, so the
        // key is omitted rather than written as 0 — a reader that meets no
        // timestamp shows none, where one that meets 1970 shows a wrong date.
        if let Some(started) = self.header.started {
            let _ = write!(out, ", \"timestamp\": {started}");
        }
        let _ = write!(out, ", \"duration\": {:.6}", self.duration().as_secs_f64());
        if !self.header.title.is_empty() {
            let _ = write!(out, ", \"title\": {}", json_string(&self.header.title));
        }
        let _ = writeln!(
            out,
            ", \"env\": {{\"TERM\": {}}}}}",
            json_string(&self.header.term)
        );
        let mut previous_size = self.frames.first().map(|(_, frame)| frame.size());
        for (at, frame) in &self.frames {
            let size = frame.size();
            if previous_size.is_some_and(|previous| previous != size) {
                let (cols, rows) = size;
                out.push_str(&format!(
                    "[{:.6}, \"r\", \"{cols}x{rows}\"]\n",
                    at.as_secs_f64()
                ));
            }
            previous_size = Some(size);
            let mut data = String::from("\x1b[H\x1b[2J");
            // `to_ansi` ends every row with a newline, the bottom one
            // included — right for a file or a paste into a terminal, wrong
            // for a repaint: replayed, that last linefeed sits on the last
            // row and scrolls the whole frame up by one, so the player
            // showed a screen the test never saw (#295). One newline comes
            // off; the rest become CRLF, because a recording is replayed in
            // raw mode where LF alone does not return the carriage.
            let ansi = frame.to_ansi();
            let painted = ansi.strip_suffix('\n').unwrap_or(&ansi);
            data.push_str(&painted.replace('\n', "\r\n"));
            // `to_ansi` carries no cursor, so without these a player leaves
            // its own after the last row painted, visible, on every frame —
            // again a screen the test never saw (#646). The frame's cursor
            // goes where the test saw it, shown or hidden as it was.
            let (row, col, visible) = frame.cursor();
            let _ = write!(
                data,
                "\x1b[{};{}H\x1b[?25{}",
                row + 1,
                col + 1,
                if visible { 'h' } else { 'l' }
            );
            out.push_str(&format!(
                "[{:.6}, \"o\", {}]\n",
                at.as_secs_f64(),
                json_string(&data)
            ));
        }
        out
    }

    /// Write [`to_asciicast`](Self::to_asciicast) to `path`.
    ///
    /// # Errors
    ///
    /// The I/O error, if the file cannot be written.
    pub fn write_asciicast(&self, path: impl AsRef<Path>) -> io::Result<()> {
        std::fs::write(path, self.to_asciicast())
    }
}

/// `text` as a JSON string literal, control characters escaped.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Exit status of the child process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitStatus {
    code: Option<u32>,
    success: bool,
    signal: Option<Box<str>>,
}

impl ExitStatus {
    fn from_pty(status: &portable_pty::ExitStatus) -> Self {
        let signal = status.signal().map(Box::<str>::from);
        Self {
            // A signalled process has no exit status: POSIX gives you one
            // or the other. The OS reports a placeholder (1) in that slot
            // and reporting it back would invent a value.
            code: signal.is_none().then(|| status.exit_code()),
            success: status.success(),
            signal,
        }
    }

    /// True if the child exited successfully (code 0, no fatal signal).
    #[must_use]
    pub fn success(&self) -> bool {
        self.success
    }

    /// The exit code, or `None` when a signal killed the child.
    ///
    /// POSIX gives a process *either* an exit status *or* a terminating
    /// signal, never both, so `None` is the honest answer rather than a
    /// gap in the API. The OS does put a placeholder (1) in the code slot
    /// for a signalled child, and returning it made
    /// `assert_eq!(status.code(), 1)` pass on a `SIGTERM` path — which
    /// would keep passing if the application later started exiting 1 for a
    /// real reason, a different event entirely.
    ///
    /// Mirrors [`std::process::ExitStatus::code`], which is `Option` for
    /// the same reason. [`signal`](Self::signal) has the answer when this
    /// is `None`, and [`Display`](fmt::Display) prints whichever applies.
    #[must_use]
    pub fn code(&self) -> Option<u32> {
        self.code
    }

    /// The signal that terminated the child, if it died from one, as the
    /// host C library describes it — `strsignal(3)`. `None` for a normal
    /// exit.
    ///
    /// The spelling is the platform's, not this crate's: `SIGTERM` reads
    /// `"Terminated"` on glibc and `"Terminated: 15"` on macOS, `SIGKILL`
    /// `"Killed"` and `"Killed: 9"`. A portable assertion therefore uses
    /// `contains`, never `==`:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// # let mut t = termlens::Terminal::builder().args(["-c", "sleep 30"]).spawn("sh")?;
    /// t.signal(termlens::Signal::Term)?;
    /// let status = t.wait_exit()?;
    /// let signal = status.signal().expect("killed, not exited");
    /// assert!(signal.contains("Terminated"), "status: {status}");
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Always `None` on Windows, which has no signals; the example is Unix
    /// for that reason.
    ///
    /// Distinguishing "the app exited 1" from "something killed the app" is
    /// the difference between a failing test and a failing test *harness* —
    /// always assert with the full status in the message, e.g.
    /// `assert_eq!(status.code(), Some(7), "status: {status}")`.
    #[must_use]
    pub fn signal(&self) -> Option<&str> {
        self.signal.as_deref()
    }
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.signal, self.code) {
            // No "(code 1)" tail: that number is the OS placeholder, not a
            // status the process ever returned.
            (Some(signal), _) => write!(f, "killed by signal: {signal}"),
            // How Windows reports a crash: 0xc0000005 is an access violation,
            // and nobody knows it as 3221225477. `std` writes it so too.
            (None, Some(code)) if code >> 31 == 1 => write!(f, "exit code {code:#x}"),
            (None, Some(code)) => write!(f, "exit code {code}"),
            // Neither: not reachable through `from_pty`, but the type
            // allows it, so say so rather than printing a made-up code.
            (None, None) => write!(f, "exited with no status reported"),
        }
    }
}

/// Everything the query responder needs, gathered because it is one
/// decision: what this terminal claims to be when an application asks.
struct Responder {
    respond: bool,
    background: (u8, u8, u8),
    foreground: (u8, u8, u8),
    cell_size: Option<(u16, u16)>,
    graphics: Graphics,
    term_name: String,
}

/// A wrapper for the emulator the next spawn on this thread builds.
#[cfg(test)]
type WrapEmulator = Box<dyn FnOnce(Box<dyn Emulator>) -> Box<dyn Emulator>>;

#[cfg(test)]
thread_local! {
    /// Fault injection for a whole `Terminal`: the next spawn on this thread
    /// hands its emulator to the wrapper set here, so a test can make it
    /// panic on the reader thread and watch every call that reaches it
    /// afterwards. No real input is known to panic vt100 (#619), so this is
    /// the only way to drive the public API down that path (#702).
    static WRAP_EMULATOR: std::cell::RefCell<Option<WrapEmulator>> =
        const { std::cell::RefCell::new(None) };

    /// The next spawn on this thread goes without a duplicate of the
    /// master, as every spawn does on Windows, where portable-pty exposes no
    /// descriptor: that path then runs where a test can fill an input queue
    /// (#771).
    // Already `const`; see HOLDS_LIFECYCLE for why the lint still fires on
    // illumos (#791).
    #[allow(clippy::missing_const_for_thread_local)]
    static NO_MASTER_DUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Shared between the test thread and the PTY reader thread.
struct EmuState {
    emu: Box<dyn Emulator>,
    /// What stands between the program and the emulator on Windows.
    console: Console,
    /// When the last byte arrived (or the terminal was spawned/resized).
    last_activity: Instant,
    /// When the last byte arrived (or the terminal was spawned). Not when it
    /// was resized: that is the test's doing, and a program that has ended
    /// says nothing to it.
    last_output: Instant,
    /// Set once the PTY read side reaches EOF; nothing more can arrive.
    eof: bool,
    /// The emulator panicked while processing output, with its message.
    ///
    /// Set on the reader thread; read by every screen-based wait, which
    /// fails at once rather than running to a deadline against a grid that
    /// stopped advancing (#211). Once set, the emulator is never called
    /// again — after a panic its state means nothing — so the snapshot
    /// frozen in `snapshot_cache` is what every later observation returns.
    emu_panic: Option<String>,
    /// The input modes as of the last `process` call that returned, which
    /// is what typed input is encoded with once the emulator has panicked
    /// and may no longer be asked (#702). The application set them before
    /// the panic, and nothing after it could have been seen to change them.
    last_input_modes: InputModes,
    /// The reader is holding the incomplete tail of a multi-byte character
    /// for the next read. The emulator never sees a partial character now
    /// that decoding happens before it (#217), so this is what keeps
    /// `wait_idle` from calling a stream that stopped mid-character silence.
    utf8_pending: bool,
    /// Bumped on every state change (bytes, EOF, resize). Lets waiters skip
    /// re-evaluation on spurious wakes, and keys the snapshot cache.
    generation: u64,
    /// The last snapshot built, valid while `generation` is unchanged.
    /// `Screen` is Arc-backed, so serving the cache is a cheap clone.
    snapshot_cache: Option<(u64, Screen)>,
    /// Completed synchronized updates (DEC 2026) observed so far.
    frames_seen: u64,
    /// The number ([`Emulator::updates_begun`]) of the DEC 2026 update that
    /// was open when the last resize landed, while it has neither completed
    /// nor been abandoned since. It was begun at the old size, so its frame
    /// is not the repaint that answers the resize (#836). Kept as a number,
    /// not a flag: a hard reset can close it and a new update begin and end
    /// inside one `process` call, and only the number tells that frame from
    /// the old update's.
    open_at_resize: Option<u64>,
    /// The index of the frame that completed the update open at the last
    /// resize, once it has: `wait_frame` steps past it while no frame has
    /// been returned since that resize. Cleared by every resize.
    stale_frame: Option<u64>,
    /// The most recent completed frames, oldest first, capped at
    /// [`FRAME_HISTORY`]. Several frames can complete inside one read, so
    /// keeping only the newest made rapid intermediate states — a
    /// progress counter ticking 1, 2, 3 in one write — unobservable.
    ///
    /// Each frame carries its `frames_seen` index at publication, which is
    /// what lets a waiter ask for frames *newer than the last one it was
    /// given* rather than rescanning the whole ring forever.
    frames: VecDeque<(u64, Screen)>,
    /// Per-frame cost, kept separately and for longer than `frames`.
    timings: VecDeque<FrameTiming>,
    /// Recordings in progress: every completed frame is handed to each,
    /// timestamped, until its `Recorder` is stopped or dropped (#254). That
    /// ends the recording and leaves it listed here until
    /// [`live_recorders`](Self::live_recorders) next goes through the list.
    recorders: Vec<Weak<Mutex<RecordingState>>>,
    /// Whether to answer recognized terminal queries (builder-configured).
    respond: bool,
    /// Background color reported to OSC 11 queries.
    background: (u8, u8, u8),
    foreground: (u8, u8, u8),
    /// Pixels per character cell, as the test declared them. `None` leaves
    /// `CSI 14 t` / `CSI 16 t` unanswered.
    cell_size: Option<(u16, u16)>,
    /// Inline-graphics support the test declared the terminal has.
    graphics: Graphics,
    /// The `TERM` the child was given, reported back for XTGETTCAP's `TN`
    /// so the two cannot disagree.
    term_name: String,
    /// Distinct queries that went unanswered, in first-seen order, each
    /// with the read it most recently arrived in — timeout errors surface
    /// these so a blocked probe is diagnosable.
    unanswered: Vec<(String, u64)>,
    /// Distinct unanswered shapes beyond `MAX_UNANSWERED`, counted only:
    /// a hash of each, at most `MAX_UNANSWERED_COUNTED`, so a shape asked
    /// again is counted once (#690).
    unanswered_overflow: HashSet<u64>,
    /// Whether a shape arrived past the bound when the count was full.
    unanswered_overflow_saturated: bool,
    /// The most recent unanswered query and the read it arrived in, kept
    /// whether or not the list had room for it: it is the one an
    /// application blocked on a reply is waiting for, so it is named
    /// whatever came before it and decides whether the note claims a cause
    /// (#690).
    latest_unanswered: Option<(String, u64)>,
    /// Query replies the reader could not deliver because the child was
    /// not reading its input — evidence for the diagnosis, not an error.
    replies_dropped: usize,
    /// Replies handed to the writer thread and not yet written, because the
    /// PTY input queue is full, or because input queued before them still is
    /// on its way into it.
    ///
    /// An atomic rather than state behind the lock: the writer thread updates
    /// it, and it must never need the state lock — the rule that the state
    /// lock and the writer lock are never held together is what keeps the
    /// harness from deadlocking itself.
    ///
    /// This is the case the bounded queue exists for, and the one the note
    /// used to miss. Batching answers per read made dropping rare, which is
    /// right — but it also meant a genuinely non-reading application produced
    /// a plain timeout, with the replies stuck in the writer and nothing
    /// saying so.
    replies_pending: Arc<AtomicUsize>,
    /// How the writer thread gets on with them, which the terminal's sends
    /// ask as well.
    flow: Arc<InputFlow>,
    /// Reads delivered by the PTY so far. A query last seen in an earlier
    /// read than this cannot be what the application is blocked on: it
    /// produced output after asking.
    reads: u64,
    /// The bytes of output applied so far, as they came from the PTY.
    bytes_read: u64,
    /// The bytes the reader has taken out of the PTY so far, applied or not:
    /// counted as each read returns, without the state.
    bytes_taken: Arc<AtomicU64>,
    /// When the reader first and last emptied the PTY since the child was
    /// seen reaped, of what has been applied, where nothing but the reads
    /// says so ([`Piece::emptied`]).
    emptied: Option<(Instant, Instant)>,
    /// The emulator's [`drawn`](Emulator::drawn) count as of the last
    /// `process` call that returned, kept here as `last_input_modes` is, so
    /// that it can be read without calling into an emulator that may since
    /// have panicked.
    drawn: u64,
    /// The same of its [`has_shown`](Emulator::has_shown).
    shown: bool,
    /// The generation in which [`has_drawn`](EmuState::has_drawn) last found
    /// the screen of a new terminal.
    untouched_in: Option<u64>,
    /// How many bytes have come since the newest frame in `frames`
    /// completed, or `None` where the grid may have changed besides.
    since_frame: Option<usize>,
    /// The DEC 2026 update that is open, or was last.
    update: Option<Update>,
    /// The silence since the last read, noted while a stillness wait
    /// watches. `None` where more output is known to have come.
    silence: Option<Silence>,
    /// The stillness wait in progress, if there is one, and whether there is,
    /// for the reader to know as it takes output in, without the state.
    watch: Option<Watch>,
    watching: Arc<AtomicBool>,
}

/// A DEC 2026 update the application began.
struct Update {
    /// When it began.
    began: Instant,
    /// The screen as it was then, which a terminal goes on showing until
    /// the update ends, where that was kept: see [`EmuState::update_begun`].
    shown: Option<Screen>,
}

/// How long a Begin is, `CSI ? 2026 h`, in its shortest form.
const BEGIN_LEN: usize = 8;

/// How far apart, in multiples of its cost, the reader's whole comparisons
/// for a stillness wait come: they take at most a quarter of its time.
const WATCH_SPACING: u32 = 3;

/// Ends a stillness wait's [`Watch`] when the wait does, under the lock it
/// already holds; on an unwind, which leaves it unended, by taking the
/// lock when dropped. Left armed, the reader would go on comparing every
/// read with a picture nobody looks at.
struct WatchEnd {
    shared: Arc<Monitor<EmuState>>,
    ended: bool,
}

impl WatchEnd {
    fn end(&mut self, state: &mut EmuState) {
        state.unwatch();
        self.ended = true;
    }
}

impl Drop for WatchEnd {
    fn drop(&mut self) {
        if !self.ended {
            self.shared.lock().unwatch();
        }
    }
}

impl EmuState {
    fn new(
        emu: Box<dyn Emulator>,
        responder: Responder,
        replies_pending: Arc<AtomicUsize>,
    ) -> Self {
        let Responder {
            respond,
            background,
            foreground,
            cell_size,
            graphics,
            term_name,
        } = responder;
        let emu_snapshot = emu.snapshot();
        let last_input_modes = emu.input_modes();
        let (drawn, shown) = (emu.drawn(), emu.has_shown());
        Self {
            emu,
            console: Console::of_this_system(),
            last_input_modes,
            drawn,
            shown,
            untouched_in: None,
            last_activity: Instant::now(),
            last_output: Instant::now(),
            eof: false,
            utf8_pending: false,
            emu_panic: None,
            generation: 0,
            // Seeded so a frozen screen always exists: an emulator that
            // panics on its very first read must still leave the error and
            // `screen()` something true to show, and the blank grid it was
            // spawned with is exactly that.
            snapshot_cache: Some((0, emu_snapshot)),
            frames_seen: 0,
            open_at_resize: None,
            stale_frame: None,
            frames: VecDeque::with_capacity(FRAME_HISTORY),
            timings: VecDeque::new(),
            recorders: Vec::new(),
            respond,
            background,
            foreground,
            cell_size,
            graphics,
            term_name,
            unanswered: Vec::new(),
            unanswered_overflow: HashSet::new(),
            unanswered_overflow_saturated: false,
            latest_unanswered: None,
            replies_dropped: 0,
            replies_pending,
            flow: Arc::default(),
            reads: 0,
            bytes_read: 0,
            bytes_taken: Arc::new(AtomicU64::new(0)),
            emptied: None,
            since_frame: None,
            update: None,
            silence: None,
            watch: None,
            watching: Arc::default(),
        }
    }

    /// Record a query we did not answer, keyed on its printable shape.
    ///
    /// Bounded: the set is application-controlled (every distinct
    /// `CSI … n` is its own shape), so a probing application must not be
    /// able to grow it without limit — the same reasoning as
    /// `OSC_CAPTURE_MAX` in `emu/seq.rs`.
    fn note_unanswered(&mut self, shape: String) {
        let reads = self.reads;
        if let Some(entry) = self.unanswered.iter_mut().find(|(seen, _)| *seen == shape) {
            // Asked again: judge it by the most recent occurrence.
            entry.1 = reads;
        } else if self.unanswered.len() < MAX_UNANSWERED {
            self.unanswered.push((shape.clone(), reads));
        } else {
            let hash = shape_hash(&shape);
            if self.unanswered_overflow.len() < MAX_UNANSWERED_COUNTED {
                self.unanswered_overflow.insert(hash);
            } else if !self.unanswered_overflow.contains(&hash) {
                self.unanswered_overflow_saturated = true;
            }
        }
        self.latest_unanswered = Some((shape, reads));
    }

    /// Build the reply for a query, or record it as unanswered. Pure
    /// computation under the state lock; the caller does the writing.
    fn answer(&mut self, query: &Query) -> Option<Vec<u8>> {
        fn osc_color(code: u8, (r, g, b): (u8, u8, u8), st: bool) -> Vec<u8> {
            let widen = |v: u8| u16::from(v) << 8 | u16::from(v);
            let terminator = if st { "\x1b\\" } else { "\x07" };
            format!(
                "\x1b]{code};rgb:{:04x}/{:04x}/{:04x}{terminator}",
                widen(r),
                widen(g),
                widen(b)
            )
            .into_bytes()
        }

        if !self.respond {
            self.note_unanswered(query_shape(query));
            return None;
        }
        let reply = match query {
            Query::CursorPosition { private } => {
                // Report exactly the cursor as of the query byte: the
                // emulator stopped there, so this cannot include later
                // output. 1-based on the wire, and relative to the top
                // margin under origin mode.
                let (row, col) = self.emu.reported_position();
                let prefix = if *private { "?" } else { "" };
                format!("\x1b[{prefix}{};{}R", row + 1, col + 1).into_bytes()
            }
            Query::OperatingStatus => b"\x1b[0n".to_vec(),
            // VT220 with ANSI color. By default nothing is claimed that the
            // emulator cannot render; `4` (sixel) appears only when a test
            // declared it, which is the author stating which terminal is
            // being simulated rather than the harness inventing a claim.
            // DECID (`ESC Z`) is DA1 to xterm (#833).
            Query::PrimaryDa | Query::Decid => match self.graphics {
                Graphics::Sixel => b"\x1b[?62;4;22c".to_vec(),
                _ => b"\x1b[?62;22c".to_vec(),
            },
            Query::SecondaryDa => b"\x1b[>1;10;0c".to_vec(),
            Query::TextAreaSize => {
                let (rows, cols) = self.emu.size();
                format!("\x1b[8;{rows};{cols}t").into_bytes()
            }
            // Pixel geometry, answered only from a declared cell size.
            // Unconfigured, these stay unanswered and named in the next
            // timeout: zero is what a real terminal reports when it has no
            // pixel geometry, and applications are written to read that as
            // "unknown" — so silence keeps an existing suite on the path it
            // takes today instead of moving it onto a pixel branch.
            Query::CellSizePixels => match self.cell_size {
                Some((w, h)) => format!("\x1b[6;{h};{w}t").into_bytes(),
                None => {
                    self.note_unanswered(query_shape(query));
                    return None;
                }
            },
            Query::WindowSizePixels => match self.cell_size {
                Some((w, h)) => {
                    let (rows, cols) = self.emu.size();
                    let height = u32::from(rows) * u32::from(h);
                    let width = u32::from(cols) * u32::from(w);
                    format!("\x1b[4;{height};{width}t").into_bytes()
                }
                None => {
                    self.note_unanswered(query_shape(query));
                    return None;
                }
            },
            // The kitty capability probe. Answered only when a test declared
            // kitty support; otherwise it stays a named-but-unanswered query,
            // which is what it was before there was any way to declare.
            //
            // Declared, it is answered as kitty answers it
            // (`grman_handle_command` and `finish_command_response_with_keys`
            // in kitty's `graphics.c`), which is not always (#639): a query
            // naming no image id (`i=` absent or 0, whatever `I=` says) is
            // refused with no reply at all, `q=1` suppresses an `OK` and
            // `q=2` every reply. "Set it to 1 to suppress OK responses and to
            // 2 to suppress failure responses" (the protocol's "Suppressing
            // responses from the terminal"). termlens used to answer all
            // four `OK`, putting bytes into an input stream the application
            // had asked to keep clean.
            //
            // And what kitty's loader made of the query's data decides the
            // rest (#672), as the tracker worked it out: see `KittyLoad`.
            Query::KittyGraphics {
                id,
                number,
                placement,
                quiet,
                load,
                shape,
            } => {
                if self.graphics != Graphics::Kitty {
                    self.note_unanswered(shape.clone());
                    return None;
                }
                let nonzero = |value: &Option<u32>| value.filter(|&value| value != 0);
                // Before anything else, for every action: "Must not specify
                // both image id and image number", and the reply echoes the
                // keys of the command it refuses (#672). It was `OK`.
                if let (Some(id), Some(number)) = (nonzero(id), nonzero(number)) {
                    if *quiet >= 2 {
                        return None;
                    }
                    let placement = nonzero(placement).map_or(String::new(), |p| format!(",p={p}"));
                    return Some(
                        format!(
                            "\x1b_Gi={id},I={number}{placement};\
                             EINVAL:Must not specify both image id and image number\x1b\\"
                        )
                        .into_bytes(),
                    );
                }
                match (nonzero(id), load) {
                    // kitty refuses it ("Query graphics command without
                    // image id") and its error reply needs an id to go to,
                    // so nothing comes back. Named, since an application
                    // that waits for an answer will wait for ever — unless
                    // it asked for silence (`q=2`), and was given it:
                    // naming the query in a timeout would blame it for a
                    // reply the application said it did not want.
                    (None, _) => {
                        if *quiet < 2 {
                            self.note_unanswered(shape.clone());
                        }
                        return None;
                    }
                    (Some(id), KittyLoad::Loaded) => {
                        if *quiet >= 1 {
                            return None;
                        }
                        format!("\x1b_Gi={id};OK\x1b\\").into_bytes()
                    }
                    // An error, which only `q=2` silences.
                    (Some(id), KittyLoad::Gone) => {
                        if *quiet >= 2 {
                            return None;
                        }
                        format!(
                            "\x1b_Gi={id};EILSEQ:More payload loading refers to non-existent image\x1b\\"
                        )
                        .into_bytes()
                    }
                    (Some(id), KittyLoad::Refused(refusal)) => {
                        if *quiet >= 2 {
                            return None;
                        }
                        format!("\x1b_Gi={id};{}\x1b\\", refusal.error()).into_bytes()
                    }
                    // No data loaded yet and no error: kitty says nothing
                    // (`finish_command_response` returns no reply), and a
                    // load the query joined never answers it later. Named
                    // unless `q=` asked for silence.
                    (Some(_), KittyLoad::Pending) => {
                        if *quiet == 0 {
                            self.note_unanswered(shape.clone());
                        }
                        return None;
                    }
                }
            }
            Query::OscColor {
                code: 11,
                st_terminated,
            } => osc_color(11, self.background, *st_terminated),
            Query::OscColor {
                code,
                st_terminated,
            } => osc_color(*code, self.foreground, *st_terminated),
            // A list: one reply per colour held, in the order asked, and
            // the colours not held named (#833).
            Query::OscColors {
                codes,
                named,
                shape,
                st_terminated,
            } => {
                if *named {
                    self.note_unanswered(shape.clone());
                }
                let replies: Vec<u8> = codes
                    .iter()
                    .flat_map(|&code| {
                        let rgb = if code == 11 {
                            self.background
                        } else {
                            self.foreground
                        };
                        osc_color(code, rgb, *st_terminated)
                    })
                    .collect();
                replies
            }
            Query::RequestMode(mode) => {
                // DECRPM. Reporting 0 ("not recognized") for anything we
                // do not track exactly is deliberate — see
                // `Emulator::mode_state`.
                let value = self.emu.mode_state(*mode).report_value();
                format!("\x1b[?{mode};{value}$y").into_bytes()
            }
            Query::RequestAnsiMode(mode) => {
                let value = self.emu.ansi_mode_state(*mode).report_value();
                format!("\x1b[{mode};{value}$y").into_bytes()
            }
            Query::RequestTermcap { names, cut, shape } => {
                // The mode as of this query: processing stops at each query,
                // so a DECCKM ahead of it in the same read is applied and
                // one after it is not, as for DECRPM above.
                let application_cursor = self.emu.input_modes().application_cursor;
                match termcap_reply(names, &self.term_name, application_cursor) {
                    Some(reply) => {
                        if *cut {
                            // The names past the bound get no reply, and an
                            // application may wait for the last one's.
                            self.note_unanswered(format!(
                                "{shape}… (the names past {TERMCAP_NAMES_MAX} bytes)"
                            ));
                        }
                        reply
                    }
                    None => {
                        // Nothing in the request was even readable as a hex
                        // name, so there is no cap to answer or decline.
                        self.note_unanswered(shape.clone());
                        return None;
                    }
                }
            }
            Query::Unanswerable(shape) => {
                self.note_unanswered(shape.clone());
                return None;
            }
        };
        Some(reply)
    }

    /// Answer what the console asks before it starts the program. It waits
    /// for that, so a test that leaves the program without answers
    /// (`answer_queries(false)`) does not leave the console without them.
    fn answer_the_console(&mut self, question: &Query) -> Option<Vec<u8>> {
        let respond = std::mem::replace(&mut self.respond, true);
        let reply = self.answer(question);
        self.respond = respond;
        reply
    }

    /// Whether all that the application had written at `began` is on the
    /// grid. `left` says whether the PTY has output nobody has read yet,
    /// `None` where nothing says, and `held` whether the reader has some that
    /// it has not applied.
    fn has_taken_in(&self, began: Instant, left: Option<bool>, held: bool) -> Check<()> {
        let quiet = match left {
            Some(true) => return Check::Wait,
            Some(false) => began,
            None => match self.console.kind().silence_before_a_resize() {
                Some(silence) => began.max(self.last_output) + silence,
                None => return Check::Done(()),
            },
        };
        if held {
            Check::Wait
        } else if Instant::now() < quiet {
            Check::WaitUntil(quiet)
        } else {
            Check::Done(())
        }
    }

    /// Record a state change: waiters must re-evaluate, snapshots rebuild.
    fn touch(&mut self) {
        self.last_activity = Instant::now();
        self.generation += 1;
    }

    /// Record a change that output made.
    fn touch_by_output(&mut self) {
        self.touch();
        self.last_output = self.last_activity;
    }

    /// Snapshot the screen and remember it, rebuilding only if the state
    /// changed since the last stored snapshot. An unchanged terminal costs
    /// one Arc clone per call.
    ///
    /// Every wait takes its screens here, as `screen()` does, so the one
    /// remembered is the last a test saw, and that is the one an emulator
    /// panic freezes (#775). The waits used to take theirs without storing
    /// them, so the panic froze whatever `screen()` had last stored, often
    /// the blank grid from the spawn. Storing costs two reference counts
    /// on a screen that was built anyway. Measured on `seq 1 300000` under
    /// a `wait_until` that evaluated it about 550 times, in two sets of 15
    /// release runs each way, one way after the other: a median of 514 and
    /// 515 ms without storing, 508 and 510 ms with it. That is noise, where
    /// the waits' reason for not storing had been ~3% on such a stream.
    fn snapshot(&mut self) -> Screen {
        if let Some((generation, screen)) = &self.snapshot_cache {
            if *generation == self.generation {
                return screen.clone();
            }
        }
        let screen = self.build_snapshot();
        self.snapshot_cache = Some((self.generation, screen.clone()));
        screen
    }

    /// The grid's size as `(cols, rows)`, as a snapshot reports it, without
    /// building one. `record`, `resize` and every mouse call (#945) built one
    /// under this lock to read two numbers, which took 600 ms at 1000x1000 in
    /// a debug build, and would still take 100 after a full repaint. Once the
    /// emulator has panicked it is never called again (#211), and the size is
    /// the frozen screen's.
    fn size(&self) -> (u16, u16) {
        if self.emu_panic.is_some() {
            if let Some((_, screen)) = &self.snapshot_cache {
                return screen.size();
            }
        }
        let (rows, cols) = self.emu.size();
        (cols, rows)
    }

    /// Build a snapshot and stamp on the state the emulator does not own.
    ///
    /// After the emulator has panicked this returns the last screen taken
    /// before it did, and never calls into the emulator again: its grid is
    /// then in whatever state the panic left it, and reading it could panic
    /// a second time — on the *test* thread, where it would surface as a
    /// crash rather than as the typed error the waits produce (#211).
    fn build_snapshot(&self) -> Screen {
        if self.emu_panic.is_some() {
            if let Some((_, screen)) = &self.snapshot_cache {
                return screen.clone();
            }
        }
        self.emu.snapshot().with_repaints(self.frames_seen)
    }

    /// The modes typed input is encoded with: the emulator's own while it
    /// is healthy, and the last ones it reported once it has panicked.
    fn input_modes(&self) -> InputModes {
        if self.emu_panic.is_some() {
            return self.last_input_modes;
        }
        self.emu.input_modes()
    }

    /// Whether the application is inside a DEC 2026 update it began and has
    /// not ended. False once the emulator has panicked, since it is never
    /// asked again (#211), and an emulator failure is reported ahead of
    /// anything this decides.
    fn in_open_update(&self) -> bool {
        self.emu_panic.is_none() && self.emu.in_sync_update()
    }

    /// Whether the application has drawn anything that can be seen since it
    /// was started (#988): a character other than a space or an image,
    /// whatever became of it since, or a coloured cell, or the cursor away
    /// from the top left and not hidden, as they are now. A title, a mode or
    /// a clear draws nothing. Windows' own console carries a clear out by
    /// painting every row, and leaves a hidden cursor on the last one.
    fn has_drawn(&mut self) -> bool {
        if self.shown {
            return true;
        }
        if self.untouched_in != Some(self.generation) {
            let untouched = self.snapshot().is_untouched();
            self.untouched_in = untouched.then_some(self.generation);
        }
        self.untouched_in.is_none()
    }

    /// Whether the DEC 2026 update the application is inside may be one it
    /// never ends: it has been open for `quiet`, or no update has ended
    /// since a wait began, when `frames_before` had. An application that
    /// repaints without a pause is inside one at almost any moment, and
    /// goes on to end each (#918).
    fn stuck_in_update(&self, quiet: Duration, frames_before: u64) -> bool {
        self.in_open_update()
            && (self.frames_seen == frames_before
                || self
                    .update
                    .as_ref()
                    .is_none_or(|update| update.began.elapsed() >= quiet))
    }

    /// The application began a DEC 2026 update, and `rest` follows in the
    /// same read. Until it ends, a terminal shows the screen as it is now
    /// (#918), so that is kept where anybody may ask what is on display
    /// before then: for a stillness wait in progress, and unless `rest`
    /// ends the update. Where nothing has come since the last frame, that
    /// frame is the screen, and costs nothing to keep.
    fn update_begun(&mut self, rest: &[u8]) {
        let shown = if self.since_frame == Some(BEGIN_LEN) {
            self.frames.back().map(|(_, frame)| frame.clone())
        } else if self.watch.is_some() && !self.emu.update_ends_in(rest) {
            Some(self.build_snapshot())
        } else {
            None
        };
        self.update = Some(Update {
            began: Instant::now(),
            shown,
        });
    }

    /// What a terminal shows: the grid, or while a DEC 2026 update is open
    /// the screen from before it began, with the bells rung since, which no
    /// update holds back. `None` where that is not known, an update begun
    /// before the wait that asks.
    fn on_display(&mut self) -> Option<Screen> {
        if self.in_open_update() {
            let shown = self.update.as_ref()?.shown.clone()?;
            Some(shown.with_bells(self.emu.bells()))
        } else {
            Some(self.snapshot())
        }
    }

    /// A wait hands `screen` back, one that may be older than the grid: what
    /// was on display while an update is open. An emulator that panics later
    /// freezes the last screen a wait or `screen()` took, so it is kept as
    /// that, under a generation that is over, so that nobody is given it for
    /// the grid (#775).
    fn show(&mut self, screen: &Screen) {
        if self.in_open_update() {
            self.snapshot_cache = Some((self.generation.wrapping_sub(1), screen.clone()));
        }
    }

    /// Whether another picture was on display at a pause since a stillness
    /// wait's last look (#899).
    fn moved(&self) -> bool {
        self.watch.as_ref().is_some_and(|watch| watch.moved)
    }

    /// A stillness wait's look has found a picture: `anew` if it is to hold
    /// still from here on, whatever was seen before.
    fn found(&mut self, anew: bool) {
        if let Some(watch) = &mut self.watch {
            watch.found(anew, Instant::now());
        }
    }

    /// The wait is about to let the reader run again: compare from here on
    /// with `looked`, which it has just found on display, unchanged since as
    /// it held the lock. Copied for the cheap comparison only now, so that a
    /// wait that settles on its first look copies nothing.
    fn watch_from_here(&mut self, looked: &Screen) {
        let kept = self.emu_panic.is_none() && !self.in_open_update();
        if kept {
            self.emu.keep_picture();
        }
        if let Some(watch) = &mut self.watch {
            watch.looked = Some(looked.clone());
            watch.kept = kept;
        }
    }

    /// More output is about to be applied: for a stillness wait, compare
    /// what has been on display until now with the picture its last look
    /// found (see [`Watch`]). `pause` is from when until when the application
    /// had paused, if it had.
    ///
    /// After a pause the whole picture is compared. In the middle of output
    /// only the size, the cursor and a few rows of the grid are, and the
    /// whole picture, as a costly look is put off (#854), once
    /// [`WATCH_SPACING`] times what the last whole comparison cost has
    /// passed. On a grid where one costs more than a read, comparing it at
    /// every read slowed the reader until it fell behind output that never
    /// pauses.
    fn compare_display(&mut self, pause: Option<(Instant, Instant)>) {
        let Some(mut watch) = self.watch.take() else {
            return;
        };
        if let (false, Some(looked)) = (watch.moved, &watch.looked) {
            let began = Instant::now();
            let whole = pause.is_some() || watch.whole_after.is_none_or(|after| began >= after);
            let another = if !self.in_open_update() && watch.kept {
                self.emu.picture_changed(whole)
            } else {
                whole
                    && self
                        .on_display()
                        .is_some_and(|shown| !shown.same_picture(looked))
            };
            let ended = Instant::now();
            if whole {
                watch.whole_after = Some(ended + (ended - began) * WATCH_SPACING);
            }
            watch.compared(another, pause, ended);
        }
        self.watch = Some(watch);
    }

    /// A stillness wait begins: watch what is on display for it.
    fn begin_watch(&mut self) {
        self.watch = Some(Watch::default());
        self.watching.store(true, Ordering::SeqCst);
    }

    /// The stillness wait is over: stop comparing, and drop the copy.
    fn unwatch(&mut self) {
        self.watching.store(false, Ordering::SeqCst);
        if self.watch.take().is_some() && self.emu_panic.is_none() {
            self.emu.forget_picture();
        }
    }

    /// The recordings still in progress, and the list rid of the others.
    fn live_recorders(&mut self) -> Vec<Arc<Mutex<RecordingState>>> {
        self.recorders
            .retain(|recorder| recorder.strong_count() > 0);
        self.recorders.iter().filter_map(Weak::upgrade).collect()
    }

    /// Run `work`, which calls into the emulator, on the reader thread. The
    /// emulation is a dependency, and a panic there propagates nowhere, so
    /// it is caught here and turned into a fact about the terminal that
    /// every wait can report (#211). Not run at all once one has: the grid is
    /// in whatever state the panic left it.
    ///
    /// Then the recorders are told where that leaves the terminal, which
    /// they cannot ask when they are stopped (#914).
    fn emulate(&mut self, work: impl FnOnce(&mut Self)) {
        if self.emu_panic.is_some() {
            return;
        }
        // AssertUnwindSafe: after a panic the state is only ever read again
        // through the frozen snapshot.
        let done = panic::catch_unwind(AssertUnwindSafe(|| work(self)));
        if let Err(payload) = done {
            // Freeze the last good screen before `touch()` can invalidate
            // the cache, so the error carries the grid as it stood when the
            // emulator was last coherent: the last screen a wait or
            // `screen()` took, since each of them stores what it takes
            // (#775).
            let frozen = self
                .snapshot_cache
                .take()
                .map_or_else(|| self.build_snapshot(), |(_, screen)| screen);
            self.emu_panic = Some(panic_detail(&*payload));
            self.snapshot_cache = Some((self.generation, frozen));
        }
        for recorder in self.live_recorders() {
            recorder
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .note(self);
        }
    }

    /// The error every screen-based wait returns once the emulator has
    /// failed. `None` while it is healthy.
    fn emulator_failure(&self) -> Option<Error> {
        self.emu_panic.as_ref().map(|detail| {
            Error::Emulator {
                detail: detail.clone(),
                // The frozen screen: the emulator is not asked again.
                screen: self.build_snapshot(),
            }
            .recorded()
        })
    }

    /// What the stream ends inside, when it ends inside something a quiet
    /// terminal is not settled in: an escape sequence, named as received,
    /// or a character whose remaining bytes the reader is holding back for.
    /// The DEC 2026 update is the third such thing, named on its own.
    fn unfinished(&self) -> Option<String> {
        if let Some(sequence) = self.emu.open_sequence() {
            return Some(format!("an unfinished escape sequence (`{sequence}`)"));
        }
        self.utf8_pending
            .then(|| "an incomplete UTF-8 character".to_owned())
    }

    /// The timeout note's clause on the terminal replies the application
    /// has not had, or nothing.
    ///
    /// That replies are still queued does not say that the application is
    /// not reading: they wait their turn behind the input sent before them,
    /// and while that is still going in, the application is taking it. A wait
    /// after a send that had given up on a slow reader said "not reading"
    /// all the same, one error after the send's had said the opposite
    /// (#942).
    fn backlog_note(&self) -> String {
        let waiting = self.replies_pending.load(Ordering::Relaxed);
        let undelivered = self.replies_dropped + waiting;
        let replies = |n: usize| match n {
            1 => "1 terminal reply".to_owned(),
            n => format!("{n} terminal replies"),
        };
        if undelivered == 0 {
            String::new()
        } else if waiting > 0 && self.flow.reading(LATELY).is_some() {
            let wait = if waiting == 1 { "waits" } else { "wait" };
            let dropped = match self.replies_dropped {
                0 => String::new(),
                n => format!(", and {n} more could not be queued"),
            };
            format!(
                " — note: the application is still reading the input sent to it \
                 ({} {wait} behind what it has not read yet{dropped})",
                replies(waiting)
            )
        } else {
            format!(
                " — note: the application is not reading its input \
                 ({} could not be delivered)",
                replies(undelivered)
            )
        }
    }

    /// Said where not one byte has come from a Windows console. Each asks the
    /// terminal something before it starts the program, so the empty screen
    /// is no doing of the program (#978).
    ///
    /// A console is not to blame before it had its time. Of 11,997 starts
    /// that `tests/conpty_probe.rs` timed, on runners with up to eight busy
    /// threads on four processors, the longest took 2.4 s to the first byte.
    /// The limit is under the default timeout, so that a test with that one
    /// gets the advice that helps.
    fn silent_console_note(&self) -> &'static str {
        const HAS_STARTED_BY: Duration = Duration::from_secs(4);
        let heard = self.bytes_taken.load(Ordering::SeqCst) > 0;
        if heard || self.console.kind() == Kind::Nothing {
            return "";
        }
        if self.last_output.elapsed() < HAS_STARTED_BY {
            return " — note: the Windows console has sent nothing yet, not even \
                    the question it asks before it starts a program, so the \
                    program has most likely not started. On a busy machine that \
                    can take two seconds or more: give the wait more time";
        }
        " — note: the Windows console has sent nothing at all, not even the \
         question it asks before it starts a program, so the program has most \
         likely not started. This is a fault of the console that shows when \
         many start at once: run the test again"
    }

    /// The note of a wait that ran out of time on what the application asked
    /// the terminal: [`query_note`](Self::query_note) names the questions
    /// termlens knows, and this one any other it can have asked (#993).
    ///
    /// Whether a sequence that nobody carried out is a question cannot be
    /// told from it. But an application that waits for the answer writes
    /// nothing after it, so the last one is named, and only while it is the
    /// last thing the application wrote. That it waits is not claimed: of 19
    /// installed programs, `vim -u NONE` ends its first picture with
    /// `CSI ? 4 m`, a question, and goes on without the answer.
    fn asked_note(&self) -> String {
        let note = self.query_note();
        // A panicked emulator is never asked again (#211).
        let last = match self.emu_panic {
            None => self.emu.ends_unheeded(),
            Some(_) => None,
        };
        match last {
            None => note,
            Some(last) => format!(
                "{note} — note: the last thing the application wrote was `{last}`, which \
                 termlens does not carry out; if it waits for an answer to that, none \
                 will come"
            ),
        }
    }

    /// One-line diagnosis when a query went unanswered, appended to every
    /// wait's error — a probing app blocked on a reply is otherwise
    /// indistinguishable from a hung one.
    ///
    /// Causation is claimed only for queries the application has *not*
    /// visibly moved past. If output arrived in a later read than the
    /// query, the application asked and carried on, so the query is
    /// reported as context instead. Counting reads rather than bytes is
    /// deliberate: the emulator stops at the query byte and processes the
    /// rest of the same chunk, so output the application batched into the
    /// same `write` as its probe is not evidence of progress.
    ///
    /// The most recent query is always named, first when it is the cause,
    /// and it alone decides the verdict: it is the one asked after the last
    /// output, so if the application moved past it, it moved past them
    /// all. The bounded list could leave it out, and the note then blamed
    /// none of the eight it named, and none at all (#690).
    fn query_note(&self) -> String {
        let backlog = self.backlog_note();
        if self.unanswered.is_empty() {
            return format!("{}{backlog}", self.silent_console_note());
        }
        let mut blocking: Vec<&str> = Vec::new();
        let mut moved_past: Vec<&str> = Vec::new();
        for (shape, seen_at) in &self.unanswered {
            if *seen_at == self.reads {
                blocking.push(shape);
            } else {
                moved_past.push(shape);
            }
        }
        // The most recent query, when the list had no room for it: named
        // with the rest, and so not one of the "more".
        let mut overflow = self.unanswered_overflow.len();
        if let Some((latest, seen_at)) = &self.latest_unanswered {
            if !self.unanswered.iter().any(|(shape, _)| shape == latest) {
                if self.unanswered_overflow.contains(&shape_hash(latest)) {
                    overflow -= 1;
                }
                if *seen_at == self.reads {
                    blocking.insert(0, latest);
                } else {
                    moved_past.push(latest);
                }
            }
        }
        let more = match (overflow, self.unanswered_overflow_saturated) {
            (_, true) => format!(", and at least {overflow} more"),
            (0, false) => String::new(),
            (n, false) => format!(", and {n} more"),
        };
        if blocking.is_empty() {
            format!(
                "{backlog} — note: the application queried the terminal \
                 ({}{more}) and received no answer, but produced output \
                 afterwards, so that is probably not why this wait failed",
                moved_past.join(", ")
            )
        } else {
            format!(
                "{backlog} — note: the application queried the terminal \
                 ({}{more}) and received no answer; if it is blocked waiting \
                 for that reply, this is the cause",
                blocking.join(", ")
            )
        }
    }
}

/// Configures and spawns a [`Terminal`].
///
/// ```
/// use std::time::Duration;
/// use termlens::Terminal;
///
/// # fn main() -> termlens::Result<()> {
/// let mut t = Terminal::builder()
///     .size(80, 24)
///     .timeout(Duration::from_secs(10))
///     .args(["-c", "echo builder-doc; read quit"])
///     .spawn("sh")?;
/// t.wait_until(|s| s.contains("builder-doc"))?;
/// # t.send(termlens::Key::Enter)?; // release `read quit`
/// # t.wait_exit()?; Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct TerminalBuilder {
    cols: u16,
    rows: u16,
    timeout: Duration,
    args: Vec<OsString>,
    env_clear: bool,
    envs: Vec<(OsString, OsString)>,
    cwd: Option<PathBuf>,
    answer_queries: bool,
    background: (u8, u8, u8),
    foreground: (u8, u8, u8),
    scrollback: usize,
    cell_size: Option<(u16, u16)>,
    graphics: Graphics,
    capture_graphics: usize,
    record_budget: usize,
    scrollback_styles: bool,
}

impl Default for TerminalBuilder {
    fn default() -> Self {
        Self {
            cols: 80,
            rows: 24,
            timeout: Duration::from_secs(5),
            args: Vec::new(),
            env_clear: false,
            envs: Vec::new(),
            cwd: None,
            answer_queries: true,
            background: (0, 0, 0),
            foreground: (0xff, 0xff, 0xff),
            scrollback: DEFAULT_SCROLLBACK,
            cell_size: None,
            graphics: Graphics::None,
            capture_graphics: DEFAULT_CAPTURE,
            record_budget: DEFAULT_RECORD_BUDGET,
            scrollback_styles: false,
        }
    }
}

impl TerminalBuilder {
    /// Terminal size as columns × rows. Defaults to 80×24.
    ///
    /// Both dimensions must be at least **2** and at most **1000**;
    /// [`spawn`](Self::spawn) rejects anything else with [`Error::Size`]
    /// rather than letting the emulator meet a size no terminal can have,
    /// or one it can only serve slowly enough to look broken. The floor is
    /// 2 rather than 1 on *both* axes because the emulator panics at one
    /// column on a double-width character and at one row on a line that
    /// wraps — `check_size` says why.
    ///
    /// # What a large grid costs
    ///
    /// [`screen()`](Terminal::screen), and every look that a wait takes,
    /// reads the rows that were written to since the last look and shares the
    /// others with it. So a change of a few rows is cheap on any grid, and a
    /// grid that is drawn anew costs each of its cells, the same for
    /// `1000x100` as for `100x1000`. Repeat reads of an unchanged screen are
    /// free. Measured: a look after two rows have changed, a look after every
    /// cell has, and the first [`wait_until`](Terminal::wait_until) through one
    /// paint of every cell (about cols × rows bytes) to a mark drawn last:
    ///
    /// | size | cells | two rows, release | debug | every cell, release | debug | paint waited through, release | debug |
    /// |---|---|---|---|---|---|---|---|
    /// | 80x24 | 1.9k | 0.01ms | 0.04ms | 0.03ms | 0.20ms | 0.3ms | 2ms |
    /// | 200x60 | 12k | 0.01ms | 0.05ms | 0.2ms | 1.3ms | 1.3ms | 7ms |
    /// | 500x500 | 250k | 0.03ms | 0.15ms | 5ms | 21ms | 35ms | 0.2s |
    /// | 1000x1000 | 1M | 0.09ms | 0.25ms | 19ms | 100ms | 0.3s | 1.1s |
    ///
    /// On an Intel Core i5-13500 under Linux, by `tools/speed/run.sh` of the
    /// repository. CI runners take two to three times as long.
    ///
    /// A wait looks at the screen under the lock the reader needs, to
    /// evaluate its predicate or to compare the picture, so once one look
    /// costs 5 ms or more the next is put off by as long again, and the
    /// reader keeps at least half the lock's time (#854).
    ///
    /// The debug columns are the ones most suites see, since `cargo test`
    /// builds unoptimized by default. Ordinary terminal sizes are cheap in
    /// either; a deliberately huge grid is a known trade-off rather than a
    /// surprise, and past 1000 per axis it stops being a trade-off — hence
    /// the limit. A suite need not run with `--release` to leave the debug
    /// column behind, though: Cargo can optimize a single dependency, in
    /// the `Cargo.toml` of the workspace root —
    ///
    /// ```toml
    /// [profile.dev.package.termlens]
    /// opt-level = 3
    /// ```
    ///
    /// This holds for `cargo test` too, whose profile inherits from
    /// `dev`, and the project's own code stays unoptimized. It also lifts
    /// the large-screen limits `wait_stable` and its siblings have in a
    /// debug build.
    #[must_use]
    pub fn size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols;
        self.rows = rows;
        self
    }

    /// Default deadline applied to **every** `wait_*` call. Defaults to 5s.
    ///
    /// It is also how long a send waits for its bytes to be written before
    /// it reports the application as not reading, or as reading too slowly,
    /// though never less than a tenth of a second: the write happens on
    /// another thread, and a shorter wait reported writes that were merely
    /// not yet done (#632). A send whose application releases the terminal
    /// meanwhile fails then, without waiting the rest (#770).
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Append one argument for the spawned program.
    #[must_use]
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    /// Append several arguments for the spawned program.
    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_os_string()));
        self
    }

    /// Set an environment variable for the child.
    ///
    /// Variables set here always reach the child, regardless of call order
    /// relative to [`env_clear`](Self::env_clear). That includes `COLUMNS`
    /// and `LINES`, the two the child never inherits (see
    /// [`spawn`](Self::spawn)).
    #[must_use]
    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.envs
            .push((key.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    /// Set several environment variables for the child.
    ///
    /// Variables are applied in iteration order, so a later value for the
    /// same key wins, including across calls to [`env`](Self::env). Entries
    /// set here always reach the child, regardless of call order relative to
    /// [`env_clear`](Self::env_clear).
    #[must_use]
    pub fn envs<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.envs.extend(
            vars.into_iter()
                .map(|(key, value)| (key.as_ref().to_os_string(), value.as_ref().to_os_string())),
        );
        self
    }

    /// Don't inherit the parent process environment: the child sees exactly
    /// the variables set via [`env`](Self::env) or [`envs`](Self::envs), plus
    /// the two the harness pins itself unless you set them —
    /// `TERM=xterm-256color` and `SHELL=/bin/sh` (see [`spawn`](Self::spawn)).
    /// Nothing else, on any machine: a developer's exotic `LS_COLORS` should
    /// never change a snapshot, and neither should their login shell. A
    /// hermetic environment is not a hermetic working directory, though: the
    /// child still starts in the test process's directory unless
    /// [`current_dir`](Self::current_dir) says otherwise.
    ///
    /// Clearing the environment removes `PATH` with everything else, so a
    /// bare program name has nothing to resolve against. [`spawn`](Self::spawn)
    /// refuses one with an [`Error::Spawn`] that names the two ways out — an
    /// absolute path, or a `PATH` of your own via [`env`](Self::env) — rather
    /// than letting the PTY layer report "Unable to resolve the PATH".
    ///
    /// Note this differs from `std::process::Command::env_clear`, which also
    /// discards explicitly set variables; here `env()` and `envs()` entries
    /// survive.
    #[must_use]
    pub fn env_clear(mut self) -> Self {
        self.env_clear = true;
        self
    }

    /// Run the program with `dir` as its working directory. The default is
    /// the test process's own — what `std::process::Command` does — so a
    /// relative program path or a directory-sensitive program behaves as it
    /// would under any other Rust process API, and no `cd … && …` through a
    /// shell is needed. (Before 0.9 the default was the PTY layer's
    /// fallback, `$HOME`, while this text claimed otherwise: #215.) That
    /// holds for a directory that has been deleted too: the child inherits
    /// it, and finds nothing in it.
    ///
    /// A relative `dir` is relative to the test process's working directory,
    /// as with `std::process::Command`, and a program named with a directory
    /// part — `./myapp`, `target/debug/app` — is then found inside `dir`,
    /// where the child runs; a bare name is searched for along `PATH`. That
    /// is the Unix rule (#592); on Windows the pseudoconsole layer finds the
    /// program by its own.
    ///
    /// [`spawn`](Self::spawn) fails with [`Error::Spawn`] if `dir` is not
    /// an existing directory — running somewhere else instead would make
    /// a directory-sensitive test pass against the wrong tree.
    #[must_use]
    pub fn current_dir(mut self, dir: impl AsRef<Path>) -> Self {
        self.cwd = Some(dir.as_ref().to_path_buf());
        self
    }

    /// How many rows of scrolled-off history to retain. Defaults to
    /// **1000**; `0` disables it.
    ///
    /// Content that scrolls off the top of the screen is otherwise
    /// unrecoverable, which rules out testing any application that hands
    /// finished output *back* to the terminal instead of owning its own
    /// viewport — a pager, a log view, a TUI that commits completed blocks
    /// into native scrollback and keeps a small live region. Read the
    /// history from a snapshot with
    /// [`Screen::scrollback_text`](crate::Screen::scrollback_text) or, for
    /// the assertion you usually want,
    /// [`Screen::full_text`](crate::Screen::full_text).
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// let mut t = termlens::Terminal::builder()
    ///     .size(20, 3)
    ///     .scrollback(100)
    ///     .args(["-c", r"printf 'a\nb\nc\nd\ne\n'; read done"])
    ///     .spawn("sh")?;
    /// // "a" has scrolled off a 3-row screen; "e" is still visible.
    /// t.wait_until(|s| s.full_text().contains("a") && s.contains("e"))?;
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?; Ok(())
    /// # }
    /// ```
    ///
    /// Two limits hold and are not papered over: history is bounded by this
    /// length, so a longer run drops its oldest rows; and a
    /// [`resize`](Terminal::resize) does not reflow, so rows captured at one
    /// width keep that width. History is kept as text, without styles or
    /// cell addressing, unless
    /// [`scrollback_styles(true)`](Self::scrollback_styles) asks for them;
    /// what they cost is given there.
    #[must_use]
    pub fn scrollback(mut self, rows: usize) -> Self {
        self.scrollback = rows;
        self
    }

    /// Retain **styles** in history as well as text (off by default), so
    /// [`Screen::scrollback_cell`] answers and a masked-password assertion
    /// keeps working after the line scrolls off (#146).
    ///
    /// Off by default because it is not free, and the cost is in the one
    /// place a test suite feels it: every read that scrolls captures the
    /// scrolled rows as cells — one `Cell` per column instead of one string
    /// per row. Measured on 20,000 lines through an 80x24 screen with the
    /// default 1,000-row history, release build: about 70 ms text-only,
    /// about 90 ms styled, on a workload well past what a test drives. In
    /// memory a row of 80 columns takes 4 to 6 KB as cells and 0.1 KB as
    /// text.
    ///
    /// A snapshot shares the retained history, styled or not, rather than
    /// copying it (#856): one refcount while no row has scrolled since the
    /// last snapshot, and once one has, one pointer per 256 rows and a copy
    /// of at most 255. So the cost of a wait barely grows with the depth of
    /// history. It used to pay one refcount per retained row, about 10 µs
    /// for every 1,000 rows.
    ///
    /// Every attribute is retained, so a concealed field is still concealed
    /// in row 700 of history.
    #[must_use]
    pub fn scrollback_styles(mut self, retain: bool) -> Self {
        self.scrollback_styles = retain;
        self
    }

    /// How many bytes of inline graphics payload to keep for inspection.
    ///
    /// [`GraphicsSeen::payloads`](crate::GraphicsSeen::payloads) hands back
    /// the images an application transmitted — where each was placed, how
    /// big it declared itself, and with the `decode` feature what it
    /// depicted. Keeping them costs memory, so the newest are kept within
    /// this budget and older ones are dropped; a single payload larger than
    /// the whole budget is counted but not kept, and says so rather than
    /// decoding a prefix of itself into a plausible wrong picture.
    ///
    /// The default is 4 MiB. `0` keeps no data at all — the counters and
    /// every declared fact stay exact, which is all a test that only asks
    /// "did an image go out?" ever reads.
    ///
    /// The bound holds for a [`record`](Terminal::record)ing too. Every
    /// recorded frame keeps the images the terminal held when it completed,
    /// so a recording drops its oldest frames, and reports them dropped, to
    /// keep no more image data than this across all its frames, each image
    /// counted once however many frames share it.
    #[must_use]
    pub fn capture_graphics(mut self, bytes: usize) -> Self {
        self.capture_graphics = bytes;
        self
    }

    /// How much a [`record`](Terminal::record)ing may hold, in **cells**
    /// (frames × grid size), before its oldest frames are dropped — and
    /// reported as dropped. The default, two million cells, is about a
    /// thousand 80x24 frames; an animation test wants a few, a session
    /// recording wants them all and knows how long it runs.
    ///
    /// A recorded frame keeps the inline images the terminal held when it
    /// completed, as well as its cells. Their data is bounded by
    /// [`capture_graphics`](Self::capture_graphics), not by this: the
    /// oldest frames are dropped for whichever bound is passed first.
    ///
    /// A frame holds the [`scrollback`](Self::scrollback) history too, which
    /// it shares with the terminal and the other frames (#856). A row that
    /// the terminal has dropped since then lasts for as long as a frame has
    /// it, so it counts against this budget, once however many frames share
    /// it, as the cells that take as much memory (#922): two or three for 80
    /// columns of text, and its width besides with
    /// [`scrollback_styles`](Self::scrollback_styles). Of an application
    /// that scrolls 200 rows before each 80x24 frame, the default budget has
    /// room for about 800 frames, and for about 110 with styles.
    ///
    /// A row is counted once the next frame completes without it. So the
    /// history the newest frame holds, which was the terminal's own as it
    /// completed, is not, and neither is each frame's index of the history:
    /// one pointer per 256 rows and one for each of the newest 255 at most,
    /// about 6 KiB at 32,000 rows, and twice that with styles.
    #[must_use]
    pub fn record_budget(mut self, cells: usize) -> Self {
        self.record_budget = cells;
        self
    }

    /// Answer terminal queries from the application (on by default).
    ///
    /// Real terminals answer questions like `CSI 6 n` (cursor position),
    /// `CSI c` (device attributes) and `OSC 11 ; ?` (background color) —
    /// so does termlens, because an application blocked on a probe reply
    /// would otherwise hang until the test times out. Disable only to
    /// test how your app behaves against a mute terminal; unanswered
    /// queries are then named inside wait-timeout errors.
    ///
    /// On Windows this needs Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support)):
    /// Windows' own answers most of them itself. What a console asks for
    /// itself as it starts is answered always. With the newer one and `false`,
    /// an application can wait half a second after a resize, as
    /// `docs/LIMITATIONS.md` explains.
    #[must_use]
    pub fn answer_queries(mut self, answer: bool) -> Self {
        self.answer_queries = answer;
        self
    }

    /// The background color reported to `OSC 11` queries (light/dark
    /// detection). Defaults to black.
    #[must_use]
    pub fn background_rgb(mut self, r: u8, g: u8, b: u8) -> Self {
        self.background = (r, g, b);
        self
    }

    /// The foreground color reported to `OSC 10` queries. Defaults to
    /// white.
    ///
    /// Applications that choose a theme by comparing foreground and
    /// background luminance need both ends configurable; with only
    /// [`background_rgb`](Self::background_rgb) they always saw
    /// white-on-*your-background*, so one branch of that logic could
    /// never be exercised.
    #[must_use]
    pub fn foreground_rgb(mut self, r: u8, g: u8, b: u8) -> Self {
        self.foreground = (r, g, b);
        self
    }

    /// Pixels per character cell, which is the one number every layout
    /// decision in an image-drawing application rests on.
    ///
    /// Unset by default, and then `CSI 14 t` (window size in pixels) and
    /// `CSI 16 t` (cell size in pixels) stay unanswered and named in the next
    /// timeout, while `TIOCGWINSZ` reports zero pixels. That is not a gap
    /// dressed up as a default: zero is exactly what a real terminal reports
    /// when it has no pixel geometry to give, and applications are written to
    /// read it as "unknown". Leaving it unset also keeps an existing suite on
    /// the path its application takes today rather than moving it onto a
    /// pixel branch.
    ///
    /// Setting it makes all three agree — the two escape replies and the
    /// ioctl — and a [`resize`](Terminal::resize) recomputes them:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// let mut t = termlens::Terminal::builder()
    ///     .size(80, 24)
    ///     .cell_size(10, 20)                       // px per cell
    ///     .graphics(termlens::Graphics::Sixel)     // and a way to draw
    ///     .spawn("./my-app")?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// This is arithmetic, not rendering: answering claims nothing the
    /// emulator cannot do, and DA1 goes on declining graphics unless
    /// [`graphics`](Self::graphics) says otherwise.
    #[must_use]
    pub fn cell_size(mut self, width: u16, height: u16) -> Self {
        self.cell_size = Some((width, height));
        self
    }

    /// Declare the inline-graphics support the simulated terminal has.
    /// Defaults to [`Graphics::None`] — nothing claimed.
    ///
    /// See [`Graphics`] for why declaring is not the harness lying, and pair
    /// it with [`cell_size`](Self::cell_size). A declared terminal also moves
    /// the cursor past an image it places, as that terminal does — kitty to
    /// the placement's last row, one column past it; xterm's sixel to the
    /// image's last text row — so text the application writes next lands
    /// where it would there (#588). `docs/LIMITATIONS.md` says what the move
    /// cannot know.
    #[must_use]
    pub fn graphics(mut self, graphics: Graphics) -> Self {
        self.graphics = graphics;
        self
    }

    /// Reject configurations that cannot produce a working terminal.
    ///
    /// These are all programming errors in the test, and each has a
    /// failure mode elsewhere that is far harder to read than a typed
    /// error here: an empty program name becomes a page of PATH search
    /// output from the PTY layer, and a missing working directory becomes
    /// no error at all — the child just runs somewhere else.
    fn validate(&self, command_desc: &str, program: &OsStr) -> Result<()> {
        let spawn_err = |reason: String| {
            Err(Error::Spawn {
                command: command_desc.to_owned(),
                reason,
            })
        };
        if program.is_empty() {
            return spawn_err("no program name given (the program argument was empty)".into());
        }
        // env_clear removes PATH with everything else, and a bare name then
        // has nothing to resolve against; the PTY layer's "Unable to resolve
        // the PATH" named neither the cause nor a remedy (#222).
        //
        // "Bare" is "has no directory part", asked of the path rather than
        // of the string: `D:\\a\\x.exe` contains no `/` and is not bare, and
        // the first Windows run said it was (#149).
        let bare = std::path::Path::new(program)
            .parent()
            .is_none_or(|dir| dir.as_os_str().is_empty());
        if self.env_clear && variable(&self.envs, "PATH").is_none() && bare {
            return spawn_err(format!(
                "`{}` is a bare program name and env_clear() removed PATH, so nothing can \
                 resolve it — give an absolute path, or set a PATH with .env(\"PATH\", …)",
                program.to_string_lossy()
            ));
        }
        check_size(self.cols, self.rows)?;
        // portable-pty filters the cwd through is_dir() and silently falls
        // back to the home directory. Sensible for a terminal emulator,
        // which must always open somewhere; wrong for a test harness,
        // where "run it there" is part of the assertion.
        if let Some(dir) = &self.cwd {
            if !dir.is_dir() {
                return spawn_err(format!(
                    "current_dir({}) is not an existing directory",
                    dir.display()
                ));
            }
        }
        Ok(())
    }

    /// Spawn `program` inside a fresh PTY and start draining its output.
    ///
    /// Unless a `TERM` variable was set explicitly, the child gets
    /// `TERM=xterm-256color` — matching the escape sequences the emulator
    /// speaks, and deterministic regardless of the host environment.
    ///
    /// The child starts in the test process's working directory unless
    /// [`current_dir`](Self::current_dir) names another. Under
    /// [`env_clear`](Self::env_clear) it also gets `SHELL=/bin/sh` unless
    /// `SHELL` was set explicitly, so its environment is a function of the
    /// builder alone rather than of the machine's login shell.
    ///
    /// Otherwise the child inherits the test process's environment, but for
    /// `COLUMNS` and `LINES`. curses and `tput` prefer those to the
    /// terminal's own size, so an inherited pair, exported by the shell
    /// that ran the tests, laid the program out at that shell's size rather
    /// than at [`size`](Self::size), and kept it there after a
    /// [`resize`](Terminal::resize). Without them the program asks the PTY.
    /// Set either with [`env`](Self::env) and it reaches the child as given
    /// (before 0.11.9 both were inherited: #709).
    ///
    /// # Errors
    ///
    /// [`Error::Spawn`] when the configuration cannot produce a runnable
    /// command (empty program name, missing
    /// [`current_dir`](Self::current_dir), a bare program name under
    /// [`env_clear`](Self::env_clear) with no `PATH` to resolve it) or the
    /// program cannot be executed, with the reason the OS gave (on Unix a
    /// missing `#!` interpreter is named, and a file that is empty or built
    /// for another processor is said to be that); [`Error::Size`] when the
    /// configured [`size`](Self::size) has a dimension below 2 or past the
    /// 1000-per-axis limit; [`Error::Pty`] when the PTY cannot be opened.
    pub fn spawn(self, program: impl AsRef<OsStr>) -> Result<Terminal> {
        let program = program.as_ref();
        let command_desc = std::iter::once(program)
            .chain(self.args.iter().map(OsString::as_os_str))
            .map(|s| on_one_line(&s.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ");

        // Validate the configuration before opening anything: a bad
        // builder should fail on its own terms, not as a PTY-layer
        // diagnostic about something else.
        self.validate(&command_desc, program)?;

        // The lifecycle lock is held across openpty → spawn → slave close, so
        // no concurrent Terminal teardown can revoke our fresh PTY device.
        // `open_pty` takes it, retries under it, and hands it back still held,
        // and `Opening` closes what this opened under it however this ends.
        let (pair, lifecycle) = open_pty(PtySize {
            rows: self.rows,
            cols: self.cols,
            // So TIOCGWINSZ agrees with the escape replies instead of
            // contradicting them. Zero when no cell size was declared,
            // which is what a real terminal reports when it has none.
            pixel_width: pixel_span(self.cols, self.cell_size.map(|(w, _)| w)),
            pixel_height: pixel_span(self.rows, self.cell_size.map(|(_, h)| h)),
        })?;
        let mut opening = Opening {
            pair: Some(pair),
            writer: None,
            lifecycle: Some(lifecycle),
        };

        let mut cmd = CommandBuilder::new(program);
        cmd.args(&self.args);
        // Always set: without a cwd the PTY layer falls back to $HOME, which
        // made a relative program path and a directory-sensitive program
        // behave unlike every other Rust process API while `current_dir`'s
        // rustdoc promised the opposite (#215). The test process's own
        // directory is the default `std::process::Command` gives.
        match &self.cwd {
            // A relative directory is the test process's, as with
            // `std::process::Command`, so it is made absolute here. Handed
            // over relative, the PTY layer joins it onto a relative program
            // path and the child then enters it before exec: `dir/./prog`
            // looked up from inside `dir`, which does not exist. Until
            // #563 that exec failure was not even reported: the child died
            // of a runtime abort instead. `absolute` fails only on an empty
            // path or an unreadable cwd; the given path stands then.
            Some(dir) => cmd.cwd(std::path::absolute(dir).unwrap_or_else(|_| dir.clone())),
            // One deleted while this process was in it has no name left, and
            // is still there as `.`. The child inherits it, as `Command`'s
            // does; with none set it ran in its $HOME (#935).
            None => cmd.cwd(std::env::current_dir().unwrap_or_else(|_| ".".into())),
        }
        // Whatever the child is told TERM is, XTGETTCAP's `TN` reports the
        // same string — an application must not be able to get two different
        // answers to "which terminal is this?". Set twice, the later value is
        // the one the child gets, so it is the one reported.
        let term_name = variable(&self.envs, "TERM").map_or_else(
            || "xterm-256color".to_owned(),
            |term| term.to_string_lossy().into_owned(),
        );
        // What the child gets on top of the inherited environment, or on top
        // of nothing under env_clear. Later entries win.
        let mut env: Vec<(OsString, OsString)> = Vec::new();
        if variable(&self.envs, "TERM").is_none() {
            env.push(("TERM".into(), "xterm-256color".into()));
        }
        // The PTY layer fills SHELL from the host's login shell when the
        // variable is absent, which put one machine-shaped value inside an
        // environment env_clear promises is hermetic (#221). Pinned the way
        // TERM is; an explicit `.env("SHELL", …)` still wins.
        if self.env_clear && variable(&self.envs, "SHELL").is_none() {
            env.push(("SHELL".into(), "/bin/sh".into()));
        }
        env.extend(self.envs.iter().cloned());

        // Attach the reader thread BEFORE spawning the child: a program that
        // writes and exits within its first millisecond must find a drain
        // already running. (macOS's PTY layer can discard output still
        // buffered at teardown — see docs/DESIGN.md §2 — so the window
        // between child start and first read must be as close to zero as
        // userspace can make it.)
        #[cfg(test)]
        let no_dup = NO_MASTER_DUP.with(std::cell::Cell::take);
        #[cfg(not(test))]
        let no_dup = false;
        let dup = || {
            let master = opening.pair().master.as_ref();
            (!no_dup).then(|| dup_master(master)).flatten()
        };
        let dropped = Arc::new(AtomicBool::new(false));
        let output = match dup() {
            #[cfg(unix)]
            Some(master) => {
                let master = MasterDup(Some(master));
                Box::new(Polled::new(master, Arc::clone(&dropped))) as Box<dyn Output>
            }
            _ => Box::new(ReadOnly(MasterDup(Some(
                opening
                    .pair()
                    .master
                    .try_clone_reader()
                    .map_err(|e| Error::pty(format!("cloning PTY reader failed: {e}")))?,
            )))),
        };
        let writer = opening
            .pair()
            .master
            .take_writer()
            .map_err(|e| Error::pty(format!("taking PTY writer failed: {e}")))?;

        let replies_pending = Arc::new(AtomicUsize::new(0));
        // Reply bytes waiting for the writer, so the drain can refuse on a
        // memory bound instead of on a queue-slot count.
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let emu: Box<dyn Emulator> = Box::new({
            let mut emu = Vt100Emulator::new(
                self.rows,
                self.cols,
                self.scrollback,
                self.capture_graphics,
                self.scrollback_styles,
            );
            emu.declare_graphics(self.graphics, self.cell_size);
            emu
        });
        #[cfg(test)]
        let emu = match WRAP_EMULATOR.with(|wrap| wrap.borrow_mut().take()) {
            Some(wrap) => wrap(emu),
            None => emu,
        };
        let shared = Arc::new(Monitor::new(EmuState::new(
            emu,
            Responder {
                respond: self.answer_queries,
                background: self.background,
                foreground: self.foreground,
                cell_size: self.cell_size,
                graphics: self.graphics,
                term_name,
            },
            Arc::clone(&replies_pending),
        )));
        // How far the writer thread has got, so a send that gives up can tell
        // a write held up from one not yet begun, and an application that is
        // still taking input in from one that has stopped.
        let flow = Arc::clone(&shared.lock().flow);
        // Everything written *to* the child goes through a thread of its
        // own: query replies from the drain, and typed input from the
        // test. A write into the PTY blocks whenever the application has
        // stopped reading, and neither caller can afford that — the drain
        // would deadlock the harness (the child then blocks writing into
        // a full output buffer), and the test thread would hang with no
        // deadline and no diagnosis.
        //
        // The thread writes through a duplicate of the master where there is
        // one, and the PTY layer's writer stays here, to be closed under the
        // lifecycle lock with the master. Where there is none — Windows,
        // where portable-pty exposes no descriptor — the thread is handed
        // the PTY layer's writer itself. It used not to be started at all
        // there, and every send and reply was written inline, with no
        // deadline and under one lock (#771).
        let dup = dup();
        #[cfg(target_os = "linux")]
        let ask = dup.as_ref().map(|dup| {
            let fd = std::os::fd::AsRawFd::as_raw_fd(dup);
            (fd, opening.pair().master.tty_name())
        });
        let (out, writer): (Box<dyn Write + Send>, _) = match dup {
            Some(dup) => (Box::new(dup), Some(writer)),
            None => (writer, None),
        };
        let writer: SharedWriter = Arc::new(Mutex::new(writer));
        opening.writer = Some(Arc::clone(&writer));
        let mut pty_writer = PtyWriter {
            out: MasterDup(Some(out)),
            #[cfg(target_os = "linux")]
            ask,
        };
        let (write_tx, write_rx) = mpsc::channel::<WriteRequest>();
        let written = Arc::clone(&replies_pending);
        let drained = Arc::clone(&queued_bytes);
        let (progress, ends) = (Arc::clone(&flow), Arc::clone(&dropped));
        thread::Builder::new()
            .name("termlens-pty-writer".into())
            .spawn(move || {
                writer_loop(
                    &mut pty_writer,
                    &write_rx,
                    &written,
                    &drained,
                    &progress,
                    &ends,
                );
            })
            .map_err(Error::Io)?;

        let reader_shared = Arc::clone(&shared);
        let reader_tx = write_tx.clone();
        let reader_pending = Arc::clone(&replies_pending);
        let reader_queued = Arc::clone(&queued_bytes);
        let output_end = Arc::new(OutputEnd::new());
        let reader_end = Arc::clone(&output_end);
        thread::Builder::new()
            .name("termlens-pty-reader".into())
            .spawn(move || {
                reader_loop(
                    output,
                    &reader_shared,
                    &reader_tx,
                    &reader_pending,
                    &reader_queued,
                    &reader_end,
                )
            })
            .map_err(Error::Io)?;

        let child = spawn_child(opening.pair(), cmd, self.env_clear, &env).map_err(|reason| {
            Error::Spawn {
                command: command_desc.clone(),
                reason,
            }
        })?;

        Ok(Terminal {
            #[cfg(unix)]
            child_id: ChildId::of(&child),
            child,
            master: Some(opening.spawned()),
            writer,
            write_tx,
            flow,
            exit_watch: ExitWatch::new(Arc::clone(&shared)),
            output_end,
            shared,
            dropped,
            default_timeout: self.timeout,
            last_input: None,
            exit_status: None,
            reaped_elsewhere: false,
            drained: false,
            ends_by: None,
            command_desc,
            frame_cursor: 0,
            frame_cursor_resize: None,
            last_resize: None,
            frames_offered: 0,
            frames_missed: 0,
            last_frame: None,
            record_budget: self.record_budget,
            capture_graphics: self.capture_graphics,
            cell_size: self.cell_size,
            mouse_held: Vec::new(),
        })
    }
}

/// Remove bracketed-paste markers from pasted text.
///
/// Repeated to a fixed point, because a single pass is trivially
/// defeated by a marker that reassembles from the remains of another
/// (`ESC[2ESC[201~01~`) — the same rule kitty applies.
fn strip_paste_markers(text: &str) -> String {
    let mut out = text.to_owned();
    loop {
        let stripped = out.replace("\x1b[200~", "").replace("\x1b[201~", "");
        if stripped == out {
            return out;
        }
        out = stripped;
    }
}

/// Widest and tallest terminal `spawn`/`resize` will accept, per axis.
///
/// Ten times a normal terminal on each side, so no real test is anywhere
/// near it, and low enough that the worst case stays bounded: a snapshot of
/// a grid drawn anew costs O(cells), so 1000x1000 is a million cells — about
/// 20 ms per snapshot in release and 100 ms in debug, which `cargo test`
/// builds by default, and one paint of every cell takes 0.3 s and 1.1 s to
/// wait through (`TerminalBuilder::size` has the table; #854). Past this the
/// numbers stop being slow and start being a wedge: 5000x5000 was accepted
/// and turned the first wait into a 16-second timeout that blamed the
/// predicate.
pub(crate) const MAX_DIMENSION: u16 = 1000;
/// The smallest grid the emulator can serve. Not 1: see `check_size`.
const MIN_DIMENSION: u16 = 2;

/// The value termlens can truthfully report for a terminfo capability, or
/// `None` to decline it.
///
/// Every entry is something the crate genuinely implements, checked against
/// the code that implements it rather than copied from a terminfo file. The
/// key capabilities are the exact bytes [`Terminal::send`] writes for the key
/// in the cursor-key mode the application has set now, so an application
/// that reads them and then matches incoming input against them will match
/// what we actually send. Each is known by its terminfo and its termcap
/// name, as `colors`/`Co` and `name`/`TN` are.
///
/// Declining is the default for everything else, and it is not a shrug: a
/// guessed capability is worse than an absent one, because the application
/// will believe it.
fn termcap_value(name: &str, term_name: &str, application_cursor: bool) -> Option<String> {
    // Key capabilities: what `send` writes for the key now. xterm answers
    // with "the corresponding string that xterm would send" (ctlseqs.txt):
    // it runs the capability's keysym through its own key input
    // (`misc.c` XTGETTCAP, `input.c` `Input()`), which picks SS3 for the
    // cursor keys under DECCKM. Answering the normal-mode bytes taught an
    // application that set DECCKM, as ncurses does through `smkx` for
    // `keypad()`, `\e[A` for Up while Up sent `\eOA` (#831). The termcap
    // names are the ones Vim asks by (`key_names[]` in its `term.c`).
    use crate::Key;
    let key = match name {
        "kbs" | "kb" => Some(Key::Backspace),
        "kcuu1" | "ku" => Some(Key::Up),
        "kcud1" | "kd" => Some(Key::Down),
        "kcuf1" | "kr" => Some(Key::Right),
        "kcub1" | "kl" => Some(Key::Left),
        "khome" | "kh" => Some(Key::Home),
        "kend" | "@7" => Some(Key::End),
        "kdch1" | "kD" => Some(Key::Delete),
        "kpp" | "kP" => Some(Key::PageUp),
        "knp" | "kN" => Some(Key::PageDown),
        _ => None,
    };
    if let Some(key) = key {
        // Every key above encodes to ASCII, so the bytes are a string.
        return String::from_utf8(key.encode_modal(application_cursor)).ok();
    }
    Some(match name {
        // The terminal name we told the child, so `TN` and `$TERM` agree.
        "TN" | "name" => term_name.to_owned(),
        // 256 indexed colours, which is what `xterm-256color` promises and
        // what the emulator renders.
        "Co" | "colors" => "256".to_owned(),
        _ => return None,
    })
}

/// Build the XTGETTCAP reply for a `;`-separated list of hex-encoded names.
///
/// One `DCS` per requested capability: the status flag is per-reply (`1` =
/// known, `0` = unsupported), so a mixed request cannot be answered in a
/// single frame without lying about one half of it. `None` when nothing in
/// the request decoded as a name at all.
fn termcap_reply(names: &str, term_name: &str, application_cursor: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut decoded_any = false;
    for hex_name in names.split(';').filter(|s| !s.is_empty()) {
        let Some(name) = decode_hex(hex_name) else {
            continue;
        };
        decoded_any = true;
        match termcap_value(&name, term_name, application_cursor) {
            Some(value) => out.extend_from_slice(
                format!("\x1bP1+r{hex_name}={}\x1b\\", encode_hex(value.as_bytes())).as_bytes(),
            ),
            // Explicitly unsupported, which is the half of this that turns a
            // hang into a decision: the application learns the answer is no
            // instead of waiting for one.
            None => {
                out.extend_from_slice(format!("\x1bP0+r{hex_name}\x1b\\").as_bytes());
            }
        }
    }
    decoded_any.then_some(out)
}

/// Hex to text, or `None` if it is not an even-length hex string.
fn decode_hex(hex: &str) -> Option<String> {
    if hex.len() % 2 != 0 || hex.is_empty() {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The cells a straight drag crosses, from just after `from` through `to`.
///
/// Bresenham-free on purpose: stepping the long axis one cell at a time and
/// scaling the short axis to it is exact for the endpoints, monotone, and
/// visits every intervening column (or row, whichever spans further) exactly
/// once — which is the property an application acting on the path depends on.
/// `from` itself is excluded, because the press already reported it.
///
/// The arithmetic is `i64`. Every caller has already checked both endpoints
/// against the grid, and the grid is capped at 1000 per axis, but
/// `d * steps` at `u16::MAX` overflows an `i32` — and a helper should not
/// depend on its callers for a bound it can hold itself.
fn cells_between(from: (u16, u16), to: (u16, u16)) -> Vec<(u16, u16)> {
    let (from_col, from_row) = (i64::from(from.0), i64::from(from.1));
    let (to_col, to_row) = (i64::from(to.0), i64::from(to.1));
    let d_col = to_col - from_col;
    let d_row = to_row - from_row;
    let steps = d_col.abs().max(d_row.abs());
    if steps == 0 {
        // A drag that stays in its cell crosses none, so it reports no
        // motion: xterm sends a motion report only when the pointer enters
        // another cell, and the press has already reported this one.
        return Vec::new();
    }
    (1..=steps)
        .map(|step| {
            // Round to nearest so the short axis turns over mid-run rather
            // than at the end, which is what a straight line looks like.
            let col = from_col + (d_col * step + d_col.signum() * steps / 2) / steps;
            let row = from_row + (d_row * step + d_row.signum() * steps / 2) / steps;
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            (col as u16, row as u16)
        })
        .collect()
}

/// What the builder was told to set the environment variable `name` to, the
/// last value if there are several, as that is the one the child gets.
fn variable<'a>(envs: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
    envs.iter()
        .rfind(|(key, _)| same_variable(key, name, cfg!(windows)))
        .map(|(_, value)| value.as_os_str())
}

/// Whether `key` names the environment variable `name`, on a platform that
/// ignores the case of such a name or on one that does not. Windows does,
/// and spells `PATH` as `Path`, which is how `std::env::vars_os()` gives it:
/// a builder that passed it on after `env_clear()` was refused, and told
/// that it had removed PATH (#949).
fn same_variable(key: &OsStr, name: &str, ignores_case: bool) -> bool {
    if ignores_case {
        key.eq_ignore_ascii_case(name)
    } else {
        key == name
    }
}

/// `cells * per_cell` for `TIOCGWINSZ`, saturating, and 0 when no cell size
/// was declared — the value a real terminal reports when it has no pixel
/// geometry.
fn pixel_span(cells: u16, per_cell: Option<u16>) -> u16 {
    per_cell.map_or(0, |px| cells.saturating_mul(px))
}

/// Reject a terminal size that cannot work, or cannot work usefully.
///
/// Letting a zero reach the emulator is not a graceful degradation: in
/// debug builds vt100 panics on an overflowing subtraction, and in release
/// builds (the stress workflow runs `--release`) the arithmetic wraps,
/// `spawn` and `resize` return `Ok`, and vt100 panics on the first
/// printable byte — on the reader thread, where nothing propagates it. The
/// drain dies silently, every later snapshot is blank, and a careless test
/// goes green. Zeroes arrive from ordinary arithmetic (`resize(cols - 1, …)`
/// in a loop), so this must be a typed error, not a panic in a dependency.
///
/// The floor is **2 per axis**, not 1, and each axis has its own reason —
/// the guard against zero was one value too low on both (#211):
///
/// - `cols == 1` and a double-width character: vt100 computes
///   `size.cols - width` with `cols = 1` and `width = 2`. Rows are
///   irrelevant; `1x8` printing `汉` is enough.
/// - `rows == 1` and a line that *wraps* past the last column. Columns are
///   irrelevant: an entirely ordinary `80x1` printing a 100-character line
///   panics, and so do `20x1` and `2x1`. A one-row terminal that scrolls by
///   newline rather than by wrapping is fine, which is what made this look
///   like an exotic case rather than an everyday one.
///
/// Both panic on the reader thread, in both profiles, so the symptom is the
/// one described above: a frozen screen and a wait that runs to its
/// deadline. Measured at the floor: `2x8` and `2x2` with a wide character
/// render correctly, and `1x2` with a wrap does too — so 2 per axis is the
/// smallest guard that closes both, and the narrowest useful terminal is
/// still allowed.
///
/// The upper bound exists for the mirror-image reason. Nothing rejected an
/// implausible size, and a snapshot costs O(cells), so a transposed or
/// fat-fingered `.size()` did not fail — it went quiet. `5000x5000` spawned
/// happily and then spent 16 seconds inside the first wait before timing
/// out, with a message about the predicate and no hint that the size was
/// the problem. A named error at the call site is the whole fix.
fn check_size(cols: u16, rows: u16) -> Result<()> {
    if cols < MIN_DIMENSION || rows < MIN_DIMENSION {
        return Err(Error::size(format!(
            "a terminal needs at least {MIN_DIMENSION} columns and {MIN_DIMENSION} \
             rows, got {cols}x{rows} (columns x rows); at one column the emulator \
             panics on a double-width character, and at one row it panics on a line \
             that wraps"
        )));
    }
    if cols > MAX_DIMENSION || rows > MAX_DIMENSION {
        return Err(Error::size(format!(
            "{cols}x{rows} (columns x rows) is past the {MAX_DIMENSION}-per-axis \
             limit; a snapshot costs one entry per cell, so a grid this large \
             makes every wait slow enough to look like a hang"
        )));
    }
    Ok(())
}

/// Canonical printable shape of a known query (for diagnostics when the
/// responder is disabled).
/// "1 complete frame" / "2 complete frames". Timeout messages are read by
/// people under pressure; the diagnosis is the point of this crate.
fn frames_phrase(n: u64) -> String {
    if n == 1 {
        "1 complete frame".to_owned()
    } else {
        format!("{n} complete frames")
    }
}

/// What one evaluation of a wait's predicate must cost before the next is
/// spaced by it (#854).
///
/// An evaluation holds the state lock for as long as its snapshot and the
/// predicate take, and the reader needs that lock for every read, so a wait
/// that evaluates after each read lets the reader in for one read, of at
/// most 8 KiB, per evaluation. At 1000x1000, when a snapshot took about 90 ms
/// in release, one full-screen paint took 8 to 14 s to wait through. Below
/// this cost the reader still gets 8 KiB in every 5 ms, over 1.6 MB/s,
/// and spacing evaluations only moves when the wait answers: on Windows,
/// where a timed sleep can last a scheduler tick whatever it asks for,
/// spacing an ordinary screen's evaluations made `resize_and_wait` answer
/// on the repaint of the old screen by Windows' own console in 9 of 200
/// runs, against none in 240 without it (windows.yml runs 47642410377 and
/// 47642938151).
const PACE_FROM: Duration = Duration::from_millis(5);

/// When a wait should look next instead of now, given when its last
/// evaluation ended and what it cost (#854): for an evaluation that cost
/// [`PACE_FROM`] or more, not before as long again has passed, so that
/// evaluating keeps to at most half the lock's time, and then at the screen
/// as it is by then, whether or not anything else arrives. Never past the
/// point where the deadline would pass unasked: the last screen before it
/// is evaluated.
fn paced_until(
    last: Option<(Instant, Duration)>,
    now: Instant,
    deadline: Instant,
) -> Option<Instant> {
    let (ended, cost) = last?;
    let by = ended + cost;
    (cost >= PACE_FROM && now < by && now + cost < deadline).then_some(by)
}

/// `text` without a line break, for the first line of a message: that line has
/// the place of the call at its end, and a CI log may show no other. A control
/// character is written as an escape, which also keeps the message from
/// steering the terminal that shows it.
fn on_one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_debug());
        } else {
            out.push(c);
        }
    }
    out
}

/// One-line note for a content wait that failed while history exists.
///
/// A predicate reads the visible grid, and so does the screen embedded in
/// the error, so text the application printed and then scrolled away in the
/// same burst reads as text it never printed — the most-copied line in the
/// docs, `wait_until(|s| s.contains(..))`, has that failure mode built in.
/// The note cannot know what the predicate was looking for, since it is an
/// arbitrary closure, so it says only what is true — rows are off the top,
/// how many of them the history kept, and where they can be seen — and leaves
/// the inference to the reader. The number is of all that scrolled off: the
/// kept ones alone sent a reader to `full_text()` for text it does not have,
/// and said nothing with `scrollback(0)` (#955). Silent when nothing has
/// scrolled, so an application that owns its viewport is never told about
/// history it does not have.
fn history_note(screen: &Screen) -> String {
    let (gone, kept) = (screen.rows_scrolled_off(), screen.scrollback_rows());
    let (rows, among) = match gone {
        0 => return String::new(),
        1 => ("1 row has scrolled off the top and is".to_owned(), "in it"),
        _ => (
            format!("{gone} rows have scrolled off the top and are"),
            "among them",
        ),
    };
    let text = "if the text you are waiting for is";
    let advice = match kept {
        _ if kept as u64 == gone => {
            format!("; {text} {among}, Screen::full_text() spans history")
        }
        0 => format!(
            ", nor in the history; {text} {among}, raise TerminalBuilder::scrollback to \
             find it in Screen::full_text()"
        ),
        _ => format!(
            ", and the history keeps only the newest {kept}; {text} among those, \
             Screen::full_text() spans history, and if it is older, raise \
             TerminalBuilder::scrollback"
        ),
    };
    format!(" — note: {rows} not on this screen{advice}")
}

/// A query shape's hash, which is all that is kept of a shape past
/// [`MAX_UNANSWERED`].
fn shape_hash(shape: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    shape.hash(&mut hasher);
    hasher.finish()
}

fn query_shape(query: &Query) -> String {
    match query {
        Query::CursorPosition { private: false } => "^[[6n".into(),
        Query::CursorPosition { private: true } => "^[[?6n".into(),
        Query::OperatingStatus => "^[[5n".into(),
        Query::PrimaryDa => "^[[c".into(),
        Query::Decid => "^[Z".into(),
        Query::SecondaryDa => "^[[>c".into(),
        Query::TextAreaSize => "^[[18t".into(),
        Query::WindowSizePixels => "^[[14t".into(),
        Query::CellSizePixels => "^[[16t".into(),
        Query::KittyGraphics { shape, .. } => shape.clone(),
        Query::RequestTermcap { shape, .. } => shape.clone(),
        Query::OscColor { code, .. } => format!("^[]{code};?"),
        Query::OscColors { shape, .. } => shape.clone(),
        Query::RequestMode(mode) => format!("^[[?{mode}$p"),
        Query::RequestAnsiMode(mode) => format!("^[[{mode}$p"),
        Query::Unanswerable(shape) => shape.clone(),
    }
}

/// A panic payload as a message, for [`Error::Emulator`].
///
/// Call it as `panic_detail(&*payload)`: `&payload` on a
/// `Box<dyn Any + Send>` unsizes to a `&dyn Any` whose concrete type is the
/// *box*, so every downcast below misses and the message is lost.
fn panic_detail(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "the emulator panicked with no message".to_owned()
    }
}

/// Requests taken off the writer's queue together, written as one run of
/// bytes.
#[derive(Default)]
struct Burst {
    bytes: Vec<u8>,
    /// The requests `bytes` is made of, in order, each with its place in
    /// them, until it is written.
    requests: VecDeque<(std::ops::Range<usize>, WriteRequest)>,
}

impl Burst {
    fn push(&mut self, mut request: WriteRequest) {
        let begins = self.bytes.len();
        if begins == 0 {
            self.bytes = std::mem::take(&mut request.bytes);
        } else {
            self.bytes.append(&mut request.bytes);
        }
        self.requests.push_back((begins..self.bytes.len(), request));
    }

    /// Where the piece that begins at `start` ends: after `size` bytes at the
    /// most, but between two keys, never inside a character, an escape
    /// sequence or a mouse report.
    ///
    /// An application whose read comes between two pieces gets the first
    /// alone. Cut every 1024 bytes, a burst of arrow keys reached it with an
    /// ESC as the last byte of a read, which many a program takes for the
    /// Escape key (#916).
    fn piece_end(&self, start: usize, size: usize) -> usize {
        let limit = start + size;
        if self.bytes.len() <= limit {
            return self.bytes.len();
        }
        // A request ends between two keys, so the piece ends with the last
        // one that fits, or inside the one that does not.
        let mut begins = start;
        for (place, _) in &self.requests {
            let ends = place.end;
            if ends > limit {
                // One that fits a piece of its own is left whole: a mouse
                // report in the X10 encoding holds bytes that only its
                // length tells from the start of the next key.
                if begins > start && ends - begins <= WRITE_CHUNK {
                    break;
                }
                let input = &self.bytes[begins..ends];
                let cut = begins + cut_between_keys(input, limit - begins);
                if cut > start {
                    return cut;
                }
                // The first key alone is longer than the piece.
                let key = key_len(&input[..input.len().min(LONGEST_KEY)]);
                return start + if key > size { key } else { size };
            }
            begins = ends;
        }
        begins
    }
}

/// The furthest place within the first `max` bytes of `input`, which is
/// longer, where it can be cut between two keys: 0 when the first key is
/// longer than that.
fn cut_between_keys(input: &[u8], max: usize) -> usize {
    let mut at = 0;
    while let Some(plain) = input[at..max].iter().position(|&b| b == 0x1b) {
        let key = at + plain;
        let window = input.len().min(key + LONGEST_KEY);
        let end = key + key_len(&input[key..window]);
        if end > max {
            return key;
        }
        at = end;
    }
    // Characters from here to `max`, the last of which may go on past it.
    let mut end = max;
    while end > at && input[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    end
}

/// How many bytes the key at the start of `input` takes, or the mouse report
/// or query reply: an escape sequence with whatever belongs to it, or one
/// character. What does not turn out to be a sequence within `input` is read
/// as Alt held with the character after the ESC.
fn key_len(input: &[u8]) -> usize {
    // Where the character that begins at `at` ends.
    let character = |at: usize| {
        let len = match input.get(at) {
            Some(0xc0..=0xdf) => 2,
            Some(0xe0..=0xef) => 3,
            Some(0xf0..=0xf7) => 4,
            _ => 1,
        };
        (at + len).min(input.len())
    };
    if input.first() != Some(&0x1b) {
        return character(0);
    }
    match input.get(1) {
        None => 1,
        // Alt held with a key that is itself a sequence, as rxvt sends it.
        Some(0x1b) => match input.get(2) {
            Some(b'[' | b'O') => 1 + key_len(&input[1..]),
            _ => 1,
        },
        Some(b'[') => {
            let last = 2 + input[2..]
                .iter()
                .take_while(|b| matches!(b, 0x20..=0x3f))
                .count();
            match input.get(last) {
                // An X10 mouse report: the button and the position follow the
                // M, a character each, in UTF-8 where the application asked
                // for that (mode 1005).
                Some(b'M') if last == 2 => character(character(character(3))),
                // A function key on the Linux console: ESC [ [ A.
                Some(b'[') if last == 2 => character(3),
                Some(0x40..=0x7e) => last + 1,
                _ => 2,
            }
        }
        // SS3: a function or cursor key, with the modifier some terminals
        // put before the letter.
        Some(b'O') => {
            let last = 2 + input[2..]
                .iter()
                .take_while(|b| matches!(b, b'0'..=b'9' | b';'))
                .count();
            match input.get(last) {
                Some(0x20..) => character(last),
                _ => last,
            }
        }
        // A string: a reply to XTGETTCAP, to a colour query or to a kitty
        // graphics command. It ends with ST or BEL.
        Some(b'P' | b']' | b'_' | b'^' | b'X') => {
            match input[2..].iter().position(|b| matches!(b, 0x07 | 0x1b)) {
                Some(n) if input[2 + n] == 0x07 => 2 + n + 1,
                Some(n) if input.get(2 + n + 1) == Some(&b'\\') => 2 + n + 2,
                _ => 2,
            }
        }
        Some(_) => character(1),
    }
}

/// Wait until the terminal takes input in, or cannot be asked whether it
/// does. `full` is set once its input queue is known to be full: from then
/// on, only the application's reading makes room.
///
/// Looked for again and again, because Linux wakes nobody as room appears:
/// a writer hears of it only when the application has read nearly all there
/// is. The pauses grow, so that a queue nobody reads costs next to nothing.
fn wait_for_room(
    pty: &mut dyn PtyInput,
    full: &mut Option<Instant>,
    closing: &AtomicBool,
) -> io::Result<Room> {
    let began = Instant::now();
    let mut pause = Duration::ZERO;
    let mut looks = 0;
    loop {
        // Asked first: teardown flushes the queue, which makes room.
        if closing.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the terminal was dropped",
            ));
        }
        match pty.room(pause) {
            Room::Closed => {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the other side of the terminal is closed",
                ))
            }
            Room::Full => {}
            room => return Ok(room),
        }
        looks += 1;
        // What a read can find is filled from the rest of the queue by a
        // kernel thread, which may still be at it when there first is no
        // room, and make some without a read. Not once that part is full.
        // Where it is not known to be, time tells, and several looks as
        // well: one can take that long on a machine too busy to run this
        // thread.
        if full.is_none()
            && ((pty.unread() >= UNREAD_COUNT_CAP && pty.room(Duration::ZERO) == Room::Full)
                || (looks > 4 && began.elapsed() >= HELD_UP))
        {
            *full = Some(began);
        }
        pause = (pause * 2).clamp(FIRST_LOOK, POLL_CAP);
    }
}

/// Write `burst` a piece at a time, telling `flow` how far it got, and hand
/// each request to `done` as soon as its last byte is out.
///
/// As soon as that, and not when the burst is out: a send whose own bytes
/// had all gone in ran out its deadline, and failed, when replies queued
/// behind it were stuck (#944).
fn write_burst(
    pty: &mut dyn PtyInput,
    burst: &mut Burst,
    flow: &InputFlow,
    closing: &AtomicBool,
    mut done: impl FnMut(WriteRequest),
) -> io::Result<()> {
    // Since when the terminal's input queue has been full, or when the
    // application last read once it had been. ConPTY takes input in whether
    // or not the application reads it (#149), so on Windows every piece
    // counts, and the send that gives up says no more than that it did.
    let mut full = cfg!(windows).then(Instant::now);
    let mut read_took = Duration::ZERO;
    let mut start = 0;
    // The large pieces are for an application that keeps up. Behind input
    // it has left unread no read finds them whole, and they hide the next
    // reads: Linux takes one in past its limit, and then nothing until as
    // much has been read. Half of what a read can find is enough to tell: a
    // full queue shows less than all of it for a moment after each read.
    let crowded = burst.bytes.len() > WRITE_CHUNK && pty.unread() >= UNREAD_COUNT_CAP / 2;
    let mut sizes = if crowded { &[] } else { OPENING }.iter();
    while start < burst.bytes.len() {
        let began = Instant::now();
        let room = wait_for_room(pty, &mut full, closing)?;
        let size = match full {
            None => *sizes.next().unwrap_or(&WRITE_CHUNK),
            Some(_) => WRITE_CHUNK,
        };
        let end = burst.piece_end(start, size);
        pty.write_all(&burst.bytes[start..end])?;
        let now = Instant::now();
        flow.written
            .fetch_add((end - start) as u64, Ordering::Relaxed);
        if full.is_none()
            && (end > QUEUE_HOLDS || (room == Room::Unknown && now - began >= HELD_UP))
        {
            full = Some(began);
        }
        if let Some(since) = &mut full {
            // The pieces that go in one after another came of one read.
            if now - began >= FIRST_LOOK {
                read_took = now - *since;
            }
            flow.saw_a_read(now, read_took);
            *since = now;
        }
        start = end;
        let mut flushed = false;
        while let Some((place, request)) = burst.requests.front() {
            if let Some(written) = &request.written {
                let out = start.min(place.end).saturating_sub(place.start);
                written.store(out, Ordering::Relaxed);
            }
            if place.end > start {
                break;
            }
            if !flushed {
                pty.flush()?;
                flushed = true;
            }
            if let Some((_, request)) = burst.requests.pop_front() {
                done(request);
            }
        }
    }
    // Nothing was typed: an empty string has no last byte to go out.
    for (_, request) in burst.requests.drain(..) {
        done(request);
    }
    Ok(())
}

/// How long an answer to a query waits behind an Esc the test has typed, at
/// most.
///
/// An answer begins with an ESC of its own, and whoever reads the two in one
/// go does not see the Escape key. Microsoft's newer Windows console drops
/// the first ESC: of 2,186 Esc typed right behind a resize, which makes that
/// console ask a question, 103 never reached the program (#978). crossterm
/// takes the two for one Esc on Unix, and the rest of the answer for text.
///
/// Typed keys are not held: a test that wants them read apart says so with
/// [`Terminal::send_after`].
const ESC_ALONE: Duration = Duration::from_millis(50);

/// Wait until an Esc that went out at `since` has been read, which only
/// Linux tells, or until [`ESC_ALONE`] has passed. Most are read at once:
/// on Linux half of the answers wait less than 20 µs.
fn leave_the_esc_alone(pty: &mut dyn PtyInput, since: Instant, closing: &AtomicBool) {
    while !closing.load(Ordering::Relaxed) {
        let left = ESC_ALONE.saturating_sub(since.elapsed());
        if left.is_zero() || (cfg!(target_os = "linux") && pty.unread() == 0) {
            break;
        }
        thread::sleep(left.min(FIRST_LOOK));
    }
}

/// Write what the test types and the reader answers into the PTY, until
/// the queue closes, the terminal is dropped or a write fails. Runs on a
/// dedicated thread.
fn writer_loop(
    pty: &mut dyn PtyInput,
    requests: &mpsc::Receiver<WriteRequest>,
    pending: &AtomicUsize,
    queued_bytes: &AtomicUsize,
    flow: &InputFlow,
    closing: &AtomicBool,
) {
    // The bytes are out, or never will be. While a reply waits to be written
    // it is undelivered, and that is precisely what the next wait's error
    // needs to be able to say. Only what `queue_replies` added for these
    // replies comes off either count, and it did so before it queued them,
    // so neither can go below zero.
    let settle = |request: WriteRequest, outcome: io::Result<()>| {
        pending.fetch_sub(request.replies, Ordering::Relaxed);
        queued_bytes.fetch_sub(request.reply_bytes, Ordering::Relaxed);
        if let Some(ack) = request.ack {
            // The caller may have given up already.
            let _ = ack.send(outcome);
        }
    };
    // When an Esc was the last to go out, and an answer held back for it.
    let mut esc: Option<Instant> = None;
    let mut held: Option<WriteRequest> = None;
    while let Some(request) = held.take().or_else(|| requests.recv().ok()) {
        if let Some(since) = esc.filter(|_| request.replies > 0) {
            leave_the_esc_alone(pty, since, closing);
        }
        // Take everything already queued behind this one and write it as
        // one burst. A write per burst instead of one per entry is what
        // keeps the writer from becoming the bottleneck the reader outruns;
        // a long one goes in pieces.
        let mut burst = Burst::default();
        burst.push(request);
        let mut ends_in_esc = burst.bytes.ends_with(b"\x1b");
        while let Ok(next) = requests.try_recv() {
            if ends_in_esc && next.replies > 0 {
                held = Some(next);
                break;
            }
            burst.push(next);
            ends_in_esc = burst.bytes.ends_with(b"\x1b");
        }
        flow.busy.store(true, Ordering::Relaxed);
        let result = write_burst(pty, &mut burst, flow, closing, |request| {
            settle(request, Ok(()));
        });
        flow.busy.store(false, Ordering::Relaxed);
        esc = ends_in_esc.then(Instant::now);
        if let Err(e) = result {
            // Every sender left learns why, and nothing more can be written.
            let left = burst.requests.into_iter().map(|(_, request)| request);
            for request in left.chain(held) {
                settle(request, Err(io::Error::new(e.kind(), e.to_string())));
            }
            break;
        }
    }
}

/// What a send that gave up at its deadline says when input was still going
/// in: `written` of its `total` bytes in `waited`, `ahead` naming what is
/// queued before them if none were, and the last of it `ago`. On Unix a
/// terminal's input queue, once full, takes bytes in only as the application
/// reads them, so bytes still going in mean the application is reading,
/// slowly. ConPTY reads its input pipe whether or not the application reads
/// (#149): a program that never read took 800 KB in a second there. So on
/// Windows the same observation says nothing about the application, and the
/// message does not claim it is reading.
fn still_going_in(
    written: usize,
    total: usize,
    ahead: &str,
    waited: Duration,
    ago: Duration,
) -> String {
    if cfg!(windows) {
        format!(
            "the input was still going in when the deadline came — {written} of {total} \
             bytes were written in {waited:?}{ahead}; ConPTY takes input in whether or not \
             the application reads it, so this does not tell an application reading slowly \
             from one that stopped; what was not written stays queued and is written on \
             in order"
        )
    } else {
        format!(
            "the application is reading its input more slowly than the deadline allows — \
             {written} of {total} bytes were written in {waited:?}{ahead}, and it was last \
             seen to read {} ms before the deadline; what was not written stays queued and \
             reaches the application as it reads",
            ago.as_millis()
        )
    }
}

/// Drain the PTY into the emulator until EOF, or until the terminal is
/// dropped, handing query replies to the writer thread through `replies_to`.
/// Runs on a dedicated thread.
fn reader_loop(
    output: Box<dyn Output>,
    shared: &Monitor<EmuState>,
    replies_to: &mpsc::Sender<WriteRequest>,
    pending: &AtomicUsize,
    queued_bytes: &AtomicUsize,
    ended: &OutputEnd,
) {
    let mut intake = {
        let state = shared.lock();
        let (bytes_taken, watching) = (Arc::clone(&state.bytes_taken), Arc::clone(&state.watching));
        let pause = state.console.kind().pause();
        Intake::new(output, shared, bytes_taken, watching, pause)
    };
    while let Some(piece) = intake.next_piece() {
        let Piece {
            taken,
            read,
            mut chunk,
            utf8_pending,
            pause,
            emptied,
        } = piece;
        // The emulator stops at each DEC 2026 frame end and at each query,
        // so state read there (screen, cursor) is exact — even when the same
        // chunk already carries the following bytes. Replies are built and
        // queued for the writer thread under the state lock, and written
        // after it is released; the state lock and the writer lock are never
        // held together.
        taken.apply(|state| {
            state.bytes_read += read as u64;
            if let Some(at) = emptied {
                let first = state.emptied.map_or(at, |(first, _)| first);
                state.emptied = Some((first, at));
            }
            // A panicked emulator is never fed again: its grid is in
            // whatever state the panic left it. The loop still runs, so
            // the PTY keeps draining and the child does not block
            // writing into a full buffer — the same reason the reply
            // queue never backpressures the reader.
            if state.emu_panic.is_some() {
                return;
            }
            state.silence = None;
            // Behind a wait for the state, which a look can hold for long.
            intake.catch_up();
            if state.watch.is_some() {
                state.emulate(|state| state.compare_display(pause));
            }
            // Counted before the chunk is processed, so a query
            // inside it is recorded against *this* read: output
            // batched into the same write as the probe must not
            // read as the application having moved past it.
            state.reads += 1;
            let mut replies: Vec<Vec<u8>> = Vec::new();
            let mut offset = 0;
            // Whether the read ends with a query that got a reply.
            let mut asked = false;
            // At least how many frames the rest of the read completes
            // after the next frame end, once a frame end has asked.
            let mut ahead: Option<u64> = None;
            // What a Windows console says for itself before it starts the
            // program goes no further than here.
            let questions = state.console.opening(&mut chunk);
            intake.a_pause_is(state.console.kind().pause());
            state.emulate(|state| {
                for question in &questions {
                    replies.extend(state.answer_the_console(question));
                    asked = chunk.is_empty();
                }
                let console = state.console.kind();
                state.emu.drawn_by_a_console(console == Kind::Draws);
                if !questions.is_empty() && console == Kind::PassesOn {
                    state.emu.console_asks_for_focus();
                }
                while offset < chunk.len() {
                    intake.catch_up();
                    let rest = &chunk[offset..];
                    let next = &rest[..intake.until_the_next_look(rest)];
                    let processed = state.emu.process(next);
                    // Kept per call rather than per read, so a panic
                    // later in this chunk keeps the modes up to the
                    // last call that returned. The count of what it drew too.
                    state.last_input_modes = state.emu.input_modes();
                    state.drawn = state.emu.drawn();
                    state.shown = state.emu.has_shown();
                    offset += processed.consumed;
                    state.since_frame = state
                        .since_frame
                        .map(|since| since.saturating_add(processed.consumed));
                    match processed.stop {
                        Some(Stop::UpdateBegun) => state.update_begun(&chunk[offset..]),
                        Some(Stop::FrameComplete(span)) => {
                            state.frames_seen += 1;
                            // The update open at the resize ended here,
                            // and every later one began after it (#836).
                            // Processing stops at the End, so the update
                            // that just ended is the last one begun.
                            if let Some(open) = state.open_at_resize.take() {
                                if state.emu.updates_begun() == open {
                                    state.stale_frame = Some(state.frames_seen);
                                }
                            }
                            // A frame the ring evicts before this read
                            // ends is one no wait can be offered, since
                            // waits look between reads: with
                            // FRAME_HISTORY more still to complete in
                            // it, this one's snapshot, a whole-grid copy
                            // under the lock, is not built. A recorder
                            // keeps every frame, so with one attached
                            // each is built. A flood of updates on a
                            // large grid held the lock for seconds a read
                            // (#900).
                            let recorders = state.live_recorders();
                            let later = if recorders.is_empty() {
                                *ahead.get_or_insert_with(|| {
                                    state.emu.frame_ends_ahead(&chunk[offset..])
                                })
                            } else {
                                0
                            };
                            ahead = ahead.map(|later| later.saturating_sub(1));
                            state.since_frame = None;
                            // Through `build_snapshot`, so a retained
                            // frame carries the repaint count like every
                            // other snapshot. Taking it straight from the
                            // emulator left `Screen::repaints()` at zero
                            // on exactly the screens `wait_frame` hands
                            // back — the ones most likely to be asked.
                            if later < FRAME_HISTORY as u64 {
                                let frame = state.build_snapshot();
                                if state.frames.len() == FRAME_HISTORY {
                                    state.frames.pop_front();
                                }
                                for recorder in recorders {
                                    recorder
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner)
                                        .push(frame.clone());
                                }
                                state.frames.push_back((state.frames_seen, frame));
                                state.since_frame = Some(0);
                            }
                            // Timings outlive the frame ring: a
                            // performance line is held over a run, not
                            // over the last eight repaints.
                            if state.timings.len() == FRAME_TIMING_HISTORY {
                                state.timings.pop_front();
                            }
                            state.timings.push_back(FrameTiming {
                                index: state.frames_seen,
                                duration: span.duration,
                                printable: span.printable,
                            });
                        }
                        Some(Stop::Query(query)) => {
                            if let Some(reply) = state.answer(&query) {
                                replies.push(reply);
                                asked = offset == chunk.len();
                            }
                        }
                        None => {}
                    }
                    // Closed without a frame, by a hard reset: the next
                    // frame was begun after the resize and is offered
                    // (#836). Processing stops at each frame's End, so
                    // an update that ended above was handled there. One
                    // closed and another begun inside this call leaves
                    // an update open, but a later-numbered one, which
                    // is offered like any begun after the resize.
                    if let Some(open) = state.open_at_resize {
                        if !state.emu.in_sync_update() || state.emu.updates_begun() != open {
                            state.open_at_resize = None;
                        }
                    }
                }
            });
            state.utf8_pending = utf8_pending;
            state.touch_by_output();
            // Queued before the lock is released: a waiter that sees
            // this read's screen — woken by the release, or by its own
            // tick — and types in response must find the replies ahead
            // of its input in the writer's queue, as a terminal answers
            // a query before it shows anything after it (#591).
            queue_replies(replies_to, &mut replies, state, pending, queued_bytes);
            state.silence = intake.silence(asked);
        });
    }
    ended.announce();
    shared.mutate(|state| {
        state.eof = true;
        state.touch_by_output();
    });
}

/// Hand this read's replies to the writer thread, leaving `replies` empty.
///
/// One queue entry per *read*, not per reply. A single read can carry
/// dozens of queries — a startup batch is a legitimate pattern — and
/// enqueueing each answer separately made the reader outrun the writer,
/// which issues one `write(2)` per entry. The queue then filled and answers
/// were discarded although nothing was blocked: measured at 173 of 200
/// delivered back-to-back, and 200 of 200 with a millisecond between the
/// queries. Batching is what removes that mismatch; ordering is unchanged,
/// since the bytes are concatenated in the order they were built.
///
/// Never waits, so it is safe under the state lock. A full queue — 64 reads'
/// worth of answers already pending — really does mean the application has
/// stopped reading, and the drain must keep running regardless, or the
/// child blocks writing into a full output buffer and the harness
/// deadlocks itself. So the only refusal is the memory bound, recorded as
/// dropped replies.
fn queue_replies(
    tx: &mpsc::Sender<WriteRequest>,
    replies: &mut Vec<Vec<u8>>,
    state: &mut EmuState,
    pending: &AtomicUsize,
    queued_bytes: &AtomicUsize,
) {
    if replies.is_empty() {
        return;
    }
    let batch: Vec<u8> = replies.concat();
    let count = replies.len();
    replies.clear();
    let size = batch.len();
    if queued_bytes.load(Ordering::Relaxed) + size > REPLY_QUEUE_BYTES {
        state.replies_dropped += count;
        return;
    }
    // Counted as pending *before* the hand-off, so a wait that fails while
    // the write is blocked can say how many answers are stuck.
    pending.fetch_add(count, Ordering::Relaxed);
    queued_bytes.fetch_add(size, Ordering::Relaxed);
    state.flow.queued.fetch_add(size as u64, Ordering::Relaxed);
    let request = WriteRequest {
        bytes: batch,
        ack: None, // fire and forget: never wait
        replies: count,
        reply_bytes: size,
        written: None,
    };
    if tx.send(request).is_err() {
        pending.fetch_sub(count, Ordering::Relaxed);
        queued_bytes.fetch_sub(size, Ordering::Relaxed);
    }
}

/// A resize that changed the size, as a wait after it needs it: how much
/// had been read and drawn when the grid took the size, what the grid then
/// held, and the size.
#[derive(Debug, Clone)]
struct Resized {
    reads: u64,
    drawn: u64,
    /// The grid as the resize left it, the old frame at the new size: kept
    /// for `resize_and_wait`, which compares against it, and not by
    /// `resize`, which would only have paid to build it.
    left: Option<Screen>,
    cols: u16,
    rows: u16,
}

impl Resized {
    /// Whether the application has drawn on the grid since the resize, as
    /// `state` and its current `screen` show: a printable character or an
    /// image, an identical repaint included, or a cell whose text or style is
    /// no longer what the resize left, a clear included.
    ///
    /// A read is not enough. Output that draws nothing — a cursor hidden, a
    /// mode set, a query, the start of a synchronized update — leaves the
    /// old frame on the grid, and `resize_and_wait` asked its predicate
    /// about that frame as soon as such output arrived: an application that
    /// hid its cursor before repainting, or asked where its cursor was,
    /// passed every time on the screen from before the resize (#788).
    fn drawn_since(&self, state: &EmuState, screen: &Screen) -> bool {
        state.drawn > self.drawn
            || self
                .left
                .as_ref()
                .is_some_and(|left| !screen.same_cells(left))
    }
}

/// The reads the grid had seen when it was resized last, and the size it got.
#[derive(Debug, Clone, Copy)]
struct LastResize {
    reads: u64,
    cols: u16,
    rows: u16,
}

/// Why an application that repaints when resized may not have done it, as the
/// timeout of a wait after a resize says. Until it looks for events for the
/// first time, `SIGWINCH` is ignored and nothing keeps it, which a test that
/// resizes right after the first screen runs into now and then (#1014).
const RESIZED_TOO_EARLY: &str = "the resize may have come before it looked for events for \
                                 the first time: press a key and wait for its effect before \
                                 you resize";

/// Why a wait after a resize never asked its predicate, as its timeout
/// says.
#[derive(Debug, Clone, Copy)]
enum Undrawn {
    /// Nothing at all was read after the resize.
    NothingRead,
    /// Output was read, and none of it drew.
    NothingDrawn,
}

/// A program running inside a real PTY, observed through an emulated screen.
///
/// See the crate-level docs for a full example. Dropping a `Terminal` kills
/// and reaps the child — tests never leak zombies, even on panic — and on
/// Unix kills what is left of the child's process group.
pub struct Terminal {
    child: PtyChild,
    /// What to signal it by. `None` where the platform reports no pid.
    #[cfg(unix)]
    child_id: Option<ChildId>,
    // Option only so Drop can close it under the PTY lifecycle lock;
    // Some for the entire life of the value outside Drop.
    master: Option<Box<dyn portable_pty::MasterPty + Send>>,
    /// The PTY layer's own writer, closed under the lifecycle lock by
    /// `Drop`; nothing writes through it. Empty where the writer thread was
    /// handed it for want of a duplicate of the master (Windows).
    writer: SharedWriter,
    /// Queue to the writer thread, which makes every write into the PTY.
    write_tx: mpsc::Sender<WriteRequest>,
    /// How the writer thread gets on with what it was handed.
    flow: Arc<InputFlow>,
    shared: Arc<Monitor<EmuState>>,
    /// Set by `Drop`, for the reader thread to end by (#917), and on Linux
    /// the writer thread's wait for room (#919). A reader without a duplicate
    /// of the master does not look at it: the close of the pseudo console
    /// ends its last read.
    dropped: Arc<AtomicBool>,
    default_timeout: Duration,
    /// When input or a signal was sent last. Quiet counts from there, where
    /// the last output is older (#988).
    last_input: Option<Instant>,
    exit_status: Option<ExitStatus>,
    /// The child was reaped by someone other than termlens, with its status
    /// lost: the kernel, where SIGCHLD is ignored (#630). Its pid may name
    /// another process now.
    reaped_elsewhere: bool,
    /// Where nothing else says the child is gone, when it was first seen
    /// reaped — across waits, not per wait (#593).
    exit_watch: ExitWatch,
    /// Announced by the reader thread once the output has ended.
    output_end: Arc<OutputEnd>,
    /// The child was reaped, and what it wrote is on the screen
    /// ([`drain`](Self::drain)).
    drained: bool,
    /// Until when the program has to end after its terminal closed, or the
    /// terminal to close after the program ended: [`EXIT_GRACE`] from the
    /// first error that was about to say how it is. The ones after it look
    /// once.
    ends_by: Option<Instant>,
    command_desc: String,
    /// Index of the newest frame [`wait_frame`](Terminal::wait_frame) has
    /// already returned from this terminal. Each call looks only past it,
    /// so N successive calls observe N distinct frames and a frame cannot
    /// satisfy two waits. Advanced by a resize too: a frame drawn at the
    /// old size is not the repaint that answers the new one. A `wait_frame`
    /// after the resize steps it past the frame of an update open at the
    /// resize, once that has ended (#836).
    frame_cursor: u64,
    /// The size (cols, rows) of the resize that last moved `frame_cursor`,
    /// while no frame has been returned since. A `wait_frame` timeout says
    /// what the application has not repainted since, and that is the resize
    /// then, not a frame this terminal returned (#705).
    frame_cursor_resize: Option<(u16, u16)>,
    /// The size the last resize that changed it gave, and how many reads the
    /// grid had seen by then. A wait that fails with none since says so: the
    /// application may not have heard of that resize (#1014).
    last_resize: Option<LastResize>,
    /// Index of the newest frame a `wait_frame` has offered its predicate,
    /// across calls: one that timed out returned no frame, and the next
    /// counted those it had been offered as gone unseen (#953).
    frames_offered: u64,
    /// How many frames left the ring before any `wait_frame` was offered
    /// them, since the cursor last moved. A frame in the ring is newer than
    /// each of them, so a frame returned leaves them all behind the cursor.
    frames_missed: u64,
    /// The frame `wait_frame` last returned, so a timeout can show what
    /// changed since rather than the live grid alone (#246).
    last_frame: Option<Screen>,
    /// The builder's recording budget, handed to each `record()`.
    record_budget: usize,
    /// The builder's graphics capture budget, which bounds a recording's
    /// image data too (#855).
    capture_graphics: usize,
    /// Declared pixels per cell, kept so a resize can recompute the PTY's
    /// pixel geometry rather than silently dropping it.
    cell_size: Option<(u16, u16)>,
    /// The buttons [`mouse_down`](Terminal::mouse_down) pressed and
    /// [`mouse_up`](Terminal::mouse_up) has not released, each with the
    /// modifiers it went down with, each button once. A motion reports the
    /// lowest-numbered of them, as xterm does, and `?1002` reports motion
    /// only while there is one.
    mouse_held: Vec<MouseChord>,
}

impl Terminal {
    /// Start configuring a terminal. See [`TerminalBuilder`].
    #[must_use]
    pub fn builder() -> TerminalBuilder {
        TerminalBuilder::default()
    }

    /// Snapshot the current screen.
    ///
    /// Taken under the reader lock: the snapshot is a consistent view of
    /// everything the child had written up to this instant.
    ///
    /// # It may be a half-painted frame
    ///
    /// "Up to this instant" is the literal truth, and the instant can fall
    /// **inside** a repaint. An application that brackets every repaint in
    /// DEC 2026 synchronized updates is no exception: `screen()` returns
    /// the live grid unconditionally, so if the application has opened an
    /// update and painted three of its five rows, that is what you get.
    /// Only [`wait_frame`](Self::wait_frame) is frame-gated, and it is
    /// frame-gated *because* this is not.
    ///
    /// This is deliberate — a torn read is exactly what you want when
    /// diagnosing an application hung mid-repaint, which is why timeout
    /// and [`Error::Eof`](crate::Error::Eof) screens keep showing it — but
    /// it means a whole-screen assertion needs one of:
    ///
    /// - the `Screen` returned by [`wait_frame`](Self::wait_frame), for an
    ///   application that emits synchronized updates: it is the frame the
    ///   predicate matched, complete by construction;
    /// - [`wait_idle`](Self::wait_idle) first, which will not call a
    ///   terminal idle while an update is open (see there) — the "settle
    ///   before whole-screen snapshots" rule on
    ///   [`wait_until`](Self::wait_until);
    /// - or a predicate naming the last thing the application paints, so
    ///   that its truth implies the repaint finished.
    #[must_use]
    pub fn screen(&self) -> Screen {
        self.shared.lock().snapshot()
    }

    /// Start recording every complete frame from now on, timestamped.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let rec = t.record();                              // every complete frame from here on
    /// t.send(termlens::Key::Char('j'))?;
    /// let frame = t.wait_frame(|s| s.contains("Counter: 1"))?;
    /// let frames = rec.stop()?;                          // oldest first, with timestamps
    /// assert_eq!(frames.len(), 1, "one keystroke, one repaint");
    /// frames.write_asciicast("counter.cast")?;           // render with `agg`
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Two uses share this: asserting on the *sequence* of repaints an
    /// animation, a progress bar or a multi-step redraw went through — every
    /// intermediate frame, not the one a predicate happened to name — and
    /// recording a session for a bug report or a README, which
    /// [`Recording::write_asciicast`] turns into a file `asciinema` plays and
    /// `agg` renders.
    ///
    /// The recorder receives what the frame ring receives: complete DEC 2026
    /// synchronized updates, and only those. Bounded by
    /// [`record_budget`](TerminalBuilder::record_budget) in cells and by
    /// [`capture_graphics`](TerminalBuilder::capture_graphics) in the image
    /// data the frames keep, oldest frames dropped and the drop reported. The recorder holds no borrow of the
    /// terminal; drive the application as usual while it runs, and drop it
    /// — or [`stop`](Recorder::stop) it — when the recording is over; a
    /// recorder that goes out of scope stops collecting.
    ///
    /// On Windows this needs Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support)):
    /// Windows' own ends an update before it sends what was drawn in it.
    pub fn record(&mut self) -> Recorder {
        let mut state = RecordingState::new(self.record_budget, self.capture_graphics);
        let started = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .map(|since_epoch| since_epoch.as_secs());
        let (state, term, size) = self.shared.mutate(|shared| {
            state.note(shared);
            let state = Arc::new(Mutex::new(state));
            // Ones ended since the last read would add up without one.
            shared.live_recorders();
            shared.recorders.push(Arc::downgrade(&state));
            (state, shared.term_name.clone(), shared.size())
        });
        Recorder {
            state,
            header: CastHeader {
                title: self.command_desc.clone(),
                term,
                size,
                started,
            },
        }
    }

    /// Per-frame cost for every repaint this terminal has seen, oldest
    /// first — the wall-clock span between the application's own
    /// synchronized-update markers, and how much it drew inside them.
    ///
    /// This is what lets a suite hold a performance line as well as a
    /// correctness one. A TUI's most common regression is not wrong output; it
    /// is a repaint that got slower or larger, and no content predicate can
    /// see either.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.wait_frame(|s| s.contains("ready"))?;
    /// let mut spans: Vec<_> = t.frame_timings().iter().map(|f| f.duration()).collect();
    /// spans.sort_unstable();
    /// let p99 = spans[spans.len() * 99 / 100];
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Read [`FrameTiming`] for what the span includes — it is measured
    /// through a PTY and covers the application's write pacing, so it is a
    /// trend to watch rather than a render benchmark.
    ///
    /// The series is bounded at the last **512** repaints, independently of
    /// the eight frames [`wait_frame`](Self::wait_frame) retains: a timing is
    /// three words where a frame is a whole grid, so there is no reason for a
    /// cost to be forgotten as soon as its content ages out.
    ///
    /// On Windows this needs Microsoft's newer console, as
    /// [`wait_frame`](Self::wait_frame) does.
    #[must_use]
    pub fn frame_timings(&self) -> Vec<FrameTiming> {
        self.shared.lock().timings.iter().copied().collect()
    }

    /// Send one key press or modifier [`Chord`](crate::Chord). See
    /// [`Key`](crate::Key) for the encodings.
    ///
    /// # Errors
    ///
    /// [`Error::Write`] when the bytes cannot be handed to the child — it
    /// released the terminal, or it stopped reading its input, or reads it
    /// more slowly than the deadline allows, and the write gave up at the
    /// terminal's deadline rather than blocking forever; the error says
    /// which, and for a slow reader how many bytes went (on Windows, where
    /// ConPTY takes input in whether or not the application reads it, only
    /// that the input was still going in, and how much went). A
    /// write still blocked when the child releases the terminal fails then,
    /// naming the exit, rather than at the deadline. The error embeds the
    /// screen, so a CI log shows what the application was displaying when
    /// the keystroke had nowhere to go. A write that gave up is not
    /// withdrawn: [`Error::Write`] says what happens to its bytes.
    ///
    /// This is the same answer on every platform. A raw write to a closed
    /// terminal fails with `EIO` on macOS and *succeeds* on Linux, where
    /// the bytes queue up for a reader that no longer exists; termlens
    /// checks first, so a keystroke is never silently swallowed on one OS
    /// and reported on another.
    ///
    /// [`send_str`](Self::send_str), [`paste`](Self::paste),
    /// [`click`](Self::click), [`drag`](Self::drag),
    /// [`scroll`](Self::scroll), [`mouse_move`](Self::mouse_move),
    /// [`mouse_down`](Self::mouse_down) and [`mouse_up`](Self::mouse_up)
    /// share this contract.
    ///
    /// # Panics
    ///
    /// Panics for a key with no encoding: `Key::F(n)` outside F1–F12, or
    /// `Key::Ctrl(c)` for a character with no control code.
    #[track_caller]
    pub fn send(&mut self, key: impl Input + fmt::Debug) -> Result<()> {
        let what = format!("{key:?}");
        self.ensure_deliverable(&what)?;
        let modes = self.input_modes();
        let mut bytes = key.encode_modal(modes.application_cursor);
        if modes.new_line {
            bytes = crate::keys::in_new_line_mode(&bytes);
        }
        self.write_input(&bytes, &what)
    }

    /// Wait `delay`, then send one key — so this write and the previous one
    /// land in **separate reads**.
    ///
    /// The remedy for the [`Esc`](crate::Key::Esc) wire ambiguity when the
    /// `Esc` has no observable effect to wait for. `Esc` followed
    /// immediately by another key is byte-identical to an `Alt` chord, and
    /// whether the application sees one chord or two presses depends on
    /// whether its input loop happens to read both writes together. A
    /// vim-style TUI where `Esc` leaves insert mode silently and `j` then
    /// moves down cannot otherwise be driven at all:
    ///
    /// ```no_run
    /// # use std::time::Duration;
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.send(termlens::Key::Esc)?;
    /// // Two presses, not Alt+j — the delay is what makes it so.
    /// t.send_after(Duration::from_millis(20), termlens::Key::Char('j'))?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # This is a heuristic, and the delay is deliberately at the call site
    ///
    /// It works by making the application's *read* boundary fall between the
    /// two writes, and nothing here can force that: an application that
    /// polls slowly, or is descheduled at the wrong moment, can still merge
    /// them. So the delay is a named argument rather than a hidden constant
    /// — a test that only passes because of a sleep should say the sleep out
    /// loud.
    ///
    /// For the same reason `send(Key::Esc)` does **not** carry a default
    /// separation. Most suites send `Esc` where nothing follows it, and a
    /// hidden sleep would slow every one of them for a hazard they do not
    /// have — while making the tests that *do* depend on it work for a
    /// reason invisible at the call site.
    ///
    /// `delay` is a plain sleep on the calling thread and is **not** bounded
    /// by the terminal's deadline: it is time you asked to spend, not a wait
    /// for something to happen.
    ///
    /// # Errors
    ///
    /// Same contract as [`send`](Self::send), evaluated after the delay.
    ///
    /// # Panics
    ///
    /// As [`send`](Self::send) does, after the delay.
    #[track_caller]
    pub fn send_after(&mut self, delay: Duration, key: impl Input + fmt::Debug) -> Result<()> {
        thread::sleep(delay);
        self.send(key)
    }

    /// Send a string literally as UTF-8 bytes, with no key mapping or appended
    /// newline. Any `\n` already in `s` is sent as LF (`0x0A`), unlike
    /// [`crate::Key::Enter`], which sends the CR (`\r`) a terminal produces for Enter.
    /// Use [`paste`](Self::paste) when you want terminal-style line-break
    /// handling.
    ///
    /// # Errors
    ///
    /// Same contract as [`send`](Self::send).
    #[track_caller]
    pub fn send_str(&mut self, s: &str) -> Result<()> {
        self.ensure_deliverable("literal text")?;
        self.write_input(s.as_bytes(), "literal text")
    }

    /// Paste text, the way a terminal pastes.
    ///
    /// When the application has enabled bracketed paste (mode 2004 —
    /// crossterm's `EnableBracketedPaste`), the text arrives wrapped in
    /// `ESC[200~ … ESC[201~` and the application sees **one paste
    /// event**, not a burst of key presses. When it hasn't, the bytes
    /// arrive unwrapped — exactly like a real terminal.
    ///
    /// Two transformations make the paste behave like a real one, both
    /// applied to the text itself:
    ///
    /// - **Line breaks become `\r`**, the byte the Enter key produces.
    ///   Applications in raw mode (which clears `ICRNL`) never see `\n`
    ///   from a terminal, so a pasted `"a\nb"` would otherwise be a line
    ///   break the application does not recognize.
    /// - **Paste markers inside the text are removed** while bracketed
    ///   paste is active, repeatedly until none remain. Otherwise an
    ///   embedded `ESC[201~` would end the paste early and the remainder
    ///   would arrive as ordinary key presses — the classic paste
    ///   injection, and a silent way for a test to exercise something
    ///   other than what it wrote.
    ///
    /// To send bytes with no transformation at all, use
    /// [`send_str`](Self::send_str) and write the brackets yourself.
    ///
    /// # Errors
    ///
    /// Same contract as [`send`](Self::send).
    #[track_caller]
    pub fn paste(&mut self, text: &str) -> Result<()> {
        self.ensure_deliverable("a paste")?;
        // Real terminals send CR for a pasted line break; \r\n collapses
        // to a single CR rather than two line breaks.
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.input_modes().bracketed_paste {
            let mut bytes = b"\x1b[200~".to_vec();
            bytes.extend_from_slice(strip_paste_markers(&text).as_bytes());
            bytes.extend_from_slice(b"\x1b[201~");
            self.write_input(&bytes, "a bracketed paste")
        } else {
            self.write_input(text.as_bytes(), "a paste")
        }
    }

    /// Tell the application the window **gained** focus (`ESC [ I`).
    ///
    /// Mode-aware in the way every other input is: sent only when the
    /// application enabled focus reporting (`CSI ?1004 h`), and a typed
    /// error when it did not. That is the same contract
    /// [`click`](Self::click) uses for mouse tracking, and the same
    /// reasoning — a real terminal does not send an application events it
    /// never asked for, and bytes it did not ask for would be misparsed as
    /// keys.
    ///
    /// Real TUIs use focus to pause animations, dim their chrome or drop a
    /// cursor block, and without a way to deliver the event the unfocused
    /// branch of that code is unreachable rather than merely unasserted.
    /// [`Screen::focus_events`](crate::Screen::focus_events) reads the mode
    /// back, so a test can assert the application asked in the first place.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.wait_until(|s| s.focus_events())?;   // it asked
    /// t.focus_out()?;
    /// t.wait_until(|s| s.contains("paused"))?;
    /// t.focus_in()?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Write`] when the child is gone, then [`Error::Input`] when
    /// the application has not enabled focus reporting.
    #[track_caller]
    pub fn focus_in(&mut self) -> Result<()> {
        self.focus(true)
    }

    /// Tell the application the window **lost** focus (`ESC [ O`).
    ///
    /// # Errors
    ///
    /// Same conditions as [`focus_in`](Self::focus_in).
    #[track_caller]
    pub fn focus_out(&mut self) -> Result<()> {
        self.focus(false)
    }

    #[track_caller]
    fn focus(&mut self, gained: bool) -> Result<()> {
        let what = if gained { "focus-in" } else { "focus-out" };
        self.ensure_deliverable(what)?;
        if !self.input_modes().focus_events {
            return Err(refused(
                "the application has not enabled focus reporting \
                 (no CSI ?1004 h was seen)",
            ));
        }
        let bytes: &[u8] = if gained { b"\x1b[I" } else { b"\x1b[O" };
        self.write_input(bytes, what)
    }

    /// Click the primary button at `(col, row)` — **column first**, 0-based:
    /// the geometry order of [`TerminalBuilder::size`] and [`Screen::size`],
    /// and the reverse of the `(row, col)` that [`Screen::find`] and
    /// [`Screen::cell`] use for cell addresses. The hand-off from a search
    /// to a click is where the two orders meet, so write the swap out:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let s = t.screen();
    /// let (row, col) = s.find("MENU").expect("the menu is on screen");
    /// t.click(col, row)?; // find gives (row, col); click takes (col, row)
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Sends a press — and, when the application's
    /// tracking mode reports them, a release — encoded exactly as the
    /// tracking mode and encoding **the application enabled** (SGR 1006,
    /// urxvt 1015, UTF-8 1005, or the legacy byte form when none is).
    ///
    /// # Errors
    ///
    /// [`Error::Write`] when the child is gone, checked *first* so a
    /// reaped child is named as such instead of being reported as a
    /// missing tracking mode. Then [`Error::Input`] when the application
    /// has not enabled mouse tracking (feeding it mouse bytes anyway would
    /// be misparsed as garbage keys), when `(col, row)` is outside the
    /// current grid, or when the position is unrepresentable in the legacy
    /// encoding (columns/rows beyond 222).
    ///
    /// Under X10 tracking (`CSI ? 9 h`) the report carries the button
    /// alone, as xterm's does: modifiers given to
    /// [`click_with`](Self::click_with) are not sent.
    #[track_caller]
    pub fn click(&mut self, col: u16, row: u16) -> Result<()> {
        self.click_with(MouseButton::Left, col, row)
    }

    /// Click a specific button, optionally with modifiers, at
    /// `(col, row)`.
    ///
    /// Takes a [`MouseButton`] or a [`MouseChord`], the same way
    /// [`send`](Self::send) takes a [`Key`](crate::Key) or a
    /// [`Chord`](crate::Chord):
    ///
    /// ```no_run
    /// # use termlens::MouseButton;
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.click_with(MouseButton::Right, 10, 4)?;          // context menu
    /// t.click_with(MouseButton::Left.ctrl(), 10, 4)?;    // multi-select
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The modifiers are reported on the release as well as on the press,
    /// in every encoding, as xterm reports them.
    ///
    /// # Errors
    ///
    /// Same conditions as [`click`](Self::click).
    #[track_caller]
    pub fn click_with(&mut self, button: impl Into<MouseChord>, col: u16, row: u16) -> Result<()> {
        self.ensure_deliverable("a mouse click")?;
        let chord = button.into();
        let modes = self.input_modes();
        let press_only = match modes.mouse {
            MouseMode::None => return Err(no_mouse_tracking()),
            MouseMode::Press => true,
            MouseMode::PressRelease | MouseMode::ButtonMotion | MouseMode::AnyMotion => false,
        };
        let (cols, rows) = self.shared.lock().size();
        check_mouse_in_grid(col, row, cols, rows)?;
        // X10 reports the button alone: xterm sends no key state in that
        // mode, so a modifier on the wire is one the application could
        // never have seen from a terminal (#642).
        let code = if press_only {
            chord.button.code()
        } else {
            chord.code()
        };
        let mut bytes = self.mouse_report(&modes, code, col, row, true)?;
        if !press_only {
            bytes.extend(self.mouse_report(&modes, code, col, row, false)?);
        }
        self.write_input(&bytes, "a mouse click")
    }

    /// Drag from `(from_col, from_row)` to `(to_col, to_row)`: press, a
    /// motion report **per cell crossed**, release. A drag whose ends are
    /// the same cell crosses none, so it is a press and a release, as a
    /// terminal reports a click.
    ///
    /// Coordinates are columns first, matching [`click`](Self::click) and
    /// the other mouse methods. [`Screen::find`](crate::Screen::find) returns
    /// `(row, col)` instead, so destructure its result before passing it here.
    ///
    /// The path is a straight line, interpolated on both axes for a diagonal
    /// drag. A real pointer's exact path is not reproducible and does not
    /// need to be; what matters is that every intervening cell is reported,
    /// because an application may act on the path and not just its ends — a
    /// drawing surface painting each crossed cell, a selection highlighting
    /// incrementally, a drag that has to cross a pane edge to register.
    ///
    /// The motion reports name this button, or a lower-numbered one that
    /// [`mouse_down`](Self::mouse_down) holds meanwhile, as those of
    /// [`mouse_move`](Self::mouse_move) do.
    ///
    /// What actually reaches the application depends on what it asked
    /// for, as always. Under button-event or any-event tracking
    /// (`?1002`/`?1003`) the motion reports are included; under plain
    /// `?1000` the application asked not to hear about motion, so it
    /// receives the press and release alone — the endpoints, which is
    /// what selection handling usually needs. Under X10 (`?9`) there is
    /// no release at all, so a drag cannot be expressed and this is a
    /// typed error rather than a misleading half-gesture.
    ///
    /// On Windows the console puts moves together that the application has
    /// not read yet, so one with crossterm can hear the press, the last cell
    /// and the release alone. If the cells on the way matter, use
    /// [`mouse_down`](Self::mouse_down), [`mouse_move`](Self::mouse_move) and
    /// [`mouse_up`](Self::mouse_up), and wait for the effect of each move.
    ///
    /// # Errors
    ///
    /// [`Error::Write`] when the child is gone (checked first, as on
    /// [`click`](Self::click)), then [`Error::Input`] when no mouse
    /// tracking is enabled, when the tracking mode is X10, when either
    /// endpoint is outside the current grid, or when a position is
    /// unrepresentable in the encoding the application selected.
    ///
    /// Only the endpoints are checked against the grid. The interpolated
    /// path stays between them on both axes, so an interior step cannot
    /// leave the grid unless an endpoint already has.
    #[track_caller]
    pub fn drag(
        &mut self,
        button: impl Into<MouseChord>,
        from_col: u16,
        from_row: u16,
        to_col: u16,
        to_row: u16,
    ) -> Result<()> {
        self.ensure_deliverable("a mouse drag")?;
        let chord = button.into();
        let modes = self.input_modes();
        let report_motion = match modes.mouse {
            MouseMode::None => return Err(no_mouse_tracking()),
            MouseMode::Press => {
                return Err(refused(
                    "the application enabled X10 mouse tracking (CSI ?9 h), which \
                     reports presses only — a drag has no release to report",
                ))
            }
            MouseMode::PressRelease => false,
            MouseMode::ButtonMotion | MouseMode::AnyMotion => true,
        };
        let (cols, rows) = self.shared.lock().size();
        let from = (from_col, from_row);
        let to = (to_col, to_row);
        // Endpoints only — see the Errors section above.
        check_mouse_in_grid(from.0, from.1, cols, rows)?;
        check_mouse_in_grid(to.0, to.1, cols, rows)?;
        let mut bytes = self.mouse_report(&modes, chord.code(), from.0, from.1, true)?;
        if report_motion {
            // One motion report per cell crossed, which is what a terminal
            // sends. A single report at the destination is invisible to an
            // application that only asks "where did it start, where is it
            // now" — and wrong for every application that does something
            // *along* the path: a drawing surface painting each crossed
            // cell, a selection highlighting incrementally, a drag that has
            // to cross a pane edge to register. A motion report is the
            // button code plus 32, and the button is the lowest-numbered one
            // down, as `mouse_move` reports it: this one, or one a
            // `mouse_down` still holds (#963).
            let lowest = self.mouse_held.iter().fold(chord, |lowest, held| {
                if held.button.code() < lowest.button.code() {
                    *held
                } else {
                    lowest
                }
            });
            for (col, row) in cells_between(from, to) {
                bytes.extend(self.mouse_report(&modes, lowest.code() + 32, col, row, true)?);
            }
        }
        bytes.extend(self.mouse_report(&modes, chord.code(), to.0, to.1, false)?);
        self.write_input(&bytes, "a mouse drag")
    }

    /// Move the pointer to `(col, row)` — columns first, like
    /// [`click`](Self::click) — with no button held: a hover. Or, with a
    /// button [`mouse_down`](Self::mouse_down) pressed and not yet released,
    /// one step of a drag driven by hand.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.mouse_move(10, 4)?;                          // hover over a button
    /// t.wait_until(|s| s.contains("Save (ctrl+s)"))?; // its tooltip
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The report is the motion a terminal sends: the button code of the
    /// press still held, with the modifiers it went down with, or `3`, no
    /// button, plus 32, as xterm writes it. With several held, the button is
    /// the lowest-numbered of them, left before middle before right, which
    /// is the one xterm reports (`FirstBitN` over the buttons it holds, in
    /// its `button.c`): the encodings cannot name two. With no button that
    /// is SGR `CSI < 35 ; col ; row M`, which crossterm reads as `Moved`;
    /// with the left button held, `CSI < 32 ; … M`, `Drag(Left)`. It is
    /// encoded as `click` encodes, in the encoding the application enabled.
    ///
    /// # Errors
    ///
    /// [`Error::Write`] when the child is gone, checked first as on `click`.
    /// Then [`Error::Input`] when the application's tracking mode does not
    /// report this motion, as a terminal would not: a move with no button
    /// held needs any-event tracking (`CSI ? 1003 h`), and one with a button
    /// held that or button-event tracking (`?1002`); press-and-release
    /// tracking (`?1000`) and X10 (`?9`) report no motion at all. Then, as
    /// on `click`, when no tracking is enabled, when `(col, row)` is outside
    /// the current grid, or when the position is unrepresentable in the
    /// legacy encoding (columns/rows beyond 222).
    #[track_caller]
    pub fn mouse_move(&mut self, col: u16, row: u16) -> Result<()> {
        self.ensure_deliverable("a mouse move")?;
        let modes = self.input_modes();
        // The lowest-numbered held button, as xterm's `FirstBitN` picks it.
        // The last one pressed was reported, so a right press made while the
        // left was held turned every later step into a right-button drag.
        let held = self
            .mouse_held
            .iter()
            .min_by_key(|held| held.button.code())
            .copied();
        match (modes.mouse, held) {
            (MouseMode::None, _) => return Err(no_mouse_tracking()),
            (MouseMode::Press, _) => {
                return Err(refused(
                    "the application enabled X10 mouse tracking (CSI ?9 h), which \
                     reports presses only — a terminal sends no motion in that mode",
                ))
            }
            (MouseMode::PressRelease, _) => {
                return Err(refused(
                    "the application enabled press-and-release mouse tracking \
                     (CSI ?1000 h), which reports no motion — a move needs \
                     button-event tracking (?1002) with a button held, or any-event \
                     tracking (?1003)",
                ))
            }
            (MouseMode::ButtonMotion, None) => {
                return Err(refused(
                    "the application enabled button-event mouse tracking (CSI ?1002 h), \
                     which reports motion only while a button is held, and no \
                     mouse_down holds one — a move with no button needs any-event \
                     tracking (?1003)",
                ))
            }
            (MouseMode::ButtonMotion, Some(_)) | (MouseMode::AnyMotion, _) => {}
        }
        let (cols, rows) = self.shared.lock().size();
        check_mouse_in_grid(col, row, cols, rows)?;
        // A motion report is the button code plus 32, and with no button
        // held the code is 3, the one a release carries: xterm's `BtnCode`.
        let code = held.map_or(3, MouseChord::code) + 32;
        let bytes = self.mouse_report(&modes, code, col, row, true)?;
        self.write_input(&bytes, "a mouse move")
    }

    /// Press `button` at `(col, row)` and hold it: the first half of
    /// [`click_with`](Self::click_with), for a gesture a test drives step
    /// by step — press, [`mouse_move`](Self::mouse_move), look at the
    /// screen mid-drag, [`mouse_up`](Self::mouse_up):
    ///
    /// ```no_run
    /// # use termlens::MouseButton;
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.mouse_down(MouseButton::Left, 2, 5)?;          // grab the splitter
    /// t.mouse_move(20, 5)?;                            // Drag(Left)
    /// t.wait_until(|s| s.contains("width: 20"))?;      // mid-gesture
    /// t.mouse_up(MouseButton::Left, 20, 5)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The press is encoded as `click_with` encodes its press, and under
    /// X10 (`CSI ? 9 h`) it carries the button alone, as xterm's does. The
    /// button counts as held, with these modifiers, until `mouse_up`
    /// releases it: a motion in between reports it, or, with buttons held
    /// together, the lowest-numbered of them (see
    /// [`mouse_move`](Self::mouse_move)). Under `?1002` or
    /// `?1003`, a press, a move to each cell on the way and a release of
    /// the same chord send exactly what [`drag`](Self::drag) sends. A
    /// button pressed again while held is pressed again, as written, and
    /// is held from then on with the new modifiers.
    ///
    /// # Errors
    ///
    /// Same conditions as [`click`](Self::click). A press whose write gave
    /// up is held all the same: [`Error::Write`] says its bytes stay queued
    /// for the application.
    #[track_caller]
    pub fn mouse_down(&mut self, button: impl Into<MouseChord>, col: u16, row: u16) -> Result<()> {
        self.ensure_deliverable("a mouse press")?;
        let chord = button.into();
        let modes = self.input_modes();
        // X10 reports the button alone, as `click_with` sends it (#642).
        let code = match modes.mouse {
            MouseMode::None => return Err(no_mouse_tracking()),
            MouseMode::Press => chord.button.code(),
            MouseMode::PressRelease | MouseMode::ButtonMotion | MouseMode::AnyMotion => {
                chord.code()
            }
        };
        let (cols, rows) = self.shared.lock().size();
        check_mouse_in_grid(col, row, cols, rows)?;
        let bytes = self.mouse_report(&modes, code, col, row, true)?;
        self.mouse_held.retain(|held| held.button != chord.button);
        self.mouse_held.push(chord);
        self.write_input(&bytes, "a mouse press")
    }

    /// Release `button` at `(col, row)`: the second half of
    /// [`click_with`](Self::click_with), ending a gesture
    /// [`mouse_down`](Self::mouse_down) began, wherever the pointer has
    /// moved since. See `mouse_down` for an example.
    ///
    /// The release is encoded as `click_with` encodes its release: SGR
    /// repeats the button code with a final `m`, and the other encodings
    /// send button `3` plus the modifier bits, which is why the button
    /// released is not on the wire there. The modifiers are the ones given
    /// here. A button that is not held is released all the same, as
    /// written; a motion after the release reports the press still held, if
    /// any.
    ///
    /// # Errors
    ///
    /// Same conditions as [`click`](Self::click), and [`Error::Input`] under
    /// X10 tracking (`CSI ? 9 h`), in which a terminal reports no release.
    /// The button is then still held.
    #[track_caller]
    pub fn mouse_up(&mut self, button: impl Into<MouseChord>, col: u16, row: u16) -> Result<()> {
        self.ensure_deliverable("a mouse release")?;
        let chord = button.into();
        let modes = self.input_modes();
        match modes.mouse {
            MouseMode::None => return Err(no_mouse_tracking()),
            MouseMode::Press => {
                return Err(refused(
                    "the application enabled X10 mouse tracking (CSI ?9 h), which \
                     reports presses only — a terminal sends no release in that mode",
                ))
            }
            MouseMode::PressRelease | MouseMode::ButtonMotion | MouseMode::AnyMotion => {}
        }
        let (cols, rows) = self.shared.lock().size();
        check_mouse_in_grid(col, row, cols, rows)?;
        let bytes = self.mouse_report(&modes, chord.code(), col, row, false)?;
        self.mouse_held.retain(|held| held.button != chord.button);
        self.write_input(&bytes, "a mouse release")
    }

    /// Scroll the wheel one notch at `(col, row)` (0-based).
    ///
    /// The unmodified case of [`scroll_with`](Self::scroll_with), exactly as
    /// [`click`](Self::click) is of [`click_with`](Self::click_with).
    ///
    /// # Errors
    ///
    /// Same conditions as [`scroll_with`](Self::scroll_with).
    #[track_caller]
    pub fn scroll(&mut self, col: u16, row: u16, direction: Scroll) -> Result<()> {
        self.scroll_with(direction, col, row)
    }

    /// Scroll the wheel one notch at `(col, row)`, optionally with
    /// modifiers.
    ///
    /// Takes a [`Scroll`] or a [`ScrollChord`], the same way
    /// [`click_with`](Self::click_with) takes a [`MouseButton`] or a
    /// [`MouseChord`] — and in the same argument order, gesture first:
    ///
    /// ```no_run
    /// # use termlens::Scroll;
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.scroll_with(Scroll::Up.ctrl(), 10, 4)?;      // zoom in
    /// t.scroll_with(Scroll::Down.shift(), 10, 4)?;   // horizontal scroll
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// `Ctrl`-wheel is zoom and `Shift`-wheel is horizontal scrolling in a
    /// large share of terminal applications, and before this neither could
    /// be sent at all — so the binding most likely to be wired to the wrong
    /// handler was the one with no coverage. On the wire the modifiers ride
    /// on the wheel's button code exactly as they do on a click: `+4`
    /// shift, `+8` alt, `+16` ctrl.
    ///
    /// # Errors
    ///
    /// Same conditions as [`click`](Self::click), and [`Error::Input`] under
    /// X10 tracking (`CSI ? 9 h`), in which a terminal reports no wheel.
    #[track_caller]
    pub fn scroll_with(
        &mut self,
        direction: impl Into<ScrollChord>,
        col: u16,
        row: u16,
    ) -> Result<()> {
        self.ensure_deliverable("a mouse scroll")?;
        let chord = direction.into();
        let modes = self.input_modes();
        match modes.mouse {
            MouseMode::None => return Err(no_mouse_tracking()),
            // xterm reports buttons 1 to 3 alone in X10 mode, so a wheel
            // notch never reaches an application that asked for it (#642).
            MouseMode::Press => {
                return Err(refused(
                    "the application enabled X10 mouse tracking (CSI ?9 h), which \
                     reports button presses only — a terminal sends no wheel \
                     events in that mode",
                ))
            }
            MouseMode::PressRelease | MouseMode::ButtonMotion | MouseMode::AnyMotion => {}
        }
        let (cols, rows) = self.shared.lock().size();
        check_mouse_in_grid(col, row, cols, rows)?;
        // Wheel events are presses only; there is no release.
        let bytes = self.mouse_report(&modes, chord.code(), col, row, true)?;
        self.write_input(&bytes, "a mouse scroll")
    }

    fn input_modes(&self) -> InputModes {
        self.shared.lock().input_modes()
    }

    #[track_caller]
    fn mouse_report(
        &self,
        modes: &InputModes,
        button: u8,
        col: u16,
        row: u16,
        press: bool,
    ) -> Result<Vec<u8>> {
        if modes.mouse_encoding == MouseEncoding::Sgr {
            return Ok(mouse_sgr(button, col, row, press));
        }
        // The legacy form is what a terminal sends when no extended encoding
        // is enabled, so the message names the ones that would have reached
        // this position rather than saying the application chose legacy:
        // an application that enabled 1015 was told that before #640.
        if modes.mouse_encoding == MouseEncoding::Legacy && (col > 222 || row > 222) {
            return Err(refused(format!(
                "({col}, {row}) is unrepresentable in the legacy mouse \
                 encoding (max 222), which is in force because the \
                 application enabled no extended one (SGR ?1006, urxvt \
                 ?1015 or UTF-8 ?1005)"
            )));
        }
        // The remaining forms all report a release as button 3 and keep
        // the `+ 32` on the button; the legacy and UTF-8 ones differ only
        // in how a coordinate byte above 127 is written.
        //
        // The modifier bits stay on a release. xterm's `BtnCode` starts
        // from `32 + (KeyState << 2)` and adds 3 for a release, and Windows
        // Terminal sets the same bits on its release code. A bare 3 here
        // told the application the keys went down with the button and came
        // up without it (#701).
        let button = if press {
            button
        } else {
            3 + (button & 0b1_1100)
        };
        Ok(match modes.mouse_encoding {
            MouseEncoding::Utf8 => mouse_utf8(button, col, row),
            MouseEncoding::Urxvt => mouse_urxvt(button, col, row),
            MouseEncoding::Legacy | MouseEncoding::Sgr => mouse_legacy(button, col, row),
        })
    }

    /// Hand `bytes` to the child, or report why it was impossible.
    #[track_caller]
    fn write_input(&mut self, bytes: &[u8], what: &str) -> Result<()> {
        // Build the message (which takes the state lock for the screen)
        // strictly after the write attempt finishes, so no two locks are
        // ever held together.
        let written = self.write_within_deadline(bytes);
        // Also where it failed: part of it may have arrived.
        self.last_input = Some(Instant::now());
        match written {
            Ok(()) => Ok(()),
            Err(reason) => Err(self.not_sent(what, &reason, Location::caller())),
        }
    }

    /// Refuse an input operation nothing can receive.
    ///
    /// Two reasons this is a check of our own rather than a reliance on the
    /// write failing.
    ///
    /// **The platforms disagree.** Writing to a master whose slave is
    /// closed fails with `EIO` on macOS and *succeeds* on Linux, where the
    /// bytes land in an input queue with no reader left to drain it. So
    /// without this, the same call reports an error on one CI runner and
    /// silently discards a keystroke on the other — and silence is the
    /// worse half, because the test then fails at a later wait whose screen
    /// never changed, far from the cause.
    ///
    /// **It gives the mouse path the right diagnosis.** Called before the
    /// mouse-tracking check, because a child that is gone never enabled
    /// tracking either: checking the mode first answers "no `CSI ?1000 h`
    /// is in force", which is true and is not the reason.
    ///
    /// The signal is **EOF, not "did we reap something"**. EOF means every
    /// slave descriptor is closed, which is exactly the condition under
    /// which no one can read — while a reaped child says nothing about a
    /// grandchild that inherited the terminal and is still reading it.
    /// Windows is the exception, and a documented one: a pseudoconsole
    /// never reports EOF while it is open, so there the reaped child is
    /// the signal (see [`EXIT_CLOSES_THE_TERMINAL`]).
    #[track_caller]
    fn ensure_deliverable(&mut self, what: &str) -> Result<()> {
        if !self.terminal_closed() {
            return Ok(());
        }
        let fate = self.fate();
        Err(self.not_sent(what, &fate.to_string(), Location::caller()))
    }

    /// The error of an input that did not reach the program.
    fn not_sent(&self, what: &str, reason: &str, place: &Location<'_>) -> Error {
        Error::Write {
            what: format!("{what} to `{}`: {reason}", self.command_desc).into(),
            screen: self.screen(),
        }
        .placed(place)
        .recorded()
    }

    /// What became of the program, now that its terminal has closed (#996).
    fn fate(&mut self) -> Fate {
        let by = self.ends_by();
        self.fate_by(by)
    }

    /// See the field of this name.
    fn ends_by(&mut self) -> Instant {
        *self
            .ends_by
            .get_or_insert_with(|| Instant::now() + EXIT_GRACE)
    }

    /// What has become of the program by `by`, or as soon as it has ended.
    ///
    /// Its status is looked at and not taken. That is
    /// [`wait_exit`](Self::wait_exit)'s to do, and a drop stops what the
    /// program left behind only while nobody has reaped it.
    #[cfg_attr(not(unix), allow(unused_variables))]
    fn fate_by(&mut self, by: Instant) -> Fate {
        if let Some(status) = &self.exit_status {
            return Fate::Ended(status.clone());
        }
        #[cfg(unix)]
        if let (false, Some(child)) = (self.reaped_elsewhere, self.child_id) {
            if settled_by(child, by, &self.output_end) == ChildState::Running {
                return Fate::Running;
            }
            match child.look() {
                (_, Some(status)) => return Fate::Ended(status),
                (_, None) => self.reaped_elsewhere = true,
            }
        }
        if self.reaped_elsewhere {
            Fate::Lost
        } else {
            Fate::Running
        }
    }

    /// Whether the terminal has closed, by the signal
    /// [`ensure_deliverable`](Self::ensure_deliverable) describes: EOF, or
    /// where a reaped child is the terminal closing, that.
    fn terminal_closed(&mut self) -> bool {
        let mut state = self.shared.lock();
        // Where a reaped child is the terminal closing, a send asks too:
        // input long after the exit must not need a wait to be refused.
        self.exit_watch
            .tick(&mut self.child, &mut self.exit_status, &mut state);
        state.eof
    }

    /// Why a send of `len` bytes failed when the terminal closed while its
    /// write was still going.
    ///
    /// How much of it went is not said: what the terminal had taken in may
    /// never have been read, and is lost with it just the same.
    fn closed_mid_write(&mut self, len: usize) -> String {
        let bytes = if len == 1 { "byte" } else { "bytes" };
        format!(
            "{}; this write of {len} {bytes} had not finished, and nothing can read \
             the rest of it",
            self.fate()
        )
    }

    /// The timeout note's clause on a program that has ended, or nothing.
    ///
    /// A wait is over as soon as the terminal closes. Where it ran out of time
    /// all the same, something else can have the terminal open: a helper that
    /// the program started, which writes to it for as long as it likes. Or
    /// termlens is still at work on what the program wrote last, and the end
    /// of the terminal comes after that. So the helper is named only once all
    /// of it is on the screen, which has a moment to come in.
    fn ended_note(&mut self) -> String {
        if EXIT_CLOSES_THE_TERMINAL {
            return String::new();
        }
        let fate = match self.fate_by(Instant::now()) {
            Fate::Running => return String::new(),
            fate => fate,
        };
        let by = self.ends_by();
        let mut is_in = false;
        let closed = self.shared.wait_until(by, |state| {
            self.exit_watch.reaped(state, Instant::now());
            let left = || left_to_read(self.master.as_deref()?);
            is_in = self.exit_watch.output_was_in(state, left());
            state.eof.then_some(())
        });
        let open = match closed {
            Ok(()) => "",
            Err(Expired) if is_in => ", and something it started still has the terminal open",
            Err(Expired) => ", and not all of its output is on the screen yet",
        };
        format!(" — {fate}{open}")
    }

    /// The timeout note's clause on the input the application left unread,
    /// or nothing: nothing queued, or a platform where [`unread_input`]
    /// cannot count it. Taken with no lock held, since it opens a device.
    fn unread_note(&self) -> String {
        let unread = self
            .master
            .as_deref()
            .and_then(|master| unread_input(master));
        match unread {
            None | Some(0) => String::new(),
            Some(1) => " — note: the application left 1 byte of input unread".to_owned(),
            Some(n) if n >= UNREAD_COUNT_CAP => {
                format!(" — note: the application left at least {n} bytes of input unread")
            }
            Some(n) => format!(" — note: the application left {n} bytes of input unread"),
        }
    }

    /// Write to the child, bounded by the default deadline.
    ///
    /// Writes into a PTY block once the application stops reading its
    /// input, and there is no portable way to ask whether the next write
    /// would block: `POLLOUT` on a macOS master reports writable and
    /// then blocks anyway, and only Linux answers ([`PtyInput::room`]). So
    /// the write happens on the writer thread and this one waits for an
    /// acknowledgement with a deadline: the test gets a screen-carrying
    /// failure naming the real cause instead of the six-hour CI job
    /// `docs/DESIGN.md` §2 exists to prevent.
    fn write_within_deadline(&mut self, bytes: &[u8]) -> std::result::Result<(), String> {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let written = Arc::new(AtomicUsize::new(0));
        let request = WriteRequest {
            bytes: bytes.to_vec(),
            ack: Some(ack_tx),
            // Typed input, not a reply: it reports through `ack`.
            replies: 0,
            reply_bytes: 0,
            written: Some(Arc::clone(&written)),
        };
        // What was handed over before these bytes, for a send that gives up
        // to say how much is still ahead of them. Counted beside the queue
        // and not in it: replies queued in this very moment may be missing.
        let before = self
            .flow
            .queued
            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        // The queue is unbounded, so handing off cannot block and there is
        // no full-queue case to retry. The deadline that matters is the
        // acknowledgement below: it is the write itself that can stall, when
        // the application has stopped reading and the PTY buffer is full.
        if self.write_tx.send(request).is_err() {
            return Err("the terminal is closed".to_owned());
        }
        let mut waited = self.default_timeout.max(ACK_FLOOR);
        let mut deadline = deadline_after(waited);
        let mut floor_given = false;
        // Waited for in slices, with the terminal looked at between them. An
        // application that exits while the write is blocked leaves nothing to
        // end it: Linux does not wake a master write when the other side
        // closes, so a send waited out its whole deadline and then blamed an
        // application that was gone for not reading (#770).
        let outcome = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match ack_rx.recv_timeout(left.min(POLL_CAP)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                outcome => break outcome,
            }
            if self.terminal_closed() {
                // The write may have finished in the meantime: then the
                // bytes are out, as they would be had the ack come sooner.
                return match ack_rx.try_recv() {
                    Ok(Ok(())) => Ok(()),
                    _ => Err(self.closed_mid_write(bytes.len())),
                };
            }
            if Instant::now() >= deadline {
                // No write blocked means nothing stands between these bytes
                // and the application but the writer thread getting to run,
                // so it is given the floor once more before anything is
                // reported.
                if floor_given || self.flow.busy.load(Ordering::Relaxed) {
                    break Err(mpsc::RecvTimeoutError::Timeout);
                }
                floor_given = true;
                deadline = deadline.checked_add(ACK_FLOOR).unwrap_or(deadline);
                waited += ACK_FLOOR;
            }
        };
        let busy = || self.flow.busy.load(Ordering::Relaxed);
        // Read once: what a send that gives up says is what decided it.
        let written = written.load(Ordering::Relaxed);
        match outcome {
            Ok(Ok(())) => Ok(()),
            // The last of the bytes went out in this very moment.
            Err(mpsc::RecvTimeoutError::Timeout) if written > 0 && written == bytes.len() => Ok(()),
            // A write into a terminal whose other side has closed fails on
            // macOS (EIO) where Linux leaves it blocked. The reader is about
            // to read the EOF that close caused, and the send then says what
            // it says on Linux (#770); any other failure is reported as is.
            // The close is waited for as long as the send would have waited
            // anyway, and never less than the drain grace, which is what
            // the reaped child takes to count as the terminal closing where
            // there is no EOF.
            Ok(Err(e)) => {
                let grace = self.shared.lock().console.kind().grace();
                let closes = deadline.max(Instant::now() + grace);
                let closed = self.shared.wait_until(closes, |state| {
                    self.exit_watch
                        .tick(&mut self.child, &mut self.exit_status, state);
                    state.eof.then_some(())
                });
                if closed.is_ok() {
                    Err(self.closed_mid_write(bytes.len()))
                } else {
                    Err(e.to_string())
                }
            }
            // The write is not withdrawn: it is with the writer thread, and
            // the rest of it follows once the application reads again (#590).
            // A full buffer is claimed only while a write is seen held up,
            // this one or one ahead of it (#632), and not reading only when
            // nothing the application did lately let any input in: one still
            // taking bytes in is reading, if slowly.
            Err(mpsc::RecvTimeoutError::Timeout) if busy() => {
                let ahead = before.saturating_sub(self.flow.written.load(Ordering::Relaxed));
                let ahead = if written == 0 && ahead > 0 {
                    format!(", with {ahead} bytes of input queued ahead of them")
                } else {
                    String::new()
                };
                // Not from before the send, where its deadline is short.
                let lately = (waited / 4).max(LATELY.min(waited));
                Err(match self.flow.reading(lately) {
                    Some(ago) => still_going_in(written, bytes.len(), &ahead, waited, ago),
                    None => format!(
                        "the application is not reading its input, and the PTY buffer is \
                         full — a write into it was still blocked after {waited:?}{ahead}; \
                         what was not written stays queued and reaches the application if it \
                         reads again"
                    ),
                })
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Err(format!(
                "the bytes were not acknowledged within {waited:?}, and no write into \
                 the PTY was blocked; they stay queued and reach the application in order"
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("the terminal is closed".to_owned()),
        }
    }

    /// Block until `predicate` holds on the screen, and return that screen.
    ///
    /// The predicate is re-evaluated whenever new output arrives. Fails with
    /// [`Error::Timeout`] at the deadline (builder `timeout`), or
    /// [`Error::Eof`] as soon as the PTY closes with the predicate still
    /// false — both embed the screen for debugging.
    ///
    /// On a grid large enough that one evaluation costs 5 ms or more (the
    /// table under [`TerminalBuilder::size`]), the next is put off until as
    /// long again has passed, and then looks at the screen as it is by then,
    /// whether or not more output arrives: evaluating after every read held
    /// the lock the reader needs for every read, and a 1000x1000 paint took
    /// longer to wait through than the default timeout (#854).
    ///
    /// # Race-free waiting
    ///
    /// The guarantee is precise: every byte up to and including the ones
    /// that made the predicate true has been processed — and nothing more,
    /// except on such a large grid, where an evaluation put off also sees
    /// what was read while it waited.
    /// No byte marks where a repaint ends, so a predicate can fire on a
    /// half-painted screen, including half a row. Three rules (with the
    /// field stories behind them: `docs/DESIGN.md` §2):
    ///
    /// 1. **Assert on the screen that the wait returned.** A
    ///    [`Screen`] is one consistent instant; `wait_until(a)` followed by
    ///    `assert!(screen().b)` is a race between two instants. What the
    ///    program may paint a moment after `a` belongs into the predicate.
    /// 2. **Wait on the last thing your app paints** (the rightmost text
    ///    of the bottom row, the cursor's resting position) before
    ///    snapshotting a whole screen — not on a line drawn midway.
    /// 3. **Let the screen come to rest before you compare all of it**: a
    ///    snapshot asserts on cells no predicate named, so take it with
    ///    [`snapshot_after`](Self::snapshot_after) or
    ///    `assert_screen_snapshot!`, which wait for the predicate, then for
    ///    100 ms without a change, and use that screen. This is also what
    ///    keeps such a snapshot from being torn: a predicate here can become
    ///    true *inside* a repaint, and [`screen`](Self::screen) taken at that
    ///    moment is half-painted — including for an application that brackets
    ///    every repaint correctly. `snapshot_after` judges the picture a
    ///    terminal shows, which inside an open update is the one from before
    ///    it. It is all three rules as one call.
    ///
    /// An application that emits DEC 2026 synchronized updates needs no
    /// settling: [`wait_frame`](Self::wait_frame) sees only complete frames
    /// and hands back the one it matched. The predicate still has to say
    /// what you mean, since one that is also true of an earlier frame
    /// returns that frame (`docs/DESIGN.md` §2, the note on `wait_frame`
    /// under the rules).
    /// After a [`resize`](Self::resize), also see the stale-frame trap
    /// documented there.
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let s = t.wait_until(|s| s.contains("Status: main"))?;
    /// assert!(!s.contains("Loading"));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] / [`Error::Eof`], each carrying the screen.
    /// [`Error::Emulator`] if the emulation itself failed, in which case the
    /// grid stopped advancing and no predicate over it means anything.
    #[track_caller]
    pub fn wait_until(&mut self, predicate: impl FnMut(&Screen) -> bool) -> Result<Screen> {
        placed(
            self.wait_until_deadline(predicate, self.default_timeout),
            Location::caller(),
        )
    }

    /// [`wait_until`](Self::wait_until) with a per-call timeout — for the
    /// one known-slow moment (a first compile, a large fixture load) that
    /// shouldn't force every other wait in the suite to the slow value.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] / [`Error::Eof`], each carrying the screen.
    #[track_caller]
    pub fn wait_until_for(
        &mut self,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
    ) -> Result<Screen> {
        placed(
            self.wait_until_deadline(predicate, timeout),
            Location::caller(),
        )
    }

    fn wait_until_deadline(
        &mut self,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
    ) -> Result<Screen> {
        self.wait_screen_deadline(predicate, timeout, None, "wait_until")
    }

    /// [`wait_screen_deadline`](Self::wait_screen_deadline) for a wait
    /// that can say what it awaits better than "the screen predicate",
    /// such as a pattern: `what` is the timeout's `waiting_for`.
    #[cfg(feature = "regex")]
    fn wait_screen_described(
        &mut self,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
        what: String,
    ) -> Result<Screen> {
        self.wait_screen_inner(predicate, timeout, None, what)
    }

    /// `wait_until`'s wait, returning the screen the predicate held on.
    ///
    /// After a resize (`resized`), the predicate is asked only once the
    /// application has drawn on the grid since it
    /// ([`Resized::drawn_since`]): until then the grid holds the old frame
    /// at the new size, and the predicate may well hold on that (#788).
    fn wait_screen_deadline(
        &mut self,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
        resized: Option<Resized>,
        waiter: &str,
    ) -> Result<Screen> {
        let what = format!("{CONDITION_OF}{waiter}`");
        self.wait_screen_inner(predicate, timeout, resized, what)
    }

    fn wait_screen_inner(
        &mut self,
        mut predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
        resized: Option<Resized>,
        what: String,
    ) -> Result<Screen> {
        let what = match &resized {
            None => what,
            Some(Resized { cols, rows, .. }) => {
                format!("{what} on output read after the resize to {cols}x{rows}")
            }
        };
        let deadline = deadline_after(timeout);
        let mut seen_generation = None;
        // When the last evaluation ended, and what it cost (#854).
        let mut last: Option<(Instant, Duration)> = None;
        // Once the application has drawn since the resize, every screen is
        // asked, as `wait_until` asks them, even one that has since come
        // back to what the resize left: it was drawn.
        let mut drawn = resized.is_none();
        let outcome = self.shared.wait_paced(deadline, |state| {
            // Ahead of the generation check: a child that exited changes
            // nothing on the grid, and on Windows is the only EOF there is.
            self.exit_watch
                .tick(&mut self.child, &mut self.exit_status, state);
            // Spurious wake (poll-cap tick, unrelated notify): the state is
            // unchanged, so the predicate's verdict is too.
            if seen_generation == Some(state.generation) {
                return Check::Wait;
            }
            // An evaluation costly enough to starve the reader is spaced
            // by its own cost (#854); see `paced_until`.
            if let Some(by) = paced_until(last, Instant::now(), deadline) {
                return Check::WaitUntil(by);
            }
            seen_generation = Some(state.generation);
            let began = Instant::now();

            // Before the predicate: a frozen screen can still satisfy one,
            // and a match on a grid that stopped advancing is not an answer.
            if let Some(failure) = state.emulator_failure() {
                return Check::Done(Err(Stopped::Failed(failure)));
            }
            // A read counts once it has been processed, and the resize took
            // its counts under the lock that processes them, so no read falls
            // between the two; with nothing read since, nothing was drawn.
            if let Some(resized) = resized.as_ref().filter(|_| !drawn) {
                if state.reads > resized.reads {
                    let screen = state.snapshot();
                    drawn = resized.drawn_since(state, &screen);
                }
            }
            if drawn {
                let screen = state.snapshot();
                if predicate(&screen) {
                    return Check::Done(Ok(screen));
                }
            }
            if state.eof {
                return Check::Done(Err(Stopped::closed(state)));
            }
            last = Some((Instant::now(), began.elapsed()));
            Check::Wait
        });
        match outcome {
            Ok(Ok(screen)) => Ok(screen),
            Ok(Err(stopped)) => Err(self.stopped(stopped, &what)),
            Err(Expired) => {
                let screen = self.screen();
                let (note, undrawn, unheard) = {
                    let state = self.shared.lock();
                    // Asked again here: a read can have come in after the
                    // wait last looked.
                    let undrawn = resized.as_ref().filter(|_| !drawn).and_then(|resized| {
                        if state.reads == resized.reads {
                            Some(Undrawn::NothingRead)
                        } else if !resized.drawn_since(&state, &screen) {
                            Some(Undrawn::NothingDrawn)
                        } else {
                            None
                        }
                    });
                    // A wait of its own after `resize`: nothing read since is
                    // all it can tell, and all it says.
                    let unheard = self
                        .last_resize
                        .filter(|last| resized.is_none() && state.reads == last.reads);
                    (state.asked_note(), undrawn, unheard)
                };
                // Nothing at all since the resize, or nothing that drew, is a
                // different failure from a predicate that held on none of it,
                // and the one an application that ignores the resize
                // produces.
                let silent = match (undrawn, unheard) {
                    (Some(Undrawn::NothingRead), _) => format!(
                        " — no output has been read since the resize, so the application has \
                         not repainted; if it does not repaint when resized, wait with \
                         wait_until on the screen as it is; if it does, {RESIZED_TOO_EARLY}"
                    ),
                    (Some(Undrawn::NothingDrawn), _) => format!(
                        " — output has been read since the resize, but none of it drew \
                         anything (no printable character, and no cell changed), so the \
                         application has not repainted; if it does not repaint when \
                         resized, wait with wait_until on the screen as it is; if it does, \
                         {RESIZED_TOO_EARLY}"
                    ),
                    (None, Some(LastResize { cols, rows, .. })) => format!(
                        " — no output has been read since the resize to {cols}x{rows}, so the \
                         application has not repainted; if it does when resized, \
                         {RESIZED_TOO_EARLY}"
                    ),
                    (None, None) => String::new(),
                };
                Err(Error::Timeout {
                    waiting_for: format!(
                        "{what}{silent}{}{note}{}{}",
                        self.ended_note(),
                        self.unread_note(),
                        history_note(&screen)
                    ),
                    timeout,
                    screen,
                }
                .recorded())
            }
        }
    }

    /// Block until a **complete frame** satisfies `predicate`.
    ///
    /// For applications that bracket repaints in DEC 2026 synchronized
    /// updates (`BeginSynchronizedUpdate` / `EndSynchronizedUpdate` in
    /// crossterm), the predicate is evaluated only on screens exactly as
    /// they stood when an update ended — never on a torn, half-painted
    /// frame. This removes the torn-frame half of the discipline
    /// [`wait_until`](Self::wait_until) demands (waiting on the last-painted
    /// region), but not rule 1: keep everything you assert about one instant
    /// in a single predicate, or on the screen this returns (see
    /// `docs/DESIGN.md` §2).
    ///
    /// Returns the frame that matched. Assert on *that* `Screen` rather
    /// than calling [`screen`](Self::screen) afterwards: the live grid can
    /// already have moved on to a newer state, and the returned frame is
    /// the instant the predicate actually saw.
    ///
    /// # Each call observes a frame no earlier call did
    ///
    /// The terminal retains the last **8** completed frames, and each call
    /// scans — oldest first — only those *newer than the frame it last
    /// returned to you*. Two properties follow, and they are the ones that
    /// make this method worth using:
    ///
    /// - **A burst is observable step by step.** Several frames can
    ///   complete inside a single read; a progress counter ticking `1`,
    ///   `2`, `3` in one write is seen by three successive calls, in the
    ///   order the application drew them. Asking for `1` after `3` fails,
    ///   because `1` is behind the cursor — the sequence is enforced, not
    ///   merely available.
    /// - **A frame cannot satisfy two waits.** N successive calls observe
    ///   N distinct frames, so `wait_frame(x)` twice does not pass twice
    ///   on one repaint.
    ///
    /// A frame completed before the call but never yet returned *is* still
    /// matched, deliberately: a fast application cannot slip a frame past
    /// you between your last wait and this one. What is gone is the old
    /// behaviour where any of the last 8 frames matched forever — so
    /// `send(key)` followed by `wait_frame(|s| s.contains(OLD_STATE))` now
    /// times out instead of passing on the superseded frame.
    ///
    /// A [`resize`](Self::resize) that changes a dimension also advances the
    /// cursor: a frame drawn at the old size is not the repaint that answers
    /// the new one, and neither is the frame of an update open when the
    /// resize landed, begun at the old size and ended after it (#836). A resize to the size the grid already has is a true
    /// no-op — no `SIGWINCH`, no repaint — so it leaves the cursor where it
    /// was, and the frame the application last drew is still offered.
    ///
    /// A frame is one *completed* synchronized update: an
    /// `EndSynchronizedUpdate` that closes a Begin this terminal actually
    /// saw. An unmatched End publishes nothing — the `?2026l` inside the
    /// mode-reset string applications emit defensively at startup and on
    /// crash is not a repaint, and treating it as one would both invent a
    /// frame and hide the "never emitted a synchronized update" diagnosis
    /// below. A Begin/End pair that changed no cell *does* publish: the
    /// count is of repaints, not of changes.
    ///
    /// One honest limit follows from the retention bound: a burst longer
    /// than 8 frames drops its oldest, so frames beyond that are gone
    /// before any predicate can see them.
    ///
    /// # What the predicate is asked
    ///
    /// Within one call the predicate is asked **once about each frame**, in
    /// the order they were drawn, whether the frames arrive in one read or
    /// in several. It should therefore depend on the frame alone: a
    /// predicate that counts its questions counts frames. The next call asks
    /// again, and is offered the frames this one refused, as long as no call
    /// has returned a frame past them.
    ///
    /// The deadline is looked at between looks at the frames, not between
    /// the questions of one look, and a look asks about every frame there is
    /// that was not asked about yet. So the predicate can be asked about up
    /// to 8 frames after the deadline has passed, and a slow one makes the
    /// call overrun it by that many answers: it should be quick.
    /// [`wait_frame_for`](Self::wait_frame_for) with [`Duration::ZERO`] is
    /// one look, and finds a match in any of the frames that are there,
    /// the newest included.
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// let mut t = termlens::Terminal::builder()
    ///     .timeout(std::time::Duration::from_secs(10))
    ///     .args(["-c", r"printf '\033[?2026hFrame ready\033[?2026l'; read quit"])
    ///     .spawn("sh")?;
    /// let frame = t.wait_frame(|screen| screen.contains("Frame ready"))?;
    /// assert!(frame.contains("Frame ready"));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// A complete frame is not necessarily the frame that answers your
    /// input. The cursor sits at the last frame *returned*, so after
    /// `send(key)` a predicate that is also true of the pre-key screen gets
    /// the pre-key frame, if that one was never returned — the note on
    /// `wait_frame` under the three rules of `docs/DESIGN.md` §2. Name what
    /// the key changes:
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// let mut t = termlens::Terminal::builder()
    ///     .timeout(std::time::Duration::from_secs(10))
    ///     .args(["-c", r"printf '\033[?2026hcount 1\033[?2026l'; read k; printf '\033[?2026h count 2\033[?2026l'; read quit"])
    ///     .spawn("sh")?;
    /// t.wait_until(|s| s.contains("count 1"))?;
    /// t.send(termlens::Key::Enter)?;                         // the app will paint "count 2"
    /// let frame = t.wait_frame(|s| s.contains("count"))?;     // true of the pre-key frame too…
    /// assert!(!frame.contains("count 2"));                    // …and that is the one you get
    /// let frame = t.wait_frame(|s| s.contains("count 2"))?;   // what the key changed
    /// assert!(frame.contains("count 2"));
    /// # t.send(termlens::Key::Enter)?; t.wait_exit()?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// On Windows this needs Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support)):
    /// Windows' own ends an update before it sends what was drawn in it.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] at the deadline — with a pointed message when the
    /// application never emitted a single synchronized update, since
    /// `wait_frame` can then never succeed; use `wait_until` for such apps.
    /// An application that began an update and has not ended it, stalled on
    /// a read or on a query's reply, is named as that instead, as
    /// [`wait_idle`](Self::wait_idle) names it.
    /// [`Error::Eof`] as soon as the PTY closes with no matching frame.
    #[track_caller]
    pub fn wait_frame(&mut self, predicate: impl FnMut(&Screen) -> bool) -> Result<Screen> {
        placed(
            self.wait_frame_deadline(predicate, self.default_timeout),
            Location::caller(),
        )
    }

    /// [`wait_frame`](Self::wait_frame) with a per-call timeout, for the
    /// one known-slow repaint that shouldn't drag every other wait in the
    /// suite up to its deadline.
    ///
    /// # Errors
    ///
    /// Same as [`wait_frame`](Self::wait_frame).
    #[track_caller]
    pub fn wait_frame_for(
        &mut self,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
    ) -> Result<Screen> {
        placed(
            self.wait_frame_deadline(predicate, timeout),
            Location::caller(),
        )
    }

    /// The error of a wait for `what` that stopped before its deadline. Made
    /// with no lock held: what became of the program can take a moment to
    /// show.
    fn stopped(&mut self, stopped: Stopped, what: &str) -> Error {
        match stopped {
            Stopped::Failed(error) => error,
            Stopped::Closed { screen, query } => Error::Eof {
                waiting_for: format!("{what} — {}{query}{}", self.fate(), history_note(&screen)),
                screen,
            }
            .recorded(),
        }
    }

    fn wait_frame_deadline(
        &mut self,
        mut predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
    ) -> Result<Screen> {
        const WHAT: &str = "a complete frame matching the predicate";
        let deadline = deadline_after(timeout);
        // Advanced past the frame of an update that was open at the resize
        // which last moved the cursor, once the reader has marked it, and
        // only while no frame has been returned since that resize (#836).
        let mut cursor = self.frame_cursor;
        let after_resize = self.frame_cursor_resize.is_some();
        let mut seen_frame = None;
        // Frames past the cursor that left the ring before a wait could
        // offer them: a burst longer than FRAME_HISTORY drops its oldest
        // frames, and the timeout says so rather than reading as frames the
        // predicate rejected (#840). Counted across calls, since the ones an
        // earlier wait was offered did not go unseen (#953).
        let mut offered = self.frames_offered.max(cursor);
        let mut missed = self.frames_missed;
        // The newest frame the predicate has been asked about in this call.
        // The cursor cannot say: it moves only to a frame returned, and the
        // next call must see the frames this one refused. So each look
        // starts past it, or a frame that arrives apart from the ones
        // before it asks about them again (#990).
        let mut asked = cursor;
        let outcome = self.shared.wait_until(deadline, |state| {
            self.exit_watch
                .tick(&mut self.child, &mut self.exit_status, state);
            if let Some(failure) = state.emulator_failure() {
                return Some(Err(Stopped::Failed(failure)));
            }
            if after_resize && state.stale_frame == Some(cursor + 1) {
                cursor += 1;
                offered = offered.max(cursor);
            }
            if state.frames_seen > cursor && seen_frame != Some(state.frames_seen) {
                seen_frame = Some(state.frames_seen);
                if let Some((oldest, _)) = state.frames.iter().find(|(index, _)| *index > offered) {
                    missed += oldest - offered - 1;
                }
                // Oldest unobserved frame first: several frames can
                // complete inside one read, and a test asserting on a
                // sequence must see them in the order the application drew
                // them. Frames at or behind the cursor were already handed
                // to an earlier wait and are not offered twice.
                let matched = state.frames.iter().find(|(index, frame)| {
                    if *index <= cursor.max(asked) {
                        return false;
                    }
                    asked = *index;
                    predicate(frame)
                });
                offered = offered.max(matched.map_or(state.frames_seen, |(index, _)| *index));
                if let Some((index, frame)) = matched {
                    let found = Ok((*index, frame.clone()));
                    // A frame is not a snapshot a wait takes, so the live
                    // screen is taken too: it is at least as new as the
                    // frame, and an emulator panic after this wait then
                    // freezes it rather than an older one (#775).
                    state.snapshot();
                    return Some(found);
                }
            }
            if state.eof {
                return Some(Err(Stopped::closed(state)));
            }
            None
        });
        // Kept across calls: the stale frame stays behind the cursor.
        self.frame_cursor = cursor;
        self.frames_offered = offered;
        self.frames_missed = missed;
        match outcome {
            Ok(Ok((index, frame))) => {
                self.frame_cursor = index;
                self.frame_cursor_resize = None;
                self.frames_missed = 0;
                self.last_frame = Some(frame.clone());
                Ok(frame)
            }
            Ok(Err(stopped)) => Err(self.stopped(stopped, WHAT)),
            Err(Expired) => {
                // The live screen, like every other wait: the error's
                // header says "screen at timeout" and a CI log is often
                // the only evidence there is. The last completed frame
                // can be arbitrarily old — it is named in `waiting_for`
                // instead, where it reads as a count rather than a
                // picture that claims to be current — and what changed
                // between that frame and the live grid is shown as a diff,
                // which is the question a stuck wait actually asks.
                let (frames, screen, query, open, open_at_resize) = {
                    let mut guard = self.shared.lock();
                    let screen = guard.snapshot();
                    let open = guard.in_open_update();
                    let open_at_resize = after_resize && guard.open_at_resize.is_some();
                    (
                        guard.frames_seen,
                        screen,
                        guard.asked_note(),
                        open,
                        open_at_resize,
                    )
                };
                let missed_note = match missed {
                    0 => String::new(),
                    1 => format!(
                        "; 1 of them left the ring before a wait could see it, since only \
                         the newest {FRAME_HISTORY} are kept"
                    ),
                    n => format!(
                        "; {n} of them left the ring before a wait could see them, since \
                         only the newest {FRAME_HISTORY} are kept"
                    ),
                };
                let note = format!(
                    "{}{query}{}{}",
                    self.ended_note(),
                    self.unread_note(),
                    history_note(&screen)
                );
                let open_note = if open {
                    "; the next one is open, begun and not yet ended"
                } else {
                    ""
                };
                // What put the cursor where it is: the resize that moved it
                // last, or else a frame an earlier wait returned. The message
                // names that one, since the other never happened (#705).
                let resized = self.frame_cursor_resize;
                // What the application has not repainted since, for the
                // messages that name an update left open.
                let since = match resized {
                    Some((cols, rows)) => format!("the resize to {cols}x{rows}"),
                    None => "the frame this terminal last returned".to_owned(),
                };
                let waiting_for = if let (true, Some((cols, rows))) = (open_at_resize, resized) {
                    // Begun at the old size, so not "since the resize": its
                    // frame will not be offered, and the repaint for the new
                    // size is a later one (#836).
                    format!(
                        "{WHAT} — the DEC 2026 synchronized update the application began \
                         before the resize to {cols}x{rows} has not ended (Begin with no \
                         End), and its frame, begun at the old size, will not be offered; \
                         the screen below is a half-painted frame ({} in total){note}",
                        frames_phrase(frames)
                    )
                } else if open && frames == 0 {
                    // It did emit one, and stalled inside it: on a read, or
                    // on a query's reply, which the note then names.
                    // "Never emitted" and the advice to use wait_until sent
                    // the reader away from the cause, while wait_idle on the
                    // same terminal named it (#837).
                    format!(
                        "a complete frame — the application began a DEC 2026 synchronized \
                         update and has not ended it (Begin with no End), so no frame has \
                         completed and the screen below is a half-painted one{note}"
                    )
                } else if open && frames == cursor {
                    format!(
                        "{WHAT} — since {since}, the application began a DEC 2026 \
                         synchronized update and has not ended it (Begin with no End), so \
                         the screen below is a half-painted frame ({} in total){note}",
                        frames_phrase(frames)
                    )
                } else if frames > 0 && frames == cursor {
                    // Every frame the application drew is behind the cursor,
                    // handed to an earlier wait or drawn before a resize, so
                    // it has not repainted since. Naming that is the
                    // difference between "your predicate is wrong" and "the
                    // app never redrew".
                    match resized {
                        Some((cols, rows)) => format!(
                            "{WHAT} — the application has not completed a repaint since the \
                             resize to {cols}x{rows} ({} in total), and a frame begun at \
                             the old size is not offered. If it does not repaint when \
                             resized, assert on the screen with wait_until instead; if it \
                             does, {RESIZED_TOO_EARLY}{note}",
                            frames_phrase(frames)
                        ),
                        None => format!(
                            "{WHAT} — the application has not completed a repaint since the \
                             frame this terminal last returned ({} in total). If it does not \
                             repaint in response to this input, assert on the screen with \
                             wait_until instead{note}",
                            frames_phrase(frames)
                        ),
                    }
                } else if frames == 0 {
                    // An application blocked on an unanswered probe never
                    // reaches its first repaint, so this is exactly where
                    // the query note earns its place: without it the
                    // message blames the app for not emitting frames.
                    format!(
                        "a complete frame — but the application never emitted a \
                         DEC 2026 synchronized update. wait_frame needs repaints \
                         bracketed in BeginSynchronizedUpdate/EndSynchronizedUpdate; \
                         for other apps use wait_until (docs/DESIGN.md §2){note}"
                    )
                } else if cursor == 0 {
                    format!(
                        "{WHAT} ({} observed{missed_note}{open_note}){note}",
                        frames_phrase(frames)
                    )
                } else if let Some((cols, rows)) = resized {
                    format!(
                        "{WHAT} ({} since the resize to {cols}x{rows}, {frames} in total\
                         {missed_note}{open_note}){note}",
                        frames_phrase(frames - cursor)
                    )
                } else {
                    format!(
                        "{WHAT} ({} since the last one returned, {frames} in total\
                         {missed_note}{open_note}){note}",
                        frames_phrase(frames - cursor)
                    )
                };
                let waiting_for = match &self.last_frame {
                    Some(last) if !last.diff(&screen).is_empty() => format!(
                        "{waiting_for}\n--- last returned frame → live screen ---\n{}",
                        last.diff(&screen)
                    ),
                    _ => waiting_for,
                };
                Err(Error::Timeout {
                    waiting_for,
                    timeout,
                    screen,
                }
                .recorded())
            }
        }
    }

    /// Block until the terminal has been quiet — no bytes for `quiet`, the
    /// stream not ending mid-escape-sequence, and **no synchronized update
    /// left open** — and return the screen as it then is. EOF counts as idle
    /// (nothing more can arrive).
    ///
    /// That last condition is a guarantee, not an implementation detail: an
    /// application that has begun a DEC 2026 repaint and not finished it is
    /// mid-update in exactly the sense a half-received escape sequence is,
    /// so it is not idle. This is what makes the "settle before
    /// whole-screen snapshots" rule work: the screen that `wait_idle`
    /// returns cannot be a torn frame. An
    /// application that opens an update and never closes it therefore times
    /// out here, and the error says so. So does one whose output goes silent
    /// inside an escape sequence or a UTF-8 character it never finishes,
    /// and the error names that too, with the sequence's first bytes.
    ///
    /// # What the quiet time counts from
    ///
    /// The last output or the last input, whichever came later. An input is
    /// a key, a text, a paste, the mouse, the focus, a signal or a resize, so
    /// the screen from before a key is not taken for the answer to it. Quiet
    /// from before the call counts: on a terminal left alone for longer than
    /// `quiet`, the wait returns at once.
    ///
    /// And it does not begin before the program has drawn something that can
    /// be seen: a character, a colour, an image, or the cursor moved from the
    /// top left. Blanks, a clear and a hidden cursor are nothing.
    /// So a program that is slow to start is waited for, and not taken for
    /// one with a blank screen. One that has ended without drawing is not
    /// waited for.
    ///
    /// # A heuristic
    ///
    /// "No output for N ms" is evidence, not proof, that the application
    /// finished rendering. One that needs longer than `quiet` to answer a
    /// key still gives the screen from before it. Prefer
    /// [`wait_until`](Self::wait_until) on visible content where possible,
    /// or [`wait_frame`](Self::wait_frame) where the application emits
    /// DEC 2026 synchronized updates. `docs/DESIGN.md` §2 discusses the
    /// trade-off.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when the overall deadline (builder `timeout`)
    /// expires first — e.g. when `quiet` exceeds the timeout, the child
    /// keeps chattering, or it has drawn nothing since it was started, which
    /// the message says.
    #[track_caller]
    pub fn wait_idle(&mut self, quiet: Duration) -> Result<Screen> {
        placed(
            self.wait_idle_deadline(quiet, self.default_timeout),
            Location::caller(),
        )
    }

    /// [`wait_idle`](Self::wait_idle) with a per-call timeout.
    ///
    /// Both arguments are durations and the order matters: `quiet` is the
    /// silence being waited *for*, `timeout` is how long to wait for it.
    /// `quiet` must be the smaller of the two, or the wait can only ever
    /// time out.
    ///
    /// ```no_run
    /// # use std::time::Duration;
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// // 100ms of silence, waited for up to 30s.
    /// t.wait_idle_for(Duration::from_millis(100), Duration::from_secs(30))?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// Same as [`wait_idle`](Self::wait_idle), against `timeout`.
    #[track_caller]
    pub fn wait_idle_for(&mut self, quiet: Duration, timeout: Duration) -> Result<Screen> {
        placed(self.wait_idle_deadline(quiet, timeout), Location::caller())
    }

    fn wait_idle_deadline(&mut self, quiet: Duration, timeout: Duration) -> Result<Screen> {
        let deadline = deadline_after(timeout);
        let mut guard = self.shared.lock();
        let frames_before = guard.frames_seen;
        loop {
            self.exit_watch
                .tick(&mut self.child, &mut self.exit_status, &mut guard);
            // Ahead of the EOF shortcut: a stream that stopped because the
            // emulator died is not a stream that went quiet.
            if let Some(failure) = guard.emulator_failure() {
                return Err(failure);
            }
            if guard.eof {
                return Ok(guard.snapshot());
            }
            let elapsed = self.quiet_since(guard.last_activity).elapsed();
            // Bytes the reader holds, kept out while this wait or anything
            // else held the lock, arrived: not silence (#893). Asked last,
            // whether anything was drawn can take a look at the whole grid.
            if elapsed >= quiet
                && !self.shared.input_held()
                && !guard.emu.mid_sequence()
                && !guard.utf8_pending
                && !guard.emu.in_sync_update()
                && (guard.has_drawn() || self.program_ended())
            {
                return Ok(guard.snapshot());
            }

            let now = Instant::now();
            if now >= deadline {
                // A terminal that is *silent* but mid-frame would otherwise
                // time out "waiting for 100ms of output silence", which
                // reads as nonsense to someone looking at a quiet terminal.
                // Name the real state: the application is inside a repaint
                // it never finished, or the output went silent inside a
                // sequence or a character it never finished (#772).
                let stuck_mid_frame = guard.stuck_in_update(quiet, frames_before);
                let unfinished = if elapsed >= quiet {
                    guard.unfinished()
                } else {
                    None
                };
                let undrawn = !guard.has_drawn();
                let screen = guard.snapshot();
                let query = guard.asked_note();
                drop(guard);
                let note = format!("{}{query}{}", self.ended_note(), self.unread_note());
                let waiting_for = if stuck_mid_frame {
                    format!(
                        "{quiet:?} of output silence — the application is inside an \
                         unfinished DEC 2026 synchronized update (Begin with no End), so \
                         the screen below is a half-painted frame{note}"
                    )
                } else if let Some(unfinished) = unfinished {
                    format!(
                        "{quiet:?} of output silence — the output has been silent that \
                         long, but it stopped inside {unfinished}, and the terminal is \
                         still waiting for the rest of it{note}"
                    )
                } else if undrawn {
                    format!("{quiet:?} of output silence — {NOTHING_DRAWN}{note}")
                } else {
                    format!("{quiet:?} of output silence{note}")
                };
                return Err(Error::Timeout {
                    waiting_for,
                    timeout,
                    screen,
                }
                .recorded());
            }
            // Sleep until the quiet period could complete, the deadline
            // hits, or new bytes arrive (notification) — whichever first.
            // When we're only waiting out a mid-sequence stall, poll-cap.
            let sleep = if elapsed < quiet {
                quiet - elapsed
            } else {
                POLL_CAP
            }
            .min(QUIET_SLEEP)
            .min(deadline - now)
            .max(Duration::from_millis(1));
            guard = self.shared.wait_timeout(guard, sleep);
        }
    }

    /// How long the picture must hold still for
    /// [`snapshot_after`](Self::snapshot_after) — the settle the suite's
    /// own whole-screen snapshots use, and long enough that a repaint split
    /// across two PTY reads on a loaded machine still reads as one.
    const SETTLE: Duration = Duration::from_millis(100);

    /// Wait for `predicate`, then for the picture to hold still, and return
    /// that screen — the three rules for race-free waits as one call.
    ///
    /// [`wait_until`](Self::wait_until) guarantees only that the bytes
    /// which made the predicate true have been processed, and nothing
    /// marks where a repaint ends, so a whole-screen snapshot taken right
    /// after it can be torn: half a row painted, the rest still crossing
    /// the PTY (`docs/DESIGN.md` §2). This waits for the predicate, then
    /// for the grid to stay unchanged for 100ms
    /// ([`wait_stable`](Self::wait_stable) with a fixed window), and hands
    /// back the screen that held still:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// let screen = t.snapshot_after(|s| s.contains("Ready"))?;
    /// insta::assert_snapshot!(screen);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Assert on the returned `Screen` rather than on a later
    /// [`screen`](Self::screen): the live grid may already have moved on,
    /// and the returned one is the instant that was seen to hold still.
    /// The 100ms count from the last change or the last input, whichever
    /// came later, and not before the program has drawn something
    /// ([`wait_stable`](Self::wait_stable) says more). So with a predicate
    /// that the screen from before a key satisfies too, the answer to the
    /// key is still waited for, if it comes within that time.
    ///
    /// The settle is a heuristic — stillness is evidence a render
    /// finished, not proof — so an application that emits DEC 2026
    /// synchronized updates should prefer [`wait_frame`](Self::wait_frame),
    /// whose frames are complete by construction; and an application that
    /// keeps painting *different* content times out here saying so, even
    /// when its pictures come round again between two snapshots
    /// ([`wait_stable`](Self::wait_stable) says what is still not seen).
    ///
    /// Both halves run under the deadline (builder `timeout`), each on its
    /// own, so a predicate that takes most of it does not starve the
    /// settle.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] / [`Error::Eof`] from the predicate wait, each
    /// carrying the screen. [`Error::Timeout`] from the settle when the
    /// picture keeps changing, or the application is inside an unfinished
    /// synchronized update — the message says which. [`Error::Emulator`]
    /// if the emulation itself failed.
    #[track_caller]
    pub fn snapshot_after(&mut self, predicate: impl FnMut(&Screen) -> bool) -> Result<Screen> {
        placed(
            self.snapshot_after_deadline(predicate, self.default_timeout),
            Location::caller(),
        )
    }

    /// [`snapshot_after`](Self::snapshot_after) with a per-call deadline,
    /// applied to each half.
    ///
    /// # Errors
    ///
    /// Same as [`snapshot_after`](Self::snapshot_after), against `timeout`.
    #[track_caller]
    pub fn snapshot_after_for(
        &mut self,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
    ) -> Result<Screen> {
        placed(
            self.snapshot_after_deadline(predicate, timeout),
            Location::caller(),
        )
    }

    fn snapshot_after_deadline(
        &mut self,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
    ) -> Result<Screen> {
        self.wait_screen_deadline(predicate, timeout, None, "snapshot_after")?;
        self.wait_stable_deadline(Self::SETTLE, timeout)
    }

    /// Block until the picture on display has held still — no cell, cursor
    /// or size change for `quiet` — with the stream not ending
    /// mid-escape-sequence, and return the screen that held still. EOF
    /// counts as still (nothing more can arrive).
    ///
    /// While a DEC 2026 synchronized update is open a terminal goes on
    /// showing the screen from before it, so that is the picture this
    /// judges then, and returns (#918): an application that repaints without
    /// a pause is inside one at almost any moment. It has to be seen to go
    /// on ending them, though: the wait is over inside one only if another
    /// has ended after the picture had held still for `quiet`. An update
    /// begun before that and **never ended** is waited for until the
    /// deadline.
    ///
    /// The difference from [`wait_idle`](Self::wait_idle) is what resets
    /// the clock: bytes there, *changes* here. An application that rings
    /// the bell, rewrites a cell with the glyph already in it, or answers
    /// a query produces output that changes nothing, and `wait_idle` never
    /// sees silence through it; this does not care, because the grid is
    /// what a snapshot asserts on. The screen returned is the newest
    /// observation of that picture, so its counters ([`Screen::bells`],
    /// [`Screen::repaints`]) are current.
    ///
    /// # What the quiet time counts from
    ///
    /// The last change or the last input, whichever came later. An input is
    /// a key, a text, a paste, the mouse, the focus, a signal or a resize, so
    /// the screen from before a key is not taken for the answer to it. Quiet
    /// from before the call counts: on a screen that has held still for
    /// longer than `quiet`, the wait returns at once.
    ///
    /// And it does not begin before the program has drawn something that can
    /// be seen: a character, a colour, an image, or the cursor moved from the
    /// top left. Blanks, a clear and a hidden cursor are nothing.
    /// So a program that is slow to start is waited for, and not taken for
    /// one with a blank screen. One that has ended without drawing is not
    /// waited for.
    ///
    /// # A heuristic
    ///
    /// The same honest caveat as `wait_idle`: a picture that stopped
    /// changing is evidence the application finished rendering, not proof.
    /// One that needs longer than `quiet` to answer a key still gives the
    /// screen from before it.
    /// Prefer [`wait_until`](Self::wait_until) on visible content where
    /// possible, [`wait_frame`](Self::wait_frame) where the application
    /// emits DEC 2026 synchronized updates, and
    /// [`snapshot_after`](Self::snapshot_after) for the common case of a
    /// predicate followed by a whole-screen snapshot.
    ///
    /// A snapshot holds the lock the reader needs for every read, so output
    /// can wait unread while one is taken: the bytes the reader holds when
    /// the picture is found still are waited for, and the picture counts as
    /// still only if they leave it as it was (#893). On a grid
    /// large enough that one snapshot costs 5 ms or more (the table under
    /// [`TerminalBuilder::size`]), the next is put off until as long again
    /// has passed, as [`wait_until`](Self::wait_until) puts off its
    /// evaluations, so a paint of the whole grid can be waited through
    /// (#854).
    ///
    /// Between two snapshots the reader watches the picture too, comparing
    /// what is on display with what the last snapshot showed whenever more
    /// output comes. Another picture is a change if the application left it
    /// there, pausing for 2 ms, or for 25 with Windows' own console, or for a
    /// reply, even when the next snapshot finds the first again: two pictures
    /// in turn, or a spinner whose cycle has come round, are not still
    /// (#899). Another in the middle of its output may be the first part of a
    /// repaint of the same one, so an unchanging screen repainted on a timer
    /// settles however many reads a repaint takes, once pauses with the
    /// picture there make up seven tenths of the time (#909). What is still
    /// not seen, such as a change made and undone within one read, is in
    /// `docs/LIMITATIONS.md`.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when the deadline (builder `timeout`) expires
    /// first — the picture kept changing, `quiet` exceeds the timeout, or,
    /// as the message then says, the program has drawn nothing since it was
    /// started, or the application is inside an unfinished synchronized
    /// update, escape sequence or UTF-8 character.
    /// [`Error::Emulator`] if the emulation failed.
    #[track_caller]
    pub fn wait_stable(&mut self, quiet: Duration) -> Result<Screen> {
        placed(
            self.wait_stable_deadline(quiet, self.default_timeout),
            Location::caller(),
        )
    }

    /// [`wait_stable`](Self::wait_stable) with a per-call timeout. As with
    /// [`wait_idle_for`](Self::wait_idle_for), `quiet` is the stillness
    /// waited *for* and `timeout` how long to wait for it, so `quiet` must
    /// be the smaller of the two.
    ///
    /// # Errors
    ///
    /// Same as [`wait_stable`](Self::wait_stable), against `timeout`.
    #[track_caller]
    pub fn wait_stable_for(&mut self, quiet: Duration, timeout: Duration) -> Result<Screen> {
        placed(
            self.wait_stable_deadline(quiet, timeout),
            Location::caller(),
        )
    }

    /// How long before its deadline, at least, a stillness wait takes its
    /// last look whether or not the application has paused.
    const LAST_LOOK: Duration = Duration::from_millis(10);

    fn wait_stable_deadline(&mut self, quiet: Duration, timeout: Duration) -> Result<Screen> {
        let deadline = deadline_after(timeout);
        // Ahead of the lock guard, so that on an unwind it is dropped after
        // the guard and can take the lock itself.
        let mut watch = WatchEnd {
            shared: Arc::clone(&self.shared),
            ended: false,
        };
        let mut guard = self.shared.lock();
        guard.begin_watch();
        let frames_before = guard.frames_seen;
        // The picture the last look found on display, and since when it has
        // been there. Bytes are the only thing that can change it, so the
        // last byte's arrival bounds the last change: stillness before the
        // call counts, exactly as silence before a `wait_idle` does.
        let mut looked: Option<(Screen, Instant)> = None;
        // The generation of the state it was found in.
        let mut seen_generation = guard.generation;
        // When the last look ended and what it cost, so that a costly one
        // puts the next off as `wait_until` puts off its evaluations (#854).
        let mut taken: Option<(Instant, Duration)> = None;
        // Since when one has waited for a pause, after another picture.
        let mut moved_since: Option<Instant> = None;
        // The bytes the reader held when the picture was found still (#893),
        // owed until applied: see `Owed`. Another seen in passing since then
        // changes nothing about that: an unchanging screen repainted in
        // pieces shows one every time.
        let mut owed = Owed::default();
        // Inside an update, the frames completed when the picture was first
        // found still for long enough, and when another had last been seen in
        // passing by then.
        let mut repainted = None;
        loop {
            self.exit_watch
                .tick(&mut self.child, &mut self.exit_status, &mut guard);
            // Ahead of the EOF shortcut: a grid that stopped changing
            // because the emulator died has not settled.
            if let Some(failure) = guard.emulator_failure() {
                watch.end(&mut guard);
                return Err(failure);
            }
            // Nothing more can arrive.
            if guard.eof {
                let screen = guard.snapshot();
                watch.end(&mut guard);
                return Ok(screen);
            }
            let now = Instant::now();
            // The pause there is now, if there is one: output the reader
            // holds has ended it.
            let silence = guard.silence.filter(|_| !self.shared.input_held());
            let pause = silence
                .filter(|silence| now >= silence.pause_from())
                .map(|silence| silence.since);
            // How long until the picture has held still for `quiet`, if
            // nothing more comes. `None` with none found yet, or once the
            // reader has seen another at a pause.
            let settles_in = |state: &EmuState, looked: &Option<(Screen, Instant)>| {
                let held = now.saturating_duration_since(looked.as_ref()?.1);
                let watch = state.watch.as_ref().filter(|watch| !watch.moved)?;
                Some(match quiet.saturating_sub(held) {
                    Duration::ZERO => watch.settles_in(quiet, now, pause),
                    left => left,
                })
            };
            let left = settles_in(&guard, &looked);
            // A look is due while there is none to go by; when this picture
            // may be gone for good; and once it has held still, for the
            // counters the screen handed back carries, and to be sure.
            let lost = guard
                .watch
                .as_ref()
                .is_some_and(|watch| watch.lost(quiet, now) && pause.is_none());
            let due = lost
                || left.is_none_or(|left| left.is_zero() && guard.generation != seen_generation);
            // It is put off while the last was costly. After another
            // picture it also waits for the application to pause, as in the
            // middle of its output there may be none it leaves on display:
            // for `quiet` at most, in case it never does, and not past the
            // last moment to look before the deadline.
            let paced = due.then(|| paced_until(taken, now, deadline)).flatten();
            let cost = taken.map_or(Duration::ZERO, |(_, cost)| cost);
            let last_look = deadline.checked_sub(cost.max(Self::LAST_LOOK));
            let until_a_pause = (due && guard.moved() && pause.is_none())
                .then(|| moved_since.get_or_insert(now).checked_add(quiet))
                .flatten()
                .min(last_look)
                .filter(|&by| now < by);
            let mut unwatched = false;
            if due && paced.is_none() && until_a_pause.is_none() {
                // Nothing is known to be on display inside an update begun
                // before this wait, until it ends.
                if let Some(shown) = guard.on_display() {
                    let same = !guard.moved()
                        && looked
                            .as_ref()
                            .is_some_and(|(last, _)| shown.same_picture(last));
                    if same {
                        guard.found(false);
                        looked = looked.map(|(_, since)| (shown, since));
                        seen_generation = guard.generation;
                    } else if left == Some(Duration::ZERO) && pause.is_none() {
                        // In the middle of the output, where the reader had
                        // yet to see it.
                        if let Some(watch) = &mut guard.watch {
                            watch.compared(true, None, now);
                        }
                    } else {
                        guard.found(true);
                        owed.clear();
                        repainted = None;
                        moved_since = None;
                        looked = Some((shown, self.quiet_since(guard.last_activity)));
                        seen_generation = guard.generation;
                        unwatched = true;
                    }
                }
                taken = Some((Instant::now(), now.elapsed()));
            }
            let left = settles_in(&guard, &looked);
            // While this wait holds the lock nothing can be applied, so
            // time can pass with the picture unchanged and bytes waiting: a
            // snapshot of a large grid outlasted `quiet`, and that alone
            // read as stillness (#893). Bytes the reader held when the
            // picture was found still are output that may change it, so it
            // has settled only once they are applied and leave it as it
            // was. Bytes taken in since came after the stillness found, and
            // are not waited for: output that never pauses always has some
            // held, and output that changes no cell, a bell rung in a loop,
            // must still settle.
            //
            // Outside an update the stream must not have ended inside a
            // sequence or a character. Inside one it may: what the update
            // has drawn is not on display. There the application must be
            // seen to go on ending its updates, a frame completed since the
            // picture was first found still for long enough: one it begins
            // and never ends looks exactly like the next of them until no
            // frame follows (#899). With another picture seen since then, if
            // only in passing, that frame may have been the one to show it,
            // and it says nothing of an update begun behind it. Both the
            // frames and the bytes held are noted at once, so that the next
            // look can settle on both.
            let still = left == Some(Duration::ZERO) && guard.generation == seen_generation;
            let settled = still
                && (guard.has_drawn() || self.program_ended())
                && if guard.in_open_update() {
                    let frames = guard.frames_seen;
                    let strayed = guard.watch.as_ref().and_then(|watch| watch.strayed);
                    if repainted.is_none_or(|(_, seen)| seen != strayed) {
                        repainted = Some((frames, strayed));
                    }
                    let went_on = repainted.is_some_and(|(noted, _)| frames > noted);
                    self.shared.input_settled(&mut owed) && went_on
                } else {
                    !guard.emu.mid_sequence()
                        && !guard.utf8_pending
                        && self.shared.input_settled(&mut owed)
                };
            if let (true, Some((screen, _))) = (settled, &looked) {
                let screen = screen.clone();
                guard.show(&screen);
                watch.end(&mut guard);
                return Ok(screen);
            }

            let now = Instant::now();
            if now >= deadline {
                let stuck_mid_frame = guard.stuck_in_update(quiet, frames_before);
                // Still, and still not settled: the stream ended inside a
                // sequence or a character it never finished (#772).
                let unfinished = if still && !guard.in_open_update() {
                    guard.unfinished()
                } else {
                    None
                };
                let undrawn = !guard.has_drawn();
                // The half-painted frame only where the message says so.
                let shown = guard.on_display().filter(|_| !stuck_mid_frame);
                let screen = shown.unwrap_or_else(|| guard.snapshot());
                let query = guard.asked_note();
                watch.end(&mut guard);
                drop(guard);
                let note = format!(
                    "{}{query}{}{}",
                    self.ended_note(),
                    self.unread_note(),
                    history_note(&screen)
                );
                let waiting_for = if stuck_mid_frame {
                    format!(
                        "the screen to hold still for {quiet:?} — the application is inside \
                         an unfinished DEC 2026 synchronized update (Begin with no End), so \
                         the screen below is a half-painted frame{note}"
                    )
                } else if let Some(unfinished) = unfinished {
                    format!(
                        "the screen to hold still for {quiet:?} — it has held still that \
                         long, but the output is inside {unfinished}, and the terminal is \
                         still waiting for the rest of it{note}"
                    )
                } else if undrawn {
                    format!("the screen to hold still for {quiet:?} — {NOTHING_DRAWN}{note}")
                } else {
                    format!("the screen to hold still for {quiet:?}{note}")
                };
                return Err(Error::Timeout {
                    waiting_for,
                    timeout,
                    screen,
                }
                .recorded());
            }
            if let (true, Some((screen, _))) = (unwatched, &looked) {
                guard.watch_from_here(screen);
            }
            // Sleep until a look that was put off may be taken, the
            // stillness could complete, the deadline hits, or new bytes
            // arrive — whichever first; poll-cap while only a mid-sequence
            // stall is being waited out.
            let until = |at: Instant| at.saturating_duration_since(now);
            let at_least = Duration::from_millis(1);
            guard = if let Some(by) = paced {
                let sleep = until(by).min(POLL_CAP).min(until(deadline));
                self.shared.sleep(guard, sleep.max(at_least))
            } else {
                // A silence that becomes a pause is waited for to look, and
                // once the picture has been there for `quiet`.
                let held = looked
                    .as_ref()
                    .is_some_and(|(_, since)| now.saturating_duration_since(*since) >= quiet);
                let a_pause = silence
                    .filter(|_| held || until_a_pause.is_some())
                    .map(|silence| until(silence.pause_from()));
                let sleep = [until_a_pause.map(until), left, a_pause]
                    .into_iter()
                    .flatten()
                    .filter(|sleep| !sleep.is_zero())
                    .min()
                    .unwrap_or(POLL_CAP)
                    .min(QUIET_SLEEP)
                    .min(until(deadline));
                self.shared.wait_timeout(guard, sleep.max(at_least))
            };
        }
    }

    /// The child's OS process id, when the platform reports one.
    ///
    /// Useful for out-of-band inspection (`/proc`, `ps`, `lsof`). The pid
    /// belongs to the child until it has been reaped
    /// ([`wait_exit`](Self::wait_exit) or `Drop`) — after that the OS may
    /// reuse it, so don't deliver signals to a stored pid yourself;
    /// `Terminal::signal` has that guard built in.
    #[must_use]
    pub fn pid(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// Deliver `signal` to the child process (`kill(2)`) — the tool for
    /// graceful-shutdown paths: send `SIGTERM`, then assert the app saves
    /// its state and exits cleanly. Unix only.
    ///
    /// ```
    /// # use termlens::Signal;
    /// # fn main() -> termlens::Result<()> {
    /// let mut t = termlens::Terminal::builder()
    ///     .timeout(std::time::Duration::from_secs(10))
    ///     .args(["-c", "trap 'echo bye; exit 0' TERM; echo up; while :; do sleep 0.05; done"])
    ///     .spawn("sh")?;
    /// t.wait_until(|s| s.contains("up"))?;
    /// t.signal(Signal::Term)?;
    /// t.wait_until(|s| s.contains("bye"))?;
    /// assert!(t.wait_exit()?.success());
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Input`] when the child has already exited, or reports no
    /// pid; [`Error::Io`] when `kill(2)` itself fails, as it does for a
    /// program of another user, such as one that `sudo` started. A signal
    /// does nothing to a child that has exited, and reported as delivered
    /// it let a test of a clean shutdown pass for a program that had quit
    /// by itself before (#925). Once the child is reaped, its pid may be
    /// another process's too.
    #[cfg(unix)]
    #[track_caller]
    pub fn signal(&mut self, signal: Signal) -> Result<()> {
        // Looked at, and not reaped: its status is `wait_exit`'s to report,
        // and its zombie holds its group's id for `Drop`.
        let fate = self.fate_by(Instant::now());
        let why = match fate {
            Fate::Running => None,
            Fate::Ended(_) => Some(""),
            Fate::Lost => Some(", so its pid may be another process's now"),
        };
        if let Some(why) = why {
            return Err(refused(format!(
                "cannot deliver {signal:?} to `{}`: {fate}{why}",
                self.command_desc
            )));
        }
        let Some(pid) = self.pid() else {
            return Err(refused(format!(
                "cannot deliver {signal:?} to `{}`: the platform reports no pid",
                self.command_desc
            )));
        };
        let pid = libc::pid_t::try_from(pid)
            .map_err(|_| Error::input(format!("pid {pid} exceeds the platform's pid range")))?;
        // Our own un-reaped child, guarded above.
        send_signal(pid, signal.raw()).map_err(|error| {
            Error::Io(io::Error::new(
                error.kind(),
                format!(
                    "cannot deliver {signal:?} to `{}`: {error}",
                    self.command_desc
                ),
            ))
        })?;
        self.last_input = Some(Instant::now());
        Ok(())
    }

    /// Whether the program has ended, whoever else has its terminal open. It
    /// is not reaped here: its status is [`wait_exit`](Self::wait_exit)'s to
    /// report.
    fn program_ended(&self) -> bool {
        if self.exit_status.is_some() || self.reaped_elsewhere {
            return true;
        }
        // Elsewhere the exit watch of each wait fills in the status.
        #[cfg(unix)]
        if let Some(child) = self.child_id {
            return child.state() != ChildState::Running;
        }
        false
    }

    /// Since when the terminal has been left alone: the last output, or the
    /// last input where that is later. Quiet from before an input is no
    /// answer to it (#988). A resize counts as output: see
    /// [`EmuState::touch`].
    fn quiet_since(&self, last_output: Instant) -> Instant {
        self.last_input
            .map_or(last_output, |input| input.max(last_output))
    }

    /// Block until the child exits, then return its status. Idempotent:
    /// after the first success the cached status is returned.
    ///
    /// On Linux with glibc 2.34 or newer it notices the exit at once.
    /// Elsewhere it asks for it again and again, at most 20 ms apart.
    ///
    /// It returns once the screen shows all that the child wrote. The end of
    /// the output says so, right after the exit where nothing else has the
    /// terminal open. A descendant that keeps it open holds that back: then
    /// the wait goes on for 500 ms, for what the descendant still writes, and
    /// after that only while output written before is on its way to the
    /// screen. On a large grid in a debug build that can take seconds (the
    /// table under [`TerminalBuilder::size`]).
    ///
    /// A child that has exited is `Ok` even if the deadline passes in the
    /// meantime, with the screen as far as it has come, and the next call goes
    /// on waiting for the rest.
    ///
    /// On Windows nothing says when the output has ended. With the console
    /// that ships with Windows the wait takes the 500 ms, and longer only
    /// while more output is there each time some is read. With Microsoft's
    /// newer console it takes about 100 ms: all that the child wrote has been
    /// passed on before it can exit. What a descendant writes later than that
    /// is not waited for.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] (with screen) if the child is still running at the
    /// deadline; [`Error::Io`] if the OS wait itself fails.
    #[track_caller]
    pub fn wait_exit(&mut self) -> Result<ExitStatus> {
        placed(
            self.wait_exit_deadline(self.default_timeout),
            Location::caller(),
        )
    }

    /// [`wait_exit`](Self::wait_exit) with a per-call timeout — for the
    /// application whose shutdown is slower than everything else the
    /// suite waits on.
    ///
    /// # Errors
    ///
    /// Same as [`wait_exit`](Self::wait_exit), against `timeout`.
    #[track_caller]
    pub fn wait_exit_for(&mut self, timeout: Duration) -> Result<ExitStatus> {
        placed(self.wait_exit_deadline(timeout), Location::caller())
    }

    fn wait_exit_deadline(&mut self, timeout: Duration) -> Result<ExitStatus> {
        let deadline = deadline_after(timeout);
        if let Some(status) = self.exit_status.clone() {
            // Any wait reaps the child where it looks for the exit itself
            // (Windows), and none but this one waits for its last output.
            self.drain(deadline);
            return Ok(status);
        }
        let output_end = Arc::clone(&self.output_end);
        let mut poll = output_end.poll();
        loop {
            let polled = match self.child.try_wait() {
                Err(error) if self.reaped_elsewhere || is_reaped_elsewhere(&error) => {
                    self.reaped_elsewhere = true;
                    // The final screen is as complete as it would have been.
                    self.drain(deadline);
                    return Err(Error::Io(io::Error::new(
                        error.kind(),
                        format!(
                            "`{}` exited and {}, so its exit status is lost ({error})",
                            self.command_desc,
                            reaped_elsewhere_cause()
                        ),
                    )));
                }
                polled => polled.map_err(Error::Io)?,
            };
            if let Some(status) = polled {
                let status = ExitStatus::from_pty(&status);
                self.exit_status = Some(status.clone());
                self.drain(deadline);
                return Ok(status);
            }
            let now = Instant::now();
            if now >= deadline {
                let query = self.shared.lock().asked_note();
                return Err(Error::Timeout {
                    waiting_for: format!(
                        "`{}` to exit{query}{}",
                        self.command_desc,
                        self.unread_note()
                    ),
                    timeout,
                    screen: self.screen(),
                }
                .recorded());
            }
            poll.sleep(deadline);
        }
    }

    /// Wait until the screen shows all that the child wrote, once it has been
    /// reaped (#921).
    ///
    /// EOF says so. A descendant that has the terminal open holds that back,
    /// and has [`Kind::grace`] for output of its own. After that the wait is
    /// for the child's alone, up to `deadline`: see
    /// [`ExitWatch::output_is_in`].
    fn drain(&mut self, deadline: Instant) {
        if self.drained {
            return;
        }
        // Before the lock, which can take as long as the reader holds it.
        let now = Instant::now();
        let grace = {
            let mut state = self.shared.lock();
            self.exit_watch.reaped(&mut state, now).at + state.console.kind().grace()
        };
        let drained = self.shared.wait_until(deadline.max(grace), |state| {
            let left = || left_to_read(self.master.as_deref()?);
            (state.eof || (Instant::now() >= grace && self.exit_watch.output_is_in(state, left())))
                .then_some(())
        });
        // Not where the deadline cut it short: a later wait has the rest to
        // wait for.
        self.drained = drained.is_ok();
        // Where no EOF was ever going to come, that is the terminal closing.
        if self.drained && EXIT_CLOSES_THE_TERMINAL {
            self.shared.mutate(|state| state.eof = true);
        }
    }

    /// Resize the PTY (TIOCSWINSZ — the kernel delivers SIGWINCH to the
    /// child) and the emulated grid, atomically from the observer's side.
    ///
    /// # Before the first resize
    ///
    /// Show that the program is listening: press a key and wait for its
    /// effect. With crossterm, a program hears of a new size only once it has
    /// begun to look for events, a moment after its first screen. A resize
    /// before that is lost, and the program does not draw at the new size
    /// until something else makes it draw (#1014).
    ///
    /// ```no_run
    /// # use termlens::Key;
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.send(Key::Char('j'))?;
    /// t.wait_until(|s| s.contains("> Second"))?; // it reads events now
    /// t.resize(60, 14)?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// The program itself can close this gap, for its users too, by one
    /// `event::poll(Duration::ZERO)?` before it draws for the first time.
    ///
    /// # The stale-frame trap
    ///
    /// The grid resizes immediately — `s.cols()` reports the new width on
    /// the very next snapshot — but its **content** is still the old
    /// frame, clipped to the new geometry, until the child handles
    /// SIGWINCH and repaints. This wait can therefore resolve on entirely
    /// stale content:
    ///
    /// ```no_run
    /// # fn main() -> termlens::Result<()> {
    /// # let mut t = termlens::Terminal::builder().spawn("true")?;
    /// t.resize(50, 20)?;
    /// t.wait_until(|s| s.cols() == 50 && s.contains("tasks (10)"))?; // ← both true BEFORE the repaint
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// Wait for something only the post-SIGWINCH frame can show — content
    /// that needs the new width, a complete status bar on the new bottom
    /// row — or use [`wait_frame`](Self::wait_frame) where the app emits
    /// synchronized updates, which is safe here when the size actually
    /// changes: the frame cursor advances, so only a frame begun and
    /// completed *after* it can satisfy the wait — an update open when the
    /// resize lands was begun at the old size, and its frame is not offered
    /// however late it ends (#836). An application that repaints for the
    /// new size inside the update it had already begun therefore needs one
    /// more frame: its repaint cannot be told from one drawn at the old
    /// size. For any application,
    /// [`resize_and_wait`](Self::resize_and_wait) resizes and asks its
    /// predicate only once the application has drawn something after the
    /// resize. A resize to the size the grid
    /// already has is a no-op — `TIOCSWINSZ` raises no `SIGWINCH` for an
    /// unchanged size, so there is no repaint and the cursor stays put —
    /// and the frame the application last drew is the current truth.
    /// `docs/DESIGN.md` §2 shows the trap in full.
    ///
    /// # What the application had written before
    ///
    /// It is put on the grid first, so that a picture finished before the
    /// resize does not count as drawn after it, for
    /// [`wait_frame`](Self::wait_frame) and for
    /// [`resize_and_wait`](Self::resize_and_wait). Mostly all of it is there
    /// already, and this takes no time. A picture of the old layout can still
    /// come after the resize from two kinds of application:
    ///
    /// - one that draws on its own, such as an animation or a clock, and draws
    ///   once more before it learns of the new size;
    /// - one that writes more than termlens can take in: the resize waits for
    ///   its output for a second at most, and goes ahead then.
    ///
    /// With these, wait for something that only the new layout shows. With
    /// Windows' own console that is always the way: it draws the old screen
    /// again after a resize, so there is nothing to wait for before it.
    ///
    /// # Wait before typing
    ///
    /// Let the application acknowledge the resize before sending it anything.
    /// A keystroke that reaches the application in the same instant as the
    /// `SIGWINCH` can be **lost**: crossterm's event reader (0.29) returns
    /// the `Resize` event as soon as its poll reports the signal, abandoning
    /// the input readiness it was handed in the same poll — and that poll is
    /// edge-triggered (mio registers with `EPOLLET` and `EV_CLEAR`), so a
    /// byte already sitting in the queue is not offered again until *more*
    /// input arrives. The application then blocks in `read()` with your
    /// keystroke behind it. termlens found this in its own suite, where a
    /// resize followed at once by `Esc` hung the fixture about one run in
    /// forty. Wait for something the application draws in response to the
    /// resize — [`wait_frame`](Self::wait_frame) where it emits synchronized
    /// updates — and only then send. A real terminal has the same race; a
    /// human's hands are simply slower than a test.
    ///
    /// # History is not reflowed
    ///
    /// Rows already in scrollback keep the width they were captured at, and
    /// rows that scroll off after the resize are captured at the new width,
    /// so [`full_text`](Screen::full_text) after a narrowing resize can hold
    /// both geometries. That is a decision rather than an omission, and the
    /// reason is cost: the backend does record which rows soft-wrapped
    /// ([`Screen::row_wrapped`]), so reflowing is possible, but history is
    /// captured as text without that bit and re-laying a thousand rows out
    /// on every resize is a price no assertion has asked for. Discarding
    /// history on resize — the other honest option — would make a suite that
    /// exercises a responsive layout lose everything it had already asserted
    /// on. The visible grid is not reflowed either: the backend clips or pads
    /// each row to the new width, which is the stale-frame trap above. A line
    /// that goes on in the next row still does, so
    /// [`logical_text`](Screen::logical_text) shows it whole, but for what a
    /// narrower screen has clipped.
    ///
    /// A change of *height* moves the main screen's rows the way xterm
    /// does. A shorter screen drops the rows below the cursor first, then
    /// pushes rows off the top into history; a taller one pulls the newest
    /// history rows back onto the grid, and they leave the history again, so
    /// no row is on record twice. The screen moves down only by the rows the
    /// history holds, and the rest of the new rows go below, so with
    /// [`scrollback(0)`](crate::TerminalBuilder::scrollback) the text stays
    /// at the top. The alternate screen has no history: what a shorter one
    /// drops at the top is gone, and a taller one grows below.
    ///
    /// The main screen does the same behind the alternate one, by the cursor
    /// it was left with. So after a full-screen program has been resized and
    /// has quit, the rows its smaller window took from the shell are in the
    /// history. xterm drops them, and goes by the program's cursor: see
    /// `docs/LIMITATIONS.md`.
    ///
    /// # After the child exits
    ///
    /// Refused, the same way [`send`](Self::send) is. Once the child has
    /// released the terminal there is no process left to receive `SIGWINCH`
    /// and nothing that could repaint, so a size the snapshot then reported
    /// would be one no application ever rendered at, over the dead child's
    /// last frame. The final screen stays readable at the size it exited
    /// with.
    ///
    /// # Errors
    ///
    /// [`Error::Size`] if either dimension is below 2 or past the
    /// 1000-per-axis limit, before the PTY or the grid is touched;
    /// [`Error::Emulator`] once the emulator has failed, as every wait
    /// returns it, with neither the PTY nor the grid touched;
    /// [`Error::Write`] when the child has
    /// released the terminal, carrying the final screen; [`Error::Pty`] if
    /// the ioctl fails.
    #[track_caller]
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        self.resize_counted(cols, rows, false, self.default_timeout)
            .map(drop)
    }

    /// Wait until what the application has written so far is on the grid, for
    /// [`CATCH_UP`] at most, and `timeout`. What is applied after a resize
    /// counts as drawn after it, and a frame that was finished before it and
    /// not read yet was taken for the answer to it (#989).
    ///
    /// The end is that of the wait for the output of a child that has exited
    /// ([`ExitWatch::output_is_in`]): nothing is left in the PTY and nothing
    /// is held, or as much is applied as can have been written by now, which
    /// an application that goes on writing reaches as well. Where nothing says
    /// what is left, as on Windows, a silence has to
    /// ([`EmuState::has_taken_in`]).
    fn catch_up(&self, timeout: Duration) {
        let Some(master) = &self.master else { return };
        let began = Instant::now();
        let mut written = None;
        // At the deadline the resize goes on all the same.
        let _ = self
            .shared
            .wait_paced(deadline_after(CATCH_UP.min(timeout)), |state| {
                let written = *written.get_or_insert_with(|| {
                    state.bytes_taken.load(Ordering::SeqCst)
                        + state.console.kind().on_its_way(state.size())
                });
                if state.eof || state.emu_panic.is_some() || state.bytes_read >= written {
                    return Check::Done(());
                }
                // In this order, as output is held before it has left the PTY.
                let left = left_to_read(master.as_ref());
                state.has_taken_in(began, left, self.shared.input_held())
            });
    }

    /// [`resize`](Self::resize), and what a wait after it needs to know:
    /// `None` for a resize to the size the grid already has, which nothing
    /// answers. With `keep_left`, the grid as the resize left it as well.
    /// `timeout` is that of the call.
    #[track_caller]
    fn resize_counted(
        &mut self,
        cols: u16,
        rows: u16,
        keep_left: bool,
        timeout: Duration,
    ) -> Result<Option<Resized>> {
        placed(check_size(cols, rows), Location::caller())?;
        // First of all, as it can bring the end of the output with it. A
        // resize to the size the grid has is none, and has nothing to tell
        // apart.
        if self.shared.lock().size() != (cols, rows) {
            self.catch_up(timeout);
        }
        // Ahead of the refusal after an exit, as in the waits: a reader that
        // drained to EOF behind a panicked emulator is not why this failed.
        if let Some(failure) = self.shared.lock().emulator_failure() {
            return Err(failure.placed(Location::caller()));
        }
        self.ensure_deliverable("a resize")?;
        let size = PtySize {
            rows,
            cols,
            pixel_width: pixel_span(cols, self.cell_size.map(|(w, _)| w)),
            pixel_height: pixel_span(rows, self.cell_size.map(|(_, h)| h)),
        };
        let master = self.master.as_ref().expect("master lives until drop");
        // Grid first, then the kernel, and both under the state lock. The
        // order carries two guarantees. A frame the application draws in
        // answer to the SIGWINCH must land in a grid that already has the
        // new size — otherwise it is rendered into the old geometry, clipped
        // afterwards, and offered as the repaint that answered the resize.
        // And the frame cursor must be taken before the signal can reach the
        // application: with the ioctl first, a fast application's
        // acknowledging repaint could complete, and be counted, in the gap
        // before the cursor was read — so the one frame `wait_frame` had been
        // promised sat behind the cursor and the wait timed out, while the
        // live screen showed the repaint. The stress workflow found exactly
        // that at 16 threads, once in 25 runs. Holding the lock across the
        // ioctl closes the gap: no byte is processed between the two steps.
        //
        // The cursor is what makes the advice in the stale-frame trap above
        // hold for `wait_frame`: a frame drawn at the old size cannot be the
        // repaint that answers this resize, so it stops being offered.
        //
        // The counts of what was read and drawn, and the grid as the resize
        // left it, are taken under the same lock for the same reason:
        // `resize_and_wait` asks its predicate only once the application has
        // drawn past them, and no read can be processed between the resize
        // and the counts.
        let taken = self.shared.mutate(|state| {
            // Again under the lock that resizes, since the reader may have
            // panicked since the check above. A panicked emulator is never
            // called again (#211), and resizing the PTY alone is no better:
            // the child would draw at a size the frozen screen never takes,
            // and a resize back would then be skipped below as a no-op,
            // stranding it there (#702).
            if let Some(failure) = state.emulator_failure() {
                return Err(failure);
            }
            let (old_cols, old_rows) = state.size();
            // A resize to the size the grid already has is a true no-op, and
            // it has to be one: TIOCSWINSZ raises SIGWINCH only when a
            // dimension actually changes, so the application is never told
            // and never repaints — while advancing the cursor would put the
            // frame it last drew permanently past `wait_frame`'s reach, the
            // opposite of what the advice above promises (#397). The size is
            // compared under the same lock that would move the cursor, so the
            // decision and the move are one step to the reader thread.
            if (old_cols, old_rows) == (cols, rows) {
                return Ok(None);
            }
            state.emu.set_size(rows, cols);
            state.since_frame = None;
            if let Err(e) = master.resize(size) {
                // The grid and the kernel must not disagree: undo the grid.
                state.emu.set_size(old_rows, old_cols);
                return Err(Error::pty(format!("resize failed: {e}")));
            }
            state.touch();
            // An update open now was begun at the old size; the frame it
            // completes is drawn there, however late it ends, so it is not
            // offered either. The application finishes such a frame before
            // it handles SIGWINCH (#836). Its index is unknown until it
            // ends, and it may never end (RIS closes it with no frame), so
            // the reader marks it rather than the cursor counting it here,
            // by its number, since another may begin and end in the read
            // that closes it.
            state.open_at_resize = state.in_open_update().then(|| state.emu.updates_begun());
            state.stale_frame = None;
            // Built, not stored: the screen an emulator panic freezes is the
            // last one a test took (#775), and no test has taken this one.
            let left = keep_left.then(|| state.build_snapshot());
            Ok(Some((
                state.frames_seen,
                Resized {
                    reads: state.reads,
                    drawn: state.drawn,
                    left,
                    cols,
                    rows,
                },
            )))
        });
        let Some((cursor, resized)) = placed(taken, Location::caller())? else {
            return Ok(None);
        };
        self.frame_cursor = cursor;
        self.frame_cursor_resize = Some((cols, rows));
        self.frames_missed = 0;
        self.last_resize = Some(LastResize {
            reads: resized.reads,
            cols,
            rows,
        });
        Ok(Some(resized))
    }

    /// Resize, then wait until `predicate` holds once the application has
    /// drawn something after the resize, and return the screen it held on:
    /// [`resize`](Self::resize) and a wait that cannot pass on the screen
    /// the resize left behind.
    ///
    /// `resize` gives the grid the new size at once and keeps the old
    /// content until the application repaints, the stale-frame trap of
    /// `docs/DESIGN.md` §2: after `resize(100, 30)`,
    /// `wait_until(|s| s.contains("ready"))` returns at once on a screen
    /// still reading `size 80x24 ready`. Here the predicate is not asked
    /// about that screen at all. It is asked only once the application has
    /// drawn on the grid since the resize: written a printable character or
    /// shown an image, a repaint of exactly what was there included, or
    /// changed a cell's text or style, a clear included. Output that draws
    /// nothing — a cursor hidden, a mode set, a query, the start of a
    /// synchronized update — leaves the old frame on the grid, and does not
    /// count, so it cannot answer the wait with that frame:
    ///
    /// ```
    /// # fn main() -> termlens::Result<()> {
    /// # #[cfg(unix)] {
    /// let mut t = termlens::Terminal::builder()
    ///     .size(80, 24)
    ///     .timeout(std::time::Duration::from_secs(10))
    ///     .args(["-c", r#"show() { printf '\033[?25l'; printf '\r\033[Ksize %s ready' "$(stty size)"; }
    ///                     trap show WINCH; show; while :; do sleep 0.05; done"#])
    ///     .spawn("sh")?;
    /// t.wait_until(|s| s.contains("size 24 80 ready"))?;
    /// // `ready` is on the screen already, and the cursor hide the repaint
    /// // begins with draws nothing: what is waited for is the repaint.
    /// let s = t.resize_and_wait(100, 30, |s| s.contains("ready"))?;
    /// assert!(s.contains("size 30 100 ready"), "{s}");
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # What to write
    ///
    /// The screen returned is the first one on which the condition is true.
    /// The rest of the picture may still be on its way, and a program that
    /// shows its size mostly draws it first, in its title. So:
    ///
    /// | You want | Write |
    /// |---|---|
    /// | a snapshot of the new layout | `t.resize(60, 14)?;` and then `assert_screen_snapshot!(t, after = \|s\| s.contains("60x14"));`, which waits until the picture holds still |
    /// | one fact about the new layout | `t.resize_and_wait(60, 14, \|s\| s.contains("60x14") && s.contains("q quits"))?;` with the text that is drawn last |
    ///
    /// Before the first resize, show that the program is listening: press a
    /// key and wait for its effect ([`resize`](Self::resize) says why).
    ///
    /// Assert on the returned `Screen`: the live grid may have moved on
    /// since. A resize to the size the grid already has sends the
    /// application nothing and nothing repaints, so there the screen as it
    /// is answers the predicate, as `wait_until` would.
    ///
    /// What is drawn after the resize is not always drawn for it: an
    /// application that paints on its own, a clock or a spinner, can paint
    /// the old layout before it handles the resize, and the output of one that
    /// never pauses can be too much to take in first
    /// ([`resize`](Self::resize) says more). Where that can happen,
    /// name what only the new layout shows — the size as the application
    /// reports it, or text that needs the new width; `s.size()` is new at
    /// once, so it tells nothing apart — as the stale-frame trap advises for
    /// every resize.
    ///
    /// # With Windows' own console
    ///
    /// **Name something only the new layout has.** The console that ships
    /// with Windows repaints the screen itself after a resize, with the text
    /// from before it, so the old frame arrives after this call as output
    /// that draws, even when the application draws nothing at all, and a
    /// predicate it satisfies can pass on that repaint: measured on
    /// `windows-latest` (run 45393517904), where a program that ignores the
    /// resize satisfied `contains("READY")` with the text it had drawn
    /// before it. It also applies the resize on a thread of its own, so what
    /// the application writes right after this call can still be laid out at
    /// the old width (#499). Microsoft's newer console
    /// ([Platform support](https://github.com/vyncint/termlens#platform-support))
    /// repaints nothing.
    ///
    /// # Errors
    ///
    /// Whatever [`resize`](Self::resize) returns, before anything is waited
    /// for. Then [`Error::Timeout`] at the deadline (builder `timeout`) and
    /// [`Error::Eof`] as soon as the terminal closes with the predicate
    /// false, each carrying the screen, as from `wait_until`. A timeout says
    /// when nothing at all was read after the resize, or when what was read
    /// drew nothing. An application that does not repaint when resized
    /// produces that, and so does one that was not listening yet; with
    /// Windows' own console its repaint arrives regardless.
    #[track_caller]
    pub fn resize_and_wait(
        &mut self,
        cols: u16,
        rows: u16,
        predicate: impl FnMut(&Screen) -> bool,
    ) -> Result<Screen> {
        self.resize_and_wait_for(cols, rows, predicate, self.default_timeout)
    }

    /// [`resize_and_wait`](Self::resize_and_wait) with a per-call timeout,
    /// for the one repaint slower than the rest of the suite's waits.
    ///
    /// # Errors
    ///
    /// Same as [`resize_and_wait`](Self::resize_and_wait), against
    /// `timeout`.
    #[track_caller]
    pub fn resize_and_wait_for(
        &mut self,
        cols: u16,
        rows: u16,
        predicate: impl FnMut(&Screen) -> bool,
        timeout: Duration,
    ) -> Result<Screen> {
        let resized = self.resize_counted(cols, rows, true, timeout)?;
        placed(
            self.wait_screen_deadline(predicate, timeout, resized, "resize_and_wait"),
            Location::caller(),
        )
    }
}

impl fmt::Debug for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminal")
            .field("command", &self.command_desc)
            .field("default_timeout", &self.default_timeout)
            .field("exit_status", &self.exit_status)
            .finish_non_exhaustive()
    }
}

/// Waiting on a pattern (feature `regex`).
#[cfg(feature = "regex")]
#[cfg_attr(docsrs, doc(cfg(feature = "regex")))]
impl Terminal {
    /// Block until some row of the screen matches `re`, and return the
    /// screen it matched on — the instant the pattern was seen, like
    /// [`wait_frame`](Self::wait_frame) and
    /// [`snapshot_after`](Self::snapshot_after), so the assertion lands on
    /// that screen rather than on a later one that may have moved on.
    /// Matching is [`Screen::matches`]: per row, NFC-folded, cell columns.
    ///
    /// This is the expect-style wait — "the prompt ends in a digit", "the
    /// status line shows a version" — pointed at a row of the rendered
    /// screen instead of at the byte stream. Everything
    /// [`wait_until`](Self::wait_until)'s rustdoc says about race-free
    /// waits applies unchanged; a pattern is a predicate.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] / [`Error::Eof`], each carrying the screen.
    #[track_caller]
    pub fn wait_until_matches(&mut self, re: &regex::Regex) -> Result<Screen> {
        self.wait_until_matches_for(re, self.default_timeout)
    }

    /// [`wait_until_matches`](Self::wait_until_matches) with a per-call
    /// timeout.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] / [`Error::Eof`], each carrying the screen.
    #[track_caller]
    pub fn wait_until_matches_for(
        &mut self,
        re: &regex::Regex,
        timeout: Duration,
    ) -> Result<Screen> {
        // The timeout names the pattern: a closure cannot be described,
        // but a pattern can, and a CI log of a failed regex wait should
        // say which one it was (#840).
        let what = format!("a row matching `{}`", on_one_line(re.as_str()));
        placed(
            self.wait_screen_described(|screen| screen.matches(re), timeout, what),
            Location::caller(),
        )
    }
}

/// [`Error::placed`], for the result of a call.
fn placed<T>(result: Result<T>, place: &Location<'_>) -> Result<T> {
    result.map_err(|error| error.placed(place))
}

/// Why a wait stopped before its deadline.
enum Stopped {
    /// The emulator failed, so the screen does not move any more.
    Failed(Error),
    /// The terminal closed.
    Closed {
        /// The last screen.
        screen: Screen,
        /// What there is to say about a question the application asked.
        query: String,
    },
}

impl Stopped {
    fn closed(state: &mut EmuState) -> Self {
        Stopped::Closed {
            screen: state.snapshot(),
            query: state.query_note(),
        }
    }
}

/// What became of a program whose terminal has closed, in the words that
/// every error has for it (#996).
enum Fate {
    /// It has ended, and so.
    Ended(ExitStatus),
    /// It has ended, and something else took its status.
    Lost,
    /// It closed its terminal, and goes on.
    Running,
}

impl fmt::Display for Fate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fate::Ended(status) => write!(f, "the program has ended: {status}"),
            Fate::Lost => write!(f, "the program has ended, and {}", reaped_elsewhere_cause()),
            Fate::Running => write!(f, "the program closed its terminal and is still running"),
        }
    }
}

/// Whether a wait's error means the child was reaped by someone else:
/// `ECHILD`, no such child. The kernel reaps every child itself where
/// SIGCHLD is ignored, which `spawn` already allows for, so there this is
/// how every exit is seen (#630).
#[cfg(unix)]
fn is_reaped_elsewhere(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ECHILD)
}

#[cfg(not(unix))]
fn is_reaped_elsewhere(_error: &io::Error) -> bool {
    false
}

/// Whether the child is gone: reaped just now, or reaped by someone else.
/// Either way nothing is left to stop or signal.
fn reaped_now(child: &mut PtyChild) -> bool {
    match child.try_wait() {
        Ok(status) => status.is_some(),
        Err(error) => is_reaped_elsewhere(&error),
    }
}

/// Where our own child, which no wait of ours has reaped, stands, as a wait
/// that reaps nothing sees it.
#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildState {
    /// Not exited yet.
    Running,
    /// Exited and not reaped: a zombie, which holds its pid, and with it the
    /// id of the process group it leads, until it is reaped.
    Exited,
    /// Reaped by someone else (`ECHILD`): its pid, and the group id, may be
    /// another process's now.
    Gone,
}

/// Ask where `pid`, our own child that no wait of ours has reaped, stands, and
/// how one that has exited ended: with `WNOWAIT`, which leaves it for the wait
/// that will report it, rather than taking its status here.
#[cfg(unix)]
fn look_at(pid: u32) -> (ChildState, Option<ExitStatus>) {
    // id_t is u32 on Linux and macOS, but i32 on illumos and Solaris.
    #[allow(clippy::useless_conversion)]
    let id = libc::id_t::try_from(pid).expect("a child pid, which came from a pid_t, fits in id_t");
    // SAFETY: waitid only writes the zeroed siginfo_t it is handed, which
    // outlives the call, and si_pid and si_status read fields of that same
    // value.
    #[allow(unsafe_code)]
    let (rc, exited, code, status) = unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let rc = libc::waitid(
            libc::P_PID,
            id,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        );
        // With WNOHANG and nothing to report, waitid returns 0 and leaves
        // si_pid as it was, zero; a child that has exited fills it in.
        (rc, info.si_pid() != 0, info.si_code, info.si_status())
    };
    if rc != 0 {
        let gone = io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD);
        return match gone {
            true => (ChildState::Gone, None),
            // Nothing says it is gone, so it is taken as running, as before.
            false => (ChildState::Running, None),
        };
    }
    if !exited {
        return (ChildState::Running, None);
    }
    (ChildState::Exited, Some(ended_as(code, status)))
}

/// The status of a child that ended as `waitid` says: `status` is the exit
/// code where `code` is `CLD_EXITED`, and the signal where it is not. Put
/// together as `waitpid` reports it, and turned into text on the way that
/// `wait_exit` takes, so that both say the same.
#[cfg(unix)]
fn ended_as(code: libc::c_int, status: libc::c_int) -> ExitStatus {
    use std::os::unix::process::ExitStatusExt as _;

    let status = std::process::ExitStatus::from_raw(match code {
        libc::CLD_EXITED => (status & 0xff) << 8,
        _ => status & 0x7f,
    });
    ExitStatus::from_pty(&portable_pty::ExitStatus::from(status))
}

/// Our own child, as the system knows it.
#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
struct ChildId {
    pid: u32,
    /// When it was started, in the kernel's clock ticks. `None` where its
    /// `stat` could not be read.
    #[cfg(target_os = "linux")]
    started: Option<u64>,
}

#[cfg(unix)]
impl ChildId {
    /// The identity of `child`, which has just been started.
    fn of(child: &PtyChild) -> Option<Self> {
        let pid = child.process_id()?;
        Some(Self {
            pid,
            #[cfg(target_os = "linux")]
            started: proc_is_own()
                .then(|| stat_of(pid))
                .flatten()
                .map(|stat| stat.started),
        })
    }

    /// Where it stands, and how it ended, as [`look_at`] has it.
    ///
    /// Once someone else has reaped it, the kernel where SIGCHLD is ignored, a
    /// later child of this process can get its pid: the program of another
    /// terminal, say. A wait answers for that one then, and only the time of
    /// its start tells on Linux that it is not the one meant.
    fn look(self) -> (ChildState, Option<ExitStatus>) {
        let found = look_at(self.pid);
        #[cfg(target_os = "linux")]
        if found.0 != ChildState::Gone {
            let now = self.started.and_then(|_| stat_of(self.pid));
            if now.is_some_and(|now| Some(now.started) != self.started) {
                return (ChildState::Gone, None);
            }
        }
        found
    }

    fn state(self) -> ChildState {
        self.look().0
    }
}

/// Who took the child's status, as best this process can tell.
#[cfg(unix)]
fn reaped_elsewhere_cause() -> &'static str {
    if crate::spawn::children_reaped_by_the_kernel() {
        "the kernel reaped it, because SIGCHLD is ignored in this process (or \
         carries SA_NOCLDWAIT)"
    } else {
        "something else in this process reaped it"
    }
}

#[cfg(not(unix))]
fn reaped_elsewhere_cause() -> &'static str {
    "something else reaped it"
}

/// How long a hung-up child, and whatever else the hang-up reached, has to
/// exit on its own before it is killed: portable-pty's own grace, kept so a
/// program's SIGHUP handler still runs.
#[cfg(unix)]
const HANGUP_GRACE: Duration = Duration::from_millis(200);

/// A child that has been told to end, and not been waited for yet.
///
/// On Unix that goes for everything in its session: the process group it
/// leads is hung up, what is in it has [`HANGUP_GRACE`] to go, then the group
/// is killed, and the child is reaped (#714).
///
/// The child is a session and group leader (`setsid` in `spawn`), so its
/// pid is its group's id. Signalling the group reaches what the program
/// started in it and that ignores a hang-up, a `nohup`ed helper or a
/// background job that traps `SIGHUP`, which would otherwise keep running
/// on a PTY nobody holds. The kernel's own hang-up, as the session leader
/// exits, goes to the same group and such a member ignores it.
///
/// The child is not reaped before the last signal on Linux: its exit is
/// polled with `WNOWAIT`, and the zombie holds its number, which is the
/// group's and the session's too. Nothing is signalled if the kernel has
/// reaped it before (SIGCHLD ignored), since its number may have gone to
/// another long ago (#630). If the kernel reaps it during the stop, as the
/// hang-up ends it, what was there before the hang-up is killed all the same
/// (#774), with whatever is found while that is there
/// ([`Session::is_the_childs`]).
///
/// This is portable-pty's `kill` sequence, aimed at the group, with the
/// exit looked for as soon as the output ends ([`OutputEnd`]), where
/// portable-pty slept in fixed 50 ms steps (#589, #1008).
struct Ending {
    /// Whom to signal. `None` where the platform reports no pid: there, as off
    /// Unix, the PTY layer's own `kill` stops the child alone.
    #[cfg(unix)]
    session: Option<Session>,
    /// This process may not signal the child, as one that `sudo` started is
    /// not its own. Only the end of its terminal tells such a child to go
    /// (#1000).
    refused: bool,
}

impl Ending {
    /// Hang everything up that belongs to the child of `terminal`, which no
    /// wait of ours has reaped. `None` if another has, and nothing is left to
    /// end.
    fn begin(terminal: &mut Terminal) -> Option<Self> {
        #[cfg(unix)]
        if let Some(mut session) = terminal.child_id.and_then(Session::of) {
            session.look();
            // Asked after the look, which then found nobody else's processes
            // either.
            if session.child.state() == ChildState::Gone {
                return None;
            }
            return Some(Self {
                refused: session.hang_up(),
                session: Some(session),
            });
        }
        if reaped_now(&mut terminal.child) {
            return None;
        }
        let _ = terminal.child.kill();
        Some(Self {
            #[cfg(unix)]
            session: None,
            refused: false,
        })
    }

    /// Give everything in the session its time to go, kill what is left, and
    /// reap the child. Gives up after [`DROP_REAP_GRACE`], as `Drop` must
    /// terminate.
    ///
    /// The grace runs until nothing is left running, not until the child is
    /// gone (#920). When a shell started the program, the shell is the child,
    /// and dies of the hang-up at once: the kill that followed cut the
    /// program off in the middle of its `SIGHUP` handler, its state unsaved.
    /// A child that had exited before the stop is the same case, since the
    /// kernel hung the rest up only then. And a handler can leave the saving
    /// to a helper it starts, and exit: so the session is always looked at
    /// again once the child has gone (#1009).
    fn finish(self, child: &mut PtyChild, ended: &OutputEnd) {
        let began = Instant::now();
        #[cfg(unix)]
        if let Some(mut session) = self.session {
            let grace = began + HANGUP_GRACE;
            let empty = settled_by(session.child, grace, ended) != ChildState::Running
                && rest_gone_by(child, &mut session, grace, ended);
            // Whatever is left ignored the hang-up, the drop's or the
            // kernel's, or took too long. Off Linux an empty group was found
            // by its id, which is free by now. On Linux the look at the
            // session can miss a helper that moves on by `fork`: it is gone
            // when it is asked about, and its successor is not listed yet.
            // The kernel's own walk of the group misses none, so the group is
            // killed even when nothing was found in it.
            if (cfg!(target_os = "linux") || !empty) && session.is_the_childs() {
                let _ = send_signal(-session.leader, libc::SIGKILL);
                if !empty {
                    kill_session_groups(&mut session);
                }
            }
        }
        reaped_by(child, began + DROP_REAP_GRACE, ended);
    }
}

/// Wait until nothing in the session of the child, which is no longer
/// running itself, runs any more, or `deadline` passes; whether nothing of
/// the child's is left in it then.
///
/// Those found before the hang-up come first. Once they are gone the session
/// is looked at again, for what they and the child started meanwhile.
///
/// A zombie found by that look is not waited for, but the session is not
/// called empty either: `stat` reports a process as one when its main thread
/// has ended and others run on, and such a process still has to be killed.
#[cfg(target_os = "linux")]
fn rest_gone_by(
    _child: &mut PtyChild,
    session: &mut Session,
    deadline: Instant,
    ended: &OutputEnd,
) -> bool {
    let mut poll = ended.poll();
    loop {
        if !session.runs() {
            session.look();
            if !session.members.iter().any(|found| found.running) {
                return session.members.is_empty();
            }
        }
        if !poll.sleep(deadline) {
            return false;
        }
    }
}

/// Wait until nothing is left in the group of the child, which is no longer
/// running, or `deadline` passes; whether nothing is.
///
/// There is no list of the members here, and `kill` counts the zombie the
/// child is for one. So the child is reaped first, which lets go of the
/// group's id: from then on whatever else is in the group holds it, and once
/// nothing is, nothing more is signalled.
#[cfg(all(unix, not(target_os = "linux")))]
fn rest_gone_by(
    child: &mut PtyChild,
    session: &mut Session,
    deadline: Instant,
    ended: &OutputEnd,
) -> bool {
    reaped_by(child, deadline, ended);
    let mut poll = ended.poll();
    // Signal 0 asks whether there is anything to signal, and sends nothing.
    while send_signal(-session.leader, 0).is_ok() {
        if !poll.sleep(deadline) {
            return false;
        }
    }
    true
}

/// Kill the process groups of the child's session other than its own.
///
/// A shell with job control, every interactive one and `sh` after `set -m`,
/// starts each job in a process group of its own, in the child's session.
/// The kernel's hang-up as the session leader exits reaches the foreground
/// group only, and a job that ignores `SIGHUP` ran on, on a PTY nobody
/// held: #714's group kill never reached it (#835).
///
/// The session is looked at again first, so a group that emptied during the
/// hang-up grace is not signalled by a stale id, and a job started during it
/// is not missed.
#[cfg(unix)]
fn kill_session_groups(session: &mut Session) {
    session.look();
    for group in session.other_groups() {
        // A group id read from the session a moment ago: it names a group
        // while a member lives, and POSIX reuses no group id until then. One
        // that emptied between the look and this call frees its id in a
        // window no portable call closes, the window `send_signal` accepts.
        let _ = send_signal(-group, libc::SIGKILL);
    }
}

/// A process in the child's session, other than the child.
#[cfg(unix)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Member {
    pid: libc::pid_t,
    group: libc::pid_t,
    /// Whether it still runs, as far as `stat` tells. A zombie does not: it
    /// waits for its own parent, and has nothing left to save.
    running: bool,
    /// When it was started, in the kernel's clock ticks: what tells it from a
    /// later process with the same pid. `None` where its `stat` cannot be
    /// read.
    started: Option<u64>,
}

/// The session the child leads. Its id is the child's pid.
#[cfg(unix)]
#[derive(Debug)]
struct Session {
    child: ChildId,
    leader: libc::pid_t,
    /// The others in it, as of the last look. Always empty off Linux. macOS
    /// lists a session's processes through `sysctl` with
    /// `KERN_PROC_SESSION`, which is not done yet, and a job in a group of
    /// its own outlives the drop there (docs/LIMITATIONS.md).
    members: Vec<Member>,
    /// The kernel does not say which session a process is in, and the files
    /// under `/proc` have to.
    #[cfg(target_os = "linux")]
    by_files: bool,
    /// What [`proc_is_own`] said.
    #[cfg(target_os = "linux")]
    own_files: bool,
}

#[cfg(unix)]
impl Session {
    /// Hang up every process group in it, and say whether its leader, the
    /// child, may not be signalled.
    ///
    /// `SIGCONT` goes after the hang-up, as the kernel does it when a terminal
    /// closes. A stopped program handles a signal once it goes on: without it
    /// its `SIGHUP` handler never ran, and it was killed when the time was up
    /// (#1000).
    fn hang_up(&self) -> bool {
        // The hang-up can have ended a whole group by the second signal, and
        // its number can be another's then. So that is asked in between.
        let told = send_signal(-self.leader, libc::SIGHUP);
        if self.is_the_childs() {
            let _ = send_signal(-self.leader, libc::SIGCONT);
        }
        for group in self.other_groups() {
            let _ = send_signal(-group, libc::SIGHUP);
            if self.still_has(group) {
                let _ = send_signal(-group, libc::SIGCONT);
            }
        }
        // Any reason but that there is nobody: EPERM, or EACCES by SELinux.
        let refused = |told: io::Result<()>| {
            told.is_err_and(|error| error.raw_os_error() != Some(libc::ESRCH))
        };
        // The group answers for anyone in it, so the child is asked as well.
        // One that has ended need not be told: on macOS a group with nothing
        // but zombies in it says EPERM too.
        (refused(told) || refused(send_signal(self.leader, 0)))
            && self.child.state() == ChildState::Running
    }

    /// The process groups in it other than the one its leader leads.
    fn other_groups(&self) -> Vec<libc::pid_t> {
        let mut groups = Vec::new();
        for member in &self.members {
            if member.group != self.leader && !groups.contains(&member.group) {
                groups.push(member.group);
            }
        }
        groups
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
impl Session {
    fn of(child: ChildId) -> Option<Self> {
        Some(Self {
            child,
            leader: libc::pid_t::try_from(child.pid).ok()?,
            members: Vec::new(),
        })
    }

    fn look(&mut self) {}

    /// No look finds another group, so nobody asks.
    fn still_has(&self, _group: libc::pid_t) -> bool {
        false
    }

    /// Whether the child's number still stands for the session and the group
    /// that it led.
    ///
    /// It does while the child runs or is a zombie. After that, what is left
    /// of them holds it, and no process has it: a process that does got it
    /// after they had emptied, and is another's.
    fn is_the_childs(&self) -> bool {
        // Signal 0 asks whether there is anything to signal, and sends
        // nothing.
        self.child.state() != ChildState::Gone
            || send_signal(self.leader, 0).is_err_and(|e| e.raw_os_error() == Some(libc::ESRCH))
    }
}

#[cfg(target_os = "linux")]
impl Session {
    fn of(child: ChildId) -> Option<Self> {
        let leader = libc::pid_t::try_from(child.pid).ok()?;
        Some(Self {
            child,
            leader,
            members: Vec::new(),
            by_files: group_in(leader, leader)
                .is_err_and(|e| e.raw_os_error() != Some(libc::ESRCH)),
            own_files: proc_is_own(),
        })
    }

    /// Whether the child's number still stands for the session and the group
    /// that it led.
    ///
    /// Linux gives a number away only once nothing uses it as a process,
    /// group or session id. So it does while the child runs or is a zombie.
    /// Once the kernel has reaped the child (SIGCHLD ignored), it does while
    /// a member that was known before is there. Nothing less will do: that no
    /// process has the number proves nothing, because one that got it can
    /// have made a session of its own, and gone (#1008).
    fn is_the_childs(&self) -> bool {
        self.child.state() != ChildState::Gone
            || self.members.iter().any(|known| self.still(known).is_some())
    }

    /// Look for its members, among the processes that `/proc` lists.
    fn look(&mut self) {
        let mut found = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            found.extend(
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
                    .filter_map(|pid| self.member(pid)),
            );
        }
        // Asked after the look: all that it found was in the child's session
        // then, and not in another's with the same number.
        if !self.is_the_childs() {
            found.clear();
        }
        self.members = found;
    }

    /// Whether one of the known members is still in `group`, which so keeps
    /// its number.
    fn still_has(&self, group: libc::pid_t) -> bool {
        let in_it = |known| self.still(known).is_some_and(|now| now.group == group);
        self.members.iter().any(in_it)
    }

    /// Whether one of the known members still runs.
    fn runs(&self) -> bool {
        let running = |known| self.still(known).is_some_and(|now| now.running);
        self.members.iter().any(running)
    }

    /// `known` as it is now, unless it has gone. Another process that got its
    /// pid was started later.
    fn still(&self, known: &Member) -> Option<Member> {
        self.member(known.pid)
            .filter(|now| now.started.is_some() && now.started == known.started)
    }

    /// `pid`, if it is in the session and does not lead it.
    fn member(&self, pid: libc::pid_t) -> Option<Member> {
        if pid == self.leader {
            return None;
        }
        let (group, stat) = if self.by_files {
            let stat = self.stat(pid)?;
            if stat.session != self.leader {
                return None;
            }
            (stat.group, Some(stat))
        } else {
            (group_in(self.leader, pid).ok()??, self.stat(pid))
        };
        (group > 0).then(|| Member {
            pid,
            group,
            // One whose file cannot be read is taken to run: the kernel is
            // asked for it again before anything waits for it.
            running: stat.as_ref().is_none_or(|stat| stat.running),
            started: stat.map(|stat| stat.started),
        })
    }

    /// What `/proc/<pid>/stat` says of `pid`. `None` if it is gone, or hidden,
    /// or if the file is about another process.
    fn stat(&self, pid: libc::pid_t) -> Option<Stat> {
        self.own_files.then(|| stat_of(pid)).flatten()
    }
}

/// The process group of `pid`, if it is in `session`.
///
/// The kernel is asked, which takes one call for most processes where their
/// `stat` takes three, and a text to write and to read: a drop asks it of
/// every process on the machine (#1008). It also answers for the numbers that
/// `kill` takes, which the files need not do (#1009).
#[cfg(target_os = "linux")]
fn group_in(session: libc::pid_t, pid: libc::pid_t) -> io::Result<Option<libc::pid_t>> {
    let told = |answer: libc::pid_t| match answer {
        -1 => Err(io::Error::last_os_error()),
        answer => Ok(answer),
    };
    // SAFETY: getsid and getpgid take a pid by value and touch no memory of
    // this process. For a process that is gone they fail with ESRCH.
    #[allow(unsafe_code)]
    unsafe {
        if told(libc::getsid(pid))? != session {
            return Ok(None);
        }
        let group = told(libc::getpgid(pid))?;
        // Asked again: a helper that left with `setsid` between the two calls
        // has a group of its own, which is not the drop's to signal. None can
        // come back, so one that is still here was here for both.
        Ok((told(libc::getsid(pid))? == session).then_some(group))
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq)]
struct Stat {
    running: bool,
    group: libc::pid_t,
    session: libc::pid_t,
    started: u64,
}

/// Whether `/proc` tells of the processes that this one sees. A sandbox with
/// process ids of its own can still show that of the system outside, where the
/// same pids are other processes.
#[cfg(target_os = "linux")]
fn proc_is_own() -> bool {
    std::fs::read_link("/proc/self")
        .is_ok_and(|id| id == Path::new(&std::process::id().to_string()))
}

#[cfg(target_os = "linux")]
fn stat_of(pid: impl std::fmt::Display) -> Option<Stat> {
    read_stat(&std::fs::read(format!("/proc/{pid}/stat")).ok()?)
}

#[cfg(target_os = "linux")]
fn read_stat(stat: &[u8]) -> Option<Stat> {
    // The command name is parenthesised and may itself hold `)`, so the
    // fields start after the last one. They are numbered from 3 on, the
    // state, in proc(5).
    let close = stat.iter().rposition(|&b| b == b')')?;
    let fields: Vec<&str> = std::str::from_utf8(&stat[close + 1..])
        .ok()?
        .split_ascii_whitespace()
        .collect();
    let field = |number: usize| fields.get(number - 3).copied();
    Some(Stat {
        // A zombie, or a process being taken away: X, and x before Linux
        // 3.13.
        running: !matches!(field(3)?, "Z" | "X" | "x"),
        group: field(5)?.parse().ok()?,
        session: field(6)?.parse().ok()?,
        started: field(22)?.parse().ok()?,
    })
}

/// Poll our own unreaped child until it is no longer running or `deadline`
/// passes, reaping nothing; where it stands then.
#[cfg(unix)]
fn settled_by(child: ChildId, deadline: Instant, ended: &OutputEnd) -> ChildState {
    let mut poll = ended.poll();
    loop {
        let state = child.state();
        if state != ChildState::Running || !poll.sleep(deadline) {
            return state;
        }
    }
}

/// Poll for the child's exit until `deadline`; whether it was reaped.
fn reaped_by(child: &mut PtyChild, deadline: Instant, ended: &OutputEnd) -> bool {
    let mut poll = ended.poll();
    loop {
        if reaped_now(child) {
            return true;
        }
        if !poll.sleep(deadline) {
            return false;
        }
    }
}

/// When the reader thread met the end of the output.
///
/// The terminal closes as the program ends, a moment before a wait can see
/// that it has. So whoever waits for the exit is woken by that, and does not
/// find out at its next look, 20 ms later at worst (#1008). It has a lock of
/// its own, because the state's can be held for as long as a read takes to
/// apply.
#[derive(Debug, Default)]
struct OutputEnd {
    met: Mutex<Option<Instant>>,
    changed: Condvar,
    /// Whether it wakes those who wait for the exit.
    wakes: bool,
}

impl OutputEnd {
    fn new() -> Self {
        Self {
            // Not on Windows, where the output does not end with the
            // program, and a wait on a condition is rounded up to whole
            // milliseconds, which a sleep is not. And not where a start is a
            // `fork`, which copies the page tables of this process while
            // others wait to start. The sooner terminals end, the more of
            // those meet, and many terminals on many threads take longer for
            // it, not less (docs/DESIGN.md).
            #[cfg(unix)]
            wakes: crate::spawn::starts_without_fork(),
            ..Self::default()
        }
    }

    fn announce(&self) {
        *self.met.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        self.changed.notify_all();
    }

    fn poll(&self) -> ExitPoll<'_> {
        ExitPoll {
            end: self,
            step: INITIAL_BACKOFF,
        }
    }
}

/// The steps in which an exit is polled for.
struct ExitPoll<'a> {
    end: &'a OutputEnd,
    step: Duration,
}

impl ExitPoll<'_> {
    /// The first step once the output has ended: the exit is a few
    /// microseconds away then.
    const NEARLY: Duration = Duration::from_micros(20);

    /// Wait for the next look at the child; false once `deadline` has passed.
    fn sleep(&mut self, deadline: Instant) -> bool {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let step = self.step.min(deadline - now);
        self.step = next_backoff(self.step);
        if !self.end.wakes {
            thread::sleep(step);
            return true;
        }
        let met = self.end.met.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = *met else {
            let changed = &self.end.changed;
            drop(changed.wait_timeout_while(met, step, |met| met.is_none()));
            return true;
        };
        drop(met);
        // No longer than it has been since, which doubles a step from look to
        // look. So a program that closed its terminal long ago is asked about
        // no more often than one that still has it.
        let since = now.saturating_duration_since(at);
        thread::sleep(step.min(since.max(Self::NEARLY)));
        true
    }
}

/// `kill(2)`, the one call site. Every caller passes its own child, or the
/// negated id of a process group: the one that the child leads, or another in
/// its session. Either the child is not reaped yet, or the kernel reaped it in
/// answer to the hang-up, and a process known before still holds its number
/// ([`Session::is_the_childs`], #774).
#[cfg(unix)]
fn send_signal(pid: libc::pid_t, signal: libc::c_int) -> io::Result<()> {
    // SAFETY: kill(2) touches no memory. The pid is the caller's own child,
    // or a group in the session that child leads, and no wait of ours has
    // reaped the child: worst case a zombie, for which kill is defined and
    // harmless, and which holds its pid, and so the group id, from reuse.
    // Where the kernel reaps children itself (SIGCHLD ignored) there is no
    // zombie to hold either, so callers first ask whether the child is gone
    // (#630), and if it is, whether a member of its session known before is
    // still there, which holds the number as well (#1008). One that goes
    // between that question and this call frees its number in a window no
    // portable call closes.
    #[allow(unsafe_code)]
    let rc = unsafe { libc::kill(pid, signal) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Make every write and read on the master give up rather than wait, and
/// empty the input queue nothing will read: for teardown, once the child has
/// been stopped.
///
/// portable-pty's writer writes an EOT as it is dropped, a plain blocking
/// `write(2)`. When the application left more input unread than its queue
/// holds, which raw mode allows and which a send that gave up (#590) is the
/// ordinary report of, that queue never drains, and on Linux the write then
/// blocks with the child dead and reaped. Teardown drops the writer under the
/// lifecycle lock, so it hung there, and so did every spawn in the binary
/// after it (#628).
///
/// `O_NONBLOCK` belongs to the open file description, which every duplicate
/// of the master shares, so the EOT fails with `EAGAIN` instead of waiting.
/// That does not reach a call that is already asleep. The reader is asleep
/// in `poll(2)`, not in a read, and on Linux the writer waits for room before
/// it writes (`wait_for_room`), so `Drop` ends both by a flag. Elsewhere the
/// writer sleeps in its `write(2)`, and held its duplicate, and with it the
/// PTY, for the life of the process. So the slave is opened and its input
/// queue flushed: the flush makes room and the close wakes the sleeping
/// write (on Linux the close alone does, measured), which sees the flag and
/// returns, and the thread ends and closes its duplicate. Whoever could have
/// read that input is gone or about to be hung up, and the EOT now finds
/// room.
///
/// Neither step is a lifecycle edge: the master stays open throughout, and
/// the slave opened here is closed as a child's own descriptors are. A step
/// that fails leaves things as they were, which is no worse.
#[cfg(unix)]
fn unblock_teardown(master: &dyn portable_pty::MasterPty) {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    if let Some(fd) = master.as_raw_fd() {
        // SAFETY: `fd` is the live master descriptor, owned by `master` for
        // the whole call; F_GETFL and F_SETFL only read and set its status
        // flags.
        #[allow(unsafe_code)]
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags != -1 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
    }
    // O_NOCTTY, so the device cannot become this process's controlling
    // terminal; O_NONBLOCK, so the open cannot wait either.
    let slave = master.tty_name().and_then(|name| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(name)
            .ok()
    });
    if let Some(slave) = slave {
        // SAFETY: `slave` is an open descriptor for the whole call, and
        // tcflush touches no memory.
        #[allow(unsafe_code)]
        unsafe {
            libc::tcflush(slave.as_raw_fd(), libc::TCIFLUSH);
        }
    }
}

/// The count of unread input at which the note says "at least": what Linux's
/// line discipline keeps where a read can take it. n_tty's read buffer is
/// `N_TTY_BUF_SIZE`, 4096 bytes, of which it fills 4095, and the slave's
/// `FIONREAD` counts that buffer alone; input past it waits in the tty's
/// own buffers. Measured: a raw-mode program that read nothing was sent
/// 5,000 and 10,000 bytes, every one taken by the kernel and read by the
/// program later, and each count was 4095, which the note gave as all of
/// it. The note says "at least" at this count on every platform: a count
/// never exceeds what is unread, so it is never false, and only Linux's
/// count is known to stop here.
const UNREAD_COUNT_CAP: usize = 4095;

/// How many bytes sit in the terminal's input queue that the application
/// has not read: input it could read now and has not (#790).
///
/// The master cannot say: its `FIONREAD` counts the other direction, the
/// output waiting for the reader thread, and with 100 bytes queued both it
/// and `TIOCOUTQ` read 0, measured on Linux. The slave's `FIONREAD` counts
/// them, so the slave is opened by name for this one call, `O_NOCTTY` so it
/// cannot become this process's controlling terminal, and closed again.
/// termlens must hold no slave descriptor of its own, or the master would
/// never see the EOF every exit is read from; after the close it still
/// does, measured on Linux and held by `tests/drain.rs`. Like
/// `unblock_teardown`'s, this open is no lifecycle edge: the master stays
/// open throughout.
///
/// The count is what a read would return at once: in canonical mode the
/// complete lines, so a line still waiting for its Enter, which the
/// application cannot read yet, is not counted. A query reply the
/// application has not read is input too, and counted. It stops at what the
/// line discipline's read buffer holds, [`UNREAD_COUNT_CAP`] on Linux, where
/// more can be queued behind it.
///
/// Linux and macOS only, and `None` wherever the count cannot be had, so
/// that a platform that cannot measure it omits the note rather than
/// claiming a wrong count. Linux is measured. macOS answers `FIONREAD` on a
/// terminal from its input queues too (XNU's `ttnread`), and the test that
/// holds the count runs on CI's macOS leg; the other Unixes are not
/// measured, and say nothing. ConPTY keeps typed input on its own side of
/// the pipe, so Windows has no count to give.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn unread_input(master: &dyn portable_pty::MasterPty) -> Option<usize> {
    unread_on(&master.tty_name()?)
}

/// [`unread_input`] by the name of the slave, for the writer thread, which
/// has no master to ask.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn unread_on(slave: &Path) -> Option<usize> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    let slave = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(slave)
        .ok()?;
    // On Linux a kernel thread moves what was written to where a read finds
    // it, and until then the count is 0, as if all of it had been read. A
    // look with `poll` waits for that thread.
    #[cfg(target_os = "linux")]
    {
        use filedescriptor::{poll, pollfd, POLLIN};

        let fd = slave.as_raw_fd();
        let mut look = [pollfd {
            fd,
            events: POLLIN,
            revents: 0,
        }];
        let _ = poll(&mut look, Some(Duration::ZERO));
    }
    let mut queued: libc::c_int = 0;
    // SAFETY: `slave` is an open descriptor for the whole call, and
    // FIONREAD writes one `int` through the pointer, which points at one.
    #[allow(unsafe_code)]
    let rc = unsafe { libc::ioctl(slave.as_raw_fd(), libc::FIONREAD, &mut queued) };
    if rc != 0 {
        return None;
    }
    usize::try_from(queued).ok()
}

/// See the Linux and macOS [`unread_input`]: nothing measured here, so
/// nothing claimed.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn unread_input(_master: &dyn portable_pty::MasterPty) -> Option<usize> {
    None
}

impl Drop for Terminal {
    /// Kill and reap the child. No zombies, even when a test panics before
    /// `wait_exit`. The reader and writer threads end just after, and are
    /// never joined here.
    ///
    /// They end, and close the PTY, whoever still has it open (#917). A
    /// helper that left the program's group and kept its terminal is then
    /// hung up on, as by a terminal window that closes: its reads end and
    /// its writes fail with `EIO`.
    ///
    /// On Unix the whole process group the child leads is stopped: it is
    /// hung up, and whatever in it still runs 200 ms later is killed, a
    /// helper that ignores `SIGHUP` included (#714). On Linux so are the
    /// other groups of its session, such as the jobs of a shell (#835). So a
    /// program's `SIGHUP` handler has that long to save its state, whether
    /// the program is the child or a shell started it (#920), and so has a
    /// helper that the handler leaves the saving to (#1009). A stopped
    /// program is continued for that (#1000). A helper meant to outlive the
    /// terminal has to leave the session, with `setsid`.
    ///
    /// A program that this process may not signal, such as one that `sudo`
    /// started, is hung up by the end of its terminal instead (#1000). If it
    /// ignores that, it outlives the drop, which gives up after two seconds.
    ///
    /// Stopping the group takes the child unreaped, so after `wait_exit`, or
    /// where the kernel reaped the child itself (SIGCHLD ignored) before the
    /// drop, nothing is signalled: the group's id may be another process's by
    /// then. Where SIGCHLD is ignored and the hang-up itself ends the child,
    /// the kernel reaps it at once. What was there before the hang-up is
    /// killed all the same, because it keeps the id from being reused (#774).
    /// On Linux a helper that the program starts only as it is hung up is
    /// left alone then.
    ///
    /// Closing the master and writer descriptors runs under the
    /// process-wide PTY lifecycle lock: on macOS, letting a master close
    /// overlap a concurrent `openpty()` can revoke the *other* terminal's
    /// freshly recycled PTY device.
    /// Stopping the child comes first and outside it: this terminal's
    /// master is still open then, so its device cannot be recycled under
    /// anyone, and every spawn in the binary used to wait out the child's
    /// shutdown (#589).
    ///
    /// Nothing after the stop may block either: an application that left
    /// its input queue full would otherwise hold the lock forever (#628).
    ///
    /// The reap is bounded, at two seconds. A child that cannot be
    /// reaped is a bad outcome; a test binary that never exits — which an
    /// unbounded `wait` here produced whenever the child was wedged — is a
    /// worse one, and unlike the first it cannot even be diagnosed.
    fn drop(&mut self) {
        // Not reaped first, even when the child has exited: on Unix its
        // zombie is what keeps its process group's id safe to signal.
        let mut ending = None;
        if self.exit_status.is_none() && !self.reaped_elsewhere {
            ending = Ending::begin(self);
        }
        if let Some(ending) = ending.take_if(|ending| !ending.refused) {
            ending.finish(&mut self.child, &self.output_end);
        }
        // Not before the child has been stopped: on macOS its exit waits
        // for the reader to take in what it wrote. But before the queue is
        // flushed, which makes room: the writer thread would take that for
        // the application reading, and write on.
        self.dropped.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        if let Some(master) = &self.master {
            unblock_teardown(master.as_ref());
        }
        let lifecycle = pty_lifecycle_guard();
        // Both closes below are lifecycle edges, so both happen under the
        // lock (#589). Taking the PTY layer's writer out of the shared cell
        // closes its descriptor even though the reader thread keeps the
        // (now empty) cell alive.
        //
        // The lock itself, and why macOS needs it, is at `PTY_LIFECYCLE`.
        //
        // What orders them is `unblock_teardown` above, not each other. It
        // needs the master open, and it must come before the writer goes:
        // the PTY layer's writer writes an EOT as it is dropped, and that
        // write must not wait while this lock is held (#628). Between the
        // two closes themselves no order is needed. The writer, the master
        // and the reader and writer threads' handles are duplicates of one
        // open file description, so the device sees one close, whichever of
        // them goes last, and that is usually a thread's.
        //
        // Nothing here waits on those threads. The lock is taken by
        // `open_pty`, for an open and the spawn after it; by this drop; and
        // by `MasterDup::drop`, as the reader or the writer thread ends and
        // closes its duplicate. While it reads, the reader holds no lock at
        // all: this comment used to say the writer had to go first because
        // the reader polled the master under this lock, which it never did
        // (#707).
        drop(
            self.writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        drop(self.master.take());
        drop(lifecycle);
        if let Some(ending) = ending {
            // The kernel hangs the child up as the last copy of the master
            // closes. The reader's and the writer's are left, and both threads
            // take the lock to close them, so it was given back first. The
            // reader sees that the terminal was dropped. The writer waits for
            // input as long as there is a sender.
            self.write_tx = mpsc::channel().0;
            ending.finish(&mut self.child, &self.output_end);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::{
        cells_between, check_mouse_in_grid, check_size, history_note, paced_until, panic_detail,
        reader_loop, EmuState, ExitStatus, Graphics, Monitor, OutputEnd, ReadOnly, RecordingState,
        Responder, Scroll, ScrollChord, TerminalBuilder, Vt100Emulator, PACE_FROM,
    };
    use crate::emu::{Emulator, InputModes, KittyLoad, ModeState, MouseEncoding, Processed, Query};
    use crate::screen::{Cell, RowLog, Style, TermState};
    use crate::{Error, Screen};
    use std::time::{Duration, Instant};

    /// `docs/STABILITY.md` promises these four, so the numbers are written
    /// out here rather than taken from the constants (#998).
    #[test]
    fn the_builder_s_defaults_are_the_promised_ones() {
        let builder = TerminalBuilder::default();
        assert_eq!((builder.cols, builder.rows), (80, 24));
        assert_eq!(builder.timeout, Duration::from_secs(5));
        assert_eq!(builder.scrollback, 1000);
        assert!(!builder.env_clear, "the environment is inherited");
    }

    /// What `waitid` says of a child that has ended, in the words that
    /// `wait_exit` has for it (#996). A crash is not tried with a program:
    /// some systems show their user a report of each.
    #[cfg(unix)]
    #[test]
    fn a_child_that_was_only_looked_at_ended_as_wait_exit_says() {
        use super::ended_as;

        for code in [0, 1, 3, 127, 255] {
            let status = ended_as(libc::CLD_EXITED, code);
            assert_eq!(status.code(), u32::try_from(code).ok());
            assert_eq!(status.success(), code == 0);
            assert_eq!(status.to_string(), format!("exit code {code}"));
        }
        // Beginnings: macOS puts the number of the signal behind the name.
        for (code, signal, says) in [
            (libc::CLD_KILLED, libc::SIGKILL, "killed by signal: Killed"),
            (
                libc::CLD_DUMPED,
                libc::SIGSEGV,
                "killed by signal: Segmentation ",
            ),
            (libc::CLD_KILLED, libc::SIGABRT, "killed by signal: Abort"),
        ] {
            let status = ended_as(code, signal);
            assert_eq!(status.code(), None);
            assert!(!status.success());
            assert!(status.to_string().starts_with(says), "{status}");
        }
    }

    /// Windows reports a crash as an exit code with its first bit set, which
    /// is known by its hexadecimal form.
    #[test]
    fn the_exit_code_of_a_crash_on_windows_is_hexadecimal() {
        let says = |code| ExitStatus::from_pty(&portable_pty::ExitStatus::with_exit_code(code));
        assert_eq!(says(0xC000_0005).to_string(), "exit code 0xc0000005");
        assert_eq!(says(0x8000_0000).to_string(), "exit code 0x80000000");
        assert_eq!(says(0x7FFF_FFFF).to_string(), "exit code 2147483647");
        assert_eq!(says(0xC000_0005).code(), Some(0xC000_0005));
    }

    /// An evaluation that cost [`PACE_FROM`] or more puts the next off by as
    /// long again, and one that cost less does not, so an ordinary screen is
    /// asked after every read as before #854. A deadline closer than the
    /// cost is never passed unasked, and a wait with no evaluation yet looks
    /// at once.
    #[test]
    fn only_a_costly_evaluation_puts_the_next_one_off() {
        let ended = Instant::now();
        let far = ended + Duration::from_secs(60);
        let costly = PACE_FROM * 2;
        let cheap = PACE_FROM - Duration::from_micros(1);

        assert_eq!(paced_until(None, ended, far), None);
        assert_eq!(
            paced_until(Some((ended, costly)), ended + PACE_FROM, far),
            Some(ended + costly)
        );
        assert_eq!(
            paced_until(Some((ended, PACE_FROM)), ended, far),
            Some(ended + PACE_FROM)
        );
        assert_eq!(paced_until(Some((ended, cheap)), ended, far), None);
        // Once as long again has passed, the wait looks.
        assert_eq!(
            paced_until(Some((ended, costly)), ended + costly, far),
            None
        );
        // With the deadline nearer than the cost, the wait looks now rather
        // than let it pass unasked.
        assert_eq!(
            paced_until(Some((ended, costly)), ended, ended + costly),
            None
        );
    }

    /// Each asciicast event leaves the player's cursor where the frame had
    /// it, hidden when it was hidden (#646). A menu that hid its cursor and
    /// parked it at 1;1 replayed with a visible cursor after its last row.
    /// Replayed through vt100, as `asciinema play` would, the cursor must
    /// come out as the frame's.
    #[test]
    fn an_asciicast_event_carries_the_frames_cursor() {
        let frames = [
            "size: 10x3  cursor: hidden\nmenu\n> item",
            "size: 10x3  cursor: 1,4\nmenu\n> it",
            "size: 10x3  cursor: 2,9\nmenu\n\nbottom row",
        ];
        let recording = super::Recording {
            frames: frames
                .iter()
                .enumerate()
                .map(|(i, text)| {
                    let at = std::time::Duration::from_millis(100 * (i as u64 + 1));
                    (at, Screen::parse(text).expect("a frame"))
                })
                .collect(),
            dropped: 0,
            header: super::CastHeader {
                title: String::new(),
                term: "xterm-256color".into(),
                size: (10, 3),
                started: None,
            },
        };
        let cast = recording.to_asciicast();
        let events: Vec<&str> = cast.lines().skip(1).collect();
        assert_eq!(events.len(), frames.len(), "{cast}");
        assert!(
            events[0].ends_with("\\u001b[1;1H\\u001b[?25l\"]"),
            "the hidden cursor is parked and hidden: {}",
            events[0]
        );
        assert!(
            events[1].ends_with("\\u001b[2;5H\\u001b[?25h\"]"),
            "the visible one is placed and shown: {}",
            events[1]
        );
        let nz = |n: u16| std::num::NonZeroU16::new(n).expect("non-zero");
        let mut player = vt100::Parser::new(nz(3), nz(10), 0);
        for (event, (_, frame)) in events.iter().zip(recording.frames()) {
            let parsed: serde_json::Value = serde_json::from_str(event).expect("an event");
            let payload = parsed[2].as_str().expect("the output payload");
            player.process(payload.as_bytes());
            let (row, col, visible) = frame.cursor();
            assert_eq!(player.screen().cursor_position(), (row, col), "{event}");
            assert_eq!(player.screen().hide_cursor(), !visible, "{event}");
        }
    }

    /// An emulator that renders one line and then panics, so the reader's
    /// failure path can be exercised without waiting for a vt100 bug to
    /// come back (#211).
    struct PanickingEmulator {
        reads: usize,
    }

    impl PanickingEmulator {
        fn screen() -> Screen {
            let cells = vec![
                Cell::new("o".into(), Style::default(), false, false),
                Cell::new("k".into(), Style::default(), false, false),
            ];
            Screen::from_parts(2, 1, 0, 2, true, cells, TermState::default())
        }
    }

    impl Emulator for PanickingEmulator {
        fn process(&mut self, _bytes: &[u8]) -> Processed {
            // The worst case: it fails on first contact, before any wait has
            // taken a snapshot of its own. What the error carries then is the
            // grid the terminal was spawned with, which is still true.
            self.reads += 1;
            panic!("attempt to subtract with overflow");
        }
        fn snapshot(&self) -> Screen {
            assert_eq!(
                self.reads, 0,
                "the emulator must never be asked for a screen after it panicked"
            );
            Self::screen()
        }
        fn reported_position(&self) -> (u16, u16) {
            let (row, col, _) = Self::screen().cursor();
            (row, col)
        }
        fn size(&self) -> (u16, u16) {
            let (cols, rows) = Self::screen().size();
            (rows, cols)
        }
        fn mid_sequence(&self) -> bool {
            false
        }
        fn open_sequence(&self) -> Option<String> {
            None
        }
        fn in_sync_update(&self) -> bool {
            false
        }
        fn updates_begun(&self) -> u64 {
            0
        }
        fn keep_picture(&mut self) {}
        fn forget_picture(&mut self) {}
        fn picture_changed(&mut self, _whole: bool) -> bool {
            false
        }
        fn bells(&self) -> (u64, u64) {
            (0, 0)
        }
        fn drawn(&self) -> u64 {
            0
        }
        fn has_shown(&self) -> bool {
            false
        }
        fn input_modes(&self) -> InputModes {
            InputModes {
                mouse: crate::MouseMode::None,
                mouse_encoding: MouseEncoding::Legacy,
                bracketed_paste: false,
                application_cursor: false,
                new_line: false,
                focus_events: false,
            }
        }
        fn mode_state(&self, _mode: u32) -> ModeState {
            ModeState::NotRecognized
        }
        fn set_size(&mut self, _rows: u16, _cols: u16) {}
    }

    /// vt100 until the test arms it, then a panic on its next read, as a
    /// whole `Terminal` would meet one; every call that reaches it after
    /// that is counted (#702). Unix only, with the test that spawns `sh`.
    #[cfg(unix)]
    struct FaultyEmulator {
        inner: Box<dyn Emulator>,
        armed: Arc<std::sync::atomic::AtomicBool>,
        panicked: bool,
        late_calls: Arc<AtomicUsize>,
    }

    #[cfg(unix)]
    impl FaultyEmulator {
        fn called(&self) {
            if self.panicked {
                self.late_calls.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    #[cfg(unix)]
    impl Emulator for FaultyEmulator {
        fn process(&mut self, bytes: &[u8]) -> Processed {
            self.called();
            if self.armed.load(Ordering::SeqCst) {
                self.panicked = true;
                panic!("an injected emulator fault");
            }
            self.inner.process(bytes)
        }
        fn snapshot(&self) -> Screen {
            self.called();
            self.inner.snapshot()
        }
        fn reported_position(&self) -> (u16, u16) {
            self.called();
            self.inner.reported_position()
        }
        fn size(&self) -> (u16, u16) {
            self.called();
            self.inner.size()
        }
        fn mid_sequence(&self) -> bool {
            self.called();
            self.inner.mid_sequence()
        }
        fn open_sequence(&self) -> Option<String> {
            self.called();
            self.inner.open_sequence()
        }
        fn in_sync_update(&self) -> bool {
            self.called();
            self.inner.in_sync_update()
        }
        fn updates_begun(&self) -> u64 {
            self.called();
            self.inner.updates_begun()
        }
        fn frame_ends_ahead(&self, bytes: &[u8]) -> u64 {
            self.called();
            self.inner.frame_ends_ahead(bytes)
        }
        fn update_ends_in(&self, bytes: &[u8]) -> bool {
            self.called();
            self.inner.update_ends_in(bytes)
        }
        fn keep_picture(&mut self) {
            self.called();
            self.inner.keep_picture();
        }
        fn forget_picture(&mut self) {
            self.called();
            self.inner.forget_picture();
        }
        fn picture_changed(&mut self, whole: bool) -> bool {
            self.called();
            self.inner.picture_changed(whole)
        }
        fn bells(&self) -> (u64, u64) {
            self.called();
            self.inner.bells()
        }
        fn drawn(&self) -> u64 {
            self.called();
            self.inner.drawn()
        }
        fn has_shown(&self) -> bool {
            self.called();
            self.inner.has_shown()
        }
        fn input_modes(&self) -> InputModes {
            self.called();
            self.inner.input_modes()
        }
        fn mode_state(&self, mode: u32) -> ModeState {
            self.called();
            self.inner.mode_state(mode)
        }
        fn set_size(&mut self, rows: u16, cols: u16) {
            self.called();
            self.inner.set_size(rows, cols);
        }
    }

    /// Once the emulator has panicked it is never called again (#211), and
    /// that holds for `resize` and for the modes input is encoded with, not
    /// only for the waits. `resize` called `set_size` on it and returned
    /// `Ok`: the child was told 40x10 while `screen()` stayed 80x24, and a
    /// resize back to 80x24 was then skipped as a no-op (#702).
    #[cfg(unix)]
    #[test]
    fn after_an_emulator_panic_no_resize_or_input_reaches_it() {
        use std::time::Duration;

        let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let late_calls = Arc::new(AtomicUsize::new(0));
        let (arm, count) = (Arc::clone(&armed), Arc::clone(&late_calls));
        super::WRAP_EMULATOR.with(|wrap| {
            *wrap.borrow_mut() = Some(Box::new(move |inner| {
                Box::new(FaultyEmulator {
                    inner,
                    armed: arm,
                    panicked: false,
                    late_calls: count,
                })
            }));
        });
        let mut terminal = crate::Terminal::builder()
            .size(80, 24)
            .args(["-c", "printf '\\033[?2004hready'; read line; read line"])
            .spawn("sh")
            .expect("spawns");
        terminal
            .wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))
            .expect("the child enabled bracketed paste and said so");
        // The child is blocked in `read` and prints nothing more, so the
        // echo of this line is the emulator's next read, and it panics.
        armed.store(true, Ordering::SeqCst);
        terminal.send_str("go\r").expect("the child is reading");
        match terminal.wait_until_for(|s| s.contains("never"), Duration::from_secs(10)) {
            Err(Error::Emulator { detail, .. }) => {
                assert!(
                    detail.starts_with(concat!("an injected emulator fault (", file!(), ":")),
                    "{detail}"
                );
            }
            other => panic!("expected Error::Emulator, got {other:?}"),
        }

        // Input is encoded with the modes the emulator last reported.
        assert!(terminal.input_modes().bracketed_paste);
        match terminal.resize(40, 10) {
            Err(Error::Emulator { detail, screen }) => {
                assert!(
                    detail.starts_with(concat!("an injected emulator fault (", file!(), ":")),
                    "{detail}"
                );
                assert_eq!(screen.size(), (80, 24));
            }
            other => panic!("expected Error::Emulator, got {other:?}"),
        }
        assert_eq!(terminal.screen().size(), (80, 24));
        let pty = terminal
            .master
            .as_ref()
            .expect("master lives until drop")
            .get_size()
            .expect("the PTY's size");
        assert_eq!(
            (pty.cols, pty.rows),
            (80, 24),
            "the child was told a size the screen never took"
        );
        assert_eq!(
            late_calls.load(Ordering::SeqCst),
            0,
            "a call reached the emulator after it panicked"
        );
    }

    /// The next spawn on this thread gets a [`FaultyEmulator`], and the
    /// switch that arms it and the count of calls that reach it after it
    /// panicked.
    #[cfg(unix)]
    fn faulty_next_spawn() -> (Arc<std::sync::atomic::AtomicBool>, Arc<AtomicUsize>) {
        let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let late_calls = Arc::new(AtomicUsize::new(0));
        let (arm, count) = (Arc::clone(&armed), Arc::clone(&late_calls));
        super::WRAP_EMULATOR.with(|wrap| {
            *wrap.borrow_mut() = Some(Box::new(move |inner| {
                Box::new(FaultyEmulator {
                    inner,
                    armed: arm,
                    panicked: false,
                    late_calls: count,
                })
            }));
        });
        (armed, late_calls)
    }

    /// After an emulator panic, the error and `screen()` show the screen the
    /// test last saw (#775). They showed the last one *stored*, and only
    /// `screen()` stored one: here the `one` it took, though the wait after
    /// it had seen ` two` as well; with no `screen()` at all, the blank grid
    /// the terminal was spawned with.
    #[cfg(unix)]
    #[test]
    fn an_emulator_panic_freezes_the_screen_last_seen() {
        use std::time::Duration;

        let (armed, late_calls) = faulty_next_spawn();
        let mut t = crate::Terminal::builder()
            .size(40, 6)
            .args([
                "-c",
                "printf one; read line; printf ' two'; read line; read line",
            ])
            .spawn("sh")
            .expect("spawns");
        t.wait_until_for(|s| s.contains("one"), Duration::from_secs(10))
            .expect("the child printed one");
        assert!(t.screen().contains("one"));
        t.send_str("x\r").expect("the child is reading");
        t.wait_until_for(|s| s.contains("two"), Duration::from_secs(10))
            .expect("the child printed two");
        // The child is blocked in `read` and prints nothing more, so the
        // echo of this line is the emulator's next read, and it panics.
        armed.store(true, Ordering::SeqCst);
        t.send_str("go\r").expect("the child is reading");
        match t.wait_until_for(|s| s.contains("never"), Duration::from_secs(10)) {
            Err(Error::Emulator { screen, .. }) => assert!(
                screen.contains("one") && screen.contains("two"),
                "the error's screen is not the last one seen:\n{screen}"
            ),
            other => panic!("expected Error::Emulator, got {other:?}"),
        }
        let frozen = t.screen();
        assert!(
            frozen.contains("two"),
            "screen() after the panic:\n{frozen}"
        );
        assert_eq!(late_calls.load(Ordering::SeqCst), 0);
    }

    /// The same after `wait_frame`: a panic freezes a screen at least as new
    /// as the frame it returned (#775). Frames are not snapshots a wait
    /// takes, so the blank spawn grid was frozen here.
    #[cfg(unix)]
    #[test]
    fn an_emulator_panic_after_wait_frame_freezes_a_screen_as_new_as_its_frame() {
        use std::time::Duration;

        let (armed, late_calls) = faulty_next_spawn();
        let mut t = crate::Terminal::builder()
            .size(40, 6)
            .args([
                "-c",
                r"printf '\033[?2026hframe 1\033[?2026l'; read line; read line",
            ])
            .spawn("sh")
            .expect("spawns");
        t.wait_frame_for(|s| s.contains("frame 1"), Duration::from_secs(10))
            .expect("the child drew a frame");
        armed.store(true, Ordering::SeqCst);
        t.send_str("go\r").expect("the child is reading");
        match t.wait_until_for(|s| s.contains("never"), Duration::from_secs(10)) {
            Err(Error::Emulator { screen, .. }) => assert!(
                screen.contains("frame 1"),
                "the error's screen is older than the frame returned:\n{screen}"
            ),
            other => panic!("expected Error::Emulator, got {other:?}"),
        }
        assert_eq!(late_calls.load(Ordering::SeqCst), 0);
    }

    /// A program that has ended, and a helper of it that has the terminal
    /// open: the message names the helper, but not as long as termlens holds
    /// output that it has not drawn. That may be the program's last.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_helper_is_named_once_all_the_output_is_on_the_screen() {
        use std::time::Duration;

        let mut t = crate::Terminal::builder()
            .args([
                "-c",
                "sh -c 'trap \"\" HUP; echo up; sleep 30' & read line; exit 3",
            ])
            .spawn("sh")
            .expect("spawns");
        t.wait_until_for(|s| s.contains("up"), Duration::from_secs(10))
            .expect("the helper is up");
        t.send_str("\r").expect("the program is reading");
        while t.ended_note().is_empty() {
            std::thread::yield_now();
        }
        let shared = Arc::clone(&t.shared);
        let held = shared.take();
        // As if nothing had looked before.
        t.exit_watch = super::ExitWatch::new(Arc::clone(&t.shared));
        let ended = " — the program has ended: exit code 3";
        assert_eq!(
            t.ended_note(),
            format!("{ended}, and not all of its output is on the screen yet")
        );
        drop(held);
        let helper = format!("{ended}, and something it started still has the terminal open");
        assert_eq!(t.ended_note(), helper);
        // What the program wrote stays on the screen, whatever comes now.
        let _held = shared.take();
        assert_eq!(t.ended_note(), helper);
    }

    /// `Recorder::stop` after an emulator panic returns the panic, as
    /// every wait and `resize` do (#776). It said the application "never
    /// emitted a DEC 2026 synchronized update", though its frame came after
    /// the emulator stopped seeing anything; and with a frame recorded
    /// before the panic it returned `Ok`, a recording cut at the panic
    /// passing for a whole one.
    #[cfg(unix)]
    #[test]
    fn a_recording_across_an_emulator_panic_stops_with_the_panic() {
        use std::time::Duration;

        // A frame only after the panic, then one before it as well.
        for frame_first in [false, true] {
            let (armed, late_calls) = faulty_next_spawn();
            let mut t = crate::Terminal::builder()
                .size(40, 6)
                .args([
                    "-c",
                    r"read line; printf '\033[?2026hframe 1\033[?2026l'; read line; printf '\033[?2026hframe 2\033[?2026l'; read line",
                ])
                .spawn("sh")
                .expect("spawns");
            let recorder = t.record();
            if frame_first {
                t.send_str("a\r").expect("the child is reading");
                t.wait_frame_for(|s| s.contains("frame 1"), Duration::from_secs(10))
                    .expect("the child drew a frame");
            }
            // The echo of this line is the emulator's next read, and it
            // panics; the frame drawn after it is never seen.
            armed.store(true, Ordering::SeqCst);
            t.send_str("go\r").expect("the child is reading");
            match t.wait_until_for(|s| s.contains("never"), Duration::from_secs(10)) {
                Err(Error::Emulator { .. }) => {}
                other => panic!("expected Error::Emulator, got {other:?}"),
            }
            match recorder.stop() {
                Err(Error::Emulator { detail, .. }) => {
                    assert!(
                        detail.starts_with(concat!("an injected emulator fault (", file!(), ":")),
                        "{detail}"
                    );
                }
                other => {
                    panic!("frame first: {frame_first}: expected Error::Emulator, got {other:?}")
                }
            }
            // One begun since, which no read comes after, says so too.
            let late = t.record().stop();
            assert!(
                matches!(late, Err(Error::Emulator { .. })),
                "frame first: {frame_first}: {late:?}"
            );
            assert_eq!(late_calls.load(Ordering::SeqCst), 0);
        }
    }

    /// vt100, counting the snapshots taken of it and the bytes it has
    /// applied, and taking its time.
    struct CountingEmulator {
        inner: Box<dyn Emulator>,
        snapshots: Arc<AtomicUsize>,
        applied: Arc<AtomicUsize>,
        /// How long each call to `process` takes, on top.
        pace: Duration,
    }

    impl Emulator for CountingEmulator {
        fn process(&mut self, bytes: &[u8]) -> Processed {
            std::thread::sleep(self.pace);
            let processed = self.inner.process(bytes);
            self.applied.fetch_add(processed.consumed, Ordering::SeqCst);
            processed
        }
        fn snapshot(&self) -> Screen {
            self.snapshots.fetch_add(1, Ordering::SeqCst);
            self.inner.snapshot()
        }
        fn reported_position(&self) -> (u16, u16) {
            self.inner.reported_position()
        }
        fn size(&self) -> (u16, u16) {
            self.inner.size()
        }
        fn mid_sequence(&self) -> bool {
            self.inner.mid_sequence()
        }
        fn open_sequence(&self) -> Option<String> {
            self.inner.open_sequence()
        }
        fn in_sync_update(&self) -> bool {
            self.inner.in_sync_update()
        }
        fn updates_begun(&self) -> u64 {
            self.inner.updates_begun()
        }
        fn frame_ends_ahead(&self, bytes: &[u8]) -> u64 {
            self.inner.frame_ends_ahead(bytes)
        }
        fn update_ends_in(&self, bytes: &[u8]) -> bool {
            self.inner.update_ends_in(bytes)
        }
        fn keep_picture(&mut self) {
            self.inner.keep_picture();
        }
        fn forget_picture(&mut self) {
            self.inner.forget_picture();
        }
        fn picture_changed(&mut self, whole: bool) -> bool {
            self.inner.picture_changed(whole)
        }
        fn bells(&self) -> (u64, u64) {
            self.inner.bells()
        }
        fn drawn(&self) -> u64 {
            self.inner.drawn()
        }
        fn has_shown(&self) -> bool {
            self.inner.has_shown()
        }
        fn input_modes(&self) -> InputModes {
            self.inner.input_modes()
        }
        fn mode_state(&self, mode: u32) -> ModeState {
            self.inner.mode_state(mode)
        }
        fn ansi_mode_state(&self, mode: u32) -> ModeState {
            self.inner.ansi_mode_state(mode)
        }
        fn set_size(&mut self, rows: u16, cols: u16) {
            self.inner.set_size(rows, cols);
        }
    }

    /// `record` and `resize` read the grid's size without building a
    /// snapshot of it. Each built one under the lock the reader needs, to
    /// read two numbers, which took 600 ms at 1000x1000 in a debug build. A
    /// snapshot is cached until the grid changes, and a resize changes it, so
    /// the second resize and the recorder after it each found no snapshot to
    /// reuse and built one.
    #[cfg(unix)]
    #[test]
    fn record_and_resize_build_no_snapshot_to_read_the_size() -> crate::Result<()> {
        use std::time::Duration;

        let snapshots = counting_next_spawn();
        let mut t = crate::Terminal::builder()
            .size(40, 10)
            .timeout(Duration::from_secs(10))
            .args(["-c", "stty -echo; printf ready; exec sleep 60"])
            .spawn("sh")?;
        t.wait_until(|s| s.contains("ready"))?;
        let before = snapshots.load(Ordering::SeqCst);
        t.resize(50, 12)?;
        t.resize(60, 14)?;
        let recorder = t.record();
        assert_eq!(
            snapshots.load(Ordering::SeqCst),
            before,
            "a snapshot was built to read the size"
        );
        drop(recorder);
        assert_eq!(t.screen().size(), (60, 14));
        Ok(())
    }

    /// Nor does a mouse call, which needs the size to check its position
    /// against (#945). Each built a snapshot under the lock the reader needs
    /// if anything had been drawn since the last, so a click at 1000x1000
    /// took half a second in a debug build.
    #[cfg(unix)]
    #[test]
    fn mouse_calls_build_no_snapshot_to_read_the_size() -> crate::Result<()> {
        use crate::{MouseButton, Scroll};

        let snapshots = counting_next_spawn();
        let mut t = crate::Terminal::builder()
            .size(40, 10)
            .timeout(Duration::from_secs(10))
            .args([
                "-c",
                "stty raw -echo; printf '\\033[?1003h\\033[?1006hready'; exec sleep 60",
            ])
            .spawn("sh")?;
        t.wait_until(|s| s.contains("ready"))?;
        // As after any redraw: with nothing new, the last snapshot built is
        // served again.
        let redrawn = |t: &crate::Terminal| t.shared.mutate(super::EmuState::touch);
        let before = snapshots.load(Ordering::SeqCst);
        redrawn(&t);
        t.click(1, 1)?;
        redrawn(&t);
        t.drag(MouseButton::Left, 1, 1, 3, 1)?;
        redrawn(&t);
        t.mouse_move(2, 2)?;
        redrawn(&t);
        t.mouse_down(MouseButton::Left, 2, 2)?;
        redrawn(&t);
        t.mouse_up(MouseButton::Left, 2, 2)?;
        redrawn(&t);
        t.scroll(2, 2, Scroll::Down)?;
        redrawn(&t);
        assert!(t.click(40, 1).is_err(), "past the last column");
        assert_eq!(
            snapshots.load(Ordering::SeqCst),
            before,
            "a snapshot was built to read the size"
        );
        Ok(())
    }

    /// The next spawn on this thread counts the snapshots taken of its
    /// emulator here.
    #[cfg(unix)]
    fn counting_next_spawn() -> Arc<AtomicUsize> {
        slowing_next_spawn(Duration::ZERO)
    }

    /// The same, for an emulator that takes `pace` over each read.
    #[cfg(unix)]
    fn slowing_next_spawn(pace: Duration) -> Arc<AtomicUsize> {
        let snapshots = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&snapshots);
        super::WRAP_EMULATOR.with(|wrap| {
            *wrap.borrow_mut() = Some(Box::new(move |inner| {
                Box::new(CountingEmulator {
                    inner,
                    snapshots: count,
                    applied: Arc::default(),
                    pace,
                })
            }));
        });
        snapshots
    }

    /// `wait_exit` returns as the output ends, and not at some later look
    /// (#921). The wait for the end slept through it, so whenever the reader
    /// was not done as the child was reaped, as after these lines, it took
    /// 50 ms: in a suite, once for every program.
    #[cfg(unix)]
    #[test]
    fn wait_exit_returns_as_the_output_ends() -> crate::Result<()> {
        let mut late = Vec::new();
        for _ in 0..9 {
            let mut t = crate::Terminal::builder()
                .timeout(Duration::from_secs(10))
                .args([
                    "-c",
                    "i=0; while [ $i -lt 200 ]; do echo line $i; i=$((i + 1)); done",
                ])
                .spawn("sh")?;
            assert!(t.wait_exit()?.success());
            // The end of the output is the last thing that happened.
            late.push(t.shared.lock().last_activity.elapsed());
        }
        // One wake-up can be late on a busy machine, and one program's output
        // can have ended before it was reaped.
        late.sort_unstable();
        assert!(late[2] < Duration::from_millis(25), "{late:?}");
        Ok(())
    }

    /// A wait for the exit whose time is up with output still on its way to
    /// the screen is `Ok`, and leaves the rest of it to the next one (#921).
    /// That one returned at once, with the same part of the output on the
    /// screen. Linux holds these 14,000 bytes for a program that has ended,
    /// and they come in four reads, each half a second's work.
    #[cfg(unix)]
    #[test]
    fn a_wait_exit_cut_short_leaves_the_rest_to_the_next() -> crate::Result<()> {
        slowing_next_spawn(Duration::from_millis(500));
        let mut t = crate::Terminal::builder()
            .timeout(Duration::from_secs(60))
            .args([
                "-c",
                "head -c 14000 /dev/zero | tr '\\0' x; echo; echo THE END",
            ])
            .spawn("sh")?;
        while t.wait_exit_for(Duration::from_millis(20)).is_err() {}
        assert!(t.wait_exit()?.success());
        let screen = t.screen();
        assert!(screen.contains("THE END"), "{screen}");
        Ok(())
    }

    /// An application that scrolls `lines` rows before each of its DEC 2026
    /// updates, on 80 columns.
    #[derive(Debug)]
    struct Scrolled {
        rows: u16,
        lines: usize,
        updates: usize,
        scrollback: usize,
        styled: bool,
        /// Whether the grid is 20 rows taller for every other update.
        resized: bool,
    }

    impl Scrolled {
        /// Record it with room for 1,000 cells an update, about half of what
        /// the grids alone are, and check the budget against what the
        /// recording holds: its grids, and the history rows that go with it.
        /// A row the terminal has too outlives it.
        fn check(&self) {
            use std::collections::HashMap;
            use std::fmt::Write as _;
            use std::sync::Weak;

            let budget = 1000 * self.updates;
            let capture = crate::graphics::DEFAULT_CAPTURE;
            let mut emu = Vt100Emulator::new(self.rows, 80, self.scrollback, capture, self.styled);
            let mut recording = RecordingState::new(budget, capture);
            let mut seen: HashMap<*const u8, Weak<str>> = HashMap::new();
            for n in 0..self.updates {
                if self.resized {
                    emu.set_size(self.rows + if n % 2 == 0 { 20 } else { 0 }, 80);
                }
                let mut wire = String::from("\x1b[?2026h");
                for i in 0..self.lines {
                    write!(wire, "line {i:05} of update {n:03} {:>50}\r\n", "x").unwrap();
                }
                wire.push_str("\x1b[?2026l");
                let mut rest = wire.as_bytes();
                while !rest.is_empty() {
                    rest = &rest[emu.process(rest).consumed..];
                }
                let frame = emu.snapshot();
                for row in frame.history_text().iter() {
                    seen.insert(row.as_ptr(), Arc::downgrade(row));
                }
                recording.push(frame);
            }
            let alive = || seen.values().filter(|row| row.strong_count() > 0).count();
            let (frames, dropped) = (recording.frames.len(), recording.dropped);
            let counted = recording.cells;
            let sizes = recording.frames.iter().map(|(_, frame)| frame.size());
            let grids: usize = sizes.map(|(c, r)| usize::from(c) * usize::from(r)).sum();
            let before = alive();
            drop(recording);
            let only_here = before - alive();
            // 75 characters and the four words around them, in cells of 48
            // bytes, and 80 cells besides where the styles are kept.
            let row = 3 + if self.styled { 80 } else { 0 };
            let held = grids + only_here * row;

            let what = format!("{self:?}: {frames} frames, {only_here} rows only they hold");
            assert!(held <= budget, "{what}: {held} cells held of {budget}");
            assert!(frames > 1 && dropped > 0, "{what}");
            assert_eq!(frames as u64 + dropped, self.updates as u64, "{what}");
            if self.resized {
                assert!(counted >= held, "{what}: {counted} counted of {held}");
            } else {
                assert_eq!(counted, held, "{what}");
            }
            // And no frame was dropped that there was room for: with its
            // grid, and the rows let go of since the one after it, which go
            // 256 at a time.
            let rows = self.lines.min(self.scrollback) + 256;
            let next = 80 * usize::from(self.rows + 20) + rows * row;
            assert!(counted + next > budget, "{what}: only {counted} counted");
        }
    }

    /// The history rows that only a recording still holds count against its
    /// budget (#922). A frame holds the history as it was, so of an
    /// application that scrolls the frames kept all it had ever scrolled off,
    /// past any budget: with styles, 80 cells a row.
    #[test]
    fn a_recording_is_held_to_its_budget_by_the_history_it_keeps() {
        for styled in [false, true] {
            Scrolled {
                rows: 24,
                lines: 200,
                updates: 100,
                scrollback: 1000,
                styled,
                resized: false,
            }
            .check();
        }
    }

    /// Each row once, however the frames share the history: with more rows
    /// between two frames than it has room for, with a history that ends in
    /// the middle of a chunk, and with resizes that take rows back out of it.
    #[test]
    fn a_history_row_is_counted_while_only_a_recording_holds_it() {
        for (lines, scrollback, resized) in [(100, 10, false), (40, 300, false), (40, 300, true)] {
            for styled in [false, true] {
                Scrolled {
                    rows: 24,
                    lines,
                    updates: 40,
                    scrollback,
                    styled,
                    resized,
                }
                .check();
            }
        }
    }

    /// A recording that ended is off the terminal's list by the next one,
    /// with no read in between, so they cannot add up on a quiet terminal.
    #[cfg(unix)]
    #[test]
    fn ended_recordings_do_not_add_up() -> crate::Result<()> {
        let mut t = crate::Terminal::builder()
            .args(["-c", "stty -echo; printf ready; exec sleep 60"])
            .spawn("sh")?;
        t.wait_until(|s| s.contains("ready"))?;
        for _ in 0..10 {
            drop(t.record());
        }
        let _kept = t.record();
        assert_eq!(t.shared.lock().recorders.len(), 1);
        Ok(())
    }

    /// The snapshot of a frame the ring evicts before the read that
    /// completed it ends is not built (#900): a read holding hundreds of
    /// frames built a whole-grid snapshot of each under the state lock, and
    /// on a large grid held it for seconds. The newest frames are still
    /// offered, in order, and a recorder still gets every frame. One that
    /// was dropped wants none.
    #[cfg(unix)]
    #[test]
    fn frames_a_read_evicts_build_no_snapshot() {
        use std::time::Duration;

        const FRAMES: usize = 300;
        // One printf: the format is applied to each argument, so the
        // frames come in as few reads as the shell flushes them in.
        let script = format!(
            "read line; printf '\\033[?2026h\\033[Hframe %d.\\033[?2026l' $(seq 1 {FRAMES}); read line"
        );
        for record in [false, true] {
            let snapshots = counting_next_spawn();
            let mut t = crate::Terminal::builder()
                .size(40, 6)
                .args(["-c", &script])
                .spawn("sh")
                .expect("spawns");
            // Begun either way, and dropped at once where it is not kept.
            let recorder = record.then_some(t.record());
            t.send_str("go\r").expect("the child is reading");
            t.wait_until_for(|s| s.repaints() == FRAMES as u64, Duration::from_secs(10))
                .expect("every frame completed");
            let taken = snapshots.load(Ordering::SeqCst);
            if record {
                assert!(
                    taken >= FRAMES,
                    "{taken} snapshots for {FRAMES} recorded frames"
                );
                let recording = recorder.expect("recording").stop().expect("stops");
                assert_eq!(recording.len(), FRAMES);
            } else {
                assert!(
                    taken < FRAMES / 3,
                    "{taken} snapshots for {FRAMES} frames, most of them evicted at once"
                );
            }
            // The newest frames are kept, oldest first.
            let newest = format!("frame {}.", FRAMES - super::FRAME_HISTORY + 1);
            let frame = t
                .wait_frame_for(|s| s.contains("frame"), Duration::from_secs(10))
                .expect("the ring holds frames");
            assert!(frame.contains(&newest), "{frame}");
            assert_eq!(frame.repaints(), (FRAMES - super::FRAME_HISTORY + 1) as u64);
            let last = format!("frame {FRAMES}.");
            t.wait_frame_for(|s| s.contains(&last), Duration::from_secs(10))
                .expect("the last frame is offered");
            t.send_str("x\r").expect("the child is reading");
        }
    }

    fn panicking_state() -> Monitor<EmuState> {
        Monitor::new(EmuState::new(
            Box::new(PanickingEmulator { reads: 0 }),
            Responder {
                respond: false,
                background: (0, 0, 0),
                foreground: (0, 0, 0),
                cell_size: None,
                graphics: Graphics::default(),
                term_name: "xterm-256color".into(),
            },
            Arc::new(AtomicUsize::new(0)),
        ))
    }

    /// A responder simulating kitty graphics, for asking `answer` directly.
    fn kitty_responder() -> EmuState {
        EmuState::new(
            Box::new(super::Vt100Emulator::new(
                4,
                20,
                0,
                crate::graphics::DEFAULT_CAPTURE,
                false,
            )),
            Responder {
                respond: true,
                background: (0, 0, 0),
                foreground: (255, 255, 255),
                cell_size: None,
                graphics: Graphics::Kitty,
                term_name: "xterm-256color".into(),
            },
            Arc::new(AtomicUsize::new(0)),
        )
    }

    fn kitty_query(id: Option<u32>, quiet: u32) -> crate::emu::Query {
        kitty_query_of(id, None, None, quiet, KittyLoad::Loaded)
    }

    /// The issue's program, as the responder sees it: eight unanswered
    /// DSRs in one read, output in the next, and `CSI > q` there, which it
    /// blocks on. The ninth shape was past the bound, so the note named the
    /// eight it had moved past, hid `^[[>q` in "and 1 more" and said the
    /// queries were probably not the cause (#690).
    #[test]
    fn the_query_after_the_last_output_is_named_as_the_cause() {
        let mut state = kitty_responder();
        state.respond = false;
        state.reads = 1;
        for n in [15, 25, 26, 53, 55, 56, 62, 63] {
            state.note_unanswered(format!("^[[?{n}n"));
        }
        state.reads = 2;
        state.note_unanswered("^[[>q".into());
        let note = state.query_note();
        assert!(
            note.contains("queried the terminal (^[[>q) and received no answer; if it is blocked"),
            "{note}"
        );
        assert!(note.contains("this is the cause"), "{note}");
        assert!(!note.contains("more"), "{note}");
    }

    /// "and N more" counts shapes, not queries: the ninth sent five times
    /// made it "and 5 more" (#690). Two shapes past the bound, one asked
    /// three times, are one named (the most recent) and one more.
    #[test]
    fn past_the_bound_distinct_shapes_are_counted_once() {
        let mut state = kitty_responder();
        state.respond = false;
        state.reads = 1;
        for n in 1..=8 {
            state.note_unanswered(format!("^[[?{n}0n"));
        }
        for _ in 0..3 {
            state.note_unanswered("^[[>q".into());
            state.note_unanswered("^[[14t".into());
        }
        let note = state.query_note();
        assert!(note.contains("^[[14t, ^[[?10n,"), "{note}");
        assert!(note.contains("^[[?80n, and 1 more)"), "{note}");
        assert!(!note.contains("^[[>q"), "{note}");
        // The application moved past all of them, and the most recent too.
        state.reads = 2;
        let note = state.query_note();
        assert!(note.contains("^[[?80n, ^[[14t, and 1 more)"), "{note}");
        assert!(note.contains("probably not why"), "{note}");
    }

    /// A kitty query with `i=`, `I=`, `p=` and `q=` as given, whose data
    /// kitty's loader made `load` of.
    fn kitty_query_of(
        id: Option<u32>,
        number: Option<u32>,
        placement: Option<u32>,
        quiet: u32,
        load: KittyLoad,
    ) -> crate::emu::Query {
        crate::emu::Query::KittyGraphics {
            id,
            number,
            placement,
            quiet,
            load,
            shape: format!("^[_Ga=q,i={id:?},I={number:?},q={quiet}^[\\"),
        }
    }

    /// kitty answers `a=q` with `i=31;OK` (the protocol's "Querying support
    /// and available transmission mediums").
    #[test]
    fn a_kitty_query_with_an_id_is_answered_ok() {
        let mut state = kitty_responder();
        assert_eq!(
            state.answer(&kitty_query(Some(31), 0)).as_deref(),
            Some(&b"\x1b_Gi=31;OK\x1b\\"[..])
        );
    }

    /// No `i=` (or `I=` alone, which reaches here as no id): kitty reports
    /// "Query graphics command without image id" and, with no id to send
    /// the error to, replies nothing (#639). termlens answered `i=0;OK`.
    /// Named instead, since an application waiting on it waits for ever.
    #[test]
    fn a_kitty_query_without_an_id_gets_no_reply_as_from_kitty() {
        for id in [None, Some(0)] {
            let mut state = kitty_responder();
            assert_eq!(state.answer(&kitty_query(id, 0)), None, "{id:?}");
            assert_eq!(state.unanswered.len(), 1, "named: {id:?}");
        }
    }

    /// `q=1` suppresses an `OK` (#639). Asked for, so not named either.
    #[test]
    fn a_kitty_query_with_q_1_gets_no_ok() {
        let mut state = kitty_responder();
        assert_eq!(state.answer(&kitty_query(Some(31), 1)), None);
        assert!(state.unanswered.is_empty(), "{:?}", state.unanswered);
    }

    /// `q=2` suppresses every reply (#639), with an id or without one.
    #[test]
    fn a_kitty_query_with_q_2_gets_no_reply_at_all() {
        for id in [Some(31), None] {
            let mut state = kitty_responder();
            assert_eq!(state.answer(&kitty_query(id, 2)), None, "{id:?}");
            assert!(state.unanswered.is_empty(), "{:?}", state.unanswered);
        }
    }

    /// A command naming both an image id and an image number is refused
    /// before kitty looks at anything else, and the refusal echoes the
    /// command's keys: `grman_handle_command` opens with "Must not specify
    /// both image id and image number" and `finish_command_response(g,
    /// false)` (kitty 0.49 `graphics.c`) (#672). termlens answered `OK`. An
    /// error, so `q=1` does not silence it and `q=2` does.
    #[test]
    fn a_kitty_query_naming_both_ids_is_refused_with_einval() {
        let refusal = |keys: &str| {
            format!("\x1b_G{keys};EINVAL:Must not specify both image id and image number\x1b\\")
                .into_bytes()
        };
        let answer = |number, placement, quiet| {
            let mut state = kitty_responder();
            let reply = state.answer(&kitty_query_of(
                Some(31),
                number,
                placement,
                quiet,
                KittyLoad::Loaded,
            ));
            assert!(state.unanswered.is_empty(), "{:?}", state.unanswered);
            reply
        };
        assert_eq!(answer(Some(7), None, 0), Some(refusal("i=31,I=7")));
        assert_eq!(answer(Some(7), None, 1), Some(refusal("i=31,I=7")));
        assert_eq!(answer(Some(7), None, 2), None);
        // A placement id is echoed too, and an `I=0` is no image number.
        assert_eq!(answer(Some(7), Some(3), 0), Some(refusal("i=31,I=7,p=3")));
        assert_eq!(
            answer(Some(0), None, 0),
            Some(b"\x1b_Gi=31;OK\x1b\\".to_vec())
        );
    }

    /// Sent to a load whose image kitty had already removed, a query is
    /// refused: `handle_add_command` aborts with `EILSEQ` and the error goes
    /// to the query's id (#672). Only `q=2` silences an error.
    #[test]
    fn a_kitty_query_sent_to_a_removed_image_gets_eilseq() {
        let refusal =
            &b"\x1b_Gi=31;EILSEQ:More payload loading refers to non-existent image\x1b\\"[..];
        for (quiet, reply) in [(0, Some(refusal)), (1, Some(refusal)), (2, None)] {
            let mut state = kitty_responder();
            let query = kitty_query_of(Some(31), None, None, quiet, KittyLoad::Gone);
            assert_eq!(state.answer(&query).as_deref(), reply, "q={quiet}");
        }
    }

    /// What kitty refuses on the escape alone is answered in kitty's words
    /// (`handle_add_command` and `initialize_load_data`, #841, #940), and
    /// only `q=2` silences an error.
    #[test]
    fn a_kitty_query_kitty_refuses_gets_its_error() {
        use crate::emu::KittyRefusal::{Format, LargeFile, NoSize, TooLarge};
        for (refusal, error) in [
            (
                TooLarge,
                "Image too large, width or height greater than 10000",
            ),
            (NoSize, "Zero width/height not allowed"),
            (LargeFile, "PNG data size too large"),
            (Format(99), "Unknown image format: 99"),
        ] {
            let reply = format!("\x1b_Gi=31;EINVAL:{error}\x1b\\").into_bytes();
            for (quiet, reply) in [(0, Some(&reply)), (1, Some(&reply)), (2, None)] {
                let mut state = kitty_responder();
                let load = KittyLoad::Refused(refusal);
                let query = kitty_query_of(Some(31), None, None, quiet, load);
                assert_eq!(state.answer(&query).as_ref(), reply, "q={quiet}");
            }
        }
    }

    /// A query whose data joined a load still waiting for chunks has no
    /// data loaded and no error, and kitty's `finish_command_response`
    /// sends nothing for that (#672). Named, as an unanswered question is,
    /// unless `q=` asked for silence.
    #[test]
    fn a_kitty_query_whose_load_waits_for_more_gets_no_reply() {
        for (quiet, named) in [(0, 1), (1, 0), (2, 0)] {
            let mut state = kitty_responder();
            let query = kitty_query_of(Some(31), None, None, quiet, KittyLoad::Pending);
            assert_eq!(state.answer(&query), None, "q={quiet}");
            assert_eq!(state.unanswered.len(), named, "q={quiet}");
        }
    }

    /// A waiter that first sees the screen a query was drawn on finds the
    /// query's reply already queued for the writer, so whatever it types in
    /// response is queued behind the reply — as a terminal answers a query
    /// before it shows anything that followed it (#591). The predicate here
    /// runs under the state lock at every observation, which is when a
    /// waiter would decide to type. The reply used to be queued after the
    /// lock was released, so the window is a few instructions wide: this
    /// pins the order rather than hunting the race.
    #[test]
    fn a_query_s_reply_is_queued_before_its_screen_can_be_seen() {
        use std::sync::mpsc;
        use std::time::Duration;

        let shared = Arc::new(Monitor::new(EmuState::new(
            Box::new(super::Vt100Emulator::new(
                4,
                20,
                0,
                crate::graphics::DEFAULT_CAPTURE,
                false,
            )),
            Responder {
                respond: true,
                background: (0, 0, 0),
                foreground: (255, 255, 255),
                cell_size: None,
                graphics: Graphics::default(),
                term_name: "xterm-256color".into(),
            },
            Arc::new(AtomicUsize::new(0)),
        )));
        let (tx, rx) = mpsc::channel::<super::WriteRequest>();
        let reader_shared = Arc::clone(&shared);
        let reader = std::thread::spawn(move || {
            reader_loop(
                Box::new(ReadOnly(std::io::Cursor::new(b"ready\x1b[6n".to_vec()))),
                &reader_shared,
                &tx,
                &AtomicUsize::new(0),
                &AtomicUsize::new(0),
                &OutputEnd::default(),
            );
        });
        let mut state = shared.lock();
        while !state.build_snapshot().contains("ready") {
            state = shared.wait_timeout(state, Duration::from_millis(50));
        }
        let reply = rx
            .try_recv()
            .expect("the screen showed the query before its reply was queued");
        assert_eq!(reply.bytes, b"\x1b[1;6R");
        drop(state);
        reader.join().expect("the reader ends at EOF");
    }

    /// What `reads` come to, read one after the other from a Windows console
    /// that has just been opened: the screen, what was typed in reply, and
    /// what a wait that runs out would say of questions.
    fn through_a_console(respond: bool, reads: &[&[u8]]) -> (Screen, Vec<u8>, String) {
        struct Reads(std::collections::VecDeque<Vec<u8>>);

        impl std::io::Read for Reads {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let read = self.0.pop_front().unwrap_or_default();
                buf[..read.len()].copy_from_slice(&read);
                Ok(read.len())
            }
        }

        let mut state = kitty_responder();
        state.respond = respond;
        state.console = super::Console::starting();
        let shared = Monitor::new(state);
        let (tx, rx) = std::sync::mpsc::channel::<super::WriteRequest>();
        let reads = reads.iter().map(|read| read.to_vec()).collect();
        let nothing = AtomicUsize::new(0);
        reader_loop(
            Box::new(ReadOnly(Reads(reads))),
            &shared,
            &tx,
            &nothing,
            &nothing,
            &OutputEnd::default(),
        );
        let state = shared.lock();
        let replies = rx.try_iter().flat_map(|reply| reply.bytes).collect();
        (state.build_snapshot(), replies, state.query_note())
    }

    /// The console's questions are answered, also where the program's are
    /// not to be, and nothing that it says for itself reads as something the
    /// program said (#978).
    #[test]
    fn what_a_console_says_for_itself_is_not_the_program_s() {
        let newer: [&[u8]; 3] = [
            b"\x1b[1t",
            b"\x1b[6n\x1b[c\x1b[?1004h\x1b[?9001h",
            b"\x1b[1;1Hhello",
        ];
        let drawing: [&[u8]; 2] = [
            b"\x1b[6n",
            b"\x1b[m\x1b]0;C:\\Windows\\system32\\cmd.exe\x07\x1b[?25hhello",
        ];
        for respond in [true, false] {
            let (screen, replies, note) = through_a_console(respond, &newer);
            assert_eq!(screen.row_text(0).trim_end(), "hello");
            assert_eq!(replies, b"\x1b[1;1R\x1b[?62;22c", "respond: {respond}");
            assert_eq!(note, "", "respond: {respond}");
            assert!(!screen.focus_events());
            assert!(
                screen.unsupported().is_empty(),
                "{:?}",
                screen.unsupported()
            );

            let (screen, replies, note) = through_a_console(respond, &drawing);
            assert_eq!(screen.row_text(0).trim_end(), "hello");
            assert_eq!(replies, b"\x1b[1;1R", "respond: {respond}");
            assert_eq!(note, "", "respond: {respond}");
            assert_eq!(screen.title(), "");
        }
    }

    /// Windows' own console on Windows Server 2022 ends a row that it drew
    /// to the edge with an erase, and goes on with the next row. termlens
    /// took the erase as xterm does, which has the cursor on the last column
    /// still: the row lost its last cell, and the next one began there. And
    /// that console erases in reverse where the program wrote spaces in
    /// reverse. xterm erases in colours only, so the highlight ended with its
    /// text (#978). What a program writes itself is for a terminal like
    /// xterm, and means what it does there.
    #[test]
    fn an_erase_from_a_console_that_draws_is_not_xterm_s() {
        // As the console sends it, on a screen of 20 columns: the first row
        // is highlighted to the edge, and then the second one is.
        let drawn = "\x1b[7m> one               \x1b[K\x1b[27m  two               \x1b[K";
        let moved = "\x1b[1;1H  one               \x1b[K\x1b[7m> two               \x1b[K\x1b[27m";
        // All but the last column of the first row, as the program wrote it.
        let back = "\x1b[1;1H\x1b[7m> one\x1b[14X\x1b[27m";
        let title = "\x1b[m\x1b]0;C:\\Windows\\system32\\cmd.exe\x07\x1b[?25h";
        let styles = |screen: &Screen| {
            let styled = screen.with_styles().to_string();
            styled.split_once("styles:\n").expect("styles").1.to_owned()
        };

        let first = format!("{title}{drawn}");
        let own: [&[u8]; 2] = [b"\x1b[6n", first.as_bytes()];
        let (screen, ..) = through_a_console(true, &own);
        assert_eq!(screen.text(), "> one\n  two\n\n");
        assert_eq!(styles(&screen), "0: 0-19 reverse");
        let (screen, ..) = through_a_console(true, &[own[0], own[1], moved.as_bytes()]);
        assert_eq!(screen.text(), "  one\n> two\n\n");
        assert_eq!(styles(&screen), "1: 0-19 reverse");
        let (screen, ..) = through_a_console(true, &[own[0], own[1], back.as_bytes()]);
        assert_eq!(screen.text(), "> one\n  two\n\n");
        assert_eq!(styles(&screen), "0: 0-19 reverse");
        let only_back = format!("{title}{back}");
        let (screen, ..) = through_a_console(true, &[own[0], only_back.as_bytes()]);
        assert_eq!(styles(&screen), "0: 0-18 reverse");

        // The same from a program, behind the console that passes it on and
        // with none in between.
        let (passed_on, ..) = through_a_console(true, &[b"\x1b[6n\x1b[c", drawn.as_bytes()]);
        let mut state = kitty_responder();
        state.emu.process(drawn.as_bytes());
        for screen in [passed_on, state.build_snapshot()] {
            assert_eq!(screen.text(), "> one\n two\n\n");
            assert_eq!(styles(&screen), "0: 0-18 reverse");
        }
        let (screen, ..) = through_a_console(true, &[b"\x1b[6n\x1b[c", back.as_bytes()]);
        assert_eq!(styles(&screen), "0: 0-4 reverse");
    }

    /// A wait that runs out says so if the console never sent a byte, which
    /// nothing else tells from a program that draws nothing. The console is
    /// at fault only once it had the time to start. Nothing is said of it
    /// once it has said anything, nor on Unix, where such a program is silent
    /// (#978).
    #[test]
    fn a_console_that_never_sent_a_byte_is_named() {
        let (_, _, note) = through_a_console(true, &[]);
        assert!(
            note.contains("the Windows console has sent nothing yet")
                && note.ends_with("give the wait more time"),
            "{note}"
        );
        let mut state = kitty_responder();
        state.console = super::Console::starting();
        state.last_output = Instant::now() - Duration::from_secs(4);
        let note = state.query_note();
        assert!(
            note.contains("the Windows console has sent nothing at all")
                && note.ends_with("run the test again"),
            "{note}"
        );
        let (_, _, note) = through_a_console(true, &[b"\x1b[6n"]);
        assert_eq!(note, "");
        #[cfg(not(windows))]
        assert_eq!(kitty_responder().query_note(), "");
    }

    /// The program's own question is answered or not as the test chose, and
    /// named if not.
    #[test]
    fn what_a_program_asks_behind_a_console_is_the_program_s() {
        let asks: [&[u8]; 2] = [b"\x1b[6n\x1b[c", b"\x1b[?1004h\x1b[?9001hhi\x1b[6n"];
        let console = b"\x1b[1;1R\x1b[?62;22c".to_vec();
        let (_, replies, note) = through_a_console(true, &asks);
        assert_eq!(replies, [console.clone(), b"\x1b[1;3R".to_vec()].concat());
        assert_eq!(note, "");
        let (_, replies, note) = through_a_console(false, &asks);
        assert_eq!(replies, console);
        assert!(note.contains("(^[[6n)"), "{note}");
    }

    /// A writer that finishes a burst only when the test lets it, as a PTY
    /// takes none while its application is not reading, and reports the
    /// size of each burst as it is flushed. The writer flushes once a
    /// burst, after the pieces it writes it in.
    struct GatedWriter {
        began: std::sync::mpsc::Sender<usize>,
        release: std::sync::mpsc::Receiver<()>,
        burst: usize,
    }

    impl std::io::Write for GatedWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.burst += buf.len();
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            let _ = self.began.send(std::mem::take(&mut self.burst));
            self.release
                .recv()
                .map_err(|_| std::io::ErrorKind::BrokenPipe)?;
            Ok(())
        }
    }

    impl super::PtyInput for GatedWriter {}

    /// A writer that takes each piece only when the test lets it, and
    /// reports its size as it begins: an application reading slowly.
    struct SteppedWriter {
        began: std::sync::mpsc::Sender<usize>,
        release: std::sync::mpsc::Receiver<()>,
    }

    impl std::io::Write for SteppedWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let _ = self.began.send(buf.len());
            self.release
                .recv()
                .map_err(|_| std::io::ErrorKind::BrokenPipe)?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl super::PtyInput for SteppedWriter {}

    /// A writer thread writing into `SteppedWriter`, and what it shares.
    struct Stepped {
        requests: std::sync::mpsc::Sender<super::WriteRequest>,
        began: std::sync::mpsc::Receiver<usize>,
        release: std::sync::mpsc::Sender<()>,
        flow: Arc<super::InputFlow>,
        writer: std::thread::JoinHandle<()>,
    }

    impl Stepped {
        fn start() -> Self {
            use std::sync::atomic::AtomicBool;
            use std::sync::mpsc;

            let (requests, rx) = mpsc::channel();
            let (began_tx, began) = mpsc::channel();
            let (release, release_rx) = mpsc::channel();
            let flow = Arc::new(super::InputFlow::default());
            let writer = {
                let flow = Arc::clone(&flow);
                std::thread::spawn(move || {
                    let mut pty = SteppedWriter {
                        began: began_tx,
                        release: release_rx,
                    };
                    let none = AtomicUsize::new(0);
                    super::writer_loop(
                        &mut pty,
                        &rx,
                        &none,
                        &AtomicUsize::new(0),
                        &flow,
                        &AtomicBool::new(false),
                    );
                })
            };
            Self {
                requests,
                began,
                release,
                flow,
                writer,
            }
        }

        /// The size of the piece whose write has begun, and is held up.
        fn piece(&self) -> usize {
            // Only bounds a writer thread that has stopped handing off.
            self.began
                .recv_timeout(Duration::from_secs(30))
                .expect("the writer begins another piece")
        }

        /// Let the write of the piece that has begun return.
        fn take(&self) {
            self.release.send(()).expect("the writer is running");
        }

        /// Hand `bytes` over as a send does: how many of them are written,
        /// and the acknowledgement.
        fn send(
            &self,
            bytes: Vec<u8>,
        ) -> (
            Arc<AtomicUsize>,
            std::sync::mpsc::Receiver<std::io::Result<()>>,
        ) {
            let written = Arc::new(AtomicUsize::new(0));
            let (ack, acked) = std::sync::mpsc::sync_channel(1);
            let request = super::WriteRequest {
                bytes,
                ack: Some(ack),
                replies: 0,
                reply_bytes: 0,
                written: Some(Arc::clone(&written)),
            };
            self.requests.send(request).expect("the writer is running");
            (written, acked)
        }

        /// Take whatever is left, and see the writer end with its queue.
        fn finish(self) {
            drop(self.requests);
            drop(self.release);
            self.writer
                .join()
                .expect("the writer ends when its queue closes");
        }
    }

    /// A burst goes out a piece at a time, and each send in it learns how
    /// much of it is written as each piece goes, so that one that gives up
    /// can say how far it got. A single `write(2)` of the burst said
    /// nothing until all of it was in, and an application reading slowly
    /// read as one not reading at all.
    #[test]
    fn a_burst_is_written_a_piece_at_a_time_and_each_send_sees_its_progress() {
        use super::{OPENING, WRITE_CHUNK};

        let pty = Stepped::start();
        // The first piece of a first send blocks; two more sends queue
        // behind it and go out together, as one burst.
        let (first_written, _) = pty.send(vec![b'x'; 10]);
        assert_eq!(pty.piece(), 10);
        let second = OPENING[0] / 2;
        let third = OPENING.iter().sum::<usize>() + WRITE_CHUNK;
        let (second_written, second_acked) = pty.send(vec![b'x'; second]);
        let (third_written, third_acked) = pty.send(vec![b'x'; third]);
        pty.take();
        let mut out = 0;
        let mut sizes = OPENING.iter();
        while out < second + third {
            let piece = *sizes.next().unwrap_or(&WRITE_CHUNK);
            assert_eq!(pty.piece(), piece.min(second + third - out));
            // Each piece begins only once the one before is counted.
            assert_eq!(first_written.load(Ordering::Relaxed), 10);
            assert_eq!(second_written.load(Ordering::Relaxed), out.min(second));
            assert_eq!(
                third_written.load(Ordering::Relaxed),
                out.saturating_sub(second)
            );
            assert_eq!(pty.flow.written.load(Ordering::Relaxed), 10 + out as u64);
            pty.take();
            out += piece;
        }
        for acked in [second_acked, third_acked] {
            assert!(matches!(
                acked.recv_timeout(Duration::from_secs(30)),
                Ok(Ok(()))
            ));
        }
        assert_eq!(third_written.load(Ordering::Relaxed), third);
        pty.finish();
    }

    /// A send is acknowledged once its own last byte is out, whatever is
    /// queued behind it in the same burst (#944). It was told only when the
    /// whole burst was out, so a key the application had read already ran
    /// out its deadline, and failed, over the replies after it, which the
    /// application did not read. A write error still reaches every sender
    /// whose bytes are not out.
    #[test]
    fn a_send_is_acknowledged_when_its_own_bytes_are_out() {
        const WATCHDOG: Duration = Duration::from_secs(30);

        let pty = Stepped::start();
        let (_, first) = pty.send(vec![b'x'; 10]);
        assert_eq!(pty.piece(), 10);
        // One burst from here on: a key, and more behind it than a piece.
        let (_, key) = pty.send(b"A".to_vec());
        let (behind_written, behind) = pty.send(vec![b'r'; 100_000]);
        let (last_written, last) = pty.send(b"B".to_vec());
        pty.take();
        assert!(matches!(first.recv_timeout(WATCHDOG), Ok(Ok(()))));

        // The piece that holds the key goes out, and the next one blocks.
        let piece = pty.piece();
        assert!(key.try_recv().is_err(), "the key is not out yet");
        pty.take();
        pty.piece();
        assert!(
            matches!(key.try_recv(), Ok(Ok(()))),
            "the key is out, and only what is queued behind it is held up"
        );
        assert!(behind.try_recv().is_err());
        assert_eq!(behind_written.load(Ordering::Relaxed), piece - 1);

        // The terminal goes away under the rest.
        pty.finish();
        assert!(matches!(behind.recv_timeout(WATCHDOG), Ok(Err(_))));
        assert!(matches!(last.recv_timeout(WATCHDOG), Ok(Err(_))));
        assert_eq!(last_written.load(Ordering::Relaxed), 0);
    }

    /// An empty string is sent as soon as its turn comes: it has no last
    /// byte to wait for.
    #[test]
    fn an_empty_send_is_acknowledged() {
        let pty = Stepped::start();
        for _ in 0..2 {
            let (_, empty) = pty.send(Vec::new());
            assert!(matches!(
                empty.recv_timeout(Duration::from_secs(30)),
                Ok(Ok(()))
            ));
        }
        pty.finish();
    }

    /// A terminal's input queue, where a write into a full one blocks:
    /// `room` bytes go in at once, and what comes after them a piece at a
    /// time, as the test lets it.
    #[cfg(unix)]
    struct Queue {
        room: usize,
        held_up: std::sync::mpsc::Sender<()>,
        read: std::sync::mpsc::Receiver<()>,
    }

    #[cfg(unix)]
    impl std::io::Write for Queue {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.room >= buf.len() {
                self.room -= buf.len();
            } else {
                let _ = self.held_up.send(());
                self.read
                    .recv()
                    .map_err(|_| std::io::ErrorKind::BrokenPipe)?;
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[cfg(unix)]
    impl super::PtyInput for Queue {}

    /// Input that goes in says that the application reads only once the
    /// terminal could take it for no other reason (#919): after it was held
    /// up, or past what any input queue holds. What an empty queue takes at
    /// once says nothing, and with a deadline of 150 ms or less a program
    /// that never read was reported as reading slowly.
    #[cfg(unix)]
    #[test]
    fn only_input_that_had_to_wait_shows_the_application_reading() {
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc;

        use super::{write_burst, InputFlow, HELD_UP, QUEUE_HOLDS};

        const WATCHDOG: Duration = Duration::from_secs(30);
        // Any reading seen at all counts.
        const EVER: Duration = Duration::from_secs(3600);

        for (room, seen_at_once) in [(QUEUE_HOLDS / 2, false), (2 * QUEUE_HOLDS, true)] {
            let (held_up_tx, held_up) = mpsc::channel();
            let (read, read_rx) = mpsc::channel();
            let flow = Arc::new(InputFlow::default());
            let began = Instant::now();
            let writer = {
                let flow = Arc::clone(&flow);
                std::thread::spawn(move || {
                    let mut pty = Queue {
                        room,
                        held_up: held_up_tx,
                        read: read_rx,
                    };
                    let mut burst = burst_of([vec![b'x'; 3 * QUEUE_HOLDS]]);
                    write_burst(&mut pty, &mut burst, &flow, &AtomicBool::new(false), |_| ())
                })
            };
            held_up.recv_timeout(WATCHDOG).expect("the queue fills");
            // A machine too busy to run the writer thread for as long as
            // that holds a piece up as well, and there is no telling then.
            if seen_at_once || began.elapsed() < HELD_UP {
                assert_eq!(
                    flow.reading(EVER).is_some(),
                    seen_at_once,
                    "{room} bytes went in, and nothing has been held up yet"
                );
            }
            // Held up for long enough to show, and let on by a read.
            std::thread::sleep(HELD_UP);
            read.send(()).expect("the writer is running");
            held_up.recv_timeout(WATCHDOG).expect("and is full again");
            assert!(flow.reading(EVER).is_some());
            drop(read);
            assert!(writer.join().expect("no panic").is_err());
        }
    }

    /// A burst queued behind input the application left unread goes out in
    /// small pieces from its first on (#919). Linux takes a large one in past
    /// what it has room for, and then nothing until as much has been read:
    /// two seconds without a sign, of an application reading a byte every
    /// millisecond. Such a reader takes its byte out of a full queue a moment
    /// before the kernel fills it up again, so the count need not be exact.
    #[test]
    fn a_burst_behind_unread_input_begins_with_a_small_piece() {
        use super::{write_burst, InputFlow, PtyInput, OPENING, UNREAD_COUNT_CAP, WRITE_CHUNK};

        struct Behind {
            unread: usize,
            pieces: Vec<usize>,
        }

        impl std::io::Write for Behind {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.pieces.push(buf.len());
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl PtyInput for Behind {
            fn unread(&mut self) -> usize {
                self.unread
            }
        }

        for (unread, first) in [
            (0, OPENING[0]),
            (100, OPENING[0]),
            (UNREAD_COUNT_CAP - 1000, WRITE_CHUNK),
            (UNREAD_COUNT_CAP - 1, WRITE_CHUNK),
            (UNREAD_COUNT_CAP, WRITE_CHUNK),
        ] {
            let pieces = Vec::new();
            let mut pty = Behind { unread, pieces };
            let mut burst = burst_of([vec![b'x'; 5000]]);
            let going_on = std::sync::atomic::AtomicBool::new(false);
            let flow = InputFlow::default();
            write_burst(&mut pty, &mut burst, &flow, &going_on, |_| ()).expect("nothing fails");
            assert_eq!(pty.pieces[0], first, "behind {unread} bytes");
        }
    }

    /// The application counts as reading for twice as long as its last read
    /// took to make room, or for as long as the caller calls late (#919): one
    /// that takes a byte every millisecond makes room every half second, and
    /// may be late for the next. So may one that slept for 30 ms and then for
    /// 340, as a macOS runner makes of 20 and 20.
    #[test]
    fn a_slow_reader_counts_as_reading_until_its_next_read_is_overdue() {
        let lately = super::LATELY;
        let flow = super::InputFlow::default();
        assert_eq!(flow.reading(lately), None, "never seen to read");
        for (ago, took, reading) in [
            (100, 1, true),
            (340, 30, true),
            (2_000, 1, false),
            (2_000, 1_500, true),
            (4_000, 1_500, false),
        ] {
            let seen = Instant::now() - Duration::from_millis(ago);
            flow.saw_a_read(seen, Duration::from_millis(took));
            assert_eq!(
                flow.reading(lately).is_some(),
                reading,
                "read {ago} ms ago, after {took} ms"
            );
        }
    }

    /// Every key, chord and report termlens types, every reply it gives and
    /// a few forms only a test types by hand, each whole.
    fn whole_keys() -> Vec<Vec<u8>> {
        use crate::keys::{mouse_legacy, mouse_sgr, mouse_urxvt, mouse_utf8};
        use crate::Key;

        let mut keys: Vec<Vec<u8>> = [
            Key::Char('j'),
            Key::Char('é'),
            Key::Char('日'),
            Key::Char('🦀'),
            Key::Enter,
            Key::BackTab,
            Key::Delete,
            Key::Up,
            Key::F(1),
            Key::F(5),
            Key::Ctrl('c'),
            Key::Alt('x'),
            Key::Alt('é'),
            Key::Alt(']'),
            Key::Alt('['),
        ]
        .iter()
        .map(|key| key.encode())
        .collect();
        keys.push(Key::Up.ctrl().shift().encode());
        keys.push(Key::PageDown.alt().encode());
        for (col, row) in [(1, 1), (94, 94)] {
            // As far as a string can hold the X10 form: ASCII.
            keys.push(mouse_legacy(0, col, row));
        }
        for (col, row) in [(1, 1), (95, 200), (999, 999)] {
            keys.push(mouse_utf8(35, col, row));
            keys.push(mouse_sgr(64, col, row, false));
            keys.push(mouse_urxvt(3, col, row));
        }
        for written in [
            "\x1bOA",                           // Up under DECCKM
            "\x1bO5P",                          // Ctrl-F1, as older xterms sent it
            "\x1b\x1b[A",                       // Alt-Up, as rxvt sends it
            "\x1b\x1bOP",                       // Alt-F1, the same way
            "\x1b[[A",                          // F1 on the Linux console
            "\x1b[200~",                        // the start of a paste
            "\x1b[201~",                        // and its end
            "\x1b[I",                           // focus
            "\x1b[97;5:3u",                     // a kitty key release
            "\x1b[?62;4;22c",                   // the reply to DA1
            "\x1b[?2026;2$y",                   // to DECRQM
            "\x1bP1+r544e=787465726d\x1b\\",    // to XTGETTCAP
            "\x1b]11;rgb:0000/0000/0000\x1b\\", // to a colour query
            "\x1b]11;rgb:0000/0000/0000\x07",   // the same, ended by BEL
            "\x1b_Gi=31;OK\x1b\\",              // to a kitty graphics query
        ] {
            keys.push(written.as_bytes().to_vec());
        }
        keys
    }

    /// Where the pieces of `burst` end when nothing holds them up.
    fn piece_ends(burst: &super::Burst) -> Vec<usize> {
        let mut sizes = super::OPENING.iter();
        let mut ends = vec![0];
        while ends[ends.len() - 1] < burst.bytes.len() {
            let size = *sizes.next().unwrap_or(&super::WRITE_CHUNK);
            ends.push(burst.piece_end(ends[ends.len() - 1], size));
        }
        ends
    }

    fn burst_of(requests: impl IntoIterator<Item = Vec<u8>>) -> super::Burst {
        let mut burst = super::Burst::default();
        for bytes in requests {
            burst.push(super::WriteRequest {
                bytes,
                ack: None,
                replies: 0,
                reply_bytes: 0,
                written: None,
            });
        }
        burst
    }

    /// No piece ends inside an escape sequence, a mouse report or a
    /// character, whichever key falls where a piece is full and however far
    /// into it (#916). Cut every 1024 bytes, a burst of arrow keys reached
    /// the application with an ESC as the last byte of a read.
    #[test]
    fn no_piece_ends_inside_a_key() {
        let keys = whole_keys();
        // A run of each key by itself, with the end of the first piece
        // moved through all of the key's bytes, and a mix of them all.
        let mut runs: Vec<Vec<Vec<u8>>> = Vec::new();
        for key in &keys {
            for before in 0..key.len() {
                let mut run = vec![b"x".to_vec(); before];
                run.extend(vec![key.clone(); 6000 / key.len()]);
                runs.push(run);
            }
        }
        for step in 1..keys.len() {
            let mixed = (0..2000).map(|n| keys[n * step % keys.len()].clone());
            runs.push(mixed.collect());
        }
        for run in runs {
            let mut between = vec![0];
            for key in &run {
                between.push(between[between.len() - 1] + key.len());
            }
            // As one string, as a request for each key, and as strings of
            // seven keys, which the pieces also have to go between.
            let strings = [
                vec![run.concat()],
                run.clone(),
                run.chunks(7).map(<[Vec<u8>]>::concat).collect(),
            ];
            for requests in strings {
                let burst = burst_of(requests);
                for end in piece_ends(&burst) {
                    assert!(
                        between.binary_search(&end).is_ok(),
                        "a piece ends inside a key: {:?} | {:?}",
                        String::from_utf8_lossy(&burst.bytes[end.saturating_sub(12)..end]),
                        String::from_utf8_lossy(&burst.bytes[end..][..12])
                    );
                }
            }
        }
    }

    /// A mouse report whose bytes are no UTF-8, which the X10 encoding gives
    /// past column 95, is not cut either: a request that fits a piece never
    /// is. And what is longer than a piece still goes out: a long reply in a
    /// piece of its own, and a string without an end, or bytes that are no
    /// text at all, cut where the piece is full.
    #[test]
    fn a_piece_leaves_short_requests_whole_and_never_stalls() {
        use super::{OPENING, WRITE_CHUNK};
        use crate::keys::mouse_legacy;

        // Three reports a request, as a drag sends them, 18 bytes each.
        let drag = [
            mouse_legacy(0, 162, 136),
            mouse_legacy(32, 170, 140),
            mouse_legacy(3, 222, 222),
        ]
        .concat();
        for before in 0..drag.len() {
            let mut requests = vec![vec![b'x'; before]];
            requests.extend(vec![drag.clone(); 400]);
            for end in piece_ends(&burst_of(requests)) {
                assert!(
                    end == 0 || end.checked_sub(before).is_some_and(|n| n % drag.len() == 0),
                    "a piece ends inside a drag, at {end} with {before} before it"
                );
            }
        }

        // A reply longer than a piece, past the opening.
        let opening: usize = OPENING.iter().sum();
        let reply = format!("\x1bP1+r{}\x1b\\", "a".repeat(WRITE_CHUNK));
        let text = "x".repeat(opening) + &reply + &"x".repeat(1000);
        let ends = piece_ends(&burst_of([text.into_bytes()]));
        assert!(ends.contains(&opening) && ends.contains(&(opening + reply.len())));

        for endless in [
            b"\x1b]"
                .iter()
                .copied()
                .chain([b'y'; 9000])
                .collect::<Vec<u8>>(),
            b"\x1b[".iter().copied().chain([b'1'; 9000]).collect(),
            vec![0x80; 9000],
            vec![0x1b; 9000],
        ] {
            let len = endless.len();
            let ends = piece_ends(&burst_of([endless]));
            assert_eq!(ends[ends.len() - 1], len);
            assert!(
                ends.windows(2).all(|w| w[1] > w[0]),
                "every piece holds something: {ends:?}"
            );
            assert!(ends.len() <= 2 * len / WRITE_CHUNK, "{ends:?}");
        }
    }

    /// Replies queued behind a blocked send stay on the reply budget until
    /// they are written themselves (#704). The writer took every byte it
    /// wrote off `queued_bytes`, typed input included, though only replies
    /// are ever added to it: once the application read a 200,000-byte send,
    /// the counter said 0 with 120,000 reply bytes still waiting, and the
    /// 1 MiB bound admitted that much again on top.
    #[test]
    fn typed_input_is_not_taken_off_the_reply_budget() {
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc;
        use std::time::Duration;

        use super::{queue_replies, writer_loop, WriteRequest, REPLY_QUEUE_BYTES};

        // Nothing here waits on a clock: every step is a hand-off, and this
        // only bounds a writer thread that has stopped handing off.
        const WATCHDOG: Duration = Duration::from_secs(30);
        const TYPED: usize = 200_000;
        const REPLY: &[u8] = b"\x1b[1;1R";
        const REPLIES: usize = 20_000;

        let (tx, rx) = mpsc::channel::<WriteRequest>();
        let (began_tx, began) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let pending = Arc::new(AtomicUsize::new(0));
        let queued = Arc::new(AtomicUsize::new(0));
        let writer = {
            let (pending, queued) = (Arc::clone(&pending), Arc::clone(&queued));
            std::thread::spawn(move || {
                let mut pty = GatedWriter {
                    began: began_tx,
                    release: release_rx,
                    burst: 0,
                };
                writer_loop(
                    &mut pty,
                    &rx,
                    &pending,
                    &queued,
                    &super::InputFlow::default(),
                    &AtomicBool::new(false),
                );
            })
        };
        let typed = |bytes: usize| {
            let (ack, acked) = mpsc::sync_channel(1);
            let request = WriteRequest {
                bytes: vec![b'x'; bytes],
                ack: Some(ack),
                replies: 0,
                reply_bytes: 0,
                written: None,
            };
            (request, acked)
        };
        let counters = || {
            (
                pending.load(Ordering::Relaxed),
                queued.load(Ordering::Relaxed),
            )
        };
        let mut state = EmuState::new(
            Box::new(super::Vt100Emulator::new(
                4,
                20,
                0,
                crate::graphics::DEFAULT_CAPTURE,
                false,
            )),
            Responder {
                respond: true,
                background: (0, 0, 0),
                foreground: (255, 255, 255),
                cell_size: None,
                graphics: Graphics::default(),
                term_name: "xterm-256color".into(),
            },
            Arc::clone(&pending),
        );

        // The test types, and the write blocks: nothing is reading.
        let (request, typed_acked) = typed(TYPED);
        tx.send(request).expect("the writer is running");
        assert_eq!(began.recv_timeout(WATCHDOG), Ok(TYPED));
        // The application asks 20,000 questions; the answers queue behind.
        let mut replies = vec![REPLY.to_vec(); REPLIES];
        queue_replies(&tx, &mut replies, &mut state, &pending, &queued);
        assert_eq!(counters(), (REPLIES, REPLIES * REPLY.len()));

        // The application reads what was typed, and no more. The writer is
        // then blocked in the replies' write, with none of them delivered.
        release.send(()).expect("the writer is running");
        assert!(matches!(typed_acked.recv_timeout(WATCHDOG), Ok(Ok(()))));
        assert_eq!(began.recv_timeout(WATCHDOG), Ok(REPLIES * REPLY.len()));
        assert_eq!(
            counters(),
            (REPLIES, REPLIES * REPLY.len()),
            "replies still queued must stay on the budget once typed input is written"
        );

        // So the bound holds: what is left of it fits, and nothing more.
        let room = REPLY_QUEUE_BYTES - REPLIES * REPLY.len();
        queue_replies(
            &tx,
            &mut vec![vec![b'r'; room]],
            &mut state,
            &pending,
            &queued,
        );
        assert_eq!(state.replies_dropped, 0, "the budget has room for these");
        assert_eq!(counters(), (REPLIES + 1, REPLY_QUEUE_BYTES));
        queue_replies(
            &tx,
            &mut vec![REPLY.to_vec()],
            &mut state,
            &pending,
            &queued,
        );
        assert_eq!(
            state.replies_dropped, 1,
            "a reply past the bound is dropped"
        );
        assert_eq!(counters(), (REPLIES + 1, REPLY_QUEUE_BYTES));

        // The application reads everything: both reply writes go out, and a
        // last send behind them is acknowledged once they are accounted for.
        release.send(()).expect("the writer is running");
        assert_eq!(began.recv_timeout(WATCHDOG), Ok(room));
        let (request, last_acked) = typed(1);
        tx.send(request).expect("the writer is running");
        release.send(()).expect("the writer is running");
        assert_eq!(began.recv_timeout(WATCHDOG), Ok(1));
        release.send(()).expect("the writer is running");
        assert!(matches!(last_acked.recv_timeout(WATCHDOG), Ok(Ok(()))));
        assert_eq!(counters(), (0, 0), "everything queued was written");

        drop(tx);
        writer
            .join()
            .expect("the writer ends when its queue closes");
    }

    /// An answer does not go out with an Esc typed just before it: read in
    /// one go, `ESC ESC [1;1R` is no Escape key to anybody (#978). It waits
    /// until the Esc has been read, and not for ever. Keys typed behind an
    /// Esc still go out with it, as the test wrote them.
    #[test]
    fn an_answer_leaves_an_esc_typed_before_it_alone() {
        use std::io;
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc;

        use super::{writer_loop, InputFlow, PtyInput, WriteRequest, ESC_ALONE};

        /// Whoever reads the input finds an Esc after so many looks, or
        /// has closed the terminal.
        struct Reader {
            looks: Option<usize>,
            asked: usize,
            writes: Vec<(Instant, Vec<u8>)>,
        }

        impl io::Write for Reader {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.looks.ok_or(io::ErrorKind::BrokenPipe)?;
                self.writes.push((Instant::now(), bytes.to_vec()));
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl PtyInput for Reader {
            fn unread(&mut self) -> usize {
                self.asked += 1;
                usize::from(self.looks.is_some_and(|looks| self.asked < looks))
            }
        }

        let typed = |bytes: &[u8]| WriteRequest {
            bytes: bytes.to_vec(),
            ack: None,
            replies: 0,
            reply_bytes: 0,
            written: None,
        };
        let answer = || WriteRequest {
            replies: 1,
            reply_bytes: 6,
            ..typed(b"\x1b[1;1R")
        };
        // Write what is queued, and see what went out, and how far apart.
        let write = |looks, queued: Vec<WriteRequest>| {
            let (tx, rx) = mpsc::channel();
            let pending = AtomicUsize::new(queued.iter().map(|request| request.replies).sum());
            let bytes = AtomicUsize::new(queued.iter().map(|request| request.reply_bytes).sum());
            for request in queued {
                tx.send(request).unwrap();
            }
            drop(tx);
            let mut reader = Reader {
                looks,
                asked: 0,
                writes: Vec::new(),
            };
            let (flow, closing) = (InputFlow::default(), AtomicBool::new(false));
            writer_loop(&mut reader, &rx, &pending, &bytes, &flow, &closing);
            assert_eq!(pending.into_inner() + bytes.into_inner(), 0, "all settled");
            let gaps = reader.writes.windows(2).map(|pair| pair[1].0 - pair[0].0);
            let gaps: Vec<Duration> = gaps.collect();
            let writes = reader.writes.into_iter().map(|(_, bytes)| bytes);
            (writes.collect::<Vec<_>>(), gaps, reader.asked)
        };
        const NEVER: Option<usize> = Some(usize::MAX);

        // Nobody reads the Esc, or nobody knows.
        let queued = vec![typed(b"a"), typed(b"\x1b"), answer(), typed(b"b")];
        let (writes, gaps, _) = write(NEVER, queued);
        assert_eq!(writes, [&b"a\x1b"[..], b"\x1b[1;1Rb"]);
        assert!(gaps[0] >= ESC_ALONE, "{gaps:?}");

        // It is read at the third look.
        if cfg!(target_os = "linux") {
            let (writes, _, asked) = write(Some(3), vec![typed(b"\x1b"), answer(), answer()]);
            assert_eq!(writes, [&b"\x1b"[..], b"\x1b[1;1R\x1b[1;1R"]);
            assert_eq!(asked, 3);
        }

        // Neither of these is an answer behind an Esc.
        for queued in [
            vec![typed(b"\x1b"), typed(b"j"), answer()],
            vec![answer(), typed(b"\x1b")],
        ] {
            let one = queued.iter().flat_map(|request| request.bytes.clone());
            let one: Vec<u8> = one.collect();
            let (writes, _, asked) = write(NEVER, queued);
            assert_eq!((writes, asked), (vec![one], 0));
        }

        // The answer that was held back is given up with the Esc.
        let (writes, ..) = write(None, vec![typed(b"\x1b"), answer()]);
        assert!(writes.is_empty());
    }

    /// The same on a real terminal: the program's read returns the Esc alone.
    /// A kernel thread takes what is written to where a read finds it, and a
    /// count taken before that said that the Esc had been read. Then 4 to 12
    /// answers in 100 were read together with it (#978).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_reads_an_esc_without_the_answer_behind_it() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc;

        use super::{writer_loop, InputFlow, MasterDup, PtyWriter, WriteRequest};

        let pair = {
            let _lifecycle = super::pty_lifecycle_guard();
            portable_pty::native_pty_system()
                .openpty(portable_pty::PtySize::default())
                .expect("a PTY opens")
        };
        let name = pair.master.tty_name().expect("its slave has a name");
        let mut program = std::fs::File::open(&name).expect("the slave opens");
        let raw = std::process::Command::new("stty")
            .args(["raw", "-echo"])
            .stdin(program.try_clone().unwrap())
            .status();
        assert!(raw.expect("stty runs").success());
        let (read_tx, reads) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 64];
            while let Ok(len @ 1..) = program.read(&mut buf) {
                if read_tx.send(buf[..len].to_vec()).is_err() {
                    break;
                }
            }
        });

        let master = pair.master.as_raw_fd().expect("the master is open");
        let out = filedescriptor::FileDescriptor::dup(&master).unwrap();
        let mut pty = PtyWriter {
            ask: Some((out.as_raw_fd(), Some(name))),
            out: MasterDup(Some(Box::new(out))),
        };
        for round in 0..500 {
            let (tx, rx) = mpsc::channel();
            for (bytes, replies) in [(&b"\x1b"[..], 0), (b"\x1b[1;1R", 1)] {
                let request = WriteRequest {
                    bytes: bytes.to_vec(),
                    ack: None,
                    replies,
                    reply_bytes: replies * bytes.len(),
                    written: None,
                };
                tx.send(request).unwrap();
            }
            drop(tx);
            let (pending, queued) = (AtomicUsize::new(1), AtomicUsize::new(6));
            let (flow, closing) = (InputFlow::default(), AtomicBool::new(false));
            writer_loop(&mut pty, &rx, &pending, &queued, &flow, &closing);
            let read = || reads.recv_timeout(Duration::from_secs(30)).expect("a read");
            assert_eq!(read(), b"\x1b", "round {round}");
            let mut answer = read();
            while answer.len() < 6 {
                answer.append(&mut read());
            }
            assert_eq!(answer, b"\x1b[1;1R", "round {round}");
        }
    }

    /// Where the master cannot be duplicated, as on Windows, a send keeps
    /// its deadline all the same (#771). The writer thread was started only
    /// with a duplicate; without one a send wrote on the calling thread with
    /// no deadline at all, under the lock the reader wrote its replies
    /// under. Forced here, where a raw-mode program that never reads fills
    /// its input queue and a write into it blocks, as a write into ConPTY's
    /// input pipe may; the watchdog turns a send that never returns into a
    /// failure, and the thread it is stuck on is left behind.
    #[cfg(unix)]
    #[test]
    fn without_a_duplicate_of_the_master_a_send_keeps_its_deadline() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        const DEADLINE: Duration = Duration::from_millis(500);
        // Far past the deadline, and past the drop's reap grace.
        const WATCHDOG: Duration = Duration::from_secs(30);

        super::NO_MASTER_DUP.with(|no| no.set(true));
        let mut t = crate::Terminal::builder()
            .size(40, 5)
            .timeout(DEADLINE)
            .args(["-c", "stty raw -echo; printf ready; exec sleep 60"])
            .spawn("sh")
            .expect("spawns");
        assert!(
            !super::NO_MASTER_DUP.with(std::cell::Cell::get),
            "the spawn went without a duplicate"
        );
        t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))
            .expect("the program is up, and reads nothing");
        let (sent_tx, sent) = mpsc::channel();
        let (dropped_tx, dropped) = mpsc::channel();
        std::thread::spawn(move || {
            let start = Instant::now();
            let outcome = t.send_str(&"x".repeat(1 << 20));
            let _ = sent_tx.send((start.elapsed(), outcome));
            drop(t);
            let _ = dropped_tx.send(());
        });
        match sent.recv_timeout(WATCHDOG) {
            Ok((_, Err(Error::Write { what, .. }))) => {
                assert!(what.contains("not reading its input"), "{what}");
            }
            Ok((took, other)) => {
                panic!("1 MiB into a full input queue gives up: {other:?} after {took:?}")
            }
            Err(mpsc::RecvTimeoutError::Timeout) => panic!(
                "the send did not return in {WATCHDOG:?}: without a duplicate of the master \
                 it has no deadline (#771)"
            ),
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("the send panicked; see above"),
        }
        assert!(
            dropped.recv_timeout(WATCHDOG).is_ok(),
            "the drop did not return in {WATCHDOG:?}"
        );
    }

    /// What a drop reads of `/proc/<pid>/stat`. The command name before the
    /// fields is the process's own to choose.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stat_line_tells_whether_the_process_runs_and_whose_it_is() {
        use super::{read_stat, Stat};

        let rest = "34816 77 4194304 490 0 1 0 5 3 0 0 20 0 1 0 631121 18214912 1923\n";
        let line = |start: &[u8]| [start, b" ", rest.as_bytes()].concat();
        for (start, running, group, session) in [
            (&b"77 (app) S 42 77 42"[..], true, 77, 42),
            (b"77 (app) R 42 42 42", true, 42, 42),
            // Stopped is not over: a stopped job goes on when continued.
            (b"77 (app) T 42 77 42", true, 77, 42),
            (b"77 (app) Z 42 77 42", false, 77, 42),
            (b"77 (app) X 42 77 42", false, 77, 42),
            // A name with spaces, parentheses, a line break, and a byte
            // that is not UTF-8.
            (b"77 (a) Z 1 (b) S 42 77 42", true, 77, 42),
            (b"77 (a) S 1 (b) Z 42 77 42", false, 77, 42),
            (b"77 (\xff\n)) S 42 77 42", true, 77, 42),
            (b"2 (kthreadd) S 0 0 0", true, 0, 0),
        ] {
            let stat = Stat {
                running,
                group,
                session,
                started: 631_121,
            };
            let line = line(start);
            assert_eq!(read_stat(&line), Some(stat), "{}", line.escape_ascii());
        }
        for cut in [
            &b"77 (app) S 42 77 42 34816 77 4194304\n"[..],
            b"77 (app",
            b"",
        ] {
            assert_eq!(read_stat(cut), None, "{}", cut.escape_ascii());
        }
    }

    /// A program that has ended is not one that may not be signalled (#1000).
    /// On macOS its group says so: there is nothing but a zombie in it.
    #[cfg(unix)]
    #[test]
    fn a_program_that_has_ended_may_be_signalled() {
        use super::{ChildState, Session};

        let t = TerminalBuilder::default()
            .args(["-c", "exit 0"])
            .spawn("sh")
            .expect("sh starts");
        let child = t.child_id.expect("a pid");
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.state() != ChildState::Exited {
            assert!(Instant::now() < deadline, "sh did not end");
            std::thread::sleep(Duration::from_millis(1));
        }
        let session = Session::of(child).expect("a pid");
        assert!(
            !session.hang_up(),
            "the drop would close the terminal first"
        );
    }

    /// A program with a job in a process group of its own, and the job's pid.
    #[cfg(target_os = "linux")]
    fn program_with_a_job() -> (crate::Terminal, libc::pid_t) {
        let mut t = TerminalBuilder::default()
            .args(["-c", "set -m; sleep 60 & echo job=$!.; read _"])
            .spawn("bash")
            .expect("bash starts");
        t.wait_until(|s| s.contains(".")).expect("bash says it");
        let screen = t.screen().text();
        let job = screen.split(['=', '.']).nth(1).expect("the job's pid");
        let job = job.parse().expect("a number");
        (t, job)
    }

    /// A drop finds the same processes either way, whether the kernel tells it
    /// whose they are or the files under `/proc` do: the job in a group of its
    /// own, and neither the program that leads the session nor a process of
    /// another one.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernel_and_the_files_tell_the_same_members_of_a_session() {
        use super::Session;

        let (t, job) = program_with_a_job();
        let mut session = Session::of(t.child_id.expect("a pid")).expect("a pid");
        let leader = session.leader;
        assert!(!session.by_files, "nothing refuses to tell here");
        assert!(session.own_files, "this is the system outside");
        for by_files in [false, true] {
            session.by_files = by_files;
            session.look();
            let found: Vec<_> = session
                .members
                .iter()
                .map(|m| (m.pid, m.group, m.running))
                .collect();
            assert_eq!(found, [(job, job, true)], "by files: {by_files}");
            assert_eq!(session.other_groups(), [job]);
            assert_eq!(session.still(&session.members[0]), session.member(job));
            assert!(session.member(job).is_some_and(|m| m.started.is_some()));
            assert_eq!(session.member(leader), None);
            assert_eq!(session.member(1), None);
        }

        // Where the files are about other processes, none is believed: a
        // member is what the kernel says, and no more is known of it.
        session.own_files = false;
        session.look();
        assert_eq!(session.members, [], "by the files alone");
        session.by_files = false;
        session.look();
        let job = [super::Member {
            pid: job,
            group: job,
            running: true,
            started: None,
        }];
        assert_eq!(session.members, job);
        assert!(!session.runs(), "not known to be the same one later");
    }

    /// Once the program has been reaped, its number may be another's. Then a
    /// look at the session counts only while a process that was known before
    /// is there, and a later process with the same pid is not that one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_session_whose_leader_was_reaped_is_known_by_its_members() {
        use super::Session;

        let (mut t, job) = program_with_a_job();
        let mut session = Session::of(t.child_id.expect("a pid")).expect("a pid");
        session.look();
        t.signal(crate::Signal::Kill).expect("bash takes it");
        t.wait_exit().expect("bash is reaped, and the job lives on");

        session.look();
        assert_eq!(session.other_groups(), [job], "the job was known before");
        let known = session.members[0];
        session.members[0].started = known.started.map(|started| started + 1);
        assert!(!session.is_the_childs(), "the job's pid, started later");
        session.look();
        assert_eq!(session.members, [], "so that look found another's job");
        session.look();
        assert_eq!(session.members, [], "and nothing was known before this one");

        // And the job, which nothing else ends, goes now.
        session.members = vec![known];
        super::kill_session_groups(&mut session);
        let deadline = Instant::now() + Duration::from_secs(10);
        while session.still(&known).is_some_and(|now| now.running) {
            assert!(Instant::now() < deadline, "the job is still there");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A later child of the test process can get the number of a program that
    /// the kernel has reaped. It is not the terminal's, and neither `signal`
    /// nor the drop signals it or its session. Here the terminal is made to
    /// believe that its program was started earlier, so the one that runs
    /// passes for such a later child.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_later_child_with_the_same_number_is_not_the_terminals() {
        use super::{ChildId, ChildState, Ending, Fate, Session};

        let (mut t, job) = program_with_a_job();
        let child = t.child_id.expect("a pid");
        let earlier = ChildId {
            started: Some(child.started.expect("its stat can be read") - 1),
            ..child
        };
        assert_eq!(child.state(), ChildState::Running);
        assert_eq!(earlier.state(), ChildState::Gone);
        let mut session = Session::of(earlier).expect("a pid");
        session.look();
        assert_eq!(session.members, [], "the job {job} is another terminal's");

        t.child_id = Some(earlier);
        assert!(t.program_ended(), "a wait would take it for its own");
        assert!(Ending::begin(&mut t).is_none(), "the drop would signal it");
        let error = t.signal(crate::Signal::Kill).expect_err("it is another's");
        assert!(error.to_string().contains("has ended"), "{error}");
        assert_eq!(child.state(), ChildState::Running, "it was signalled");

        // Nor is the other one's exit status this one's, once it has ended.
        let own = |t: &mut crate::Terminal, child| {
            t.child_id = Some(child);
            t.reaped_elsewhere = false;
        };
        own(&mut t, child);
        t.signal(crate::Signal::Kill).expect("it is the terminal's");
        let limit = Instant::now() + Duration::from_secs(20);
        assert!(matches!(t.fate_by(limit), Fate::Ended(_)), "it was killed");
        own(&mut t, earlier);
        assert!(matches!(t.fate_by(limit), Fate::Lost), "another's status");

        // And the drop ends its job, as the terminal's own again.
        own(&mut t, child);
    }

    /// Whoever waits for the program's exit is woken when its output ends
    /// (#1008), and does not sleep to the end of its step.
    #[test]
    fn the_end_of_the_output_ends_a_wait_for_the_exit() {
        let ended = Arc::new(OutputEnd {
            wakes: true,
            ..OutputEnd::default()
        });
        let far = Instant::now() + Duration::from_secs(600);
        let mut poll = ended.poll();
        poll.step = Duration::from_secs(60);
        let before = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| ended.announce());
            assert!(poll.sleep(far));
        });
        // The exit is near then, and the next look comes soon, in a wait that
        // begins only now as well.
        assert!(poll.sleep(far));
        let mut late = ended.poll();
        late.step = Duration::from_secs(60);
        assert!(late.sleep(far));
        assert!(before.elapsed() < Duration::from_secs(50));
        assert!(!late.sleep(Instant::now()), "the deadline has passed");
    }

    /// The end of the output changes nothing where a program closed its
    /// terminal long before it ends, and where being woken would cost more
    /// than it gains: the looks are as far apart as in any other wait.
    #[test]
    fn a_wait_that_is_not_hurried_keeps_its_steps() {
        let long_ago = Instant::now().checked_sub(Duration::from_secs(1));
        let long_ago = OutputEnd {
            met: std::sync::Mutex::new(Some(long_ago.expect("the clock is further on"))),
            wakes: true,
            ..OutputEnd::default()
        };
        let far = Instant::now() + Duration::from_secs(600);
        for ended in [long_ago, OutputEnd::default()] {
            if !ended.wakes {
                ended.announce(); // just now
            }
            let mut poll = ended.poll();
            for step in [1, 2, 4, 8, 16, 20, 20] {
                let before = Instant::now();
                assert!(poll.sleep(far));
                assert!(before.elapsed() >= Duration::from_millis(step));
            }
        }
    }

    /// The reader thread is who tells them, and it wakes them wherever a start
    /// is no `fork`.
    #[cfg(unix)]
    #[test]
    fn the_reader_announces_the_end_of_the_output() {
        let mut t = TerminalBuilder::default()
            .args(["-c", "echo done"])
            .spawn("sh")
            .expect("sh starts");
        t.wait_exit().expect("sh exits");
        assert!(t.output_end.met.lock().unwrap().is_some());
        assert_eq!(t.output_end.wakes, crate::spawn::starts_without_fork());
    }

    /// A reply to a cursor or size query costs the same on any grid. Each
    /// used to snapshot the whole screen to read two numbers, so 2000
    /// cursor-position queries at 200x50 took ten seconds in a debug build
    /// and arrived in bursts several seconds apart (#618).
    ///
    /// Timed against the same replies on a tiny grid rather than against a
    /// clock, so a slow or loaded machine slows both sides — the shape of
    /// #584's search test. The large grid is the largest a terminal may be,
    /// where one snapshot copies a million cells.
    #[test]
    fn a_query_reply_costs_the_same_on_any_grid() {
        use std::time::{Duration, Instant};

        // Loose on purpose. The regression is about 128,000 times the
        // reference, so 100 still catches it with three orders of magnitude
        // to spare, while 10 over microsecond timings is a ratio a loaded CI
        // runner or a stress shard can reach by scheduling alone.
        const BOUND: u32 = 100;
        let state = |rows, cols| {
            let mut emu =
                super::Vt100Emulator::new(rows, cols, 0, crate::graphics::DEFAULT_CAPTURE, false);
            emu.process(b"text\x1b[3;5H");
            EmuState::new(
                Box::new(emu),
                Responder {
                    respond: true,
                    background: (0, 0, 0),
                    foreground: (255, 255, 255),
                    cell_size: Some((8, 16)),
                    graphics: Graphics::default(),
                    term_name: "xterm-256color".into(),
                },
                Arc::new(AtomicUsize::new(0)),
            )
        };
        let fastest = |state: &mut EmuState, query: &Query| -> Duration {
            (0..5)
                .map(|_| {
                    let start = Instant::now();
                    for _ in 0..50 {
                        std::hint::black_box(state.answer(query));
                    }
                    start.elapsed()
                })
                .min()
                .expect("at least one run")
        };
        let mut small = state(2, 2);
        let mut large = state(1000, 1000);
        for (query, reply) in [
            (Query::CursorPosition { private: false }, &b"\x1b[3;5R"[..]),
            (Query::TextAreaSize, b"\x1b[8;1000;1000t"),
            (Query::WindowSizePixels, b"\x1b[4;16000;8000t"),
        ] {
            assert_eq!(
                large.answer(&query).as_deref(),
                Some(reply),
                "{query:?} is answered from the grid it asked about"
            );
            let reference = fastest(&mut small, &query);
            let took = fastest(&mut large, &query);
            assert!(
                took < reference * BOUND,
                "{query:?} took {took:?} on 1000x1000, {:.0} times its reply on 2x2 ({reference:?})",
                took.as_secs_f64() / reference.as_secs_f64()
            );
        }
    }

    /// Under origin mode (`DECOM`) a cursor position report counts rows from
    /// the top margin, as xterm's does: an application that reads the
    /// position back and restores it with `CUP`, which is relative to the
    /// margin there, must land where it was. Both forms reported the
    /// absolute row, three rows too low here (#689).
    #[test]
    fn a_position_report_under_origin_mode_counts_from_the_top_margin() {
        let state = |stream: &[u8]| {
            let mut emu =
                super::Vt100Emulator::new(24, 80, 0, crate::graphics::DEFAULT_CAPTURE, false);
            emu.process(stream);
            EmuState::new(
                Box::new(emu),
                Responder {
                    respond: true,
                    background: (0, 0, 0),
                    foreground: (255, 255, 255),
                    cell_size: None,
                    graphics: Graphics::default(),
                    term_name: "xterm-256color".into(),
                },
                Arc::new(AtomicUsize::new(0)),
            )
        };
        let report = |state: &mut EmuState, private| {
            state
                .answer(&Query::CursorPosition { private })
                .expect("a cursor position query is answered")
        };
        let mut origin = state(b"\x1b[4;8r\x1b[?6h\x1b[2;3H");
        assert_eq!(report(&mut origin, false), b"\x1b[2;3R");
        assert_eq!(report(&mut origin, true), b"\x1b[?2;3R");
        // Without origin mode the same region reports the absolute row.
        let mut absolute = state(b"\x1b[4;8r\x1b[?6h\x1b[?6l\x1b[5;3H");
        assert_eq!(report(&mut absolute, false), b"\x1b[5;3R");
    }

    /// What the reader tells a stillness wait of what was on display between
    /// two of its looks (#899, #909, #918, #926), by output that comes as a
    /// test says.
    mod watching {
        use std::collections::VecDeque;
        use std::io;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{mpsc, Arc, Mutex};
        use std::thread;
        use std::time::{Duration, Instant};

        use super::super::{
            reader_loop, Check, EmuState, ExitWatch, Graphics, Monitor, Output, OutputEnd,
            RecordingState, Responder, Vt100Emulator, WriteRequest, DRAWN,
        };
        use super::CountingEmulator;
        use crate::console::{Console, Kind};
        use crate::emu::Emulator;
        use crate::intake::READ_AT_ONCE;
        use crate::output::Waited;

        /// The shortest pause there is on this system, before a console has
        /// said that it is the newer one.
        fn a_pause() -> std::time::Duration {
            Console::of_this_system().kind().pause()
        }

        /// The newer Windows console, which has just asked what it always
        /// asks first.
        fn passes_on() -> Console {
            let mut console = Console::starting();
            console.opening(&mut b"\x1b[6n\x1b[c".to_vec());
            console
        }

        #[derive(Clone, Copy)]
        enum Step {
            /// What one read gives.
            Read(&'static str),
            /// The application pauses.
            Pause,
            /// It waits for a reply, and goes on at once when it has it.
            Reply,
            /// It goes on at once, but the reader takes as long as a pause
            /// over what it has.
            Busy,
        }
        use Step::{Busy, Pause, Read, Reply};

        struct Script {
            steps: VecDeque<Step>,
            /// Whether it is known if there is more, as nowhere on Windows.
            says: bool,
            /// Asked since the last read whether there is.
            asked: bool,
        }

        impl Script {
            fn wait_for_more(&mut self) {
                while let Some(Pause | Reply | Busy) = self.steps.front() {
                    if let Some(Pause) = self.steps.pop_front() {
                        thread::sleep(a_pause() * 3);
                    }
                }
            }
        }

        impl Output for Script {
            fn wait(&mut self) -> Waited {
                if self.says {
                    self.wait_for_more();
                    Waited::Ready
                } else {
                    Waited::Unsaid
                }
            }

            fn more(&mut self) -> Option<bool> {
                if let (Some(Busy), true) = (self.steps.front(), self.asked) {
                    thread::sleep(a_pause() * 3);
                    self.steps.pop_front();
                }
                self.asked = true;
                self.says
                    .then(|| !matches!(self.steps.front(), Some(Pause | Reply | Busy)))
            }

            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.wait_for_more();
                self.asked = false;
                let Some(Read(text)) = self.steps.pop_front() else {
                    return Ok(0);
                };
                buf[..text.len()].copy_from_slice(text.as_bytes());
                Ok(text.len())
            }
        }

        /// A 20x4 terminal the application has drawn `text` on.
        fn showing(text: &str) -> Monitor<EmuState> {
            let mut emu = Vt100Emulator::new(4, 20, 0, crate::graphics::DEFAULT_CAPTURE, false);
            Emulator::process(&mut emu, text.as_bytes());
            state_of(Box::new(emu))
        }

        fn state_of(emu: Box<dyn Emulator>) -> Monitor<EmuState> {
            Monitor::new(EmuState::new(
                emu,
                Responder {
                    respond: true,
                    background: (0, 0, 0),
                    foreground: (255, 255, 255),
                    cell_size: None,
                    graphics: Graphics::default(),
                    term_name: "xterm-256color".into(),
                },
                Arc::new(AtomicUsize::new(0)),
            ))
        }

        /// A stillness wait begins, and looks at what is on display.
        fn look_at(shared: &Monitor<EmuState>) {
            let mut state = shared.lock();
            state.begin_watch();
            let looked = state.on_display().expect("no update is open");
            state.found(true);
            state.watch_from_here(&looked);
        }

        /// Run the reader over `output`, to its end.
        fn read_out(output: impl Output + 'static, shared: &Monitor<EmuState>) {
            let (replies, _written) = mpsc::channel::<WriteRequest>();
            reader_loop(
                Box::new(output),
                shared,
                &replies,
                &AtomicUsize::new(0),
                &AtomicUsize::new(0),
                &OutputEnd::default(),
            );
        }

        /// Output the reader takes in counts as held before it leaves the
        /// PTY, so that `output_is_in`, which looks at the PTY and then at
        /// what is held, cannot find it at neither (#921). A read that may
        /// have to wait for it is not announced: nothing is held then.
        #[test]
        fn output_counts_as_held_before_it_leaves_the_pty() {
            struct Asks {
                shared: Arc<Monitor<EmuState>>,
                says: bool,
                reads: VecDeque<&'static [u8]>,
                held: Arc<Mutex<Vec<bool>>>,
            }

            impl Output for Asks {
                fn wait(&mut self) -> Waited {
                    if self.says {
                        Waited::Ready
                    } else {
                        Waited::Unsaid
                    }
                }

                fn more(&mut self) -> Option<bool> {
                    self.says.then_some(!self.reads.is_empty())
                }

                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    self.held.lock().unwrap().push(self.shared.input_held());
                    let read = self.reads.pop_front().unwrap_or_default();
                    buf[..read.len()].copy_from_slice(read);
                    Ok(read.len())
                }
            }

            for (says, watched) in [(true, false), (true, true), (false, false), (false, true)] {
                let shared = Arc::new(showing(""));
                if watched {
                    shared.lock().begin_watch();
                }
                let held = Arc::new(Mutex::new(Vec::new()));
                let output = Asks {
                    shared: Arc::clone(&shared),
                    says,
                    reads: VecDeque::from([&b"one"[..], b"two\xe4\xb8", b"\xad", b"three"]),
                    held: Arc::clone(&held),
                };
                read_out(output, &shared);
                // Four reads and the end of the output.
                assert_eq!(*held.lock().unwrap(), [says; 5], "{says} {watched}");
                assert!(!shared.input_held(), "{says} {watched}");
                assert_eq!(shared.lock().bytes_read, 14, "{says} {watched}");
            }
        }

        /// Beside a helper that writes on and on the reader never catches up
        /// with the PTY. The child's output is in then once as much is as can
        /// have been written when the child was reaped: what the reader had
        /// taken in by then, applied or not, and what was on its way to it.
        /// No sooner, and what the helper writes from then on is not waited
        /// for (#921).
        #[test]
        fn a_child_s_output_is_in_once_all_that_can_be_its_own_is() {
            for (console, kind) in [
                (Console::of_this_system(), Console::of_this_system().kind()),
                (Console::starting(), Kind::Draws),
                (passes_on(), Kind::PassesOn),
            ] {
                let shared = Arc::new(showing(""));
                let mut watch = ExitWatch::new(Arc::clone(&shared));
                let _held = shared.take();
                let mut state = shared.lock();
                state.console = console;
                state.bytes_read = 1_000;
                state.bytes_taken.store(9_000, Ordering::SeqCst);
                watch.reaped(&mut state, Instant::now());
                state.bytes_taken.store(9_000_000, Ordering::SeqCst);
                let all = 9_000 + kind.on_its_way(state.size());
                for (applied, is_in) in [(9_000, false), (all - 1, false), (all, true)] {
                    state.bytes_read = applied;
                    assert_eq!(
                        watch.output_is_in(&state, Some(true)),
                        is_in,
                        "{applied} of {all} bytes, {kind:?}"
                    );
                }
            }
        }

        /// Where nothing says what is left (Windows), the child's output is
        /// in once the PTY was empty twice since the reap, [`DRAWN`] apart, by
        /// which time the console has drawn all it had to; and so beside a
        /// helper that writes a little all the time, which never leaves the
        /// reader without output for long (#921).
        #[test]
        fn a_child_s_output_is_in_once_the_pty_was_empty_twice() {
            let shared = Arc::new(showing(""));
            let mut watch = ExitWatch::new(Arc::clone(&shared));
            let mut state = shared.lock();
            let start = Instant::now();
            // From before the reap, which says nothing of what came later.
            state.emptied = Some((start, start + DRAWN));
            watch.reaped(&mut state, start);
            assert_eq!(state.emptied, None);
            let busy = start + DRAWN * 1000;
            for (emptied, last, is_in) in [
                (None, busy, false),
                (Some((start, start)), busy, false),
                (Some((start, start + DRAWN * 9 / 10)), busy, false),
                (Some((start, start + DRAWN)), busy, true),
                (None, start, true),
            ] {
                (state.emptied, state.last_output) = (emptied, last);
                if last == start {
                    thread::sleep(DRAWN);
                }
                assert_eq!(watch.output_is_in(&state, None), is_in, "{emptied:?}");
            }
            // Not while the reader has yet to apply some.
            let _held = shared.take();
            assert!(!watch.output_is_in(&state, None));
        }

        /// The newer Windows console gets a short grace, in which the machine
        /// may have stood still. One look that finds nothing does not say
        /// that there is nothing then, and two in a row do.
        #[test]
        fn a_silence_behind_the_newer_console_takes_two_looks() {
            let shared = Arc::new(showing(""));
            let mut watch = ExitWatch::new(Arc::clone(&shared));
            let mut state = shared.lock();
            state.console = passes_on();
            let long_ago = Instant::now() - DRAWN;
            state.last_output = long_ago;
            watch.reaped(&mut state, Instant::now());
            assert!(!watch.output_is_in(&state, None));
            // The reader was about to take some in after all.
            state.touch_by_output();
            assert!(!watch.output_is_in(&state, None));
            state.last_output = long_ago;
            assert!(!watch.output_is_in(&state, None));
            assert!(watch.output_is_in(&state, None));
        }

        /// A resize is no output. Behind the newer Windows console nothing
        /// comes in answer to one once the program has ended. A test that
        /// resized again and again put the end off each time, and no resize
        /// was ever refused.
        #[test]
        fn a_resize_does_not_put_the_end_of_the_output_off() {
            for (console, looks) in [(Console::starting(), 1), (passes_on(), 2)] {
                let shared = Arc::new(showing(""));
                let mut watch = ExitWatch::new(Arc::clone(&shared));
                let mut state = shared.lock();
                state.console = console;
                state.last_output = Instant::now() - DRAWN;
                watch.reaped(&mut state, Instant::now());
                let found = (0..looks).map(|_| {
                    // As a resize does.
                    state.touch();
                    watch.output_is_in(&state, None)
                });
                let found: Vec<bool> = found.collect();
                assert_eq!(found.last(), Some(&true), "{found:?}");
            }
        }

        /// Each read that is applied is output that came, also while more of
        /// it is to come: the end is put off from there.
        #[test]
        fn what_the_reader_applies_puts_the_end_of_the_output_off() {
            struct Notes {
                shared: Arc<Monitor<EmuState>>,
                reads: VecDeque<&'static str>,
                came: Arc<Mutex<Vec<Instant>>>,
            }

            impl Output for Notes {
                fn wait(&mut self) -> Waited {
                    Waited::Unsaid
                }

                fn more(&mut self) -> Option<bool> {
                    None
                }

                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    let came = self.shared.lock().last_output;
                    self.came.lock().unwrap().push(came);
                    thread::sleep(Duration::from_millis(1));
                    let read = self.reads.pop_front().unwrap_or_default();
                    buf[..read.len()].copy_from_slice(read.as_bytes());
                    Ok(read.len())
                }
            }

            let shared = Arc::new(showing(""));
            let came = Arc::default();
            let output = Notes {
                shared: Arc::clone(&shared),
                reads: VecDeque::from(["one", "two"]),
                came: Arc::clone(&came),
            };
            read_out(output, &shared);
            // Before each of them, and before the end.
            let came = came.lock().unwrap();
            assert!(
                came.len() == 3 && came.is_sorted_by(|a, b| a < b),
                "{came:?}"
            );
        }

        /// A resize waits for what was written before it. Where nothing says
        /// what is left of that, it goes by a silence from its own beginning
        /// on, or from the last output if that came later. Behind the console
        /// that draws it does not wait, as the old screen comes after it
        /// anyway.
        #[test]
        fn a_resize_goes_by_a_silence_where_nothing_says_what_is_left() {
            let shared = Arc::new(showing(""));
            let mut state = shared.lock();
            let now = Instant::now();
            let long_ago = now - Duration::from_secs(10);
            let soon = now + Duration::from_secs(10);
            let silence = Kind::PassesOn.silence_before_a_resize().unwrap();
            let until = |at: Instant| Some(at + silence);
            /// When to look again: `None` on the next change.
            fn next(check: Check<()>) -> Result<(), Option<Instant>> {
                match check {
                    Check::Done(()) => Ok(()),
                    Check::Wait => Err(None),
                    Check::WaitUntil(at) => Err(Some(at)),
                }
            }
            for (console, began, last, left, held, found) in [
                // The PTY says what it has, whatever the console.
                (passes_on(), soon, soon, Some(true), false, Err(None)),
                (passes_on(), long_ago, soon, Some(false), true, Err(None)),
                (passes_on(), long_ago, soon, Some(false), false, Ok(())),
                // It does not.
                (passes_on(), soon, long_ago, None, false, Err(until(soon))),
                (passes_on(), long_ago, soon, None, false, Err(until(soon))),
                (passes_on(), long_ago, long_ago, None, true, Err(None)),
                (passes_on(), long_ago, long_ago, None, false, Ok(())),
                (Console::starting(), soon, soon, None, true, Ok(())),
            ] {
                state.console = console;
                state.last_output = last;
                let says = format!("{:?} {left:?} {held}", state.console.kind());
                assert_eq!(next(state.has_taken_in(began, left, held)), found, "{says}");
            }
        }

        /// How long a pause is depends on the console, which the reader knows
        /// by what it says first, in the middle of a wait too. Here another
        /// picture is on display for 5 ms. Behind the console that passes
        /// output on the application left it there. Behind the one that
        /// draws it may be half a repaint; only a machine that stood still
        /// makes it a pause, and not every time.
        #[test]
        fn a_pause_is_shorter_behind_a_console_that_passes_output_on() {
            /// Each a read of its own, where nothing says whether there is more.
            struct Slowly(VecDeque<&'static str>);

            impl Output for Slowly {
                fn wait(&mut self) -> Waited {
                    Waited::Unsaid
                }

                fn more(&mut self) -> Option<bool> {
                    None
                }

                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    let text = self.0.pop_front().unwrap_or_default();
                    // Not asleep: on GitHub's macOS runners the shortest
                    // sleep takes longer than either console's pause.
                    let asked = Instant::now();
                    while asked.elapsed() < std::time::Duration::from_millis(5) {
                        std::hint::spin_loop();
                    }
                    buf[..text.len()].copy_from_slice(text.as_bytes());
                    Ok(text.len())
                }
            }

            let moved = |opening| {
                let shared = showing(ONE);
                shared.lock().console = Console::starting();
                look_at(&shared);
                let output = [opening, "\x1b[Hsix\x1b[2;4H", ONE];
                read_out(Slowly(output.into()), &shared);
                let state = shared.lock();
                state.watch.as_ref().expect("the wait goes on").moved
            };
            assert!((0..10).all(|_| moved("\x1b[1t\x1b[6n\x1b[c")));
            assert!((0..200).any(|_| !moved("\x1b[6n\x1b[m")));
        }

        /// A read that comes back with room to spare has emptied the PTY,
        /// where nothing else says so. One that came back full may have left
        /// some there.
        #[test]
        fn a_read_with_room_to_spare_has_emptied_the_pty() {
            struct Reads(bool, VecDeque<usize>);

            impl Output for Reads {
                fn wait(&mut self) -> Waited {
                    if self.0 {
                        Waited::Ready
                    } else {
                        Waited::Unsaid
                    }
                }

                fn more(&mut self) -> Option<bool> {
                    self.0.then_some(true)
                }

                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    let read = self.1.pop_front().unwrap_or(0);
                    buf[..read].fill(7);
                    Ok(read)
                }
            }

            for (says, reads, emptied) in [
                (false, &[READ_AT_ONCE, READ_AT_ONCE][..], false),
                (false, &[READ_AT_ONCE, READ_AT_ONCE - 1, READ_AT_ONCE], true),
                (true, &[1, 1], false),
            ] {
                let shared = showing("");
                read_out(Reads(says, reads.iter().copied().collect()), &shared);
                let found = shared.lock().emptied;
                assert_eq!(found.is_some(), emptied, "{says} {reads:?}");
                assert!(found.is_none_or(|(first, last)| first == last));
            }
        }

        /// What the reader has seen of the picture the wait looked at.
        #[derive(Debug, PartialEq, Eq)]
        enum Seen {
            /// No other.
            Nothing,
            /// Another, but at no pause.
            Passing,
            /// Another at a pause: a change.
            Change,
        }

        /// The picture the wait has looked at, and what the application
        /// draws to have it on display again.
        const ONE: &str = "\x1b[H\x1b[2Jone\r\ntwo";

        /// Give the reader `steps`, with a pause ahead of them and one after,
        /// at the end of which what they leave is compared too.
        fn seen(steps: &[Step], says: bool, recorded: bool) -> Seen {
            let shared = showing(ONE);
            // Kept to the end: the terminal knows a recorder only while it lives.
            let recording =
                recorded.then(|| Arc::new(Mutex::new(RecordingState::new(usize::MAX, usize::MAX))));
            shared
                .lock()
                .recorders
                .extend(recording.iter().map(Arc::downgrade));
            look_at(&shared);
            let bell = Read("\x07");
            let around = [&[bell, Pause][..], steps, &[Pause, bell]].concat();
            let script = Script {
                steps: around.into(),
                says,
                asked: false,
            };
            read_out(script, &shared);
            let state = shared.lock();
            assert!(state.emulator_failure().is_none());
            let watch = state.watch.as_ref().expect("the wait goes on");
            match (watch.moved, watch.strayed.is_some()) {
                (true, _) => Seen::Change,
                (false, true) => Seen::Passing,
                (false, false) => Seen::Nothing,
            }
        }

        /// Any way the output comes, with a recorder attached and without.
        #[test]
        fn another_picture_is_a_change_only_where_the_application_left_it() {
            const SIX: &str = "\x1b[Hsix\x1b[2;4H";
            let cases: &[(&str, &[Step], Seen)] = &[
                (
                    "the same drawn again in one read",
                    &[Read(ONE)],
                    Seen::Nothing,
                ),
                (
                    "the same drawn again in two, which join",
                    &[Read("\x1b[H\x1b[2Jone"), Read("\r\ntwo")],
                    Seen::Nothing,
                ),
                (
                    "the same drawn again in three, the last while the reader is busy",
                    &[Read("\x1b[H\x1b[2J"), Read("one\r\n"), Read("two")],
                    Seen::Passing,
                ),
                (
                    "another, then a pause, then the same",
                    &[Read(SIX), Pause, Read(ONE)],
                    Seen::Change,
                ),
                (
                    "the same, but not all of it before a pause",
                    &[Read("\x1b[H\x1b[2Jone"), Pause, Read("\r\ntwo")],
                    Seen::Change,
                ),
                (
                    "another behind a question that is waited on",
                    &[Read("\x1b[Hsix\x1b[6n"), Reply, Read(ONE)],
                    Seen::Change,
                ),
                (
                    "a question in the middle that nobody waits on",
                    &[Read("\x1b[H\x1b[2J"), Read("one\x1b[6n"), Read("\r\ntwo")],
                    Seen::Passing,
                ),
                (
                    "another, and the next output while the reader is busy",
                    &[Read("\x1b[Hsix"), Busy, Read(ONE)],
                    Seen::Passing,
                ),
                (
                    "the same in an update that takes a pause",
                    &[
                        Read("\x1b[?2026h\x1b[2J"),
                        Pause,
                        Read("\x1b[Hone\r\ntwo\x1b[?2026l"),
                    ],
                    Seen::Nothing,
                ),
                (
                    "another in an update, on display in the next",
                    &[
                        Read("\x1b[?2026h\x1b[Hsix\x1b[?2026l\x1b[?2026h\x1b[2J"),
                        Pause,
                        Read("\x1b[Hone\r\ntwo\x1b[?2026l"),
                    ],
                    Seen::Change,
                ),
                (
                    "another drawn behind an update, on display in the next",
                    &[
                        Read("\x1b[?2026h\x1b[H\x1b[?2026lsix\x1b[?2026h\x1b[2J"),
                        Pause,
                        Read("\x1b[Hone\r\ntwo\x1b[?2026l"),
                    ],
                    Seen::Change,
                ),
                (
                    "another in an update, and the same in the next, in one read",
                    &[Read(
                        "\x1b[?2026h\x1b[Hsix\x1b[?2026l\
                         \x1b[?2026h\x1b[Hone\x1b[2;4H\x1b[?2026l",
                    )],
                    Seen::Nothing,
                ),
            ];
            for recorded in [false, true] {
                for (what, steps, expected) in cases {
                    assert_eq!(seen(steps, true, recorded), *expected, "{what}, {recorded}");
                }
            }
        }

        /// Output that comes while the reader applies what came before, by
        /// how many bytes it has applied: a reader that takes its time, on
        /// any machine.
        struct Timed {
            /// The next output, and after how many bytes it comes.
            comes: VecDeque<(usize, &'static str)>,
            applied: Arc<AtomicUsize>,
            /// The stillness wait that begins while the reader waits.
            waits: Option<Arc<Monitor<EmuState>>>,
        }

        impl Timed {
            fn has_come(&self) -> bool {
                let applied = self.applied.load(Ordering::SeqCst);
                self.comes.front().is_none_or(|&(at, _)| at <= applied)
            }
        }

        impl Output for Timed {
            fn wait(&mut self) -> Waited {
                if let Some(shared) = self.waits.take() {
                    look_at(&shared);
                }
                if !self.has_come() {
                    thread::sleep(a_pause() * 3);
                    self.applied.store(self.comes[0].0, Ordering::SeqCst);
                }
                Waited::Ready
            }

            fn more(&mut self) -> Option<bool> {
                Some(self.has_come())
            }

            /// All of it that has come, as a PTY gives it.
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let mut all = String::new();
                while !self.comes.is_empty() && self.has_come() {
                    all.push_str(self.comes.pop_front().unwrap().1);
                }
                buf[..all.len()].copy_from_slice(all.as_bytes());
                Ok(all.len())
            }
        }

        /// How long the application paused does not depend on the reader
        /// (#909). Another picture that it leaves on display for longer than
        /// a pause is a change, also where that is over before the reader has
        /// applied it. That missed one of two pictures in turn, shown for
        /// 6 ms, in a debug build on 120x40, and the wait settled on the other.
        #[test]
        fn a_pause_is_seen_by_a_reader_that_is_behind() {
            // Bells take the reader's time and leave the picture as it is.
            // The same as before comes again while it is busy with them.
            let bells: &'static str = Box::leak("\x07".repeat(3000).into());
            for waits_already in [true, false] {
                for (what, at) in [("in one read", 0), ("in two", 1), ("the rest late", 600)] {
                    let mut emu = Vt100Emulator::new(4, 20, 0, 0, false);
                    Emulator::process(&mut emu, ONE.as_bytes());
                    let applied = Arc::new(AtomicUsize::new(0));
                    let shared = Arc::new(state_of(Box::new(CountingEmulator {
                        inner: Box::new(emu),
                        snapshots: Arc::default(),
                        applied: Arc::clone(&applied),
                        pace: a_pause() * 2,
                    })));
                    if waits_already {
                        look_at(&shared);
                    }
                    let six = (at, "\x1b[Hsix\x1b[2;4H");
                    let output = Timed {
                        comes: VecDeque::from([(0, bells), six, (2000, ONE)]),
                        applied,
                        waits: (!waits_already).then(|| Arc::clone(&shared)),
                    };
                    read_out(output, &shared);
                    let state = shared.lock();
                    let watch = state.watch.as_ref().expect("the wait goes on");
                    assert!(watch.moved, "{what}, waits already: {waits_already}");
                }
            }
        }

        /// What an application writes a little at a time is applied together,
        /// unless it paused in between. With a lock, a comparison and a turn
        /// for the waiter for every few bytes the reader fell behind, and a
        /// page that did not change was not found still.
        #[test]
        fn what_is_written_a_little_at_a_time_is_applied_together() {
            let applied = Arc::new(AtomicUsize::new(0));
            let shared = state_of(Box::new(CountingEmulator {
                inner: Box::new(Vt100Emulator::new(4, 20, 0, 0, false)),
                snapshots: Arc::default(),
                applied: Arc::clone(&applied),
                pace: std::time::Duration::ZERO,
            }));
            look_at(&shared);
            // Ten bytes at a time, all while the reader applies the first 3000.
            let first: &'static str = Box::leak("\x07".repeat(3000).into());
            let writes = (0..100).map(|n| (n * 30, "0123456\x07\r\n"));
            let output = Timed {
                comes: std::iter::once((0, first)).chain(writes).collect(),
                applied,
                waits: None,
            };
            read_out(output, &shared);
            let state = shared.lock();
            assert_eq!((state.reads, state.bytes_read), (2, 4000));
        }

        /// Reads that join make a piece like one read: no longer than one can
        /// be, inside a character at its end if the last of them ended there,
        /// and counted once among what the reader holds.
        #[test]
        fn reads_that_join_are_as_one_read() {
            const PIECES: usize = 3 * READ_AT_ONCE;

            /// Gives 3000 bytes a read at most, and what is beyond `PIECES` only
            /// once it is waited for.
            struct Bytes {
                shared: Arc<Monitor<EmuState>>,
                left: VecDeque<u8>,
                may_go_on: bool,
                split: Arc<Mutex<Vec<bool>>>,
            }

            impl Output for Bytes {
                fn wait(&mut self) -> Waited {
                    let split = self.shared.lock().utf8_pending;
                    self.split.lock().unwrap().push(split);
                    self.may_go_on = self.left.len() == 1;
                    Waited::Ready
                }

                fn more(&mut self) -> Option<bool> {
                    Some(self.may_go_on || self.left.len() > 1)
                }

                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    let kept = usize::from(!self.may_go_on);
                    let read = (self.left.len() - kept).min(3000).min(buf.len());
                    for (at, byte) in buf.iter_mut().zip(self.left.drain(..read)) {
                        *at = byte;
                    }
                    Ok(read)
                }
            }

            let shared = Arc::new(showing(""));
            look_at(&shared);
            let split = Arc::new(Mutex::new(Vec::new()));
            // An accent, whose second byte comes behind a wait.
            let mut text = vec![7; PIECES - 1];
            text.extend("\u{e9}".as_bytes());
            let output = Bytes {
                shared: Arc::clone(&shared),
                left: text.into(),
                may_go_on: false,
                split: Arc::clone(&split),
            };
            read_out(output, &shared);
            assert_eq!(*split.lock().unwrap(), [true]);
            assert_eq!(shared.input_counts(), (4, 4));
            let mut state = shared.lock();
            assert_eq!((state.reads, state.bytes_read), (4, PIECES as u64 + 1));
            assert_eq!(state.snapshot().row_text(0).trim_end(), "\u{e9}");
        }

        /// The reader does not read far ahead of the screen, however an
        /// application that never pauses writes: what a wait finds still is
        /// handed back once what the reader holds has been applied, and may be
        /// long gone by then. Nor is it kept from applying what it has by one
        /// that writes a byte at a time, and so always has one more when the
        /// reader looks.
        #[test]
        fn the_screen_is_not_far_behind_output_without_a_pause() {
            struct Bytes {
                at_once: usize,
                left: usize,
                taken: usize,
                applied: Arc<AtomicUsize>,
                ahead: Arc<AtomicUsize>,
            }

            impl Output for Bytes {
                fn wait(&mut self) -> Waited {
                    Waited::Ready
                }

                fn more(&mut self) -> Option<bool> {
                    Some(true)
                }

                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    let read = self.at_once.min(self.left).min(buf.len());
                    buf[..read].fill(7);
                    self.left -= read;
                    self.taken += read;
                    let ahead = self.taken - self.applied.load(Ordering::SeqCst);
                    self.ahead.fetch_max(ahead, Ordering::SeqCst);
                    Ok(read)
                }
            }

            // The most is a full queue and, not in it any more, the piece being
            // applied.
            for (at_once, all, most) in [(1, 2000, 19), (4095, 200_000, 24 * 1024)] {
                let applied = Arc::new(AtomicUsize::new(0));
                let ahead = Arc::new(AtomicUsize::new(0));
                let shared = state_of(Box::new(CountingEmulator {
                    inner: Box::new(Vt100Emulator::new(4, 20, 0, 0, false)),
                    snapshots: Arc::default(),
                    applied: Arc::clone(&applied),
                    pace: std::time::Duration::ZERO,
                }));
                look_at(&shared);
                let output = Bytes {
                    at_once,
                    left: all,
                    taken: 0,
                    applied,
                    ahead: Arc::clone(&ahead),
                };
                read_out(output, &shared);
                assert_eq!(shared.lock().bytes_read, all as u64);
                let ahead = ahead.load(Ordering::SeqCst);
                assert!(ahead <= most, "{at_once} at once: {ahead} bytes ahead");
            }
        }

        /// The screen a terminal goes on showing inside an update has the
        /// bells rung since the update began: none of them is held back, and
        /// the counts of the screen a stillness wait returns are current.
        #[test]
        fn a_bell_rung_inside_an_update_has_rung() {
            let shared = showing(ONE);
            look_at(&shared);
            let output = Script {
                steps: VecDeque::from([Read("\x07\x1b[?2026h\x07\x1bg\x1b[Hsix\x07")]),
                says: true,
                asked: false,
            };
            read_out(output, &shared);
            let mut state = shared.lock();
            let shown = state.on_display().expect("kept at the Begin");
            let looked = state.watch.as_ref().and_then(|watch| watch.looked.as_ref());
            assert!(shown.same_picture(looked.expect("the wait looked")));
            assert_eq!((shown.bells(), shown.visual_bells()), (3, 1));
            assert_eq!(state.snapshot().bells(), 3);
        }

        /// The screen from before an update is kept for a stillness wait only
        /// if the update is still open where the read ends, as nobody can
        /// look before then. However many a read begins and ends, with an End
        /// or by a hard reset, that is one snapshot, beside the eight of the
        /// frames the ring keeps.
        #[test]
        fn an_update_that_ends_within_the_read_costs_no_snapshot() {
            for (update, frames) in [("\x1b[?2026hx\x1b[?2026l", 8), ("\x1b[?2026hx\x1bc", 0)] {
                let snapshots = Arc::new(AtomicUsize::new(0));
                let emu = Vt100Emulator::new(4, 20, 0, 0, false);
                let shared = state_of(Box::new(CountingEmulator {
                    inner: Box::new(emu),
                    snapshots: Arc::clone(&snapshots),
                    applied: Arc::default(),
                    pace: std::time::Duration::ZERO,
                }));
                look_at(&shared);
                let looked = snapshots.load(Ordering::SeqCst);
                let read = update.repeat(300) + "six\x1b[?2026hx";
                let output = Script {
                    steps: VecDeque::from([Read(Box::leak(read.into()))]),
                    says: true,
                    asked: false,
                };
                read_out(output, &shared);
                let taken = snapshots.load(Ordering::SeqCst) - looked;
                assert_eq!(taken, frames + 1, "{update:?}");
            }
        }

        /// However many updates one read ends, only what is on display after
        /// the last counts, with a recorder attached and without. Beyond
        /// eight, the ring's length, the first ones were compared only with
        /// a recorder (#926).
        #[test]
        fn a_recorder_changes_nothing_a_stillness_wait_sees() {
            fn read(updates: usize) -> &'static str {
                let six = "\x1b[?2026h\x1b[Hsix\x1b[2;4H\x1b[?2026l";
                let one = "\x1b[?2026h\x1b[Hone\x1b[2;4H\x1b[?2026l";
                Box::leak((six.to_owned() + &one.repeat(updates)).into_boxed_str())
            }
            for updates in [1, 7, 8, 9, 20] {
                for recorded in [false, true] {
                    let seen = seen(&[Read(read(updates))], true, recorded);
                    assert_eq!(seen, Seen::Nothing, "{updates}, {recorded}");
                }
            }
        }

        /// Where nothing says whether there is more, a pause is a read that
        /// had to wait for one. A machine that is slow between two reads can
        /// look like one, so each case has a few tries.
        #[test]
        fn a_pause_is_known_by_the_wait_for_the_next_read_too() {
            const SIX: &str = "\x1b[Hsix\x1b[2;4H";
            let cases: &[(&[Step], Seen)] = &[
                (
                    &[Read("\x1b[H\x1b[2J"), Read("one\r\n"), Read("two")],
                    Seen::Passing,
                ),
                (&[Read(SIX), Pause, Read(ONE)], Seen::Change),
                (&[Read("\x1b[Hsix\x1b[6n"), Reply, Read(ONE)], Seen::Change),
            ];
            for (n, (steps, expected)) in cases.iter().enumerate() {
                let seen: Vec<_> = (0..20)
                    .map(|_| seen(steps, false, false))
                    .take_while(|seen| seen != expected)
                    .collect();
                assert!(seen.len() < 20, "case {n}: {seen:?}");
            }
        }
    }

    /// The reader turns an emulator panic into state every wait can report,
    /// instead of dying and leaving the grid frozen (#211).
    #[test]
    fn an_emulator_panic_is_recorded_rather_than_lost() {
        let shared = panicking_state();
        let (replies, _) = std::sync::mpsc::channel();
        let pending = AtomicUsize::new(0);
        let queued = AtomicUsize::new(0);

        assert!(
            shared.lock().emulator_failure().is_none(),
            "healthy to start"
        );

        // The emulator panics on the first chunk. The reader must catch it,
        // record it, and still drain to EOF — a reader that stops draining
        // leaves the child blocked writing into a full buffer.
        // (A "thread panicked" line on stderr here is the caught panic, and
        // is expected: the default hook still runs.)
        reader_loop(
            Box::new(ReadOnly(std::io::Cursor::new(b"first\nsecond\n".to_vec()))),
            &shared,
            &replies,
            &pending,
            &queued,
            &OutputEnd::default(),
        );

        let guard = shared.lock();
        let failure = guard
            .emulator_failure()
            .expect("the panic must be recorded, not swallowed");
        match failure {
            Error::Emulator { detail, screen } => {
                assert!(
                    detail.contains("attempt to subtract with overflow"),
                    "the emulator's own message belongs in the error: {detail}"
                );
                // The frozen screen: the last one taken while the emulator
                // was still coherent, and `snapshot` is never called again
                // (PanickingEmulator asserts if it is).
                assert_eq!(screen.size(), (2, 1));
                assert_eq!(screen.text().trim_end(), "ok");
            }
            other => panic!("expected Error::Emulator, got {other}"),
        }
        assert!(
            guard.eof,
            "the drain must keep running to EOF after a panic"
        );
    }

    #[test]
    fn a_panic_payload_becomes_the_error_detail() {
        assert_eq!(panic_detail(&"borrowed"), "borrowed");
        assert_eq!(panic_detail(&String::from("owned")), "owned");
        assert_eq!(
            panic_detail(&7_u32),
            "the emulator panicked with no message"
        );

        // Through a real `catch_unwind` payload, which is the only shape
        // that matters: `&payload` on the returned `Box<dyn Any + Send>`
        // unsizes to a `&dyn Any` holding the box, and every downcast
        // misses. This asserts the deref the caller has to write.
        let literal = super::panic::catch_unwind(|| panic!("static message")).unwrap_err();
        assert_eq!(panic_detail(&*literal), "static message");
        let formatted = super::panic::catch_unwind(|| panic!("{} {}", "formatted", 7)).unwrap_err();
        assert_eq!(panic_detail(&*formatted), "formatted 7");
    }

    /// The case of a variable's name counts on Unix, where `Path` is another
    /// variable than `PATH`, and not on Windows, where it is the usual
    /// spelling of the same one (#949).
    #[test]
    fn a_variable_is_found_by_the_platform_s_own_rule() {
        use super::{same_variable, variable};

        for (key, name, on_unix, on_windows) in [
            ("PATH", "PATH", true, true),
            ("Path", "PATH", false, true),
            ("path", "PATH", false, true),
            ("Term", "TERM", false, true),
            ("PATHEXT", "PATH", false, false),
            ("PAT", "PATH", false, false),
            ("", "PATH", false, false),
        ] {
            assert_eq!(same_variable(key.as_ref(), name, false), on_unix, "{key}");
            assert_eq!(same_variable(key.as_ref(), name, true), on_windows, "{key}");
        }

        let envs = [("Path", "a"), ("PATH", "b"), ("PATH", "c"), ("path", "d")]
            .map(|(key, value)| (key.into(), value.into()));
        let last = if cfg!(windows) { "d" } else { "c" };
        assert_eq!(variable(&envs, "PATH"), Some(last.as_ref()));
        assert_eq!(variable(&envs, "TERM"), None);
    }

    /// One column panics on a wide character and one row panics on a wrap,
    /// in both profiles, so the floor is two per axis (#211).
    #[test]
    fn the_size_floor_is_two_on_both_axes() {
        for (cols, rows) in [
            (0, 24),
            (80, 0),
            (0, 0),
            (1, 8),
            (80, 1),
            (1, 1),
            (2, 1),
            (1, 2),
        ] {
            let err = check_size(cols, rows).expect_err(&format!("{cols}x{rows} must be refused"));
            assert!(matches!(err, Error::Size { .. }), "{cols}x{rows}: {err}");
        }
        for (cols, rows) in [(2, 2), (2, 8), (80, 24), (1000, 1000)] {
            assert!(
                check_size(cols, rows).is_ok(),
                "{cols}x{rows} must be allowed"
            );
        }
        assert!(check_size(1001, 24).is_err());
    }

    /// The modifier bits ride on the wheel code exactly as on a button.
    #[test]
    fn wheel_chords_add_the_xterm_modifier_bits() {
        assert_eq!(ScrollChord::from(Scroll::Up).code(), 64);
        assert_eq!(Scroll::Down.shift().code(), 65 + 4);
        assert_eq!(Scroll::Left.alt().code(), 66 + 8);
        assert_eq!(Scroll::Up.ctrl().code(), 64 + 16);
        assert_eq!(Scroll::Right.ctrl().alt().shift().code(), 67 + 28);
    }

    /// A screen past which `gone` rows have scrolled, the newest `kept` of
    /// them kept.
    fn with_history(gone: usize, kept: usize) -> Screen {
        let mut rows = RowLog::<Arc<str>>::default();
        rows.pass_over(gone - kept);
        for n in 0..kept {
            rows.push_back(Arc::from(format!("row {n}")));
        }
        let state = TermState {
            scrollback: rows.shared(),
            ..TermState::default()
        };
        let cells = vec![Cell::new("x".into(), Style::default(), false, false)];
        Screen::from_parts(1, 1, 0, 0, true, cells, state)
    }

    /// Silent without history, grammatical with it, and it names the remedy:
    /// where the rows are, or how to keep them when the history did not
    /// (#955).
    #[test]
    fn the_history_note_speaks_only_when_rows_have_scrolled() {
        let note = |gone, kept| history_note(&with_history(gone, kept));
        assert_eq!(note(0, 0), "");
        assert_eq!(
            note(1, 1),
            " — note: 1 row has scrolled off the top and is not on this screen; if the text \
             you are waiting for is in it, Screen::full_text() spans history"
        );
        assert_eq!(
            note(12, 12),
            " — note: 12 rows have scrolled off the top and are not on this screen; if the \
             text you are waiting for is among them, Screen::full_text() spans history"
        );
        assert_eq!(
            note(496, 10),
            " — note: 496 rows have scrolled off the top and are not on this screen, and the \
             history keeps only the newest 10; if the text you are waiting for is among \
             those, Screen::full_text() spans history, and if it is older, raise \
             TerminalBuilder::scrollback"
        );
        assert_eq!(
            note(496, 0),
            " — note: 496 rows have scrolled off the top and are not on this screen, nor in \
             the history; if the text you are waiting for is among them, raise \
             TerminalBuilder::scrollback to find it in Screen::full_text()"
        );
        assert_eq!(
            note(1, 0),
            " — note: 1 row has scrolled off the top and is not on this screen, nor in the \
             history; if the text you are waiting for is in it, raise \
             TerminalBuilder::scrollback to find it in Screen::full_text()"
        );
    }

    #[test]
    fn mouse_in_grid_accepts_the_bottom_right_cell() {
        assert!(check_mouse_in_grid(19, 4, 20, 5).is_ok());
        assert!(check_mouse_in_grid(0, 0, 20, 5).is_ok());
    }

    #[test]
    fn mouse_in_grid_refuses_one_past_each_edge() {
        for (col, row) in [(20u16, 0), (0, 5), (20, 5), (u16::MAX, u16::MAX)] {
            let err = check_mouse_in_grid(col, row, 20, 5).unwrap_err();
            assert!(matches!(err, Error::Input { .. }), "got: {err}");
            let msg = err.to_string();
            assert!(msg.contains(&format!("({col}, {row})")), "{msg}");
            assert!(msg.contains("20x5"), "{msg}");
        }
    }

    #[test]
    fn a_horizontal_drag_visits_every_column() {
        assert_eq!(
            cells_between((5, 4), (9, 4)),
            vec![(6, 4), (7, 4), (8, 4), (9, 4)]
        );
    }

    #[test]
    fn a_backwards_drag_steps_backwards() {
        assert_eq!(cells_between((9, 4), (6, 4)), vec![(8, 4), (7, 4), (6, 4)]);
    }

    #[test]
    fn a_vertical_drag_visits_every_row() {
        assert_eq!(cells_between((3, 1), (3, 4)), vec![(3, 2), (3, 3), (3, 4)]);
    }

    /// A diagonal interpolates both axes, and the short axis turns over
    /// mid-run rather than all at the end — a straight line, not an L.
    #[test]
    fn a_diagonal_drag_interpolates_both_axes() {
        assert_eq!(
            cells_between((0, 0), (4, 2)),
            vec![(1, 1), (2, 1), (3, 2), (4, 2)]
        );
        // Steps are driven by the longer axis, so no cell is visited twice.
        let path = cells_between((0, 0), (8, 3));
        assert_eq!(path.len(), 8);
        assert_eq!(path.last(), Some(&(8, 3)));
    }

    #[test]
    fn a_drag_that_stays_in_its_cell_crosses_none() {
        assert_eq!(cells_between((7, 7), (7, 7)), Vec::<(u16, u16)>::new());
        // One cell or more still reports each cell crossed.
        assert_eq!(cells_between((7, 7), (8, 7)), vec![(8, 7)]);
    }

    /// The endpoints are exact — an off-by-one here would put a drop target
    /// one cell away from where the test asked for it.
    #[test]
    fn interpolation_always_lands_on_the_destination() {
        for to in [(1u16, 0u16), (0, 1), (37, 5), (5, 37), (200, 199)] {
            let path = cells_between((0, 0), to);
            assert_eq!(path.last(), Some(&to), "from (0,0) to {to:?}");
            assert!(
                !path.contains(&(0, 0)),
                "the press already reported the origin"
            );
        }
    }

    /// Every handle a spawn opened closes under the lifecycle lock (#633),
    /// told by probes that note, as each is dropped, whether this thread
    /// held the lock.
    #[cfg(unix)]
    mod opening {
        use std::io;
        use std::sync::mpsc;
        use std::sync::{Arc, Mutex};
        use std::thread;
        use std::time::Duration;

        use portable_pty::{CommandBuilder, MasterPty, PtyPair, PtySize, SlavePty};

        use super::super::{pty_lifecycle_guard, MasterDup, Opening, OutputEnd, HOLDS_LIFECYCLE};

        type Log = Arc<Mutex<Vec<(&'static str, bool)>>>;

        struct Probe(&'static str, Log);

        impl Drop for Probe {
            fn drop(&mut self) {
                self.1.lock().unwrap().push((self.0, HOLDS_LIFECYCLE.get()));
            }
        }

        impl io::Write for Probe {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl SlavePty for Probe {
            fn spawn_command(
                &self,
                _: CommandBuilder,
            ) -> anyhow::Result<Box<dyn portable_pty::Child + Send + Sync>> {
                anyhow::bail!("a probe spawns nothing")
            }
        }

        impl MasterPty for Probe {
            fn resize(&self, _: PtySize) -> anyhow::Result<()> {
                Ok(())
            }
            fn get_size(&self) -> anyhow::Result<PtySize> {
                Ok(PtySize::default())
            }
            fn try_clone_reader(&self) -> anyhow::Result<Box<dyn io::Read + Send>> {
                anyhow::bail!("a probe has no reader")
            }
            fn take_writer(&self) -> anyhow::Result<Box<dyn io::Write + Send>> {
                anyhow::bail!("a probe has no writer")
            }
            fn process_group_leader(&self) -> Option<libc::pid_t> {
                None
            }
            fn as_raw_fd(&self) -> Option<std::os::fd::RawFd> {
                None
            }
            fn tty_name(&self) -> Option<std::path::PathBuf> {
                None
            }
        }

        /// An opening, its writer shared with a reader thread that outlives
        /// it, as a spawn's is.
        fn opening(log: &Log) -> (Opening, super::super::SharedWriter) {
            let writer: super::super::SharedWriter =
                Arc::new(Mutex::new(Some(Box::new(Probe("writer", Arc::clone(log))))));
            let opening = Opening {
                pair: Some(PtyPair {
                    slave: Box::new(Probe("slave", Arc::clone(log))),
                    master: Box::new(Probe("master", Arc::clone(log))),
                }),
                writer: Some(Arc::clone(&writer)),
                lifecycle: Some(pty_lifecycle_guard()),
            };
            (opening, writer)
        }

        #[test]
        fn a_failed_spawn_closes_everything_before_it_releases_the_lock() {
            let log = Log::default();
            let (opening, _reader_s_copy) = opening(&log);
            drop(opening);
            assert_eq!(
                *log.lock().unwrap(),
                [("writer", true), ("slave", true), ("master", true)]
            );
            assert!(!HOLDS_LIFECYCLE.get(), "the lock outlived the opening");
        }

        #[test]
        fn a_spawn_closes_the_slave_under_the_lock_and_keeps_the_master() {
            let log = Log::default();
            let (opening, _terminal_s_copy) = opening(&log);
            let master = opening.spawned();
            assert_eq!(*log.lock().unwrap(), [("slave", true)]);
            assert!(!HOLDS_LIFECYCLE.get(), "the lock outlived the opening");
            drop(master);
            assert_eq!(*log.lock().unwrap(), [("slave", true), ("master", false)]);
        }

        /// A master duplicate dropped by a thread that holds the lock, as a
        /// failing spawn drops its reader or a responder closure, closes
        /// under that lock instead of waiting on it forever.
        #[test]
        fn a_master_duplicate_dropped_under_the_lock_does_not_wait_for_it() {
            let log = Log::default();
            let (done, finished) = mpsc::channel();
            let held = Arc::clone(&log);
            thread::spawn(move || {
                let lifecycle = pty_lifecycle_guard();
                drop(MasterDup(Some(Probe("duplicate", held))));
                drop(lifecycle);
                let _ = done.send(());
            });
            finished
                .recv_timeout(Duration::from_secs(30))
                .expect("the drop deadlocked on the lock its own thread held");
            assert_eq!(*log.lock().unwrap(), [("duplicate", true)]);
        }

        /// The reader takes the lifecycle lock to close its duplicate of the
        /// master and at no other time. It reads with the lock released, so
        /// a teardown holding the lock never waits on a read, and the order
        /// `Drop` closes its own handles in owes nothing to the reader
        /// (#707).
        #[test]
        fn the_reader_takes_the_lock_to_close_its_duplicate_and_not_to_read() {
            use std::sync::atomic::AtomicUsize;

            use super::super::{
                reader_loop, EmuState, Graphics, Monitor, ReadOnly, Responder, Vt100Emulator,
            };

            /// As many one-byte reads as it is given, then end of stream.
            struct Reads(u8, Log);

            impl io::Read for Reads {
                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    self.1.lock().unwrap().push(("read", HOLDS_LIFECYCLE.get()));
                    if self.0 == 0 {
                        return Ok(0);
                    }
                    self.0 -= 1;
                    buf[0] = b'x';
                    Ok(1)
                }
            }

            impl Drop for Reads {
                fn drop(&mut self) {
                    self.1
                        .lock()
                        .unwrap()
                        .push(("close", HOLDS_LIFECYCLE.get()));
                }
            }

            let log = Log::default();
            let shared = Monitor::new(EmuState::new(
                Box::new(Vt100Emulator::new(
                    4,
                    20,
                    0,
                    crate::graphics::DEFAULT_CAPTURE,
                    false,
                )),
                Responder {
                    respond: true,
                    background: (0, 0, 0),
                    foreground: (255, 255, 255),
                    cell_size: None,
                    graphics: Graphics::default(),
                    term_name: "xterm-256color".into(),
                },
                Arc::new(AtomicUsize::new(0)),
            ));
            let (replies, _) = std::sync::mpsc::channel();
            // On this thread, as the reader thread runs it: the duplicate
            // is the loop's, and closes as the loop returns.
            reader_loop(
                Box::new(ReadOnly(MasterDup(Some(Reads(2, Arc::clone(&log)))))),
                &shared,
                &replies,
                &AtomicUsize::new(0),
                &AtomicUsize::new(0),
                &OutputEnd::default(),
            );
            assert_eq!(
                *log.lock().unwrap(),
                [
                    ("read", false),
                    ("read", false),
                    ("read", false),
                    ("close", true)
                ]
            );
            assert!(!HOLDS_LIFECYCLE.get(), "the lock outlived the reader");
        }
    }
}
