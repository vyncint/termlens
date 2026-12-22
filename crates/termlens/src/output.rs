//! Where the reader thread's bytes come from: the PTY's output, with a way
//! to wait for it that ends when the terminal is dropped.
//!
//! A `read(2)` that sleeps on the master ends when output comes, or once
//! every process has let go of the terminal, and nothing `Drop` can do ends
//! it sooner: a helper that left the program's group with `setsid` and kept
//! its terminal kept the reader asleep, and with it two threads, two
//! descriptors and the PTY, for as long as it ran (#917). So the reader
//! never sleeps in a read: it waits for output with [`Output::wait`] first.

use std::io::{self, Read};

/// What ended a wait for output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waited {
    /// A read will not wait: there is output, or the end of it.
    Ready,
    /// Nothing says whether a read would wait.
    Unsaid,
    /// The terminal was dropped, and what was left to read has been read.
    #[cfg(unix)]
    Dropped,
}

/// The output of a PTY, as the reader thread takes it in.
pub(crate) trait Output: Send {
    /// Wait until a [`read`](Self::read) would not, where that can be told.
    fn wait(&mut self) -> Waited;

    /// Whether there is more to read now, or the end of it: `None` where
    /// nothing says.
    fn more(&mut self) -> Option<bool>;

    /// Take in what is there; `Ok(0)` is the end of the output.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
}

/// More than a PTY holds of what nobody has read yet: about 22 KB on Linux,
/// measured. Not measured elsewhere, and so with more to spare.
pub(crate) const PTY_HOLDS: usize = if cfg!(target_os = "linux") {
    32 * 1024
} else {
    64 * 1024
};

/// Whether the PTY of `master` has output nobody has read yet, or the end of
/// it: `None` where nothing says.
#[cfg(unix)]
pub(crate) fn left_to_read(master: &dyn portable_pty::MasterPty) -> Option<bool> {
    polled::look(master.as_raw_fd()?, std::time::Duration::ZERO)
        .ok()
        .map(|found| found != polled::Look::Nothing)
}

#[cfg(not(unix))]
pub(crate) fn left_to_read(_master: &dyn portable_pty::MasterPty) -> Option<bool> {
    None
}

/// Output that can only be read, as Windows gives it: nothing says whether
/// a read would wait, and the reader finds out in one. It ends with the
/// pseudo console, which `Drop` closes.
pub(crate) struct ReadOnly<R>(pub(crate) R);

impl<R: Read + Send> Output for ReadOnly<R> {
    fn wait(&mut self) -> Waited {
        Waited::Unsaid
    }

    fn more(&mut self) -> Option<bool> {
        None
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(unix)]
pub(crate) use polled::Polled;

#[cfg(unix)]
mod polled {
    use std::io::{self, Read};
    use std::os::fd::{AsRawFd, RawFd};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use super::{Output, Waited, PTY_HOLDS};

    /// How often a wait for output looks whether the terminal was dropped.
    /// A pipe that `Drop` writes to would say so at once, and cost every
    /// terminal two descriptors for as long as it lives.
    const LOOK_FOR_A_DROP: Duration = Duration::from_millis(50);

    /// What there is to read of a master.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Look {
        /// Nothing yet.
        Nothing,
        /// Output, or the end of it: a read tells.
        Something,
        /// The end: no process has the terminal open, and nothing is left.
        TheEnd,
    }

    /// Look at `master`, for `limit` if there is nothing to read, with
    /// `poll(2)`: `select(2)` on macOS, whose `poll` does not work on every
    /// device, which is why this goes through the PTY layer's own
    /// `filedescriptor`. That says nothing of a hang-up, so there the end is
    /// `Something`.
    pub(super) fn look(master: RawFd, limit: Duration) -> io::Result<Look> {
        let mut master = [filedescriptor::pollfd {
            fd: master,
            events: filedescriptor::POLLIN,
            revents: 0,
        }];
        loop {
            return match filedescriptor::poll(&mut master, Some(limit)) {
                Ok(0) => Ok(Look::Nothing),
                Ok(_) => {
                    let found = master[0].revents;
                    let hung_up = found & filedescriptor::POLLHUP != 0;
                    Ok(if hung_up && found & filedescriptor::POLLIN == 0 {
                        Look::TheEnd
                    } else {
                        Look::Something
                    })
                }
                // A signal came first. One who can wait looks again anyway.
                Err(e) if interrupted(&e) && limit.is_zero() => continue,
                Err(e) if interrupted(&e) => Ok(Look::Nothing),
                Err(e) => Err(io::Error::other(e)),
            };
        }
    }

