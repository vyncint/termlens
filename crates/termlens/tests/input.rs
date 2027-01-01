//! Typed input beyond plain keys: mouse (mode-aware), modifier chords,
//! bracketed paste, and cursor-key modes.
//!
//! The programs that read what termlens typed off the wire run the `emit`
//! fixture in `--raw-mode`, so the bytes arrive as sent and unechoed, and
//! print them with ESC drawn as `E` — or as hex where the exact bytes are
//! the point.

use std::time::{Duration, Instant};

use termlens::{Error, Key, Scroll, Terminal};

mod common;
use common as util;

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
fn clicks_round_trip_through_the_apps_tracking_mode() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    // crossterm enables SGR tracking; the click must arrive as one press
    // and one release at the exact cell.
    t.click(10, 5)?;
    t.wait_frame(|s| s.contains("last: mouse:up:10,5"))?;

    t.scroll(3, 2, Scroll::Up)?;
    t.wait_frame(|s| s.contains("last: mouse:scrollup:3,2"))?;
    t.scroll(3, 2, Scroll::Down)?;
    t.wait_frame(|s| s.contains("last: mouse:scrolldown:3,2"))?;

    // Modified wheel notches, decoded by crossterm's own parser: the zoom
    // and horizontal-scroll idioms, which had no way onto the wire before.
    t.scroll_with(Scroll::Up.ctrl(), 3, 2)?;
    t.wait_frame(|s| s.contains("last: mouse:ctrl+scrollup:3,2"))?;
    t.scroll_with(Scroll::Down.shift(), 4, 1)?;
    t.wait_frame(|s| s.contains("last: mouse:shift+scrolldown:4,1"))?;
    t.scroll_with(Scroll::Up.ctrl().alt(), 3, 2)?;
    t.wait_frame(|s| s.contains("last: mouse:ctrl+alt+scrollup:3,2"))?;

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn modifier_chords_round_trip_through_crossterms_parser() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    for (chord, name) in [
        (Key::Right.ctrl(), "last: ctrl+right"),
        (Key::Up.shift(), "last: shift+up"),
        (Key::PageDown.alt(), "last: alt+pagedown"),
        (Key::Home.ctrl(), "last: ctrl+home"),
        (Key::F(5).ctrl().shift(), "last: ctrl+shift+f:5"),
        (Key::Delete.alt(), "last: alt+delete"),
    ] {
        t.send(chord)?;
        t.wait_frame(|s| s.contains(name))?;
    }

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
#[cfg_attr(
    windows,
    ignore = "crossterm reports no paste as one event on Windows (#978)"
)]
fn paste_is_one_event_under_bracketed_paste() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    // One paste event — not eleven key presses — proves the wrapper.
    t.paste("hello world")?;
    t.wait_frame(|s| s.contains("input: hello world") && s.contains("last: paste:11"))?;

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn paste_falls_back_to_plain_bytes_without_the_mode() -> termlens::Result<()> {
    // A program that never enables mode 2004; the paste must arrive as
    // raw bytes with no ESC[200~ wrapper.
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["--raw-mode", "got:", "--read", "5", "--wait"],
    )?;
    t.paste("plain")?;
    t.wait_until(|s| s.contains("got:plain"))?;
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A paste marker inside the text must not end the paste early: the app
/// would see the remainder as ordinary key presses (paste injection).
#[test]
#[cfg_attr(
    windows,
    ignore = "crossterm reports no paste as one event on Windows (#978)"
)]
fn an_embedded_paste_marker_cannot_end_the_paste() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    t.paste("AB\x1b[201~CD")?;
    // One paste event carrying all four characters — the markers are
    // gone, so nothing arrives as key presses.
    t.wait_frame(|s| s.contains("input: ABCD") && s.contains("last: paste:4"))?;

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Pasted line breaks reach the application as CR, the byte the Enter
/// key produces — every real terminal converts, and raw mode (which
/// clears ICRNL) means nothing downstream will.
#[test]
fn a_pasted_line_break_arrives_as_carriage_return() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            // -icrnl is what raw mode does (crossterm's enable_raw_mode
            // clears it): without it the line discipline rewrites our CR
            // back to LF before the app ever sees it. READY marks the
            // settings as applied — pasting earlier would race them.
            "--no-icrnl",
            "READY",
            // The three bytes as hex, so the wire is visible.
            "--read-hex",
            "3",
            " WIRE-EOF",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    t.paste("a\nb")?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;
    let row = t.screen().row_text(0);
    assert!(
        row.contains("610d62"),
        "expected 61 0d 62 (a CR b), got: {row}"
    );

    // ICRNL is off, so the guard `read` needs a literal newline — the
    // CR that Key::Enter sends is no longer translated for it.
    t.send_str("\n")?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// An application that switched new line mode on (LNM, `CSI 20 h`) receives a
