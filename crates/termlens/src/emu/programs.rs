//! What real programs send: the sequences that the description of their
//! terminal gives them, and those that they try without asking. termlens
//! carries each one here out, so a screen after it has an empty
//! `Screen::unsupported`.

use super::vt100::Vt100Emulator;
use super::{Emulator as _, ModeState};
use crate::vt::upstream::Numbers;
use crate::{Color, Screen, Style};

/// A terminal of `cols` by `rows` after `reads`, one after the other.
fn fed(cols: u16, rows: u16, reads: &[&[u8]]) -> Vt100Emulator {
    let mut emu = Vt100Emulator::new(rows, cols, 20, crate::graphics::DEFAULT_CAPTURE, false);
    for read in reads {
        let mut at = 0;
        while at < read.len() {
            at += emu.process(&read[at..]).consumed;
        }
    }
    emu
}

/// Its screen.
fn after(cols: u16, rows: u16, reads: &[&[u8]]) -> Screen {
    fed(cols, rows, reads).snapshot()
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

/// A program may switch off what was never on, and ask for a default that
/// nothing has changed. That is how it is anyway, so the list stays empty.
/// The strings of the terminals are those of `terminfo`, word for word.
#[test]
fn a_program_may_ask_for_what_there_is_anyway() {
    for (who, stream) in [
        // ratatui, at the end of every frame.
        ("ratatui", "\x1b[39m\x1b[49m\x1b[59m\x1b[0m"),
        // At the end, each: programs written with crossterm, vim, Neovim.
        ("PopKeyboardEnhancementFlags", "\x1b[<1u"),
        ("vim", "\x1b[>4;m"),
        ("nvim", "\x1b[>4;0m"),
        // `tput init`, `tput reset` and every program that calls them.
        ("xterm-256color, rs1", "\x1bc\x1b]104\x07"),
        (
            "xterm-256color, is2 and rs2",
            "\x1b[!p\x1b[?3;4l\x1b[4l\x1b>",
        ),
        ("xterm-kitty, rs1", "\x1b]\x1b\\\x1bc"),
        ("vt100, rs2", "\x1b<\x1b>\x1b[?3;4;5l\x1b[?7;8h\x1b[r"),
        ("vt220, is2", "\x1b[?7h\x1b[>\x1b[?1l\x1b F\x1b[?4l"),
        ("dtterm, is2", "\x1b F\x1b>\x1b[?1l\x1b[?7h\x1b[?45l"),
        (
            "rxvt, rs1",
            "\x1b>\x1b[1;3;4;5;6l\x1b[?7h\x1b[m\x1b[r\x1b[2J\x1b[H",
        ),
        (
            "rxvt-unicode, is2",
            "\x1b[r\x1b[m\x1b[2J\x1b[?7;25h\x1b[?1;3;4;5;6;9;66;1000;1001;1049l\x1b[4l",
        ),
        // `curs_set(1)` of a curses program.
        ("tmux-256color, cnorm", "\x1b[34h\x1b[?25h"),
        ("linux, cnorm", "\x1b[?25h\x1b[?0c"),
        // The end of a style, of the keys with Meta, of text for a printer.
        ("ansi, sgr0", "\x1b[0;10m"),
        ("vte, Rmol", "\x1b[55m"),
        ("mintty, rsupm", "\x1b[75m"),
        ("xterm-256color, rmm", "\x1b[?1034l"),
        ("foot, rmm", "\x1b[?1036h\x1b[?1034l"),
        ("xterm-256color, mc4", "\x1b[4i"),
        ("vt320, mc4", "\x1b[?4i"),
        ("vt420, mgc", "\x1b[?69l"),
        ("foot, Cr", "\x1b]112\x1b\\"),
        // The end of a status line, which has text in between.
        ("vt320, fsl and dsl", "\x1b[$}\x1b[0$~"),
    ] {
        let s = screen(20, 4, &format!("{stream}ready"));
        assert!(s.unsupported().is_empty(), "{who}: {:?}", s.unsupported());
        assert!(s.contains("ready"), "{who}: {s}");
    }
}

/// One thing each, asked for in another way than it is, and as it is. The
/// first is on the list, as it was written, and the second is not.
#[test]
fn what_a_program_switches_on_is_listed_and_off_is_not() {
    for (on, off) in [
        // Another font, letters as wide as they are, a frame, a line above,
        // a colour of the underline, lines at an ideogram, raised text.
        ("[11m", "[10m"),
        ("[26m", "[50m"),
        ("[51m", "[54m"),
        ("[53m", "[55m"),
        ("[58;5;1m", "[59m"),
        ("[60m", "[65m"),
        ("[73m", "[75m"),
        ("[1;53;4m", "[1;55;59;4m"),
        // The ANSI modes: a locked keyboard, an echo by the terminal, a
        // cursor that is hard to miss.
        ("[2h", "[2l"),
        ("[12l", "[12h"),
        ("[34l", "[34h"),
        ("[1;3;4;20h", "[1;3;4;20l"),
        // In a list each mode counts, and so does one that is no mode.
        ("[?3;25h", "[?3;25l"),
        ("[?69;2l", "[?69;25l"),
        ("[?3;l", "[?3l"),
        ("[?l", "[?7;1046h"),
        ("[?1070l", "[?1070h"),
        // Keys with their modifiers. The arrows have them, the others not.
        ("[>4;1m", "[>4m"),
        ("[>4;2m", "[>4;0m"),
        ("[>4;2m", "[>4;m"),
        ("[>0;1m", "[>m"),
        ("[>1;0m", "[>1;m"),
        ("[>2;1m", "[>2;2m"),
        ("[>2;0m", "[>2m"),
        ("[>7;1m", "[>7;0m"),
        ("[>8m", "[>7m"),
        ("[>n", "[>4n"),
        ("[>2n", "[>4;2n"),
        ("[>4;1f", "[>4;0f"),
        ("[>8f", "[>f"),
        // kitty's: set, taken back, put aside and added to.
        ("[>1u", "[<u"),
        ("[>5u", "[<3u"),
        ("[>1u", "[>u"),
        ("[=1u", "[=u"),
        ("[=5;1u", "[=0;1u"),
        ("[=5;2u", "[=5;3u"),
        // Cells that an erase spares, a status line, lights, a printer, the
        // cursor of the Linux console.
        ("[1\"q", "[\"q"),
        ("[1\"q", "[2\"q"),
        ("[1$}", "[$}"),
        ("[2$~", "[0$~"),
        ("[1q", "[q"),
        ("[0;2q", "[0q"),
        ("[5i", "[4i"),
        ("[?5i", "[?4i"),
        ("[?6c", "[?c"),
        // A row of double width, text that is not in UTF-8, C1 controls in
        // an answer, guarded cells.
        (" G", " F"),
        ("#6", "#5"),
        ("%@", "%G"),
        ("V", "W"),
        ("9", "<"),
        // Colours of the palette, of bold text, of the cursor. And a command
        // with no number.
        ("]4;1;red\x07", "]104;1;2\x07"),
        ("]5;0;red\x07", "]105\x07"),
        ("]12;red\x07", "]112\x07"),
        ("]120\x07", "]119\x07"),
        ("];a\x07", "];\x07"),
    ] {
        let s = screen(20, 2, &format!("a\x1b{off}b"));
        assert_eq!(s.unsupported(), [], "{off:?}");
        assert!(s.contains("ab"), "{off:?}: {s}");
        let s = screen(20, 2, &format!("a\x1b{on}b\x1b{off}"));
        let listed = format!("^[{}", on.trim_end_matches('\x07'));
        assert_eq!(s.unsupported(), [listed.as_str()]);
        assert!(s.contains("ab"), "{on:?}: {s}");
    }
}

/// Of all private modes that xterm's `ctlseqs` has a set for, these resets are
/// on the list: each asks for something that termlens has not got. They are the
/// VT52 mode, Alt without an ESC, no alternate screen, and colours that all
/// sixel pictures share. Left out are 1020 to 1023, which a program can ask for
/// and not set.
#[test]
fn few_resets_of_xterms_private_modes_are_listed() {
    let modes = (1..=10)
        .chain([12, 13, 14, 18, 19, 25, 30, 35, 38])
        .chain(40..=47)
        .chain([66, 67, 69, 80, 95])
        .chain(1000..=1007)
        .chain([1010, 1011, 1014, 1015, 1016])
        .chain(1034..=1037)
        .chain(1039..=1053)
        .chain([1060, 1061, 1070])
        .chain(2001..=2006)
        .chain([8452]);
    let listed = |mode: &u16| {
        let reset = format!("\x1b[?{mode}l");
        !after(20, 2, &[reset.as_bytes()]).unsupported().is_empty()
    };
    let left: Vec<u16> = modes.filter(listed).collect();
    assert_eq!(left, [2, 1036, 1039, 1046, 1070]);
}

/// Text is underlined with one line, with two, or with a curly, dotted or
/// dashed one, and `Style` says that it is. Neovim sends `CSI 4:3 m`, and so
/// does crossterm for `Undercurled`. A form that no terminal knows does
/// nothing, and is listed.
#[test]
fn every_kind_of_underline_is_one() {
    for on in ["4", "21", "4:1", "4:2", "4:3", "4:4", "4:5", "1;4:3;31"] {
        for off in ["24", "4:0", "0", "", "1;4:0;3"] {
            let s = screen(10, 1, &format!("a\x1b[{on}mb\x1b[{off}mc"));
            let style = |col| s.cell(0, col).unwrap().style();
            let underlined = [0, 1, 2].map(|col| style(col).underline);
            assert_eq!(underlined, [false, true, false], "{on:?}, {off:?}");
            assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
        }
    }
    // The last of them counts, as in every terminal.
    let s = screen(10, 1, "\x1b[4;24;21;4:0;4:2mx");
    assert!(s.cell(0, 0).unwrap().style().underline);
    for other in ["4:6", "4:3:1", "21:1", "3:1", "24:1"] {
        let s = screen(10, 1, &format!("\x1b[{other}mx"));
        assert_eq!(*s.cell(0, 0).unwrap().style(), Style::default(), "{other}");
        assert_eq!(s.unsupported(), [format!("^[[{other}m").as_str()]);
    }
}

/// A flash is a visual bell. For xterm and many others, `flash()` of ncurses
/// and `tput flash` swap the colours of the whole screen for a moment, and for
/// screen and tmux they send `ESC g`. No cell shows swapped colours, so that
/// they were asked for stays in the list.
#[test]
fn a_flash_is_a_visual_bell() {
    for (stream, flashes) in [
        ("\x1bg", 1),
        ("\x1b[?5h\x1b[?5l", 1),
        ("\x1b[?5htext\x1b[2J\x1b[?5l", 1),
        ("\x1b[?5h\x1b[?5l\x1b[?5h\x1b[?5l", 2),
        ("\x1b[?25;5h\x1b[?5;25l", 1),
        // They are swapped or not, and cannot be so twice.
        ("\x1b[?5h\x1b[?5h\x1b[?5l", 1),
        ("\x1b[?5h\x1b[?5l\x1b[?5l", 1),
        // Swapped for good, or never, is no flash.
        ("\x1b[?5h", 0),
        ("\x1b[?5l", 0),
        ("\x1b[?5:1h\x1b[?5l", 0),
        ("\x1b[?5h\x1b[?5:1l", 0),
        // A reset ends them, and a soft one does not, as in xterm.
        ("\x1b[?5h\x1bc\x1b[?5l", 0),
        ("\x1b[?5h\x1b[!p\x1b[?5l", 1),
    ] {
        let bytes = stream.as_bytes();
        for cut in 0..bytes.len() {
            let s = after(10, 2, &[&bytes[..cut], &bytes[cut..]]);
            let bells = (s.visual_bells(), s.bells());
            assert_eq!(bells, (flashes, 0), "{stream:?}, cut at {cut}");
        }
    }
    let s = screen(10, 2, "\x1b[?5h\x1b[?5l");
    assert_eq!(s.unsupported(), ["^[[?5h"]);
}

/// `CSI a` moves the cursor to the right from where it is, and `CSI e` down.
/// Nothing scrolls, and the margins stop them in origin mode alone, as in
/// xterm (`CASE_HPR` and `CASE_VPR`, charproc.c 3958-3975).
#[test]
fn a_program_moves_the_cursor_from_where_it_is() {
    for (stream, at) in [
        ("ab\x1b[3a", (0, 5)),
        ("ab\x1b[a", (0, 3)),
        ("ab\x1b[0a", (0, 3)),
        ("ab\x1b[65535a", (0, 9)),
        ("ab\x1b[3e", (3, 2)),
        ("ab\x1b[e", (1, 2)),
        ("ab\x1b[0e", (1, 2)),
        ("ab\x1b[65535e", (4, 2)),
        // A wrap that was to come does not come any more.
        ("0123456789\x1b[a", (0, 9)),
        ("0123456789\x1b[2e", (2, 9)),
        ("0123456789\x1b[5;10H$\x1b[e", (4, 9)),
        // `CSI B` stops at the bottom margin, here the third row.
        ("\x1b[2;3r\x1b[9B", (2, 0)),
        ("\x1b[2;3r\x1b[9e", (4, 0)),
        ("\x1b[2;3r\x1b[2H\x1b[9e", (4, 0)),
        ("\x1b[2;3r\x1b[?6h\x1b[9e", (2, 0)),
        ("\x1b[2;4r\x1b[?6h\x1b[e", (2, 0)),
    ] {
        let s = screen(10, 5, &format!("{stream}X"));
        assert_eq!(s.find("X"), Some(at), "{stream:?}: {s}");
        assert!(s.scrollback_text().is_empty(), "{stream:?}");
        assert!(s.unsupported().is_empty(), "{stream:?}");
    }
}

/// In new line mode (`CSI 20 h`) a line feed goes to the start of the next row,
/// and so do VT and FF, which are line feeds to a terminal. `ESC D` goes straight
/// down as before.
#[test]
fn in_new_line_mode_a_line_feed_returns() {
    for (stream, text) in [
        ("ab\ncd", "ab\n  cd\n"),
        ("\x1b[20hab\ncd", "ab\ncd\n"),
        ("\x1b[20hab\x0bcd", "ab\ncd\n"),
        ("\x1b[20hab\x0ccd", "ab\ncd\n"),
        ("\x1b[20hab\r\ncd", "ab\ncd\n"),
        // As it is carried out inside another sequence.
        ("\x1b[20hab\x1b[1\nmcd", "ab\ncd\n"),
        ("\x1b[20hab\x1bDcd", "ab\n  cd\n"),
        ("\x1b[20hab\x1bEcd", "ab\ncd\n"),
        // At the bottom the screen scrolls, and a full row is no longer one
        // that goes on in the next.
        ("\x1b[20hab\ncd\nef\ngh", "cd\nef\ngh"),
        ("\x1b[20h0123456789\nx", "0123456789\nx\n"),
        // On and off, also in a list with others.
        ("\x1b[20h\x1b[20lab\ncd", "ab\n  cd\n"),
        ("\x1b[4;20hab\ncd", "ab\ncd\n"),
        ("\x1b[20h\x1b[20;4lab\ncd", "ab\n  cd\n"),
        // It is the terminal's, for both screens.
        ("\x1b[20h\x1b[?1049hab\ncd", "ab\ncd\n"),
        ("\x1b[?1049h\x1b[20h\x1b[?1049lab\ncd", "ab\ncd\n"),
        // A full reset ends it, and a soft one does not, as in xterm.
        ("\x1b[20h\x1bcab\ncd", "ab\n  cd\n"),
        ("\x1b[20h\x1b[!pab\ncd", "ab\ncd\n"),
    ] {
        let s = screen(10, 3, stream);
        assert_eq!(s.text(), text, "{stream:?}");
        assert!(s.unsupported().is_empty(), "{stream:?}");
    }
    // A number in another form, or of another list, is another mode.
    for other in ["?20h", "20:1h", ">20h"] {
        let s = screen(10, 3, &format!("\x1b[{other}ab\ncd"));
        assert_eq!(s.text(), "ab\n  cd\n", "{other}");
        assert_eq!(s.unsupported(), [format!("^[[{other}").as_str()]);
    }
}

/// `ESC # 8` fills the screen with an E in every cell, for a look at the
/// monitor. It ends the margins, origin mode and the attributes of the text,
/// but not its colours, as in xterm (`CASE_DECALN`, charproc.c 4833).
#[test]
fn the_test_picture_fills_the_screen() {
    let before = "one\r\n\x1b[2;3r\x1b[?6h\x1b[1;7;31;44m0123456789ab";
    let s = screen(10, 4, before);
    assert!(s.row_wrapped(1) && s.contains("ab"), "{s}");

    let s = screen(10, 4, &format!("{before}\x1b#8"));
    assert_eq!(s.text(), ["EEEEEEEEEE"; 4].join("\n"));
    for row in 0..4 {
        let style = |col| *s.cell(row, col).unwrap().style();
        assert!((0..10).all(|col| style(col) == Style::default()), "{row}");
        // The line that goes on in the third row still does.
        assert_eq!(s.row_wrapped(row), row == 1, "{row}");
    }
    assert_eq!((s.cursor().0, s.cursor().1), (0, 0));
    assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());

    // The fourth row is the last one again, and the whole screen scrolls.
    let s = screen(10, 4, &format!("{before}\x1b#8\x1b[4Hx\ny"));
    assert_eq!(s.text(), "EEEEEEEEEE\nEEEEEEEEEE\nxEEEEEEEEE\n y");
    assert_eq!(s.scrollback_text(), "EEEEEEEEEE");
    let style = s.cell(2, 0).unwrap().style();
    let colours = (Color::Indexed(1), Color::Indexed(4));
    assert_eq!((style.fg, style.bg), colours);
    assert!(!style.bold && !style.reverse, "{style:?}");

    // Nor does origin mode come back with the next margins.
    let s = screen(10, 4, &format!("{before}\x1b#8\x1b[3;4r\x1b[2Hx"));
    assert_eq!(s.find("x"), Some((1, 0)), "{s}");

    // What termlens answers is the same: the cursor counts from the first row.
    let emu = fed(10, 4, &[before.as_bytes(), b"\x1b#8\x1b[2;3H"]);
    assert_eq!(emu.reported_position(), (1, 2));
    assert_eq!(emu.mode_state(6), ModeState::Reset);

    // The screen behind stays as it is.
    for (there, back) in [("?1049h", "?1049l"), ("?47h", "?47l")] {
        let s = screen(10, 4, &format!("main\x1b[{there}\x1b#8\x1b[{back}"));
        assert_eq!(s.text(), "main\n\n\n", "{there}");
    }
    assert_eq!(screen(3, 1, "ab\x1b#8").text(), "EEE");
    // A wrap that was to come does not come any more.
    assert_eq!(screen(3, 2, "abc\x1b#8x").text(), "xEE\nEEE");
    // With another character in between it is another escape.
    let s = screen(10, 4, "a\x1b##8b");
    assert_eq!(s.text(), "ab\n\n\n");
    assert_eq!(s.unsupported(), ["^[##8"]);
}

