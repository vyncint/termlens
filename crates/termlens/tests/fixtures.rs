//! Integration tests driving the deterministic fixture apps in `fixtures/`:
//! real TUI behavior (alternate screen, redraws, SIGWINCH) plus snapshot
//! coverage of the rendered grid.

use std::time::Duration;

use termlens::{Key, Terminal};

mod common;
use common as util;

fn spawn_fixture(name: &str) -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(80, 24)
        .timeout(Duration::from_secs(30))
        .env_clear()
        .spawn(util::fixture_bin(name))
}

#[test]
fn hello_tui_draws_a_static_alt_screen_frame() -> termlens::Result<()> {
    let mut t = spawn_fixture("hello-tui")?;
    // The bottom-right corner is the LAST byte the fixture draws — once it
    // is on screen, the whole frame is. Waiting on an earlier line (like
    // "status: ready") would race the rest of the frame at chunk
    // boundaries and flake the snapshot below.
    t.wait_until(|s| s.contains("╯"))?;

    let screen = t.screen();
    assert!(screen.contains("status: ready"), "{screen}");
    let cursor_visible = screen.cursor_visible();
    assert!(!cursor_visible, "hello-tui hides the cursor");
    assert_eq!(screen.find("hello-tui"), Some((1, 2)));
    insta::assert_snapshot!(t.screen());

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn form_echo_round_trips_typed_input_and_special_keys() -> termlens::Result<()> {
    let mut t = spawn_fixture("form-echo")?;
    t.wait_until(|s| s.contains("form-echo ready"))?;

    t.send_str("hello")?;
    t.wait_until(|s| s.contains("input: hello"))?;

    // Each special key must round-trip: our xterm encoding -> PTY ->
    // crossterm's parser inside the fixture -> stable name on screen.
    for (key, name) in [
        (Key::Up, "last: up"),
        (Key::Down, "last: down"),
        (Key::Left, "last: left"),
        (Key::Right, "last: right"),
        (Key::Home, "last: home"),
        (Key::End, "last: end"),
        (Key::PageUp, "last: pageup"),
        (Key::PageDown, "last: pagedown"),
        (Key::Insert, "last: insert"),
        (Key::Delete, "last: delete"),
        (Key::BackTab, "last: backtab"),
        (Key::F(1), "last: f:1"),
        (Key::F(5), "last: f:5"),
        (Key::F(12), "last: f:12"),
        (Key::Alt('x'), "last: alt:x"),
        (Key::Ctrl('a'), "last: ctrl:a"),
    ] {
        t.send(key)?;
        t.wait_until(|s| s.contains(name))?;
    }

    t.send(Key::Backspace)?;
    t.wait_until(|s| s.contains("input: hell") && s.contains("last: backspace"))?;

    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("submitted: hell"))?;
    insta::assert_snapshot!(t.screen());

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn form_echo_reports_nonzero_exit_codes() -> termlens::Result<()> {
    let mut t = spawn_fixture("form-echo")?;
    t.wait_until(|s| s.contains("form-echo ready"))?;
    t.send(Key::Ctrl('x'))?;
    let status = t.wait_exit()?;
    assert!(!status.success());
    assert_eq!(status.code(), Some(42), "full status: {status}");
    Ok(())
}

#[test]
fn resize_reaches_the_child_as_sigwinch() -> termlens::Result<()> {
    let mut t = spawn_fixture("resize-echo")?;
    t.wait_until(|s| s.contains("size: 80x24"))?;

    t.resize(120, 40)?;
    t.wait_until(|s| s.contains("size: 120x40"))?;
    assert_eq!(t.screen().size(), (120, 40));

    t.resize(66, 20)?;
    t.wait_until(|s| s.contains("size: 66x20"))?;

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// `resize_and_wait` passes on the application's repaint and not on the
/// screen the resize left behind (#788). `press q to quit` is on that
/// screen already, at the old size, so `wait_until` on it after `resize`
/// returns at once; here it is waited for in the repaint. `resize-echo`
/// clears the screen before each draw and draws that line last, so no
/// screen part way through the repaint holds it either: only the old
/// screen and the whole repaint do.
///
/// Not with Windows' own console: it repaints the screen itself after a
/// resize, with the text from before it, so the old `press q to quit` can
/// arrive as output drawn after the resize, ahead of the program's own
/// repaint (runs 47640938956 and 48938044664: a 100x30 screen still reading
/// `size: 80x24`). This predicate names text the old layout has too, which
/// LIMITATIONS tells a test on that console not to do.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console repaints the screen itself after a resize, so the old text can arrive as drawn output ahead of the program's repaint and satisfy the predicate (runs 47640938956, 48938044664)"
)]
fn resize_and_wait_passes_on_the_repaint_not_on_the_old_screen() -> termlens::Result<()> {
    let mut t = spawn_fixture("resize-echo")?;
    t.wait_until(|s| s.contains("size: 80x24") && s.contains("press q to quit"))?;

    for (cols, rows) in [(100, 30), (60, 20)] {
        let s = t.resize_and_wait(cols, rows, |s| s.contains("press q to quit"))?;
        assert!(
            s.contains(&format!("size: {cols}x{rows}")),
            "the repaint, not the screen left behind:\n{s}"
        );
        assert_eq!(s.size(), (cols, rows), "{s}");
    }

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A resize to the size the grid already has reaches no one, so nothing
/// repaints, and the screen as it is answers the predicate at once.
#[test]
fn resize_and_wait_to_the_size_it_has_answers_from_the_screen() -> termlens::Result<()> {
    let mut t = spawn_fixture("resize-echo")?;
    t.wait_until(|s| s.contains("size: 80x24") && s.contains("press q to quit"))?;

    let s = t.resize_and_wait(80, 24, |s| s.contains("size: 80x24"))?;
    assert_eq!(s.size(), (80, 24), "{s}");

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// An application that does not repaint when resized never satisfies the
/// wait, even with a predicate the screen left behind satisfies, and the
/// timeout says that nothing was read after the resize rather than
/// blaming the predicate. `emit` leaves SIGWINCH at its default, ignored.
///
/// Not with Windows' own console: it repaints the screen itself after a
/// resize, so output arrives though the program draws nothing, and the old
/// `READY` satisfies the predicate (run 45393517904). That is why the
/// rustdoc tells a test there to name something only the new layout has.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console repaints the screen itself after a resize, so output arrives though the program draws nothing and the old text satisfies the predicate (run 45393517904)"
)]
fn resize_and_wait_times_out_naming_the_resize_when_nothing_repaints() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(40, 6)
            .timeout(Duration::from_secs(10)),
        &["READY", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    let expired = t.resize_and_wait_for(50, 8, |s| s.contains("READY"), Duration::from_millis(500));
    match expired {
        Err(err @ termlens::Error::Timeout { .. }) => {
            let message = err.to_string();
            assert!(
                message.contains("after the resize to 50x8")
                    && message.contains("no output has been read since the resize"),
                "{message}"
            );
            let screen = err.screen().expect("a timeout carries the screen");
            assert!(
                screen.contains("READY") && screen.size() == (50, 8),
                "{screen}"
            );
        }
        other => panic!("nothing repaints, so the wait must time out: {other:?}"),
    }

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A program hears of a new size only once it looks for events. Before that
/// `SIGWINCH` is ignored and nothing keeps it, which a test that resizes
/// right after the first screen runs into now and then: 40 times in 5,133
/// runs of a ratatui program on a busy machine (#1014). This one looks only
/// after its first key, so here the resize is lost every time.
///
/// Every wait after it says so, and once a key has had an effect the next
/// resize arrives.
#[cfg(unix)]
#[test]
fn a_resize_that_came_too_early_is_named_as_a_reason() -> termlens::Result<()> {
    const APP: &str = r#"printf 'first screen'; read -r key
        trap 'printf "\r\033[Ksize: %s" "$(stty size)"' WINCH
        printf 'listening'; while :; do sleep 0.02; done"#;
    const EXPIRES: Duration = Duration::from_millis(300);
    let mut t = Terminal::builder()
        .size(40, 6)
        .timeout(Duration::from_secs(30))
        .args(["-c", APP])
        .spawn("/bin/sh")?;
    t.wait_until(|s| s.contains("first screen"))?;

    let lost = |result: termlens::Result<termlens::Screen>, size: &str| match result {
        Err(error @ termlens::Error::Timeout { .. }) => {
            let message = error.to_string();
            assert!(
                message.contains("no output has been read since the resize")
                    && message.contains(&format!("the resize to {size}"))
                    && message.contains("press a key and wait for its effect before you resize"),
                "{message}"
            );
        }
        other => panic!("nobody heard of the resize, so the wait must time out: {other:?}"),
    };
    lost(
        t.resize_and_wait_for(50, 6, |s| s.contains("6 50"), EXPIRES),
        "50x6",
    );
    t.resize(52, 6)?;
    lost(t.wait_until_for(|s| s.contains("6 52"), EXPIRES), "52x6");
    lost(
        t.snapshot_after_for(|s| s.contains("6 52"), EXPIRES),
        "52x6",
    );

    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("listening"))?;
    t.resize_and_wait(60, 6, |s| s.contains("6 60"))?;

    // Output has come since, so a wait that fails now does not blame it.
    match t.wait_until_for(|s| s.contains("never"), EXPIRES) {
        Err(error) => assert!(!error.to_string().contains("resize"), "{error}"),
        Ok(_) => panic!("the program never writes that"),
    }
    Ok(())
}

