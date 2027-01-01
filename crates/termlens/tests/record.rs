//! `Terminal::record`: every complete frame, in order, with timestamps;
//! bounded, honest about drops, refusing an application without
//! synchronized updates, and exportable as asciicast v2 (#254).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use termlens::{Key, Recorder, Screen, Terminal};

mod common;

/// Three frames in one write once released, so the recording has an
/// ordered sequence to be about.
const BURST: &str =
    r"\e[?2026h\e[HSTEP 1\e[?2026l\e[?2026h\e[HSTEP 2\e[?2026l\e[?2026h\e[HSTEP 3\e[?2026l";

fn emit(builder: termlens::TerminalBuilder, steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(builder.size(40, 6).timeout(Duration::from_secs(10)), steps)
}

/// Unix seconds now.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_secs()
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn a_recording_holds_every_frame_in_order_with_its_time() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder(),
        &["READY", "--wait", "--raw", BURST, " DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let rec = t.record();
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    let frames = rec.stop()?;
    assert_eq!(frames.len(), 3, "three complete frames, none skipped");
    assert_eq!(frames.dropped(), 0);
    let steps: Vec<String> = frames
        .frames()
        .iter()
        .map(|(_, s)| s.row_text(0).trim_end().to_owned())
        .collect();
    assert_eq!(steps, ["STEP 1", "STEP 2", "STEP 3"], "in the order drawn");
    let times: Vec<Duration> = frames.frames().iter().map(|(at, _)| *at).collect();
    assert!(
        times.windows(2).all(|w| w[0] <= w[1]),
        "timestamps never run backwards: {times:?}"
    );
    // Frames before `record()` was called are not in it.
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn the_budget_drops_the_oldest_frames_and_says_so() -> termlens::Result<()> {
    // Two 40x6 frames fit; the third pushes the first out.
    let mut t = emit(
        Terminal::builder().record_budget(40 * 6 * 2),
        &["READY", "--wait", "--raw", BURST, " DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let rec = t.record();
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    let frames = rec.stop()?;
    assert_eq!(frames.len(), 2);
    assert_eq!(frames.dropped(), 1, "the drop is reported, not silent");
    assert!(
        frames.frames()[0].1.contains("STEP 2"),
        "the oldest went first"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The steps of a test, recorded as the documentation of `record` has it: the
/// file is there however they end, and they end for the caller as they would
/// have without it.
fn recorded(
    t: &mut Terminal,
    file: &std::path::Path,
    steps: impl Fn(&mut Terminal) -> termlens::Result<()>,
) -> termlens::Result<()> {
    use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

    let recorder = t.record();
    let outcome = catch_unwind(AssertUnwindSafe(|| steps(t)));
    if let Ok(frames) = recorder.stop() {
        frames.write_asciicast(file)?;
    }
    outcome.unwrap_or_else(|panic| resume_unwind(panic))
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn a_test_that_fails_leaves_its_recording() -> termlens::Result<()> {
    let file = |name: &str| {
        let file = std::env::temp_dir().join(format!("termlens-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        file
    };
    let steps = ["READY", "--wait", "--raw", BURST, " DONE", "--wait"];
    let burst = |t: &mut Terminal| {
        t.wait_until(|s| s.contains("READY"))?;
        t.send(Key::Enter)?;
        t.wait_until(|s| s.contains("DONE"))
    };

    // A wait that runs out.
    let cast = file("waited.cast");
    let mut t = emit(Terminal::builder(), &steps)?;
    let failed = recorded(&mut t, &cast, |t| {
        burst(t)?;
        t.wait_frame_for(|s| s.contains("STEP 4"), Duration::from_millis(50))?;
        Ok(())
    });
    let failed = failed.unwrap_err().to_string();
    assert!(failed.starts_with("timed out after"), "{failed}");
    assert!(std::fs::read_to_string(&cast)?.contains("STEP 3"));
    std::fs::remove_file(&cast)?;

    // An assertion that fails.
    let cast = file("asserted.cast");
    let mut t = emit(Terminal::builder(), &steps)?;
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        recorded(&mut t, &cast, |t| {
            assert!(burst(t)?.contains("STEP 4"), "the test's own words");
            Ok(())
        })
    }));
    let failed = failed.expect_err("the assertion is not lost");
    assert_eq!(failed.downcast_ref(), Some(&"the test's own words"));
    assert!(std::fs::read_to_string(&cast)?.contains("STEP 3"));
    std::fs::remove_file(&cast)?;

    // A program that ended before its first frame: there is nothing to record,
    // and the error is still the one that says why.
    let cast = file("ended.cast");
    let mut t = emit(Terminal::builder(), &["no config.toml", "--exit", "3"])?;
    let failed = recorded(&mut t, &cast, |t| t.wait_frame(|_| true).map(drop));
    let failed = failed.unwrap_err().to_string();
    assert!(
        failed.contains("exit code 3") && failed.contains("no config.toml"),
        "{failed}"
    );
    assert!(!cast.exists());
    Ok(())
}

#[test]
fn an_application_without_synchronized_updates_is_refused() -> termlens::Result<()> {
    let mut t = emit(Terminal::builder(), &["plain text\nDONE", "--wait"])?;
    let rec = t.record();
    t.wait_until(|s| s.contains("DONE"))?;
    let err = rec.stop().expect_err("nothing bracketed, nothing recorded");
    assert!(matches!(err, termlens::Error::Input { .. }), "{err}");
    assert!(
        err.to_string()
            .contains("never emitted a DEC 2026 synchronized update"),
        "the diagnosis wait_frame gives: {err}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A wait, given the predicate to run.
type Wait = fn(&mut Terminal, &mut dyn FnMut(&Screen) -> bool) -> termlens::Result<Screen>;

/// End a recording in the predicate of `wait`, by a `stop` and by a drop.
///
/// A wait runs its predicate with the terminal's state held, and a recorder
/// took the same lock to leave it: the wait waited for itself, and never
/// looked at its deadline again (#914). So each is run on a thread of its
/// own, and given a limit that is not the wait's.
fn end_a_recording_in_the_predicate_of(wait: Wait) -> termlens::Result<()> {
    const LIMIT: Duration = Duration::from_secs(30);
    let steps = [
        "READY",
        "--wait",
        "--loop",
        "--raw",
        r"\e[?2026h\e[Hdone \e[?2026l",
        "--sleep",
        "20ms",
    ];
    let mut never = Vec::new();
    for how in ["stop", "drop"] {
        let mut t = emit(Terminal::builder(), &steps)?;
        t.wait_until(|s| s.contains("READY"))?;
        let mut recorder = Some(t.record());
        t.send(Key::Enter)?;
        let (over, ended) = mpsc::channel();
        thread::spawn(move || {
            let mut recording = None;
            let waited = wait(&mut t, &mut |s| {
                let drawn = s.repaints() > 0;
                if drawn {
                    let ended = recorder.take();
                    if how == "stop" {
                        recording = ended.map(Recorder::stop);
                    }
                }
                drawn
            });
            // The terminal too, which is then dropped on the test's thread.
            let _ = over.send((waited, recording, t));
        });
        let Ok((waited, recording, _t)) = ended.recv_timeout(LIMIT) else {
            never.push(how);
            continue;
        };
        waited?;
        assert_eq!(recording.is_some(), how == "stop");
        if let Some(recording) = recording.transpose()? {
            let (_, last) = recording.frames().last().expect("the frame that matched");
            assert!(last.contains("done"), "{last}");
        }
    }
    assert!(
        never.is_empty(),
        "the wait never returned after: {never:?} in its predicate"
    );
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn a_recording_can_end_in_the_predicate_of_wait_until() -> termlens::Result<()> {
    end_a_recording_in_the_predicate_of(|t, predicate| t.wait_until(predicate))
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn a_recording_can_end_in_the_predicate_of_wait_frame() -> termlens::Result<()> {
    end_a_recording_in_the_predicate_of(|t, predicate| t.wait_frame(predicate))
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn a_recording_can_end_in_the_predicate_of_resize_and_wait() -> termlens::Result<()> {
    end_a_recording_in_the_predicate_of(|t, predicate| t.resize_and_wait(50, 8, predicate))
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn the_asciicast_is_a_v2_header_and_one_full_repaint_per_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder(),
        &["READY", "--wait", "--raw", BURST, " DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let rec = t.record();
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    let frames = rec.stop()?;

    let cast = frames.to_asciicast();
    let mut lines = cast.lines();
    let header = lines.next().expect("a header line");
    assert!(
        header.starts_with("{\"version\": 2, \"width\": 40, \"height\": 6"),
        "{header}"
    );
    let events: Vec<&str> = lines.collect();
    assert_eq!(events.len(), 3, "one event per frame:\n{cast}");
    for (event, step) in events.iter().zip(["STEP 1", "STEP 2", "STEP 3"]) {
        assert!(event.starts_with('[') && event.ends_with(']'), "{event}");
        assert!(
            event.contains(", \"o\", \"\\u001b[H\\u001b[2J"),
            "a full repaint: {event}"
        );
        assert!(event.contains(step), "{event}");
    }

    let path = std::env::temp_dir().join(format!("termlens-record-{}.cast", std::process::id()));
    frames.write_asciicast(&path)?;
    let written = std::fs::read_to_string(&path)?;
    let _ = std::fs::remove_file(&path);
    // The same document, to the byte. While the header's timestamp was the
    // export time, a second boundary falling between the two exports made
    // them differ, which failed this comparison on a CI runner (#555); it is
    // the recording's start now, so the comparison is exact (#850).
    assert_eq!(written, cast);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn the_asciicast_emits_a_resize_before_the_first_frame_at_new_geometry() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder(),
        &[
            "READY",
            "--wait",
            "--raw",
            r"\e[?2026hFIRST\e[?2026l",
            "--wait",
            "--raw",
            r"\e[?2026hSECOND\e[?2026l",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let recorder = t.record();
    t.send(Key::Enter)?;
    t.wait_frame(|s| s.contains("FIRST"))?;
    t.resize(60, 8)?;
    t.send(Key::Enter)?;
    t.wait_frame(|s| s.contains("SECOND"))?;
    let recording = recorder.stop()?;

    assert_eq!(
        recording
            .frames()
            .iter()
            .map(|(_, frame)| frame.size())
            .collect::<Vec<_>>(),
        [(40, 6), (60, 8)]
    );
    let events: Vec<serde_json::Value> = recording
        .to_asciicast()
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).expect("an asciicast event"))
        .collect();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0][1], "o");
    assert_eq!(events[1][1], "r");
    assert_eq!(events[1][2], "60x8");
    assert_eq!(events[2][1], "o");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The exported event must *redraw* the frame it came from — every row, the
/// bottom one included (#295). `to_ansi` ends every row with a newline, and
/// the one after the last row scrolled the whole picture up by one when the
/// recording was replayed, so a player showed a screen the test never saw.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn the_asciicast_replays_every_row_of_every_frame() -> termlens::Result<()> {
    // 8x3, and the bottom row is filled edge to edge: a frame whose last row
    // is full is the one a stray linefeed damages most.
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(8, 3)
            .timeout(Duration::from_secs(10)),
        &[
            "READY",
            "--wait",
            "--raw",
            r"\e[?2026h\e[H\e[2JTOP\e[2;1HMIDDLE\e[3;1HBOTTOMXX\e[?2026l",
            "--wait",
            "--raw",
            r"\e[?2026h\e[H\e[2JSECOND\e[3;1HFILLEDUP\e[?2026l",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let recorder = t.record();
    t.send(Key::Enter)?;
    t.wait_frame(|s| s.contains("BOTTOMXX"))?;
    t.send(Key::Enter)?;
    t.wait_frame(|s| s.contains("FILLEDUP"))?;
    let recording = recorder.stop()?;
    assert_eq!(recording.len(), 2, "two frames were bracketed");

    let cast = recording.to_asciicast();
    let events: Vec<&str> = cast.lines().skip(1).collect();
    assert_eq!(events.len(), recording.len(), "one event per frame");
    for (event, (_, frame)) in events.iter().zip(recording.frames()) {
        let parsed: serde_json::Value = serde_json::from_str(event).expect("an asciicast event");
        let data = parsed[2].as_str().expect("the output payload");
        // Replay it into a terminal of the recorded size, exactly as a
        // player would, and hold the result against the frame it came from.
        let (cols, rows) = frame.size();
        let nz = |n: u16| std::num::NonZeroU16::new(n).expect("a recorded size is never zero");
        let mut replay = vt100::Parser::new(nz(rows), nz(cols), 0);
        replay.process(data.as_bytes());
        let played: Vec<String> = replay
            .screen()
            .rows(0, cols)
            .map(|row| row.trim_end().to_owned())
            .collect();
        let recorded: Vec<String> = (0..rows)
            .map(|row| frame.row_text(row).trim_end().to_owned())
            .collect();
        assert_eq!(played, recorded, "the event must redraw its frame");
    }
    Ok(())
}

/// `duration()` is the span a recording covers, and the arithmetic every
/// caller was writing by hand over `frames().last()` (#307).
#[test]
fn a_recording_spans_up_to_its_last_frame() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder(),
        &["READY", "--wait", "--raw", BURST, " DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let rec = t.record();
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    let frames = rec.stop()?;

    let last = frames.frames().last().expect("three frames").0;
    assert_eq!(frames.duration(), last, "the span ends at the last frame");
    assert!(
        frames
            .frames()
            .iter()
            .all(|(at, _)| *at <= frames.duration()),
        "no frame lands after the span ends: {:?}",
        frames
            .frames()
            .iter()
            .map(|(at, _)| *at)
            .collect::<Vec<_>>()
    );

    // A recorder that starts after the last repaint has nothing to span.
    // The refusal in `stop` is about the *application* never bracketing an
    // update, not about this recorder having missed them all, so this is a
    // recording with no frames rather than an error.
    let empty = t.record().stop()?;
    assert!(empty.is_empty());
    assert_eq!(empty.duration(), Duration::ZERO, "no frames, no span");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The asciicast header carries the optional keys a player shows: when the
/// recording was taken and what was recorded (#309). Without them a file
/// attached to a bug report answers neither question.
/// An application stalled inside its first DEC 2026 update did emit one:
/// `stop` names the open update rather than "never emitted" (#837).
#[test]
fn stop_names_an_update_left_open() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder(),
        &["--raw", r"\e[?2026hhalf a frame", "--wait"],
    )?;
    t.wait_until(|s| s.contains("half a frame"))?;
    let rec = t.record();
    let err = rec.stop().expect_err("no frame has completed");
    assert!(matches!(err, termlens::Error::Input { .. }), "{err}");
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

/// What `stop` says of a recording without a frame is what the application
/// has done by then, not what it had when the recording began: an update
/// begun since is named too, and once it has ended there is a frame.
#[test]
fn stop_names_an_update_begun_since_the_recording() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder(),
        &[
            "READY",
            "--wait",
            "--raw",
            r"\e[?2026hhalf a frame",
            "--wait",
            "--raw",
            r"\e[?2026l DONE",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let [before, during, after] = [t.record(), t.record(), t.record()];
    let why = |recorder: Recorder| match recorder.stop() {
        Err(termlens::Error::Input { message: why, .. }) => why,
        other => panic!("no frame has completed: {other:?}"),
    };
    assert!(why(before).contains("never emitted a DEC 2026"));
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("half a frame"))?;
    let said = why(during);
    assert!(
        said.contains("began a DEC 2026 synchronized update and has not ended it"),
        "{said}"
    );
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(after.stop()?.len(), 1);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn the_asciicast_header_dates_and_names_the_recording() -> termlens::Result<()> {
    let mut t = emit(
        Terminal::builder(),
        &["READY", "--wait", "--raw", BURST, " DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let before = unix_now();
    let rec = t.record();
    let after = unix_now();
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    let frames = rec.stop()?;
    // Into the next second before exporting, so an export-time timestamp
    // cannot pass for the recording's start.
    while unix_now() <= after {
        std::thread::sleep(Duration::from_millis(50));
    }

    let cast = frames.to_asciicast();
    let header = cast.lines().next().expect("a header line");
    let parsed: serde_json::Value =
        serde_json::from_str(header).expect("the header is still one line of valid JSON");

    // The v2 spec's "beginning of the recording session": the second
    // `record()` was called in, not the export (#850).
    let timestamp = parsed["timestamp"].as_u64().expect("unix seconds");
    assert!(
        (before..=after).contains(&timestamp),
        "dated when recording began: {timestamp} outside {before}..={after}"
    );

    // The title is the command, which here carries the fixture's own
    // backslash escapes — so it also proves the key is JSON-escaped rather
    // than pasted in.
    let title = parsed["title"].as_str().expect("a title");
    assert!(title.contains("emit"), "the command recorded: {title}");
    assert!(title.contains(BURST), "its arguments too: {title}");

    let duration = parsed["duration"].as_f64().expect("a duration");
    assert!(
        (duration - frames.duration().as_secs_f64()).abs() < 1e-6,
        "the header's duration is the recording's: {duration}"
    );

    // The keys the header always had are unchanged.
    assert_eq!(parsed["version"], 2);
    assert_eq!(parsed["width"], 40);
    assert_eq!(parsed["height"], 6);
    assert_eq!(parsed["env"]["TERM"], "xterm-256color");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The header describes the terminal that was recorded: the `TERM` the
/// child was given, and for a recording with no frame the terminal's own
/// size rather than 80x24 (#850).
#[test]
fn the_asciicast_header_describes_the_recorded_terminal() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(30, 4)
            .env("TERM", "vt100")
            .timeout(Duration::from_secs(10)),
        &["READY", "--wait", "--raw", BURST, " DONE", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let rec = t.record();
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("DONE"))?;
    let header = |recording: &termlens::Recording| -> serde_json::Value {
        let cast = recording.to_asciicast();
        let line = cast.lines().next().expect("a header line");
        serde_json::from_str(line).expect("one line of valid JSON")
    };
    let full = header(&rec.stop()?);
    assert_eq!(full["env"]["TERM"], "vt100", "{full}");
    assert_eq!(
        (full["width"].clone(), full["height"].clone()),
        (30.into(), 4.into())
    );

    // The application has drawn frames, but none since this `record()`.
    let empty = t.record().stop()?;
    assert!(empty.is_empty());
    let empty = header(&empty);
    assert_eq!(
        (empty["width"].clone(), empty["height"].clone()),
        (30.into(), 4.into()),
        "the terminal's size, not 80x24: {empty}"
    );
    assert_eq!(empty["env"]["TERM"], "vt100", "{empty}");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A recorded frame holds the terminal's graphics log as it stood, and with
/// it every image's data, so a running recorder kept every image the
/// application sent while the terminal kept only `capture_graphics` of
/// them (#855). The recording is bounded by the same budget, counting each
/// image once however many frames share it, and drops its oldest frames,
/// reported, to stay within it.
///
/// Small by design, as a test of a bound must be: twenty 1 KiB images
/// against a 4 KiB budget, 20 KiB held at worst.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads, and closes a DEC 2026 bracket before the content it wrapped (#149)"
)]
fn a_recording_keeps_no_more_image_data_than_capture_graphics() -> termlens::Result<()> {
    const BUDGET: usize = 4096;
    const FRAMES: usize = 20;
    let image = "A".repeat(1024);
    // Each repaint a DEC 2026 update carrying one quiet kitty transmission.
    let repaints: Vec<String> = (1..=FRAMES)
        .map(|k| format!(r"\e[?2026h\e[1;1Hframe {k}\e_Ga=t,f=100,q=2,i={k};{image}\e\\\e[?2026l"))
        .collect();
    let mut steps = vec!["--wait"];
    for repaint in &repaints {
        steps.extend(["--raw", repaint]);
    }
    steps.extend([" END", "--wait"]);
    let mut t = emit(Terminal::builder().capture_graphics(BUDGET), &steps)?;
    let rec = t.record();
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("END"))?;
    let recording = rec.stop()?;

    let held_by_terminal: usize = t
        .screen()
        .graphics()
        .payloads()
        .iter()
        .filter_map(|p| p.data())
        .map(<[u8]>::len)
        .sum();
    assert!(
        held_by_terminal > 0 && held_by_terminal <= BUDGET,
        "the terminal keeps images within its budget: {held_by_terminal}"
    );

    // Distinct payloads, by the address of their data, as the frames share
    // them through `Arc`s.
    let mut held = std::collections::HashSet::new();
    let mut bytes = 0;
    for (_, frame) in recording.frames() {
        for payload in frame.graphics().payloads() {
            if let Some(data) = payload.data() {
                if held.insert(data.as_ptr()) {
                    bytes += data.len();
                }
            }
        }
    }
    assert!(
        bytes <= BUDGET,
        "the recording holds {bytes} bytes of image data in {} images over {} frames, \
         {} dropped; capture_graphics is {BUDGET}",
        held.len(),
        recording.len(),
        recording.dropped()
    );
    assert!(recording.dropped() > 0, "the drop is reported");
    assert_eq!(
        recording.len() + usize::try_from(recording.dropped()).unwrap(),
        FRAMES,
        "every frame is kept or counted as dropped"
    );
    let last = &recording
        .frames()
        .last()
        .expect("the newest frame is kept")
        .1;
    assert!(last.contains(&format!("frame {FRAMES}")), "{last}");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Live heap bytes in this test process, for the dropped-recorder test
/// below.
///
/// What #396 costs is *retention*, not allocation: the reader clones a
/// `Screen`, which shares its grid through an `Arc`, so a recorder that is
/// never deregistered allocates nothing new — it simply never lets the
/// frames go. RSS is the platform's measure of that and the process's own
/// allocator counters are the portable one. The trait's default
/// `realloc`/`alloc_zeroed` go through these two methods, so the count
/// stays exact.
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);

struct CountingHeap;

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        if !ptr.is_null() {
            LIVE_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
        LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static HEAP: CountingHeap = CountingHeap;

fn live_bytes() -> usize {
    LIVE_BYTES.load(Ordering::SeqCst)
}

/// A recorder dropped without `stop` stops collecting (#396). The
/// idiomatic `let r = t.record(); … t.wait_frame(…)?; r.stop()?` abandons
/// the recorder on any `?` or panic in between; without a `Drop`
/// deregistration the reader thread kept cloning a whole grid per repaint
/// into it, filling the default 2M-cell budget — 200 MB once measured —
/// until the terminal was dropped.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so a recorded frame never holds what was drawn (#149)"
)]
fn a_dropped_recorder_stops_collecting_frames() -> termlens::Result<()> {
    const FRAME: &str = r"\e[?2026h\e[H\e[2JTICK\e[?2026l";
    const FRAMES: usize = 64;
    // With the leak, one phase holds 64 200x50 grids — 640k cells, under
    // the default budget, so none is dropped for being over it. The slack
    // covers the test binary's own churn with room to spare in both
    // directions.
    const SLACK: usize = 8 * 1024 * 1024;

    let mut steps: Vec<&str> = vec!["READY", "--wait"];
    for _ in 0..(2 * FRAMES + 1) {
        steps.extend(["--raw", FRAME, "--wait"]);
    }
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(200, 50)
            .timeout(Duration::from_secs(10)),
        &steps,
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    // What the same number of frames costs with no recorder at all: the
    // frame ring is eight grids deep and full by the end of this, so the
    // frames themselves stop being the growth.
    let before = live_bytes();
    for _ in 0..FRAMES {
        t.send(Key::Enter)?;
        t.wait_frame(|s| s.contains("TICK"))?;
    }
    let control = live_bytes().saturating_sub(before);

    drop(t.record());
    let before = live_bytes();
    for _ in 0..FRAMES {
        t.send(Key::Enter)?;
        t.wait_frame(|s| s.contains("TICK"))?;
    }
    let dropped = live_bytes().saturating_sub(before);
    assert!(
        dropped <= control + SLACK,
        "a dropped recorder must not keep collecting: control grew {control} bytes, \
         dropped grew {dropped} bytes"
    );

    // And it does not shadow a later recording: that one holds the frame
    // drawn after it started, and only that one.
    let kept = t.record();
    t.send(Key::Enter)?;
    t.wait_frame(|s| s.contains("TICK"))?;
    let recording = kept.stop()?;
    assert_eq!(recording.len(), 1, "only the frames this recorder saw");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
