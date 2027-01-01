//! A test process that ignores SIGCHLD, so the kernel reaps its children
//! itself and termlens never gets an exit status (#630).
//!
//! A binary of its own, because the setting is process-wide: every other
//! test here would run under it, and std's own `Command::output`, which the
//! fixture build uses, cannot reap either. So the program is `sh`, and the
//! one test sets the disposition before anything is spawned.

#![cfg(unix)]

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use termlens::{Error, Signal, Terminal};

/// Far under `Drop`'s two-second reap grace, which teardown used to wait
/// out in full for a child the kernel had already reaped, and far over
/// what a drop takes.
const PROMPT: Duration = Duration::from_secs(1);

fn sh(script: &str) -> termlens::Result<Terminal> {
    Terminal::builder()
        .timeout(Duration::from_secs(10))
        .args(["-c", script])
        .spawn("sh")
}

/// Drop `t`, and how long that took.
fn timed_drop(t: Terminal) -> Duration {
    let start = Instant::now();
    drop(t);
    start.elapsed()
}

/// With SIGCHLD ignored, an exited child is gone the moment it exits:
/// `try_wait` reports ECHILD. Teardown read that as a child still running,
/// so it sent SIGHUP and SIGKILL to a pid that might belong to another
/// process by then, and waited out its whole reap grace, for every terminal.
/// Now it is taken as reaped: `wait_exit` says why there is no status,
/// `signal` refuses, and a drop returns at once.
#[test]
fn a_child_the_kernel_reaped_is_neither_waited_for_nor_signalled() {
    // SAFETY: setting a signal's disposition to SIG_IGN installs no
    // handler and touches no memory. Nothing in this binary has spawned yet.
    #[allow(unsafe_code)]
    unsafe {
        libc::signal(libc::SIGCHLD, libc::SIG_IGN);
    }
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        let _ = done.send(the_cases());
    });
    match finished.recv_timeout(Duration::from_secs(60)) {
        Ok(outcome) => outcome.expect("the terminals spawn and draw"),
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("teardown did not finish in 60s"),
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("a case panicked; see above"),
    }
}

/// Set where this binary is itself the program in a terminal.
const SHOW_SIGCHLD: &str = "TERMLENS_TEST_SHOW_SIGCHLD";

/// No test, but the program that the one above starts first. It is this
/// binary, because a shell does not do: some set SIGCHLD back themselves.
#[test]
fn shows_what_it_does_with_sigchld() {
    if std::env::var_os(SHOW_SIGCHLD).is_none() {
        return;
    }
    // SAFETY: with a null new action, sigaction only writes the current one
    // into `current`, for which all zeros is a value.
    #[allow(unsafe_code)]
    let current = unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGCHLD, std::ptr::null(), &mut current);
        current.sa_sigaction
    };
    let does = if current == libc::SIG_IGN {
        "ignored"
    } else {
        "left as it is"
    };
    println!("SIGCHLD is {does}");
}

