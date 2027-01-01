//! `wait_frame` (DEC 2026 synchronized output): predicates run only on
//! complete frames, torn repaints are never observable, and apps that
//! don't speak synchronized output fail with guidance instead of silence.

use std::time::{Duration, Instant};

use termlens::{Error, FrameTiming, Key, Terminal};

mod common;
use common as util;

/// The `emit` fixture from a builder the test has timed; steps are
/// documented in `fixtures/emit/src/main.rs`. A burst that must arrive as
/// one read is one `--raw`.
fn emit(builder: termlens::TerminalBuilder, steps: &[&str]) -> termlens::Result<Terminal> {
    util::spawn_emit(builder, steps)
}

/// Three complete frames as one write: `STEP 1`, `STEP 2`, `STEP 3`.
const BURST_OF_THREE: &str =
    r"\e[?2026h\e[HSTEP 1\e[?2026l\e[?2026h\e[HSTEP 2\e[?2026l\e[?2026h\e[HSTEP 3\e[?2026l";

fn spawn_form_echo() -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(80, 24)
        .timeout(Duration::from_secs(10))
        .env_clear()
        .spawn(util::fixture_bin("form-echo"))
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn the_frame_completed_before_the_call_is_evaluated() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    // The fixture's first synchronized frame has long completed by the time
    // this wait starts; entry evaluation must still see it.
    t.wait_frame(|s| s.contains("form-echo ready"))?;
    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_frame_is_internally_consistent() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    t.send_str("hi")?;
    // Both the input line and the last-key line are painted in the same
    // synchronized update, so a frame satisfying one must satisfy the
    // other. The returned frame is what the predicate saw, so the sibling
    // row is checked on that exact instant rather than on a later
    // `screen()` that may already have moved on.
    let frame = t.wait_frame(|s| s.contains("input: hi"))?;
    assert!(
        frame.contains("last: char:i"),
        "frame satisfied one row but not its sibling:\n{frame}"
    );

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_torn_repaint_is_never_observed() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    // F2 paints "torn: left", flushes, sleeps 150ms, then paints " right"
    // and ends the synchronized update. The bytes arrive in two bursts;
    // the frame completes only with the second.
    t.send(Key::F(2))?;
    let row = t.wait_frame(|s| s.contains("torn: left"))?.row_text(5);
    assert!(
        row.contains("torn: left right"),
        "wait_frame observed a torn frame: {row:?}"
    );

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn apps_without_synchronized_output_time_out_with_guidance() {
    // hello-tui never emits DEC 2026.
    let mut t = Terminal::builder()
        .size(80, 24)
        // Generous default: the fixture's first paint is not what is under
        // test here, and on a loaded runner it can take a while. The
        // deadline that matters is the per-call one below.
        .timeout(Duration::from_secs(10))
        .env_clear()
        .spawn(util::fixture_bin("hello-tui"))
        .unwrap();
    t.wait_until(|s| s.contains("╯")).unwrap();

    let start = Instant::now();
    let err = t
        .wait_frame_for(|_| true, Duration::from_millis(500))
        .unwrap_err();
    assert!(start.elapsed() >= Duration::from_millis(500));

    let msg = err.to_string();
    assert!(msg.contains("2026"), "no guidance in: {msg}");
    assert!(msg.contains("wait_until"), "no alternative named in: {msg}");
    assert!(err.screen().is_some(), "timeout must still embed a screen");

    t.send(Key::Char('q')).unwrap();
    assert!(t.wait_exit().unwrap().success());
}

/// The timeout error must show the screen as it is *now*, like every
/// other wait: its header says so, and in CI the embedded dump is often
/// the only evidence available. The last completed frame can be
/// arbitrarily old.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn wait_frame_timeouts_embed_the_live_screen_not_the_last_frame() {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        // One synchronized frame, then unbracketed output that will
        // never complete a frame.
        &[
            "--raw",
            r"\e[?2026h\e[HOLD FRAME\e[?2026l",
            "\r\nLIVE SCREEN",
            "--wait",
        ],
    )
    .unwrap();
    t.wait_frame(|s| s.contains("OLD FRAME")).unwrap();
    t.wait_until(|s| s.contains("LIVE SCREEN")).unwrap();

    let err = t
        .wait_frame_for(|s| s.contains("never painted"), Duration::from_millis(400))
        .unwrap_err();
    let screen = err.screen().expect("timeouts embed a screen");
    assert!(
        screen.contains("LIVE SCREEN"),
        "the embedded screen is stale — it must match the header:\n{screen}"
    );
    // The only frame drawn was already returned, so the message says the
    // application has not repainted rather than blaming the predicate.
    let msg = err.to_string();
    assert!(
        msg.contains("has not completed a repaint") && msg.contains("1 complete frame in total"),
        "the frame count and the reason belong in the message: {msg}"
    );
}

