//! Out-of-band terminal state on `Screen`: title, alternate screen, the
//! input modes and the `OSC 52` clipboard — asserted directly instead of
//! inferred from the grid.

use std::time::Duration;

use termlens::{CursorShape, Key, MouseMode, MouseModes, Screen, Terminal};

mod common;

/// The `emit` fixture; steps are documented in `fixtures/emit/src/main.rs`.
fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(Terminal::builder().timeout(Duration::from_secs(10)), steps)
}

/// One program walks the whole state surface: set everything, assert, then
/// unwind everything and assert the way back.
///
/// It is in raw mode, as an application with such modes is. Windows' own
/// console passes the modes of the input on only then (#978).
#[test]
fn screen_reports_title_alternate_screen_and_input_modes() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw-mode",
        "--raw",
        r"\e]0;termlens state\x07",
        "--raw",
        r"\e[?1049h\e[?2004h\e[?1h\e[?1002h",
        "modes: on",
        "--wait",
        "--raw",
        r"\e]2;phase two\e\\",
        "--raw",
        r"\e[?1002l\e[?1l\e[?2004l\e[?1049l",
        "modes: off",
        "--wait",
    ])?;

    // State assertions are ordinary predicates — waitable like any text.
    t.wait_until(|s| {
        s.contains("modes: on")
            && s.title() == "termlens state"
            && s.alternate_screen()
            && s.bracketed_paste()
            && s.application_cursor()
            && s.mouse_mode() == MouseMode::ButtonMotion
    })?;

    t.send(Key::Enter)?;
    t.wait_until(|s| {
        s.contains("modes: off")
            && s.title() == "phase two" // OSC 2, ST-terminated
            && !s.alternate_screen()
            && !s.bracketed_paste()
            && !s.application_cursor()
            && s.mouse_mode() == MouseMode::None
    })?;

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// `--cfg newer_conpty` decides which tests are skipped on Windows, and PATH
/// decides which console they run on. Set for one and not for the other, a
/// run would skip what it could test, or fail where nothing is wrong. Only
/// the newer console passes on a mouse mode of a program that reads its input
/// by the line (#978).
#[cfg(windows)]
#[test]
fn the_tests_are_built_for_the_console_they_run_on() -> termlens::Result<()> {
    let mut t = emit(&["--csi", "?1000h", "ready", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    let newer = t.screen().mouse_mode() != MouseMode::None;
    assert_eq!(
        newer,
        cfg!(newer_conpty),
        "the newer console needs its folder on PATH and RUSTFLAGS='--cfg newer_conpty', \
         Windows' own needs neither"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A Windows console speaks before the program does. Its own gives itself
/// the path of the program for a title, and the newer one asks what the
/// terminal is, shows its window and asks for focus reports. None of it is
/// the program's (#978). Windows' own may ask for focus reports as well, and
/// keeps the program's request back, so there it stays visible.
#[test]
fn a_program_that_sets_nothing_has_nothing_set() -> termlens::Result<()> {
    let mut t = emit(&["ready", "--wait"])?;
    t.wait_until(|s| s.contains("ready"))?;
    let s = t.screen();
    assert_eq!(s.title(), "");
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    assert!(!s.focus_events() || cfg!(all(windows, not(newer_conpty))));
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The newer Windows console asks for focus reports again behind whatever
/// ends them, and ends them as it closes. What a test sees is the program's
/// own all the same, after the program is gone as well (#978).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console keeps a program's request for focus reports back (#978)"
)]
fn focus_reports_are_on_only_while_the_program_has_them_on() -> termlens::Result<()> {
    let mut t = emit(&[
        "--csi", "?1004h", "on", "--wait", "--csi", "?1004l", "ended", "--wait", "--csi", "?1004h",
        "again", "--wait", "--esc", "c", "reset", "--wait", "--csi", "?1004h", "last",
    ])?;
    for (text, on) in [
        ("on", true),
        ("ended", false),
        ("again", true),
        ("reset", false),
    ] {
        t.wait_until(|s| s.contains(text))?;
        assert_eq!(t.screen().focus_events(), on, "at {text:?}");
        t.send(Key::Enter)?;
    }
    assert!(t.wait_exit()?.success());
    assert!(t.screen().contains("last"));
    assert!(t.screen().focus_events(), "as the program left it");
    Ok(())
}

/// A program puts the title aside before it sets its own, and gives it back
/// at its end, as every curses program does. A test can see that it does.
///
/// It waits for each title, because Windows' own console passes a title and a
/// text on in its own time, and never one that is replaced at once.
#[test]
fn the_title_from_before_a_program_comes_back() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e]0;shell\x07prompt",
        "--wait",
        "--raw",
        r"\e[22;0;0t\e]0;editor\x07open",
        "--wait",
        "--csi",
        "23;0;0t",
        "closed",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("prompt") && s.title() == "shell")?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("open") && s.title() == "editor")?;
    t.send(Key::Enter)?;
    let s = t.wait_until(|s| s.contains("closed") && s.title() == "shell")?;
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The tracking mode the app enabled is reported by name, not collapsed.
/// `DECSCUSR` leaves the grid identical, so without an accessor a screen
/// where the application asked for a bar and one where it never asked are
/// the same `Screen`. The program walks all three states an editor moves
/// through: never asked, switched, switched back.
#[test]
fn screen_reports_the_cursor_shape_the_application_asked_for() -> termlens::Result<()> {
    let mut t = emit(&[
        "ready", "--wait", // DECSCUSR 5: a blinking bar, the insert-mode cursor.
        "--csi", "5 q", " insert", "--wait",
        // DECSCUSR 2: a steady block, the way back.
        "--csi", "2 q", " normal", "--wait",
    ])?;

    // Never asked. Distinct from a block, which is what most terminals
    // happen to draw by default — the point is that the program did not say.
    t.wait_until(|s| s.contains("ready"))?;
    let before = t.screen();
    assert_eq!(before.cursor_shape(), CursorShape::Default);
    assert_eq!(before.cursor_blink(), None);

    t.send(Key::Enter)?;
    t.wait_until(|s| {
        s.contains("insert")
            && s.cursor_shape() == CursorShape::Bar
            && s.cursor_blink() == Some(true)
    })?;

    // The restore, which is the half that ships broken.
    t.send(Key::Enter)?;
    t.wait_until(|s| {
        s.contains("normal")
            && s.cursor_shape() == CursorShape::Block
            && s.cursor_blink() == Some(false)
    })?;

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // After exit is where this matters: a program that switches the cursor
    // and never switches back leaves the user's terminal wrong, and the
    // final screen is the evidence.
    let after = t.screen();
    assert_eq!(after.cursor_shape(), CursorShape::Block);
    assert_eq!(after.cursor_blink(), Some(false));
    Ok(())
}

