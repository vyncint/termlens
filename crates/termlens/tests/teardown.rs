//! Teardown of a terminal whose application left its input unread, and of
//! one whose helper keeps the PTY.
//!
//! A binary of its own, because the failure the first guards against is a
//! `drop` that never returns while holding the process-wide PTY lock: every
//! other spawn and every reader thread in the binary would wait on it, and a
//! regression must fail this file, not stall whichever test drew the lock
//! next (#628). Both count what the whole process holds, so they take turns.

#![cfg(unix)]

use std::sync::{mpsc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use termlens::{Error, Key, Signal, Terminal};

mod common;

/// Long enough for a loaded runner, short enough that a hang reads as a
/// failure here and not as the CI job's own limit.
const WATCHDOG: Duration = Duration::from_secs(30);

/// This file's tests run one at a time.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `work` on a thread of its own and fail, naming `what`, if it has not
/// finished by [`WATCHDOG`]. The hung thread is left behind: the harness
/// exits all the same once every test has reported.
fn within_watchdog<T: Send + 'static>(what: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let _ = done.send(work());
    });
    match finished.recv_timeout(WATCHDOG) {
        Ok(value) => value,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            panic!("{what} did not return in {WATCHDOG:?}")
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("{what} panicked; see above"),
    }
}

/// An application in raw mode that never reads, sent more than the PTY's
/// input queue holds. The send gives up (#590), which is the reportable
/// outcome, and the queue is then full for good.
fn full_input_queue() -> termlens::Result<Terminal> {
    let mut t = common::spawn_emit(
        // The deadline under test is the send's; the waits name their own.
        Terminal::builder().timeout(Duration::from_millis(500)),
        &["--raw-mode", "--on-term", "bye", "3", "ready", "--idle"],
    )?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    match t.send_str(&"x".repeat(50_000)) {
        Err(Error::Write { .. }) => {}
        other => panic!("the application is not reading, so the send gives up: {other:?}"),
    }
    Ok(t)
}

/// How many PTY masters this process holds, and how many of the threads
/// termlens starts it runs, which it names. Linux only, where `/proc` says
/// both.
#[cfg(target_os = "linux")]
fn held() -> (usize, usize) {
    let masters = std::fs::read_dir("/proc/self/fd")
        .expect("/proc/self/fd lists")
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter(|target| target.to_string_lossy().ends_with("ptmx"))
        .count();
    let threads = std::fs::read_dir("/proc/self/task")
        .expect("/proc/self/task lists")
        .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
        .filter(|name| name.starts_with("termlens-"))
        .count();
    (masters, threads)
}

/// Wait until this process holds no PTY master and runs no thread of
/// termlens's. The writer thread's own write was asleep on the full queue
/// too, and kept its duplicate of the master, and with it the PTY, open for
/// the life of the process; it ends once teardown has emptied the queue.
/// The end of either thread is asynchronous, so this polls for the facts it
/// can see, and the watchdog bounds it.
#[cfg(target_os = "linux")]
fn nothing_is_held() {
    while held() != (0, 0) {
        thread::sleep(Duration::from_millis(1));
    }
}

/// Dropping the terminal returns, and releases the lock: a spawn after it
/// gets through. portable-pty's writer sends an EOT as it is dropped, and
/// that write blocked on the full queue forever, inside the lock, with the
/// child long gone (#628). Both ways in: the child exited and reaped before
/// the drop, and the child still running when the drop stops it.
#[test]
fn a_terminal_whose_input_queue_is_full_drops_and_releases_the_lock() -> termlens::Result<()> {
    let _turn = one_at_a_time();
    // The fixture is built before the watchdog starts counting.
    let _ = common::fixture_bin("emit");
    for exited_first in [true, false] {
        let mut t = full_input_queue()?;
        if exited_first {
            t.signal(Signal::Term)?;
            let status = t.wait_exit_for(Duration::from_secs(10))?;
            assert_eq!(status.code(), Some(3), "{status}");
        }
        within_watchdog("dropping the terminal", move || drop(t));
        #[cfg(target_os = "linux")]
        within_watchdog("the PTY closing", nothing_is_held);
        within_watchdog("a spawn after the drop", || -> termlens::Result<()> {
            let mut next = common::spawn_emit(
                Terminal::builder().timeout(Duration::from_secs(10)),
                &["next", "--wait"],
            )?;
            next.wait_until(|s| s.contains("next"))?;
            next.send(Key::Enter)?;
            assert!(next.wait_exit()?.success());
            Ok(())
        })?;
    }
    Ok(())
}