/// Without line wrap a character that comes when the row is full takes the
/// place of the last one, as in xterm (`dotext`, charproc.c 7047-7151), and
/// no row is marked as wrapped. Ten columns have room for nine digits and
/// one more.
#[test]
fn without_line_wrap_the_last_column_is_written_again() {
    for (stream, text, cursor) in [
        ("\x1b[?7l123456789abc", "123456789c\n", (0, 9)),
        ("\x1b[?7l123456789abc\rx", "x23456789c\n", (0, 1)),
        ("\x1b[?7l123456789abc\r\nx", "123456789c\nx", (1, 1)),
        // Switched off for a moment, to draw the corner at the bottom right.
        (
            "\x1b[2;10H\x1b[?7lc\x1b[?7h\x1b[Hx",
            "x\n         c",
            (0, 1),
        ),
        // The wrap that is to come when the mode is switched stays to come:
        // xterm keeps a flag of its own for it, and looks at the mode when
        // the next character is there.
        ("123456789a\x1b[?7lb", "123456789b\n", (0, 9)),
        ("123456789a\x1b[?7l\x1b[?7hb", "123456789a\nb", (1, 1)),
        ("\x1b[?7l123456789ab\x1b[?7hc", "123456789b\nc", (1, 1)),
        // REP draws one after the other too.
        ("\x1b[?7l12345678a\x1b[9b", "12345678aa\n", (0, 9)),
        // A back tab keeps the wrap that is to come. The next character ends
        // it, and the row goes on from there.
        ("123456789a\x1b[?7l\x1b[2Zxyz", "xyz456789a\n", (0, 3)),
        ("123456789a\x1b[?7l\x1b[Zxyz", "12345678xz\n", (0, 9)),
        // In insert mode there is nothing behind the last column to move.
        (
            "abcdefghij\x1b[9G\x1b[4;20l\x1b[4h\x1b[?7lxyz",
            "abcdefghxz\n",
            (0, 9),
        ),
        // Both resets switch it on.
        ("\x1b[?7l\x1b[!p123456789ab", "123456789a\nb", (1, 1)),
        ("\x1b[?7l\x1bc123456789ab", "123456789a\nb", (1, 1)),
    ] {
        let s = screen(10, 2, stream);
        assert_eq!(s.text(), text, "{stream:?}");
        assert_eq!((s.cursor().0, s.cursor().1), cursor, "{stream:?}");
        assert_eq!(
            s.row_wrapped(0),
            cursor == (1, 1) && !stream.contains('\n'),
            "{stream:?}"
        );
    }
}