/// Several frames can complete inside one read. Each must stay
/// observable, in the order the application drew them — a progress
/// counter ticking 1, 2, 3 in a single write used to be visible only
/// at 3.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn every_frame_of_a_burst_is_observable_in_order() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        // Three complete frames in ONE write, then park.
        &["--raw", BURST_OF_THREE, "--wait"],
    )?;

    // Settle on the live screen first, so all three frames have certainly
    // arrived (and been coalesced into as few reads as the OS chose)
    // before any of them is consumed. `wait_until` observes the grid, not
    // the frame ring, so it leaves the cursor where it is.
    t.wait_until(|s| s.contains("STEP 3"))?;

    // Now every frame of the burst is observable, oldest first, and each
    // call returns the frame it matched.
    assert!(t.wait_frame(|s| s.contains("STEP 1"))?.contains("STEP 1"));
    assert!(t.wait_frame(|s| s.contains("STEP 2"))?.contains("STEP 2"));
    assert!(t.wait_frame(|s| s.contains("STEP 3"))?.contains("STEP 3"));

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The text of row 0, which is all a frame of this kind has.
fn first_row(s: &termlens::Screen) -> String {
    s.row_text(0).trim_end().to_owned()
}

/// Frame `n` of a sequence, complete in itself: row 0 reads `FRAME n`.
fn frame_n(n: u32) -> String {
    format!(r"\e[?2026h\e[2J\e[HFRAME {n}\e[?2026l")
}

/// What a predicate that counts is asked, as the first row of each frame
/// and in order, until the third question, which it answers yes to. Asking
/// the same frame twice would show as a repeat, and the third question
/// would then land on the second frame (#990).
fn third_question_is_the_third_frame(t: &mut Terminal) -> termlens::Result<()> {
    let mut asked = Vec::new();
    let frame = t.wait_frame(|s| {
        asked.push(first_row(s));
        asked.len() == 3
    })?;
    assert_eq!(asked, ["FRAME 1", "FRAME 2", "FRAME 3"]);
    assert_eq!(first_row(&frame), "FRAME 3");
    Ok(())
}

/// A predicate is asked about each frame once, however the frames arrive.
/// Here they come in five reads, 100 ms apart, so the wait looks at each as
/// it lands, and every look used to start again at the oldest frame it had
/// not returned: five frames took fifteen questions, and a predicate that
/// counted to three was answered by the second frame (#990). The spacing is
/// the fixture's, and the assertion holds at any spacing: it only has to
/// be wide enough for the bug to show.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_predicate_is_asked_once_about_each_frame_when_they_arrive_apart() -> termlens::Result<()> {
    let frames: Vec<String> = (1..=5).map(frame_n).collect();
    let mut steps = Vec::new();
    for frame in &frames {
        steps.extend(["--raw", frame.as_str(), "--sleep", "100ms"]);
    }
    steps.push("--wait");
    let mut t = emit(Terminal::builder().timeout(Duration::from_secs(30)), &steps)?;

    third_question_is_the_third_frame(&mut t)?;

    // The rest are asked once each too, to the end of what was drawn.
    let mut asked = Vec::new();
    t.wait_frame(|s| {
        asked.push(first_row(s));
        asked.len() == 2
    })?;
    assert_eq!(asked, ["FRAME 4", "FRAME 5"]);

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The same five frames in one read: one look, and still one question each.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_predicate_is_asked_once_about_each_frame_when_they_arrive_together() -> termlens::Result<()> {
    let burst: String = (1..=5).map(frame_n).collect();
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", &burst, "--wait"],
    )?;
    t.wait_until(|s| s.contains("FRAME 5"))?;

    third_question_is_the_third_frame(&mut t)?;

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// What a call was asked is its own: the next call asks again, and a frame
/// the last one refused is offered to it, as one that timed out leaves the
/// cursor where it was. A mark that outlived the call would have this one
/// time out.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_frame_one_call_refused_is_offered_to_the_next() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", BURST_OF_THREE, "--wait"],
    )?;
    t.wait_until(|s| s.contains("STEP 3"))?;

    let mut first = Vec::new();
    let err = t
        .wait_frame_for(
            |s| {
                first.push(first_row(s));
                false
            },
            Duration::from_millis(200),
        )
        .unwrap_err();
    assert!(matches!(err, Error::Timeout { .. }), "{err}");
    assert_eq!(first, ["STEP 1", "STEP 2", "STEP 3"]);

    let mut second = Vec::new();
    let frame = t.wait_frame(|s| {
        second.push(first_row(s));
        s.contains("STEP 2")
    })?;
    assert_eq!(second, ["STEP 1", "STEP 2"]);
    assert_eq!(first_row(&frame), "STEP 2");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A wait with no time at all still looks once, and a look is at every
/// frame there is, the newest included. A predicate that is slow is not cut
/// short by the deadline, which is why `wait_frame` documents that it
/// should be quick.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_wait_of_no_time_finds_a_match_in_the_newest_frame_there_is() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", BURST_OF_THREE, "--wait"],
    )?;
    t.wait_until(|s| s.contains("STEP 3"))?;

    let mut asked = Vec::new();
    let frame = t.wait_frame_for(
        |s| {
            asked.push(first_row(s));
            s.contains("STEP 3")
        },
        Duration::ZERO,
    )?;
    assert_eq!(asked, ["STEP 1", "STEP 2", "STEP 3"]);
    assert_eq!(first_row(&frame), "STEP 3");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The retention bound is real and documented: beyond it, the oldest