/// The failure the issue is built on, stated as the comparison it is: two
/// applications whose grids are byte-identical, one of which linked and one
/// of which did not. Before `Screen::links` no assertion could tell them
/// apart, so a test for "it linked the docs" passed against the one that
/// emitted nothing.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console forwards an OSC 8 link with an id of its own choosing (#149)"
)]
fn an_osc8_hyperlink_is_observable_and_a_missing_one_is_not() -> termlens::Result<()> {
    fn run(steps: &[&str]) -> termlens::Result<Screen> {
        let mut t = emit(steps)?;
        t.wait_until(|s| s.contains("see docs here"))?;
        let screen = t.screen();
        assert!(t.wait_exit()?.success());
        Ok(screen)
    }

    let linked = run(&[
        "--raw",
        r"see \e]8;;https://example.invalid/a\e\\docs\e]8;;\e\\ here\n",
    ])?;
    let plain = run(&["see docs here\n"])?;

    // The grids agree exactly — this was never a rendering bug, and the URL
    // must not leak into the cells.
    assert_eq!(linked.text(), plain.text());
    assert_eq!(linked.row_text(0).trim_end(), "see docs here");
    assert!(!linked.text().contains("example.invalid"));

    // And now they are distinguishable.
    assert!(plain.links().is_empty());
    let link = &linked.links()[0];
    assert_eq!(linked.links().len(), 1);
    assert_eq!(link.uri(), "https://example.invalid/a");
    assert_eq!(link.label(), Some("docs"));
    assert!(link.closed());
    assert_eq!(link.id(), None);

    // A wrong target fails a test the right one passes, which is the whole
    // point of capturing it.
    assert_ne!(link.uri(), "https://example.invalid/b");
    Ok(())
}

/// REP (`CSI b`) draws its repeats in the emulator, and the reader sees
/// them inside the link, so they are part of its label: ncurses writes a
/// run of one character that way (#825).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console forwards an OSC 8 link with an id of its own choosing (#149)"
)]
fn rep_inside_a_link_is_part_of_its_label() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e]8;;https://example.invalid/r\e\\ab\e[3b\e]8;;\e\\.\n",
    ])?;
    t.wait_until(|s| s.contains("."))?;
    let screen = t.screen();
    assert!(t.wait_exit()?.success());
    assert_eq!(screen.row_text(0).trim_end(), "abbbb.");
    assert_eq!(screen.links()[0].label(), Some("abbbb"));
    Ok(())
}