/// A character of two columns is not drawn where there is only one, and one
/// whose second half is drawn over leaves a blank in the colours in force.
#[test]
fn without_line_wrap_a_wide_character_needs_its_two_columns() {
    for (stream, text) in [
        ("\x1b[?7l12345678\u{6771}", "12345678\u{6771}"),
        ("\x1b[?7l123456789\u{6771}", "123456789"),
        ("\x1b[?7l123456789\u{6771}x", "123456789x"),
        ("\x1b[?7l123456789a\u{6771}", "123456789a"),
        ("\x1b[?7l12345678\u{6771}\u{6771}", "12345678\u{6771}"),
        ("\x1b[?7l12345678\u{6771}xy", "12345678 y"),
        // It ends the wrap that was to come, as in xterm.
        ("123456789a\x1b[?7l\u{6771}\x1b[?7hx", "123456789x"),
        // A mark has no column and joins the last character.
        ("\x1b[?7l123456789abe\u{301}", "123456789e\u{301}"),
        // So does one that belongs to a character without room, as in xterm.
        ("\x1b[?7l123456789a\u{6771}\u{301}", "123456789a\u{301}"),
        ("\x1b[?7l123456789\u{6771}\u{301}", "123456789\u{301}"),
        (
            "\x1b[?7l123456789a\u{1f469}\u{200d}\u{1f4bb}",
            "123456789a\u{200d}",
        ),
        ("\x1b[?7l123456789a\u{6771}\u{301}x", "123456789x"),
        ("123456789a\x1b[?7l\u{6771}\u{301}\x1b[?7hx", "123456789x"),
        // U+FE0F asks for an emoji of two columns. In the last one there is
        // no room for it, so the character stays as it was.
        (
            "\x1b[?7l12345678\u{26a0}\u{fe0f}",
            "12345678\u{26a0}\u{fe0f}",
        ),
        ("\x1b[?7l123456789\u{26a0}\u{fe0f}", "123456789\u{26a0}"),
        ("\x1b[?7l123456789\u{26a0}\u{fe0f}x", "123456789x"),
        ("\x1b[4h\x1b[?7l123456789\u{26a0}\u{fe0f}x", "123456789x"),
        ("\x1b[4h\x1b[?7l123456789\u{6771}x", "123456789x"),
    ] {
        let s = screen(10, 2, stream);
        assert_eq!(s.text(), format!("{text}\n"), "{stream:?}");
        assert!(!s.row_wrapped(0), "{stream:?}");
        assert!(s.unsupported().is_empty(), "{stream:?}");
    }
    let s = screen(10, 1, "\x1b[?7l12345678\x1b[7;41m\u{6771}\x1b[0;1;42mx");
    let half = s.cell(0, 8).unwrap();
    assert_eq!((half.contents(), half.style().bg), ("", Color::Indexed(2)));
    assert!(
        !half.style().reverse && !half.style().bold,
        "{:?}",
        half.style()
    );
    assert_eq!(s.cell(0, 9).unwrap().contents(), "x");
}