/// frames are dropped.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_burst_longer_than_the_retention_bound_drops_its_oldest_frames() -> termlens::Result<()> {
    // 12 frames in one write, against a retention bound of 8.
    let mut burst = String::new();
    for n in 1..=12 {
        burst.push_str(&format!(r"\e[?2026h\e[HFRAME {n:02}\e[?2026l"));
    }
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", &burst, "--wait"],
    )?;

    t.wait_until(|s| s.contains("FRAME 12"))?;
    // The most recent 8 are retained: 05..=12, so 05 is the oldest that
    // can still be observed.
    t.wait_frame(|s| s.contains("FRAME 05"))?;
    // The first four are gone, and the error says how many were seen.
    let err = t
        .wait_frame_for(|s| s.contains("FRAME 01"), Duration::from_millis(600))
        .unwrap_err();
    assert!(
        err.to_string().contains("12 in total"),
        "the frame count belongs in the message: {err}"
    );
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn wait_frame_fails_fast_on_eof() {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", r"\e[?2026hdone\e[?2026l", "--wait"],
    )
    .unwrap();
    t.wait_frame(|s| s.contains("done")).unwrap();
    t.send(Key::Enter).unwrap();

    let start = Instant::now();
    let err = t.wait_frame(|s| s.contains("never painted")).unwrap_err();
    assert!(matches!(err, Error::Eof { .. }), "expected Eof, got: {err}");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "EOF should fail fast"
    );
}

#[test]
fn wait_idle_does_not_resolve_inside_an_open_synchronized_update() {
    // The frame never ends: BSU, content, then the app parks on `--wait`.
    // The pause stands in for a slow spawn, so a 600 ms builder deadline
    // on the first wait fails every time rather than under load.
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &[
            "--sleep",
            "700ms",
            "--raw",
            r"\e[?2026hhalf a frame",
            "--wait",
        ],
    )
    .unwrap();
    t.wait_until(|s| s.contains("half a frame")).unwrap();

    // The short deadline belongs on the wait that must expire and nowhere
    // else: on the builder it also covered the spawn, which a loaded
    // Windows runner stretched past 600 ms (stress run 35852222516).
    let err = t
        .wait_idle_for(Duration::from_millis(100), Duration::from_millis(600))
        .unwrap_err();
    assert!(
        matches!(err, Error::Timeout { .. }),
        "an open synchronized update must not count as idle: {err}"
    );
    // Drop kills the parked child.
}

#[test]
fn an_unmatched_end_publishes_no_frame() {
    // `?2026l` with no Begin must not manufacture a frame out of whatever
    // is on the grid — and must leave the frame count at zero, since that
    // is what gates the diagnosis below.
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", r"\e[2J\e[HNO-BEGIN\e[?2026l", "--wait"],
    )
    .unwrap();
    t.wait_until(|s| s.contains("NO-BEGIN")).unwrap();

    let err = t
        .wait_frame_for(|s| s.contains("NO-BEGIN"), Duration::from_millis(600))
        .unwrap_err();
    assert!(
        err.to_string().contains("never emitted"),
        "a phantom frame would both match and suppress the diagnosis: {err}"
    );
}

/// An application stalled inside a DEC 2026 update, on a read or on a
/// query's reply, did emit one: the timeout names the open update, as
/// `wait_idle`'s does, rather than "never emitted" and advice to use
/// `wait_until` (#837).
#[test]
fn a_wait_frame_timeout_names_an_update_left_open_before_any_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["--raw", r"\e[?2026hhalf a frame", "--wait"],
    )?;
    t.wait_until(|s| s.contains("half a frame"))?;
    let err = t
        .wait_frame_for(|s| s.contains("half"), Duration::from_millis(300))
        .unwrap_err();
    let msg = err.to_string();
    assert!(!msg.contains("never emitted"), "it emitted one: {msg}");
    assert!(
        msg.contains("began a DEC 2026 synchronized update and has not ended it"),
        "the open update is named: {msg}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The same once a frame was returned: the next repaint is open, which is
/// not "has not completed a repaint ... if it does not repaint in response
/// to this input" (#837).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_wait_frame_timeout_names_an_update_left_open_after_a_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw",
            r"\e[?2026h\e[Hone\e[?2026l",
            "--wait",
            "--raw",
            r"\e[?2026h\e[Htwo",
            "--wait",
        ],
    )?;
    t.wait_frame(|s| s.contains("one"))?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("two"))?;
    let err = t
        .wait_frame_for(|s| s.contains("two"), Duration::from_millis(300))
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("began a DEC 2026 synchronized update and has not ended it"),
        "the open update is named: {msg}"
    );
    assert!(!msg.contains("use wait_until"), "{msg}");
    assert!(
        !msg.contains("assert on the screen with wait_until"),
        "{msg}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn a_defensive_mode_reset_keeps_the_never_emitted_diagnosis() {
    // Verbatim from a real crash handler: applications reset terminal modes
    // defensively, and such a string contains `?2026l`. One stray End used
    // to replace the pointed diagnosis with a frame count, which reads as
    // "the app is frame-capable, your predicate is wrong".
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &[
            "--raw",
            r"\e[?2026l\e[?25h\e[?1000l\e[?1002l\e[?1003l\e[?2004l\e[?1049l",
            "--raw",
            r"\e[2J\e[HPLAIN-PAINT",
            "--wait",
        ],
    )
    .unwrap();
    t.wait_until(|s| s.contains("PLAIN-PAINT")).unwrap();

    let err = t
        .wait_frame_for(|s| s.contains("NEVER-DRAWN"), Duration::from_millis(600))
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("never emitted a DEC 2026 synchronized update"),
        "the reset must not look like a repaint: {msg}"
    );
    assert!(
        !msg.contains("complete frames observed"),
        "no frame was drawn, so no count should be claimed: {msg}"
    );
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_begin_end_pair_that_drew_nothing_is_still_a_frame() {
    // Deliberate: `frames_seen` counts repaints, not changes. An
    // application that opens and closes a synchronized update completed a
    // repaint, even if the result is identical — deciding otherwise would
    // mean diffing grids and calling a genuine no-op repaint a non-event.
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(5)),
        &[
            "--raw",
            r"\e[2J\e[HSTATIC",
            "--raw",
            r"\e[?2026h\e[?2026l",
            "--wait",
        ],
    )
    .unwrap();
    t.wait_frame(|s| s.contains("STATIC")).unwrap();
    t.send(Key::Enter).unwrap();
}

