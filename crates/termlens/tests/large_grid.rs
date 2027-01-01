//! The largest grid termlens accepts, painted whole and waited through
//! (#854), and watched for stillness while it never holds still (#893), and
//! a large one whose reader is never idle (#910).
//!
//! A file of its own, whose tests take turns, so that no other test
//! competes with one for the CPU: the claims are about what one wait costs,
//! and the harness runs a binary's tests in parallel. Unix only: the paint
//! is a `sh` and `awk` program.
#![cfg(unix)]

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

mod common;

/// This file's tests run one at a time.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long one paint of every cell of an `n` x `n` grid takes to arrive
/// with no wait pending, from the spawn until the exit has drained. It goes
/// first in a test, so that whatever a first `sh` and `awk` cost the machine
/// falls on it, which only loosens the bound it sets.
fn paint_alone(n: u16, patience: Duration) -> termlens::Result<Duration> {
    let mut t = termlens::Terminal::builder()
        .size(n, n)
        .timeout(patience)
        .args(["-c", paint(n, "exit 0").as_str()])
        .spawn("sh")?;
    let start = Instant::now();
    t.wait_exit()?;
    let alone = start.elapsed();
    assert!(t.screen().contains("END"), "{}", t.screen().row_text(0));
    Ok(alone)
}

/// A program painting every cell of an `n` x `n` grid, about n² bytes,
/// a character at a time, then `END` over the top-left corner, then running
/// `tail`.
fn paint(n: u16, tail: &str) -> String {
    format!(
        r#"stty -echo; awk 'BEGIN {{ for (r = 1; r <= {n}; r++) {{ printf "\033[%d;1H", r; for (c = 0; c < {n}; c++) printf "%c", 97 + (r + c) % 26 }} printf "\033[1;1HEND" }}'; {tail}"#
    )
}

/// One paint of every cell of a 1000x1000 grid, about 1 MB, waited through
/// by the first `wait_until` on `END`. Each evaluation of the predicate
/// snapshots the grid under the state lock the reader needs for every
/// read, about 90 ms in release, and the wait evaluated after every read:
/// the reader got one read in per snapshot. On the machine #854 was
/// measured on, the paint arrives in 0.95 s with no wait pending, and the
/// wait took 13.4 s, fourteen times that and past the default 5 s timeout.
/// Evaluations are now spaced by their own cost, which keeps the reader at
/// least half the lock's time, and the wait takes 1.7 s there, under twice
/// the paint.
///
/// So the claim is relative. How long the paint takes to arrive is the
/// machine's: `awk` writes it a character or two at a time, half a million
/// writes through the PTY, and the CI runners this suite runs on wait
/// through it in two to three times what that machine takes, up to the
/// 5 s timeout itself. The wait is held to a multiple of the paint
/// measured here, in the same process. Both waits get a minute, so a slow
/// machine fails on the ratio, with both numbers, and not on a timeout. A
/// timer or a scheduler can stall one attempt on a loaded machine, so the
/// wait has three, and one must keep to the bound; without the spacing
/// none comes near it.
///
/// A release-build test: a debug snapshot of this grid takes 600 ms.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "a timing claim about release builds; run with --release"
)]
fn a_wait_through_the_largest_paint_costs_a_multiple_of_the_paint() -> termlens::Result<()> {
    let _turn = one_at_a_time();
    let n = 1000;
    let patience = Duration::from_secs(60);
    let alone = paint_alone(n, patience)?;

    // Twice the paint is what the spacing allows, and a final evaluation;
    // three times and a second leave room for a noisy machine.
    let bound = alone * 3 + Duration::from_secs(1);
    let mut attempts = Vec::new();
    for _ in 0..3 {
        let mut t = termlens::Terminal::builder()
            .size(n, n)
            .timeout(patience)
            .args(["-c", paint(n, "read done").as_str()])
            .spawn("sh")?;
        let start = Instant::now();
        t.wait_until(|s| s.contains("END"))?;
        let waited = start.elapsed();
        // Every row painted, the last one too: row 1000 starts at
        // `97 + 1000 % 26`, an `m`.
        assert!(t.screen().row_text(n - 1).starts_with("mnopqrstuv"));
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
        attempts.push(waited);
        if waited < bound {
            return Ok(());
        }
    }
    panic!(
        "the paint arrives in {alone:.2?} with no wait pending, and every wait \
         through it took longer than {bound:.2?}: {attempts:.2?}"
    );
}

