//! A wait or an input that fails because the terminal has closed says what
//! became of the program (#996). One that had crashed, one that had finished
//! too early and one that had only closed its terminal used to read the same.
//! And every call that fails names its file and line (#995, #996).

use std::time::{Duration, Instant};

use termlens::{Error, Key, MouseButton, Scroll, Terminal};

mod common;

/// How long a program may take to end before a test gives up on it.
const PATIENCE: Duration = Duration::from_secs(20);

/// The time of a wait that is meant to run out.
const SHORT: Duration = Duration::from_millis(300);

fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(Terminal::builder().timeout(PATIENCE), steps)
}

/// The first failure of `call`, which goes on succeeding until the program
/// has closed its terminal.
fn first_failure(mut call: impl FnMut() -> termlens::Result<()>) -> Error {
    let start = Instant::now();
    loop {
        match call() {
            Err(error) => return error,
            Ok(()) => assert!(start.elapsed() < PATIENCE, "the program does not end"),
        }
        std::thread::yield_now();
    }
}

/// The line that says what went wrong, without the screen under it.
fn first_line(error: &Error) -> String {
    error.to_string().lines().next().unwrap_or("").to_owned()
}

/// What a program does, and how an error says that it ended. In raw mode, so
/// that no key is echoed over its text. A send that the end has overtaken goes
/// on after that: with how much of it was still to be written.
const ENDS: &[(&[&str], &str)] = &[
    (
        &["--raw-mode", "bye", "--exit", "0"],
        "the program has ended: exit code 0",
    ),
    (
        &["--raw-mode", "bye", "--exit", "3"],
        "the program has ended: exit code 3",
    ),
    // Without the end of the line: macOS says "Terminated: 15".
    #[cfg(unix)]
    (
        &["--raw-mode", "bye", "--kill-self"],
        "the program has ended: killed by signal: Terminated",
    ),
    // An access violation, as `i32` has it.
    #[cfg(windows)]
    (
        &["--raw-mode", "bye", "--exit", "-1073741819"],
        "the program has ended: exit code 0xc0000005",
    ),
];

type Call = fn(&mut Terminal) -> termlens::Result<()>;

/// Each of them as the first call that meets the end, so nothing before it
/// has looked at the program.
const CALLS: &[(&str, Call)] = &[
    ("wait_until", |t| t.wait_until(|_| false).map(drop)),
    ("wait_frame", |t| t.wait_frame(|_| false).map(drop)),
    ("snapshot_after", |t| t.snapshot_after(|_| false).map(drop)),
    ("resize_and_wait", |t| {
        t.resize_and_wait(100, 30, |_| false).map(drop)
    }),
    ("resize", |t| {
        let (cols, rows) = t.screen().size();
        t.resize(if cols == 80 { 81 } else { 80 }, rows)
    }),
    ("send", |t| t.send(Key::Enter)),
    ("send_str", |t| t.send_str("x")),
    ("paste", |t| t.paste("x")),
];

#[test]
fn every_wait_and_every_input_says_how_the_program_ended() -> termlens::Result<()> {
    for (steps, ended) in ENDS {
        for (name, call) in CALLS {
            let mut t = emit(steps)?;
            t.wait_until(|s| s.contains("bye"))?;
            let error = first_failure(|| call(&mut t));
            let line = first_line(&error);
            assert!(
                line.contains(ended),
                "{name} on {steps:?}: {ended:?} in {line}"
            );
            let here = format!("{}:", file!());
            assert_eq!(
                line.matches(&here).count(),
                1,
                "{name} on {steps:?}: {line}"
            );
            assert!(
                error.screen().is_some_and(|screen| screen.contains("bye")),
                "{name} on {steps:?}: {error}"
            );
        }
    }
    Ok(())
}

/// The status is still there for `wait_exit`, and a second failure says the
/// same as the first.
#[test]
fn the_status_is_left_for_wait_exit() -> termlens::Result<()> {
    let mut t = emit(&["bye", "--exit", "3"])?;
    for _ in 0..2 {
        let error = t.wait_until(|_| false).expect_err("nothing satisfies it");
        assert!(first_line(&error).contains("exit code 3"), "{error}");
    }
    let error = t.send(Key::Enter).expect_err("nobody reads it");
    assert!(first_line(&error).contains("exit code 3"), "{error}");
    assert_eq!(t.wait_exit()?.code(), Some(3));
    let error = t.send(Key::Enter).expect_err("nobody reads it");
    assert!(first_line(&error).contains("exit code 3"), "{error}");
    Ok(())
}

/// A program of which only the terminal has closed. On macOS that takes the
/// end of the program: while it lives, the master reads no end.
#[cfg(target_os = "linux")]
mod still_running {
    use super::*;
    use termlens::Signal;

