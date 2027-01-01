//! The questions both terminals are asked, and the reading of the answers.

use std::collections::BTreeMap;

use crate::picture::{Colour, Look};
use crate::stream::{quoted, Stream};

/// What ends whatever a stream left open: an escape sequence or a string,
/// which would otherwise swallow the first question. It is the end of a
/// string, and outside one it does nothing.
pub(crate) const END: &[u8] = b"\x1b\\";

/// The question whose answer is the first that counts. A stream may have
/// asked questions of its own, and their answers come before it. No terminal
/// has this mode either.
pub(crate) const FIRST_QUESTION: &[u8] = b"\x1b[?31337$p";
const FIRST_ANSWER: &[u8] = b"\x1b[?31337;0$y";

/// The private modes a terminal is asked about. One that it does not know it
/// says so, and then that mode is not compared.
const PRIVATE_MODES: [u16; 20] = [
    1, 5, 6, 7, 9, 12, 25, 45, 47, 66, 69, 1000, 1002, 1003, 1004, 1005, 1006, 1015, 1047, 1049,
];
/// Bracketed paste on its own, so that the list above fits a line.
const PASTE: u16 = 2004;
const ANSI_MODES: [u16; 2] = [4, 20];

/// The cursor and the modes, in the questions both terminals answer.
pub(crate) fn common_questions() -> Vec<u8> {
    let mut out = b"\x1b[6n".to_vec();
    for mode in PRIVATE_MODES.into_iter().chain([PASTE]) {
        out.extend_from_slice(format!("\x1b[?{mode}$p").as_bytes());
    }
    for mode in ANSI_MODES {
        out.extend_from_slice(format!("\x1b[{mode}$p").as_bytes());
    }
    out
}

/// One answer, as far as the comparison reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// `CSI 6 n`.
    Position(u16, u16),
    /// `DECRQM`: the mode, and whether it is on. A mode that is not known
    /// gives no answer here.
    Mode(String, bool),
    /// `DECRQCRA`: which question it answers, and the sum.
    Sum(usize, u16),
    /// `XTREPORTSGR`.
    Look(Look),
    /// `DECRQPSR`: the cursor's row and column on the screen, and whether
    /// the next character wraps.
    Cursor(u16, u16, bool),
    /// `DECRQSS`: what it was asked for, with the value before it.
    Status(String),
    Title(String),
}

/// The answers that count, in the order they came.
pub(crate) fn answers(bytes: &[u8]) -> Result<Vec<Answer>, String> {
    let from = bytes
        .windows(FIRST_ANSWER.len())
        .rposition(|w| w == FIRST_ANSWER)
        .ok_or_else(|| format!("no answer to the first question in {}", quoted(bytes)))?;
    let mut out = Vec::new();
    for piece in Stream::cut(&bytes[from + FIRST_ANSWER.len()..]).0 {
        let text = String::from_utf8_lossy(&piece).into_owned();
        if text.starts_with("\x1b[?31338;") {
            // The last answer. What follows was sent for another reason.
            break;
        }
        if unknown_mode(&text) {
            continue;
        }
        out.push(answer(&text).ok_or_else(|| format!("{} is no answer", quoted(&piece)))?);
    }
    Ok(out)
}

fn unknown_mode(text: &str) -> bool {
    text.starts_with("\x1b[") && text.ends_with(";0$y")
}

fn answer(text: &str) -> Option<Answer> {
    if let Some(body) = text.strip_prefix("\x1b[") {
        if let Some(place) = body.strip_suffix('R') {
            let (row, col) = place.split_once(';')?;
            return Some(Answer::Position(row.parse().ok()?, col.parse().ok()?));
        }
        if let Some(mode) = body.strip_suffix("$y") {
            let (mode, value) = mode.split_once(';')?;
            // 3 and 4 are a mode that is always on, and one always off.
            return Some(Answer::Mode(mode.to_owned(), matches!(value, "1" | "3")));
        }
        return body.strip_suffix('m').and_then(look).map(Answer::Look);
    }
    if let Some(body) = text.strip_prefix("\x1b]l") {
        return Some(Answer::Title(body.strip_suffix("\x1b\\")?.to_owned()));
    }
    let body = text.strip_prefix("\x1bP")?.strip_suffix("\x1b\\")?;
    if let Some((which, sum)) = body.split_once("!~") {
        return Some(Answer::Sum(
            which.parse().ok()?,
            u16::from_str_radix(sum, 16).ok()?,
        ));
    }
    if let Some(report) = body.strip_prefix("1$u") {
        let fields: Vec<&str> = report.split(';').collect();
        let flags = fields.get(5)?.bytes().next()?;
        return Some(Answer::Cursor(
            fields.first()?.parse().ok()?,
            fields.get(1)?.parse().ok()?,
            flags & 8 != 0,
        ));
    }
    body.strip_prefix("1$r")
        .map(|status| Answer::Status(status.to_owned()))
}

