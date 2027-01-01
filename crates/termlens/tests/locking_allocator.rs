//! Starting terminals in a test binary whose memory allocator takes a lock,
//! as a heap profiler's does (#1003). A binary of its own, because an
//! allocator serves the whole process.
#![cfg(unix)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use termlens::{Key, Terminal};

/// Counts the memory in use, one thread at a time. (Not with std's `Mutex`:
/// on macOS that one takes memory itself when it is first locked.)
struct Counting;

static LOCKED: AtomicBool = AtomicBool::new(false);
static IN_USE: AtomicUsize = AtomicUsize::new(0);

/// The id of this process, which its forked children inherit as a value, and
/// not as their id.
static THIS_PROCESS: AtomicU32 = AtomicU32::new(0);

impl Counting {
    /// A forked child has a copy of the lock. When another thread held it at
    /// that moment, nobody in the child gives it back, and the child waits
    /// for ever, with `spawn` waiting for the child. That takes an unlucky
    /// moment. So that the test does not need one, a child that comes here
    /// at all ends at once, and its terminal closes before it shows anything.
    fn change(&self, by: impl FnOnce(usize) -> usize) {
        let id = std::process::id();
        let _ = THIS_PROCESS.compare_exchange(0, id, Ordering::SeqCst, Ordering::SeqCst);
        if THIS_PROCESS.load(Ordering::SeqCst) != id {
            // SAFETY: it ends the process, and touches nothing of it.
            #[allow(unsafe_code)]
            unsafe {
                libc::_exit(1)
            }
        }
        while LOCKED.swap(true, Ordering::SeqCst) {
            thread::yield_now();
        }
        IN_USE.store(by(IN_USE.load(Ordering::SeqCst)), Ordering::SeqCst);
        LOCKED.store(false, Ordering::SeqCst);
    }
}

// SAFETY: the system's allocator does the work, with the arguments it is
// given here.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.change(|in_use| in_use.wrapping_add(layout.size()));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        self.change(|in_use| in_use.wrapping_sub(layout.size()));
        unsafe { System.dealloc(memory, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A start that waits for the allocator's lock in the child never returned,
/// whatever the timeout, and held up every other start and drop in the
/// process. So a test binary with a heap profiler hung as soon as a test used
/// two terminals. Nothing between `fork` and exec asks for memory now.
#[test]
fn terminals_start_from_several_threads_while_the_allocator_is_in_use() {
    const THREADS: usize = 8;

    let emit = common::fixture_bin("emit");
    let (done, finished) = mpsc::channel();
    for _ in 0..THREADS {
        let (done, emit) = (done.clone(), emit.clone());
        thread::spawn(move || {
            let _ = done.send(start_some(&emit));
        });
    }
    drop(done);
    for _ in 0..THREADS {
        match finished.recv_timeout(Duration::from_secs(60)) {
            Ok(outcome) => outcome.unwrap_or_else(|error| {
                panic!("{error}\n(did the child ask for memory between `fork` and exec?)")
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("a thread panicked; see above"),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // What hangs is a child, and it would outlive this process.
                let id = std::process::id().to_string();
                let _ = std::process::Command::new("pkill")
                    .args(["-KILL", "-P", &id])
                    .status();
                panic!("a start did not return in 60s");
            }
        }
    }
}

fn start_some(program: &std::path::Path) -> termlens::Result<()> {
    for _ in 0..5 {
        for program in common::each_way(program) {
            let mut t = Terminal::builder()
                .timeout(Duration::from_secs(20))
                .args(["ready", "--wait"])
                .spawn(&program.name)?;
            t.wait_until(|s| s.contains("ready"))?;
            t.send(Key::Enter)?;
            let status = t.wait_exit()?;
            assert!(status.success(), "{}: {status}", program.name.display());
        }
    }
    Ok(())
}
