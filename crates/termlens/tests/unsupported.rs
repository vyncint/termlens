//! `Screen::unsupported`: the sequences that asked for something termlens does
//! not have, so a test can tell a plausible-looking wrong grid from a right one
//! (#266).

use std::time::Duration;

use termlens::{CursorShape, Key, Terminal};

mod common;

fn emit(steps: &[&str]) -> termlens::Result<Terminal> {
    common::spawn_emit(
        Terminal::builder()
            .size(40, 4)
            .timeout(Duration::from_secs(10)),
        steps,
    )
}

fn shapes(t: &Terminal) -> Vec<String> {
    t.screen().unsupported().iter().map(str::to_owned).collect()
}

/// A sequence nobody honours is named, in the form the timeout messages
/// use, once however often it is sent.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn an_unimplemented_sequence_is_listed_once() -> termlens::Result<()> {
    let mut t = emit(&[
        "--csi", "?5h", "--csi", "?5h", "--esc", "6", "text", "--wait",
    ])?;
    t.wait_until(|s| s.contains("text"))?;
    assert_eq!(shapes(&t), ["^[[?5h", "^[6"]);
    // The view pins the whole record in one comparison (#330): the shapes
    // in order, and that nothing overflowed.
    let s = t.screen();
    assert_eq!(s.unsupported(), ["^[[?5h", "^[6"]);
    assert_eq!(s.unsupported().overflow(), 0);
    assert_eq!(s.unsupported().len(), 2);
    assert!(!s.unsupported().is_empty());
    assert!(s.unsupported().contains("^[6"));
    assert!(!s.unsupported().contains("^[[?5l"));
    assert_eq!(format!("{:?}", s.unsupported()), r#"["^[[?5h", "^[6"]"#);
    assert_eq!(
        s.unsupported().into_iter().collect::<Vec<_>>(),
        ["^[[?5h", "^[6"]
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// Everything termlens renders or answers itself is not "unsupported",
/// even though the backend declines it: the list means what its name says.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn an_application_using_only_what_is_implemented_reports_nothing() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e(0lqk\e(B\eH\e[3g\e[4h\e[4l\e[!p\e[2 q\e[?1004h\e[?2026h\e[?2026l\e[?1000h",
        "--raw",
        r"\e]8;;http://a/\e\\link\e]8;;\e\\\e[31mred\e[0m",
        " DONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(shapes(&t), Vec::<String>::new(), "{}", t.screen());
    // The one-line pin for "nothing unsupported": an empty array compares
    // equal only when nothing was retained and nothing overflowed.
    assert_eq!(t.screen().unsupported(), [], "{}", t.screen());
    assert!(t.screen().unsupported().is_empty());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// `unsupported()` is right in both directions for two common shapes
/// (#625). A title with a `;` in it — a shell showing the command it runs —
/// is honoured, so it is not listed; and `CSI 4;2 h` locks the keyboard too,
/// which termlens does not do, so it is listed as `CSI 2;4 h` always was.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn a_semicolon_title_is_honoured_and_a_mode_list_is_judged_whole() -> termlens::Result<()> {
    let mut t = emit(&["--raw", r"\e]2;make; test\aok", " DONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(t.screen().title(), "make; test");
    assert_eq!(shapes(&t), Vec::<String>::new(), "{}", t.screen());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    let mut t = emit(&["x", "--csi", "4;2h", "--csi", "4l", " DONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(shapes(&t), ["^[[4;2h"], "{}", t.screen());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A DEC mode list that pairs one of vt100's own modes with one the tracker
/// keeps is not listed: every mode in it took effect (#829). One mode
/// nobody honours still puts its list on record.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn a_list_of_honoured_modes_is_not_listed() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[?2004;1004h\e[?25;2026h\e[?2026l\e[?7;25h\e[?1;1015h\e[?1049;1004h",
        "DONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    assert!(s.bracketed_paste() && s.focus_events(), "{s}");
    assert!(s.application_cursor() && s.alternate_screen(), "{s}");
    assert_eq!(shapes(&t), Vec::<String>::new(), "{s}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    let mut t = emit(&["--raw", r"\e[?25;69h", "DONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(shapes(&t), ["^[[?25;69h"], "{}", t.screen());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The cursor strings of `xterm-256color`'s terminfo entry, which an
/// ncurses program sends when it calls `curs_set`, list nothing: `cnorm`
/// is `CSI ? 12 l`, `CSI ? 25 h` and `cvvis` is `CSI ? 12;25 h`. Mode 12
/// starts and stops the blinking of the cursor, and the screen reports it
/// (#933).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn the_cursor_strings_of_terminfo_are_not_listed() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e[1 q\e[?12l\e[?25h",
        "cnorm",
        "--wait",
        "--raw",
        r"\e[?25l\e[?12;25h",
        "cvvis",
        "--wait",
    ])?;
    for (string, blink) in [("cnorm", false), ("cvvis", true)] {
        t.wait_until(|s| s.contains(string))?;
        let s = t.screen();
        assert_eq!(s.cursor_blink(), Some(blink), "{string}: {s}");
        assert_eq!(s.cursor_shape(), CursorShape::Block, "{string}: {s}");
        assert!(s.cursor_visible(), "{string}: {s}");
        assert_eq!(s.unsupported(), [], "{string}: {s}");
        t.send(Key::Enter)?;
    }
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A `DCS`, `APC`, `PM` or `SOS` string nothing carried out is listed by its
/// introducer and the start of its content. A program that brackets its
/// frames with the older synchronized update, or wraps its output for a
/// tmux that is not there, had an empty list (#934).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn a_string_nothing_carried_out_is_listed() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\eP=1s\e\\frame\eP=2s\e\\\ePtmux;\e\e[1mwrapped\e\\\e^abc\e\\",
        " DONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(
        t.screen().unsupported(),
        ["^[P=1s", "^[P=2s", "^[Ptmux;", "^[^abc"],
        "{}",
        t.screen()
    );
    assert!(t.screen().contains("framewrapped DONE"), "{}", t.screen());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The overflow counts distinct shapes: past the 32 retained, a shape sent
/// three times counts once, and so does one SGR with two parameters nobody
/// models, which vt100 reports once for each (#828).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn the_overflow_counts_distinct_shapes() -> termlens::Result<()> {
    let mut stream: String = (40..72u16).map(|mode| format!(r"\e[{mode}h")).collect();
    stream.push_str(r"\e[99h\e[99h\e[99h\e[51;53m");
    let mut t = emit(&["--raw", &stream, "DONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    assert_eq!(s.unsupported().len(), 32, "{s}");
    assert_eq!(s.unsupported().overflow(), 2, "{s}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A visual bell is a different event from an audible one, whether it is one
/// sequence or, as from `tput flash` for xterm, colours that are swapped for a
/// moment. A request to resize the window is recorded rather than honoured.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn a_visual_bell_and_a_resize_request_are_observable() -> termlens::Result<()> {
    let flashes = ["--esc", "g", "--csi", "?5h", "--csi", "?5l"];
    let request = ["--csi", "8;10;60t", "DONE", "--wait"];
    let mut t = emit(&[&flashes[..], &request].concat())?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    assert_eq!(s.visual_bells(), 2, "{s}");
    assert_eq!(s.bells(), 0, "a flash is not a beep: {s}");
    assert_eq!(shapes(&t), ["^[[?5h", "^[[8;10;60t"]);
    assert_eq!(s.size(), (40, 4), "the grid is the test's to size: {s}");
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The record keeps 32 distinct shapes and counts the rest, so a stream
/// that invents thousands cannot grow a snapshot.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn the_record_is_bounded() -> termlens::Result<()> {
    let mut stream = String::new();
    for mode in 40..80u16 {
        stream.push_str(&format!(r"\e[{mode}h"));
    }
    let mut t = emit(&["--raw", &stream, "DONE", "--wait"])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    let unsupported = s.unsupported();
    assert_eq!(unsupported.len(), 32, "{s}");
    assert_eq!(unsupported.overflow(), 8, "{s}");
    assert_eq!(unsupported.iter().next(), Some("^[[40h"));
    // Overflow is part of the record: a view that dropped shapes is not
    // empty and does not equal the list of what it kept.
    assert!(!unsupported.is_empty());
    let kept: Vec<&str> = unsupported.iter().collect();
    assert_ne!(unsupported, kept.as_slice(), "8 shapes were dropped");
    let debug = format!("{unsupported:?}");
    assert!(debug.ends_with("] (+8 more)"), "{debug}");
    assert!(
        !unsupported.contains("^[[79h"),
        "a shape past the bound is counted, not findable"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// #320: blink, conceal and strikethrough are *implemented*, and naming
/// their SGR contradicted the cell on the same `Screen` — `Style::blink` said
/// the cell blinks while `unsupported()` said `^[[5m` was dropped. It also
/// made the natural check impossible: `assert!(s.unsupported().is_empty())`
/// could never pass for an application that blinks or strikes through.
///
/// Measured against 0.10.1 by `termlens-demo` driving a real ratatui
/// application, which is where the defect was found.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn blink_conceal_and_strikethrough_are_not_named_as_unimplemented() -> termlens::Result<()> {
    // On and off.
    for param in [5u16, 6, 8, 9, 25, 28, 29] {
        let mut t = emit(&["--csi", &format!("{param}m"), "text", "--wait"])?;
        t.wait_until(|s| s.contains("text"))?;
        assert_eq!(
            shapes(&t),
            Vec::<String>::new(),
            "^[[{param}m is carried out, so nothing is unimplemented"
        );
        t.send(Key::Enter)?;
        assert!(t.wait_exit()?.success());
    }

    // And the attribute really is on the cell — the half that makes the
    // above a fix rather than silence.
    let mut t = emit(&["--csi", "5m", "--csi", "9m", "marked", "--wait"])?;
    t.wait_until(|s| s.contains("marked"))?;
    let s = t.screen();
    let style = *s.cell(0, 0).expect("the cell").style();
    assert!(style.blink && style.strikethrough, "{style:?}");
    assert!(s.unsupported().is_empty(), "{:?}", shapes(&t));
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// #392: `OSC 4`, `OSC 10` and `OSC 11` set as well as ask, and only the
/// question is answered or named elsewhere — so a palette, foreground or
/// background *set* belongs in this record, where an exemption keyed on the
/// number alone used to hide it, while the `?` forms still do not appear:
/// `10;?` and `11;?` are answered and `4;n;?` is named in a timeout.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn a_colour_set_is_named_but_its_query_is_not() -> termlens::Result<()> {
    let mut t = emit(&[
        "--raw",
        r"\e]4;1;rgb:ff/00/00\x07\e]10;#ff0000\x07\e]11;#00ff00\x07",
        " DONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    let s = t.screen();
    assert_eq!(
        shapes(&t),
        ["^[]4;1;rgb:ff/00/00", "^[]10;#ff0000", "^[]11;#00ff00"],
        "{s}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    let mut t = emit(&[
        "--raw",
        r"\e]10;?\x07\e]11;?\x07\e]4;1;?\x07",
        " DONE",
        "--wait",
    ])?;
    t.wait_until(|s| s.contains("DONE"))?;
    assert_eq!(shapes(&t), Vec::<String>::new(), "{}", t.screen());
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// The other half of #320: an SGR nobody models is still named, such as `53`,
/// a line above the text. `59` appeared in the original report alongside the
/// four false ones. It takes the colour of underlines back, which nothing has
/// set, so it changes nothing, and is not named: a program made with ratatui
/// sends it in every frame.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn an_sgr_nobody_models_is_still_named() -> termlens::Result<()> {
    let mut t = emit(&["--csi", "59m", "text", "--wait", "--csi", "53m", "--wait"])?;
    t.wait_until(|s| s.contains("text"))?;
    assert_eq!(shapes(&t), [] as [String; 0]);
    t.send(Key::Enter)?;
    t.wait_until(|s| !s.unsupported().is_empty())?;
    assert_eq!(shapes(&t), ["^[[53m"]);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A mixed SGR is reported whole, and this test says which parameter keeps
/// it in the record.
///
/// `^[[5;53m` holds one parameter that is carried out (`5`, blink) and one
/// that is not (`53`). Dropping the sequence because *some* of it is
/// implemented would hide the gap, so the rule is all-or-nothing per
/// sequence: one parameter nobody honours keeps the whole shape.
///
/// `^[[1;5;31m` is not named: bold, red *and* blink all reach the cell. It
/// was named once, and ncurses writes that shape (`ESC[0;5m`, `ESC[0;8m`)
/// for every blinking or hidden field (#754).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn a_mixed_sgr_is_named_by_the_parameter_nobody_models() -> termlens::Result<()> {
    let mut t = emit(&["--csi", "5;53m", "text", "--wait"])?;
    t.wait_until(|s| s.contains("text"))?;
    let s = t.screen();
    assert_eq!(shapes(&t), ["^[[5;53m"], "53 keeps it: {s}");
    assert!(
        s.cell(0, 0).expect("the cell").style().blink,
        "and 5 still reached the cell: {s}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());

    // Everything here was applied, so nothing is named.
    let mut t = emit(&["--csi", "1;5;31m", "text", "--wait"])?;
    t.wait_until(|s| s.contains("text"))?;
    let s = t.screen();
    let style = *s.cell(0, 0).expect("the cell").style();
    assert!(style.bold && style.blink, "all three applied: {style:?}");
    assert_eq!(
        shapes(&t),
        [] as [String; 0],
        "each parameter is honoured by one parser or the other: {s}"
    );
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// A control other than SGR with a colon among its numbers is left out and
/// listed. `CSI 2:3 H` moved the cursor to row 2 (#997).
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn a_control_with_a_colon_is_left_out_and_listed() -> termlens::Result<()> {
    let mut t = emit(&[
        "ab", "--csi", "2:3H", "c", "--csi", "2:J", "--csi", "3:1b", "done", "--wait",
    ])?;
    t.wait_until(|s| s.contains("done"))?;
    assert_eq!(t.screen().row_text(0).trim_end(), "abcdone");
    assert_eq!(shapes(&t), ["^[[2:3H", "^[[2:J", "^[[3:1b"]);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}

/// An entry shows what the application wrote: a parameter it left empty
/// is listed empty, not as the 0 vte reads it as (#827), and a 0 it wrote
/// is listed as one.
#[test]
#[cfg_attr(
    windows,
    ignore = "ConPTY renders what it implements and drops the rest before termlens sees a byte, so the record there is the console's, not the application's (#149)"
)]
fn an_empty_parameter_is_listed_as_written() -> termlens::Result<()> {
    let mut t = emit(&[
        "--csi", "9;t", "--csi", ";5h", "--csi", "2;h", "--csi", "9;0t", "done", "--wait",
    ])?;
    t.wait_until(|s| s.contains("done"))?;
    assert_eq!(shapes(&t), ["^[[9;t", "^[[;5h", "^[[2;h", "^[[9;0t"]);
    t.send(Key::Enter)?;
    assert!(t.wait_exit()?.success());
    Ok(())
}