/// line feed after the carriage return of Enter and of Ctrl-M, as from xterm.
/// What a test sends as text, or pastes, comes as it is.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console keeps new line mode to itself (#149)"
)]
fn enter_sends_a_line_feed_too_in_new_line_mode() -> termlens::Result<()> {
    let mut steps = vec!["--no-icrnl", "--csi", "20h", "ON:"];
    steps.extend(["--read-hex", "5", " ", "--read-hex", "5", " text"]);
    steps.extend(["--csi", "20l", " OFF:", "--read-hex", "2", " END"]);
    let mut t = util::spawn_emit(Terminal::builder().timeout(Duration::from_secs(10)), &steps)?;
    t.wait_until(|s| s.contains("ON:"))?;
    t.send(Key::Enter)?;
    t.send(Key::Ctrl('m'))?;
    t.send(Key::Char('x'))?;
    t.send_str("\r\n")?;
    t.paste("a\nb")?;
    t.wait_until(|s| s.contains("OFF:"))?;
    t.send(Key::Enter)?;
    t.send(Key::Char('y'))?;
    let s = t.wait_until(|s| s.contains("END"))?;
    assert_eq!(
        s.row_text(0).trim_end(),
        "ON:0d0a0d0a78 0d0a610d62 text OFF:0d79 END"
    );
    assert!(s.unsupported().is_empty(), "{s}");
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// An application that selected the UTF-8 mouse encoding (mode 1005)
/// must receive coordinates it can decode. The legacy form writes a bare
/// byte above 127, which is not valid UTF-8 on its own — and because the
/// two encodings agree below column 95, sending the wrong one fails only
/// past a position boundary.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console drops typed control characters from U+0080 to U+009F on Server 2025, and the UTF-8 encoding writes column 100 as one (#978)"
)]
fn mouse_reports_follow_the_utf8_encoding() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(120, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1000h\e[?1005h",
            "READY",
            "--read-hex",
            "7",
            " WIRE-EOF",
            // A sentinel, not a bare `--wait`: the padding below is a
            // separate write from the click, so whether the buffered read
            // swallows it or leaves it queued is a race. A bare wait loses
            // that race — it consumes a padding newline, the program exits,
            // and the final write below hits a dead PTY with EIO. Only QUIT
            // ends this program, so the padding cannot end it early.
            "--wait-for",
            "QUIT",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    // Column 100 is 0x85 as a bare byte; UTF-8 must send c2 85.
    t.click(100, 3)?;
    // Padding, so a regression to the 6-byte legacy form unblocks `head`
    // and shows the wire instead of timing out. Seven of them because a
    // correct click already supplied all seven bytes; these are only ever
    // read when it did not.
    t.send_str("\n\n\n\n\n\n\n")?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;

    let wire = t.screen().row_text(0);
    assert!(
        wire.contains("1b5b4d20c28524"),
        "expected ESC [ M 0x20 c2 85 0x24 (UTF-8 column 100), got: {wire}"
    );
    t.send_str("QUIT\n")?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// UTF-8 mouse mode exists so coordinates beyond the legacy 222-cell cap
/// remain representable. Pin a real wide-terminal click on the wire.
#[test]
fn utf8_mouse_reaches_past_the_legacy_limit() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(300, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1000h\e[?1005h",
            "READY",
            "--read-hex",
            "7",
            " WIRE-EOF",
            "--wait-for",
            "QUIT",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    // 32 + 1 + 250 = U+011B, encoded as c4 9b in UTF-8. No padding behind it:
    // the legacy form cannot say this column, so no report is shorter, and
    // Windows' own console can keep the last of several inputs in a row back
    // until more is typed (#978), which would be the QUIT below.
    t.click(250, 3)?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;

    let wire = t.screen().row_text(0);
    assert!(
        wire.contains("1b5b4d20c49b24"),
        "expected ESC [ M 0x20 c4 9b 0x24 (UTF-8 column 250), got: {wire}"
    );
    // The line break ends the line that the release of the click began.
    t.send_str("\nQUIT\n")?;
    assert!(t.wait_exit()?.success());

    // The same coordinate remains impossible when the application selected
    // the legacy encoding rather than UTF-8.
    let mut legacy = util::spawn_emit(
        Terminal::builder()
            .size(300, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1000h",
            "READY",
            "--wait-for",
            "QUIT",
        ],
    )?;
    legacy.wait_until(|s| s.contains("READY"))?;
    let err = legacy
        .click(223, 1)
        .expect_err("legacy mouse encoding must refuse column 223");
    assert!(
        err.to_string()
            .contains("unrepresentable in the legacy mouse encoding"),
        "{err}"
    );
    legacy.send_str("QUIT\n")?;
    assert!(legacy.wait_exit()?.success());
    Ok(())
}

/// Everything the mouse API can express, captured off the wire under
/// SGR encoding with full (any-event) tracking.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console can keep the last of several inputs back until more is typed (#978)"
)]
fn buttons_modifiers_drag_and_horizontal_wheel_reach_the_wire() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        // Wide enough that the captured wire stays on one row.
        Terminal::builder()
            .size(300, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1003h\e[?1006h",
            "READY",
            // `--read-quiet` rather than an exact byte count: the drag
            // reports one motion per cell crossed, so the length depends
            // on the path. The `|` follows the read, so waiting for it
            // waits for the wire.
            "--read-quiet",
            "260",
            "|",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    // Pin every hand-written button and wheel code before exercising modifiers.
    for (button, x) in [
        (termlens::MouseButton::Left, 10),
        (termlens::MouseButton::Middle, 11),
        (termlens::MouseButton::Right, 12),
    ] {
        t.click_with(button, x, 4)?;
    }
    for (direction, x) in [
        (termlens::Scroll::Up, 5),
        (termlens::Scroll::Down, 6),
        (termlens::Scroll::Left, 7),
        (termlens::Scroll::Right, 8),
    ] {
        t.scroll(x, 5, direction)?;
    }
    t.click_with(termlens::MouseButton::Left.ctrl(), 3, 1)?;
    // Ctrl-wheel-up (64 + 16) and Shift-wheel-down (65 + 4): the modifiers
    // ride on the wheel's button code exactly as they do on a click.
    t.scroll_with(termlens::Scroll::Up.ctrl(), 5, 5)?;
    t.scroll_with(termlens::Scroll::Down.shift(), 5, 5)?;
    // Drag left button from (2,2) to (6,3): press, motion (0+32), release.
    t.drag(termlens::MouseButton::Left, 2, 2, 6, 3)?;

    t.wait_until(|s| s.row_text(0).contains("|"))?;
    let text = t.screen().row_text(0);
    for expected in [
        "[<0;11;5M",
        "[<0;11;5m", // left press + release
        "[<1;12;5M",
        "[<1;12;5m", // middle press + release
        "[<2;13;5M",
        "[<2;13;5m", // right press + release
        "[<64;6;6M", // wheel up
        "[<65;7;6M", // wheel down
        "[<66;8;6M", // wheel left
        "[<67;9;6M", // wheel right
        "[<16;4;2M",
        "[<16;4;2m", // ctrl + left
        "[<80;6;6M", // ctrl + wheel up
        "[<69;6;6M", // shift + wheel down
        // Drag (2,2) -> (6,3): press, one motion per crossed cell, release.
        "[<0;3;3M",
        "[<32;4;3M",
        "[<32;5;4M",
        "[<32;6;4M",
        "[<32;7;4M",
        "[<0;7;4m",
    ] {
        assert!(text.contains(expected), "missing {expected} in:\n{text}");
    }
    Ok(())
}

/// A drag used to teleport: one motion report at the destination, however
/// many cells it crossed. Invisible to an application that only asks "where
/// did it start, where is it now", and wrong for every application that does
/// something *along* the path.
#[test]
fn a_drag_reports_one_motion_per_cell_crossed() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(200, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1002h\e[?1006h",
            "READY",
            // The `|` follows the read, so waiting for it waits for the wire.
            "--read-quiet",
            "300",
            "|",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    // Seven cells crossed, from column 5 to column 12 on row 4.
    t.drag(termlens::MouseButton::Left, 5, 4, 12, 4)?;
    t.wait_until(|s| s.row_text(0).contains("|"))?;
    let text = t.screen().row_text(0);

    // One motion at each intervening column, 1-based on the wire.
    for col in 7..=13 {
        assert!(
            text.contains(&format!("[<32;{col};5M")),
            "missing motion at column {col} in:\n{text}"
        );
    }
    assert_eq!(
        text.matches("[<32;").count(),
        7,
        "seven cells crossed, seven motion reports:\n{text}"
    );
    // The press and release still bracket it, at the endpoints.
    assert!(text.contains("[<0;6;5M"), "{text}");
    assert!(text.contains("[<0;13;5m"), "{text}");
    Ok(())
}

/// A drag that starts and ends in one cell crosses none, so it sends no
/// motion report: xterm reports motion only when the pointer enters another
/// cell (#834). An application that tells a click from a drag by a motion
/// between press and release sees a click.
#[test]
fn a_drag_that_stays_in_its_cell_reports_no_motion() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(200, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1002h\e[?1006h",
            "READY",
            // The `|` follows the read, so waiting for it waits for the wire.
            "--read-quiet",
            "300",
            "|",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    t.drag(termlens::MouseButton::Left, 6, 1, 6, 1)?;
    t.wait_until(|s| s.row_text(0).contains("|"))?;
    let text = t.screen().row_text(0);
    assert!(!text.contains("[<32;"), "no motion report:\n{text}");
    assert!(text.contains("[<0;7;2M"), "{text}");
    assert!(text.contains("[<0;7;2m"), "{text}");
    Ok(())
}

/// The mode-aware refusals are untouched: under plain `?1000` the
/// application asked not to hear about motion, so it hears none.
#[test]
fn press_release_tracking_still_gets_no_motion_at_all() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(200, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1000h\e[?1006h",
            "READY",
            // The `|` follows the read, so waiting for it waits for the wire.
            "--read-quiet",
            "100",
            "|",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    t.drag(termlens::MouseButton::Left, 5, 4, 12, 4)?;
    t.wait_until(|s| s.row_text(0).contains("|"))?;
    let text = t.screen().row_text(0);
    assert!(!text.contains("[<32;"), "no motion under ?1000:\n{text}");
    assert!(
        text.contains("[<0;6;5M") && text.contains("[<0;13;5m"),
        "{text}"
    );
    Ok(())
}

/// urxvt mouse mode (1015) is honoured: decimal values, the button's
/// `+ 32` kept, and no 222 limit — xterm's `CSI 32;5;3M` for a press at
/// (4, 2). termlens used to send the legacy bytes, and past column 222 it
/// refused with an error blaming a legacy encoding the application had not
/// chosen (#640).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console can keep the last of several inputs back until more is typed (#978)"
)]
fn mouse_reports_follow_the_urxvt_encoding() -> termlens::Result<()> {
    let press_release_near = b"\x1b[32;5;3M\x1b[35;5;3M";
    let press_release_far = b"\x1b[32;230;3M\x1b[35;230;3M";
    let total = press_release_near.len() + press_release_far.len();
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(240, 6)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1000h\e[?1015h",
            "READY",
            "--read-hex",
            &total.to_string(),
            " WIRE-EOF",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    t.click(4, 2)?;
    t.click(229, 2)?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;

    let row = t.screen().row_text(0);
    let hex = row
        .trim_start_matches("READY")
        .split(" WIRE-EOF")
        .next()
        .unwrap_or_default();
    let wire: Vec<u8> = (0..hex.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect();
    let expected = [&press_release_near[..], &press_release_far[..]].concat();
    assert_eq!(
        String::from_utf8_lossy(&wire),
        String::from_utf8_lossy(&expected),
        "{row}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A release keeps the modifier keys in the legacy, UTF-8 and urxvt
/// encodings, as it always has in SGR. xterm's `BtnCode` (`button.c`)
/// starts from `32 + (KeyState << 2)` and adds 3 for a release, and
/// Windows Terminal sets the same three bits on its release code
/// (`_windowsButtonToXEncoding`). termlens sent a bare 3, so an
/// application saw ctrl go down with the button and come up without it
/// (#701).
///
/// One program, four modes in turn. Each marker is written after its mode
/// is set and after the read before it returned, so waiting for it is
/// waiting for both.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console drops typed control characters from U+0080 to U+009F on Server 2025, and the UTF-8 encoding writes column 100 as one (#978)"
)]
fn a_release_keeps_the_modifier_keys_in_every_encoding() -> termlens::Result<()> {
    use termlens::MouseButton;

    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(120, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1000h",
            "LEGACY ",
            "--read-hex",
            "12",
            "NL",
            "--raw",
            r"\e[?1015h",
            "URXVT ",
            "--read-hex",
            "18",
            "NL",
            "--raw",
            r"\e[?1015l\e[?1005h",
            "UTF8 ",
            "--read-hex",
            "14",
            "NL",
            "--raw",
            r"\e[?1005l\e[?1002h",
            "DRAG ",
            "--read-hex",
            "18",
            " WIRE-EOF",
            "--wait",
        ],
    )?;

    // ctrl + left: press 32 + 16, release 32 + 16 + 3.
    t.wait_until(|s| s.contains("LEGACY"))?;
    t.click_with(MouseButton::Left.ctrl(), 4, 2)?;
    // shift + alt + left, in decimal: press 32 + 12, release 32 + 12 + 3.
    t.wait_until(|s| s.contains("URXVT"))?;
    t.click_with(MouseButton::Left.shift().alt(), 4, 2)?;
    // ctrl + shift + left past column 94, where UTF-8 writes the column as
    // two bytes: press 32 + 20, release 32 + 20 + 3.
    t.wait_until(|s| s.contains("UTF8"))?;
    t.click_with(MouseButton::Left.ctrl().shift(), 100, 3)?;
    // shift + left, dragged one cell: press 32 + 4, motion 32 + 4 + 32,
    // release 32 + 4 + 3.
    t.wait_until(|s| s.contains("DRAG"))?;
    t.drag(MouseButton::Left.shift(), 1, 1, 2, 1)?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;
    let screen = t.screen();

    // All four rows in one comparison, so a failure shows every encoding.
    let wire: Vec<String> = (0..4)
        .map(|row| screen.row_text(row).trim_end().to_owned())
        .collect();
    assert_eq!(
        wire,
        [
            "LEGACY 1b5b4d3025231b5b4d332523",
            "URXVT 1b5b34343b353b334d1b5b34373b353b334d",
            "UTF8 1b5b4d34c285241b5b4d37c28524",
            "DRAG 1b5b4d2422221b5b4d4423221b5b4d272322 WIRE-EOF",
        ]
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// With no extended encoding enabled, a click past column 222 is refused,
/// and the message says the legacy form is in force because nothing else
/// was enabled — not that the application selected it (#640).
#[test]
fn the_legacy_limit_names_the_encodings_that_would_reach_past_it() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(240, 6)
            .timeout(Duration::from_secs(10)),
        &["--raw-mode", "--csi", "?1000h", "READY", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    let err = t.click(229, 2).expect_err("the legacy form stops at 222");
    let message = err.to_string();
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(!message.contains("selected"), "{message}");
    assert!(message.contains("?1015"), "{message}");
    assert!(message.contains("?1006"), "{message}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// X10 mode (`?9`) reports a press as the button alone, with no key state,
/// and reports no wheel at all — xterm's `EmitButtonCode` and
/// `EditorButton`. termlens sent the modifier bits and the wheel (#642).
#[test]
fn x10_reports_the_button_alone_and_never_the_wheel() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--csi",
            "?9h",
            "READY",
            "--read-hex",
            "6",
            " WIRE-EOF",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    let err = t
        .scroll(4, 2, termlens::Scroll::Up)
        .expect_err("X10 reports no wheel");
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(err.to_string().contains("X10"), "unhelpful: {err}");
    let err = t
        .scroll_with(termlens::Scroll::Down.ctrl(), 4, 2)
        .expect_err("nor a modified one");
    assert!(matches!(err, Error::Input { .. }), "got: {err}");

    // Ctrl is dropped: the button byte is 32 + 0, not 32 + 16.
    t.click_with(termlens::MouseButton::Left.ctrl(), 4, 2)?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;
    let wire = t.screen().row_text(0);
    assert!(
        wire.contains("READY1b5b4d202523 WIRE-EOF"),
        "expected ESC [ M 0x20 0x25 0x23, got: {wire}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A drag is refused under X10, where there is no release to report —
/// the same standard `click` applies to "no tracking at all".
#[test]
fn drag_is_refused_when_the_mode_cannot_express_it() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["--csi", "?9h", "READY", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    let err = t
        .drag(termlens::MouseButton::Left, 1, 1, 4, 4)
        .expect_err("X10 reports presses only");
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(err.to_string().contains("X10"), "unhelpful: {err}");

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A hover, a press, a step of a drag and a release, each its own call, in
/// each of the four encodings (#789). One program reads the wire for each
/// encoding in turn, its marker written after its mode is set. A motion
/// with no button is code 35 (3 + 32), with the left button held 32, and
/// with ctrl+left held 48: the held press's modifiers ride on it, as they
/// do on `drag`'s motions. The release is the encoding's own, 3 plus the
/// modifier bits outside SGR and the button with a final `m` in it.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console drops typed control characters from U+0080 to U+009F on Server 2025, and the UTF-8 encoding writes column 100 as one (#978)"
)]
fn mouse_moves_presses_and_releases_in_every_encoding() -> termlens::Result<()> {
    use termlens::{MouseButton, MouseChord};

    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(120, 24)
            .timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1003h",
            "LEGACY ",
            "--read-hex",
            "24",
            "NL",
            "--raw",
            r"\e[?1015h",
            "URXVT ",
            "--read-hex",
            "36",
            "NL",
            "--raw",
            r"\e[?1015l\e[?1005h",
            "UTF8 ",
            "--read-hex",
            "28",
            "NL",
            "--raw",
            r"\e[?1005l\e[?1006h",
            "SGR ",
            "--read-hex",
            "40",
            " WIRE-EOF",
            "--wait",
        ],
    )?;
    // A hover, then a press there, a step right and the release.
    let gesture = |t: &mut Terminal, button: MouseChord, col: u16, row: u16| {
        t.mouse_move(col, row)?;
        t.mouse_down(button, col, row)?;
        t.mouse_move(col + 1, row)?;
        t.mouse_up(button, col + 1, row)
    };
    t.wait_until(|s| s.contains("LEGACY"))?;
    gesture(&mut t, MouseButton::Left.into(), 4, 2)?;
    t.wait_until(|s| s.contains("URXVT"))?;
    gesture(&mut t, MouseButton::Left.into(), 4, 2)?;
    // Past column 94, where UTF-8 writes a coordinate as two bytes.
    t.wait_until(|s| s.contains("UTF8"))?;
    gesture(&mut t, MouseButton::Left.into(), 100, 3)?;
    t.wait_until(|s| s.contains("SGR"))?;
    gesture(&mut t, MouseButton::Left.ctrl(), 4, 2)?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;
    let screen = t.screen();

    // All four rows in one comparison, so a failure shows every encoding.
    let wire: Vec<String> = (0..4)
        .map(|row| screen.row_text(row).trim_end().to_owned())
        .collect();
    assert_eq!(
        wire,
        [
            "LEGACY 1b5b4d4325231b5b4d2025231b5b4d4026231b5b4d232623",
            "URXVT 1b5b36373b353b334d1b5b33323b353b334d1b5b36343b363b334d1b5b33353b363b334d",
            "UTF8 1b5b4d43c285241b5b4d20c285241b5b4d40c286241b5b4d23c28624",
            "SGR 1b5b3c33353b353b334d1b5b3c31363b353b334d1b5b3c34383b363b334d\
             1b5b3c31363b363b336d WIRE-EOF",
        ]
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Which tracking mode carries which of the three (#789): X10 (`?9`) a
/// press, the button alone, and neither a motion nor a release; `?1000` a
/// press and a release and no motion, a button held or not; `?1002` motion
/// only while a button is held; `?1003` motion with none. Each refusal is
/// a typed error naming the mode, and it sends nothing: the wire holds only
/// what was allowed, mode by mode.
///
/// In each mode the refusals come before the call that completes the
/// program's read: past it, the program moves on to the next mode, and a
/// refusal made then would meet that mode instead.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console can keep the last of several inputs back until more is typed (#978)"
)]
fn each_tracking_mode_carries_only_the_mouse_events_it_reports() -> termlens::Result<()> {
    use termlens::MouseButton;

    let refused = |result: termlens::Result<()>, mentions: &str| match result {
        Err(Error::Input { message, .. }) => {
            assert!(
                message.contains(mentions),
                "not naming {mentions}: {message}"
            );
        }
        other => panic!("expected Error::Input naming {mentions}, got {other:?}"),
    };
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?9h",
            "X10 ",
            "--read-hex",
            "6",
            "NL",
            "--raw",
            r"\e[?9l\e[?1000h",
            "VT200 ",
            "--read-hex",
            "12",
            "NL",
            "--raw",
            r"\e[?1000l\e[?1002h",
            "BUTTON ",
            "--read-hex",
            "24",
            "NL",
            "--raw",
            r"\e[?1002l\e[?1003h",
            "ANY ",
            "--read-hex",
            "12",
            " WIRE-EOF",
            "--wait",
        ],
    )?;

    t.wait_until(|s| s.contains("X10"))?;
    refused(t.mouse_move(4, 2), "X10");
    refused(t.mouse_up(MouseButton::Left, 4, 2), "X10");
    // Ctrl is dropped: X10 reports the button alone.
    t.mouse_down(MouseButton::Left.ctrl(), 4, 2)?;

    t.wait_until(|s| s.contains("VT200"))?;
    t.mouse_down(MouseButton::Left, 4, 2)?;
    refused(t.mouse_move(5, 2), "?1000");
    t.mouse_up(MouseButton::Left, 4, 2)?;

    // A move is refused with no button held, carried with one, and
    // refused again once it is released.
    t.wait_until(|s| s.contains("BUTTON"))?;
    refused(t.mouse_move(5, 2), "?1003");
    t.mouse_down(MouseButton::Left, 4, 2)?;
    t.mouse_move(5, 2)?;
    t.mouse_up(MouseButton::Left, 5, 2)?;
    refused(t.mouse_move(6, 2), "?1003");
    t.mouse_down(MouseButton::Left, 6, 2)?;

    // Released here, under ?1003, and then a move with none held.
    t.wait_until(|s| s.contains("ANY"))?;
    refused(t.mouse_move(80, 2), "outside the 80x24 grid");
    t.mouse_up(MouseButton::Left, 6, 2)?;
    t.mouse_move(7, 2)?;

    t.wait_until(|s| s.contains("WIRE-EOF"))?;
    let screen = t.screen();
    let wire: Vec<String> = (0..4)
        .map(|row| screen.row_text(row).trim_end().to_owned())
        .collect();
    assert_eq!(
        wire,
        [
            "X10 1b5b4d202523",
            "VT200 1b5b4d2025231b5b4d232523",
            "BUTTON 1b5b4d2025231b5b4d4026231b5b4d2326231b5b4d202723",
            "ANY 1b5b4d2327231b5b4d432823 WIRE-EOF",
        ]
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// With the left and the right button held together, a motion reports the
/// left one, whichever went down first, as xterm reports the
/// lowest-numbered button it holds (`FirstBitN` in its `button.c`). The
/// one pressed last was reported, so the step after a right press made
/// while the left was held went out as `34`, a right-button drag. Once the
/// left is released, the right is the one held, and the motion says so.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console can keep the last of several inputs back until more is typed (#978)"
)]
fn a_motion_with_two_buttons_held_reports_the_lower_one() -> termlens::Result<()> {
    use termlens::MouseButton::{Left, Right};

    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--raw",
            r"\e[?1002h\e[?1006h",
            "LR ",
            "--read",
            "46",
            "NL",
            "RL ",
            "--read",
            "56",
            " WIRE-EOF",
            "--wait",
        ],
    )?;
    t.wait_until(|s| s.contains("LR"))?;
    t.mouse_down(Left, 4, 2)?;
    t.mouse_down(Right, 5, 2)?;
    t.mouse_move(6, 2)?;
    t.mouse_up(Right, 6, 2)?;
    t.mouse_up(Left, 6, 2)?;
    t.wait_until(|s| s.contains("RL"))?;
    t.mouse_down(Right, 4, 2)?;
    t.mouse_down(Left, 5, 2)?;
    t.mouse_move(6, 2)?;
    t.mouse_up(Left, 6, 2)?;
    t.mouse_move(7, 2)?;
    t.mouse_up(Right, 7, 2)?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;

    let screen = t.screen();
    let wire: Vec<String> = (0..2)
        .map(|row| screen.row_text(row).trim_end().to_owned())
        .collect();
    assert_eq!(
        wire,
        [
            "LR E[<0;5;3ME[<2;6;3ME[<32;7;3ME[<2;7;3mE[<0;7;3m",
            "RL E[<2;5;3ME[<0;6;3ME[<32;7;3ME[<0;7;3mE[<34;8;3ME[<2;8;3m WIRE-EOF",
        ]
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A press, a move to each cell on the way and a release send what `drag`
/// sends, with nothing else held and with another button held. `drag`
/// looked at no button but its own, so with the left held a right drag
/// reported `34`, a right-button motion, where xterm and the separate calls
/// report the lower-numbered button that is down (#963).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console can keep the last of several inputs back until more is typed (#978)"
)]
fn a_drag_sends_what_its_separate_calls_send() -> termlens::Result<()> {
    use termlens::MouseButton::{Left, Middle, Right};
    use termlens::MouseChord;

    let cases: [(Option<MouseChord>, MouseChord, &str); 6] = [
        (None, Left.into(), "E[<0;3;3ME[<32;4;3ME[<32;5;3ME[<0;5;3m"),
        (
            None,
            Right.ctrl(),
            "E[<18;3;3ME[<50;4;3ME[<50;5;3ME[<18;5;3m",
        ),
        (
            Some(Left.into()),
            Right.into(),
            "E[<2;3;3ME[<32;4;3ME[<32;5;3ME[<2;5;3m",
        ),
        // The dragged button is the lower one.
        (
            Some(Right.into()),
            Middle.into(),
            "E[<1;3;3ME[<33;4;3ME[<33;5;3ME[<1;5;3m",
        ),
        // The motions carry the modifiers of the button they report.
        (
            Some(Middle.shift()),
            Right.ctrl(),
            "E[<18;3;3ME[<37;4;3ME[<37;5;3ME[<18;5;3m",
        ),
        // The button held is the one dragged: pressed again as written.
        (
            Some(Left.shift()),
            Left.into(),
            "E[<0;3;3ME[<32;4;3ME[<32;5;3ME[<0;5;3m",
        ),
    ];
    for (held, dragged, wire) in cases {
        let at = format!("{held:?} held, {dragged:?} dragged");
        let count = wire.len().to_string();
        // The press of the button held is 9 bytes.
        let skip = held.map_or("0", |_| "9");
        let mut t = util::spawn_emit(
            Terminal::builder().timeout(Duration::from_secs(10)),
            &[
                "--raw-mode",
                "--raw",
                r"\e[?1002h\e[?1006h",
                "READY",
                "--skip",
                skip,
                "NL",
                "--read",
                &count,
                "NL",
                "--read",
                &count,
                " WIRE-EOF",
                "--wait",
            ],
        )?;
        t.wait_until(|s| s.contains("READY"))?;
        if let Some(button) = held {
            t.mouse_down(button, 1, 1)?;
        }
        t.drag(dragged, 2, 2, 4, 2)?;
        t.mouse_down(dragged, 2, 2)?;
        t.mouse_move(3, 2)?;
        t.mouse_move(4, 2)?;
        t.mouse_up(dragged, 4, 2)?;
        t.wait_until(|s| s.contains("WIRE-EOF"))?;

        let screen = t.screen();
        assert_eq!(screen.row_text(1).trim_end(), wire, "drag, {at}");
        assert_eq!(
            screen.row_text(2).trim_end(),
            format!("{wire} WIRE-EOF"),
            "by hand, {at}"
        );
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success(), "{at}");
    }
    Ok(())
}

/// With no tracking mode in force, a move, a press and a release are each
/// refused as `click` is: bytes the application never asked for would be
/// read as keys.
#[test]
fn mouse_moves_presses_and_releases_need_mouse_tracking() -> termlens::Result<()> {
    use termlens::MouseButton;

    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["READY", "--wait"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;
    for result in [
        t.mouse_move(1, 1),
        t.mouse_down(MouseButton::Left, 1, 1),
        t.mouse_up(MouseButton::Left, 1, 1),
    ] {
        match result {
            Err(Error::Input { message, .. }) => {
                assert!(message.contains("not enabled mouse tracking"), "{message}");
            }
            other => panic!("expected Error::Input, got {other:?}"),
        }
    }
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// crossterm reads the three as it reads a real terminal's: a hover as
/// `Moved`, a move with the left button held as `Drag`, and the press and
/// release around it. A hover highlight could only be tested before with
/// hand-written SGR bytes (#789).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn crossterm_reads_a_hover_and_a_drag_driven_by_hand() -> termlens::Result<()> {
    use termlens::MouseButton;

    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;
    t.mouse_move(10, 5)?;
    t.wait_frame(|s| s.contains("last: mouse:moved:10,5"))?;
    t.mouse_down(MouseButton::Left, 10, 5)?;
    t.wait_frame(|s| s.contains("last: mouse:down:10,5"))?;
    t.mouse_move(12, 5)?;
    t.wait_frame(|s| s.contains("last: mouse:drag:12,5"))?;
    t.mouse_up(MouseButton::Left, 12, 5)?;
    t.wait_frame(|s| s.contains("last: mouse:up:12,5"))?;

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Whether this is a Windows console that does not say that a program with
/// crossterm asks for the mouse, and does not tell it of the focus. The one of
/// Windows Server 2022, build 20348, does neither, and the one of Windows
/// Server 2025, build 26100, does both. Those in between were not tried.
fn may_keep_mouse_and_focus_from_crossterm() -> bool {
    if !cfg!(all(windows, not(newer_conpty))) {
        return false;
    }
    // `Microsoft Windows [Version 10.0.20348.6019]`
    let ver = std::process::Command::new("cmd")
        .args(["/d", "/c", "ver"])
        .output()
        .expect("cmd runs");
    let ver = String::from_utf8_lossy(&ver.stdout).into_owned();
    let build = ver.split('.').nth(2).and_then(|build| build.parse().ok());
    let build: u32 = build.unwrap_or_else(|| panic!("no build number in {ver:?}"));
    build < 26100
}

/// `form-echo`, which lists with `--mouse` every event that it hears, in a
/// window so wide that the list stays on its row.
fn spawn_mouse_log() -> termlens::Result<Terminal> {
    Terminal::builder()
        .size(300, 24)
        .timeout(Duration::from_secs(10))
        .env_clear()
        .args(["--mouse"])
        .spawn(util::fixture_bin("form-echo"))
}

/// The list, which is the last thing that a frame draws.
fn heard(s: &termlens::Screen) -> Option<String> {
    let list = s.row_text(6);
    Some(list.trim_end().strip_prefix("heard:")?.trim().to_owned())
}

/// A program with crossterm has the mouse on Windows as well, with either
/// console. There crossterm asks for it with a console call, and the console
/// passes that on to termlens as a mode of its own: `?1003` alone, where
/// crossterm writes three modes elsewhere. Windows' own console does so since
/// Windows Server 2025. The one before it says nothing, and takes a report in
/// all the same (#978).
#[test]
fn a_program_with_crossterm_hears_the_mouse() -> termlens::Result<()> {
    use termlens::{MouseButton, MouseMode};

    let mut t = spawn_mouse_log()?;
    let s = t.wait_until(|s| heard(s).is_some())?;
    let click = "down:left:10,5 up:left:10,5";
    if s.mouse_mode() == MouseMode::None && may_keep_mouse_and_focus_from_crossterm() {
        let err = t.click(10, 5).expect_err("the console said nothing of it");
        assert!(matches!(err, Error::Input { .. }), "got: {err}");
        t.send_str("\x1b[<0;11;6M\x1b[<0;11;6m")?;
        t.wait_until(|s| heard(s).is_some_and(|all| all == click))?;
        t.send(Key::Esc)?;
        assert!(t.wait_exit()?.success());
        return Ok(());
    }
    assert_eq!(s.mouse_mode(), MouseMode::AnyMotion, "{s}");
    let asked_for: Vec<_> = s.mouse_modes().iter().collect();
    if cfg!(windows) {
        assert_eq!(asked_for, [MouseMode::AnyMotion], "{s}");
    } else {
        let all = [
            MouseMode::PressRelease,
            MouseMode::ButtonMotion,
            MouseMode::AnyMotion,
        ];
        assert_eq!(asked_for, all, "{s}");
    }

    t.click(10, 5)?;
    t.wait_until(|s| heard(s).is_some_and(|all| all == click))?;
    t.scroll(3, 2, Scroll::Up)?;
    let s = t.wait_until(|s| heard(s).is_some_and(|all| all.ends_with("scrollup:3,2")))?;
    let before = heard(&s).expect("the wait found it");

    // One report for each cell on the way goes out. A Windows console puts
    // those together that the program has not read yet, and so a drag may
    // have its last cell only.
    t.drag(MouseButton::Left, 2, 2, 5, 2)?;
    let s = t.wait_until(|s| heard(s).is_some_and(|all| all.ends_with("up:left:5,2")))?;
    let all = heard(&s).expect("the wait found it");
    let drag = all.strip_prefix(&before).expect("the list only grows");
    let drag: Vec<_> = drag.split_whitespace().collect();
    assert_eq!(drag.first(), Some(&"down:left:2,2"), "{s}");
    let on_the_way = ["drag:left:3,2", "drag:left:4,2", "drag:left:5,2"];
    if cfg!(windows) {
        assert_eq!(drag.get(drag.len() - 2), on_the_way.last(), "{s}");
    } else {
        assert_eq!(drag[1..drag.len() - 1], on_the_way, "{s}");
    }

    // A step at a time, each waited for, it has every cell there too.
    let mut all = all;
    let mut step = |t: &mut Terminal, event: &str| -> termlens::Result<()> {
        all = format!("{all} {event}");
        t.wait_until(|s| heard(s).is_some_and(|now| now == all))?;
        Ok(())
    };
    t.mouse_down(MouseButton::Left, 2, 3)?;
    step(&mut t, "down:left:2,3")?;
    for col in [3, 4] {
        t.mouse_move(col, 3)?;
        step(&mut t, &format!("drag:left:{col},3"))?;
    }
    t.mouse_up(MouseButton::Left, 4, 3)?;
    step(&mut t, "up:left:4,3")?;

    // F3 switches the mouse off, and the program goes on.
    t.send(Key::F(3))?;
    let s = t.wait_until(|s| s.contains("mouse: off"))?;
    assert_eq!(s.mouse_mode(), MouseMode::None, "{s}");
    assert!(s.mouse_modes().is_empty(), "{s}");
    let err = t.click(10, 5).expect_err("the program has given it back");
    assert!(matches!(err, Error::Input { .. }), "got: {err}");

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A test finds the mouse still on behind a program that ends without giving
/// it back, on Windows as well (#978).
#[test]
fn a_crash_leaves_the_mouse_of_a_program_with_crossterm_on() -> termlens::Result<()> {
    let mut t = spawn_mouse_log()?;
    let running = t.wait_until(|s| heard(s).is_some())?.mouse_mode();
    // F4 ends it as a crash does.
    t.send(Key::F(4))?;
    assert_eq!(t.wait_exit()?.code(), Some(101));
    assert_eq!(t.screen().mouse_mode(), running, "{}", t.screen());
    Ok(())
}

#[test]
fn arrows_follow_the_apps_cursor_key_mode() -> termlens::Result<()> {
    // The program enables DECCKM (CSI ?1 h), reads 3 bytes, reports them,
    // then disables it and reads again — one terminal, both modes.
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "--csi",
            "?1h",
            "APP ",
            "got:",
            "--read",
            "3",
            " ",
            "--csi",
            "?1l",
            "NORM ",
            "got:",
            "--read",
            "3",
            "--wait",
        ],
    )?;

    t.wait_until(|s| s.contains("APP"))?;
    t.send(Key::Up)?;
    t.wait_until(|s| s.contains("got:EOA"))?;

    t.wait_until(|s| s.contains("NORM"))?;
    t.send(Key::Up)?;
    t.wait_until(|s| s.contains("got:E[A"))?;

    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

#[test]
fn clicking_without_mouse_tracking_is_a_typed_error() -> termlens::Result<()> {
    // hello-tui never enables mouse tracking.
    let mut t = Terminal::builder()
        .size(80, 24)
        .timeout(Duration::from_secs(10))
        .env_clear()
        .spawn(util::fixture_bin("hello-tui"))?;
    t.wait_until(|s| s.contains("╯"))?;

    let err = t.click(1, 1).unwrap_err();
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(err.to_string().contains("mouse tracking"), "{err}");

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A reset of any tracking mode turns reporting off, whichever mode is in
/// force, as xterm does (`really_set_mousemode` in its `charproc.c`) and as
/// `Screen::mouse_mode` says. After `?1002h ?1000l`, or `?9h ?1000l`, the
/// mode stayed and `click` typed a report at an application a terminal
/// would have sent nothing (#693). A reset of `?1001`, highlight tracking,
/// does the same, though termlens implements no more of that mode (#962).
#[test]
fn a_reset_of_another_tracking_mode_turns_reporting_off() -> termlens::Result<()> {
    use termlens::MouseMode;
    for (set, reset, in_force) in [
        ("?1002h", "?1000l", MouseMode::ButtonMotion),
        ("?9h", "?1000l", MouseMode::Press),
        ("?1000h", "?1001l", MouseMode::PressRelease),
    ] {
        let mut t = util::spawn_emit(
            Terminal::builder()
                .size(40, 4)
                .timeout(Duration::from_secs(10)),
            &[
                "--raw-mode",
                "--csi",
                set,
                "ON",
                "--wait",
                "--csi",
                reset,
                "OFF",
                "--wait",
            ],
        )?;
        t.wait_until(|s| s.contains("ON") && s.mouse_mode() == in_force)?;
        t.send(Key::Enter)?;
        // `OFF` follows the reset in the stream, so the reset has been seen.
        t.wait_until(|s| s.contains("OFF"))?;
        let s = t.screen();
        assert_eq!(s.mouse_mode(), MouseMode::None, "after {set} {reset}: {s}");
        // The set empties with it: xterm then holds no tracking mode, and
        // DECRQM reports none set (#832).
        assert!(s.mouse_modes().is_empty(), "after {set} {reset}: {s}");
        let err = t
            .click(1, 1)
            .expect_err("a terminal with reporting off sends nothing");
        assert!(
            matches!(err, Error::Input { .. }),
            "after {set} {reset}: {err}"
        );
        // The refusal does not say no `h` was seen: one was.
        let message = err.to_string();
        assert!(message.contains("mouse tracking"), "{message}");
        assert!(message.contains("turned off"), "{message}");
        assert!(!message.contains("h was seen"), "{message}");
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }
    Ok(())
}

/// A real terminal cannot report a click outside its window. Off-grid
/// coordinates used to encode and send anyway (and at `u16::MAX` the SGR
/// path wrapped or panicked). Refuse with the position and the grid size
/// at the time of the call — including after a shrink `resize`.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn mouse_events_outside_the_grid_are_refused() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .size(20, 5)
        .timeout(Duration::from_secs(10))
        .env_clear()
        .spawn(util::fixture_bin("form-echo"))?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    // Bottom-right cell is in bounds; one past each edge is not.
    t.click(19, 4)?;
    t.wait_frame(|s| s.contains("last: mouse:up:19,4"))?;

    for (col, row) in [(20u16, 0), (0, 5), (20, 5), (9999, 9999)] {
        let err = t.click(col, row).expect_err("off-grid click");
        assert!(matches!(err, Error::Input { .. }), "got: {err}");
        let msg = err.to_string();
        assert!(msg.contains(&format!("({col}, {row})")), "{msg}");
        assert!(msg.contains("20x5"), "size at call time: {msg}");
    }

    let err = t.scroll(20, 0, Scroll::Up).expect_err("off-grid scroll");
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(err.to_string().contains("20x5"), "{err}");

    let err = t
        .drag(termlens::MouseButton::Left, 0, 0, 20, 0)
        .expect_err("off-grid drag endpoint");
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    assert!(err.to_string().contains("(20, 0)"), "{err}");
    assert!(err.to_string().contains("20x5"), "{err}");

    // After a shrink, a coordinate that was valid earlier must name the
    // *new* size — otherwise the error reads as a mystery. Wide enough for
    // the fixture's acknowledgement to fit on its row, and still excluding
    // (19, 4) on both axes.
    t.resize(18, 4)?;
    // Wait for the application to have handled the SIGWINCH before sending
    // it anything: a keystroke arriving in the same instant as the resize
    // can be lost by crossterm's event reader — see `Terminal::resize`. The
    // stress workflow found this at 8 threads on its first iteration, and it
    // reproduced locally about one run in forty. `wait_frame` is the right
    // wait: a resize advances the frame cursor, so only a frame drawn after
    // it can satisfy this.
    t.wait_frame(|s| s.contains("last: resize:18x4"))?;
    let err = t.click(19, 4).expect_err("pre-resize coordinate");
    assert!(matches!(err, Error::Input { .. }), "got: {err}");
    let msg = err.to_string();
    assert!(msg.contains("(19, 4)"), "{msg}");
    assert!(msg.contains("18x4"), "post-resize size: {msg}");
    assert!(!msg.contains("20x5"), "must not report the old size: {msg}");

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Both focus states, through crossterm's own event stream. Before this the
/// unfocused branch of a UI was not merely unasserted, it was **unreachable**
/// — no input existed that could enter it, so the code never ran.
///
/// It waits for the screen and not for a frame, so that it says what Windows'
/// own console does as well.
#[test]
fn focus_events_reach_the_application_in_both_directions() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    let ready = t.wait_until(|s| s.contains("form-echo ready") && s.contains("window: focused"))?;
    // The application asked for focus reporting, and a test can see that it
    // did before trying to deliver one. A window starts focused, which is why
    // the other branch needed an event.
    assert!(ready.focus_events(), "form-echo enables mode 1004");

    if !may_keep_mouse_and_focus_from_crossterm() {
        t.focus_out()?;
        t.wait_until(|s| s.contains("window: unfocused") && s.contains("last: focus:lost"))?;

        t.focus_in()?;
        t.wait_until(|s| s.contains("window: focused") && s.contains("last: focus:gained"))?;
    }

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Focus events are refused when the application never asked for them, the
/// same contract `click` has for mouse tracking — feeding an application
/// events it did not request is not what a terminal does, and the bytes
/// would be misparsed as keys.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console turns focus reporting on for itself, so focus_events() is true from the first byte (#149)"
)]
fn focus_events_are_refused_without_mode_1004() -> termlens::Result<()> {
    // hello-tui enables the alternate screen and nothing else.
    let mut t = Terminal::builder()
        .size(80, 24)
        .timeout(Duration::from_secs(10))
        .env_clear()
        .spawn(util::fixture_bin("hello-tui"))?;
    t.wait_until(|s| s.contains("╯"))?;
    assert!(!t.screen().focus_events());

    for err in [t.focus_in().unwrap_err(), t.focus_out().unwrap_err()] {
        assert!(matches!(err, Error::Input { .. }), "got: {err}");
        assert!(err.to_string().contains("focus reporting"), "{err}");
        assert!(err.to_string().contains("1004"), "{err}");
    }

    t.send(Key::Char('q'))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Typed input to a child that is gone is an error the test can handle,
/// not a panic and not silence. `write_or_panic` used to make this the one
/// failure that could only reach a test by aborting it.
#[test]
fn typed_input_to_a_departed_child_is_a_typed_error() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["bye"],
    )?;
    assert!(t.wait_exit()?.success());

    let err = t.send(Key::Enter).unwrap_err();
    assert!(matches!(err, Error::Write { .. }), "got: {err}");
    // The screen travels with it, like a timeout's.
    assert!(err.screen().is_some_and(|s| s.contains("bye")), "{err}");
    assert!(err.to_string().contains("Enter"), "{err}");

    // Same contract for the other two.
    assert!(matches!(t.send_str("x"), Err(Error::Write { .. })));
    assert!(matches!(t.paste("x"), Err(Error::Write { .. })));
    Ok(())
}

/// A mouse click at a departed child names the child, not the tracking
/// mode. The old order asked "did it enable mouse tracking?" first, which
/// a child that has exited necessarily has not — so the answer was always
/// technically true and never the reason.
#[test]
fn a_mouse_click_at_a_departed_child_blames_the_child() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["bye"],
    )?;
    assert!(t.wait_exit()?.success());

    for err in [
        t.click(1, 1).unwrap_err(),
        t.scroll(1, 1, Scroll::Up).unwrap_err(),
        t.drag(termlens::MouseButton::Left, 1, 1, 2, 2).unwrap_err(),
    ] {
        assert!(matches!(err, Error::Write { .. }), "got: {err}");
        assert!(
            !err.to_string().contains("mouse tracking"),
            "must not blame the tracking mode: {err}"
        );
        assert!(err.to_string().contains("the program has ended"), "{err}");
    }
    Ok(())
}