/// The writer thread ends with the terminal even where a helper keeps the
/// PTY open and leaves its input unread. What ended it was that teardown
/// wakes a sleeping `write(2)`, but the thread no longer sleeps in one on
/// Linux: it looks for room again and again (#919), and would have gone on
/// for as long as the helper lived.
#[cfg(target_os = "linux")]
#[test]
fn the_writer_thread_ends_while_a_helper_holds_the_terminal() -> termlens::Result<()> {
    let _turn = one_at_a_time();
    // As the kernel keeps the name: its first 15 bytes.
    let writers = || {
        std::fs::read_dir("/proc/self/task")
            .expect("/proc/self/task lists")
            .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
            .filter(|name| name.trim_end() == "termlens-pty-wr")
            .count()
    };
    let mut t = Terminal::builder()
        .timeout(Duration::from_millis(500))
        // The helper leaves the group, or the drop would end it as well.
        .args([
            "-c",
            "stty raw -echo; setsid sleep 8 & printf ready; exec sleep 60",
        ])
        .spawn("sh")?;
    t.wait_until_for(|s| s.contains("ready"), Duration::from_secs(10))?;
    match t.send_str(&"x".repeat(50_000)) {
        Err(Error::Write { .. }) => {}
        other => panic!("nothing reads this, so the send gives up: {other:?}"),
    }
    assert_eq!(writers(), 1);
    drop(t);
    let dropped = std::time::Instant::now();
    while writers() > 0 {
        assert!(
            dropped.elapsed() < Duration::from_secs(4),
            "the writer thread outlives the terminal for as long as the helper does"
        );
        thread::yield_now();
    }
    Ok(())
}

/// A process a test started and must not leave behind.
#[cfg(target_os = "linux")]
struct Helper(String);

#[cfg(target_os = "linux")]
impl Helper {
    fn signal(&self, signal: &str) -> bool {
        std::process::Command::new("kill")
            .args([signal, &self.0])
            .stderr(std::process::Stdio::null())
            .status()
            .expect("kill runs")
            .success()
    }
}

#[cfg(target_os = "linux")]
impl Drop for Helper {
    fn drop(&mut self) {
        self.signal("-KILL");
    }
}

/// A dropped terminal keeps no thread and no descriptor, whoever still has
/// its PTY open (#917). A helper that is to outlive the terminal leaves the
/// program's group with `setsid`, and one that keeps its terminal kept the
/// reader asleep in `read(2)`, unless echo was on: the newline teardown
/// writes was echoed then, and woke it. One that writes on kept it reading,
/// a core's worth, for a screen nobody holds.
///
/// `<&1` gives the helper the terminal to read: the shell starts a command in
/// the background with `/dev/null` as its input, so the one that waits for a
/// key before it writes did not wait, and could overwrite its pid before the
/// test had read it.
#[cfg(target_os = "linux")]
#[test]
fn a_dropped_terminal_holds_nothing_while_a_helper_has_its_pty_open() -> termlens::Result<()> {
    let _turn = one_at_a_time();
    for (what, stty, helper) in [
        ("asleep, with echo off", "stty -echo", "exec sleep 300"),
        ("asleep, with echo on", ":", "exec sleep 300"),
        ("writing", "stty -echo", "read _; exec yes"),
    ] {
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .args([
                "-c",
                &format!("{stty}; setsid sh -c 'echo \"pid $$.\"; {helper}' <&1 & sleep 300"),
            ])
            .spawn("sh")?;
        t.wait_until(|s| s.row_text(0).trim_end().ends_with('.'))?;
        let row = t.screen().row_text(0);
        let pid = row.trim_end().trim_start_matches("pid ");
        let helper = Helper(pid.trim_end_matches('.').to_owned());
        if what == "writing" {
            t.send(Key::Enter)?;
            t.wait_until(|s| s.row_text(5).starts_with('y'))?;
        }
        assert!(helper.signal("-0"), "the helper runs: {row:?}");

        drop(t);
        within_watchdog(
            &format!("the PTY closing, the helper {what}"),
            nothing_is_held,
        );
        // It is the drop that ended them, then, and not the helper. The one
        // that writes is hung up on by the close.
        if what != "writing" {
            assert!(helper.signal("-0"), "{what}: the helper outlives the drop");
        }
    }
    Ok(())
}