/// The same paint, waited through by `wait_stable` (#854): it snapshots the
/// grid to compare the picture, under the same lock, and took a snapshot
/// after every read, so a settle through the paint, the second half of
/// `snapshot_after`, ran past the default timeout. Its snapshots are now
/// spaced as `wait_until`'s evaluations are. The settle starts once the
/// paint has, and asks for half a second of stillness, more than any stall
/// of the paint on a loaded machine; the screen it returns is the finished
/// paint. The bound is the same multiple, plus that half second.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "a timing claim about release builds; run with --release"
)]
fn a_settle_through_the_largest_paint_costs_a_multiple_of_the_paint() -> termlens::Result<()> {
    let _turn = one_at_a_time();
    let n = 1000;
    let patience = Duration::from_secs(60);
    let quiet = Duration::from_millis(500);
    let alone = paint_alone(n, patience)?;

    let bound = alone * 3 + Duration::from_secs(1) + quiet;
    let mut attempts = Vec::new();
    for _ in 0..3 {
        let mut t = termlens::Terminal::builder()
            .size(n, n)
            .timeout(patience)
            .args(["-c", paint(n, "read done").as_str()])
            .spawn("sh")?;
        let start = Instant::now();
        // Row 1 starts at `97 + 1 % 26`, a `b`: the paint is under way.
        t.wait_until(|s| s.row_text(0).starts_with("bcd"))?;
        let settled = t.wait_stable(quiet)?;
        let waited = start.elapsed();
        assert!(settled.contains("END"), "{}", settled.row_text(0));
        assert!(settled.row_text(n - 1).starts_with("mnopqrstuv"));
        t.send(termlens::Key::Enter)?;
        t.wait_exit()?;
        attempts.push(waited);
        if waited < bound {
            return Ok(());
        }
    }
    panic!(
        "the paint arrives in {alone:.2?} with no wait pending, and every settle \
         through it took longer than {bound:.2?}: {attempts:.2?}"
    );
}

/// A screen that never holds still never settles, however long one snapshot
/// of it takes (#893). The application rewrites a counter at the top-left
/// without a pause. `wait_stable` counted from the last byte's arrival, and
/// a snapshot of this grid, about 90 ms in release and 600 ms in debug,
/// holds the lock the reader needs: once one cost more than `quiet`, the
/// time the waiter itself held the lock read as stillness, and the wait
/// returned at once on a screen still changing. A pause of the application
/// longer than `quiet` is real stillness, so one settle on a loaded
/// machine proves nothing: each of three tries must time out or settle,
/// and one must time out. Without the fix every try settles.
#[test]
fn a_screen_that_never_holds_still_never_settles_however_costly_its_snapshot(
) -> termlens::Result<()> {
    let _turn = one_at_a_time();
    let n = 1000;
    let quiet = Duration::from_millis(50);
    let mut settled = Vec::new();
    for _ in 0..3 {
        let mut t = termlens::Terminal::builder()
            .size(n, n)
            .timeout(Duration::from_secs(60))
            .args([
                "-c",
                "stty -echo; i=0; while :; do i=$((i+1)); printf '\\033[1;1H%d ' $i; done",
            ])
            .spawn("sh")?;
        t.wait_until(|s| s.row_text(0).trim_end().len() >= 3)?;
        match t.wait_stable_for(quiet, Duration::from_millis(1500)) {
            Err(termlens::Error::Timeout { .. }) => return Ok(()),
            Err(other) => return Err(other),
            Ok(screen) => settled.push(screen.row_text(0).trim_end().to_owned()),
        }
    }
    panic!(
        "a counter rewritten without a pause settled for {quiet:?} on every try, at {settled:?}"
    );
}