/// Refusing the write is ours, not the OS's, and that is the point: a raw
/// write to a closed terminal fails with EIO on macOS and *succeeds* on
/// Linux. This test failed on Linux and passed on macOS before `send`
/// gained the liveness check, which is exactly the split it exists to
/// close — a keystroke silently swallowed on one runner and reported on the
/// other.
#[test]
fn a_departed_child_is_refused_identically_on_every_platform() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["bye"],
    )?;
    assert!(t.wait_exit()?.success());
    // Not "the write failed" — the terminal is closed, so there is nothing
    // to write to, and that verdict is reached before any syscall.
    let err = t.send_str("swallowed?").unwrap_err();
    assert!(
        err.to_string().contains("the program has ended"),
        "the refusal must say that nobody is there, not an OS errno: {err}"
    );
    Ok(())
}

/// The other half of the contract: a child that is *alive* but has not read
/// yet is not a failure. The bytes sit in the terminal's input queue
/// exactly as they would on a real terminal, and the write succeeded.
#[test]
fn typed_input_to_a_live_child_that_has_not_read_yet_succeeds() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &["READY", "--sleep", "400ms", " got:", "--echo-line"],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    // Sent while the child is sleeping, well before its read. Enter, not a
    // bare LF: ConPTY's cooked input ends a line at CR. In one call, as
    // nothing shows that the text has arrived before the child reads it, and
    // Windows' own console can keep the last of several inputs in a row back
    // until more is typed (#978).
    t.send_str("pending\r")?;
    t.wait_until(|s| s.contains("got:pending"))?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// `send_after` delays, then sends — and the delay is real, which is the