/// `resize-echo` told what to do when resized (`--on-resize`, see its
/// module header), at 80x24 and with its first screen drawn.
fn spawn_resize_echo(on_resize: &str) -> termlens::Result<Terminal> {
    let mut t = Terminal::builder()
        .size(80, 24)
        .timeout(Duration::from_secs(30))
        .env_clear()
        .args(["--on-resize", on_resize])
        .spawn(util::fixture_bin("resize-echo"))?;
    t.wait_until(|s| s.contains("size: 80x24") && s.contains("press q to quit"))?;
    Ok(t)
}

/// Output that draws nothing does not answer `resize_and_wait` (#788).
/// `resize-echo` writes, in a write of its own a moment before its
/// repaint, a cursor hide (`hide-first`), or a cursor position query whose
/// reply it reads (`query-first`). The predicate was asked about the
/// screen as soon as that output was read: the old frame at the new size,
/// which still says `press q to quit`. So the wait returned it, with row 0
/// reading `size: 80x24`, every time.
///
/// Not with Windows' own console: it repaints the screen itself after a
/// resize, with the text from before it, so there the old frame arrives as
/// output that draws (run 45393517904).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console repaints the screen itself after a resize, so the old text arrives as drawn output and satisfies the predicate (run 45393517904)"
)]
fn resize_and_wait_is_not_answered_by_output_that_draws_nothing() -> termlens::Result<()> {
    for first in ["hide-first", "query-first"] {
        let mut t = spawn_resize_echo(first)?;
        let s = t.resize_and_wait(100, 30, |s| s.contains("press q to quit"))?;
        assert!(
            s.contains("size: 100x30"),
            "{first}: the repaint, not the screen the resize left:\n{s}"
        );
        t.send(Key::Char('q'))?;
        assert!(t.wait_exit()?.success(), "{first}");
    }
    Ok(())
}