/// The headline case: `send(key); wait_frame(OLD_STATE)` used to pass on
/// the retained frame, and the assertion after it read the old screen. A
/// regression in which the key stopped working was invisible.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_superseded_frame_no_longer_satisfies_a_wait() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw",
            r"\e[?2026h\e[2J\e[HSTATE-A\e[?2026l",
            "--wait",
            "--raw",
            r"\e[?2026h\e[2J\e[HSTATE-B\e[?2026l",
            "--wait",
        ],
    )?;

    assert!(t.wait_frame(|s| s.contains("STATE-A"))?.contains("STATE-A"));
    t.send(Key::Enter)?;

    let stale = t.wait_frame_for(|s| s.contains("STATE-A"), Duration::from_millis(700));
    assert!(
        matches!(stale, Err(Error::Timeout { .. })),
        "waiting for the superseded state must fail: {stale:?}"
    );

    // The frame the application actually drew is there for the asking.
    assert!(t.wait_frame(|s| s.contains("STATE-B"))?.contains("STATE-B"));

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn one_frame_cannot_satisfy_two_waits() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["--raw", r"\e[?2026h\e[2J\e[HONLY-FRAME\e[?2026l", "--wait"],
    )?;

    t.wait_frame(|s| s.contains("ONLY-FRAME"))?;
    let again = t.wait_frame_for(|s| s.contains("ONLY-FRAME"), Duration::from_millis(700));
    assert!(
        matches!(again, Err(Error::Timeout { .. })),
        "one repaint must not satisfy two waits: {again:?}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A timeout after a burst longer than the bound says how many frames left
/// the ring unseen: "20 complete frames observed" alone reads as twenty
/// frames the predicate rejected, when only the newest eight were offered
/// to it (#840).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_timeout_after_a_long_burst_says_how_many_frames_were_dropped() -> termlens::Result<()> {
    // 20 frames in one write, against a retention bound of 8.
    let mut burst = String::new();
    for n in 1..=20 {
        burst.push_str(&format!(r"\e[?2026h\e[HFRAME {n:02}\e[?2026l"));
    }
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", &burst, "--wait"],
    )?;
    t.wait_until(|s| s.contains("FRAME 20"))?;
    let err = t
        .wait_frame_for(|s| s.contains("FRAME 03"), Duration::from_millis(600))
        .unwrap_err();
    let first = err
        .to_string()
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    assert!(
        first.contains("20 complete frames observed; 12 of them left the ring"),
        "{err}"
    );
    assert!(first.contains("only the newest 8 are kept"), "{err}");
    // The oldest frame still offered is 13.
    let oldest = t.wait_frame(|s| s.contains("FRAME"))?;
    assert_eq!(oldest.row_text(0).trim_end(), "FRAME 13");
    Ok(())
}