    fn sh(script: &str) -> termlens::Result<Terminal> {
        Terminal::builder()
            .timeout(PATIENCE)
            .args(["-c", script])
            .spawn("sh")
    }

    const RUNNING: &str = "the program closed its terminal and is still running (";

    #[test]
    fn a_program_that_only_closed_its_terminal_is_said_to_run() -> termlens::Result<()> {
        let mut t = sh("exec </dev/null >/dev/null 2>&1; exec sleep 60")?;
        let error = t.wait_until(|_| false).expect_err("nothing satisfies it");
        assert!(matches!(error, Error::Eof { .. }), "{error}");
        assert!(first_line(&error).contains(RUNNING), "{error}");

        // It had its time to end with the first error, and the others do not
        // wait for that again. The fastest of some, as one can be slow on a
        // busy machine.
        let mut fastest = Duration::MAX;
        for _ in 0..10 {
            let at = Instant::now();
            let error = t.send(Key::Enter).expect_err("nobody reads it");
            fastest = fastest.min(at.elapsed());
            assert!(first_line(&error).contains(RUNNING), "{error}");
        }
        assert!(fastest < Duration::from_millis(100), "{fastest:?}");

        // It does run: a signal reaches it, and then it has ended.
        t.signal(Signal::Kill)?;
        let status = t.wait_exit()?;
        assert!(status.signal().is_some(), "{status}");
        let error = t.send(Key::Enter).expect_err("nobody reads it");
        let ended = format!("the program has ended: {status} (");
        assert!(first_line(&error).contains(&ended), "{error}");
        Ok(())
    }

    /// Its terminal can close a moment before the program is gone. One that
    /// takes 20 ms more is waited for. On a busy machine it can take longer
    /// than it is given, so this may fail some of the time, and not always.
    #[test]
    fn a_program_that_ends_just_after_its_terminal_closed_has_ended() -> termlens::Result<()> {
        for _ in 0..25 {
            let mut t = sh("exec </dev/null >/dev/null 2>&1; sleep 0.02; exit 3")?;
            let error = t.wait_until(|_| false).expect_err("nothing satisfies it");
            let line = first_line(&error);
            if line.contains("the program has ended: exit code 3 (") {
                return Ok(());
            }
            assert!(line.contains(RUNNING), "{line}");
        }
        panic!("the end of the program was never waited for");
    }
}

/// Whether `pid`, a child of this process that nobody has reaped, has ended.
#[cfg(unix)]
fn has_ended(pid: u32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps runs");
    String::from_utf8_lossy(&out.stdout)
        .trim_start()
        .starts_with('Z')
}

/// A program that has just ended, and a helper it started that goes on.
#[cfg(unix)]
fn ended_with_a_helper() -> termlens::Result<Terminal> {
    // The helper ignores the hang-up that the end of the program brings. It
    // counts on, so that no wait for quiet is over either, and ends when it
    // cannot write any more, after the drop.
    const SCRIPT: &str = "sh -c 'trap \"\" HUP; n=0; \
         while n=$((n + 1)) && echo \"helper $n\"; do sleep 0.01; done' 2>/dev/null & \
         read _; exit 3";
    let mut t = Terminal::builder()
        .timeout(PATIENCE)
        .args(["-c", SCRIPT])
        .spawn("sh")?;
    t.wait_until(|s| s.contains("helper "))?;
    t.send(Key::Enter)?;
    let pid = t.pid().expect("a pid");
    let start = Instant::now();
    while !has_ended(pid) {
        assert!(start.elapsed() < PATIENCE, "the program does not end");
        std::thread::yield_now();
    }
    Ok(t)
}

