//! What real programs send: the sequences that the description of their
//! terminal gives them, and those that they try without asking. termlens
//! carries each one here out, so a screen after it has an empty
//! `Screen::unsupported`.

use super::vt100::Vt100Emulator;
use super::Emulator as _;
use crate::Screen;

/// A screen of `cols` by `rows` after `reads`, one after the other.
fn after(cols: u16, rows: u16, reads: &[&[u8]]) -> Screen {
    let mut emu = Vt100Emulator::new(rows, cols, 20, crate::graphics::DEFAULT_CAPTURE, false);
    for read in reads {
        let mut at = 0;
        while at < read.len() {
            at += emu.process(&read[at..]).consumed;
        }
    }
    emu.snapshot()
}

/// The screen after `stream`, which is the same wherever a read ends: fed
/// whole, in two reads cut at every place, and a byte at a time.
fn screen(cols: u16, rows: u16, stream: &str) -> Screen {
    let bytes = stream.as_bytes();
    let whole = after(cols, rows, &[bytes]);
    for cut in 1..bytes.len() {
        let (start, end) = bytes.split_at(cut);
        assert_eq!(
            after(cols, rows, &[start, end]),
            whole,
            "{stream:?} cut at {cut}"
        );
    }
    let bytewise: Vec<&[u8]> = bytes.chunks(1).collect();
    assert_eq!(
        after(cols, rows, &bytewise),
        whole,
        "{stream:?} a byte at a time"
    );
    whole
}

/// A program puts the title of the window aside before it sets its own, and
/// gives it back when it ends.
#[test]
fn a_program_gives_the_title_back() {
    for (start, end) in [
        // Every curses program, by `smcup` and `rmcup`.
        ("\x1b[?1049h\x1b[22;0;0t", "\x1b[?1049l\x1b[23;0;0t"),
        // vim, by `t_ST` and `t_RT` of its own.
        ("\x1b[22;2t\x1b[22;1t", "\x1b[23;2t\x1b[23;1t"),
    ] {
        let stream = format!("\x1b]0;~/project\x07{start}\x1b]2;a.txt - VIM\x07text{end}");
        let s = screen(20, 4, &stream);
        assert_eq!(s.title(), "~/project", "{stream:?}");
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
    }
    // A form that no terminal takes for it is listed, and does nothing.
    for other in ["22;3t", "22:0t", "22;0 t", "?22;0t"] {
        let s = screen(
            20,
            4,
            &format!("\x1b]2;a\x07\x1b[{other}\x1b]2;b\x07\x1b[23t"),
        );
        assert_eq!(s.unsupported(), [format!("^[[{other}").as_str()]);
        assert_eq!(s.title(), "b", "{other:?}");
    }
}