/// Those are the frames no wait was offered. One that timed out was offered
/// frames too, without returning any, and the next counted them as gone
/// "before a wait could see them", from the last frame returned (#953).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_timeout_counts_only_the_frames_no_wait_was_offered() -> termlens::Result<()> {
    /// Once `shown` is up: how many frames a wait that takes none is
    /// offered, and the first line of its error.
    fn offered(t: &mut Terminal, shown: &str) -> termlens::Result<(usize, String)> {
        t.wait_until(|s| s.contains(shown))?;
        let mut frames = std::collections::BTreeSet::new();
        let err = t
            .wait_frame_for(
                |s| {
                    frames.insert(s.row_text(0));
                    false
                },
                Duration::from_millis(200),
            )
            .unwrap_err()
            .to_string();
        // The line ends with where the wait was, after what it counts.
        let line = err.lines().next().unwrap_or_default();
        let line = line.rsplit_once(" (").map_or(line, |(said, _)| said);
        Ok((frames.len(), line.to_owned()))
    }
    let burst = |frames: std::ops::RangeInclusive<u32>| -> String {
        frames
            .map(|n| format!(r"\e[?2026h\e[HFRAME {n:02}\e[?2026l"))
            .collect()
    };
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &[
            "--raw",
            &burst(1..=8),
            "--wait",
            "--raw",
            &burst(9..=16),
            "--wait",
            "--raw",
            &burst(17..=36),
            "--wait",
            "--raw",
            &burst(37..=38),
            "--wait",
            "--raw",
            &burst(39..=58),
            "--wait",
        ],
    )?;

    // Sixteen frames in two bursts, each offered to a wait in time.
    let (frames, line) = offered(&mut t, "FRAME 08")?;
    assert_eq!(frames, 8, "{line}");
    assert!(line.ends_with("(8 complete frames observed)"), "{line}");
    t.send(Key::Enter)?;
    let (frames, line) = offered(&mut t, "FRAME 16")?;
    assert_eq!(frames, 8, "{line}");
    assert!(line.ends_with("(16 complete frames observed)"), "{line}");

    // Twenty in one: twelve of them no wait can be offered, and the next
    // timeout says so again, since what it waits for may have been there.
    t.send(Key::Enter)?;
    for _ in 0..2 {
        let (frames, line) = offered(&mut t, "FRAME 36")?;
        assert_eq!(frames, 8, "{line}");
        assert!(
            line.contains("(36 complete frames observed; 12 of them left the ring"),
            "{line}"
        );
    }

    // A resize puts them behind the cursor, and so does a frame returned.
    t.resize(100, 30)?;
    t.send(Key::Enter)?;
    let (frames, line) = offered(&mut t, "FRAME 38")?;
    assert_eq!(frames, 2, "{line}");
    assert!(
        line.ends_with("(2 complete frames since the resize to 100x30, 38 in total)"),
        "{line}"
    );
    t.send(Key::Enter)?;
    let (frames, line) = offered(&mut t, "FRAME 58")?;
    assert_eq!(frames, 8, "{line}");
    assert!(
        line.contains("58 in total; 12 of them left the ring"),
        "{line}"
    );
    t.wait_frame(|s| s.contains("FRAME 52"))?;
    let (frames, line) = offered(&mut t, "FRAME 58")?;
    assert_eq!(frames, 6, "{line}");
    assert!(
        line.ends_with("(6 complete frames since the last one returned, 58 in total)"),
        "{line}"
    );
    Ok(())
}

/// The burst is observable in emission order, which means out of order it
/// is *not*: a frame already returned is behind the cursor.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_burst_frame_asked_for_out_of_order_is_gone() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", BURST_OF_THREE, "--wait"],
    )?;

    t.wait_until(|s| s.contains("STEP 3"))?;
    t.wait_frame(|s| s.contains("STEP 3"))?;

    let backwards = t.wait_frame_for(|s| s.contains("STEP 1"), Duration::from_millis(700));
    assert!(
        matches!(backwards, Err(Error::Timeout { .. })),
        "STEP 1 was already passed over: {backwards:?}"
    );
    Ok(())
}

/// `wait_frame` returns the instant the predicate saw, which can differ
/// from the live grid by the time the call returns.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn the_returned_frame_is_the_matched_instant_not_the_live_screen() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        // One complete frame, then unbracketed output that lands after
        // the frame was published.
        &[
            "--raw",
            r"\e[?2026h\e[2J\e[HFRAMED\e[?2026l",
            "\r\nLIVE",
            "--wait",
        ],
    )?;

    let frame = t.wait_frame(|s| s.contains("FRAMED"))?;
    t.wait_until(|s| s.contains("LIVE"))?;

    assert!(
        !frame.contains("LIVE"),
        "the returned frame must be the instant the update ended:\n{frame}"
    );
    assert!(
        t.screen().contains("LIVE"),
        "the live screen has moved on:\n{}",
        t.screen()
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A frame drawn at the old size is not the repaint that answers a
/// resize, which is what makes the advice in `resize`'s stale-frame trap
/// hold for `wait_frame`.
#[test]
fn a_resize_stops_offering_frames_drawn_at_the_old_size() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(80, 24)
            .timeout(Duration::from_secs(30)),
        // Paints one frame, then ignores SIGWINCH and never repaints.
        &[
            "--raw",
            r"\e[?2026h\e[2J\e[HBEFORE-RESIZE\e[?2026l",
            "--wait",
        ],
    )?;

    // Deliberately not consumed: this proves the resize moves the cursor,
    // not that an earlier wait did. The repaint count is part of the
    // predicate because the text lands on the grid before its closing
    // marker is read: a frame published *after* the resize would be
    // post-resize, and the wait below would then match it for the wrong
    // reason (#502).
    t.wait_until(|s| s.repaints() == 1 && s.contains("BEFORE-RESIZE"))?;
    t.resize(40, 10)?;

    let stale = t.wait_frame_for(|s| s.contains("BEFORE-RESIZE"), Duration::from_millis(700));
    assert!(
        matches!(stale, Err(Error::Timeout { .. })),
        "a pre-resize frame must not answer a post-resize wait: {stale:?}"
    );
    Ok(())
}