/// An application that answers a resize only with output that draws
/// nothing never satisfies the wait, even with a predicate the old frame
/// satisfies, and the timeout says what was read drew nothing, where the
/// application that wrote nothing at all is told that nothing was read
/// (#788). The deadline is the wait that must expire, and long enough for
/// the cursor hide to be read before it on a loaded machine.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console repaints the screen itself after a resize, so the old text arrives as drawn output and satisfies the predicate (run 45393517904)"
)]
fn resize_and_wait_times_out_naming_output_that_drew_nothing() -> termlens::Result<()> {
    let mut t = spawn_resize_echo("hide-only")?;
    let expired = t.resize_and_wait_for(
        100,
        30,
        |s| s.contains("press q to quit"),
        Duration::from_secs(2),
    );
    match expired {
        Err(err @ termlens::Error::Timeout { .. }) => {
            let message = err.to_string();
            assert!(
                message.contains("after the resize to 100x30")
                    && message.contains(
                        "output has been read since the resize, but none of it drew anything"
                    ),
                "{message}"
            );
        }
        other => panic!("nothing drew, so the wait must time out: {other:?}"),
    }
    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A repaint of exactly what was there answers `resize_and_wait`: it wrote
/// printable characters, though no cell changed (#788). `same` rewrites
/// `press q to quit` where it already is and nothing else, so row 0 keeps
/// the old size.
#[test]
fn resize_and_wait_is_answered_by_an_identical_repaint() -> termlens::Result<()> {
    let mut t = spawn_resize_echo("same")?;
    let s = t.resize_and_wait(100, 30, |s| s.contains("press q to quit"))?;
    assert_eq!(s.size(), (100, 30), "{s}");
    assert!(s.contains("size: 80x24"), "only row 1 is repainted:\n{s}");
    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A repaint that only shows an image again answers `resize_and_wait`, and
/// one that only uploads it does not (#988): neither changes a cell.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward kitty or sixel payloads (#149)"
)]
fn resize_and_wait_is_answered_by_an_image_that_is_shown() -> termlens::Result<()> {
    let mut t = spawn_resize_echo("image-only")?;
    let s = t.resize_and_wait(100, 30, |s| s.contains("press q to quit"))?;
    assert_eq!(s.graphics().total(), 1, "{s}");

    let mut t = spawn_resize_echo("upload-only")?;
    let expired = t.resize_and_wait_for(
        100,
        30,
        |s| s.contains("press q to quit"),
        Duration::from_millis(500),
    );
    match expired {
        Err(err @ termlens::Error::Timeout { .. }) => assert!(
            err.to_string().contains("but none of it drew anything"),
            "{err}"
        ),
        other => panic!("nothing was shown, so the wait must time out: {other:?}"),
    }
    Ok(())
}