    /// Whether a signal ended a look, as `poll(2)` says it or as `select(2)`.
    pub(super) fn interrupted(e: &filedescriptor::Error) -> bool {
        use filedescriptor::Error::{Io, Poll};
        matches!(e, Poll(e) | Io(e) if e.kind() == io::ErrorKind::Interrupted)
    }

    /// A PTY master, waited for before it is read.
    pub(crate) struct Polled<R> {
        master: R,
        /// Set by `Drop` once the child has been stopped.
        dropped: Arc<AtomicBool>,
        /// The bytes read since the terminal was dropped. No more than
        /// [`PTY_HOLDS`] are: a [`Recorder`](crate::Recorder) kept past its
        /// terminal has all the application drew then, and a helper that
        /// writes on and on to a screen nobody holds has a bound.
        read_since: usize,
        /// The end was found, so that no read has to find it: a read waits
        /// for output if a process has opened the terminal again just before.
        ended: bool,
    }

    impl<R: AsRawFd> Polled<R> {
        pub(crate) fn new(master: R, dropped: Arc<AtomicBool>) -> Self {
            Self {
                master,
                dropped,
                read_since: 0,
                ended: false,
            }
        }

        /// Whether a read would not wait, found out within `limit`.
        fn ready_within(&mut self, limit: Duration) -> io::Result<bool> {
            let mut found = look(self.master.as_raw_fd(), limit)?;
            if found == Look::TheEnd {
                // Once more: the program may have written just before it let
                // go of the terminal, after the look for output and before
                // the one for a hang-up. And one that has opened the
                // terminal again goes on.
                found = look(self.master.as_raw_fd(), Duration::ZERO)?;
                self.ended = found == Look::TheEnd;
            }
            Ok(found != Look::Nothing)
        }
    }

    impl<R: Read + AsRawFd + Send> Output for Polled<R> {
        fn wait(&mut self) -> Waited {
            loop {
                let dropped = self.dropped.load(Ordering::SeqCst);
                if dropped && self.read_since >= PTY_HOLDS {
                    return Waited::Dropped;
                }
                let limit = if dropped {
                    Duration::ZERO
                } else {
                    LOOK_FOR_A_DROP
                };
                match self.ready_within(limit) {
                    Ok(true) => return Waited::Ready,
                    Ok(false) if dropped => return Waited::Dropped,
                    Ok(false) => {}
                    // A descriptor `select(2)` has no room for, past 1024.
                    // The read finds out, asleep if it has to be; once the
                    // terminal is dropped it no longer waits at all
                    // (`unblock_teardown`).
                    Err(_) => return Waited::Unsaid,
                }
            }
        }