fn the_cases() -> termlens::Result<()> {
    // What this process does with SIGCHLD is no business of the program's,
    // which would lose the exit status of everything it starts.
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(10))
        .size(120, 24)
        .env(SHOW_SIGCHLD, "1")
        .args(["--exact", "shows_what_it_does_with_sigchld", "--nocapture"])
        .spawn(std::env::current_exe()?)?;
    t.wait_until(|s| s.contains("SIGCHLD is "))?;
    assert!(t.screen().contains("SIGCHLD is left"), "{}", t.screen());
    drop(t);

    // A program that cannot be executed (a 2 MiB argument is past every
    // Unix's limit) is an error here too, where the start is no `fork`
    // (#1003). std reports one only after it has reaped the child. It cannot
    // do that here and panics, so it is not asked: there `spawn` succeeds and
    // the child is dead. What came back is not printed, as it carries the
    // command line.
    let too_long = "x".repeat(2 << 20);
    match Terminal::builder()
        .args(["-c", "true", &too_long])
        .spawn("sh")
    {
        Err(Error::Spawn { reason, .. }) => {
            assert!(reason.contains("Argument list too long"), "{reason}");
        }
        Err(_) => panic!("the start failed for another reason"),
        Ok(_) => assert!(!starts_without_a_fork(), "the failed start went unnoticed"),
    }

    // Exited, and waited for: the wait names the cause.
    let mut t = sh("echo done")?;
    t.wait_until(|s| s.contains("done"))?;
    match t.wait_exit() {
        Err(Error::Io(error)) => {
            let message = error.to_string();
            assert!(message.contains("SIGCHLD is ignored"), "{message}");
        }
        other => panic!("the kernel reaped the child, so there is no status: {other:?}"),
    }
    match t.signal(Signal::Term) {
        Err(Error::Input { message, .. }) => assert!(message.contains("reaped"), "{message}"),
        other => panic!("the pid may be another process's now: {other:?}"),
    }
    let took = timed_drop(t);
    assert!(took < PROMPT, "drop after wait_exit took {took:?}");

    // Exited, and never waited for. EOF comes as the child closes the
    // terminal, which is before the kernel has reaped it, so `signal` is not
    // asked here: it may find the child still exiting, and rightly deliver.
    let mut t = sh("echo done")?;
    match t.wait_until(|_| false) {
        // And it cannot say how the program ended, but why not (#996).
        Err(Error::Eof { waiting_for, .. }) => assert!(
            waiting_for.contains("the program has ended, and the kernel reaped it, because"),
            "{waiting_for}"
        ),
        other => panic!("the child exits and the terminal closes: {other:?}"),
    }
    let took = timed_drop(t);
    assert!(took < PROMPT, "drop of an exited child took {took:?}");

    // Still running: the hang-up ends it, and the kernel's reap is the
    // child gone, not a child that ignored the hang-up and needs SIGKILL.
    let mut t = sh("echo up; read _")?;
    t.wait_until(|s| s.contains("up"))?;
    let took = timed_drop(t);
    assert!(took < PROMPT, "drop of a running child took {took:?}");

    // Still running, with a helper in its group that ignores the hang-up:
    // the hang-up ends the child, the kernel reaps it at once, and the group
    // is killed all the same, helper and all (#774). Teardown took the reap
    // for the end of the group and stopped, so the helper ran on, though
    // with the default disposition it was killed. Its membership is what
    // keeps the group's id from being reused (POSIX), so the kill cannot
    // reach another process's group.
    let mut t = sh("sh -c 'trap \"\" HUP; echo \"helper:$$;\"; exec sleep 30' & read _")?;
    t.wait_until(|s| helper_pid(&s.text()).is_some())?;
    let helper = Helper(helper_pid(&t.screen().text()).expect("the helper printed its pid"));
    let took = timed_drop(t);
    assert!(
        took < PROMPT,
        "drop of a running child and its helper took {took:?}"
    );
    assert!(
        helper.gone(),
        "helper {} outlived the drop of a child the kernel reaped during it",
        helper.0
    );

    // The same with a job in a process group of its own, where the drop finds
    // those (#835): the child is gone, its group is empty, and the job is what
    // keeps the session's id.
    if cfg!(target_os = "linux") {
        let job = "sh -c 'trap \"\" HUP; echo \"helper:$$;\"; exec sleep 30'";
        let mut t = sh(&format!("set -m; {job} & read _"))?;
        t.wait_until(|s| helper_pid(&s.text()).is_some())?;
        let helper = Helper(helper_pid(&t.screen().text()).expect("the job printed its pid"));
        drop(t);
        assert!(helper.gone(), "job {} outlived the drop", helper.0);
    }

    // A helper that the program starts only as it is hung up, before it goes:
    // nothing tells the drop that the group it is in is not another's by now.
    // So it is left alone, and can finish (#1009).
    let saved = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("saved-sigchld-ignored-{}", std::process::id()));
    let _ = std::fs::remove_file(&saved);
    // Once in 10 tries: a handler that the machine has no time for is killed
    // before it has started the helper.
    let finishes = |_| -> termlens::Result<bool> {
        let mut t = Terminal::builder()
            .timeout(Duration::from_secs(10))
            .args(["-c", SAVES_BY_A_HELPER, "sh"])
            .arg(&saved)
            .spawn("sh")?;
        t.wait_until(|s| s.contains("up"))?;
        drop(t);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !saved.exists() && Instant::now() < deadline {
            thread::yield_now();
        }
        Ok(saved.exists())
    };
    if cfg!(target_os = "linux") {
        let mut tries = (0..10).map(finishes);
        assert!(tries.any(|saved| saved.is_ok_and(|saved| saved)));
    }
    let _ = std::fs::remove_file(&saved);
    Ok(())
}

/// A program whose hang-up handler leaves the saving to a helper, which takes
/// longer than the 200 ms of a drop, and exits.
const SAVES_BY_A_HELPER: &str =
    "trap 'trap \"\" HUP; (sleep 0.4; : > \"$1\") & exit 0' HUP; echo up; read _";

/// Whether `posix_spawn` can do all of a start here: with glibc since 2.34.
fn starts_without_a_fork() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: it returns a string that is there for good and ends in a
        // NUL.
        #[allow(unsafe_code)]
        let version = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) };
        let version = version.to_str().expect("digits and dots");
        let minor = version.split('.').nth(1).and_then(|n| n.parse().ok());
        minor.is_some_and(|minor: u32| minor >= 34)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// The pid a helper printed as `helper:<pid>;`, once all of it is there.
fn helper_pid(text: &str) -> Option<libc::pid_t> {
    text.split("helper:")
        .nth(1)?
        .split_once(';')?
        .0
        .parse()
        .ok()
}

/// A helper the program started, killed when this goes out of scope if it
/// is still there, so a failing case leaves nothing running.
struct Helper(libc::pid_t);

impl Helper {
    /// Whether the helper is gone within [`GROUP_DEADLINE`]: killed, and
    /// reaped by whoever adopted it, which takes its own time. `kill(pid,
    /// 0)` finds a zombie too, so this waits for the reap. A pid is not
    /// reused within seconds.
    fn gone(&self) -> bool {
        let deadline = Instant::now() + GROUP_DEADLINE;
        while self.signal(0) {
            if Instant::now() >= deadline {
                return false;
            }
            thread::yield_now();
        }
        true
    }

    /// `kill(2)`; whether the signal could be sent.
    fn signal(&self, signal: libc::c_int) -> bool {
        // SAFETY: kill(2) touches no memory.
        #[allow(unsafe_code)]
        let rc = unsafe { libc::kill(self.0, signal) };
        rc == 0
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.signal(libc::SIGKILL);
    }
}

/// How long a killed helper gets to be gone.
const GROUP_DEADLINE: Duration = Duration::from_secs(10);
