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

/// The predicate half fails first, with its own message: a
/// snapshot was never taken of a screen that never showed the thing.
#[test]
fn snapshot_after_fails_on_the_predicate_before_it_settles() -> termlens::Result<()> {
    let mut t = emit(&["other", "--wait"])?;
    let err = t
        .snapshot_after_for(|s| s.contains("never"), Duration::from_millis(300))
        .unwrap_err();
    match &err {
        Error::Timeout { waiting_for, .. } => assert!(
            waiting_for.starts_with("the condition of `snapshot_after`"),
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

/// An update begun before the picture has held still for long enough, and
/// never ended, is waited for, whatever the application ended before it.
/// What a terminal shows by then has held still since before it began, but
/// that is so in the middle of any slow repaint.
#[test]
fn wait_stable_waits_for_an_update_begun_before_the_picture_was_still() -> termlens::Result<()> {
    let still = r"\e[?2026hstill\r\e[?2026l";
    let mut t = emit(&[
        "--raw",
        still,
        "--sleep",
        "50ms",
        "--raw",
        still,
        "--sleep",
        "50ms",
        "--raw",
        r"\e[?2026hhalf",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("still"))?;
    let (quiet, timeout) = (Duration::from_secs(1), Duration::from_millis(1600));
    match t.wait_stable_for(quiet, timeout) {
        Err(Error::Timeout { waiting_for, .. }) => assert!(
            waiting_for.contains("unfinished DEC 2026 synchronized update"),
            "{waiting_for}"
        ),
        other => panic!("expected a timeout, got {other:?}"),
    }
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

/// A picture replaced for good while the output goes on without a pause: no
/// pause ever says that another is there, so once it has not been seen for
/// `quiet` the wait looks, and settles on the one that replaced it.
#[test]
fn wait_stable_settles_on_what_replaced_the_picture_without_a_pause() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[?25l\e[1;1Hone",
        "--sleep",
        "20ms",
        "--loop",
        "--raw",
        r"\e[?2026h\e[1;1Htwo\e[?2026l",
    ])?;
    t.wait_until(|s| s.text().starts_with(['o', 't']))?;
    let screen = t.wait_stable_for(Duration::from_millis(400), Duration::from_secs(8))?;
    assert_eq!(screen.row_text(0).trim_end(), "two", "{screen}");
    Ok(())
}

/// The `emit` fixture on a grid of its own, for repaints of many bytes.
fn emit_on(cols: u16, rows: u16, steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(
        Terminal::builder()
            .size(cols, rows)
            .env_clear()
            .timeout(Duration::from_secs(30)),
        steps,
    )
}

/// Rows `from` to `to` of a page of text `cols` wide, as `--raw` takes
/// them, each on the next line and none reaching the right margin.
fn page(cols: usize, rows: std::ops::Range<usize>) -> String {
    let lines: Vec<String> = rows
        .map(|row| {
            let line = format!("line {row:03} ").repeat(cols.div_ceil(9));
            line[..cols - 1].to_owned()
        })
        .collect();
    lines.join(r"\r\n")
}

/// Every row of the page is on `screen`, whole.
fn assert_page(screen: &termlens::Screen, how: &str) {
    for row in 0..screen.rows() {
        let line = format!("line {row:03} ").repeat(usize::from(screen.cols()).div_ceil(9));
        let whole = &line[..usize::from(screen.cols()) - 1];
        assert_eq!(screen.row_text(row).trim_end(), whole.trim_end(), "{how}");
    }
}

/// An unchanging screen repainted on a timer settles however many reads a
/// repaint takes (#909). This one is 10 KB, and a read gives 4 KB at most on
/// Linux, so all but the last end in the middle of it, with the cursor
/// elsewhere, and with the rows not drawn yet blank where it clears the
/// screen first. The wait took each for a change: it settled in none of 48
/// tries on a screen of this size, where 0.11.12 did in nearly all. So does
/// a repaint with a question in the middle that the application never reads
/// the answer to: behind one it waits on, what is on display counts. On
/// Windows its own console draws a repaint in two goes, up to 24 ms apart,
/// and such a screen hardly ever settled.
#[test]
fn wait_stable_settles_on_a_screen_repainted_in_several_reads() -> termlens::Result<()> {
    let (top, bottom) = (page(200, 0..25), page(200, 25..50));
    for (how, repaint) in [
        ("over itself", format!(r"\e[H{top}\r\n{bottom}")),
        ("cleared first", format!(r"\e[H\e[2J{top}\r\n{bottom}")),
        ("with a question", format!(r"\e[H{top}\e[6n\r\n{bottom}")),
    ] {
        let steps = ["--raw-mode", "--loop", "--raw", &repaint, "--sleep", "50ms"];
        let mut t = emit_on(200, 50, &steps)?;
        t.wait_until(|s| s.contains("line 049"))?;
        let settled = t.wait_stable_for(Duration::from_millis(100), Duration::from_secs(15));
        let screen = settled.unwrap_or_else(|e| panic!("{how}: {e}"));
        assert_page(&screen, how);
    }
    Ok(())
}

/// An unchanging screen repainted in DEC 2026 updates settles however long
/// each takes to draw (#918). At 11 KB one is several reads, so that nearly
/// every look came in the middle of an update, and it was the half of it on
/// the grid that the wait judged by: with the screen cleared first, or the
/// cursor shown again at the end, that is another picture, and the wait
/// timed out saying of an application that ends sixty updates a second that
/// it began one it never ended. A terminal goes on showing the screen from
/// before an update until it ends.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console ends a DEC 2026 update ahead of what was drawn in it, so none holds the screen back (#149)"
)]
fn wait_stable_settles_on_a_large_screen_repainted_in_updates() -> termlens::Result<()> {
    let page = page(60, 0..200);
    for (how, first, last) in [
        ("over itself", "", ""),
        ("cursor shown last", "", r"\e[?25h"),
        ("cleared first", r"\e[2J", ""),
    ] {
        let repaint = format!(r"\e[?2026h\e[?25l{first}\e[H{page}{last}\e[?2026l");
        for pause in [&["--sleep", "16ms"][..], &[]] {
            let steps = [&["--raw-mode", "--loop", "--raw", &repaint][..], pause].concat();
            let mut t = emit_on(60, 200, &steps)?;
            // Not on the grid, where the last line is there for a moment only.
            t.wait_frame(|s| s.contains("line 199"))?;
            let settled = t.wait_stable_for(Duration::from_millis(100), Duration::from_secs(15));
            let screen = settled.unwrap_or_else(|e| panic!("{how}, {pause:?}: {e}"));
            assert_page(&screen, how);
        }
    }
    Ok(())
}

/// Two pictures in turn, neither there for `quiet`, are not still however
/// fast they follow each other and however many reads each takes (#899,
/// #909): one cell, and a whole screen redrawn with one cell different. The
/// application goes on once its question behind a picture is answered, so
/// termlens has each one in turn. A sleep of a millisecond takes more than 100
/// on a busy macOS machine, and a picture there for so long does settle. Any
/// machine can run the application late for once, so each has a few tries, and
/// one of them must time out. Windows' own console answers by itself and draws
/// at most once in 8 ms, and of two faster ones it shows either, by chance the
/// same for a while: there each is on display for 30 ms.
#[test]
fn two_pictures_in_turn_do_not_settle_however_they_are_drawn() -> termlens::Result<()> {
    let page = page(200, 0..50);
    let whole = |cell| format!(r"\e[?25l\e[H{page}\e[25;80H{cell}");
    let (one, other) = (whole("A"), whole("B"));
    let first = format!("{one}{}", r"\e[1;1H");
    let cases: [(&str, [&str; 3]); 2] = [
        ("a cell", [&first, r"\e[1;1HA", r"\e[1;1HB"]),
        ("a screen", [&first, &one, &other]),
    ];
    // The answer is `ESC [ 1 ; 1 R`.
    let (asked, pause) = if cfg!(all(windows, not(newer_conpty))) {
        ("", ["--sleep", "30ms"])
    } else {
        (r"\e[1;1H\e[6n", ["--skip", "6"])
    };
    for (what, [first, one, other]) in cases {
        let (one, other) = (format!("{one}{asked}"), format!("{other}{asked}"));
        let steps = [
            &["--raw-mode", "--raw", first, "--loop", "--raw", &one][..],
            &pause,
            &["--raw", &other],
            &pause,
        ]
        .concat();
        let mut settled = 0;
        while settled < 5 {
            let mut t = emit_on(200, 50, &steps)?;
            t.wait_until(|s| s.contains("line 049"))?;
            match t.wait_stable_for(Duration::from_millis(100), Duration::from_secs(2)) {
                Err(Error::Timeout { .. }) => break,
                Err(other) => return Err(other),
                Ok(_) => settled += 1,
            }
        }
        assert!(settled < 5, "{what} in turn settled on every try");
    }
    Ok(())
}

/// What a frame showed that another replaced within the same read is not
/// seen, however many frames there were and with a recorder attached or
/// not (#926). The application writes one frame of `AAA` and `n` of `BBB` at
/// a time. With up to seven the wait saw the `AAA` and timed out, with more
/// it settled, as such a frame was not built, and a recorder, for which
/// each is, made it time out again.
#[test]
fn a_frame_replaced_within_a_read_is_not_seen_with_a_recorder_or_without() -> termlens::Result<()> {
    let frame = |text: &str| format!(r"\e[?2026h\e[H{text}\e[?2026l");
    for n in [1, 7, 8, 9] {
        for recorded in [false, true] {
            let write = frame("AAA") + &frame("BBB").repeat(n);
            let steps = ["--raw-mode", "--loop", "--raw", &write, "--sleep", "30ms"];
            let mut t = emit(&steps)?;
            let recorder = recorded.then(|| t.record());
            t.wait_until(|s| s.contains("BBB"))?;
            let settled = t.wait_stable_for(Duration::from_millis(150), Duration::from_secs(10));
            let screen = settled.unwrap_or_else(|e| panic!("{n}, {recorded}: {e}"));
            assert_eq!(screen.row_text(0).trim_end(), "BBB", "{n}, {recorded}");
            drop(recorder);
        }
    }
    Ok(())
}

/// A wait that times out while updates come and go says what it waited for,
/// and not that the application is inside one it never ends (#918): it is
/// inside one at almost any moment, and goes on to end each. An update that
/// is left open after as many is blamed, and shown half painted.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console keeps DEC 2026 to itself, so no update reaches the emulator (#149)"
)]
fn only_an_update_that_is_never_ended_is_blamed_for_a_timeout() -> termlens::Result<()> {
    let page = page(60, 0..200);
    let update = |cell| format!(r"\e[?2026h\e[H\e[2J{page}\e[1;1H{cell}\e[?2026l");
    let (one, other) = (update("A"), update("B"));
    // Neither can be there in the time, so the deadline is what ends it.
    let (quiet, timeout) = (Duration::from_secs(5), Duration::from_millis(600));
    let blame = "unfinished DEC 2026 synchronized update (Begin with no End)";
    let said = |result: termlens::Result<termlens::Screen>| match result {
        Err(Error::Timeout {
            waiting_for,
            screen,
            ..
        }) => (waiting_for, screen),
        other => panic!("nothing holds still for {quiet:?}: {other:?}"),
    };

    let mut t = emit_on(60, 200, &["--loop", "--raw", &one, "--raw", &other])?;
    t.wait_frame(|s| s.contains("line 199"))?;
    let (message, screen) = said(t.wait_stable_for(quiet, timeout));
    assert!(!message.contains(blame), "{message}");
    assert!(screen.contains("line 199"), "half painted:\n{screen}");
    let idle = t.wait_idle_for(quiet, timeout);
    let (message, _) = said(idle);
    assert!(!message.contains(blame), "{message}");

    let steps = [
        "--raw",
        &one,
        "--raw",
        &other,
        "--raw",
        r"\e[?2026h\e[2J\e[Hhalf",
        "--wait",
    ];
    let mut t = emit_on(60, 200, &steps)?;
    t.wait_until(|s| s.contains("half"))?;
    let (message, screen) = said(t.wait_stable_for(quiet, timeout));
    assert!(message.contains(blame), "{message}");
    assert_eq!(screen.text().trim_end(), "half");
    let idle = t.wait_idle_for(quiet, timeout);
    let (message, _) = said(idle);
    assert!(message.contains(blame), "{message}");
    Ok(())
}