/// A program that has ended, and a helper it started that has the terminal
/// open, so that no wait sees it close. Each runs out of time, and says that
/// the program is gone. It said nothing of that, and the screen looked as if
/// the program were still at work.
///
/// On macOS the end of the program takes the terminal from its helpers too.
/// So there the wait is over at once, and it says the same.
#[cfg(unix)]
#[test]
fn a_wait_says_that_the_program_has_ended_though_a_helper_goes_on() -> termlens::Result<()> {
    const CLOSES: bool = cfg!(target_os = "macos");
    const TIME: Duration = if CLOSES { PATIENCE } else { SHORT };
    let calls: [(&str, Call); 5] = [
        ("wait_until", |t| {
            t.wait_until_for(|_| false, TIME).map(drop)
        }),
        ("wait_frame", |t| {
            t.wait_frame_for(|_| false, TIME).map(drop)
        }),
        ("wait_idle", |t| t.wait_idle_for(PATIENCE, TIME).map(drop)),
        ("wait_stable", |t| {
            t.wait_stable_for(PATIENCE, TIME).map(drop)
        }),
        ("snapshot_after", |t| {
            t.snapshot_after_for(|_| false, TIME).map(drop)
        }),
    ];
    for (name, call) in calls {
        let mut t = ended_with_a_helper()?;
        match call(&mut t) {
            // A closed terminal is quiet.
            Ok(()) => assert!(CLOSES && matches!(name, "wait_idle" | "wait_stable")),
            Err(error) => {
                let (kind, says) = if CLOSES {
                    (matches!(error, Error::Eof { .. }), " (")
                } else {
                    (
                        matches!(error, Error::Timeout { .. }),
                        ", and something it started still has the terminal open",
                    )
                };
                assert!(kind, "{name}: {error}");
                let says = format!(" — the program has ended: exit code 3{says}");
                let line = first_line(&error);
                assert!(line.contains(&says), "{name}: {says:?} in {line}");
            }
        }
        // It took nothing: the exit is still there to be waited for.
        assert_eq!(t.wait_exit()?.code(), Some(3), "{name}");
    }
    Ok(())
}

/// That terminal gets a tenth of a second to close, for the message to say that
/// it has not. Once, and not in each wait that runs out: a test that looks
/// again and again took that much longer every time.
#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn a_terminal_that_stays_open_is_waited_for_once() -> termlens::Result<()> {
    let mut t = ended_with_a_helper()?;
    let start = Instant::now();
    for _ in 0..20 {
        let error = t
            .wait_until_for(|_| false, Duration::ZERO)
            .expect_err("it cannot pass");
        let line = first_line(&error);
        assert!(line.contains("still has the terminal open"), "{line}");
    }
    let took = start.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
    Ok(())
}

/// A program without a helper that leaves much work behind: each of these bytes
/// clears or scrolls a large screen. A wait that runs out while termlens is
/// still at it named a helper that did not exist.
#[cfg(unix)]
#[test]
fn a_wait_names_no_helper_where_there_is_none() -> termlens::Result<()> {
    const SCRIPT: &str = "n=0; while [ $n -lt 3000 ]; do n=$((n + 1)); \
         printf '\\033[2J\\033[50Sx'; done; exit 3";
    let mut t = Terminal::builder()
        .size(300, 100)
        .timeout(PATIENCE)
        .args(["-c", SCRIPT])
        .spawn("sh")?;
    let pid = t.pid().expect("a pid");
    let start = Instant::now();
    while !has_ended(pid) {
        assert!(start.elapsed() < PATIENCE, "the program does not end");
        std::thread::yield_now();
    }
    let error = t
        .wait_until_for(|_| false, Duration::ZERO)
        .expect_err("it cannot pass");
    let line = first_line(&error);
    assert!(
        line.contains(" — the program has ended: exit code 3"),
        "{line}"
    );
    assert!(!line.contains("something it started"), "{line}");
    assert_eq!(t.wait_exit()?.code(), Some(3));
    Ok(())
}

/// A wait that fails, and a program that is at work: nothing about an end.
#[test]
fn a_wait_says_nothing_of_a_program_that_runs() -> termlens::Result<()> {
    let mut t = emit(&["up", "--wait"])?;
    t.wait_until(|s| s.contains("up"))?;
    let error = t
        .wait_until_for(|_| false, SHORT)
        .expect_err("it cannot pass");
    assert!(
        first_line(&error).starts_with(
            "timed out after 300ms: the condition of `wait_until` never became true (crates"
        ),
        "{error}"
    );
    Ok(())
}

/// Checks that `$call` fails with an error whose first line ends with this
/// file and line, and gives that line.
macro_rules! fails_here {
    ($call:expr) => {{
        let error = $call.expect_err("the call is meant to fail");
        let line = first_line(&error);
        let here = format!(" ({}:{})", file!(), line!());
        assert!(line.ends_with(&here), "{here:?} at the end of {line:?}");
        assert_eq!(line.matches(file!()).count(), 1, "{line}");
        line
    }};
}