/// xterm's own way to draw text, one character at a time: the cursor never
/// leaves the last column, and a flag says that a wrap is to come.
struct Xterm {
    /// `'\0'` is the second half of a wide character.
    rows: Vec<Vec<char>>,
    row: usize,
    col: usize,
    do_wrap: bool,
    wraparound: bool,
}

impl Xterm {
    /// `WrapLine`, charproc.c 6966-6980.
    fn wrap_line(&mut self) {
        self.col = 0;
        if self.row + 1 < self.rows.len() {
            self.row += 1;
        } else {
            self.rows.remove(0);
            self.rows.push(vec![' '; self.rows[0].len()]);
        }
    }

    /// `dotext` with one character, charproc.c 7033-7172.
    fn draw(&mut self, c: char, width: usize) {
        let cols = self.rows[0].len();
        if std::mem::take(&mut self.do_wrap) && self.wraparound {
            self.wrap_line();
        }
        if self.col + width > cols {
            if !self.wraparound {
                return;
            }
            self.wrap_line();
        }
        let row = &mut self.rows[self.row];
        if row[self.col] == '\0' {
            row[self.col - 1] = ' ';
        }
        if row.get(self.col + width) == Some(&'\0') {
            row[self.col + width] = ' ';
        }
        row[self.col] = c;
        if width == 2 {
            row[self.col + 1] = '\0';
        }
        self.do_wrap = self.col + width == cols;
        self.col = (self.col + width).min(cols - 1);
    }