/// A `wait_frame` timeout names what the application has not repainted
/// since, and after a resize that is the resize. The cursor a resize moves
/// was reported as "the frame this terminal last returned", with advice
/// about "this input", when no frame had been returned and nothing typed:
/// the reader went looking for a call that never happened, where the
/// diagnosis is an application that ignored SIGWINCH (#705). Once a frame
/// is returned again, the message is about that frame again.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_wait_frame_timeout_after_a_resize_names_the_resize() -> termlens::Result<()> {
    // Each wait below must expire, so each names its own short deadline.
    const EXPIRES: Duration = Duration::from_millis(300);
    let mut t = emit(
        Terminal::builder()
            .size(40, 6)
            .timeout(Duration::from_secs(30)),
        // Two frames, each drawn once and held: SIGWINCH is ignored, so
        // nothing repaints in answer to the resize.
        &[
            "--raw",
            r"\e[?2026h\e[2J\e[HFRAME ONE\e[?2026l",
            "--wait",
            "--raw",
            r"\e[?2026h\e[2J\e[HFRAME TWO\e[?2026l",
            "--wait",
        ],
    )?;
    let timeout = |t: &mut Terminal, needle: &'static str| -> String {
        match t.wait_frame_for(|s| s.contains(needle), EXPIRES) {
            Err(err @ Error::Timeout { .. }) => err.to_string(),
            other => panic!("nothing can match {needle:?}, so the wait expires: {other:?}"),
        }
    };

    // Seen on the grid, not returned by `wait_frame`: the resize is the
    // only thing that moves the cursor here.
    t.wait_until(|s| s.repaints() == 1 && s.contains("FRAME ONE"))?;
    t.resize(30, 6)?;
    let msg = timeout(&mut t, "FRAME ONE");
    assert!(
        msg.contains("has not completed a repaint since the resize to 30x6")
            && msg.contains("1 complete frame in total"),
        "the resize is what the application has not repainted since: {msg}"
    );
    assert!(
        msg.contains("press a key and wait for its effect before you resize"),
        "the resize may have come too early (#1014): {msg}"
    );
    assert!(
        !msg.contains("last returned") && !msg.contains("this input"),
        "no frame was returned and nothing was typed: {msg}"
    );

    // A repaint after the resize that the predicate does not match is
    // counted from the resize too.
    t.send(Key::Enter)?;
    t.wait_until(|s| s.repaints() == 2 && s.contains("FRAME TWO"))?;
    let msg = timeout(&mut t, "never painted");
    assert!(
        msg.contains("1 complete frame since the resize to 30x6, 2 in total"),
        "{msg}"
    );

    // Returned now, so the cursor is at a frame this terminal handed out.
    t.wait_frame(|s| s.contains("FRAME TWO"))?;
    let msg = timeout(&mut t, "never painted");
    assert!(
        msg.contains("since the frame this terminal last returned")
            && msg.contains("2 complete frames in total")
            && !msg.contains("resize"),
        "{msg}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The counterpart of the case above, and the one the suite missed because
/// every resize test changed a dimension: a resize to the size the terminal
/// already has sends no `SIGWINCH` — the kernel raises it only on an actual
/// change — so the application never hears about it and never repaints.
/// Moving the cursor anyway hid the frame the application last drew from
/// `wait_frame` for good and ran the wait this crate recommends out to its
/// whole deadline (#397).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_resize_to_the_current_size_leaves_the_last_frame_observable() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(60, 12)
            .timeout(Duration::from_secs(10)),
        // One frame, then park: a no-op resize has no signal for the
        // application to react to, so this stays the only frame it draws.
        &["--raw", r"\e[?2026h\e[2J\e[HSAME-SIZE\e[?2026l", "--wait"],
    )?;

    // `wait_until` on the repaint count rather than `wait_frame`: the frame
    // must be published *and unconsumed* when the resize happens, or a cursor
    // advance would have nothing to hide and this would pass for the wrong
    // reason. The count is the same fact `wait_frame` gates on, where the
    // text alone can be on the grid before its closing marker is read.
    t.wait_until(|s| s.repaints() == 1 && s.contains("SAME-SIZE"))?;

    let start = Instant::now();
    t.resize(60, 12)?;
    let frame = t.wait_frame(|s| s.contains("SAME-SIZE"))?;
    assert_eq!(frame.size(), (60, 12), "{frame}");
    // Generous, deliberately not a second deadline: the frame is already
    // drawn and unconsumed, so a wait for it has nothing to wait for.
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "a no-op resize must not put the last frame behind the cursor: {:?}",
        start.elapsed()
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The repaint that answers a resize is offered to `wait_frame`, however fast
/// the application is, and it is drawn into the resized grid. The frame
/// cursor used to be taken *after* the SIGWINCH went out, so an acknowledging
/// repaint that completed in that gap was counted as a pre-resize frame and
/// never offered — found by the stress workflow at 16 threads, once in 25
/// runs. The grid is now resized and the cursor taken before the signal,
/// under one lock, so there is no gap for a frame to fall into.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn the_repaint_answering_a_resize_is_offered_to_wait_frame() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;
    for (cols, rows) in [(60u16, 12u16), (40, 8), (100, 30)] {
        t.resize(cols, rows)?;
        let frame = t.wait_frame(|s| s.contains(&format!("last: resize:{cols}x{rows}")))?;
        // Drawn into the resized grid, not clipped out of the old one.
        assert_eq!(frame.size(), (cols, rows), "{frame}");
    }
    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// An update open when the resize lands was begun at the old size: the