/// A `Screen` is an immutable snapshot, and the link log is the first piece
/// of out-of-band state that is *mutated in place* after it is recorded — a
/// span is pushed when it opens and completed when it closes. So the
/// copy-on-write has to hold: a snapshot taken mid-span must go on reporting
/// the span as open, with no label, however the stream continues.
///
/// The emulator relies on this for the graphics log too, where it is only
/// asserted in a comment.
#[test]
fn a_snapshot_keeps_its_own_view_of_the_links() -> termlens::Result<()> {
    let mut t = emit(&[
        // Open a span and leave it open across the pause.
        "--raw",
        r"\e]8;;http://a/\e\\LABEL one\n",
        "--wait",
        // Close it, then open a second one.
        "--raw",
        r"\e]8;;\e\\\e]8;;http://b/\e\\X two\n",
        "--wait",
    ])?;

    t.wait_until(|s| s.contains("one"))?;
    let early = t.screen();
    assert_eq!(early.links().len(), 1);
    assert!(
        !early.links()[0].closed(),
        "the span is open at this instant"
    );
    assert_eq!(early.links()[0].label(), None, "and has no final label yet");

    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("two") && s.links().len() == 2)?;
    let later = t.screen();
    assert!(later.links()[0].closed());
    assert_eq!(later.links()[0].uri(), "http://a/");
    assert_eq!(later.links()[1].uri(), "http://b/");

    // The whole point: the earlier snapshot did not move.
    assert_eq!(early.links().len(), 1, "an earlier snapshot grew a link");
    assert!(
        !early.links()[0].closed(),
        "an earlier snapshot saw the span close after the fact"
    );
    assert_eq!(early.links()[0].label(), None);

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// `DECSTR` (`CSI ! p`) is the polite reset — no screen clear — that a
/// well-behaved TUI sends on teardown, and it used to have no effect at
/// all (#233). It is xterm's soft reset (#687). Of what a `Screen` shows,
/// it resets cursor keys, the cursor's visibility and shape, the rendition
/// and the character sets (covered in `charset.rs`), and keeps what xterm
/// keeps: bracketed paste, mouse tracking and focus reporting, which xterm
/// resets only on `RIS`, and the alternate screen.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console does not forward DECSTR (#149)"
)]
fn a_soft_reset_returns_the_modes_xterm_resets() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[?1049h\e[?1h\e[?2004h\e[?1000h\e[?1006h\e[?1004h\e[?25l\e[5 q\e[31;1m",
        "set",
        "--wait",
        "--csi",
        "!p",
        " reset",
        "--wait",
    ])?;

    t.wait_until(|s| {
        s.contains("set")
            && s.alternate_screen()
            && s.application_cursor()
            && s.bracketed_paste()
            && s.mouse_mode() == MouseMode::PressRelease
            && s.focus_events()
            && !s.cursor_visible()
            && s.cursor_shape() == CursorShape::Bar
    })?;

    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("reset"))?;
    let s = t.screen();
    assert!(
        s.alternate_screen(),
        "the alternate screen is left alone: {s}"
    );
    assert!(!s.application_cursor(), "{s}");
    assert!(s.bracketed_paste(), "{s}");
    assert_eq!(s.mouse_mode(), MouseMode::PressRelease, "{s}");
    assert!(s.focus_events(), "{s}");
    let (row, col) = s.find("reset").expect("drawn");
    assert_eq!(
        *s.cell(row, col).unwrap().style(),
        termlens::Style::default(),
        "SGR 0: the text after the reset is plain: {s}"
    );
    assert!(
        s.cursor_visible(),
        "DECTCEM: the cursor is visible again: {s}"
    );
    assert_eq!(s.cursor_shape(), CursorShape::Default, "{s}");
    assert_eq!(s.cursor_blink(), None, "{s}");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn mouse_mode_reports_the_exact_tracking_mode() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw-mode",
        "--raw",
        r"\e[?9h9\n",
        "--wait",
        "--raw",
        r"\e[?9l\e[?1000h1000\n",
        "--wait",
        "--raw",
        r"\e[?1000l\e[?1003h1003\n",
        "--wait",
    ])?;

    t.wait_until(|s| s.contains("9") && s.mouse_mode() == MouseMode::Press)?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("1000") && s.mouse_mode() == MouseMode::PressRelease)?;
    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("1003") && s.mouse_mode() == MouseMode::AnyMotion)?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The set an application asked for is a different fact from the protocol
/// the terminal reports in, and only the latter was observable: crossterm
/// enables 1000, 1002 and 1003 together, the backend keeps the last, and an
/// application downgraded from any-motion to button-motion — losing hover
/// entirely — was indistinguishable from one that never had it (#151). The
/// input path keeps the collapsed value; the set is reported beside it.
#[test]
fn mouse_modes_reports_the_set_the_application_asked_for() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw-mode",
        "--raw",
        r"\e[?1000h\e[?1002h\e[?1003h\e[?1006h",
        "all three\n",
        "--wait",
        "--csi",
        "?1003l",
        "minus 1003\n",
        "--wait",
        "--csi",
        "?1002h",
        "1002 again\n",
        "--wait",
        "--csi",
        "?1002l",
        "none\n",
        "--wait",
    ])?;

    let set = |modes: &[MouseMode]| -> Vec<MouseMode> { modes.to_vec() };
    t.wait_until(|s| {
        s.contains("all three")
            && s.mouse_mode() == MouseMode::AnyMotion
            && s.mouse_modes().iter().collect::<Vec<_>>()
                == set(&[
                    MouseMode::PressRelease,
                    MouseMode::ButtonMotion,
                    MouseMode::AnyMotion,
                ])
    })?;
    let s = t.screen();
    assert!(
        s.mouse_modes().contains(MouseMode::ButtonMotion),
        "{:?}",
        s.mouse_modes()
    );
    assert!(
        !s.mouse_modes().contains(MouseMode::Press),
        "{:?}",
        s.mouse_modes()
    );
    assert_eq!(s.mouse_modes().len(), 3);

    // Releasing 1003 turns reporting off, as xterm does, and as `click`
    // needs, and empties the set with it: xterm then holds no tracking
    // mode, and DECRQM reports none of the three set (#832).
    t.send(Key::Enter)?;
    t.wait_until(|s| {
        s.contains("minus 1003") && s.mouse_mode() == MouseMode::None && s.mouse_modes().is_empty()
    })?;

    // A set after it starts the set over.
    t.send(Key::Enter)?;
    t.wait_until(|s| {
        s.contains("1002 again")
            && s.mouse_mode() == MouseMode::ButtonMotion
            && s.mouse_modes().iter().collect::<Vec<_>>() == set(&[MouseMode::ButtonMotion])
    })?;

    t.send(Key::Enter)?;
    t.wait_until(|s| s.contains("none") && s.mouse_modes().is_empty())?;
    assert_eq!(t.screen().mouse_modes(), MouseModes::default());
    assert!(t.screen().mouse_modes().contains(MouseMode::None));

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn a_clipboard_write_is_observable_with_its_payload() -> termlens::Result<()> {
    // The taskboard case from the coverage study: `y` copies the selected
    // title and paints a toast. The toast proves the code path ran; the
    // payload is the behaviour under test.
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(5)),
        &[
            "--raw",
            r"\e]52;c;V2lyZSB1cCB0aGUgUFRZIHJlYWRlcg==\x07",
            "copied to clipboard",
            "--wait",
        ],
    )?;

    // Assertable in a predicate, because it is snapshot state.
    t.wait_until(|s| {
        s.clipboard()
            .is_some_and(|c| c.text() == Some("Wire up the PTY reader"))
    })?;

    let s = t.screen();
    let clip = s.clipboard().expect("the write was captured");
    assert_eq!(clip.text(), Some("Wire up the PTY reader"));
    assert_eq!(clip.targets(), "c");
    // And the base64 never reached the grid.
    assert!(
        !s.contains("V2lyZSB1cCB0"),
        "the escape leaked into the grid:\n{s}"
    );

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn an_unreadable_clipboard_payload_is_reported_as_such() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(5)),
        &["--raw", r"\e]52;p;not~valid~base64\x07", "done", "--wait"],
    )?;

    t.wait_until(|s| s.contains("done"))?;
    let s = t.screen();
    let clip = s.clipboard().expect("a write was still observed");
    // Distinguishable from an empty clipboard, which is the point.
    assert_eq!(clip.text(), None);
    assert_eq!(clip.targets(), "p");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// xterm's `ScreenResize` ends origin mode with the margins, so after a
/// resize `CUP 1;1` is the screen's corner again, whatever region the
/// program sets next. termlens kept origin mode on, and the `X` landed on
/// the new region's top row (#826).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console applies a resize on its own thread and re-renders the screen itself, so the rows termlens holds after it are conhost's layout (#149)"
)]
fn a_resize_ends_origin_mode() -> termlens::Result<()> {
    let mut t = common::spawn_emit(
        Terminal::builder()
            .size(10, 6)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw",
            r"\e[2;5r\e[?6hready",
            "--wait",
            "--raw",
            r"\e[3;5r\e[1;1HX",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("ready"))?;
    t.resize(10, 7)?;
    t.send(Key::Enter)?;
    let s = t.snapshot_after(|s| s.contains("X"))?;
    assert_eq!(s.find("X"), Some((0, 0)), "\n{s}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