/// whole mechanism: it exists to put this write and the previous one in
/// separate reads.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn send_after_delays_then_delivers() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    let at = Instant::now();
    t.send_after(Duration::from_millis(120), Key::Char('z'))?;
    let waited = at.elapsed();
    assert!(
        waited >= Duration::from_millis(120),
        "the delay must actually happen: {waited:?}"
    );
    t.wait_frame(|s| s.contains("input: z"))?;

    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// With nothing following in the same read, the `Esc` stands alone and is
/// decoded as an `Esc` rather than half an `Alt` chord — form-echo quits on
/// it, which makes that unmistakable. The follow-up key then has nowhere to
/// go, and saying so is exactly what a separated write means for a fixture
/// that exits on `Esc`.
///
/// The byte-level identity behind the hazard is pinned in `keys.rs`. That a
/// key right behind an `Esc` keeps its distance by itself is the next test.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn a_separated_esc_is_decoded_as_an_esc() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;

    t.send(Key::Esc)?;
    assert!(
        t.wait_exit()?.success(),
        "an Esc with nothing behind it is an Esc"
    );

    // And the key that would have merged with it now reports that it could
    // not be delivered, rather than vanishing.
    assert!(
        matches!(
            t.send_after(Duration::from_millis(10), Key::Char('j')),
            Err(Error::Write { .. })
        ),
        "the follow-up key must not vanish silently"
    );
    Ok(())
}