        fn more(&mut self) -> Option<bool> {
            self.ready_within(Duration::ZERO).ok()
        }

        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.ended {
                return Ok(0);
            }
            match self.master.read(buf) {
                Ok(n) => {
                    if self.dropped.load(Ordering::SeqCst) {
                        self.read_since += n;
                    }
                    Ok(n)
                }
                // How Linux says that no process has the terminal open.
                Err(e) if e.raw_os_error() == Some(libc::EIO) => Ok(0),
                Err(e) => Err(e),
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[cfg(target_os = "linux")]
    use std::io::Read;
    use std::io::{self, Write};
    #[cfg(target_os = "linux")]
    use std::os::fd::{AsRawFd, RawFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::net::UnixStream;
    #[cfg(target_os = "linux")]
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::{Output, Polled, Waited, PTY_HOLDS};
    #[cfg(target_os = "linux")]
    use crate::terminal::dup_master;
    use crate::terminal::open_pty;

    /// Far longer than anything here takes.
    const WATCHDOG: Duration = Duration::from_secs(30);

    /// A stand-in for a PTY, the application's end first.
    fn pty() -> (UnixStream, Polled<UnixStream>, Arc<AtomicBool>) {
        let (application, master) = UnixStream::pair().unwrap();
        let dropped = Arc::new(AtomicBool::new(false));
        let output = Polled::new(master, Arc::clone(&dropped));
        (application, output, dropped)
    }

    /// Read to the end, whichever it is, on a thread, and give the bytes.
    fn read_out(mut output: Polled<UnixStream>) -> mpsc::Receiver<(Vec<u8>, bool)> {
        let (done, read) = mpsc::channel();
        thread::spawn(move || {
            let mut all = Vec::new();
            let mut buf = [0; 1000];
            let dropped = loop {
                if output.wait() == Waited::Dropped {
                    break true;
                }
                match output.read(&mut buf).unwrap() {
                    0 => break false,
                    n => all.extend_from_slice(&buf[..n]),
                }
            };
            let _ = done.send((all, dropped));
        });
        read
    }

    #[test]
    fn output_is_read_to_its_end() {
        let (mut application, output, _dropped) = pty();
        let read = read_out(output);
        application.write_all(b"one").unwrap();
        // Longer than a wait looks for a drop.
        thread::sleep(Duration::from_millis(120));
        application.write_all(b"two").unwrap();
        drop(application);
        let (all, dropped) = read.recv_timeout(WATCHDOG).unwrap();
        assert_eq!(all, b"onetwo");
        assert!(!dropped, "the output ended by itself");
    }

    /// Nothing, output, and the end of it.
    #[test]
    fn more_is_said_without_waiting_for_it() {
        let (mut application, mut output, _dropped) = pty();
        assert_eq!(output.more(), Some(false));
        application.write_all(b"x").unwrap();
        assert_eq!(output.wait(), Waited::Ready);
        assert_eq!(output.more(), Some(true));
        assert_eq!(output.read(&mut [0; 8]).unwrap(), 1);
        assert_eq!(output.more(), Some(false));
        drop(application);
        assert_eq!(output.wait(), Waited::Ready);
        assert_eq!(output.more(), Some(true), "the end");
    }

    /// The application's end stays open throughout, as a helper keeps a PTY
    /// (#917): asleep, and writing on.
    #[test]
    fn a_drop_ends_the_wait_whoever_holds_the_other_end() {
        let (application, output, dropped) = pty();
        let read = read_out(output);
        thread::sleep(Duration::from_millis(20));
        dropped.store(true, Ordering::SeqCst);
        let (all, by_the_drop) = read.recv_timeout(WATCHDOG).unwrap();
        assert!(by_the_drop && all.is_empty(), "{all:?}");
        drop(application);

        let (mut application, output, dropped) = pty();
        let helper = thread::spawn(move || while application.write_all(&[b'y'; 1000]).is_ok() {});
        let read = read_out(output);
        thread::sleep(Duration::from_millis(20));
        dropped.store(true, Ordering::SeqCst);
        let (_, by_the_drop) = read.recv_timeout(WATCHDOG).unwrap();
        assert!(by_the_drop);
        helper.join().unwrap();
    }

    /// What was written before the drop is still read, for a recorder kept
    /// past its terminal: several reads of it here, and not more than a
    /// socket holds on macOS, where nobody reads yet.
    #[test]
    fn what_was_written_before_the_drop_is_still_read() {
        let (mut application, output, dropped) = pty();
        application.write_all(&[b'x'; 4500]).unwrap();
        dropped.store(true, Ordering::SeqCst);
        let (all, by_the_drop) = read_out(output).recv_timeout(WATCHDOG).unwrap();
        assert_eq!((all.len(), by_the_drop), (4500, true));
        drop(application);
    }

    /// A signal that a thread's look at the PTY ends with is no failure of
    /// it, on macOS neither, where another error says so: the reader would
    /// go on to a read, asleep past the drop (#917).
    #[test]
    fn a_look_a_signal_ends_has_not_failed() {
        use filedescriptor::Error::{Io, Poll};
        let error = io::Error::from_raw_os_error;
        assert!(super::polled::interrupted(&Poll(error(libc::EINTR))));
        assert!(super::polled::interrupted(&Io(error(libc::EINTR))));
        assert!(!super::polled::interrupted(&Io(error(libc::EBADF))));
    }

    /// Open the application's end of the PTY of `master`, or open it again.
    fn slave(master: &dyn portable_pty::MasterPty) -> std::fs::File {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(master.tty_name().expect("a PTY has a name"))
            .expect("the terminal opens")
    }

    /// What is taken for more than a PTY holds is: [`PTY_HOLDS`] bounds what
    /// a program can have written by its exit and nobody has read (#921),
    /// and what is read after a drop. However it was written.
    #[test]
    fn a_pty_holds_less_than_it_is_said_to() {
        for size in [1, 100, 4096] {
            let (pair, lifecycle) = open_pty(portable_pty::PtySize::default()).unwrap();
            drop(lifecycle);
            let mut application = slave(pair.master.as_ref());
            let mut held = 0;
            // Full once nothing has gone in for a while: Linux moves output
            // from one buffer to the next behind the writer's back.
            let mut last = Instant::now();
            while last.elapsed() < Duration::from_millis(50) {
                match application.write(&vec![b'x'; size]) {
                    Ok(n) => {
                        held += n;
                        last = Instant::now();
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::yield_now(),
                    Err(e) => panic!("{e}"),
                }
                assert!(held < PTY_HOLDS, "{held} bytes, {size} at a time");
            }
            println!("a PTY holds {held} bytes, written {size} at a time");
            assert!(held > 0);
        }
    }

    /// A PTY's master, with a program that does something to the terminal
    /// between one call on it and the next.
    #[cfg(target_os = "linux")]
    struct Meanwhile<F> {
        master: std::fs::File,
        calls: Arc<AtomicUsize>,
        /// Told how many calls there were, this one included.
        program: F,
    }

    #[cfg(target_os = "linux")]
    impl<F: Fn(usize)> AsRawFd for Meanwhile<F> {
        /// A look at the master asks for the descriptor.
        fn as_raw_fd(&self) -> RawFd {
            (self.program)(self.calls.fetch_add(1, Ordering::SeqCst) + 1);
            self.master.as_raw_fd()
        }
    }

    #[cfg(target_os = "linux")]
    impl<F: Fn(usize)> Read for Meanwhile<F> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            (self.program)(self.calls.fetch_add(1, Ordering::SeqCst) + 1);
            self.master.read(buf)
        }
    }

    /// A program can let go of its terminal and open it again, so a hang-up
    /// seen is not yet the end, and a read after it may have to wait for
    /// output (#917, #921). It did, with input said to be held, so no wait
    /// for quiet settled, and no drop ended the thread.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_terminal_let_go_of_and_opened_again_goes_on() {
        let (pair, lifecycle) = open_pty(portable_pty::PtySize::default()).unwrap();
        drop(lifecycle);
        drop(pair.slave);
        let master = Meanwhile {
            master: dup_master(pair.master.as_ref()).unwrap(),
            calls: Arc::default(),
            program: {
                let master = pair.master;
                let terminal = std::sync::Mutex::new(None);
                move |call| match call {
                    // After the first look, which found it let go of.
                    2 => *terminal.lock().unwrap() = Some(slave(master.as_ref())),
                    // After the second.
                    3 => {
                        let mut terminal = terminal.lock().unwrap();
                        terminal.as_mut().unwrap().write_all(b"back").unwrap();
                    }
                    _ => {}
                }
            },
        };
        let mut output = Polled::new(master, Arc::new(AtomicBool::new(false)));
        let (done, read) = mpsc::channel();
        thread::spawn(move || {
            let waited = output.wait();
            let mut buf = [0; 8];
            let n = output.read(&mut buf).unwrap();
            let _ = done.send((waited, buf[..n].to_vec(), output));
        });
        let (waited, bytes, _output) = read
            .recv_timeout(WATCHDOG)
            .expect("a read sleeps on a terminal that was opened again");
        assert_eq!((waited, &bytes[..]), (Waited::Ready, &b"back"[..]));
    }

