//! Makes a stream that shows a difference as short as it can be.

use std::collections::HashMap;

use crate::stream::{controls_apart, is_text, is_wide, Stream};

/// After this many tries the best so far is good enough.
const MOST_TRIES: usize = 2000;

/// The shortest stream that still fails on a screen of `cols` columns, by
/// leaving pieces out. The ones that are left say what they said: a number in
/// one of them stays as it is.
pub(crate) fn shorten<E>(
    stream: &Stream,
    cols: u16,
    fails: impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<Stream, E> {
    rounds(stream, cols, false, fails)
}

/// As [`shorten`], and with the smallest numbers that still fail. They can
/// make another sequence of one, and so another failure of this one.
pub(crate) fn shrink<E>(
    stream: &Stream,
    cols: u16,
    fails: impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<Stream, E> {
    rounds(stream, cols, true, fails)
}

fn rounds<E>(
    stream: &Stream,
    cols: u16,
    numbers_too: bool,
    mut fails: impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<Stream, E> {
    // The last round tries everything once more, and finds most of it here.
    let mut tried: HashMap<Vec<u8>, bool> = HashMap::new();
    let mut fails = |candidate: &Stream| {
        let bytes = candidate.bytes();
        if let Some(failed) = tried.get(&bytes) {
            return Ok(*failed);
        }
        let failed = tried.len() < MOST_TRIES && fails(candidate)?;
        tried.insert(bytes, failed);
        Ok(failed)
    };
    let mut best = stream.clone();
    loop {
        let before = best.clone();
        leave_out(&mut best, &mut fails)?;
        part_controls(&mut best, &mut fails)?;
        rewrite(&mut best, plainer, &mut fails)?;
        rename(&mut best, &mut fails)?;
        spell_out(&mut best, cols, &mut fails)?;
        if numbers_too {
            rewrite(&mut best, smaller, &mut fails)?;
        }
        // What follows a sequence that was cut off can be its end by now.
        best = Stream::cut(&best.bytes());
        if best == before {
            return Ok(best);
        }
    }
}

/// Leaves out half of the pieces, then quarters, down to single ones, until
/// none can go.
fn leave_out<E>(
    best: &mut Stream,
    fails: &mut impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<(), E> {
    let mut length = best.0.len().div_ceil(2);
    while length > 0 {
        let mut went = false;
        // From the end: what came last mostly only shows more of it.
        let mut end = best.0.len();
        while end > 0 {
            let start = end.saturating_sub(length);
            let mut candidate = best.clone();
            candidate.0.drain(start..end);
            if fails(&candidate)? {
                *best = candidate;
                went = true;
            }
            end = start;
        }
        if length > 1 {
            length = length.div_ceil(2);
        } else if !went {
            break;
        }
    }
    Ok(())
}

/// Writes a control that is inside a sequence in front of it, where the next
/// round can leave one of the two out.
fn part_controls<E>(
    best: &mut Stream,
    fails: &mut impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<(), E> {
    for at in (0..best.0.len()).rev() {
        if let Some((mut inside, without)) = controls_apart(&best.0[at]) {
            inside.push(without);
            let mut candidate = best.clone();
            candidate.0.splice(at..=at, inside);
            if fails(&candidate)? {
                *best = candidate;
            }
        }
    }
    Ok(())
}

/// Writes each piece in the first of the `simpler` ways that still fails, and
/// then that one, and so on.
fn rewrite<E>(
    best: &mut Stream,
    simpler: fn(&[u8]) -> Vec<Vec<u8>>,
    fails: &mut impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<(), E> {
    for at in 0..best.0.len() {
        'again: loop {
            for simpler in simpler(&best.0[at]) {
                let mut candidate = best.clone();
                candidate.0[at] = simpler;
                if fails(&candidate)? {
                    *best = candidate;
                    continue 'again;
                }
            }
            break;
        }
    }
    Ok(())
}

/// Puts the letters in the order of the alphabet, which makes two streams
/// that are the same but for their letters one and the same.
fn rename<E>(
    best: &mut Stream,
    fails: &mut impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<(), E> {
    let mut renamed = best.clone();
    let mut letter = b'a';
    for piece in &mut renamed.0 {
        if let [c @ (b'a'..=b'z' | b'A'..=b'Z')] = piece.as_mut_slice() {
            *c = letter;
            letter = if letter == b'z' { b'a' } else { letter + 1 };
        }
    }
    if renamed != *best && fails(&renamed)? {
        *best = renamed;
    }
    Ok(())
}

/// Writes the characters that REP repeats instead of it, so that it stays
/// only in a stream that is about REP. It is first made shorter by whole
/// rows, which leaves the cursor in the same column.
fn spell_out<E>(
    best: &mut Stream,
    cols: u16,
    fails: &mut impl FnMut(&Stream) -> Result<bool, E>,
) -> Result<(), E> {
    for at in (1..best.0.len()).rev() {
        let before = best.0[at - 1].clone();
        let Some(mut count) = repeats(&best.0[at]).filter(|_| is_text(&before)) else {
            continue;
        };
        let in_a_row = (usize::from(cols) / if is_wide(&before) { 2 } else { 1 }).max(1);
        'again: while count >= in_a_row {
            let rows = count / in_a_row;
            for part in 1..=16 {
                let fewer = count - in_a_row * rows.div_ceil(1 << part);
                let mut candidate = best.clone();
                candidate.0[at] = format!("\x1b[{fewer}b").into_bytes();
                if fewer > 0 && fails(&candidate)? {
                    *best = candidate;
                    count = fewer;
                    continue 'again;
                }
            }
            break;
        }
        if (1..=MOST_REPEATED).contains(&count) {
            let mut candidate = best.clone();
            candidate.0.splice(at..=at, vec![before; count]);
            if fails(&candidate)? {
                *best = candidate;
            }
        }
    }
    Ok(())
}

/// How many more characters a REP draws.
fn repeats(piece: &[u8]) -> Option<usize> {
    match parameters(piece) {
        Some((b"\x1b[", "", b"b")) => Some(1),
        Some((b"\x1b[", count, b"b")) => count.parse().ok(),
        _ => None,
    }
}

/// A REP of more would make the stream longer than anybody reads.
const MOST_REPEATED: usize = 200;

/// Does nothing where no attribute is set, and ends a run of text as any
/// control does.
const NOTHING: &[u8] = b"\x1b[m";

/// What a piece can be when it only has to be there: a sequence that does
/// nothing, a letter, or one character for all that are wide.
fn plainer(piece: &[u8]) -> Vec<Vec<u8>> {
    if !is_text(piece) {
        return match piece {
            NOTHING => Vec::new(),
            _ => vec![NOTHING.to_vec()],
        };
    }
    match std::str::from_utf8(piece) {
        Ok("漢") => vec![b"x".to_vec()],
        Ok(text) if !text.is_ascii() && text.chars().count() == 1 => {
            vec![b"x".to_vec(), "漢".as_bytes().to_vec()]
        }
        _ => Vec::new(),
    }
}

/// The same sequence with fewer or smaller numbers, the smallest first. Each
/// is smaller than the piece in a way that comes to an end.
fn smaller(piece: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    if let Some((before, parameters, after)) = parameters(piece) {
        let with = |parameters: &str| [before, parameters.as_bytes(), after].concat();
        if !parameters.is_empty() {
            out.push(with(""));
        }
        let each: Vec<&str> = parameters.split(';').collect();
        for at in 0..each.len() {
            if each.len() > 1 {
                let mut fewer = each.clone();
                fewer.remove(at);
                out.push(with(&fewer.join(";")));
            }
            if let Ok(number) = each[at].parse::<u32>() {
                // The smallest ones first. Then what halves the way to one
                // less, since a number often has to reach an edge.
                let halves = (1..=16).map(|n| number - number.div_ceil(1 << n));
                for less in [1, 2].into_iter().chain(halves) {
                    if less < number && less > 0 {
                        let less = less.to_string();
                        let mut smaller = each.clone();
                        smaller[at] = &less;
                        out.push(with(&smaller.join(";")));
                    }
                }
            }
        }
    }
    out
}

/// A `CSI` cut in front of its parameters and after them.
fn parameters(piece: &[u8]) -> Option<(&[u8], &str, &[u8])> {
    let body = piece.strip_prefix(b"\x1b[")?;
    let marker = body
        .iter()
        .take_while(|b| (b'<'..=b'?').contains(*b))
        .count();
    let length = body[marker..]
        .iter()
        .take_while(|b| matches!(b, b'0'..=b'9' | b';' | b':'))
        .count();
    let (before, rest) = piece.split_at(2 + marker);
    let (parameters, after) = rest.split_at(length);
    Some((before, std::str::from_utf8(parameters).ok()?, after))
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::*;

    fn shortest(stream: &str, fails: impl Fn(&str) -> bool) -> String {
        shrink(&Stream::cut(stream.as_bytes()), 20, |s| {
            Ok::<_, Infallible>(fails(std::str::from_utf8(&s.bytes()).unwrap()))
        })
        .unwrap()
        .quoted()
    }

    #[test]
    fn only_the_pieces_that_matter_stay() {
        let got = shortest("abc\x1b[3;7Hde東\x1b[4hfg\r\nh\x1b[2J", |s| {
            s.contains("\x1b[4h") && s.contains('\n')
        });
        // Two that only count together, and neither the other way round.
        assert_eq!(got, "\\033[4h\\n");
    }

    #[test]
    fn parameters_become_small_and_go_away() {
        assert_eq!(shortest("\x1b[38;5;200m", |s| s.ends_with('m')), "\\033[m");
        assert_eq!(
            shortest("\x1b[17;999H", |s| {
                let row = s.trim_matches(['\x1b', '[', 'H']).split(';').next();
                row.and_then(|r| r.parse::<u32>().ok())
                    .is_some_and(|r| r > 4)
            }),
            "\\033[5H"
        );
        assert_eq!(
            shortest("\x1b[?12;25;1049h", |s| s.contains("25")),
            "\\033[?25h"
        );
    }

    #[test]
    fn a_control_goes_out_of_the_sequence_it_is_in_unless_it_matters_there() {
        assert_eq!(
            shortest("\x1b[2\rJ\x1b\n[5H", |s| s.contains('J')
                && s.contains('\n')),
            "\\033[J\\n"
        );
        assert_eq!(
            shortest("a\x1b[2\rJ", |s| s.contains("2\rJ")),
            "\\033[2\\rJ"
        );
    }

    /// A number often has to reach an edge, and each try costs up to 20 ms.
    #[test]
    fn a_large_number_takes_few_tries() {
        let calls = std::cell::Cell::new(0);
        let got = shortest("\x1b[999G", |s| {
            calls.set(calls.get() + 1);
            let column = s.trim_matches(['\x1b', '[', 'G']).parse::<u32>();
            column.is_ok_and(|c| c >= 80)
        });
        assert_eq!(got, "\\033[80G");
        assert!(calls.get() < 60, "{}", calls.get());
    }

    #[test]
    fn letters_and_wide_characters_become_the_same_everywhere() {
        assert_eq!(
            shortest("qz京", |s| s.chars().count() >= 2
                && s.contains(['漢', '京'])),
            "a漢"
        );
        // Any other character becomes a letter, and the first is an `a`.
        assert_eq!(shortest("…", |s| !s.is_empty()), "a");
    }

    #[test]
    fn a_number_stays_as_it_is_when_only_pieces_are_left_out() {
        let fails = |s: &str| s.contains('H') && s.contains("38");
        let stream = "abc\x1b[17;9H\x1b[2Jde\x1b[1;38;5;200mf東";
        let got = shorten(&Stream::cut(stream.as_bytes()), 20, |s| {
            Ok::<_, Infallible>(fails(std::str::from_utf8(&s.bytes()).unwrap()))
        });
        assert_eq!(got.unwrap().quoted(), r"\033[17;9H\033[1;38;5;200m");
        assert_eq!(shortest(stream, fails), r"\033[H\033[38m");
    }

    /// The REPs of `stream` that have a letter before them, and how many
    /// letters it draws.
    fn drawn(stream: &str) -> (usize, usize) {
        let (mut reps, mut letters, mut letter) = (0, 0, false);
        for piece in Stream::cut(stream.as_bytes()).0 {
            match repeats(&piece) {
                Some(count) if letter => {
                    reps += 1;
                    letters += count;
                    letter = false;
                }
                _ => {
                    letter = is_text(&piece);
                    letters += usize::from(letter);
                }
            }
        }
        (reps, letters)
    }

    #[test]
    fn a_repeat_becomes_what_it_repeats_unless_it_matters_itself() {
        assert_eq!(shortest("a\x1b[9b", |s| drawn(s).1 > 4), "abcde");
        assert_eq!(shortest("a\x1b[9b", |s| drawn(s).0 > 0), "a\\033[b");
        // As one that fills three rows of 20 columns.
        let full = |s: &str| drawn(s).1 > 59 && drawn(s).1 % 20 == 0;
        assert_eq!(shortest("a\x1b[999b", full).len(), 60);
        // Eleven columns have room for five that are wide, and this needs 41
        // full rows, which are too many to spell out.
        let wide = shrink(&Stream::cut("漢\x1b[9999b".as_bytes()), 11, |s| {
            let text = String::from_utf8(s.bytes()).unwrap();
            let count = drawn(&text).1;
            Ok::<_, Infallible>(count > 204 && count % 5 == 0 && !text.contains('x'))
        });
        assert_eq!(wide.unwrap().quoted(), r"漢\033[204b");
    }

    /// As between two letters that xterm draws one at a time for it.
    #[test]
    fn what_only_keeps_two_characters_apart_is_always_the_same() {
        for apart in ["\x0f", "\x1b[?1h", "\x1b[1m", "\x1b(B"] {
            assert_eq!(
                shortest(&format!("a{apart}b"), |s| s.starts_with('a')
                    && s.ends_with('b')
                    && s.len() > 2),
                "a\\033[mb"
            );
        }
    }

    /// What is left of `ESC [ 3` and `b` when the piece between them has gone
    /// is one sequence.
    #[test]
    fn a_sequence_that_closes_up_is_one_piece() {
        let stream = Stream::cut(b"a\x1b[3\x1b[3Cb");
        assert_eq!(stream.0.len(), 4);
        let got = shrink(&stream, 20, |s| {
            let bytes = s.bytes();
            Ok::<_, Infallible>(drawn(std::str::from_utf8(&bytes).unwrap()).0 > 0)
        });
        assert_eq!(got.unwrap().0, [b"a".to_vec(), b"\x1b[b".to_vec()]);
    }

    #[test]
    fn it_ends_for_a_stream_that_always_fails_and_for_one_that_never_does() {
        assert_eq!(shortest("abc\x1b[5;5H", |_| true), "");
        let odd = "a\x1b[5;5H";
        let calls = std::cell::Cell::new(0);
        let never = shrink(&Stream::cut(odd.as_bytes()), 20, |_| {
            calls.set(calls.get() + 1);
            Ok::<_, Infallible>(false)
        });
        assert_eq!(never.unwrap().bytes(), odd.as_bytes());
        assert!(calls.get() < 50, "{}", calls.get());
    }
}