/// A picture shown and taken back between two looks is a change, however
/// costly a snapshot of the grid (#899). The application draws `B` over
/// `A` and asks where the cursor is; on the answer it draws `A` back and
/// asks again, `A_ROUND_TRIPS` times in all, then draws `B` again. Each
/// answer is built once the reader has applied what came before the
/// question, so `B` is on display at the end of a read every time, and
/// gone one round trip later, while `A` stays for several. A wait that
/// judged stillness from its own snapshots saw `B` only when one fell in
/// that round trip, and on this grid, where they are spaced by their cost,
/// it settled on `A`, on every try, without the fix.
///
/// The questions change no cell, so `A` is held still for those round
/// trips, never for a timer. The first version paused 30 ms on `A`, and on
/// macOS runners that pause took 60 to 200 ms, a cycle measured by a bell
/// rung with each `A`: `A` held still there for longer than `quiet`, the
/// wait rightly settled on it, and the test failed in half the stress
/// runs. A pause of the application longer than `quiet` is real stillness,
/// so one settle on a loaded machine proves nothing: each try must time
/// out or settle, and one must time out.
#[test]
fn a_picture_taken_back_between_two_looks_is_a_change_however_costly_its_snapshot(
) -> termlens::Result<()> {
    /// The questions asked with `A` on display, each answered before the
    /// next: `A` stays this many round trips to `B`'s one.
    const A_ROUND_TRIPS: usize = 3;
    let _turn = one_at_a_time();
    let n = 300;
    let quiet = Duration::from_millis(100);
    // Each answer, `ESC [ 1 ; 2 R`, is six bytes: the cursor is past the
    // one character drawn at the top left.
    let mut args = vec![
        "--raw-mode",
        "--raw",
        r"\e[?25l\e[1;1HA",
        "--loop",
        "--raw",
        r"\e[1;1HB\e[6n",
        "--skip",
        "6",
        "--raw",
        r"\e[1;1HA\e[6n",
        "--skip",
        "6",
    ];
    for _ in 1..A_ROUND_TRIPS {
        args.extend(["--raw", r"\e[6n", "--skip", "6"]);
    }
    let mut settled = Vec::new();
    for _ in 0..3 {
        let mut t = common::spawn_emit(
            termlens::Terminal::builder()
                .size(n, n)
                .timeout(Duration::from_secs(60)),
            &args,
        )?;
        t.wait_until(|s| !s.row_text(0).trim_end().is_empty())?;
        match t.wait_stable_for(quiet, Duration::from_secs(2)) {
            Err(termlens::Error::Timeout { .. }) => return Ok(()),
            Err(other) => return Err(other),
            Ok(screen) => settled.push(screen.row_text(0).trim_end().to_owned()),
        }
    }
    panic!(
        "a picture taken back between two looks settled for {quiet:?} on every try, at {settled:?}"
    );
}

/// Output that never pauses but changes no cell settles, however costly a
/// snapshot of the grid (#893). The application draws its screen, then
/// rings a bell without a pause. Every look at the picture follows a
/// snapshot, taken because the bells moved the terminal on, and a snapshot
/// of this grid holds the lock the reader needs for longer than the bells
/// take to arrive: the reader always holds some it has not applied when
/// the wait looks. A wait that counted the picture still only with nothing
/// held timed out here; one that waits for what was held, and finds the
/// picture as it was, settles.
#[test]
fn output_that_never_pauses_but_changes_no_cell_settles_however_costly_its_snapshot(
) -> termlens::Result<()> {
    let _turn = one_at_a_time();
    let n = 300;
    let quiet = Duration::from_millis(100);
    let mut t = termlens::Terminal::builder()
        .size(n, n)
        .timeout(Duration::from_secs(60))
        .args([
            "-c",
            "stty -echo; printf 'noisy'; while :; do printf '\\a'; done",
        ])
        .spawn("sh")?;
    t.wait_until(|s| s.contains("noisy") && s.bells() > 0)?;
    let screen = t.wait_stable_for(quiet, Duration::from_secs(30))?;
    assert_eq!(screen.row_text(0).trim_end(), "noisy");
    assert!(screen.bells() > 0, "the screen handed back is current");
    Ok(())
}

/// An unchanging page settles though its repaints come sooner than a look at
/// it takes (#909). The application erases the first row, draws the others in
/// more than is applied at once, and then the first again, every 25 ms. So
/// the reader holds the start of the next repaint whenever the wait has
/// looked, and sees another picture in every one. What it held is applied
/// by the next look, and the page has held still by then. A wait that began
/// again with each other picture in passing timed out here.
#[test]
fn a_page_repainted_sooner_than_a_look_at_it_takes_settles() -> termlens::Result<()> {
    let _turn = one_at_a_time();
    // A look at the whole grid takes about 50 ms in either build.
    let n = if cfg!(debug_assertions) { 300 } else { 800 };
    let rows = "unchanging ".repeat(12_000 / 11);
    let repaint = format!(r"\e[1;1H\e[K\e[2;1H{rows}\e[1;1Hpage");
    let mut t = common::spawn_emit(
        termlens::Terminal::builder()
            .size(n, n)
            .timeout(Duration::from_secs(60)),
        &["--raw-mode", "--loop", "--raw", &repaint, "--sleep", "25ms"],
    )?;
    t.wait_until(|s| s.row_text(0).trim_end() == "page")?;
    let screen = t.wait_stable(Duration::from_millis(100))?;
    assert_eq!(screen.row_text(0).trim_end(), "page");
    assert!(screen.row_text(9).contains("unchanging"), "{screen}");
    Ok(())
}