    /// The last output comes before the end, and no read is made for the end
    /// itself: one could have to wait, as above.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_end_of_a_pty_is_found_without_a_read() {
        let (pair, lifecycle) = open_pty(portable_pty::PtySize::default()).unwrap();
        drop(lifecycle);
        slave(pair.master.as_ref())
            .write_all(b"last words")
            .unwrap();
        drop(pair.slave);
        let calls = Arc::new(AtomicUsize::new(0));
        let master = Meanwhile {
            master: dup_master(pair.master.as_ref()).unwrap(),
            calls: Arc::clone(&calls),
            program: |_| {},
        };
        let mut output = Polled::new(master, Arc::new(AtomicBool::new(false)));
        let mut buf = [0; 64];
        assert_eq!(output.wait(), Waited::Ready);
        assert_eq!(output.read(&mut buf).unwrap(), 10);
        assert_eq!(calls.load(Ordering::SeqCst), 2, "a look and a read");
        for _ in 0..2 {
            assert_eq!(output.more(), Some(true), "the end");
            assert_eq!(output.wait(), Waited::Ready);
            let looks = calls.load(Ordering::SeqCst);
            assert_eq!(output.read(&mut buf).unwrap(), 0);
            assert_eq!(calls.load(Ordering::SeqCst), looks, "a read of the master");
        }
    }
}