/// Inside an update a wait settles once the application has ended one since
/// the picture was first found still for long enough. That holds only while
/// no other is seen, not even in the middle of the output: an End ahead of
/// one says nothing of an update begun behind it, and the wait settled
/// inside such an update, which is never ended.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console keeps DEC 2026 to itself, so no update reaches the emulator (#149)"
)]
fn an_update_ended_before_another_picture_does_not_settle_the_wait() -> termlens::Result<()> {
    // More than is applied at once, so that `two` is on display in between.
    let rest = r"\e[?2026l\e[Htwo\{12000 \a}\e[Hone\e[?2026h\e[2J\e[Hhalf";
    let mut t = emit(&[
        "--raw-mode",
        "--raw",
        r"\e[Hone",
        // The wait begins ahead of the update, and sees what is on display.
        "--sleep",
        "60ms",
        "--raw",
        r"\e[?2026h",
        "--sleep",
        "800ms",
        "--raw",
        rest,
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("one"))?;
    match t.wait_stable_for(Duration::from_millis(500), Duration::from_millis(2500)) {
        Err(Error::Timeout { waiting_for, .. }) => {
            assert!(waiting_for.contains("unfinished DEC 2026"), "{waiting_for}");
        }
        other => panic!("settled inside an update that is never ended: {other:?}"),
    }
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
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console re-renders the program's output, so a sequence or character the program leaves unfinished never reaches the emulator (#149)"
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
        // Rust's standard output keeps half a character back on Windows.
        if cfg!(windows) && inside.contains("UTF-8") {
            continue;
        }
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
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console turns focus reporting on for itself, so focus_events() is true from the first byte (#149)"
)]
fn a_hard_reset_ends_an_open_synchronized_update() -> termlens::Result<()> {
    let mut t = emit(&[
        "--csi", "?1004h", "--csi", "?2026h", "half", "--esc", "c", "READY", "--wait",
    ])?;
    t.wait_until(|s| s.contains("READY"))?;
    let screen = t.wait_stable(Duration::from_millis(50))?;
    assert!(!screen.focus_events(), "RIS turned focus reporting off");
    let err = t.focus_in().unwrap_err();
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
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
    // So does silence, for `wait_idle`.
    let start = Instant::now();
    t.wait_idle(Duration::from_secs(1))?;
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "a 1s silence already elapsed was waited out again: {:?}",
        start.elapsed()
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    let screen = t.wait_stable(Duration::from_secs(5))?;
    assert!(screen.contains("settled"), "EOF is still: {screen}");
    Ok(())
}