    fn text(&self) -> String {
        let rows = self.rows.iter().map(|row| {
            let text: String = row.iter().filter(|&&c| c != '\0').collect();
            text.trim_end().to_owned()
        });
        rows.collect::<Vec<_>>().join("\n")
    }
}

/// Whatever is written while line wrap is switched on and off, the screen is
/// the one that xterm's way to draw gives.
#[test]
fn line_wrap_on_and_off_draws_as_xterm_does() {
    for stream in 0..600 {
        let mut numbers = Numbers(stream);
        let (rows, cols) = numbers.size();
        let mut xterm = Xterm {
            rows: vec![vec![' '; cols.into()]; rows.into()],
            row: 0,
            col: 0,
            do_wrap: false,
            wraparound: true,
        };
        let mut sent = String::new();
        for _ in 0..30 {
            match numbers.below(9) {
                0 => {
                    sent.push_str("\x1b[?7l");
                    xterm.wraparound = false;
                }
                1 => {
                    sent.push_str("\x1b[?7h");
                    xterm.wraparound = true;
                }
                2 => {
                    sent.push('\u{6771}');
                    xterm.draw('\u{6771}', 2);
                }
                3 => {
                    let col = numbers.below(cols.into());
                    sent.push_str(&format!("\x1b[{}G", col + 1));
                    (xterm.col, xterm.do_wrap) = (col, false);
                }
                4 => {
                    // `TabToPrevStop`, tabs.c: the flag stays as it is.
                    sent.push_str("\x1b[Z");
                    xterm.col = xterm.col.saturating_sub(1) / 8 * 8;
                }
                _ => {
                    for _ in 0..1 + numbers.below(12) {
                        let c = char::from(b'a' + u8::try_from(numbers.below(26)).unwrap());
                        sent.push(c);
                        xterm.draw(c, 1);
                    }
                }
            }
        }
        let bytes = sent.as_bytes();
        let whole = after(cols, rows, &[bytes]);
        assert_eq!(whole.text(), xterm.text(), "{cols}x{rows}: {sent:?}");
        let cursor = (whole.cursor().0.into(), whole.cursor().1.into());
        assert_eq!(cursor, (xterm.row, xterm.col), "{cols}x{rows}: {sent:?}");
        assert_eq!(whole.line_wrap(), xterm.wraparound, "{sent:?}");
        let bytewise: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(after(cols, rows, &bytewise), whole, "{sent:?}");
    }
}