/// The parameters of an SGR as xterm writes one: `0;1;38:5:200;48:2::1:2:3`.
fn look(parameters: &str) -> Option<Look> {
    let mut out = Look::default();
    for parameter in parameters.split(';') {
        let numbers: Vec<&str> = parameter.split(':').collect();
        let number = |i: usize| numbers.get(i).and_then(|n| n.parse::<u8>().ok());
        let first: u16 = numbers[0].parse().ok()?;
        let name = match first {
            0 => continue,
            1 => "bold",
            2 => "dim",
            3 => "italic",
            4 => "underline",
            5 => "blink",
            7 => "reverse",
            8 => "conceal",
            9 => "strikethrough",
            21 => "double-underline",
            38 | 48 => {
                let colour = match numbers.get(1).copied() {
                    Some("5") => Colour::Indexed(numbers.get(2)?.parse().ok()?),
                    // After the 2 comes the number of a colour space, empty.
                    Some("2") => Colour::Rgb(number(3)?, number(4)?, number(5)?),
                    _ => return None,
                };
                if first == 38 {
                    out.fg = colour;
                } else {
                    out.bg = colour;
                }
                continue;
            }
            30..=37 | 90..=97 | 40..=47 | 100..=107 => {
                let bright = if first >= 90 { 8 } else { 0 };
                let colour = Colour::Indexed(u32::from(first % 10) + bright);
                if matches!(first, 30..=37 | 90..=97) {
                    out.fg = colour;
                } else {
                    out.bg = colour;
                }
                continue;
            }
            _ => return None,
        };
        out.set(name, true);
    }
    Some(out)
}

/// The modes among `answers`.
pub(crate) fn modes(answers: &[Answer]) -> BTreeMap<String, bool> {
    answers
        .iter()
        .filter_map(|a| match a {
            Answer::Mode(mode, on) => Some((mode.clone(), *on)),
            _ => None,
        })
        .collect()
}

/// The answer to `CSI 6 n` among `answers`.
pub(crate) fn position(answers: &[Answer]) -> Result<(u16, u16), String> {
    answers
        .iter()
        .find_map(|a| match a {
            Answer::Position(row, col) => Some((*row, *col)),
            _ => None,
        })
        .ok_or_else(|| "no answer to `CSI 6 n`".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// So a background of red, green and blue comes back after a restored
    /// cursor: as the number 0x090807 in a palette of 256.
    #[test]
    fn a_colour_past_the_end_of_the_palette_reads() {
        let all = answers(b"\x1b[?31337;0$y\x1b[0;31;48:5:591879m").unwrap();
        let want = Look {
            fg: Colour::Indexed(1),
            bg: Colour::Indexed(591_879),
            ..Look::default()
        };
        assert_eq!(all, [Answer::Look(want)]);
        assert_eq!(want.to_string(), "fg=1 bg=591879");
    }

    /// What xterm 407 answered on a runner, a stream's own answer first.
    #[test]
    fn answers_are_read_as_xterm_writes_them() {
        let bytes = b"\x1b[?64;1;2c\x1b[?31337;0$y\x1b[3;4R\x1b[?25;1$y\x1b[?7;3$y\x1b[?2026;0$y\
            \x1b[4;2$y\x1bP1$u1;20;1;@;@;H;0;2;@;BBBB\x1b\\\x1bP1$r2 q\x1b\\\x1b]la title\x1b\\\
            \x1bP7!~6771\x1b\\\x1b[0;1;3;9;92;41m\x1b[0;38:5:200;48:2::250:251:252m\x1b[?31338;0$y";
        let plain = Look::default();
        let mut first = Look {
            fg: Colour::Indexed(10),
            bg: Colour::Indexed(1),
            ..plain
        };
        for name in ["bold", "italic", "strikethrough"] {
            first.set(name, true);
        }
        let second = Look {
            fg: Colour::Indexed(200),
            bg: Colour::Rgb(250, 251, 252),
            ..plain
        };
        assert_eq!(
            answers(bytes).unwrap(),
            [
                Answer::Position(3, 4),
                Answer::Mode("?25".to_owned(), true),
                Answer::Mode("?7".to_owned(), true),
                Answer::Mode("4".to_owned(), false),
                Answer::Cursor(1, 20, true),
                Answer::Status("2 q".to_owned()),
                Answer::Title("a title".to_owned()),
                Answer::Sum(7, 0x6771),
                Answer::Look(first),
                Answer::Look(second),
            ]
        );
    }

    #[test]
    fn what_comes_after_the_last_answer_does_not_count() {
        for more in ["", "\x1b[I", "aGVsbG8=\x07"] {
            let bytes = format!("\x1b[O\x1b[?31337;0$y\x1b[3;4R\x1b[?31338;0$y{more}");
            let all = answers(bytes.as_bytes()).unwrap();
            assert_eq!(all, [Answer::Position(3, 4)], "{more:?}");
        }
    }

    #[test]
    fn what_is_no_answer_is_said() {
        assert!(answers(b"\x1b[1;1R").is_err());
        for junk in [&b"x"[..], b"\x1b[0;53m", b"\x1bP1!~zz\x1b\\", b"\x1b[c"] {
            let mut bytes = FIRST_ANSWER.to_vec();
            bytes.extend_from_slice(junk);
            assert!(answers(&bytes).is_err(), "{}", quoted(junk));
        }
    }
}