/// application finishes that frame before it handles `SIGWINCH`, as one
/// with a spinner or a clock does, so its frame is not offered as the
/// repaint answering the resize (#836).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_resize_inside_an_update_does_not_offer_that_update() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(80, 24)
            .timeout(Duration::from_secs(10)),
        // Opens an update at 80x24 and waits for a line; then closes it, and
        // repaints at the size the terminal has by then.
        &[
            "--raw-mode",
            "--raw",
            r"\e[?2026h\e[H\e[2Jlayout ",
            "--winsize",
            "--wait",
            "--raw",
            r"\e[?2026l",
            "--sleep",
            "200ms",
            "--raw",
            r"\e[?2026h\e[H\e[2Jlayout ",
            "--winsize",
            "--raw",
            r"\e[?2026l",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("layout 80x24"))?; // inside the update
    t.resize(100, 30)?;
    t.send(Key::Enter)?;
    let frame = t.wait_frame(|s| s.contains("layout"))?;
    assert!(
        frame.row_text(0).starts_with("layout 100x30"),
        "the update begun before the resize is not offered:\n{frame}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The update open at the resize may never end: a hard reset (RIS) closes
/// it without a frame. The next frame was begun after the resize, so it is
/// the one offered, not skipped in the old update's place (#836).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_resize_inside_an_update_a_reset_abandons_offers_the_next_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(80, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?2026h\e[H\e[2Jstale ",
            "--winsize",
            "--wait",
            // RIS ends the open update with no frame.
            "--raw",
            r"\ec",
            "--sleep",
            "200ms",
            "--raw",
            r"\e[?2026h\e[H\e[2Jlayout ",
            "--winsize",
            "--raw",
            r"\e[?2026l",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("stale 80x24"))?;
    t.resize(100, 30)?;
    t.send(Key::Enter)?;
    let frame = t.wait_frame_for(|s| s.contains("layout"), Duration::from_secs(3))?;
    assert!(frame.row_text(0).starts_with("layout 100x30"), "{frame}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The same, with the reset and the whole next update in one write, so in
/// one read: the reset closes the old update, and the new one begins and
/// ends before the reader looks again. The frame that ends is the new
/// update's, begun after the resize, so it is offered; it was taken for
/// the old one's and skipped.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_reset_and_the_next_update_in_one_read_offer_that_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(80, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?2026h\e[H\e[2Jstale",
            "--wait",
            "--raw",
            r"\ec\e[?2026h\e[H\e[2Jlayout new\e[?2026l",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("stale"))?;
    t.resize(100, 30)?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("layout new"))?;
    let frame = t.wait_frame_for(|s| s.contains("layout new"), Duration::from_secs(3))?;
    assert_eq!(frame.size(), (100, 30), "{frame}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// An update still open at the timeout, begun before the resize, is named
/// as that: its frame will not be offered (#836).
#[test]
fn a_timeout_names_the_update_open_across_a_resize() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(80, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw",
            r"\e[?2026h\e[Hone\e[?2026l",
            "--raw",
            r"\e[?2026h\e[Htwo",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.repaints() == 1 && s.contains("two"))?;
    t.resize(100, 30)?;
    let msg = t
        .wait_frame_for(|s| s.contains("two"), Duration::from_millis(300))
        .unwrap_err()
        .to_string();
    assert!(
        msg.contains("began before the resize to 100x30 has not ended"),
        "{msg}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// `screen()` is the live grid even for an application that brackets
/// every repaint — the tear is real, documented, and wanted for
/// diagnosis. `wait_frame`'s return value is the frame-consistent read.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_snapshot_can_be_mid_frame_for_a_synchronized_application() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(80, 24)
            .timeout(Duration::from_secs(10)),
        &[
            // Frame OPEN, one of two rows painted.
            "--raw",
            r"\e[?2026h\e[2J\e[HROW-ONE",
            "--wait",
            // Second row, then the frame closes.
            "--raw",
            r"\e[2;1HROW-TWO\e[?2026l",
            "--wait",
        ],
    )?;

    t.wait_until(|s| s.contains("ROW-ONE"))?;
    let torn = t.screen();
    assert!(torn.contains("ROW-ONE"), "row 0 is painted:\n{torn}");
    assert!(
        torn.row_text(1).trim_end().is_empty(),
        "the frame is not finished, and screen() says so:\n{torn}"
    );

    t.send(Key::Enter)?;
    // The frame-consistent read has both rows, by construction.
    let frame = t.wait_frame(|s| s.contains("ROW-TWO"))?;
    assert!(
        frame.contains("ROW-ONE") && frame.contains("ROW-TWO"),
        "{frame}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A terminal that is silent *because* it is stuck mid-repaint used to
/// time out "waiting for 100ms of output silence", which reads as
/// nonsense next to a quiet terminal.
#[test]
fn a_wait_idle_timeout_names_an_unfinished_frame() {
    let mut t = emit(
        Terminal::builder().timeout(Duration::from_secs(30)),
        &["--raw", r"\e[?2026hhalf a frame", "--wait"],
    )
    .unwrap();
    t.wait_until(|s| s.contains("half a frame")).unwrap();

    let err = t
        .wait_idle_for(Duration::from_millis(100), Duration::from_millis(600))
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("unfinished DEC 2026 synchronized update"),
        "the real state must be named: {msg}"
    );
    assert!(
        msg.contains("half-painted frame"),
        "and what the embedded screen is: {msg}"
    );
}

/// A repaint that got slower, or bigger, is the most common TUI regression
/// and no content predicate sees either. form-echo's F2 draw sleeps 150ms
/// *inside* one synchronized update, so it is the outlier the series has to
/// show.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn the_timing_series_shows_a_deliberately_slow_repaint() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    // A few ordinary repaints first, to have something to be an outlier
    // against.
    for c in ['a', 'b', 'c'] {
        t.send(Key::Char(c))?;
        t.wait_frame(|s| s.contains(&format!("input: {}", "abc".split(c).next().unwrap_or(""))))?;
    }
    let quick = t.frame_timings();
    assert!(quick.len() >= 4, "one per repaint so far: {}", quick.len());
    let slowest_quick = quick.iter().map(|f| f.duration()).max().unwrap();

    t.send(Key::F(2))?;
    let torn = t.wait_frame(|s| s.contains("torn: left") && s.contains("right"))?;
    assert!(torn.contains("torn: left right"), "{torn}");

    let all = t.frame_timings();
    let slow = all.last().expect("the torn frame");
    assert_eq!(
        slow.index(),
        torn.repaints(),
        "the series and the frame count agree on which repaint this was"
    );
    // A tolerance, not a floor at exactly 150ms — and the reason is a real
    // property of the measurement rather than slack for its own sake. Both
    // ends are stamped when *we* consume the marker byte, so if the opening
    // bytes reach the reader a fraction late while the End still arrives
    // 150ms after the application's flush, the span measures marginally
    // *under* the sleep. Stress caught it at 149.72ms — 276µs short.
    assert!(
        slow.duration() >= Duration::from_millis(140),
        "the deliberate 150ms sleep must be inside the span: {:?}",
        slow.duration()
    );
    // Deliberately *not* "the slow frame is 5x the quick ones". Under a
    // loaded runner an ordinary repaint can take tens of milliseconds, so a
    // ratio is a claim about the machine rather than about the measurement.
    // The 150ms floor above is the property that holds regardless, and it is
    // the one the fixture actually creates.
    assert!(
        slow.duration() > slowest_quick,
        "the slowed repaint must still be the slowest: {:?} vs {slowest_quick:?}",
        slow.duration()
    );

    // The size half of the same question: every repaint drew something, and
    // the count is per character.
    assert!(
        all.iter().all(|f| f.printable_chars() > 0),
        "each repaint drew something: {:?}",
        all.iter()
            .map(FrameTiming::printable_chars)
            .collect::<Vec<_>>()
    );
    // "torn: left" + " right" = 16 printable characters, and nothing else in
    // that update is printable.
    assert_eq!(slow.printable_chars(), 16, "{slow:?}");

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Timings are per frame even when a burst arrives in one read — the markers
/// are stamped at the byte that carried them, not when the read landed.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_burst_in_one_read_is_timed_per_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(40, 6)
            .timeout(Duration::from_secs(10)),
        &[
            "READY",
            "--wait",
            // Three frames in a single write, so they arrive as one read.
            "--raw",
            r"\e[?2026hone\e[?2026l\e[?2026htwotwo\e[?2026l\e[?2026hthree!\e[?2026l",
            " DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    assert!(t.frame_timings().is_empty(), "nothing has repainted yet");

    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;

    let timings = t.frame_timings();
    assert_eq!(timings.len(), 3, "three frames, three timings: {timings:?}");
    assert_eq!(
        timings.iter().map(FrameTiming::index).collect::<Vec<_>>(),
        vec![1, 2, 3],
        "numbered in emission order"
    );
    // Each frame is credited with what *it* drew, not the whole read.
    assert_eq!(
        timings
            .iter()
            .map(FrameTiming::printable_chars)
            .collect::<Vec<_>>(),
        vec![3, 6, 6],
        "one/twotwo/three! — per frame, not per read"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A Begin inside an open update is no new frame (#838): the span runs from
/// the first Begin to the End and counts everything drawn between, as kitty
/// takes the second Begin for a no-op. Before, the second Begin restarted
/// both, and this measured microseconds and two characters.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_second_begin_inside_an_open_update_does_not_restart_the_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder()
            .size(40, 6)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw",
            r"\e[?2026hAAAAAAAAAA",
            "--sleep",
            "300ms",
            "--raw",
            r"\e[?2026hBB\e[?2026l",
            "--wait",
        ],
    )?;
    t.wait_frame(|s| s.contains("AAAAAAAAAABB"))?;
    let timings = t.frame_timings();
    assert_eq!(timings.len(), 1, "one update, one frame: {timings:?}");
    // A tolerance under the sleep, as in the slow-repaint test above: both
    // ends are stamped where the reader consumed them.
    assert!(
        timings[0].duration() >= Duration::from_millis(280),
        "the sleep is inside the span: {:?}",
        timings[0]
    );
    assert_eq!(timings[0].printable_chars(), 12, "{:?}", timings[0]);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