/// A program saves the cursor by three names, `ESC 7`, `CSI s` and
/// `CSI ? 1048 h`, and has it back by three. Each does all that the others do:
/// the place, the look of the text and its character set (#685).
#[test]
fn the_cursor_is_saved_by_any_of_its_names() {
    for save in ["\x1b7", "\x1b[s", "\x1b[?1048h", "\x1b[?2026;1048h"] {
        for restore in ["\x1b8", "\x1b[u", "\x1b[?1048l", "\x1b[?1048;2026l"] {
            let stream =
                format!("\x1b[2;3H\x1b[1;31m\x1b(0{save}\x1b[m\x1b(B\x1b[H\x1b[2Jq{restore}q");
            let s = screen(10, 3, &stream);
            assert_eq!(s.text(), "q\n  \u{2500}\n", "{stream:?}");
            assert_eq!(s.cursor(), (1, 3, true), "{stream:?}");
            let bold = |row, col| s.cell(row, col).unwrap().style().bold;
            assert_eq!((bold(0, 0), bold(1, 2)), (false, true), "{stream:?}");
            assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
        }
    }
}

/// With a number, a 0 as well, `CSI s` and `CSI u` are other sequences, which
/// termlens has not got, and so they are behind a private marker. The cursor
/// stays, and what was saved stays too.
#[test]
fn a_save_with_a_number_does_nothing() {
    for (other, listed) in [
        ("0s", "^[[0s"),
        ("000s", "^[[0s"),
        ("5s", "^[[5s"),
        ("1;5s", "^[[1;5s"),
        (";s", "^[[;s"),
        ("0;s", "^[[0;s"),
        ("0:0s", "^[[0:0s"),
        ("0u", "^[[0u"),
        ("1u", "^[[1u"),
        (";u", "^[[;u"),
        ("97;5u", "^[[97;5u"),
        // With an intermediate, in front of which the 0 is left out.
        ("0 s", "^[[ s"),
        ("0$s", "^[[$s"),
        // Modes that are saved, and the keys of kitty.
        ("?s", "^[[?s"),
        ("?0s", "^[[?s"),
        ("?1048s", "^[[?1048s"),
        (">1u", "^[[>1u"),
        ("=1u", "^[[=1u"),
        // Taken back, nothing is asked for.
        (">u", ""),
        ("=0u", ""),
        ("<u", ""),
        ("<0u", ""),
    ] {
        let stream = format!(
            "\x1b[2;3H\x1b[1m\x1b(0\x1b7\x1b[m\x1b(B\x1b[1;5H\x1b[{other}q\x1b[{other}\x1b8q"
        );
        let s = screen(10, 2, &stream);
        assert_eq!(s.text(), "    q\n  \u{2500}", "{other:?}");
        let bold = |row, col| s.cell(row, col).unwrap().style().bold;
        assert_eq!((bold(0, 4), bold(1, 2)), (false, true), "{other:?}");
        let listed = Some(listed).filter(|listed| !listed.is_empty());
        assert!(s.unsupported().iter().eq(listed), "{other:?}");
    }
}

