//! `wait_stable` and `snapshot_after`: settling on the *picture* rather
//! than on silence, and the three rules for race-free waits as one call.

use std::time::{Duration, Instant};

use termlens::{Error, Key, Terminal};

mod common;

/// The `emit` fixture on a 40x6 terminal; steps are documented in
/// `fixtures/emit/src/main.rs`.
fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(
        Terminal::builder()
            .size(40, 6)
            .env_clear()
            .timeout(Duration::from_secs(10)),
        steps,
    )
}

/// Two paints two seconds apart: the settle ends between them, so the
/// screen returned shows the first and not the second — the instant that
/// held still, not a later `screen()`.
#[test]
fn snapshot_after_returns_the_screen_once_it_holds_still() -> termlens::Result<()> {
    let mut t = emit(&["first", "--sleep", "2s", " second", "--wait"])?;
    let screen = t.snapshot_after(|s| s.contains("first"))?;
    assert_eq!(screen.row_text(0).trim_end(), "first", "{screen}");
    t.wait_until(|s| s.contains("second"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The predicate half fails first, with `wait_until`'s own message: a
/// snapshot was never taken of a screen that never showed the thing.
#[test]
fn snapshot_after_fails_on_the_predicate_before_it_settles() -> termlens::Result<()> {
    let mut t = emit(&["other", "--wait"])?;
    let err = t
        .snapshot_after_for(|s| s.contains("never"), Duration::from_millis(300))
        .unwrap_err();
    match &err {
        Error::Timeout { waiting_for, .. } => assert!(
            waiting_for.starts_with("the screen predicate to hold"),
            "{waiting_for}"
        ),
        other => panic!("expected a timeout, got {other:?}"),
    }
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Bells without end, and not one cell changes. `wait_idle` cannot see
/// silence through them; `wait_stable` settles, and the screen it hands
/// back carries the bell count as of the newest byte, not as of the paint.
///
/// The bell loop is one write per iteration and nothing else — no `sleep`,
/// and no process spawned per iteration, which used to stall for hundreds
/// of milliseconds on a loaded machine, and a stall is real silence; the
/// stress workflow found exactly that against a shell loop. The
/// `wait_idle` expectation is made load-proof the same way the deadline
/// tests are: two seconds of silence cannot be observed inside a 400ms
/// deadline unless the stream had already been silent for most of it.
#[test]
fn wait_stable_ignores_output_that_changes_no_cell() -> termlens::Result<()> {
    let mut t = emit(&["noisy", "--loop", "--raw", r"\a"])?;
    t.wait_until(|s| s.contains("noisy") && s.bells() > 0)?;

    let idle = t.wait_idle_for(Duration::from_secs(2), Duration::from_millis(400));
    assert!(
        matches!(idle, Err(Error::Timeout { .. })),
        "silence never comes, so wait_idle must time out: {idle:?}"
    );

    let start = Instant::now();
    let screen = t.wait_stable(Duration::from_millis(100))?;
    assert_eq!(screen.row_text(0).trim_end(), "noisy", "{screen}");
    assert!(
        screen.bells() >= 1,
        "the returned screen is a current observation"
    );
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "settled long after the picture stopped changing: {:?}",
        start.elapsed()
    );
    Ok(())
}

/// A picture that keeps changing never settles, and the timeout says what
/// was waited for, with the deadline that applied.
///
/// `--seq` scrolls a new number onto the screen as fast as the PTY takes
/// them — one process, no per-iteration spawn to stall under load — and
/// the stillness asked for (2s) is far longer than the deadline (400ms),
/// so the wait can only succeed if the child had already been stalled for
/// most of two seconds when it began. A version of this test that asked
/// for 150ms of stillness against a shell loop with `sleep 0.02` was found
/// by the stress workflow: at 16 threads the loop's `sleep` took longer
/// than 150ms to spawn, the picture genuinely held still, and
/// `wait_stable` was right to say so.
#[test]
fn wait_stable_times_out_while_the_picture_keeps_changing() -> termlens::Result<()> {
    let mut t = emit(&["--seq", "100000000"])?;
    // Any digit: which numbers are on screen when a snapshot lands is
    // whatever the flood happens to show, so no particular one is waited for.
    t.wait_until(|s| s.text().chars().any(|c| c.is_ascii_digit()))?;
    let err = t
        .wait_stable_for(Duration::from_secs(2), Duration::from_millis(400))
        .unwrap_err();
    match err {
        Error::Timeout {
            waiting_for,
            timeout,
            ..
        } => {
            assert!(
                waiting_for.starts_with("the screen to hold still for 2s"),
                "{waiting_for}"
            );
            assert_eq!(timeout, Duration::from_millis(400));
        }
        other => panic!("expected a timeout, got {other:?}"),
    }
    Ok(())
}

/// A still picture inside an open DEC 2026 update is a half-painted frame,
/// not a settled one — the same guarantee `wait_idle` gives — and the
/// message names the real state. Closing the update lets the same picture
/// settle at once.
#[test]
fn wait_stable_does_not_settle_inside_an_open_synchronized_update() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[?2026hhalf",
        "--wait",
        "--csi",
        "?2026l",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("half"))?;
    let err = t
        .wait_stable_for(Duration::from_millis(50), Duration::from_millis(400))
        .unwrap_err();
    match &err {
        Error::Timeout { waiting_for, .. } => assert!(
            waiting_for.contains("unfinished DEC 2026 synchronized update"),
            "{waiting_for}"
        ),
        other => panic!("expected a timeout, got {other:?}"),
    }

    t.send(Key::Enter)?;
    let screen = t.wait_stable(Duration::from_millis(50))?;
    assert!(screen.contains("half"), "{screen}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The same frame repainted without a pause, each time in its own DEC 2026
/// update, the cursor hidden: nothing on display ever changes, so the wait
/// settles on it. It settled only where it found the stream between two
/// updates, and in this output it never is: each write ends one update and
/// begins and draws the next, so a read that ends where a write does ends
/// inside an update, and so does every full one, as 45 bytes divides the
/// 4095 a full read takes on Linux. The wait timed out in every run,
/// saying the application was inside an unfinished update. Inside an
/// update a terminal shows the last frame, so an update begun in the read
/// that ended the last, while the frames go on repainting the picture that
/// held still, is no reason to wait. The test above still holds: an update
/// the application leaves open is waited for.
#[test]
fn wait_stable_settles_on_one_frame_repainted_without_a_pause() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[?25l\e[?2026h\e[1;1Hhello world    \e[2;1Hgo",
        "--loop",
        "--raw",
        r"\e[?2026l\e[?2026h\e[1;1Hhello world    \e[2;1Hgo",
    ])?;
    t.wait_until(|s| s.row_text(1).starts_with("go"))?;
    let screen = t.wait_stable_for(Duration::from_millis(100), Duration::from_secs(5))?;
    assert_eq!(screen.row_text(0).trim_end(), "hello world", "{screen}");
    assert_eq!(screen.row_text(1).trim_end(), "go", "{screen}");
    Ok(())
}

/// A terminal that went quiet inside an escape sequence, or a character,
/// the application never finished is neither idle nor settled, and the
/// timeout says why (#772). Both waits refused rightly, then said only
/// "waiting for 50ms of output silence" or "for the screen to hold still"
/// about a terminal that had been silent and still all along. An open DEC
/// 2026 update already named itself; these are the other things a quiet
/// stream can end inside. A sequence past the 24 bytes captured of it is
/// shown cut, and says so.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY re-renders the program's output, so a sequence or character the program leaves unfinished never reaches the emulator (#149)"
)]
fn a_quiet_terminal_inside_an_unfinished_sequence_says_so() -> termlens::Result<()> {
    let quiet = Duration::from_millis(50);
    for (spec, inside) in [
        (
            r"ready \e]0;title",
            "an unfinished escape sequence (`^[]0;title`)",
        ),
        (r"ready \e[", "an unfinished escape sequence (`^[[`)"),
        (
            r"ready \e]0;a title longer than the capture",
            "an unfinished escape sequence (`^[]0;a title longer than …`)",
        ),
        (r"ready \xe6\xbc", "an incomplete UTF-8 character"),
    ] {
        // One write, so the bytes after the marker are read with it.
        let mut t = emit(&["--raw", spec, "--wait"])?;
        t.wait_until(|s| s.contains("ready"))?;
        match t.wait_idle_for(quiet, Duration::from_millis(400)) {
            Err(Error::Timeout { waiting_for, .. }) => assert!(
                waiting_for.contains(&format!(
                    "silent that long, but it stopped inside {inside}, and the terminal \
                     is still waiting for the rest of it"
                )),
                "{spec}: {waiting_for}"
            ),
            other => panic!("{spec}: a stream that stopped inside it is not idle: {other:?}"),
        }
        match t.wait_stable_for(quiet, Duration::from_millis(400)) {
            Err(Error::Timeout { waiting_for, .. }) => assert!(
                waiting_for.contains(&format!(
                    "held still that long, but the output is inside {inside}"
                )),
                "{spec}: {waiting_for}"
            ),
            other => panic!("{spec}: a stream that stopped inside it is not settled: {other:?}"),
        }
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }
    Ok(())
}

/// RIS is the "start over" sequence, and it ends an update the application
/// had begun: left open, every later `wait_stable` timed out naming an
/// unfinished update that no longer existed (#623). It ends focus reporting
/// too, so `focus_in` refuses rather than typing `^[[I` at a program that
/// reset.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY turns focus reporting on for itself, so focus_events() is true from the first byte (#149)"
)]
fn a_hard_reset_ends_an_open_synchronized_update() -> termlens::Result<()> {
    let mut t = emit(&[
        "--csi", "?1004h", "--csi", "?2026h", "half", "--esc", "c", "READY", "--wait",
    ])?;
    t.wait_until(|s| s.contains("READY"))?;
    let screen = t.wait_stable(Duration::from_millis(50))?;
    assert!(!screen.focus_events(), "RIS turned focus reporting off");
    let err = t.focus_in().unwrap_err();
    assert!(matches!(err, Error::Input(_)), "got: {err}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Stillness before the call counts, and so does EOF: a grid that has been
/// quiet longer than `quiet` returns without waiting it out again, and an
/// exited child's final screen is still by definition.
#[test]
fn a_screen_that_already_holds_still_settles_at_once() -> termlens::Result<()> {
    let mut t = emit(&["settled", "--wait"])?;
    t.wait_until(|s| s.contains("settled"))?;
    // The one kind of sleep CONTRIBUTING §3 allows: the subject of the
    // assertion, not a wait. Stillness has to *elapse* before the call for
    // this test to mean anything; no predicate can stand in for time passing.
    std::thread::sleep(Duration::from_millis(1200));
    let start = Instant::now();
    let screen = t.wait_stable(Duration::from_secs(1))?;
    // Waiting the stillness out again would take a full second; an
    // immediate return takes far less even on a loaded machine.
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "a 1s stillness already elapsed was waited out again: {:?}",
        start.elapsed()
    );
    assert!(screen.contains("settled"), "{screen}");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    let screen = t.wait_stable(Duration::from_secs(5))?;
    assert!(screen.contains("settled"), "EOF is still: {screen}");
    Ok(())
}