/// A command and a pattern with a line break are named on the first line like any
/// other, with the place behind them. They broke that line, and what had
/// happened to them stood somewhere below.
#[test]
fn what_has_several_lines_is_named_on_one() -> termlens::Result<()> {
    let soon = Duration::from_millis(10);
    let mut t = emit(&["one\ntwo\x1b[m", "--wait"])?;
    t.wait_until(|s| s.contains("two"))?;
    let line = fails_here!(t.wait_exit_for(soon));
    let command = r" one\ntwo\u{1b}[m --wait`";
    assert!(line.contains(&format!("{command} to exit")), "{line}");
    #[cfg(feature = "regex")]
    {
        let pattern = regex::Regex::new("(?x) a # first\n b # second").expect("a pattern");
        let line = fails_here!(t.wait_until_matches_for(&pattern, soon));
        let named = r"a row matching `(?x) a # first\n b # second`";
        assert!(line.contains(named), "{line}");
    }
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    let line = fails_here!(t.send(Key::Enter));
    assert!(
        line.contains(&format!("{command}: the program has ended")),
        "{line}"
    );
    Ok(())
}

/// Each call names the line it stands on, whatever it fails with.
#[test]
fn every_call_that_fails_names_its_line() -> termlens::Result<()> {
    let left = MouseButton::Left;

    // To a program that has asked for neither the mouse nor the focus.
    let mut t = emit(&["up", "--wait"])?;
    t.wait_until(|s| s.contains("up"))?;
    for line in [
        fails_here!(t.click(1, 1)),
        fails_here!(t.click_with(left, 1, 1)),
        fails_here!(t.drag(left, 1, 1, 2, 2)),
        fails_here!(t.mouse_move(1, 1)),
        fails_here!(t.mouse_down(left, 1, 1)),
        fails_here!(t.mouse_up(left, 1, 1)),
        fails_here!(t.scroll(1, 1, Scroll::Up)),
        fails_here!(t.scroll_with(Scroll::Up, 1, 1)),
    ] {
        assert!(line.starts_with("input not receivable: "), "{line}");
    }
    // Windows' own console asks for the focus by itself.
    #[cfg(any(unix, newer_conpty))]
    for line in [fails_here!(t.focus_in()), fails_here!(t.focus_out())] {
        assert!(line.starts_with("input not receivable: "), "{line}");
    }
    let recorder = t.record();
    let line = fails_here!(recorder.stop());
    assert!(line.contains("nothing to record"), "{line}");
    for line in [
        fails_here!(t.resize(0, 24)),
        fails_here!(t.resize_and_wait(0, 24, |_| true)),
    ] {
        assert!(line.starts_with("invalid terminal size: "), "{line}");
    }
    let soon = Duration::from_millis(10);
    for line in [
        fails_here!(t.wait_until_for(|_| false, soon)),
        fails_here!(t.wait_frame_for(|_| false, soon)),
        fails_here!(t.wait_idle_for(PATIENCE, soon)),
        fails_here!(t.wait_stable_for(PATIENCE, soon)),
        fails_here!(t.snapshot_after_for(|_| false, soon)),
        fails_here!(t.resize_and_wait_for(90, 24, |_| false, soon)),
        fails_here!(t.wait_exit_for(soon)),
    ] {
        assert!(line.starts_with("timed out after 10ms"), "{line}");
    }

    // To one that tracks the mouse, with a position it cannot have. In raw
    // mode, as Windows' own console passes its request on only then.
    let mut t = emit(&["--raw-mode", "--csi", "?1003h", "up", "--wait"])?;
    t.wait_until(|s| s.contains("up"))?;
    for line in [
        fails_here!(t.click(99, 1)),
        fails_here!(t.drag(left, 1, 1, 2, 99)),
        fails_here!(t.mouse_move(99, 1)),
        fails_here!(t.mouse_down(left, 99, 1)),
        fails_here!(t.mouse_up(left, 99, 1)),
        fails_here!(t.scroll(99, 1, Scroll::Up)),
    ] {
        assert!(line.contains("is outside the 80x24 grid"), "{line}");
    }

    // To one that has ended.
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    for line in [
        fails_here!(t.send(Key::Enter)),
        fails_here!(t.send_after(Duration::ZERO, Key::Enter)),
        fails_here!(t.send_str("x")),
        fails_here!(t.paste("x")),
        fails_here!(t.click(1, 1)),
        fails_here!(t.scroll(1, 1, Scroll::Up)),
        fails_here!(t.focus_in()),
        fails_here!(t.resize(90, 24)),
        fails_here!(t.resize_and_wait(90, 24, |_| true)),
    ] {
        assert!(line.starts_with("failed to send "), "{line}");
        assert!(line.contains("has ended: exit code 0"), "{line}");
    }
    let line = fails_here!(t.wait_until(|_| false));
    assert!(line.starts_with("terminal closed (EOF) "), "{line}");
    #[cfg(unix)]
    {
        let line = fails_here!(t.signal(termlens::Signal::Term));
        assert!(line.starts_with("input not receivable: "), "{line}");
        assert!(
            line.contains(": the program has ended: exit code 0 ("),
            "{line}"
        );
    }
    Ok(())
}