/// A program can go to the alternate screen by `CSI ? 1047 h` as well, and save
/// the cursor before it by any name. Back on the main screen all is as it was.
#[test]
fn a_program_may_switch_screens_by_1047() {
    for (start, end) in [
        ("\x1b7\x1b[?1047h", "\x1b[2J\x1b[?1047l\x1b8"),
        ("\x1b[?1048h\x1b[?1047h", "\x1b[?1047l\x1b[?1048l"),
        ("\x1b[?1048;1047h", "\x1b[?1047;1048l"),
        ("\x1b[s\x1b[?1047h", "\x1b[?1047l\x1b[u"),
        // Beside the reports of the focus, which are not the grid's.
        ("\x1b7\x1b[?1004;1047h", "\x1b[?1047;1004l\x1b8"),
    ] {
        let up = format!("one\r\ntwo\r\nthree\r\n$ {start}\x1b[Ha program");
        let s = screen(10, 3, &up);
        assert!(s.alternate_screen(), "{start:?}");
        assert_eq!(s.text(), "a program\n\n", "{start:?}");
        assert_eq!(s.scrollback_text(), "one", "{start:?}");
        let s = screen(10, 3, &format!("{up}{end}ls"));
        assert!(!s.alternate_screen(), "{end:?}");
        assert_eq!(s.text(), "two\nthree\n$ ls", "{end:?}");
        assert_eq!(s.scrollback_text(), "one", "{end:?}");
        assert!(s.unsupported().is_empty(), "{:?}", s.unsupported());
        // And the next one that looks at the screen finds it empty.
        let s = screen(10, 3, &format!("{up}{end}\x1b[?47h"));
        assert_eq!(s.text(), "\n\n", "{end:?}");
    }
}

/// What to send for `LEAVE`, which the older names say in two sequences: on the
/// alternate screen `?1047l` clears it, and on the main screen it is nothing.
/// The cursor is never hidden here, so to show it is nothing as well.
const LEAVE: &str = "leave";