/// What is typed behind an Esc leaves it alone. Read in one go, an Esc and
/// End are an Esc and the text `[F` to crossterm, an Esc and a letter are one
/// Alt chord, and two Esc are one. That happened to 4 to 18 of 100 pairs.
///
/// `--recent` shows the last two events, so a pair that was read as anything
/// else never comes up.
#[test]
fn an_esc_and_the_key_behind_it_are_two_keys() -> termlens::Result<()> {
    follows_an_esc(&[
        ("end", |t| t.send(Key::End)),
        ("char:j", |t| t.send(Key::Char('j'))),
        ("esc", |t| t.send(Key::Esc)),
        ("char:z", |t| t.send_str("z")),
    ])
}

/// The same for what is not a key. All three begin with an ESC of their own.
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "the console that ships with Windows Server 2022 passes on neither the mouse nor the focus"
)]
fn a_paste_the_mouse_or_the_focus_behind_an_esc_leaves_it_alone() -> termlens::Result<()> {
    follows_an_esc(&[
        // Crossterm reports no paste as one event on Windows (#978).
        #[cfg(not(windows))]
        ("paste:4", |t| t.paste("four")),
        ("focus:lost", |t| t.focus_out()),
        ("mouse:moved:3,2", |t| t.mouse_move(3, 2)),
    ])
}

