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

/// More than a PTY holds of what nobody has read yet, which is about 22 KB
/// on Linux.
pub(crate) const PTY_HOLDS: usize = 64 * 1024;

/// Whether the PTY of `master` has output nobody has read yet, or the end of
/// it: `None` where nothing says.
#[cfg(unix)]
pub(crate) fn left_to_read(master: &dyn portable_pty::MasterPty) -> Option<bool> {
    polled::ready_within(master.as_raw_fd()?, std::time::Duration::ZERO).ok()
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

    /// Whether a read of `master` would not wait, found out within `limit`,
    /// with `poll(2)`: `select(2)` on macOS, whose `poll` does not work on
    /// every device, which is why this goes through the PTY layer's own
    /// `filedescriptor`.
    pub(super) fn ready_within(master: RawFd, limit: Duration) -> io::Result<bool> {
        let mut master = [filedescriptor::pollfd {
            fd: master,
            events: filedescriptor::POLLIN,
            revents: 0,
        }];
        match filedescriptor::poll(&mut master, Some(limit)) {
            Ok(ready) => Ok(ready > 0),
            Err(filedescriptor::Error::Poll(e)) => Err(e),
            Err(e) => Err(io::Error::other(e)),
        }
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
    }

    impl<R: AsRawFd> Polled<R> {
        pub(crate) fn new(master: R, dropped: Arc<AtomicBool>) -> Self {
            Self {
                master,
                dropped,
                read_since: 0,
            }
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
                match ready_within(self.master.as_raw_fd(), limit) {
                    Ok(true) => return Waited::Ready,
                    Ok(false) if dropped => return Waited::Dropped,
                    Ok(false) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    // A descriptor `select(2)` has no room for, past 1024.
                    // The read finds out, asleep if it has to be; once the
                    // terminal is dropped it no longer waits at all
                    // (`unblock_teardown`).
                    Err(_) => return Waited::Unsaid,
                }
            }
        }

        fn more(&mut self) -> Option<bool> {
            ready_within(self.master.as_raw_fd(), Duration::ZERO).ok()
        }

        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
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
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::Duration;

    use super::{Output, Polled, Waited};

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
            let mut buf = [0; 8192];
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
    /// past its terminal, up to more than a PTY holds.
    #[test]
    fn what_was_written_before_the_drop_is_still_read() {
        let (mut application, output, dropped) = pty();
        application.write_all(&[b'x'; 20_000]).unwrap();
        dropped.store(true, Ordering::SeqCst);
        let (all, by_the_drop) = read_out(output).recv_timeout(WATCHDOG).unwrap();
        assert_eq!((all.len(), by_the_drop), (20_000, true));
        drop(application);
    }
}