/// What a save, a return and a switch of screens do by their newer names, they
/// do by the older ones, whatever else is written, and at any size.
#[test]
fn a_save_and_a_switch_do_the_same_by_every_name() {
    const NAMES: &[(&str, &[&str])] = &[
        ("\x1b[s", &["\x1b7"]),
        ("\x1b[u", &["\x1b8"]),
        ("\x1b[?1048h", &["\x1b7"]),
        ("\x1b[?1048l", &["\x1b8"]),
        ("\x1b[?1047h", &["\x1b[?47h"]),
        ("\x1b[?1047l", &[LEAVE]),
        ("\x1b[?1047;1048h", &["\x1b[?47h", "\x1b7"]),
        ("\x1b[?1048;1047h", &["\x1b7", "\x1b[?47h"]),
        ("\x1b[?1047;1048l", &[LEAVE, "\x1b8"]),
        ("\x1b[?1048;1047l", &["\x1b8", LEAVE]),
        ("\x1b[?6;1048h", &["\x1b[?6h", "\x1b7"]),
        ("\x1b[?1048;6l", &["\x1b8", "\x1b[?6l"]),
        ("\x1b[?1049;1047;1048l", &["\x1b[?1049l", LEAVE, "\x1b8"]),
        ("\x1b[?1047;1049h", &["\x1b[?47h", "\x1b[?1049h"]),
        ("\x1b[?1048;7;1047l", &["\x1b8", "\x1b[?7l", LEAVE]),
    ];
    const OTHERS: &[&str] = &[
        "a",
        "qx",
        "abcdefgh",
        "\u{6771}",
        "e\u{301}",
        "\r\n",
        "\n",
        "\t",
        "\x08",
        "\x1b[2b",
        "\x1b[H",
        "\x1b[2;3H",
        "\x1b[9;99H",
        "\x1b[C",
        "\x1b[K",
        "\x1b[2J",
        "\x1b[L",
        "\x1b[M",
        "\x1b[S",
        "\x1bM",
        "\x1b[@",
        "\x1b[P",
        "\x1b[1m",
        "\x1b[44m",
        "\x1b[m",
        "\x1b(0",
        "\x1b(B",
        "\x0e",
        "\x0f",
        "\x1b)0",
        "\x1b[2;4r",
        "\x1b[r",
        "\x1b[?6h",
        "\x1b[?6l",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1b[4h",
        "\x1b[4l",
        "\x1b7",
        "\x1b8",
        "\x1b[?47h",
        "\x1b[?47l",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[!p",
        "\x1bc",
        "\x1b[3J",
    ];
    // What no screen shows so far: both saved cursors with their sets.
    const LAST: &[&str] = &["q", "\x1b8q", "\x1b[?47h", "q", "\x1b8q", "\x1b[?47l", "q"];
    let send = |emu: &mut Vt100Emulator, bytes: &[u8]| {
        let mut at = 0;
        while at < bytes.len() {
            at += emu.process(&bytes[at..]).consumed;
        }
    };
    for stream in 0..400 {
        let mut numbers = Numbers(stream);
        let (rows, cols) = numbers.size();
        let [mut newer, mut bytewise, mut older] = [(); 3].map(|()| fed(cols, rows, &[]));
        let mut sent = format!("{cols}x{rows}:");
        for step in 0..40 + LAST.len() {
            let (name, names) = if let Some(at) = step.checked_sub(40) {
                (LAST[at], &LAST[at..=at])
            } else if numbers.below(12) == 0 {
                let (rows, cols) = numbers.size();
                sent.push_str(&format!(" {cols}x{rows}"));
                for emu in [&mut newer, &mut bytewise, &mut older] {
                    emu.set_size(rows, cols);
                }
                continue;
            } else if numbers.below(3) == 0 {
                NAMES[numbers.below(NAMES.len())]
            } else {
                let at = numbers.below(OTHERS.len());
                (OTHERS[at], &OTHERS[at..=at])
            };
            sent.push_str(&format!(" {name:?}"));
            send(&mut newer, name.as_bytes());
            name.bytes().for_each(|byte| send(&mut bytewise, &[byte]));
            for &name in names {
                let name = match name {
                    LEAVE if older.snapshot().alternate_screen() => "\x1b[2J\x1b[?47l",
                    LEAVE => "\x1b[?25h",
                    name => name,
                };
                send(&mut older, name.as_bytes());
            }
            let seen = |emu: &Vt100Emulator| {
                let modes = [6, 7, 47, 1047, 1048, 1049].map(|mode| emu.mode_state(mode));
                (emu.snapshot(), emu.reported_position(), modes)
            };
            let want = seen(&older);
            assert_eq!(seen(&newer), want, "{sent}");
            assert_eq!(seen(&bytewise), want, "{sent}, a byte at a time");
        }
    }
}