type Typed = fn(&mut Terminal) -> termlens::Result<()>;

/// Types an Esc and each of these behind it, and waits until the program has
/// heard the two.
fn follows_an_esc(inputs: &[(&str, Typed)]) -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .timeout(Duration::from_secs(10))
        .arg("--recent")
        .spawn(util::fixture_bin("form-echo"))?;
    t.wait_until(|s| s.contains("form-echo ready"))?;
    // Only Linux says when the Esc has been read. Elsewhere a pair takes the
    // 50 ms that termlens leaves at the most.
    let rounds = if cfg!(target_os = "linux") { 50 } else { 5 };
    for _ in 0..rounds {
        for (name, input) in inputs {
            t.send(Key::Esc)?;
            input(&mut t)?;
            t.wait_until(|s| s.contains(&format!("recent: esc {name}")))?;
        }
    }
    Ok(())
}

/// `Key::Tab` was the one key variant no integration test sent (#456). Its
/// byte is pinned in `keys.rs`'s encoding table, but nothing drove it down
/// a real PTY — and Tab is how nearly every TUI moves focus, so it is among
/// the first keys a termlens test is written around.
///
/// This pins the byte on the wire, where a changed encoding shows up as
/// something other than `09` rather than as a timeout.
#[test]
fn tab_arrives_as_the_ht_byte() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder().timeout(Duration::from_secs(10)),
        &[
            "--raw-mode",
            "READY",
            "--read-hex",
            "1",
            " WIRE-EOF",
            "--wait-for",
            "QUIT",
        ],
    )?;
    t.wait_until(|s| s.contains("READY"))?;

    // No padding behind it for a Tab that sends nothing: Windows' own console
    // can keep the last of several inputs in a row back until more is typed
    // (#978), which would be the QUIT below.
    t.send(Key::Tab)?;
    t.wait_until(|s| s.contains("WIRE-EOF"))?;

    let wire = t.screen().row_text(0);
    assert!(
        wire.contains("09 WIRE-EOF") || wire.ends_with("09 WIRE-EOF"),
        "expected HT (09), got: {wire}"
    );
    t.send_str("QUIT\n")?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The same key, decoded: an application parsing its input with crossterm