/// A repaint that only clears answers `resize_and_wait`: no printable
/// character, but every cell that held text changed (#788).
#[test]
fn resize_and_wait_is_answered_by_a_repaint_that_only_clears() -> termlens::Result<()> {
    let mut t = spawn_resize_echo("clear-only")?;
    let s = t.resize_and_wait(100, 30, |s| s.text().trim().is_empty())?;
    assert_eq!(s.size(), (100, 30), "{s}");
    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Normalization folding against real vt100 output rather than a
/// hand-built grid — one form on screen, the other in the needle, so the
/// match can only come from folding.
///
/// The forms are spelled with explicit escapes, so this file's own encoding
/// can never change the bytes. Before folding, the needle a test author
/// would type — NFC, which is what editors produce — silently missed NFD
/// text, and nothing about the miss was visible: not in the terminal, not
/// in the failure output, not in a diff.
#[test]
fn a_needle_finds_text_in_the_other_normalization_form() -> termlens::Result<()> {
    // "Tiếng" composed, and the same word decomposed.
    let nfc = "Ti\u{1ebf}ng";
    let nfd = "Tie\u{302}\u{301}ng";

    for (on_screen, needle, label) in [
        (nfd, nfc, "NFD screen, NFC needle"),
        (nfc, nfd, "NFC screen, NFD needle"),
    ] {
        let mut t = util::spawn_emit(
            Terminal::builder()
                .size(40, 4)
                .timeout(Duration::from_secs(10)),
            &[&format!("{on_screen} MARK"), "--wait"],
        )?;
        t.wait_until(|s| s.contains("MARK"))?;
        let s = t.screen();

        assert!(s.contains(needle), "{label}: folded match failed:\n{s}");
        assert!(
            s.contains(on_screen),
            "{label}: exact match must still work"
        );
        assert_eq!(s.find(needle), Some((0, 0)), "{label}: real column");

        // The grid keeps exactly what the application sent — an observation
        // is not rewritten, so a test that means to assert on the form can.
        assert!(s.row_text(0).contains(on_screen), "{label}: raw form kept");
        assert!(
            !s.row_text(0).contains(needle),
            "{label}: the other form must NOT be in the grid"
        );

        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }
    Ok(())
}

#[test]
fn unicode_torture_renders_with_correct_widths() -> termlens::Result<()> {
    let mut t = spawn_fixture("unicode-torture")?;
    // Wait on the cursor, not on contains("done"): the predicate would turn
    // true before the trailing newline is processed, and the snapshot would
    // catch the cursor mid-line. After "done\r\n" the cursor rests at the
    // start of row 8 — that is the fixture's true "finished drawing" state.
    t.wait_until(|s| s.cursor() == (8, 0, true))?;

    let screen = t.screen();
    // "width: |一二三| vs |abc|" — "width: " is 7 columns, "|一二三|" is
    // 1 + 3×2 + 1 = 8, " vs " is 4: |abc| starts at column 19.
    assert_eq!(screen.find("|abc|"), Some((5, 19)));
    assert_eq!(screen.find("|一二三|"), Some((5, 7)));

    let wide = screen.cell(5, 8).expect("CJK cell is on screen");
    assert_eq!(wide.contents(), "一");
    assert!(wide.is_wide());
    assert!(!wide.is_wide_continuation());

    let continuation = screen.cell(5, 9).expect("wide continuation is on screen");
    assert!(continuation.is_wide_continuation());
    assert!(!continuation.is_wide());
    assert!(continuation.contents().is_empty());

    let ascii = screen.cell(5, 20).expect("ASCII cell is on screen");
    assert!(!ascii.is_wide());
    assert!(!ascii.is_wide_continuation());

    insta::assert_snapshot!(screen);

    // Release the fixture's stdin guard now that everything is asserted.
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