/// Every call returns on time beside a reader that is never idle (#910).
/// The application redraws a counter without a pause, a DEC 2026 update each
/// time, and committing one snapshots this grid. So the reader always has
/// output waiting when it lets go of the state that every wait, a send,
/// `screen()` and a resize need, and it had the state back a few
/// microseconds later, before a thread asleep on it could run: a wait of a
/// second returned after up to fourteen, and `screen()` after twelve.
///
/// A call now waits for one read to be applied, a few snapshots, and for as
/// long as the system takes to run a thread that was woken. That was up to
/// 35 ms on a free machine and 430 ms on two cores with six other threads at
/// work; without the turns it was up to seven seconds. An application that
/// paused left the reader of a fast machine idle between two updates, and
/// then the turns could be taken out without a call being late.
#[test]
fn every_call_returns_on_time_beside_a_reader_that_is_never_idle() -> termlens::Result<()> {
    const ROUNDS: usize = 5;
    let _turn = one_at_a_time();
    let deadline = Duration::from_millis(300);
    let never = Duration::from_millis(100);
    let mut late = Vec::new();
    for round in 0..ROUNDS {
        let mut t = common::spawn_emit(
            termlens::Terminal::builder()
                .size(300, 100)
                .timeout(Duration::from_secs(60)),
            &[
                "--raw-mode",
                "ready",
                "--wait",
                "--loop",
                "--raw",
                concat!(
                    r"\e[?2026h\e[10;5Htick\e[H\e[?2026l",
                    r"\e[?2026h\e[10;5Htock\e[H\e[?2026l"
                ),
            ],
        )?;
        t.wait_until(|s| s.contains("ready"))?;
        // The resizes make this a snapshot, not the last one again.
        t.resize(299, 100)?;
        t.resize(300, 100)?;
        let at = Instant::now();
        drop(t.screen());
        let margin = Duration::from_millis(1_500) + 20 * at.elapsed();
        t.send(termlens::Key::Enter)?;
        // The output backs up in this time, as it does in a longer test.
        std::thread::sleep(Duration::from_millis(300));

        let mut time = |call: &str, by: Duration, run: &mut dyn FnMut(&mut termlens::Terminal)| {
            let at = Instant::now();
            run(&mut t);
            let took = at.elapsed();
            if took > by + margin {
                late.push(format!("round {round}: {call} took {took:.2?}"));
            }
        };
        time("screen()", Duration::ZERO, &mut |t| drop(t.screen()));
        time("wait_until", deadline, &mut |t| {
            let waited = t.wait_until_for(|s| s.contains("never there"), deadline);
            assert!(matches!(waited, Err(termlens::Error::Timeout { .. })));
        });
        time("wait_idle", deadline, &mut |t| {
            let waited = t.wait_idle_for(never, deadline);
            assert!(matches!(waited, Err(termlens::Error::Timeout { .. })));
        });
        // The picture it is compared by may be one the two updates share.
        time("wait_stable", deadline, &mut |t| {
            drop(t.wait_stable_for(never, deadline));
        });
        time("send", Duration::ZERO, &mut |t| {
            t.send(termlens::Key::Enter).expect("the queue has room");
        });
        // It waits for what was written before it, for a second at most
        // (#989), and never gets to the end of that here.
        time("resize", Duration::from_secs(1), &mut |t| {
            t.resize(299, 100).expect("the size is a valid one");
        });
        time("screen()", Duration::ZERO, &mut |t| drop(t.screen()));
    }
    assert!(late.is_empty(), "{late:#?}");
    Ok(())
}

/// `wait_exit` returns with the last screen the program drew, however far
/// the reader is behind when it exits (#921).
///
/// It gave the PTY half a second after the exit to reach EOF. A frame costs
/// a snapshot, about 40 ms of this grid in a debug build, and with a
/// recorder attached every frame is taken. The program writes its 40 frames
/// into the PTY and exits, some ten of them to a read, so the reader is four
/// reads behind then, and the screen after `wait_exit` was one of the second.
#[test]
fn wait_exit_has_the_last_screen_however_far_the_reader_is_behind() -> termlens::Result<()> {
    const FRAMES: usize = 40;
    let _turn = one_at_a_time();
    let (cols, rows) = (400, 150);
    let line = "x".repeat(380);
    let mut frames = String::new();
    for n in 1..=FRAMES {
        frames.push_str(&format!(r"\e[?2026h\e[Hframe {n} {line}\e[?2026l"));
    }
    let mut t = common::spawn_emit(
        termlens::Terminal::builder()
            .size(cols, rows)
            // Four frames are kept.
            .record_budget(4 * usize::from(cols) * usize::from(rows))
            .timeout(Duration::from_secs(120)),
        &["--wait", "--raw", &frames, "--raw", r"\e[H\e[KTHE END"],
    )?;
    let recorder = t.record();
    t.send(termlens::Key::Enter)?;
    assert!(t.wait_exit()?.success());
    assert_eq!(t.screen().row_text(0).trim_end(), "THE END");
    let recording = recorder.stop()?;
    let taken = recording.len() as u64 + recording.dropped();
    assert_eq!(taken, FRAMES as u64, "every frame was taken");
    Ok(())
}