/// names what arrived as a Tab, not as some other key that happens to share
/// a byte (#456).
#[test]
#[cfg_attr(
    all(windows, not(newer_conpty)),
    ignore = "Windows' own console closes a DEC 2026 bracket before the content it wrapped, so no frame holds what was drawn (#149)"
)]
fn tab_is_decoded_as_tab() -> termlens::Result<()> {
    let mut t = spawn_form_echo()?;
    t.wait_frame(|s| s.contains("form-echo ready"))?;
    t.send(Key::Tab)?;
    t.wait_frame(|s| s.contains("last: tab"))?;
    // BackTab is the one it would be confused with, and it has a name of
    // its own; the two must not collapse into one.
    t.send(Key::BackTab)?;
    t.wait_frame(|s| s.contains("last: backtab"))?;
    t.send(Key::Esc)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Where the input side meets the tab-stop machinery, which neither this
/// file nor `tabs.rs` covered (#456): `tabs.rs` tests `HT` an application
/// *emits*, and every test here sends keys to programs that do not echo.
///
/// A Tab typed into a program reading a cooked line is echoed by the line
/// discipline as `HT`, and the emulator lands it on the next tab stop — so
/// the character after it sits at column 8, the first default stop, and
/// the cells in between are blank rather than holding the byte.
#[test]
#[cfg_attr(
    windows,
    ignore = "a Windows console echoes a typed tab as spaces (#978)"
)]
fn a_typed_tab_is_echoed_onto_the_next_tab_stop() -> termlens::Result<()> {
    let mut t = util::spawn_emit(
        Terminal::builder()
            .size(40, 4)
            .timeout(Duration::from_secs(10)),
        // `NL` after READY, so the echo starts a row of its own at column 0
        // and the tab stop it lands on is the first one, not whichever is
        // next after the marker. The pause between the two is the program
        // being slow to move to its input line: the release stress run for
        // 0.11.3 caught this test typing between the marker and the newline
        // (ubuntu, 8 threads, iteration 3), so the echoes of `a` and the Tab
        // landed on the marker's row and the newline swallowed the tab stop.
        // With the pause, a wait that returns on the marker alone fails every
        // time instead of once in a few hundred.
        &["READY", "--sleep", "300ms", "NL", "--echo-line"],
    )?;
    // The last thing painted before typing is the newline, not the marker
    // itself: the cursor on row 1 is what says the input line is ready.
    t.wait_until(|s| s.contains("READY") && s.cursor().0 == 1)?;

    t.send_str("a")?;
    t.send(Key::Tab)?;
    t.send_str("b")?;
    // The line discipline echoes as the keys arrive, before the line is
    // complete; waiting on the `b` waits on the echo, not on the program.
    t.wait_until(|s| s.row_text(1).trim_end().ends_with('b'))?;

    let s = t.screen();
    let row = 1;
    assert_eq!(
        s.cell(row, 0).map(|c| c.contents()),
        Some("a"),
        "{}",
        s.with_styles()
    );
    assert_eq!(
        s.cell(row, 8).map(|c| c.contents()),
        Some("b"),
        "a typed Tab must land the next character on column 8: {}",
        s.with_styles()
    );
    for col in 1..8 {
        assert_eq!(
            s.cell(row, col).map(|c| c.contents()),
            Some(""),
            "column {col} is the gap the tab stop jumped, not the byte: {}",
            s.with_styles()
        );
    }
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A line typed at a prompt is edited by the terminal driver, a character
/// at a time (#924). Without `IUTF8` on the PTY, which UTF-8 terminals set
/// as they open one, the driver takes each byte for a character: Backspace
/// after `é` took the second of its two bytes, the screen looked right, and
/// the program read a line that is not UTF-8. On Linux Ctrl-W stopped at
/// each accent, and Ctrl-U cleared a column of the prompt for each.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_line_prompt_is_edited_by_whole_characters() -> termlens::Result<()> {
    let mut t = Terminal::builder()
        .size(132, 30)
        .timeout(Duration::from_secs(10))
        .args([
            "-c",
            "stty -a; while :; do printf 'name? '; read -r line; printf 'read: '; \
             printf %s \"$line\" | od -An -tx1 | tr -d ' \\n'; echo ' in hex'; done",
        ])
        .spawn("sh")?;
    for (round, (text, erase, more, line)) in [
        ("aé", Key::Backspace, "b", "ab"),
        ("a漢", Key::Backspace, "b", "ab"),
        ("x résumé", Key::Ctrl('w'), "y", "x y"),
        ("né", Key::Ctrl('u'), "y", "y"),
    ]
    .into_iter()
    .enumerate()
    {
        t.wait_until(|s| s.text().matches("name?").count() == round + 1)?;
        if round == 0 {
            let settings = t.screen().text();
            assert!(
                settings.split([' ', ';', '\n']).any(|word| word == "iutf8"),
                "{settings}"
            );
        }
        t.send_str(text)?;
        t.send(erase)?;
        t.send_str(more)?;
        t.send(Key::Enter)?;
        t.wait_until(|s| s.text().matches("in hex").count() == round + 1)?;

        let shown = t.screen().text();
        let hex: String = line.bytes().map(|b| format!("{b:02x}")).collect();
        let read = shown.lines().rfind(|row| row.starts_with("read:"));
        assert_eq!(
            read.map(str::trim_end),
            Some(format!("read: {hex} in hex").as_str()),
            "{text:?}, then {erase:?} and {more:?}:\n{shown}"
        );
        // The driver erases a column for a character, so a wide one leaves
        // half of itself behind, here as in any terminal.
        if !text.contains('漢') {
            let prompt = format!("name? {line}");
            assert!(shown.lines().any(|row| row.trim_end() == prompt), "{shown}");
        }
    }
    Ok(())
}
